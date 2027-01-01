//! HF packet modem and KISS framing: 300-baud AFSK (mark 1600 Hz, space 1800 Hz in the USB passband, the usual
//! HF packet tones) with HDLC framing (flags, bit stuffing, NRZI, CRC-16/X.25), as Dire Wolf and hardware TNCs use.
//! Frames are carried opaquely: AX.25 for APRS and packet, or raw Reticulum packets through a KISS TCP client.
//!
//! Receive runs on the radio's 8-bit audio at 7812.5 samples/s with several decoders spread across the tone pair,
//! so a station a few tens of Hz off still decodes. Transmit makes continuous-phase FSK at 48 kHz for the same path
//! WSJT-X and voice audio take to the radio.

use std::collections::VecDeque;

pub const RX_RATE: f64 = 7812.5;
pub const TX_RATE: f64 = 48_000.0;
pub const BAUD: f64 = 300.0;
pub const MARK_HZ: f64 = 1600.0;
pub const SPACE_HZ: f64 = 1800.0;
/// Frames shorter than this are noise that happened to pass the CRC (AX.25's minimum is 15; Reticulum's is larger).
pub const MIN_FRAME: usize = 15;
pub const MAX_FRAME: usize = 1100;
/// Decoder tone offsets (Hz) across which a mistuned station still decodes.
const OFFSETS: [f64; 5] = [-60.0, -30.0, 0.0, 30.0, 60.0];

/// CRC-16/X.25 (the HDLC frame check sequence), sent low byte first.
pub fn fcs(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 }; }
    }
    !crc
}

/// HDLC bits for one burst: `lead` flags, each frame with its FCS and bit stuffing, a flag between frames, and
/// `tail` flags. Bits go least significant first.
pub fn hdlc_bits(frames: &[Vec<u8>], lead: usize, tail: usize) -> Vec<bool> {
    let mut bits = Vec::new();
    let flag = |bits: &mut Vec<bool>| for i in 0..8 { bits.push((0x7Eu8 >> i) & 1 == 1) };
    for _ in 0..lead.max(1) { flag(&mut bits); }
    for f in frames {
        let c = fcs(f);
        let mut ones = 0;
        for &byte in f.iter().chain(&[(c & 0xFF) as u8, (c >> 8) as u8]) {
            for i in 0..8 {
                let b = (byte >> i) & 1 == 1;
                bits.push(b);
                if b { ones += 1; if ones == 5 { bits.push(false); ones = 0; } } else { ones = 0; }
            }
        }
        flag(&mut bits);
    }
    for _ in 0..tail { flag(&mut bits); }
    bits
}

/// Continuous-phase AFSK audio at 48 kHz (160 samples a bit) for a burst, NRZI-coded: a 0 changes tone, a 1 keeps
/// it. `level` is the peak amplitude (0..1).
pub fn modulate(frames: &[Vec<u8>], txdelay_ms: u32, txtail_ms: u32, level: f32) -> Vec<f32> {
    let flag_ms = 8.0 * 1000.0 / BAUD;
    let lead = ((f64::from(txdelay_ms) / flag_ms).ceil() as usize).max(4);
    let tail = ((f64::from(txtail_ms) / flag_ms).ceil() as usize).max(2);
    let bits = hdlc_bits(frames, lead, tail);
    let per_bit = (TX_RATE / BAUD) as usize;
    let mut out = Vec::with_capacity(bits.len() * per_bit);
    let (mut mark, mut phase) = (true, 0.0f64);
    // Short raised-cosine ramps at both ends so keying doesn't splatter.
    let ramp = (TX_RATE * 0.005) as usize;
    for b in bits {
        if !b { mark = !mark; }
        let step = 2.0 * std::f64::consts::PI * if mark { MARK_HZ } else { SPACE_HZ } / TX_RATE;
        for _ in 0..per_bit { out.push(phase.sin() as f32 * level); phase = (phase + step) % (2.0 * std::f64::consts::PI); }
    }
    let n = out.len();
    for i in 0..ramp.min(n / 2) {
        let g = (0.5 - 0.5 * (std::f64::consts::PI * i as f64 / ramp as f64).cos()) as f32;
        out[i] *= g; out[n - 1 - i] *= g;
    }
    out
}

/// One FSK demodulator and HDLC deframer at a given tone offset.
struct Lane {
    mark: (f64, f64), space: (f64, f64),       // oscillator steps (cos, sin rotation) per sample
    pm: (f64, f64), ps: (f64, f64),             // oscillator phasors
    win: VecDeque<[f64; 5]>, sum: [f64; 5],     // one-bit moving sums of mark/space I/Q and of power
    pll: f64, last_d: f64, quality: f64,
    prev_sym: bool,
    shift: u8, ones: u32, bits: Vec<bool>, in_frame: bool,
    pub last_flag: u64,
}

impl Lane {
    fn new(offset: f64) -> Self {
        let rot = |hz: f64| { let w = 2.0 * std::f64::consts::PI * hz / RX_RATE; (w.cos(), w.sin()) };
        let len = (RX_RATE / BAUD).round() as usize;
        Lane { mark: rot(MARK_HZ + offset), space: rot(SPACE_HZ + offset), pm: (1.0, 0.0), ps: (1.0, 0.0),
               win: VecDeque::with_capacity(len + 1), sum: [0.0; 5], pll: 0.0, last_d: 0.0, quality: 0.0, prev_sym: false,
               shift: 0, ones: 0, bits: Vec::new(), in_frame: false, last_flag: 0 }
    }
    fn rotate(p: (f64, f64), r: (f64, f64)) -> (f64, f64) {
        let q = (p.0 * r.0 - p.1 * r.1, p.0 * r.1 + p.1 * r.0);
        let m = (q.0 * q.0 + q.1 * q.1).sqrt();
        (q.0 / m, q.1 / m)
    }
    /// One audio sample; any frame that completes with a good FCS is pushed to `out`.
    fn sample(&mut self, x: f64, n: u64, out: &mut Vec<Vec<u8>>) {
        self.pm = Self::rotate(self.pm, self.mark);
        self.ps = Self::rotate(self.ps, self.space);
        let v = [x * self.pm.0, x * self.pm.1, x * self.ps.0, x * self.ps.1, x * x];
        for i in 0..5 { self.sum[i] += v[i]; }
        self.win.push_back(v);
        let len = (RX_RATE / BAUD).round() as usize;
        if self.win.len() > len { let o = self.win.pop_front().unwrap(); for i in 0..5 { self.sum[i] -= o[i]; } }
        let m = self.sum[0].hypot(self.sum[1]);
        let s = self.sum[2].hypot(self.sum[3]);
        let d = (m - s) / (m + s + 1e-9);
        // Share of the audio power in the tone pair (about 0.15 on wideband noise, near 1 on a clean FSK
        // signal), averaged over ~40 ms.
        let inband = 2.0 * (m * m + s * s) / (len as f64 * self.sum[4].max(1e-9));
        self.quality += (inband.min(1.5) - self.quality) * 0.003;
        // Clock recovery: sample at the middle of each bit; a tone change marks a bit edge, half a bit away.
        if (d > 0.0) != (self.last_d > 0.0) { self.pll += (0.5 - self.pll) * 0.3; }
        self.last_d = d;
        self.pll += BAUD / RX_RATE;
        if self.pll >= 1.0 {
            self.pll -= 1.0;
            let sym = d > 0.0;
            let bit = sym == self.prev_sym;   // NRZI: no change is a 1
            self.prev_sym = sym;
            self.bit(bit, n, out);
        }
    }
    fn bit(&mut self, b: bool, n: u64, out: &mut Vec<Vec<u8>>) {
        self.shift = (self.shift >> 1) | if b { 0x80 } else { 0 };
        if self.shift == 0x7E {
            // A flag ends a frame (the flag's own 7 bits went into `bits`; drop them).
            if self.in_frame && self.bits.len() >= 7 {
                let body = &self.bits[..self.bits.len() - 7];
                if body.len() % 8 == 0 {
                    let bytes: Vec<u8> = body.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, &v)| a | (u8::from(v) << i))).collect();
                    if bytes.len() >= MIN_FRAME + 2 && bytes.len() <= MAX_FRAME + 2 {
                        let (data, f) = bytes.split_at(bytes.len() - 2);
                        if fcs(data) == u16::from(f[0]) | (u16::from(f[1]) << 8) { out.push(data.to_vec()); }
                    }
                }
            }
            self.bits.clear(); self.in_frame = true; self.ones = 0; self.last_flag = n;
            return;
        }
        if !self.in_frame { return; }
        if b {
            self.ones += 1;
            if self.ones >= 7 { self.in_frame = false; self.bits.clear(); return; }   // abort / idle
            self.bits.push(true);
        } else {
            if self.ones == 5 { self.ones = 0; return; }   // stuffed bit
            self.ones = 0;
            self.bits.push(false);
        }
        if self.bits.len() > (MAX_FRAME + 3) * 8 { self.in_frame = false; self.bits.clear(); }
    }
}

/// The receive side: several lanes across the tone pair, with duplicates (one frame heard by several lanes) removed.
pub struct Demod {
    lanes: Vec<Lane>,
    n: u64,
    recent: VecDeque<(u64, u16, usize)>,
    pub frames: u64,
}

impl Default for Demod { fn default() -> Self { Self::new() } }

impl Demod {
    pub fn new() -> Self { Demod { lanes: OFFSETS.iter().map(|&o| Lane::new(o)).collect(), n: 0, recent: VecDeque::new(), frames: 0 } }
    /// Unsigned 8-bit samples from the radio; returns the frames completed in them.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for &b in bytes {
            let x = (f64::from(b) - 128.0) / 128.0;
            self.n += 1;
            for l in &mut self.lanes { l.sample(x, self.n, &mut out); }
        }
        let mut fresh = Vec::new();
        let window = (RX_RATE * 2.0) as u64;
        while self.recent.front().is_some_and(|r| self.n - r.0 > window) { self.recent.pop_front(); }
        for f in out {
            let key = (fcs(&f), f.len());
            if self.recent.iter().any(|r| (r.1, r.2) == key) { continue; }
            self.recent.push_back((self.n, key.0, key.1));
            self.frames += 1;
            fresh.push(f);
        }
        fresh
    }
    /// Data carrier detect: a clear FSK signal in the tone pair with HDLC framing on it (someone is sending
    /// packet), so the transmitter waits.
    pub fn busy(&self) -> bool {
        let half = (RX_RATE * 0.5) as u64;
        // Noise makes random flags several times a second, so a flag only counts with a real FSK signal present.
        self.lanes.iter().any(|l| l.quality > 0.5 && (l.in_frame || (l.last_flag > 0 && self.n - l.last_flag < half)))
    }
}

pub const FEND: u8 = 0xC0;
const FESC: u8 = 0xDB;
const TFEND: u8 = 0xDC;
const TFESC: u8 = 0xDD;

/// A KISS data frame for port 0.
pub fn kiss_encode(data: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(data.len() + 4);
    v.push(FEND); v.push(0x00);
    for &b in data {
        match b { FEND => { v.push(FESC); v.push(TFEND); }, FESC => { v.push(FESC); v.push(TFESC); }, _ => v.push(b) }
    }
    v.push(FEND);
    v
}

/// A KISS command from a client: data to send, or a TNC parameter.
#[derive(Debug, PartialEq, Eq)]
pub enum Kiss { Data(Vec<u8>), TxDelay(u8), Persist(u8), SlotTime(u8), TxTail(u8), Other(u8) }

/// Incremental KISS decoder for a client's byte stream.
#[derive(Default)]
pub struct KissDecoder { buf: Vec<u8>, esc: bool, open: bool }

impl KissDecoder {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Kiss> {
        let mut out = Vec::new();
        for &b in bytes {
            if b == FEND {
                if self.open && !self.buf.is_empty() {
                    let cmd = self.buf[0];
                    let body = self.buf[1..].to_vec();
                    out.push(match (cmd & 0x0F, body.first().copied()) {
                        (0, _) => Kiss::Data(body),
                        (1, Some(v)) => Kiss::TxDelay(v),
                        (2, Some(v)) => Kiss::Persist(v),
                        (3, Some(v)) => Kiss::SlotTime(v),
                        (4, Some(v)) => Kiss::TxTail(v),
                        (c, _) => Kiss::Other(c),
                    });
                }
                self.buf.clear(); self.esc = false; self.open = true;
                continue;
            }
            if !self.open { continue; }
            if self.esc {
                self.buf.push(match b { TFEND => FEND, TFESC => FESC, x => x });
                self.esc = false;
            } else if b == FESC { self.esc = true; } else { self.buf.push(b); }
            if self.buf.len() > MAX_FRAME + 16 { self.buf.clear(); self.open = false; }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 48 kHz transmit audio to the radio's 8-bit receive format at 7812.5/s, with white noise.
    fn over_the_air(tx: &[f32], noise: f64, seed: u64) -> Vec<u8> {
        let mut rng = seed;
        let mut rand = || { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; (rng as f64 / u64::MAX as f64) - 0.5 };
        let mut out = Vec::new();
        let step = TX_RATE / RX_RATE;
        let mut t = 0.0;
        // Lead-in noise, so the decoder starts on nothing.
        for _ in 0..2000 { out.push((128.0 + rand() * noise * 2.0 * 127.0).clamp(0.0, 255.0) as u8); }
        while (t as usize) + 1 < tx.len() {
            let i = t as usize; let f = t - i as f64;
            let mut v = f64::from(tx[i]) * (1.0 - f) + f64::from(tx[i + 1]) * f;
            v += rand() * noise * 2.0;
            out.push((128.0 + v * 127.0).round().clamp(0.0, 255.0) as u8);
            t += step;
        }
        for _ in 0..2000 { out.push(128); }
        out
    }

    fn reticulum_like(len: usize, seed: u8) -> Vec<u8> {
        (0..len).map(|i| (i as u8).wrapping_mul(37).wrapping_add(seed) ^ if i % 11 == 0 { 0x7E } else { 0 }).collect()
    }

    #[test] fn fcs_matches_the_x25_check_value() { assert_eq!(fcs(b"123456789"), 0x906E); }

    #[test] fn loopback_decodes_frames_with_stuffing_and_escapes() {
        let frames = vec![reticulum_like(40, 1), vec![0xFF; 60], reticulum_like(300, 9)];
        let air = over_the_air(&modulate(&frames, 300, 30, 0.6), 0.0, 1);
        let mut d = Demod::new();
        let got: Vec<_> = air.chunks(97).flat_map(|c| d.push(c)).collect();
        assert_eq!(got, frames);
    }

    #[test] fn decodes_through_noise() {
        let frames = vec![reticulum_like(120, 3)];
        let air = over_the_air(&modulate(&frames, 300, 30, 0.5), 0.25, 7);
        let mut d = Demod::new();
        assert_eq!(d.push(&air), frames);
    }

    #[test] fn mistuned_station_still_decodes() {
        // Build the tones 45 Hz high directly (what a mistuned SSB receiver hears).
        let frames = vec![reticulum_like(80, 5)];
        let bits = hdlc_bits(&frames, 20, 3);
        let mut tx = Vec::new(); let (mut mark, mut ph) = (true, 0.0f64);
        for b in bits { if !b { mark = !mark; } let f = if mark { MARK_HZ } else { SPACE_HZ } + 45.0; for _ in 0..160 { tx.push(ph.sin() as f32 * 0.5); ph += 2.0 * std::f64::consts::PI * f / TX_RATE; } }
        let air = over_the_air(&tx, 0.1, 3);
        let mut d = Demod::new();
        assert_eq!(d.push(&air), frames);
    }

    #[test] fn noise_alone_gives_no_frames_and_no_busy_for_long() {
        let air = over_the_air(&[0.0; 48000 * 20], 0.5, 11);
        let mut d = Demod::new();
        let mut busy = 0;
        for c in air.chunks(781) { assert!(d.push(c).is_empty()); if d.busy() { busy += 1; } }
        assert!(busy * 10 < air.len() / 781, "noise is rarely taken for a signal ({busy} of {})", air.len() / 781);
    }

    #[test] fn kiss_round_trip_with_escapes_and_parameters() {
        let data = vec![0x01, FEND, 0x02, FESC, 0x03];
        let mut wire = kiss_encode(&data);
        wire.extend([FEND, 0x01, 30, FEND, FEND, 0x02, 63, FEND, FEND, 0x03, 10, FEND, FEND, 0xFF, FEND]);
        let mut k = KissDecoder::default();
        let got = k.push(&wire[..5]).into_iter().chain(k.push(&wire[5..])).collect::<Vec<_>>();
        assert_eq!(got, vec![Kiss::Data(data), Kiss::TxDelay(30), Kiss::Persist(63), Kiss::SlotTime(10), Kiss::Other(0x0F)]);
    }

    #[test] fn busy_while_a_station_sends() {
        let air = over_the_air(&modulate(&[reticulum_like(200, 2)], 300, 30, 0.6), 0.0, 5);
        let mut d = Demod::new();
        let mid = air.len() / 2;
        d.push(&air[..mid]);
        assert!(d.busy());
    }
}
