//! Morse (CW) decoder for the receive audio.
//!
//! The radio streams unsigned 8-bit samples at about 7812 Hz. The decoder measures the tone's strength in short
//! blocks with a Goertzel filter, separates key-down from key-up with a threshold that follows the noise floor and
//! the signal peak, learns the sender's speed from the dots and dashes it sees, and turns the timing into text.
//! It finds the tone itself (the strongest steady tone between 300 and 1200 Hz) unless the app fixes one.
//!
//! Like any machine CW decoder it does well on a clean, steady signal and poorly in QRM, deep fading or with
//! irregular hand-sent timing. It only listens: nothing here can key the radio.

/// Nominal receive sample rate.
pub const RATE: f64 = 7812.5;
/// Samples per envelope block: about 5.1 ms, short enough for 50 WPM dots (24 ms).
const BLOCK: usize = 40;
/// Samples used for each search for the tone: about 65 ms, 15 Hz resolution.
const SEARCH: usize = 512;
/// Tones searched in automatic mode.
const SEARCH_LO: f64 = 300.0;
const SEARCH_HI: f64 = 1200.0;
const SEARCH_STEP: f64 = 15.0;
/// Speed limits, as the length of one dot.
const DOT_MIN_MS: f64 = 24.0;   // 50 WPM
const DOT_MAX_MS: f64 = 240.0;  // 5 WPM
/// The signal's peak must stand this far (power ratio) above the noise reference before anything is decoded: 9 dB.
const MIN_SNR: f64 = 8.0;
/// A mark longer than this is a carrier (a beacon's long dash, a tune-up), not a Morse element.
const LONG_TONE_MS: f64 = 700.0;
/// Most decoded text kept for the app between reads.
const MAX_PENDING: usize = 512;

fn goertzel(samples: &[f64], hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hz / RATE;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0, 0.0);
    for &x in samples {
        let s0 = x + c * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - c * s1 * s2) / (samples.len() as f64 * samples.len() as f64)
}

/// International Morse, with the common prosigns written as the operator would log them.
fn letter(code: &str) -> Option<&'static str> {
    Some(match code {
        ".-" => "A", "-..." => "B", "-.-." => "C", "-.." => "D", "." => "E", "..-." => "F", "--." => "G",
        "...." => "H", ".." => "I", ".---" => "J", "-.-" => "K", ".-.." => "L", "--" => "M", "-." => "N",
        "---" => "O", ".--." => "P", "--.-" => "Q", ".-." => "R", "..." => "S", "-" => "T", "..-" => "U",
        "...-" => "V", ".--" => "W", "-..-" => "X", "-.--" => "Y", "--.." => "Z",
        "-----" => "0", ".----" => "1", "..---" => "2", "...--" => "3", "....-" => "4", "....." => "5",
        "-...." => "6", "--..." => "7", "---.." => "8", "----." => "9",
        ".-.-.-" => ".", "--..--" => ",", "..--.." => "?", "-..-." => "/", "-...-" => "=", ".-.-." => "+",
        "-....-" => "-", "-.--." => "(", "-.--.-" => ")", ".----." => "'", "---..." => ":",
        "...-.-" => "<SK>", "-.-.-" => "<KA>", ".-..." => "<AS>", "........" => "<HH>",
        _ => return None,
    })
}

pub struct CwDecoder {
    /// Fixed tone, or None to find it.
    fixed: Option<f64>,
    tone: f64,
    block: Vec<f64>,
    search: Vec<f64>,
    /// Envelope tracking (power): slow noise floor, fast-attack peak.
    noise: f64,
    peak: f64,
    /// Key state with a two-block debounce.
    down: bool,
    pending_flip: u8,
    /// Run lengths, in blocks.
    run: u32,
    dot_ms: f64,
    marks: std::collections::VecDeque<f64>,
    symbol: String,
    letter_done: bool,
    word_done: bool,
    text: String,
    blocks: u64,
}

impl CwDecoder {
    /// `tone_hz`: 0 to find the tone, otherwise the tone to listen to (200-2500 Hz).
    pub fn new(tone_hz: f64) -> Self {
        let fixed = (200.0..=2500.0).contains(&tone_hz).then_some(tone_hz);
        Self { fixed, tone: fixed.unwrap_or(700.0), block: Vec::with_capacity(BLOCK), search: Vec::with_capacity(SEARCH),
               noise: 0.0, peak: 0.0, down: false, pending_flip: 0, run: 0, dot_ms: 60.0, marks: std::collections::VecDeque::new(), symbol: String::new(),
               letter_done: true, word_done: true, text: String::new(), blocks: 0 }
    }
    pub fn tone_hz(&self) -> f64 { self.tone }
    pub fn wpm(&self) -> f64 { 1200.0 / self.dot_ms }
    /// Whether a usable signal is present now.
    pub fn locked(&self) -> bool { self.noise > 0.0 && self.peak > self.noise * MIN_SNR }
    /// Text decoded since the last call.
    pub fn take_text(&mut self) -> String { std::mem::take(&mut self.text) }

    pub fn push(&mut self, bytes: &[u8]) {
        for &b in bytes {
            let x = (f64::from(b) - 128.0) / 128.0;
            if self.fixed.is_none() {
                self.search.push(x);
                if self.search.len() == SEARCH { self.retune(); }
            }
            self.block.push(x);
            if self.block.len() == BLOCK {
                let p = goertzel(&self.block, self.tone);
                let r = self.reference(&self.block);
                self.block.clear();
                self.envelope(p, r);
            }
        }
    }

    /// Move to the strongest tone in the search range when it clearly beats the current one and stands well
    /// clear of the noise (judged against the median of all the tones searched, so a signal near the current
    /// tone's reference bins can't block the move).
    fn retune(&mut self) {
        let current = goertzel(&self.search, self.tone);
        let mut powers = Vec::new();
        let mut best = (self.tone, current);
        let mut hz = SEARCH_LO;
        while hz <= SEARCH_HI {
            let p = goertzel(&self.search, hz);
            powers.push(p);
            if p > best.1 { best = (hz, p); }
            hz += SEARCH_STEP;
        }
        powers.sort_by(f64::total_cmp);
        let median = powers[powers.len() / 2].max(1e-15);
        if best.1 > current * 4.0 && (best.0 - self.tone).abs() > SEARCH_STEP && best.1 > median * 20.0 {
            self.tone = best.0;
        }
        self.search.clear();
    }

    fn block_ms() -> f64 { BLOCK as f64 * 1000.0 / RATE }

    /// Reference noise for this block: the power at two bins either side of the tone (where the Goertzel's
    /// response to the tone itself is nulled), so a strong signal does not raise its own threshold.
    fn reference(&self, samples: &[f64]) -> f64 {
        let off = 2.0 * RATE / BLOCK as f64;
        let hi = goertzel(samples, self.tone + off);
        if self.tone - off >= 150.0 { (hi + goertzel(samples, self.tone - off)) / 2.0 } else { hi }
    }

    fn envelope(&mut self, p: f64, reference: f64) {
        self.blocks += 1;
        // Smoothed noise reference (~0.4 s) and signal peak (instant rise, ~2 s decay).
        if self.blocks == 1 { self.noise = reference; self.peak = p; }
        self.noise += (reference - self.noise) * 0.012;
        self.peak = if p > self.peak { p } else { self.peak + (p - self.peak) * 0.0025 };
        let usable = self.locked();
        // Key-down needs the tone 6 dB over the reference (4 dB to stay down), and the threshold also follows
        // the signal's own level so a loud signal's decay tail is not read as key-down.
        let floor = self.noise.max(1e-12);
        let on = usable && if self.down { p > floor * 2.5 && p > self.peak * 0.08 } else { p > floor * 4.0 && p > self.peak * 0.15 };
        if on != self.down {
            self.pending_flip += 1;
            if self.pending_flip < 2 { self.run += 1; self.check_space(); return; }
            let run = self.run;
            self.flip(run, on);
            self.run = 1;
        } else {
            self.run += 1;
        }
        self.pending_flip = 0;
        self.check_space();
    }

    /// A run of `run` blocks in the old state has ended.
    fn flip(&mut self, run: u32, now_down: bool) {
        let ms = f64::from(run) * Self::block_ms();
        if self.down {
            // A mark ended.
            if run < 3 || ms < self.dot_ms * 0.3 { self.down = now_down; return; }   // a click or noise burst
            if ms > (self.dot_ms * 6.0).max(LONG_TONE_MS) { self.down = now_down; return; }                    // a carrier or tune-up, not Morse
            let dash = ms > self.dot_ms * 2.0;
            self.symbol.push(if dash { '-' } else { '.' });
            self.learn(ms, dash);
            self.letter_done = false;
            self.word_done = false;
        }
        self.down = now_down;
    }

    /// Track the dot length. Early on, follow each element; once there is some history, take the dots as the
    /// shortest marks heard recently, so long marks (beacons' 1-second dashes, a slow "73") can't drag the speed
    /// down, and a real change of speed is still followed within a few characters.
    fn learn(&mut self, ms: f64, dash: bool) {
        self.marks.push_back(ms);
        if self.marks.len() > 24 { self.marks.pop_front(); }
        let est = if self.marks.len() < 8 {
            if dash { ms / 3.0 } else { ms }
        } else {
            let mut sorted: Vec<f64> = self.marks.iter().copied().collect();
            sorted.sort_by(f64::total_cmp);
            let (shortest, longest) = (sorted[0], sorted[sorted.len() - 1]);
            if longest < shortest * 2.0 {
                // All one kind of element: keep calling them what the current speed says.
                if dash { ms / 3.0 } else { ms }
            } else {
                let p = sorted[sorted.len() / 5];
                let dots: Vec<f64> = sorted.iter().copied().filter(|&m| m >= p * 0.5 && m <= p * 1.8).collect();
                dots.iter().sum::<f64>() / dots.len() as f64
            }
        };
        self.dot_ms = (self.dot_ms * 0.7 + est * 0.3).clamp(DOT_MIN_MS, DOT_MAX_MS);
    }

    /// While key-up: finish the letter after 2 dots of silence, the word after 5.
    fn check_space(&mut self) {
        if self.down { return; }
        let ms = f64::from(self.run) * Self::block_ms();
        if !self.letter_done && ms > self.dot_ms * 2.0 {
            let code = std::mem::take(&mut self.symbol);
            if !code.is_empty() { self.emit(letter(&code).unwrap_or("*")); }
            self.letter_done = true;
        }
        if self.letter_done && !self.word_done && ms > self.dot_ms * 5.0 {
            self.emit(" ");
            self.word_done = true;
        }
    }

    fn emit(&mut self, s: &str) {
        if self.text.len() + s.len() <= MAX_PENDING { self.text.push_str(s); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(letter("...-.-"), Some("<SK>"));
        assert_eq!(letter("......."), None);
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
