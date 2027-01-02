//! Maximum-likelihood Morse decoder for one signal, already mixed to zero frequency.
//!
//! Instead of a key-up/key-down threshold, it weighs whole elements. For every speed in a bank (5-50 WPM) a
//! Viterbi search finds the most likely sequence of dots, dashes and gaps, using
//!   - the energy of each candidate element, summed coherently over its whole length (a matched filter for that
//!     element) against the measured noise, with the level allowed to fade (Rayleigh);
//!   - how well its length fits that speed, loosely enough for hand sending;
//!   - the Morse code tree, so a path is always a real character or is marked as unknown.
//! Scores are log-likelihood ratios against "only noise". Text is released when enough of it has built up that noise
//! could not have produced it, so silence and static stay blank and the start of a weak signal is still printed.
use crate::morse;
use std::collections::VecDeque;

/// Base frames: 16 samples at 7812.5 Hz.
pub const FRAME: usize = 16;
pub const FRAME_S: f64 = FRAME as f64 / 7812.5;
const H: usize = 1536;        // frames of history for reading paths back (over 100 dot lengths)
const R: usize = 96;          // frames of scores (longest element or gap, with room)
/// Speeds tried, each about 19% apart; an element's length may be well off and still fit.
pub const SPEEDS: [f64; 14] = [5.0, 6.0, 7.1, 8.5, 10.0, 11.9, 14.1, 16.8, 20.0, 23.8, 28.3, 33.6, 40.0, 47.6];
const START_COST: f64 = 4.5;      // evidence a character must bring to beat "nothing was sent"
const UNKNOWN_COST: f64 = 7.0;    // extra for a code that is not a character
/// Extra evidence for characters seldom sent on the air, so that a faded 8 is not shown as a colon.
fn rarity(text: &str) -> f64 {
    match text {
        "/" | "?" | "." | "," | "=" | "<BT>" | "<AR>" | "<SK>" | "<BK>" | "<KN>" => 1.0,
        t if t.len() == 1 && t.as_bytes()[0].is_ascii_alphanumeric() => 0.0,
        _ => 2.5,
    }
}
const STRONG: f64 = 30.0;         // strongest a signal is believed to stand over noise, per 30 ms: hides key clicks
const REF_FRAMES: usize = 15;     // 30 ms
const LOOK_BACK: usize = 170;
const LOOK_AHEAD: usize = 30;
/// More of the signal than this left in the gaps, and it is not Morse. Off the air: 0.00 for Morse, 0.4 to 0.9 for FT8.
const FILLED: f64 = 0.25;
const CONVINCING: f64 = 26.0;       // total margin of the first letters shown from a new signal
const GUESSES: f64 = 1.2;           // median margin below which letters are only guesses
const FASTEST: f64 = 64.0;        // WPM
const POWER: usize = 16384;       // frames of power kept, 33 s

/// The code tree. Node 0 is the root (no elements yet); the last node collects codes longer than any real one.
struct Tree { parent: Vec<u8>, dash: Vec<bool>, text: Vec<Option<&'static str>>, code: Vec<String>, child: Vec<[u8; 2]>, extra: Vec<f64> }
impl Tree {
    fn new() -> Self {
        let mut t = Tree { parent: vec![0], dash: vec![false], text: vec![None], code: vec![String::new()], child: vec![[0, 0]], extra: Vec::new() };
        for code in morse::CHARS.iter().map(|(_, c)| *c).chain(morse::PROSIGNS.iter().map(|(_, c)| *c)) {
            let mut at = 0usize;
            for e in code.bytes() {
                let d = usize::from(e == b'-');
                if t.child[at][d] == 0 {
                    t.child[at][d] = t.parent.len() as u8;
                    t.parent.push(at as u8); t.dash.push(d == 1); t.text.push(None); t.child.push([0, 0]);
                    let c = format!("{}{}", t.code[at], e as char); t.text.pop(); t.text.push(morse::decode(&c)); t.code.push(c);
                }
                at = t.child[at][d] as usize;
            }
        }
        t.extra = t.text.iter().map(|c| c.map_or(UNKNOWN_COST, rarity)).chain([UNKNOWN_COST]).collect();
        t
    }
}
/// Dot lengths by each key-down plus the gap after it, which is 2 or 4 units whatever the keying's rise time.
fn periods(marks: &[(f64, f64, bool)]) -> Vec<f64> { marks.windows(2).map(|w| (w[1].0 - w[0].0) / if w[0].2 { 4.0 } else { 2.0 }).collect() }
type C = (f64, f64);
fn median<'a>(v: impl Iterator<Item = &'a Option<f64>>) -> Option<f64> {
    let mut v: Vec<f64> = v.filter_map(|x| *x).collect(); v.sort_by(f64::total_cmp); v.get(v.len() / 2).copied()
}
fn sq(a: C) -> f64 { a.0 * a.0 + a.1 * a.1 }
fn sub(a: C, b: C) -> C { (a.0 - b.0, a.1 - b.1) }

/// One decoded character, with times in seconds since the decoder started.
#[derive(Clone, Debug)]
pub struct Char {
    /// The character or prosign, or None for a code that is not one (see `code`).
    pub text: Option<&'static str>, pub code: String, pub start: f64, pub end: f64,
    /// Log-likelihood lead over the best other reading. Small values are guesses.
    pub margin: f64,
    /// Seconds from its last key-up until it was shown.
    pub delay: f64,
    /// Evidence that something was sent at all.
    gain: f64,
    /// Power left in the gaps before and inside it, over the noise, as a part of the power of its key-downs: near 0 for
    /// Morse, near 1 for a signal that never stops. None if no gap was long enough to tell.
    pub filled: Option<f64>,
    marks: Vec<(f64, f64, bool)>,
}
/// A search at one speed.
struct Member {
    unit_s: f64, k: usize, u: f64, piece: usize,
    sum: C, have: usize, t: usize,
    pre: Vec<C>,
    power: Vec<C>,                 // running totals of noise power and expected signal power
    m: Vec<f64>, g: Vec<f64>, idle: Vec<f64>,      // R x nodes, R x nodes, H
    bm: Vec<u8>, bg: Vec<u8>, bi: Vec<(u8, u8)>,   // where each best score came from
    top: Vec<[(u8, f64); 2]>,
    best: Vec<f64>,
    src: Vec<(f64, u8)>, pending: (f64, usize),   // best place to start a key-down from, and the key-down now under way
    live_m: Vec<usize>, live_g: Vec<usize>,        // latest frame at which each node was still in the running
    dot: (usize, Vec<f64>), dash: (usize, Vec<f64>), gap: (usize, Vec<f64>), end: (usize, Vec<f64>),
}
const MINUS: f64 = -1e12;
impl Member {
    fn new(wpm: f64, nodes: usize) -> Self {
        let unit_s = 1.2 / wpm;
        let k = ((unit_s / FRAME_S / 9.0).floor() as usize).max(1);
        let u = unit_s / FRAME_S / k as f64;
        // Log of a log-normal spread of lengths about `n` units, with a floor so that one odd length is survivable.
        let table = |lo: f64, hi: f64, n: f64, s: f64| {
            let a = ((lo * u).round() as usize).max(1); let b = (hi * u).round() as usize;
            let v: Vec<f64> = (a..=b).map(|d| { let z = (d as f64 / (n * u)).ln() / s; (-0.5 * z * z).max(-5.5) - (s * n * u * 2.5066).ln() }).collect();
            (a, v)
        };
        let ends = { let a = (1.5 * u).round() as usize; let b = (3.0 * u).round() as usize;
            (a, (a..=b).map(|d| { let z = (d as f64 / (3.0 * u)).ln() / 0.25; (-0.5 * z * z).max(-5.5) - 1.0 }).collect()) };
        Self { unit_s, k, u, piece: ((0.12 / FRAME_S / k as f64) as usize).max(1), sum: (0.0, 0.0), have: 0, t: 0, pre: vec![(0.0, 0.0); H], power: vec![(0.0, 0.0); H], m: vec![MINUS; R * nodes], g: vec![MINUS; R * nodes], idle: vec![0.0; H],
            bm: vec![0; H * nodes], bg: vec![0; H * nodes], bi: vec![(0, 0); H], top: vec![[(0, MINUS); 2]; H], best: vec![0.0; H], src: vec![(-START_COST, 0); R], pending: (MINUS, 0), live_m: vec![0; nodes], live_g: vec![0; nodes],
            dot: table(0.5, 1.9, 1.0, 0.20), dash: table(1.8, 4.6, 3.0, 0.17), gap: table(0.35, 2.2, 1.0, 0.25), end: ends }
    }
    fn seconds(&self, t: usize) -> f64 { (t * self.k) as f64 * FRAME_S }
    /// Likelihood of a key-down over frames `a..b`, in coherent pieces of at most ~0.12 s (so that a small tuning error
    /// does no harm). It depends only on the time covered, never on what the element is called, so speeds compare
    /// fairly. Noise and expected level are those of the frames it covers, so its score never changes afterwards.
    fn element(&self, a: usize, b: usize) -> f64 {
        let (n0, level) = { let (x, y) = (self.power[a % H], self.power[b % H]); let n = (b - a) as f64; ((y.0 - x.0) / n, (y.1 - x.1) / n) };
        let len = b - a;
        let parts = len.div_ceil(self.piece);
        let mut e = 0.0;
        for i in 0..parts {
            let (x, y) = (a + len * i / parts, a + len * (i + 1) / parts);
            e += sq(sub(self.pre[y % H], self.pre[x % H])).sqrt();
        }
        // One level for the whole element: a silent piece counts against it just as it would in one long sum.
        let e = e * e / (len as f64 * n0);
        let rho = (level * len as f64 / n0).max(6.0);
        e * rho / (1.0 + rho) - (1.0 + rho).ln() - 1.1 * (parts - 1) as f64
    }
    /// Take one base frame; `n0` and `level` are per base frame. True when this member advanced.
    fn push(&mut self, x: C, n0: f64, level: f64, tree: &Tree) -> bool {
        self.sum.0 += x.0; self.sum.1 += x.1; self.have += 1;
        if self.have < self.k { return false; }
        self.have = 0;
        let nodes = tree.parent.len() + 1; let unk = nodes - 1;
        self.t += 1; let t = self.t; let (h, r) = (t % H, t % R);
        self.pre[h] = self.sum;
        let was = self.power[(t - 1) % H];
        self.power[h] = (was.0 + n0 * self.k as f64, was.1 + level * (self.k * self.k) as f64);
        let limit = t.min(R - 1);
        let prev = self.best[(t - 1) % H];
        let floor = prev - 28.0;       // paths this far behind can't win
        let dots: Vec<f64> = self.dot.1.iter().enumerate().map(|(i, c)| { let d = self.dot.0 + i; if d > limit { MINUS } else { c + self.element(t - d, t) } }).collect();
        let dashes: Vec<f64> = self.dash.1.iter().enumerate().map(|(i, c)| { let d = self.dash.0 + i; if d > limit { MINUS } else { c + self.element(t - d, t) } }).collect();
        let mut top = [(0u8, MINUS); 2];
        let leavers: [Vec<usize>; 2] = [0, 1].map(|d| (1..unk).filter(|&p| tree.child[p][d] == 0 && self.live_g[p] + R > t).collect());
        // Key-down ends at t, completing the code of node n.
        for n in 1..nodes {
            let (mut v, mut from) = (MINUS, 0u8);
            if n < unk {
                let p = tree.parent[n] as usize;
                if p != 0 && self.live_g[p] + R <= t { self.m[r * nodes + n] = MINUS; continue; }
                let (d0, lls) = if tree.dash[n] { (self.dash.0, &dashes) } else { (self.dot.0, &dots) };
                for (i, ll) in lls.iter().enumerate() {
                    let d = d0 + i; if d > limit { break; }
                    let s = if p == 0 { self.idle[(t - d) % H] - START_COST } else { self.g[(t - d) % R * nodes + p] };
                    if s + ll > v { v = s + ll; from = d as u8; }
                }
            } else {
                // Any code that leaves the tree, one element at a time. `from` is the length; the path back is found again.
                for (d0, lls, dash) in [(self.dot.0, &dots, 0usize), (self.dash.0, &dashes, 1)] {
                    for (i, ll) in lls.iter().enumerate() {
                        let d = d0 + i; if d > limit { break; }
                        let row = (t - d) % R * nodes;
                        let mut s = self.g[row + unk];
                        for &p in &leavers[dash] { s = s.max(self.g[row + p] - UNKNOWN_COST); }
                        if s + ll > v { v = s + ll; from = d as u8 | if dash == 1 { 0x80 } else { 0 }; }
                    }
                }
            }
            if v < floor { v = MINUS; } else { self.live_m[n] = t; }
            self.m[r * nodes + n] = v; self.bm[h * nodes + n] = from;
            if v > top[0].1 { top = [(n as u8, v), top[0]]; } else if v > top[1].1 { top[1] = (n as u8, v); }
        }
        self.top[h] = top;
        // Gaps inside a character, and the end of a character.
        let (mut idle, mut came) = (self.idle[(t - 1) % H], (0u8, 0u8));
        let mut best = top[0].1;
        let mut src = (MINUS, 0u8);
        for n in 1..nodes {
            let (mut v, mut from) = (MINUS, 0u8);
            if self.live_m[n] + R <= t { self.g[r * nodes + n] = MINUS; continue; }
            for (i, c) in self.gap.1.iter().enumerate() {
                let d = self.gap.0 + i; if d > limit { break; }
                let s = self.m[(t - d) % R * nodes + n] + c;
                if s > v { v = s; from = d as u8; }
            }
            if v < floor { v = MINUS; } else { self.live_g[n] = t; }
            self.g[r * nodes + n] = v; self.bg[h * nodes + n] = from; best = best.max(v); if v > src.0 { src = (v, n as u8); }
            let extra = tree.extra[n];
            for (i, c) in self.end.1.iter().enumerate() {
                let d = self.end.0 + i; if d > limit { break; }
                let s = self.m[(t - d) % R * nodes + n] + c - extra;
                if s > idle { idle = s; came = (n as u8, d as u8); }
            }
        }
        self.idle[h] = idle; self.bi[h] = came;
        if idle - START_COST > src.0 { src = (idle - START_COST, 0); }
        self.src[r] = src;
        // A key-down still under way counts too, or a slow sender's dash would look like a fast sender's dots until it ends.
        self.pending = (MINUS, 0);
        for d in self.dot.0..=(self.dash.0 + self.dash.1.len() - 1).min(limit) {
            let v = self.src[(t - d) % R].0 + self.element(t - d, t) - 2.0;
            if v > self.pending.0 { self.pending = (v, d); }
        }
        self.best[h] = best.max(idle).max(self.pending.0);
        true
    }
    /// Evidence gathered over the last `s` seconds.
    fn recent(&self, s: f64) -> f64 {
        let n = ((s / FRAME_S) as usize / self.k).min(self.t).min(H - 1);
        self.best[self.t % H] - self.best[(self.t - n) % H]
    }
    /// Read a path back from a state at time `t` (0 idle, 1 after a key-down, 2 in a gap), newest character first,
    /// stopping at `until`. A character still being sent is left out.
    fn path(&self, tree: &Tree, state: u8, node: usize, t: usize, until: usize) -> Vec<Char> {
        let nodes = tree.parent.len() + 1; let unk = nodes - 1;
        let oldest = self.t.saturating_sub(H - R);
        let (mut state, mut n, mut t) = (state, node, t);
        let mut out = Vec::new();
        let mut cur: Option<(usize, usize, Vec<(usize, usize, bool)>, f64)> = None;   // end, node, marks, score after
        while t > until && t > oldest {
            match state {
                0 => {
                    let (c, d) = self.bi[t % H];
                    if c == 0 { t -= 1; continue; }
                    let after = self.idle[t % H];
                    t -= d as usize; n = c as usize; state = 1; cur = Some((t, n, Vec::new(), after));
                },
                1 => {
                    let raw = self.bm[t % H * nodes + n];
                    let (d, dash, from) = if n == unk {
                        let (d, dash) = ((raw & 0x7F) as usize, raw & 0x80 != 0);
                        let Some(s) = t.checked_sub(d) else { break };
                        // The best place it can have come from: still unknown, or the last real code.
                        let row = s % R * nodes;
                        let from = if self.t - s < R { (1..nodes).filter(|&p| p == unk || tree.child[p][usize::from(dash)] == 0)
                            .max_by(|&a, &b| (self.g[row + a] - if a == unk { 0.0 } else { UNKNOWN_COST }).total_cmp(&(self.g[row + b] - if b == unk { 0.0 } else { UNKNOWN_COST }))).unwrap_or(unk) } else { unk };
                        (d, dash, from)
                    } else { (raw as usize, tree.dash[n], tree.parent[n] as usize) };
                    if d == 0 || d > t { break; }
                    if let Some(c) = cur.as_mut() { c.2.push((t - d, t, dash)); }
                    t -= d;
                    if from == 0 {
                        if let Some((end, node, mut marks, after)) = cur.take() {
                            marks.reverse();
                            let code: String = marks.iter().map(|m| if m.2 { '-' } else { '.' }).collect();
                            let w = (self.u * 0.6) as usize;
                            // The leader among other readings that end about here, against this one.
                            let (mut mine, mut other) = (MINUS, MINUS);
                            for x in end.saturating_sub(w)..=(end + w).min(self.t) { for (k, v) in self.top[x % H] { if k as usize == node { mine = mine.max(v); } else { other = other.max(v); } } }
                            out.push(Char { text: if node == unk { None } else { tree.text[node] }, code, start: self.seconds(t), end: self.seconds(end), margin: mine - other, delay: 0.0, gain: after - self.idle[t % H], filled: None,
                                marks: marks.iter().map(|m| (self.seconds(m.0), self.seconds(m.1), m.2)).collect() });
                        }
                        state = 0;
                    } else { n = from; state = 2; }
                },
                _ => { let d = self.bg[t % H * nodes + n] as usize; if d == 0 || d > t { break; } t -= d; state = 1; },
            }
        }
        out
    }
}

/// Settings an operator may change.
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// Fixed speed, or None to measure it.
    pub wpm: Option<f64>,
    /// 0 (strict) to 10 (eager): how much evidence is needed before text is shown. 5 is normal.
    pub sensitivity: f64,
}
impl Default for Tuning { fn default() -> Self { Self { wpm: None, sensitivity: 5.0 } } }

/// Decoded output: a character or a word space.
#[derive(Clone, Debug)]
pub enum Item { Char(Char), Space }

pub struct Decoder {
    tree: Tree, members: Vec<Member>, active: usize, tuning: Tuning,
    frames: u64,
    power: VecDeque<f64>,               // running total of power, per frame, for looking into the gaps
    ahead: VecDeque<C>, window: VecDeque<C>, total: C, peaks: VecDeque<(u64, f64)>,
    barrier: f64,                       // the receiver was stopped here: nothing before it is read again
    done_to: f64,                       // everything before this time has been shown or dropped
    held: Vec<Char>,                    // characters waiting for enough evidence
    evidence: f64, open: bool, last_end: f64, spaced: bool,
    recent: VecDeque<Option<f64>>,      // `filled` of the last characters shown
    sureness: VecDeque<Option<f64>>,    // `margin` of the last characters shown
    gaps: VecDeque<f64>, lengths: VecDeque<f64>,
    out: VecDeque<Item>,
    last_open: f64, shown: u32,
    level: f64, n0: f64, seen: f64, memory: f64,
    /// Part of the noise that gets through the filter ahead of the decoder.
    pub passed: f64,
    /// Key-down times of shown text, for the frequency tracker: start, end, dash.
    pub marks: Vec<(f64, f64, bool)>,
}
impl Decoder {
    pub fn new(tuning: Tuning) -> Self {
        let tree = Tree::new(); let nodes = tree.parent.len() + 1;
        let members: Vec<Member> = match tuning.wpm { Some(w) => vec![Member::new(w.clamp(4.0, 60.0), nodes)], None => SPEEDS.iter().map(|w| Member::new(*w, nodes)).collect() };
        let active = members.len() / 2;
        Self { tree, members, active, tuning, frames: 0, power: VecDeque::new(), ahead: VecDeque::new(), window: VecDeque::new(), total: (0.0, 0.0), peaks: VecDeque::new(), barrier: 0.0, done_to: 0.0, held: Vec::new(), evidence: 0.0, open: false,
            last_end: -1e9, spaced: true, recent: VecDeque::new(), sureness: VecDeque::new(), gaps: VecDeque::new(), lengths: VecDeque::new(), out: VecDeque::new(), last_open: -1e9, shown: 0, level: 0.0, n0: 1.0, seen: 0.0, memory: 0.0, passed: 1.0, marks: Vec::new() }
    }
    pub fn set_sensitivity(&mut self, s: f64) { self.tuning.sensitivity = s.clamp(0.0, 10.0); }
    /// Time of the newest frame decoded.
    pub fn now(&self) -> f64 { self.frames.saturating_sub(LOOK_AHEAD as u64) as f64 * FRAME_S }
    /// Seconds since the last character that was shown ended.
    pub fn quiet_for(&self) -> f64 { self.now() - self.last_end }
    /// Recent gaps between letters, and starting out from someone's.
    pub fn spacing(&self) -> VecDeque<f64> { self.gaps.clone() }
    pub fn expect_spacing(&mut self, gaps: VecDeque<f64>) { self.gaps = gaps; }
    /// Text is being shown as it comes (false once the sender has paused for long enough to be someone else).
    pub fn is_open(&self) -> bool { self.open }
    /// Nothing finished for 14 units: a pause, or a long letter. A tone that is off frequency by now is someone else.
    pub fn paused(&self) -> bool { !self.open || self.quiet_for() > 14.0 * self.unit() }
    /// Text is being copied now. Not tied to `open`, which closes within a long character: this would flicker all through an over.
    pub fn copying(&self) -> bool { self.quiet_for() < (20.0 * self.unit()).max(2.0) }
    /// Dot length, measured from the elements of the shown text (or the bank's speed before there is any).
    pub fn unit(&self) -> f64 {
        if self.lengths.len() < 4 { return self.members[self.active].unit_s; }
        let mut v: Vec<f64> = self.lengths.iter().copied().collect(); v.sort_by(f64::total_cmp);
        let cut = v.len() / 5; let mid = &v[cut..v.len() - cut];
        mid.iter().sum::<f64>() / mid.len() as f64
    }
    pub fn wpm(&self) -> f64 { 1.2 / self.unit() }
    /// Key-down level over the noise, dB in 2500 Hz (the simulator's convention), from the last second or two.
    pub fn snr_db(&self) -> f64 { 10.0 * (self.seen / (self.n0 * REF_FRAMES as f64) / (REF_FRAMES as f64 * FRAME_S) / 2500.0).max(1e-9).log10() }
    pub fn next(&mut self) -> Option<Item> { self.out.pop_front() }
    /// Take one base frame (the mixed samples summed over 16) and the noise power per frame.
    pub fn push(&mut self, x: C, n0: f64) {
        self.frames += 1;
        self.n0 = n0;
        self.power.push_back(self.power.back().copied().unwrap_or(0.0) + sq(x)); if self.power.len() > POWER { self.power.pop_front(); }
        // Signal level: the strongest 30 ms from 0.35 s before the frame being decoded to 0.06 s after it. Short enough to
        // follow fading; the look-ahead means the start of a key-down is judged at the level it is about to reach.
        self.window.push_back(x); self.total.0 += x.0; self.total.1 += x.1;
        if self.window.len() > REF_FRAMES { let o = self.window.pop_front().unwrap(); self.total.0 -= o.0; self.total.1 -= o.1; }
        let p = sq(self.total);
        while self.peaks.back().is_some_and(|b| b.1 <= p) { self.peaks.pop_back(); }
        self.peaks.push_back((self.frames, p));
        while self.peaks.front().is_some_and(|f| f.0 + (LOOK_BACK + LOOK_AHEAD) as u64 <= self.frames) { self.peaks.pop_front(); }
        let w = REF_FRAMES as f64;
        self.level = self.peaks.front().map_or(0.0, |f| f.1);
        let noise = n0.max(self.level / (w * STRONG));
        // A key-down much weaker than the signal has lately been is less believable, but fading may take it down 10 dB.
        self.memory = self.level.max(self.memory * 0.9996);
        let level = self.level.max(self.memory * 0.1) / (w * w);
        self.ahead.push_back(x);
        if self.ahead.len() <= LOOK_AHEAD { return; }
        let x = self.ahead.pop_front().unwrap();
        self.seen = if self.level > self.seen { self.level } else { self.seen * 0.9985 };
        let mut due = false;
        for (i, m) in self.members.iter_mut().enumerate() {
            let moved = m.push(x, noise, level, &self.tree);
            if i == self.active && moved && m.t.is_multiple_of((m.u * 0.5) as usize) { due = true; }
        }
        if due { self.choose(); self.commit(false); }
    }
    /// The speed that explains the last few seconds best, with some reluctance to change.
    fn choose(&mut self) {
        if self.members.len() == 1 { return; }
        let span = (40.0 * self.members[self.active].unit_s).clamp(2.5, 8.0);
        let mut best = (self.active, self.members[self.active].recent(span) + 5.0);
        for (i, m) in self.members.iter().enumerate() { let v = m.recent(span); if v > best.1 { best = (i, v); } }
        if best.0 != self.active && !self.open {
            // Nothing has been shown yet: read it all again at the new speed.
            self.held.clear(); self.evidence = 0.0; self.done_to = (self.last_end.max(0.0) + 0.3 * self.members[best.0].unit_s).max(self.barrier);
        }
        self.active = best.0;
    }
    /// Show the characters that every likely path agrees on.
    fn commit(&mut self, all: bool) {
        let m = &self.members[self.active];
        let nodes = self.tree.parent.len() + 1;
        let t = m.t; let best = m.best[t % H];
        let until = ((self.done_to / FRAME_S) as usize / m.k).max(t.saturating_sub(H - R));
        let mut ends: Vec<(f64, u8, usize, usize)> = vec![(m.idle[t % H], 0, 0, t)];
        if m.pending.1 > 0 { let s = t - m.pending.1; let n = m.src[s % R].1; ends.push((m.pending.0, if n == 0 { 3 } else { 2 }, n as usize, s)); }
        for n in 1..nodes { ends.push((m.m[t % R * nodes + n], 1, n, t)); ends.push((m.g[t % R * nodes + n], 2, n, t)); }
        ends.retain(|e| e.0 > best - 7.0);
        ends.sort_by(|a, b| b.0.total_cmp(&a.0));
        let resting = ends.first().is_some_and(|e| e.1 == 0); ends.truncate(if all { 1 } else { 8 });
        let (mut agreed, mut newest): (Option<Vec<Char>>, Option<f64>) = (None, None);
        for (_, s, n, at) in ends {
            let mut p = m.path(&self.tree, s % 3, n, at, until); p.reverse();
            if newest.is_none() { newest = Some(p.last().map_or(0.0, |c| c.end)); }
            agreed = Some(match agreed {
                None => p,
                Some(a) => { let n = a.iter().zip(&p).take_while(|(x, y)| x.code == y.code && (x.end - y.end).abs() < 0.6 * m.unit_s).count(); let mut a = a; if a.get(n).is_some_and(|c| m.seconds(t) - c.end < 30.0 * m.unit_s) { a.truncate(n); } a },
            });
        }
        let now = m.seconds(t); let unit = m.unit_s; let wait = 2.2 * unit;
        for c in agreed.unwrap_or_default() {
            if c.start < self.done_to - 0.5 * unit || (!all && now < c.end + wait) { continue; }
            self.done_to = c.end + 0.3 * unit;
            self.accept(c, unit);
        }
        // A short over is complete once silence follows it, or the receiver stops.
        // (A long character takes longer than that to send, and is not silence.)
        let silent = self.held.last().map_or(0.0, |l| if resting && newest.unwrap_or(0.0) < l.end + 0.5 * unit { now - l.end } else { 0.0 });
        if !self.open && (all || silent > 7.0 * unit) { self.release(unit); }
        // Nothing but noise followed: forget fragments that never amounted to anything.
        if silent > 14.0 * unit { self.held.clear(); self.evidence = 0.0; }
        // (Not while a letter is under way: a zero and the space before it take 26 units.)
        let idle = resting && newest.unwrap_or(0.0) < self.last_end + 0.5 * unit;
        if self.open && now - self.last_end > if idle { 14.0 } else { 40.0 } * self.unit() { self.open = false; self.evidence = 0.0; }
        let word = self.word_gap();
        // Only when nothing is under way: the next letter may have begun and not yet be finished.
        if !self.spaced && self.held.is_empty() && resting && newest.unwrap_or(0.0) < self.last_end + 0.5 * unit && now - self.last_end > word + 0.7 * unit { self.spaced = true; self.out.push_back(Item::Space); }
    }
    /// Letters are waiting to be confirmed.
    pub fn waiting(&self) -> bool { !self.held.is_empty() && self.evidence > self.gate() }
    /// Several characters of this station were shown, the last not long ago.
    fn trusted(&self) -> bool { self.shown >= 6 && self.now() - self.last_open < 20.0 }
    /// Evidence needed before text is shown: less when this signal was being copied a moment ago.
    fn gate(&self) -> f64 { (if self.trusted() { 13.0 } else { 20.0 }) + (5.0 - self.tuning.sensitivity) * 2.0 }
    /// Mean power per frame between two times, leaving out `trim` seconds at each end.
    fn mean_power(&self, a: f64, b: f64, trim: f64) -> Option<(f64, f64)> {
        let first = self.frames + 1 - self.power.len() as u64;
        let (a, b) = (((a + trim) / FRAME_S).ceil() as u64, ((b - trim) / FRAME_S).floor() as u64);
        if b < a + 2 || a < first + 1 || b > self.frames { return None; }
        Some(((self.power[(b - first) as usize] - self.power[(a - first) as usize]), (b - a) as f64))
    }
    /// How much of the signal is still there in the gaps of a character (see `Char::filled`).
    fn filled(&self, c: &Char, before: f64) -> Option<f64> {
        let sum = |v: Vec<(f64, f64)>| v.into_iter().fold((0.0, 0.0), |s: (f64, f64), x| (s.0 + x.0, s.1 + x.1));
        let unit = self.members[self.active].unit_s; let trim = (0.3 * unit).clamp(0.006, 0.02);
        let on = sum(c.marks.iter().filter_map(|m| self.mean_power(m.0, m.1, trim)).collect());
        let mut gaps: Vec<(f64, f64)> = c.marks.windows(2).map(|w| (w[0].1, w[1].0)).collect();
        gaps.push((before.max(c.start - 3.0 * unit), c.start));
        let off = sum(gaps.into_iter().filter_map(|g| self.mean_power(g.0, g.1, trim)).collect());
        if on.1 == 0.0 || off.1 == 0.0 { return None; }
        let noise = self.n0 * self.passed;
        Some((off.0 / off.1 - noise) / (on.0 / on.1 - noise).max(0.1 * noise))
    }
    fn accept(&mut self, mut c: Char, unit: f64) {
        let before = self.held.last().map_or(self.last_end, |h| h.end);
        c.filled = self.filled(&c, before);
        // After a pause, something far faster than what was being copied: another station, or a dash of one that replies
        // a little off frequency, broken into dots. It has to show what it is like any new signal.
        if self.open && self.lengths.len() >= 8 && c.start - self.last_end > 4.0 * self.unit() {
            let mut p = periods(&c.marks); p.sort_by(f64::total_cmp);
            if p.len() > 1 && p[p.len() / 2] < 0.6 * self.unit() { self.open = false; self.last_open = -1e9; self.shown = 0; self.evidence = 0.0; }
        }
        if self.open {
            self.recent.push_back(c.filled); if self.recent.len() > 10 { self.recent.pop_front(); }
            // It has stopped being Morse (another mode came up on the frequency): say no more until it is again.
            if self.recent.len() >= 6 && (median(self.recent.iter()).is_some_and(|f| f > 0.4) || self.wpm() > FASTEST) { self.open = false; self.last_open = -1e9; self.shown = 0; self.evidence = 0.0; self.recent.clear(); return; }
            // Or it is only guesses now: the station has gone, and this is noise or someone passing.
            self.sureness.push_back(Some(c.margin)); if self.sureness.len() > 10 { self.sureness.pop_front(); }
            if self.sureness.len() >= 8 && median(self.sureness.iter()).is_some_and(|m| m < GUESSES) { self.open = false; self.last_open = -1e9; self.shown = 0; self.evidence = 0.0; self.recent.clear(); return; }
            self.show(c, unit, true); return;
        }
        self.evidence += c.gain;
        self.held.push(c);
        // Text cannot begin with something that is not silent between its key-downs.
        while self.held.first().is_some_and(|h| h.filled.is_some_and(|f| f > FILLED)) || self.held.len() > 24 { self.evidence -= self.held.remove(0).gain; }
        // Digital modes and voices now and then look right for a letter, so a first few must agree.
        let known = self.held.iter().filter(|h| h.filled.is_some()).count();
        // At slow speeds four letters take ten seconds; two that last that long say as much.
        let span = self.held.last().map_or(0.0, |l| l.end) - self.held.first().map_or(0.0, |f| f.start);
        if known >= if self.trusted() { 1 } else if span > 3.5 { 2 } else { 4 } { self.release(unit); }
    }
    /// Show what is held if there is enough of it and it looks like Morse.
    fn release(&mut self, unit: f64) {
        if self.held.is_empty() || self.evidence < self.gate() { return; }
        let known = self.held.iter().filter(|h| h.filled.is_some()).count();
        let sure = self.held.iter().filter(|h| h.text.is_some() && h.margin >= 2.0).count() as f64 / self.held.len() as f64;
        // From a station being copied a moment ago almost anything is believed; out of nowhere, a word or two must be
        // perfect, and one letter is no word.
        let (most, least) = if self.trusted() { (FILLED, 0.0) } else if known < 4 { if self.held.len() < 2 || self.evidence < 1.5 * self.gate() { return; } (0.12, 0.99) } else { (FILLED, 0.6) };
        // Nobody sends this fast: the edges of a stronger signal's keying do.
        let mut units: Vec<f64> = self.held.iter().flat_map(|h| periods(&h.marks)).collect(); units.sort_by(f64::total_cmp);
        if units.len() > 3 && units[units.len() / 2] < 1.2 / FASTEST { return; }
        if sure < least || median(self.held.iter().map(|h| &h.filled)).map_or(least > 0.0, |f| f > most) { return; }
        if !self.trusted() && (self.scraps(unit) || !self.convincing()) { return; }
        self.open = true; self.recent.clear(); self.sureness.clear();
        // All their gaps together say what is a space between words, from the first one on.
        let held = std::mem::take(&mut self.held);
        for w in held.windows(2) { self.learn(w[1].start - w[0].end, unit); }
        for c in held { self.recent.push_back(c.filled); self.show(c, unit, false); }
    }
    /// Each letter is clearly better than the next best reading, and together they leave little doubt. Noise and digital
    /// modes are forced into letters that are near-guesses; a weak station needs a few letters more than a strong one.
    fn convincing(&self) -> bool {
        let m: Vec<Option<f64>> = self.held.iter().map(|h| Some(h.margin.clamp(0.0, 12.0))).collect();
        let (sum, middle) = (m.iter().flatten().sum::<f64>() - 2.0 * (5.0 - self.tuning.sensitivity), median(m.iter()).unwrap_or(0.0));
        // Gaps as silent as the band itself, letter after letter, are proof enough by themselves.
        let gaps: Vec<f64> = self.held.iter().filter_map(|h| h.filled).collect();
        let span = self.held.last().map_or(0.0, |l| l.end) - self.held.first().map_or(0.0, |f| f.start);
        let marks: usize = self.held.iter().map(|h| h.marks.len()).sum();
        let silent = gaps.len() >= if span > 3.5 || marks >= 7 { 2 } else { 4 } && gaps.iter().all(|f| *f < 0.1) && gaps.iter().sum::<f64>() < 0.04 * gaps.len() as f64;
        silent && self.snr_db() > -4.0 || sum >= if middle > 6.3 { 18.0 } else { CONVINCING } && middle >= 3.3
    }
    /// Short letters standing alone (E  T  T  M) are what noise and passing signals make. Words have longer letters, close together.
    fn scraps(&self, unit: f64) -> bool {
        let n = self.held.len(); if n < 2 { return true; }
        let marks: usize = self.held.iter().map(|h| h.marks.len()).sum();
        let alone = self.held.windows(2).filter(|w| w[1].start - w[0].end > 4.8 * unit).count();
        marks < 2 * n && 2 * alone >= n - 1
    }
    fn learn(&mut self, gap: f64, unit: f64) { if gap < 25.0 * unit && gap > 0.0 { self.gaps.push_back(gap); if self.gaps.len() > 12 { self.gaps.pop_front(); } } }
    fn show(&mut self, mut c: Char, unit: f64, learn: bool) {
        c.delay = self.frames as f64 * FRAME_S - c.end;
        let gap = c.start - self.last_end;
        if !self.spaced && gap > self.word_gap() { self.out.push_back(Item::Space); }
        if learn { self.learn(gap, unit); }
        self.lengths.extend(periods(&c.marks));
        if c.marks.len() == 1 { let m = c.marks[0]; self.lengths.push_back((m.1 - m.0) / if m.2 { 3.0 } else { 1.0 }); }
        while self.lengths.len() > 40 { self.lengths.pop_front(); }
        self.marks.extend(c.marks.iter().copied()); if self.marks.len() > 64 { let n = self.marks.len() - 64; self.marks.drain(..n); }
        self.last_end = c.end; self.last_open = c.end; self.shown += 1; self.spaced = false;
        self.out.push_back(Item::Char(c));
    }
    /// Shortest gap taken as a word space. It follows the sender's own letter spacing, so Farnsworth sending is not
    /// split into single letters and close-packed words still separate.
    fn word_gap(&self) -> f64 {
        let u = self.unit();
        let mut v: Vec<f64> = self.gaps.iter().copied().chain([3.0 * u; 2]).collect(); v.sort_by(f64::total_cmp);
        v[v.len() * 2 / 5].max(2.6 * u) * 1.65
    }
    /// The receiver is stopping or the radio is about to transmit: finish the character in progress and show it.
    pub fn flush(&mut self) {
        let n = (8.0 * self.unit() / FRAME_S) as usize + LOOK_AHEAD;
        for _ in 0..n { self.push((0.0, 0.0), self.n0); }
        self.commit(true);
        // What comes after the break is another over: nothing unproven may be carried into it.
        self.held.clear(); self.evidence = 0.0; self.barrier = self.now(); self.done_to = self.barrier;
    }
}
