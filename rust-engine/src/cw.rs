//! The Logbook's Morse panel: the CW Messenger's receiver (`cwrx`) behind a plain "audio in, text out" face.
//! It only listens: nothing here can key the radio.
use crate::cwdec::Item;
use crate::cwrx::{Config, Receiver};

/// Most decoded text kept for the app between reads.
const MAX_PENDING: usize = 512;

pub struct CwDecoder { rx: Receiver, fixed: Option<f64>, text: String }
impl CwDecoder {
    /// Decode the tone at `tone_hz`, or find it (anything outside 200-2500 Hz).
    pub fn new(tone_hz: f64) -> Self {
        let fixed = (200.0..=2500.0).contains(&tone_hz).then_some(tone_hz);
        Self { rx: Receiver::new(Config { tone: fixed, ..Default::default() }), fixed, text: String::new() }
    }
    pub fn tone_hz(&self) -> f64 { self.rx.selected().map(|v| v.hz).or(self.fixed).unwrap_or(700.0) }
    pub fn wpm(&self) -> f64 { self.rx.selected().filter(|v| v.heard()).map_or(20.0, |v| v.wpm) }
    /// A signal (or a steady carrier) is there.
    pub fn locked(&self) -> bool { self.rx.selected().is_some_and(|v| v.copying || v.present) }
    pub fn take_text(&mut self) -> String { std::mem::take(&mut self.text) }
    pub fn push(&mut self, bytes: &[u8]) {
        self.rx.push(bytes);
        for e in self.rx.take() {
            match e.item { Item::Space => self.emit(" "), Item::Char(c) => match c.text { Some(t) => self.emit(t), None => self.emit("▯") } }
        }
    }
    fn emit(&mut self, s: &str) { if self.text.len() + s.len() <= MAX_PENDING { self.text.push_str(s); } }
}

#[cfg(test)]
mod tests {
    use super::*; use crate::cwrx::RATE;

    /// Encode text as Morse audio: `wpm`, tone `hz`, amplitude `amp` (of full scale), noise `noise` (rms), as the
    /// radio's unsigned 8-bit samples. Key edges are shaped over 5 ms like a real transmitter's.
    fn morse_audio(text: &str, wpm: f64, hz: f64, amp: f64, noise: f64, seed: u64) -> Vec<u8> {
        let codes = [".-","-...","-.-.","-..",".","..-.","--.","....","..",".---","-.-",".-..","--","-.","---",".--.","--.-",".-.","...","-","..-","...-",".--","-..-","-.--","--..",
                     "-----",".----","..---","...--","....-",".....","-....","--...","---..","----.","-..-.","..--.."];
        let table: Vec<(char, &str)> = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789/?".chars().zip(codes).collect();
        let dot = 1.2 / wpm;   // seconds
        let mut keying: Vec<(bool, f64)> = Vec::new();
        keying.push((false, 0.5));
        for (wi, word) in text.split(' ').enumerate() {
            if wi > 0 { keying.push((false, dot * 7.0)); }
            for (ci, ch) in word.chars().enumerate() {
                if ci > 0 { keying.push((false, dot * 3.0)); }
                let code = table.iter().find(|(c, _)| *c == ch).unwrap().1;
                for (si, sym) in code.chars().enumerate() {
                    if si > 0 { keying.push((false, dot)); }
                    keying.push((true, if sym == '-' { dot * 3.0 } else { dot }));
                }
            }
        }
        keying.push((false, 1.0));
        let mut state = seed;
        let mut rnd = || { state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); ((state >> 11) as f64) / ((1u64 << 53) as f64) };
        let mut out = Vec::new();
        let mut t = 0.0f64;
        let mut env = 0.0f64;
        let rise = 1.0 / (0.005 * RATE);
        for (on, secs) in keying {
            let n = (secs * RATE) as usize;
            for _ in 0..n {
                env = if on { (env + rise).min(1.0) } else { (env - rise).max(0.0) };
                // Gaussian-ish noise from the sum of uniforms.
                let g = (0..6).map(|_| rnd()).sum::<f64>() - 3.0;
                let x = amp * env * (2.0 * std::f64::consts::PI * hz * t).sin() + noise * g / 1.0;
                out.push(((x * 128.0) + 128.0).round().clamp(0.0, 255.0) as u8);
                t += 1.0 / RATE;
            }
        }
        out
    }

    fn decode(audio: &[u8], tone: f64) -> (String, CwDecoder) {
        let mut d = CwDecoder::new(tone);
        let mut text = String::new();
        for chunk in audio.chunks(300) { d.push(chunk); text.push_str(&d.take_text()); }
        (text.trim().to_string(), d)
    }

    #[test]
    fn decodes_a_clean_cq_at_20_wpm_with_the_tone_found_automatically() {
        let audio = morse_audio("CQ CQ DE K0ABC K0ABC K", 20.0, 650.0, 0.5, 0.01, 1);
        let (text, d) = decode(&audio, 0.0);
        // The first letter can be lost while the tone is being found.
        assert!(text.contains("Q CQ DE K0ABC K0ABC K"), "{text}");
        assert!((d.tone_hz() - 650.0).abs() <= 15.0, "tone {}", d.tone_hz());
        assert!((d.wpm() - 20.0).abs() < 3.0, "wpm {}", d.wpm());
    }

    #[test]
    fn learns_fast_and_slow_senders() {
        for wpm in [12.0, 30.0] {
            let audio = morse_audio("CQ TEST N0XYZ N0XYZ 599 TU", wpm, 700.0, 0.4, 0.01, 2);
            let (text, d) = decode(&audio, 700.0);
            // The first letter can go while the speed is being learned.
            assert!(text.contains("N0XYZ N0XYZ 599 TU"), "{wpm} WPM: {text}");
            assert!((d.wpm() - wpm).abs() < wpm * 0.2, "{wpm} WPM measured {}", d.wpm());
        }
    }

    #[test]
    fn copies_a_weak_signal_in_noise() {
        // Tone amplitude 0.1 against noise of 0.1 rms over the full 3.9 kHz bandwidth: weak, but well above the
        // noise in the Goertzel filter's ~200 Hz.
        let audio = morse_audio("CQ DE W1AW W1AW K", 18.0, 800.0, 0.1, 0.1, 3);
        let (text, _) = decode(&audio, 800.0);
        assert!(text.contains("W1AW"), "{text}");
    }

    #[test]
    fn finds_a_tone_far_from_the_starting_guess_and_locks_on_a_steady_carrier() {
        // A steady 1 kHz carrier (the simulated radio's test tone): found, held, and no text from a carrier.
        let audio: Vec<u8> = (0..(RATE as usize * 3)).map(|i| (128.0 + 50.0 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / RATE).sin()).round() as u8).collect();
        let (text, d) = decode(&audio, 0.0);
        assert!((d.tone_hz() - 1000.0).abs() <= 15.0, "tone {}", d.tone_hz());
        assert!(d.locked() && text.is_empty(), "{text}");
        // Keyed CW at 1100 Hz, 400 Hz from the starting guess.
        let audio = morse_audio("TEST DE VE3XYZ VE3XYZ", 22.0, 1100.0, 0.4, 0.02, 5);
        let (text, d) = decode(&audio, 0.0);
        assert!((d.tone_hz() - 1100.0).abs() <= 15.0, "tone {}", d.tone_hz());
        assert!(text.contains("VE3XYZ VE3XYZ"), "{text}");
    }

    #[test]
    fn keeps_the_speed_through_a_beacons_long_dashes() {
        // NCDXF style: the call at 22 WPM, then four 1-second carriers; twice.
        let mut audio = Vec::new();
        for seed in 0..2 {
            audio.extend(morse_audio("W6WX", 22.0, 700.0, 0.4, 0.01, 10 + seed));
            for _ in 0..4 {
                for i in 0..(RATE as usize) { audio.push((128.0 + 50.0 * (std::f64::consts::TAU * 700.0 * i as f64 / RATE).sin()).round() as u8); }
                audio.extend(std::iter::repeat_n(128u8, (RATE * 0.3) as usize));
            }
        }
        let (text, d) = decode(&audio, 0.0);
        assert!(text.matches("W6WX").count() == 2, "{text}");
        assert!((d.wpm() - 22.0).abs() < 4.0, "wpm {}", d.wpm());
    }

    #[test]
    fn stays_quiet_on_noise_alone() {
        let mut state = 7u64;
        let audio: Vec<u8> = (0..(RATE as usize * 10)).map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let g = (0..6).map(|i| ((state.rotate_left(i * 9) >> 11) as f64) / ((1u64 << 53) as f64)).sum::<f64>() - 3.0;
            ((g * 0.1 * 128.0) + 128.0).round().clamp(0.0, 255.0) as u8
        }).collect();
        let (text, d) = decode(&audio, 0.0);
        assert!(text.trim().len() <= 2, "noise decoded as {text:?}");
        assert!(!d.locked());
    }

    #[test]
    fn rejects_out_of_range_tones_and_caps_pending_text() {
        assert_eq!(CwDecoder::new(50.0).fixed, None);
        assert_eq!(CwDecoder::new(700.0).fixed, Some(700.0));
        let mut d = CwDecoder::new(700.0);
        for _ in 0..1000 { d.emit("E"); }
        assert_eq!(d.take_text().len(), MAX_PENDING);
    }
}
#[cfg(test)]
mod offair {
    /// Off-air check: CW_FILE=/path/to/u8-samples cargo test --release offair -- --ignored --nocapture
    #[test] #[ignore] fn decode_file() {
        let Ok(path) = std::env::var("CW_FILE") else { return };
        let audio = std::fs::read(path).unwrap();
        let mut d = super::CwDecoder::new(std::env::var("CW_TONE").ok().and_then(|t| t.parse().ok()).unwrap_or(0.0));
        let mut out = String::new();
        for (i, c) in audio.chunks(780).enumerate() {
            d.push(c); out.push_str(&d.take_text());
            if i % 50 == 49 { println!("{:5.1}s tone {:.0} wpm {:.1} locked {} | {}", (i + 1) as f64 * 0.1, d.tone_hz(), d.wpm(), d.locked(), out); out.clear(); }
        }
        println!("end | {out}");
    }
}
