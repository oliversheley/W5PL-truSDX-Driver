//! Simulated CW signals: keyed tones with hand-sending errors, fading, drift, interference and noise, for the
//! practice mode and for repeatable decoder tests. It makes sample buffers only: there is no radio, port or transmit
//! code in reach of this module.
//!
//! **SNR convention.** SNR is the power of the steady key-down tone over the power of white noise in a 2500 Hz
//! bandwidth, the convention of amateur digital modes. Noise is white over the receiver's whole 0-3906 Hz, so its
//! density is N0 = sigma^2 / 3906.25 and SNR = (A^2/2) / (2500 N0). For scale, 0 dB here is about 17 dB in a 50 Hz CW filter.
use crate::morse::{self, Keyer, Mark, Timing, Unsupported};

pub const RATE: f64 = 7812.5;
pub const SNR_BANDWIDTH_HZ: f64 = 2500.0;

/// Small repeatable random generator (xorshift64*).
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self { Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03 | 1) }
    pub fn next_u64(&mut self) -> u64 { self.0 ^= self.0 >> 12; self.0 ^= self.0 << 25; self.0 ^= self.0 >> 27; self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) }
    /// Uniform in 0..1.
    pub fn uniform(&mut self) -> f64 { (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 }
    pub fn below(&mut self, n: usize) -> usize { (self.uniform() * n as f64) as usize }
    /// Standard normal (Box-Muller).
    pub fn normal(&mut self) -> f64 { (-2.0 * (1.0 - self.uniform()).ln()).sqrt() * (std::f64::consts::TAU * self.uniform()).cos() }
}

/// One simulated station.
#[derive(Clone, Debug)]
pub struct Signal {
    pub text: String, pub wpm: f64, pub overall: Option<f64>, pub tone_hz: f64,
    /// Key-down level against the channel noise, dB in 2500 Hz.
    pub snr_db: f64,
    /// Hand sending: each element and gap varies by this fraction (standard deviation), and dashes and gaps lean
    /// by a fixed amount per sender.
    pub jitter: f64,
    /// Steady frequency drift, Hz per minute.
    pub drift_hz_min: f64,
    /// Fading: depth in dB (0 for none) and period in seconds.
    pub fade_db: f64, pub fade_s: f64,
    /// Silence before the first element, seconds.
    pub start_s: f64,
}
impl Default for Signal {
    fn default() -> Self { Self { text: String::new(), wpm: 20.0, overall: None, tone_hz: 600.0, snr_db: 20.0, jitter: 0.0, drift_hz_min: 0.0, fade_db: 0.0, fade_s: 8.0, start_s: 0.5 } }
}
/// The receive channel: signals, noise and lightning crashes.
#[derive(Clone, Debug)]
pub struct Channel {
    pub signals: Vec<Signal>,
    /// White noise, rms as a fraction of full scale. 0 is digital silence: then `snr_db` is taken against `reference`.
    pub noise: f64,
    /// Noise level used to scale signals when `noise` is 0.
    pub reference: f64,
    /// Impulses (static crashes) per second, each a few ms at 20 times the noise level.
    pub impulses: f64,
    pub seed: u64,
}
impl Default for Channel { fn default() -> Self { Self { signals: Vec::new(), noise: 0.03, reference: 0.03, impulses: 0.0, seed: 1 } } }

/// Tone amplitude for an SNR against white noise of rms `noise`.
pub fn amplitude(snr_db: f64, noise: f64) -> f64 {
    let n0 = noise * noise / (RATE / 2.0);
    (2.0 * SNR_BANDWIDTH_HZ * n0 * 10f64.powf(snr_db / 10.0)).sqrt()
}
/// Key-downs of a message, with hand-sending errors if `jitter` is set.
pub fn keying(s: &Signal, rng: &mut Rng) -> Vec<Mark> {
    let t = Timing::new(s.wpm, s.overall);
    let ideal = morse::schedule(&morse::encode(&s.text, Unsupported::Question).symbols, &t, s.start_s, 0);
    if s.jitter <= 0.0 { return ideal; }
    let lean = |rng: &mut Rng| 1.0 + (rng.normal() * s.jitter * 0.5).clamp(-0.3, 0.3);
    let (dash, gap, space) = (lean(rng), lean(rng), 1.0 + (rng.normal() * s.jitter).abs().min(0.5));
    let mut out: Vec<Mark> = Vec::new(); let (mut now, mut prev) = (s.start_s, s.start_s);
    for m in ideal {
        let wobble = |rng: &mut Rng| (1.0 + rng.normal() * s.jitter).clamp(0.45, 1.8);
        let (g, d) = (m.on - prev, m.off - m.on);
        if g > 0.0 { now += g * wobble(rng) * if g > 1.5 * t.unit { space } else { gap }; }
        let d2 = d * wobble(rng) * if d > 1.5 * t.unit { dash } else { 1.0 };
        out.push(Mark { on: now, off: now + d2, symbol: m.symbol });
        now += d2; prev = m.off;
    }
    out
}

/// Makes the channel's audio as the radio would deliver it, sample by sample for as long as it is asked.
pub struct Source { parts: Vec<Part>, noise: f64, impulses: f64, rng: Rng, n: u64, crash: f64 }
struct Part { keyer: Keyer, sig: Signal, amp: f64, done: bool, from: f64, added: bool }
impl Source {
    pub fn new(c: &Channel) -> Self {
        let mut rng = Rng::new(c.seed);
        let level = if c.noise > 0.0 { c.noise } else { c.reference };
        let parts = c.signals.iter().map(|s| {
            let marks = keying(s, &mut rng);
            Part { keyer: Keyer::new(marks, 1.2 / s.wpm, RATE, s.tone_hz, 1.0), sig: s.clone(), amp: amplitude(s.snr_db, level), done: false, from: 0.0, added: false }
        }).collect();
        Self { parts, noise: c.noise, impulses: c.impulses, rng, n: 0, crash: 0.0 }
    }
    /// A station starts sending now (after its own `start_s`); `level` is the noise its strength is measured against.
    pub fn add(&mut self, s: &Signal, level: f64, seed: u64) {
        self.parts.retain(|p| !p.done);
        let marks = keying(s, &mut Rng::new(seed));
        self.parts.push(Part { keyer: Keyer::new(marks, 1.2 / s.wpm, RATE, s.tone_hz, 1.0), sig: s.clone(), amp: amplitude(s.snr_db, level), done: false, from: self.n as f64 / RATE, added: true });
    }
    /// No added station is sending.
    pub fn idle(&self) -> bool { self.parts.iter().all(|p| p.done || !p.added) }
    /// All stations have finished sending.
    pub fn finished(&self) -> bool { self.parts.iter().all(|p| p.done) }
    /// Seconds until the last station finishes, from the start.
    pub fn length(&self) -> f64 { self.parts.iter().map(|p| p.keyer.end()).fold(0.0, f64::max) }
    pub fn set_noise(&mut self, rms: f64) { self.noise = rms.clamp(0.0, 0.3); }
    pub fn sample(&mut self) -> f64 {
        let t = self.n as f64 / RATE;
        self.n += 1;
        let mut v = 0.0;
        for p in &mut self.parts {
            if p.done { continue; }
            let t = t - p.from;
            p.keyer.detune(p.sig.tone_hz + p.sig.drift_hz_min * t / 60.0);
            match p.keyer.sample() {
                Some(x) => {
                    let fade = if p.sig.fade_db > 0.0 { 10f64.powf(-p.sig.fade_db * (0.5 - 0.5 * (std::f64::consts::TAU * t / p.sig.fade_s.max(0.1)).cos()) / 20.0) } else { 1.0 };
                    v += f64::from(x) * p.amp * fade;
                },
                None => p.done = true,
            }
        }
        if self.noise > 0.0 { v += self.noise * self.rng.normal(); }
        if self.impulses > 0.0 {
            if self.rng.uniform() < self.impulses / RATE { self.crash = 20.0 * self.noise.max(0.005); }
            if self.crash > 1e-4 { v += self.crash * self.rng.normal(); self.crash *= 0.95; }
        }
        v
    }
    /// The next `n` samples as the radio's unsigned 8-bit stream.
    pub fn bytes(&mut self, n: usize) -> Vec<u8> { (0..n).map(|_| to_byte(self.sample())).collect() }
}
pub fn to_byte(v: f64) -> u8 { let b = (128.0 + 128.0 * v).round().clamp(0.0, 255.0) as u8; if b == b';' { b'<' } else { b } }
/// The whole channel until every station has finished, plus `tail` seconds.
pub fn render(c: &Channel, tail: f64) -> Vec<u8> {
    let mut s = Source::new(c);
    let n = ((s.length() + tail) * RATE) as usize;
    s.bytes(n)
}

// ---------------------------------------------------------------------------------------------------------------
// Practice text

const PREFIXES: [&str; 20] = ["K", "W", "N", "KB", "WA", "AA", "KD", "NG", "VE", "G", "DL", "F", "JA", "EA", "I", "OH", "SM", "PY", "VK", "ZL"];
const NAMES: [&str; 16] = ["BOB", "JIM", "ANN", "TOM", "SUE", "DAVE", "JOHN", "MARY", "ED", "AL", "PAT", "LEE", "KEN", "RON", "MAX", "JO"];
const PLACES: [&str; 14] = ["DENVER CO", "AUSTIN TX", "BOISE ID", "TULSA OK", "MIAMI FL", "RENO NV", "OMAHA NE", "FARGO ND", "TORONTO", "LONDON", "BERLIN", "OSLO", "LYON", "TOKYO"];
/// A random, realistic callsign.
pub fn callsign(rng: &mut Rng) -> String {
    let mut s = PREFIXES[rng.below(PREFIXES.len())].to_string();
    s.push(char::from(b'0' + rng.below(10) as u8));
    for _ in 0..1 + rng.below(3) { s.push(char::from(b'A' + rng.below(26) as u8)); }
    if rng.uniform() < 0.1 { s.push_str("/P"); }
    s
}
/// The other station's side of a short contact: its call, name, place and the overs it sends. `{MYCALL}` is the
/// operator's own call, filled in by the caller.
pub fn contact(rng: &mut Rng) -> (String, Vec<String>) {
    let call = callsign(rng);
    let (name, place) = (NAMES[rng.below(NAMES.len())], PLACES[rng.below(PLACES.len())]);
    let rst = ["599", "579", "559", "449", "569"][rng.below(5)];
    (call.clone(), vec![
        format!("CQ CQ CQ DE {call} {call} {call} K"),
        format!("{{MYCALL}} DE {call} GA TNX FER CALL UR RST {rst} {rst} NAME {name} {name} QTH {place} {place} HW? {{MYCALL}} DE {call} K"),
        format!("{{MYCALL}} DE {call} R R TNX FER QSO 73 73 <SK> {{MYCALL}} DE {call} E E"),
    ])
}

// ---------------------------------------------------------------------------------------------------------------
// WAV files

/// Mono 16-bit WAV at the radio's rate (7812 Hz in the header, which holds whole numbers only).
pub fn write_wav(mut out: impl std::io::Write, bytes: &[u8]) -> std::io::Result<()> {
    let (rate, data) = (RATE as u32, bytes.len() as u32 * 2);
    let mut h = Vec::with_capacity(44 + data as usize);
    h.extend(b"RIFF"); h.extend((36 + data).to_le_bytes()); h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes()); h.extend(1u16.to_le_bytes()); h.extend(1u16.to_le_bytes());
    h.extend(rate.to_le_bytes()); h.extend((rate * 2).to_le_bytes()); h.extend(2u16.to_le_bytes()); h.extend(16u16.to_le_bytes());
    h.extend(b"data"); h.extend(data.to_le_bytes());
    for &b in bytes { h.extend(((i16::from(b) - 128) * 256).to_le_bytes()); }
    out.write_all(&h)
}
pub const MAX_WAV: usize = 200 * 1024 * 1024;
/// Read a PCM WAV (8, 16, 24 or 32 bit, or 32-bit float; any rate; first channel) as the radio's 7812.5 Hz bytes,
/// scaled so its loudest part sits well inside 8 bits. 7812 Hz files are taken as the radio's own recordings.
pub fn read_wav(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() > MAX_WAV { return Err("the file is too large".into()); }
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WAVE" { return Err("not a WAV file".into()); }
    let u16_at = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
    let (mut fmt, mut at, mut pcm) = (None, 12usize, None);
    while at + 8 <= data.len() {
        let (id, len) = (&data[at..at + 4], u32_at(at + 4) as usize);
        let body = at + 8; let end = body.saturating_add(len).min(data.len());
        if id == b"fmt " && end - body >= 16 {
            let mut kind = u16_at(body);
            if kind == 0xFFFE && end - body >= 26 { kind = u16_at(body + 24); }   // extensible: the real format follows
            fmt = Some((kind, u16_at(body + 2) as usize, u32_at(body + 4), u16_at(body + 14)));
        }
        if id == b"data" { pcm = Some(&data[body..end]); break; }
        at = body.saturating_add(len).saturating_add(len & 1);
    }
    let (kind, channels, rate, bits) = fmt.ok_or("the WAV file has no format")?;
    let pcm = pcm.ok_or("the WAV file has no audio")?;
    if channels == 0 || channels > 8 || !(4000..=192_000).contains(&rate) { return Err("unsupported WAV format".into()); }
    let width = bits as usize / 8;
    if !matches!((kind, bits), (1, 8 | 16 | 24 | 32) | (3, 32)) { return Err(format!("unsupported WAV format (type {kind}, {bits} bit)")); }
    let x: Vec<f64> = pcm.chunks_exact(width * channels).map(|f| match (kind, bits) {
        (1, 8) => (f64::from(f[0]) - 128.0) / 128.0,
        (1, 16) => f64::from(i16::from_le_bytes([f[0], f[1]])) / 32768.0,
        (1, 24) => f64::from(i32::from_le_bytes([0, f[0], f[1], f[2]])) / 2_147_483_648.0,
        (1, _) => f64::from(i32::from_le_bytes([f[0], f[1], f[2], f[3]])) / 2_147_483_648.0,
        _ => { let v = f64::from(f32::from_le_bytes([f[0], f[1], f[2], f[3]])); if v.is_finite() { v } else { 0.0 } },
    }).collect();
    if x.is_empty() { return Err("the WAV file has no audio".into()); }
    if (7800..=7825).contains(&rate) && bits == 8 { return Ok(x.iter().map(|v| to_byte(*v)).collect()); }
    let y = resample(&x, f64::from(rate));
    let peak = y.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let gain = if peak > 0.9 { 0.9 / peak } else if peak > 0.0 && peak < 0.25 { (0.25 / peak).min(50.0) } else { 1.0 };
    Ok(y.iter().map(|v| to_byte(v * gain)).collect())
}
/// Band-limited conversion to the radio's rate (windowed sinc).
pub fn resample(x: &[f64], rate: f64) -> Vec<f64> {
    if (7800.0..=7825.0).contains(&rate) { return x.to_vec(); }
    let step = rate / RATE;
    let fc = 0.46 / step.max(1.0);                         // cycles per input sample
    let half = (16.0 * step.max(1.0)).ceil() as i64;
    (0..(x.len() as f64 / step) as usize).map(|n| {
        let t = n as f64 * step; let c = t.floor() as i64;
        let (mut s, mut g) = (0.0, 0.0);
        for i in c - half..=c + half {
            let d = i as f64 - t; let a = std::f64::consts::TAU * fc * d;
            let w = 0.5 + 0.5 * (std::f64::consts::PI * d / (half as f64 + 1.0)).cos();
            let k = w * if a.abs() < 1e-9 { 1.0 } else { a.sin() / a };
            g += k;
            if i >= 0 && (i as usize) < x.len() { s += x[i as usize] * k; }
        }
        s / g
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn snr_is_what_it_says() {
        // Measured from the samples: steady tone power over noise power in 2500 Hz.
        let noise = 0.05; let a = amplitude(-3.0, noise);
        let mut rng = Rng::new(3); let n = 400_000;
        let p: f64 = (0..n).map(|_| (noise * rng.normal()).powi(2)).sum::<f64>() / f64::from(n);
        let snr = 10.0 * (a * a / 2.0 / (p * SNR_BANDWIDTH_HZ / (RATE / 2.0))).log10();
        assert!((snr + 3.0).abs() < 0.1, "{snr}");
    }
    #[test] fn the_same_seed_gives_the_same_audio() {
        let c = Channel { signals: vec![Signal { text: "TEST".into(), jitter: 0.1, ..Default::default() }], ..Default::default() };
        assert_eq!(render(&c, 1.0), render(&c, 1.0));
        assert_ne!(render(&c, 1.0), render(&Channel { seed: 2, ..c.clone() }, 1.0));
        assert!(!render(&c, 1.0).contains(&b';'), "the radio never sends its delimiter as audio");
    }
    #[test] fn silence_is_silent_and_drift_moves_the_tone() {
        let c = Channel { noise: 0.0, ..Default::default() };
        assert!(render(&c, 1.0).iter().all(|b| *b == 128));
        let c = Channel { noise: 0.0, signals: vec![Signal { text: "TTTTTTTTTT".into(), wpm: 5.0, drift_hz_min: 60.0, start_s: 0.0, ..Default::default() }], ..Default::default() };
        let x = render(&c, 0.0);
        let hz = |from: f64| { let s = &x[(from * RATE) as usize..][..3000]; let p = |f: f64| { let (mut a, mut b) = (0.0, 0.0); for (i, v) in s.iter().enumerate() { let w = std::f64::consts::TAU * f * i as f64 / RATE; let v = f64::from(*v) - 128.0; a += v * w.cos(); b += v * w.sin(); } a * a + b * b };
            (5900..6400).map(|f| f64::from(f) / 10.0).max_by(|a, b| p(*a).total_cmp(&p(*b))).unwrap() };
        assert!((hz(0.1) - 600.3).abs() < 1.0, "{}", hz(0.1)); assert!((hz(10.1) - 610.3).abs() < 1.5, "{}", hz(10.1));
    }
    #[test] fn wav_round_trip_and_conversion() {
        let c = Channel { signals: vec![Signal { text: "EE".into(), ..Default::default() }], ..Default::default() };
        let b = render(&c, 0.2);
        let mut w = Vec::new(); write_wav(&mut w, &b).unwrap();
        let r = read_wav(&w).unwrap();
        assert_eq!(r.len(), b.len());
        // 48 kHz stereo 16-bit: the tone keeps its pitch and length.
        let n = 48_000usize; let mut d = Vec::new();
        for i in 0..n { let v = ((std::f64::consts::TAU * 700.0 * i as f64 / 48_000.0).sin() * 16_000.0) as i16; d.extend(v.to_le_bytes()); d.extend(0i16.to_le_bytes()); }
        let mut h = b"RIFF\0\0\0\0WAVEfmt ".to_vec(); h.extend(16u32.to_le_bytes()); h.extend([1, 0, 2, 0]); h.extend(48_000u32.to_le_bytes()); h.extend(192_000u32.to_le_bytes()); h.extend([4, 0, 16, 0]);
        h.extend(b"data"); h.extend((d.len() as u32).to_le_bytes()); h.extend(d);
        let r = read_wav(&h).unwrap();
        assert!((r.len() as f64 - RATE).abs() < 2.0, "{}", r.len());
        let up = r.windows(2).filter(|w| w[0] < 128 && w[1] >= 128).count();
        assert!((698..=702).contains(&up), "{up}");
        assert!(read_wav(b"nonsense").is_err()); assert!(read_wav(&h[..30]).is_err());
    }
    #[test] fn practice_text_is_sendable() {
        let mut r = Rng::new(9);
        for _ in 0..200 {
            let (call, overs) = contact(&mut r);
            assert!(crate::morse::encode(&call, Unsupported::Reject).unsupported.is_empty());
            for o in overs { let o = o.replace("{MYCALL}", "N0CALL"); assert!(crate::morse::encode(&o, Unsupported::Reject).unsupported.is_empty(), "{o}"); }
        }
    }
}
