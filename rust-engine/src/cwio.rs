//! The CW Messenger's receive side as the app sees it: text commands in, one-line JSON out. The live engine feeds it
//! radio audio and the practice lab feeds it simulated or recorded audio; both speak the same lines.
//!   TRUSDX_CWM   new text and the state of the decoder
//!   TRUSDX_CWF   a waterfall row: {"lo":Hz,"step":Hz,"bins":"base64"}, a byte being (dBFS + 120) * 2
//!   TRUSDX_CWQ   what the selected station's text says (callsign, report, name...), when that changes
use crate::cwdec::Item;
use crate::cwrx::{Config, Event, Receiver, RATE};
use crate::jsonl::{json_num, json_opt, json_str};
use crate::qso;
use std::time::{Duration, Instant};

/// Shown for a code that is no character; the dots and dashes come with it.
pub const UNKNOWN: char = '▯';
/// A reading this close to another is marked as doubtful. Measured (cw_bench sure): in fading and noise 14-37% of the
/// characters below it are wrong, and about 2% of those above.
const DOUBTFUL: f64 = 2.0;

pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 { out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }); }
    }
    out
}

/// `key=value` words of a command.
pub fn words(args: &str) -> impl Iterator<Item = (&str, &str)> { args.split_whitespace().map(|w| w.split_once('=').unwrap_or((w, ""))) }
pub fn number(v: &str, lo: f64, hi: f64, what: &str) -> Result<f64, String> {
    v.parse::<f64>().ok().filter(|x| (lo..=hi).contains(x)).ok_or_else(|| format!("{what} must be {lo} to {hi}"))
}

struct Waterfall { n: usize, every: usize, buf: Vec<f32>, since: usize, tw: Vec<(f32, f32)>, window: Vec<f32>, lo: f64, hi: f64 }
impl Waterfall {
    fn new(n: usize, ms: f64, lo: f64, hi: f64) -> Self {
        Self { n, every: ((ms * RATE / 1000.0) as usize).max(1), buf: Vec::new(), since: 0, tw: crate::spectrum::twiddles(n), window: (0..n).map(|i| (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos()) as f32).collect(), lo, hi }
    }
    fn push(&mut self, bytes: &[u8], out: &mut Vec<String>) {
        for &b in bytes {
            self.buf.push((f32::from(b) - 128.0) / 128.0); self.since += 1;
            if self.since < self.every || self.buf.len() < self.n { continue; }
            self.since = 0;
            let from = self.buf.len() - self.n; self.buf.drain(..from);
            let mut re: Vec<f32> = self.buf.iter().zip(&self.window).map(|(a, w)| a * w).collect(); let mut im = vec![0.0; self.n];
            crate::spectrum::fft(&mut re, &mut im, &self.tw);
            let step = RATE / self.n as f64;
            let (a, z) = ((self.lo / step).floor() as usize, ((self.hi / step).ceil() as usize).min(self.n / 2 - 1));
            // A full-scale sine reads 0 dB.
            let k = 16.0 / (self.n as f32 * self.n as f32);
            let bins: Vec<u8> = (a..=z).map(|i| { let p = (re[i] * re[i] + im[i] * im[i]) * k; ((10.0 * p.max(1e-13).log10() + 120.0) * 2.0).clamp(0.0, 255.0) as u8 }).collect();
            out.push(format!("TRUSDX_CWF {{\"lo\":{:.3},\"step\":{:.5},\"bins\":\"{}\"}}", a as f64 * step, step, base64(&bins)));
        }
    }
}

pub struct Console {
    rx: Receiver, fall: Option<Waterfall>, size: usize, ms: f64,
    mycall: String, heard: String, facts: qso::Facts, lines: Vec<String>,
    since: usize, paused: bool, fresh: bool,
    busy: Duration, samples: u64, load: f64, latency: (f64, u32),
    /// Audio that arrived faster than it could be decoded and was dropped, bytes.
    pub dropped: u64,
}
impl Default for Console { fn default() -> Self { Self::new() } }
impl Console {
    pub fn new() -> Self {
        let cfg = Config::default();
        Self { rx: Receiver::new(cfg), fall: None, size: 2048, ms: 100.0, mycall: String::new(), heard: String::new(), facts: qso::Facts::default(), lines: Vec::new(), since: 0, paused: false, fresh: false, busy: Duration::ZERO, samples: 0, load: 0.0, latency: (0.0, 0), dropped: 0 }
    }
    /// Settings, any number at once: tone=HZ|auto track=0|1 bw=HZ wpm=N|auto sens=0..10 lo=HZ hi=HZ others=0..8
    /// fft=1024|2048|4096 row=MS fall=0|1 mycall=CALL; or `reset`.
    pub fn command(&mut self, args: &str) -> Result<(), String> {
        let mut c = *self.rx.config(); let mut fall = self.fall.is_some(); let mut reset = false; let mut my = None;
        let (mut size, mut ms) = (self.size, self.ms);
        for (k, v) in words(args) {
            match k {
                "tone" => c.tone = if v == "auto" { None } else { Some(number(v, 150.0, 3000.0, "tone")?) },
                "track" => c.track = v == "1",
                "bw" => c.bandwidth = number(v, 40.0, 500.0, "bandwidth")?,
                "wpm" => c.wpm = if v == "auto" { None } else { Some(number(v, 4.0, 60.0, "speed")?) },
                "sens" => c.sensitivity = number(v, 0.0, 10.0, "sensitivity")?,
                "lo" => c.lo = number(v, 100.0, 3000.0, "range")?,
                "hi" => c.hi = number(v, 200.0, 3400.0, "range")?,
                "others" => c.others = number(v, 0.0, crate::cwrx::MAX_OTHERS as f64, "signals")? as usize,
                "fft" => size = match v { "1024" => 1024, "2048" => 2048, "4096" => 4096, _ => return Err("FFT size must be 1024, 2048 or 4096".into()) },
                "row" => ms = number(v, 40.0, 1000.0, "row time")?,
                "fall" => fall = v == "1",
                "mycall" => my = Some(v.to_ascii_uppercase()),
                "reset" => reset = true,
                _ => return Err(format!("unknown setting {k}")),
            }
        }
        if c.hi < c.lo + 100.0 { return Err("the range must cover at least 100 Hz".into()); }
        let old = *self.rx.config();
        if c.tone != old.tone && c.tone.is_some() { self.forget(); }
        self.rx.configure(c);
        if reset { self.rx.reset(); self.forget(); }
        if let Some(m) = my { self.mycall = m; }
        if (fall, size, ms, c.lo, c.hi) != (self.fall.is_some(), self.size, self.ms, old.lo, old.hi) { self.fall = fall.then(|| Waterfall::new(size, ms, c.lo, c.hi)); }
        self.size = size; self.ms = ms;
        Ok(())
    }
    fn forget(&mut self) { self.heard.clear(); self.facts = qso::Facts::default(); }
    pub fn push(&mut self, bytes: &[u8]) {
        let t = Instant::now(); self.paused = false;
        self.rx.push(bytes);
        if let Some(f) = self.fall.as_mut() { f.push(bytes, &mut self.lines); }
        self.samples += bytes.len() as u64; self.since += bytes.len();
        let ev = self.rx.take();
        let used = t.elapsed(); self.busy += used;
        if self.samples as f64 > 2.0 * RATE { self.load = self.busy.as_secs_f64() / (self.samples as f64 / RATE); self.busy = Duration::ZERO; self.samples = 0; }
        if !ev.is_empty() || self.since as f64 >= 0.2 * RATE { self.report(ev); }
    }
    /// The audio stops here (transmitting, or a recording ended): print what is in hand.
    pub fn flush(&mut self) { if self.paused { return; } self.paused = true; self.rx.flush(); let ev = self.rx.take(); self.report(ev); }
    /// The dial moved by this many Hz, or None for another receiver altogether. What was in hand is printed first; then,
    /// unless it is still the same station, a new line begins.
    pub fn moved(&mut self, by: Option<f64>) {
        self.flush();
        if !self.rx.moved(by.unwrap_or(1e9)) { self.rx.take(); self.forget(); self.fresh = true; self.report(Vec::new()); }
    }
    pub fn take(&mut self) -> Vec<String> { std::mem::take(&mut self.lines) }
    fn report(&mut self, events: Vec<Event>) {
        self.since = 0;
        let mut out = Vec::new(); let mut news = false;
        for e in events {
            let (text, sure, code) = match &e.item {
                Item::Space => (" ".to_string(), true, String::new()),
                Item::Char(c) => { if e.id == 0 { self.latency.0 += (c.delay - self.latency.0) * if self.latency.1 < 20 { 1.0 / f64::from(self.latency.1 + 1) } else { 0.05 }; self.latency.1 += 1; }
                    (c.text.map_or(UNKNOWN.to_string(), str::to_string), c.margin >= DOUBTFUL && c.text.is_some(), c.code.clone()) },
            };
            if e.id == 0 { self.heard.push_str(&text); news = true; }
            out.push(format!("{{\"id\":{},\"t\":{},\"sure\":{sure},\"code\":{}}}", e.id, json_str(&text), json_str(&code)));
        }
        let n1 = |v: f64| json_num((v * 10.0).round() / 10.0);
        let view = |v: &crate::cwrx::View| format!("{{\"id\":{},\"hz\":{},\"wpm\":{},\"snr\":{},\"copying\":{},\"present\":{},\"quiet\":{}}}", v.id, n1(v.hz), if v.heard() { n1(v.wpm) } else { "null".into() }, n1(v.snr_db.clamp(-40.0, 60.0)), v.copying, v.present, n1(v.quiet_s.min(9999.0)));
        let c = self.rx.config(); let sel = self.rx.selected();
        let state = match &sel { Some(v) if v.copying => "decoding", Some(v) if v.present => "acquiring", _ => "receiving" };
        self.lines.push(format!("TRUSDX_CWM {{\"fresh\":{},\"text\":[{}],\"state\":\"{state}\",\"signal\":{},\"others\":[{}],\"tone\":{},\"track\":{},\"bw\":{},\"fixed_wpm\":{},\"sens\":{},\"lo\":{},\"hi\":{},\"load\":{:.4},\"latency\":{:.3},\"dropped\":{},\"blanked\":{}}}",
            std::mem::take(&mut self.fresh), out.join(","), json_opt(sel.as_ref().map(view)), self.rx.nearby().iter().map(view).collect::<Vec<_>>().join(","), json_opt(c.tone), c.track, c.bandwidth, json_opt(c.wpm), c.sensitivity, c.lo, c.hi, self.load, self.latency.0, self.dropped, self.rx.blanked));
        if news {
            // Only recent text counts; whole words, so cut at a space.
            if self.heard.len() > 900 { let at = self.heard.char_indices().map(|(i, _)| i).find(|i| *i >= self.heard.len() - 600 && self.heard[*i..].starts_with(' ')).unwrap_or(0); self.heard.drain(..at); }
            // The last word may not be finished: it counts once a space follows.
            let end = self.heard.rfind(' ').unwrap_or(0);
            let f = qso::analyse(&self.heard[..end], &self.mycall);
            if f != self.facts { self.lines.push(facts_json(&f)); self.facts = f; }
        }
        if self.lines.len() > 400 { let n = self.lines.len() - 400; self.lines.drain(..n); }
    }
}
fn facts_json(f: &qso::Facts) -> String {
    let s = |v: &Option<String>| json_opt(v.as_deref().map(json_str));
    format!("TRUSDX_CWQ {{\"call\":{},\"calls\":[{}],\"cq\":{},\"to_me\":{},\"ending\":{},\"rst\":{},\"name\":{},\"qth\":{},\"grid\":{}}}", s(&f.call), f.calls.iter().map(|c| json_str(c)).collect::<Vec<_>>().join(","), f.cq, f.to_me, f.ending, s(&f.rst), s(&f.name), s(&f.qth), s(&f.grid))
}

#[cfg(test)]
mod tests {
    use super::*; use crate::cwsim::{render, Channel, Signal};
    #[test] fn a_new_frequency_is_a_new_line() {
        let hear = |c: &mut Console, t: &str, hz: f64| { let mut v = Vec::new(); for b in render(&Channel { signals: vec![Signal { text: t.into(), tone_hz: hz, ..Default::default() }], ..Default::default() }, 0.2).chunks(160) { c.push(b); v.extend(c.take()); } v };
        let said = |l: &[String]| l.iter().filter(|l| l.starts_with("TRUSDX_CWM")).flat_map(|l| l.split("\"id\":0,\"t\":\"").skip(1).map(|p| p.split('"').next().unwrap().to_string()).collect::<Vec<_>>()).collect::<String>();
        let fresh = |l: &[String]| l.iter().filter(|l| l.contains("\"fresh\":true")).count();
        let mut c = Console::new(); c.command("mycall=N0XYZ").unwrap();
        let mut a = hear(&mut c, "CQ CQ DE K0ABC K0ABC", 600.0); c.moved(Some(3000.0)); a.extend(c.take());
        // The last word is printed first, and nothing of it after the new line begins.
        assert_eq!((said(&a).trim(), fresh(&a)), ("CQ CQ DE K0ABC K0ABC", 1)); assert!(a.last().unwrap().contains("\"fresh\":true,\"text\":[]"), "{:?}", a.last());
        let mut b = hear(&mut c, "CQ CQ DE G4XYZ G4XYZ", 700.0); c.flush(); b.extend(c.take());
        assert_eq!((said(&b).trim(), fresh(&b)), ("CQ CQ DE G4XYZ G4XYZ", 0)); let q = b.iter().rfind(|l| l.starts_with("TRUSDX_CWQ")).unwrap(); assert!(q.contains("G4XYZ") && !q.contains("K0ABC"), "{q}");
        // A nudge of the dial: the same station at another pitch, on the same line.
        c.moved(Some(100.0)); let mut d = hear(&mut c, "UR RST 579 579", 600.0); c.flush(); d.extend(c.take());
        assert_eq!((said(&d).trim(), fresh(&d)), ("UR RST 579 579", 0));
        c.moved(None); assert_eq!(fresh(&c.take()), 1);      // another receiver
    }
    #[test] fn lines_for_the_app() {
        let mut c = Console::new();
        c.command("fall=1 row=100 mycall=n0xyz others=1").unwrap();
        assert!(c.command("tone=5").is_err() && c.command("zoom=1").is_err() && c.command("lo=900 hi=950").is_err());
        let a = render(&Channel { signals: vec![Signal { text: "N0XYZ DE K0ABC UR RST 579 579 NAME BOB BK".into(), ..Default::default() }], ..Default::default() }, 2.0);
        let mut all = Vec::new(); for b in a.chunks(160) { c.push(b); all.extend(c.take()); } c.flush(); all.extend(c.take());
        let rows = all.iter().filter(|l| l.starts_with("TRUSDX_CWF")).count();
        assert!((rows as f64 - a.len() as f64 / RATE * 10.0).abs() < 6.0, "{rows}");
        let text: String = all.iter().filter(|l| l.starts_with("TRUSDX_CWM")).flat_map(|l| l.split("\"id\":0,\"t\":\"").skip(1).map(|p| p.split('"').next().unwrap().to_string()).collect::<Vec<_>>()).collect();
        assert!(text.trim().starts_with("N0XYZ DE K0ABC UR RST 579 579 NAME BOB BK"), "{text}");
        let q = all.iter().rfind(|l| l.starts_with("TRUSDX_CWQ")).unwrap();
        assert!(q.contains("\"call\":\"K0ABC\"") && q.contains("\"to_me\":true") && q.contains("\"rst\":\"579\"") && q.contains("\"name\":\"BOB\""), "{q}");
    }
}
