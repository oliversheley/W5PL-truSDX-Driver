//! CW receiver: finds signals in the audio, follows the chosen one (or several) and decodes them.
//! It takes the radio's 8-bit 7812.5 Hz stream and only listens: nothing here can key the radio.
use crate::cwdec::{Decoder, Item, Tuning, FRAME, FRAME_S};
use std::collections::VecDeque;

pub const RATE: f64 = 7812.5;
/// Spectrum used to find signals and measure noise: 1024 points, 7.6 Hz per bin, every 65 ms.
const N: usize = 1024;
const HOP: usize = 512;
const BIN: f64 = RATE / N as f64;
const ROWS: usize = 32;            // 2.1 s of spectra
/// Audio kept so that a newly chosen signal can be read from before it was chosen.
const HISTORY: usize = (RATE * 12.0) as usize;
/// Look-ahead of the noise blanker, samples (24 ms).
const HOLD: usize = 192;
/// The 8-bit stream cannot carry noise below its own rounding error.
const QUANT: f64 = 1.0 / (128.0 * 128.0 * 12.0);

/// Averaged spectrum of the last two seconds.
struct Finder { buf: Vec<f64>, window: Vec<f64>, tw: Vec<(f32, f32)>, rows: VecDeque<Vec<f32>>, mean: Vec<f64> }
/// A tone that stands out of the noise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak { pub hz: f64, pub ratio: f64, /** Switched on and off, rather than a steady carrier. */ pub keyed: bool }
impl Finder {
    fn new() -> Self {
        Self { buf: Vec::with_capacity(N), window: (0..N).map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / N as f64).cos()).collect(), tw: crate::spectrum::twiddles(N), rows: VecDeque::new(), mean: vec![0.0; N / 2] }
    }
    /// True when there is a new spectrum.
    fn push(&mut self, x: f64) -> bool {
        self.buf.push(x);
        if self.buf.len() < N { return false; }
        let mut re: Vec<f32> = self.buf.iter().zip(&self.window).map(|(a, w)| (a * w) as f32).collect();
        let mut im = vec![0.0f32; N];
        crate::spectrum::fft(&mut re, &mut im, &self.tw);
        // Scaled so that white noise of variance s reads s in every bin.
        let scale = 1.0 / (N as f32 * 0.375);
        self.rows.push_back((0..N / 2).map(|k| (re[k] * re[k] + im[k] * im[k]) * scale).collect());
        if self.rows.len() > ROWS { self.rows.pop_front(); }
        for k in 0..N / 2 { self.mean[k] = self.rows.iter().map(|r| f64::from(r[k])).sum::<f64>() / self.rows.len() as f64; }
        self.buf.drain(..HOP);
        true
    }
    /// Noise variance per sample around a frequency: a low quantile of the nearby bins, so other signals don't count.
    fn noise(&self, hz: f64) -> f64 {
        let c = (hz / BIN).round() as i64;
        let mut v: Vec<f64> = (c - 30..=c + 30).filter(|k| (k - c).abs() > 4 && (8..(N / 2 - 4) as i64).contains(k)).map(|k| self.mean[k as usize]).collect();
        if v.is_empty() { return QUANT; }
        v.sort_by(f64::total_cmp);
        (v[v.len() * 2 / 5] * 1.06).max(QUANT)
    }
    fn peaks(&self, lo: f64, hi: f64) -> Vec<Peak> {
        let mut out = Vec::new();
        if self.rows.len() < 6 { return out; }
        // Averages of few spectra swing widely, so they must stand out further.
        let need = 1.0 + 9.8 / (self.rows.len() as f64).sqrt();
        let (a, b) = (((lo / BIN).ceil() as usize).max(3), ((hi / BIN).floor() as usize).min(N / 2 - 4));
        for k in a..=b {
            let p = self.mean[k];
            if !(p >= self.mean[k - 1] && p > self.mean[k + 1]) { continue; }
            if (k - 3..=k + 3).any(|j| self.mean[j] > p) { continue; }
            let hz0 = k as f64 * BIN;
            let ratio = p / self.noise(hz0);
            if ratio < need { continue; }
            let (l, c, r) = (self.mean[k - 1].max(1e-15).ln(), p.max(1e-15).ln(), self.mean[k + 1].max(1e-15).ln());
            let d = (0.5 * (l - r) / (l - 2.0 * c + r)).clamp(-0.5, 0.5);
            let mut t: Vec<f32> = self.rows.iter().map(|r| r[k]).collect(); t.sort_by(f32::total_cmp);
            out.push(Peak { hz: hz0 + if d.is_finite() { d * BIN } else { 0.0 }, ratio, keyed: f64::from(t[t.len() / 4]) < 0.5 * p });
        }
        out.sort_by(|x, y| y.ratio.total_cmp(&x.ratio));
        out
    }
}

/// One signal: mixed to zero, filtered, decoded, and followed as it drifts.
struct Channel {
    hz: f64, phase: f64, track: bool,
    stage: [(f64, f64); 2], n: usize,
    taps: Vec<f64>, line: VecDeque<(f64, f64)>,
    dec: Decoder, n0: f64,
    // Filtered frames and the tuning they were made with, for measuring the signal's true pitch.
    past: VecDeque<(f64, f64, f64)>, first: u64, pitch: VecDeque<(f64, f64)>,
    started: f64,
    /// When its decoder began, and up to when its text has been shown, in the receiver's time.
    origin: f64, told: f64,
    /// When this decoder was made. Making one means reading seconds of audio again, so it must not happen all the time.
    made: f64,
    /// The last characters decoded and when they ended, for telling an echo of another signal.
    said: VecDeque<(f64, String)>,
}
const PAST: usize = 4096;       // 8 s of frames
impl Channel {
    fn new(hz: f64, bandwidth: f64, track: bool, tuning: Tuning) -> Self {
        let taps = lowpass(bandwidth); let mut dec = Decoder::new(tuning); dec.passed = taps.iter().map(|t| t * t).sum();
        Self { hz, phase: 0.0, track, stage: [(0.0, 0.0); 2], n: 0, taps, line: VecDeque::new(), dec, n0: QUANT, past: VecDeque::new(), first: 0, pitch: VecDeque::new(), started: 0.0, origin: 0.0, told: -1e9, made: 0.0, said: VecDeque::new() }
    }
    /// Up to when its text has been shown: a new decoder for the same signal must not read that again.
    fn told(&self) -> f64 { self.told.max(self.origin + self.dec.now() - self.dec.quiet_for()) }
    /// Seconds since its text last grew, whichever decoder read it.
    fn quiet(&self, now: f64) -> f64 { now - self.told() }
    fn note(&mut self, item: &Item) { if let Item::Char(c) = item { self.said.push_back((self.origin + c.end, c.code.clone())); if self.said.len() > 40 { self.said.pop_front(); } } }
    /// It says the same at the same moments as a stronger one: hum on a transmitter, or an overloaded receiver, not a station.
    fn echoes(&self, of: &Channel) -> bool {
        let n = self.said.len().min(8);
        let marks: usize = self.said.iter().rev().take(n).map(|a| a.1.len()).sum();
        n >= 2 && marks >= 6 && self.dec.snr_db() + 6.0 < of.dec.snr_db() && self.said.iter().rev().take(n).filter(|a| of.said.iter().any(|b| a.1 == b.1 && (a.0 - b.0).abs() < 0.06)).count() * 4 >= n * 3
    }
    fn delay(&self) -> f64 { self.taps.len() as f64 / 2.0 }
    fn push(&mut self, x: f64) {
        let (s, c) = self.phase.sin_cos();
        self.phase += std::f64::consts::TAU * self.hz / RATE; if self.phase > std::f64::consts::TAU { self.phase -= std::f64::consts::TAU; }
        // A triangle over two frames: its nulls fall where other tones would fold onto this one.
        let w = (self.n as f64 + 0.5) / FRAME as f64;
        let v = (x * c, -x * s);
        self.stage[0].0 += v.0 * (1.0 - w); self.stage[0].1 += v.1 * (1.0 - w); self.stage[1].0 += v.0 * w; self.stage[1].1 += v.1 * w;
        self.n += 1;
        if self.n < FRAME { return; }
        self.n = 0;
        let f = self.stage[0]; self.stage = [self.stage[1], (0.0, 0.0)];
        self.line.push_back(f); if self.line.len() > self.taps.len() { self.line.pop_front(); }
        if self.line.len() < self.taps.len() { return; }
        let y = self.line.iter().zip(&self.taps).fold((0.0, 0.0), |a, (z, t)| (a.0 + z.0 * t, a.1 + z.1 * t));
        self.past.push_back((y.0, y.1, self.hz)); if self.past.len() > PAST { self.past.pop_front(); self.first += 1; }
        self.dec.push(y, self.n0 * FRAME as f64);
        if self.track && !self.dec.marks.is_empty() { self.follow(); }
    }
    /// How far off the tuning is, from the phase of the last 0.1 s, if that is clearly a tone. A station that replies
    /// a few Hz away is caught on its first element, long before an averaged spectrum shows it.
    fn offset(&self) -> Option<f64> {
        const LAG: usize = 8;
        let n = self.past.len(); if n < 60 { return None; }
        let (mut re, mut im, mut p) = (0.0, 0.0, 0.0);
        for i in n - 50..n { let (a, b) = (self.past[i], self.past[i - LAG]); if a.2 != b.2 { return None; } re += a.0 * b.0 + a.1 * b.1; im += a.1 * b.0 - a.0 * b.1; p += a.0 * a.0 + a.1 * a.1; }
        (p > 50.0 * 12.0 * self.n0 * FRAME as f64 && re.hypot(im) > 0.7 * p).then(|| im.atan2(re) / (std::f64::consts::TAU * LAG as f64 * FRAME_S))
    }
    /// Measure the pitch of the key-downs just decoded from how their phase turns, and move to it.
    fn follow(&mut self) {
        for (a, b, dash) in std::mem::take(&mut self.dec.marks) {
            let (a, b) = ((a / FRAME_S) as u64, (b / FRAME_S) as u64);
            if a < self.first || b > self.first + self.past.len() as u64 || b <= a + 3 { continue; }
            let parts = if dash { 3 } else { 2 };
            let len = (b - a) as usize / parts;
            let sum = |i: usize| (0..len).fold((0.0, 0.0), |s: (f64, f64), j| { let p = self.past[(a - self.first) as usize + i * len + j]; (s.0 + p.0, s.1 + p.1) });
            let pieces: Vec<(f64, f64)> = (0..parts).map(sum).collect();
            let (re, im) = pieces.windows(2).fold((0.0, 0.0), |s, w| (s.0 + w[1].0 * w[0].0 + w[1].1 * w[0].1, s.1 + w[1].1 * w[0].0 - w[1].0 * w[0].1));
            let off = im.atan2(re) / (std::f64::consts::TAU * len as f64 * FRAME_S);
            let strength = (re.hypot(im) / (self.n0 * FRAME as f64 * len as f64)).min(50.0) * len as f64;
            self.pitch.push_back((self.past[(a - self.first) as usize].2 + off, strength));
            if self.pitch.len() > 12 { self.pitch.pop_front(); }
        }
        if self.pitch.len() < 3 { return; }
        let w: f64 = self.pitch.iter().map(|p| p.1).sum();
        let f = self.pitch.iter().map(|p| p.0 * p.1).sum::<f64>() / w;
        self.hz += (f - self.hz).clamp(-4.0, 4.0);
    }
}
/// Low-pass for the decoder's bandwidth, at the frame rate (488 Hz): a windowed sinc, unity gain at zero.
fn lowpass(bandwidth: f64) -> Vec<f64> {
    let rate = RATE / FRAME as f64;
    let fc = (bandwidth / 2.0).clamp(15.0, 220.0) / rate;
    let half = ((1.6 / (bandwidth / rate)).ceil() as i64).clamp(4, 40);
    let mut t: Vec<f64> = (-half..=half).map(|i| { let a = std::f64::consts::TAU * fc * i as f64;
        (if i == 0 { 1.0 } else { a.sin() / a }) * (0.54 + 0.46 * (std::f64::consts::PI * i as f64 / (half as f64 + 1.0)).cos()) }).collect();
    let s: f64 = t.iter().sum(); for v in &mut t { *v /= s; } t
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    /// Fixed tone, or None to find one.
    pub tone: Option<f64>,
    /// Follow drift.
    pub track: bool,
    /// Decoder filter width, Hz.
    pub bandwidth: f64,
    pub wpm: Option<f64>, pub sensitivity: f64,
    /// Range searched for signals.
    pub lo: f64, pub hi: f64,
    /// Other signals decoded besides the selected one (0 to 8).
    pub others: usize,
}
impl Default for Config { fn default() -> Self { Self { tone: None, track: true, bandwidth: 120.0, wpm: None, sensitivity: 5.0, lo: 300.0, hi: 1200.0, others: 0 } } }

/// Something decoded: which signal (0 is the selected one), and what.
#[derive(Clone, Debug)]
pub struct Event { pub id: u32, pub item: Item }
/// What the app shows about a signal.
#[derive(Clone, Debug)]
pub struct View { pub id: u32, pub hz: f64, pub wpm: f64, pub snr_db: f64, pub copying: bool, pub present: bool, pub quiet_s: f64 }
impl View { /** Something has been copied from it, so its speed is a measurement. */ pub fn heard(&self) -> bool { self.quiet_s < 1e6 } }

pub struct Receiver {
    cfg: Config, finder: Finder, hist: VecDeque<f32>, main: Option<Channel>, others: Vec<(u32, Channel)>, next_id: u32,
    block: (f64, usize), levels: VecDeque<f64>, last_blocks: (f64, f64), held: VecDeque<f64>, limit: f64,
    peaks: Vec<Peak>, tried: Vec<(f64, f64)>, echoes: Vec<(f64, f64)>, samples: u64, out: Vec<Event>,
    /// Samples clipped by the noise blanker.
    pub blanked: u64,
}
impl Receiver {
    pub fn new(cfg: Config) -> Self {
        let mut r = Self { cfg, finder: Finder::new(), hist: VecDeque::with_capacity(HISTORY), main: None, others: Vec::new(), next_id: 1, block: (0.0, 0), levels: VecDeque::new(), last_blocks: (0.0, 0.0), held: VecDeque::new(), limit: f64::MAX, peaks: Vec::new(), tried: Vec::new(), echoes: Vec::new(), samples: 0, out: Vec::new(), blanked: 0 };
        if let Some(hz) = cfg.tone { r.tune(hz, 0.0); }
        r
    }
    pub fn config(&self) -> &Config { &self.cfg }
    fn tuning(&self) -> Tuning { Tuning { wpm: self.cfg.wpm, sensitivity: self.cfg.sensitivity } }
    fn now(&self) -> f64 { self.samples as f64 / RATE }
    /// Change settings; the signal in hand is kept unless the change is about it.
    pub fn configure(&mut self, cfg: Config) {
        let old = std::mem::replace(&mut self.cfg, cfg);
        if let Some(m) = self.main.as_mut() { m.track = cfg.track; m.dec.set_sensitivity(cfg.sensitivity); }
        let remake = old.wpm != cfg.wpm || old.bandwidth != cfg.bandwidth;
        if cfg.tone != old.tone || remake {
            match cfg.tone.or_else(|| self.main.as_ref().map(|m| m.hz)) { Some(hz) if cfg.tone.is_some() || remake => self.tune(hz, if cfg.tone != old.tone { 10.0 } else { 0.0 }), _ => {} }
        }
        if cfg.others == 0 { self.others.clear(); }
    }
    /// Listen to `hz`, first reading the last `back` seconds already received. With tracking on, a click near a
    /// signal lands on it.
    fn tune(&mut self, hz: f64, back: f64) {
        let mut hz = hz;
        if self.cfg.track { if let Some(p) = self.peaks.iter().filter(|p| (p.hz - hz).abs() < 25.0).min_by(|a, b| (a.hz - hz).abs().total_cmp(&(b.hz - hz).abs())) { hz = p.hz; } }
        self.others.retain(|(_, c)| (c.hz - hz).abs() > 30.0);
        let c = self.open(hz, back, self.cfg.track);
        self.main = Some(c);
    }
    fn open(&self, hz: f64, back: f64, track: bool) -> Channel { let mut c = self.make(hz, track); if let Some(m) = self.main.as_ref().filter(|m| (m.hz - hz).abs() < 30.0) { c.told = m.told(); } self.catch_up(&mut c, back); c }
    fn make(&self, hz: f64, track: bool) -> Channel {
        let mut c = Channel::new(hz, self.cfg.bandwidth, track, self.tuning());
        c.n0 = if self.finder.rows.is_empty() { 0.01 } else { self.finder.noise(hz) };
        c.started = self.now(); c.origin = self.now(); c.made = self.now();
        c
    }
    /// Read the last `back` seconds already received.
    fn catch_up(&self, c: &mut Channel, back: f64) {
        let n = ((back.min(self.now() - c.told).max(0.0) * RATE) as usize).min(self.hist.len());
        c.origin = self.now() - n as f64 / RATE;
        for i in self.hist.len() - n..self.hist.len() { c.push(f64::from(self.hist[i])); }
    }
    /// Forget everything about the current signal and start again.
    pub fn reset(&mut self) {
        self.others.clear(); self.hist.clear();
        match self.cfg.tone { Some(hz) => self.tune(hz, 0.0), None => self.main = None }
    }
    /// The dial moved up by `by` Hz. Sound from before it says nothing about what comes now. A station being copied that
    /// is still in range has only changed its pitch and is followed there. True if so; otherwise it is a fresh start.
    pub fn moved(&mut self, by: f64) -> bool {
        self.flush(); self.held.clear(); self.levels.clear(); self.block = (0.0, 0); self.last_blocks = (0.0, 0.0);
        self.finder = Finder::new(); self.peaks.clear(); self.tried.clear(); self.echoes.clear();
        let now = self.now();
        let same = self.main.as_ref().filter(|m| self.cfg.tone.is_none() && m.quiet(now) < 20.0 && (self.cfg.lo..=self.cfg.hi).contains(&(m.hz - by))).map(|m| (m.hz - by, m.dec.spacing()));
        self.reset();
        if let Some((hz, spacing)) = &same { let mut c = self.make(*hz, self.cfg.track); c.dec.expect_spacing(spacing.clone()); c.told = now; self.main = Some(c); }
        same.is_some()
    }
    /// The audio is about to stop (transmitting, or the source ended): print what is in hand.
    pub fn flush(&mut self) {
        for x in std::mem::take(&mut self.held) { self.receive(x); }
        if let Some(m) = self.main.as_mut() { m.dec.flush(); }
        for (_, c) in &mut self.others { c.dec.flush(); }
        self.collect();
        self.finder.buf.clear(); self.hist.clear();
    }
    pub fn push(&mut self, bytes: &[u8]) { for &b in bytes { self.sample((f64::from(b) - 128.0) / 128.0); } self.collect(); }
    fn sample(&mut self, x: f64) {
        self.samples += 1;
        // Blanker: nothing may exceed three times the level the audio has held for 24 ms or more in the last 2.5 s. A
        // tone lasts that long and a static crash doesn't. The audio is held back by those 24 ms, so that the first
        // element of a strong signal is not taken for a crash.
        self.block.0 += x * x; self.block.1 += 1;
        if self.block.1 == HOLD / 3 {
            let rms = (self.block.0 / self.block.1 as f64).sqrt(); self.block = (0.0, 0);
            self.levels.push_back(rms.min(self.last_blocks.0).min(self.last_blocks.1)); self.last_blocks = (self.last_blocks.1, rms); if self.levels.len() > 305 { self.levels.pop_front(); }
            self.limit = (self.levels.iter().copied().fold(0.0, f64::max) * 3.0).max(0.02);
        }
        self.held.push_back(x); if self.held.len() <= HOLD { return; }
        let x = self.held.pop_front().unwrap_or(0.0);
        self.receive(x);
    }
    fn receive(&mut self, x: f64) {
        let y = x.clamp(-self.limit, self.limit); if y != x { self.blanked += 1; }
        if self.hist.len() == HISTORY { self.hist.pop_front(); }
        self.hist.push_back(y as f32);
        if let Some(m) = self.main.as_mut() { m.push(y); }
        for (_, c) in &mut self.others { c.push(y); }
        if self.finder.push(y) { self.survey(); }
    }
    /// After each spectrum: refresh the noise, find signals, and decide what to listen to.
    fn survey(&mut self) {
        self.peaks = self.finder.peaks(self.cfg.lo, self.cfg.hi);
        if let Some(m) = self.main.as_mut() { m.n0 = self.finder.noise(m.hz); }
        for (_, c) in &mut self.others { c.n0 = self.finder.noise(c.hz); }
        let now = self.now();
        // Someone new after a pause: tune to them exactly, and read from where the pause began.
        if self.cfg.track { if let Some((hz, quiet)) = self.main.as_ref().filter(|m| m.dec.paused()).and_then(|m| m.offset().filter(|o| o.abs() > 3.5 && o.abs() < 30.0 && self.cfg.tone.is_none_or(|t| (m.hz + o - t).abs() < 45.0)).map(|o| (m.hz + o, m.dec.quiet_for()))) {
            let since = self.main.as_ref().map_or(now, |m| m.started);
            let spacing = self.main.as_ref().map(|m| m.dec.spacing()).unwrap_or_default();
            let mut c = self.make(hz, true); c.dec.expect_spacing(spacing); c.told = self.finish(); self.catch_up(&mut c, (quiet - 0.15).clamp(0.3, 4.0)); c.started = since; self.main = Some(c);
        } }
        if self.cfg.tone.is_none() {
            // Keep a signal while it is being copied and for a while after, however strong its neighbours are.
            // Until something has been copied the tuning is only a guess, and is improved as the signal becomes clearer.
            let guess = self.main.as_ref().filter(|m| m.quiet(now) > 1e6 && !(m.dec.waiting() && now - m.started < 15.0) && now - m.made > match now - m.started { t if t < 2.0 => 0.5, t if t < 8.0 => 2.0, _ => 8.0 }).map(|m| m.hz);
            if let Some(hz) = guess { if let Some(p) = self.peaks.iter().find(|p| (p.hz - hz).abs() < 20.0 && (p.hz - hz).abs() > 2.5).copied() { let since = self.main.as_ref().map_or(now, |m| m.started); self.main = Some(self.open(p.hz, 4.0, self.cfg.track)); if let Some(m) = self.main.as_mut() { m.started = since; } } }
            let busy = self.main.as_ref().is_some_and(|m| m.quiet(now) < 10.0 || (m.dec.waiting() && now - m.started < 15.0) || (now - m.started < 6.0 && self.peaks.iter().any(|p| (p.hz - m.hz).abs() < 20.0)));
            if !busy && self.main.as_ref().is_none_or(|m| now - m.made > 1.0) {
                // Listened to for a while without a word: it may be another mode, so let the others have a turn.
                self.tried.retain(|t| now - t.1 < 40.0);
                if let Some(m) = self.main.as_ref().filter(|m| now - m.started > 7.0 && m.quiet(now) > 10.0) { let hz = m.hz; self.tried.retain(|t| (t.0 - hz).abs() > 20.0); self.tried.push((hz, now)); }
                let fresh = |p: &&Peak| self.tried.iter().all(|t| (t.0 - p.hz).abs() > 20.0);
                let pick = self.peaks.iter().filter(|p| p.keyed && !self.click(p)).find(fresh).or(self.peaks.iter().find(|p| p.keyed)).or(self.peaks.first()).copied();
                if let Some(p) = pick { if self.main.as_ref().is_none_or(|m| (m.hz - p.hz).abs() > 20.0) { self.main = Some(self.open(p.hz, 4.0, self.cfg.track)); } }
            }
        }
        if self.cfg.others > 0 {
            let main = self.main.as_ref().map(|m| m.hz);
            // Let go of stations that have stopped, drifted onto another, or were never CW.
            self.others.retain(|(_, c)| c.dec.quiet_for() < 30.0 || now - c.started < 8.0);
            let clicks: Vec<f64> = self.peaks.iter().filter(|p| self.click(p)).map(|p| p.hz).collect();
            self.others.retain(|(_, c)| !clicks.iter().any(|hz| (hz - c.hz).abs() < 12.0));
            self.others.retain(|(_, c)| main.is_none_or(|m| (m - c.hz).abs() > 30.0));
            let mut i = 0; while i < self.others.len() { let hz = self.others[i].1.hz; if self.others[..i].iter().any(|(_, c)| (c.hz - hz).abs() < 25.0) { self.others.remove(i); } else { i += 1; } }
            self.echoes.retain(|e| now - e.1 < 60.0);
            // At most one new decoder per survey, so the work is spread out and the main signal is never held up.
            if self.others.len() < self.cfg.others.min(MAX_OTHERS) && self.others.last().is_none_or(|(_, c)| now - c.made > 0.5) {
                let free = |hz: f64| main.is_none_or(|m| (m - hz).abs() > 40.0) && self.others.iter().all(|(_, c)| (c.hz - hz).abs() > 40.0);
                if let Some(p) = self.peaks.iter().find(|p| p.keyed && p.ratio > 4.0 && free(p.hz) && !self.click(p) && self.echoes.iter().all(|e| (e.0 - p.hz).abs() > 15.0)).copied() {
                    let id = self.next_id; self.next_id += 1;
                    let c = self.open(p.hz, 2.0, true); self.others.push((id, c));
                }
            }
        }
    }
    /// Print the last letter of the station being left, which may still be waiting for the gap after it, but nothing of
    /// the one that has just begun. Returns up to when its text has been shown.
    fn finish(&mut self) -> f64 {
        self.collect();
        let Some(m) = self.main.as_mut() else { return -1e9 };
        let (mut told, now) = (m.told(), m.dec.now());
        m.dec.flush();
        while let Some(item) = m.dec.next() {
            if let Item::Char(c) = &item {
                // After a pause, a letter that is hardly better than another is the newcomer's, heard off frequency.
                let late = m.origin + c.start - told > 4.0 * m.dec.unit();
                if c.end > now - 0.1 || (late && c.margin < 3.0) { break; }
                told = m.origin + c.end;
            }
            self.out.push(Event { id: 0, item });
        }
        told
    }
    /// The key clicks of a much stronger signal close by, rather than a station.
    fn click(&self, p: &Peak) -> bool { self.peaks.iter().any(|q| (q.hz - p.hz).abs() < 120.0 && q.ratio > 30.0 * p.ratio) }
    fn collect(&mut self) {
        if let Some(m) = self.main.as_mut() { let wait = m.delay() * FRAME_S + HOLD as f64 / RATE; while let Some(mut item) = m.dec.next() { if let Item::Char(c) = &mut item { c.delay += wait; } m.note(&item); self.out.push(Event { id: 0, item }); } }
        let now = self.now(); let (main, out, echoes) = (self.main.as_ref(), &mut self.out, &mut self.echoes);
        self.others.retain_mut(|(id, c)| {
            let from = out.len(); while let Some(item) = c.dec.next() { c.note(&item); out.push(Event { id: *id, item }); }
            let Some(m) = main.filter(|m| out.len() > from && c.echoes(m)) else { return true };
            // Hum makes one on either side.
            out.truncate(from); echoes.extend([(c.hz, now), (2.0 * m.hz - c.hz, now)]); false
        });
    }
    pub fn take(&mut self) -> Vec<Event> { std::mem::take(&mut self.out) }
    fn view(&self, id: u32, c: &Channel) -> View {
        View { id, hz: c.hz, wpm: c.dec.wpm(), snr_db: c.dec.snr_db(), copying: c.dec.copying(), present: self.peaks.iter().any(|p| (p.hz - c.hz).abs() < 15.0), quiet_s: c.quiet(self.now()).max(0.0) }
    }
    /// The selected signal, if there is one.
    pub fn selected(&self) -> Option<View> { self.main.as_ref().map(|m| self.view(0, m)) }
    pub fn nearby(&self) -> Vec<View> { self.others.iter().map(|(id, c)| self.view(*id, c)).collect() }
    pub fn peaks(&self) -> &[Peak] { &self.peaks }
    /// Seconds the decoder's filters hold back.
    pub fn filter_delay(&self) -> f64 { self.main.as_ref().map_or(0.0, |m| m.delay() * FRAME_S) }
}
pub const MAX_OTHERS: usize = 8;
