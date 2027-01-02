//! International Morse code: the code table, text to symbols, element timing (standard and Farnsworth), and a
//! sample-accurate keyed tone. Pure logic: no radio, no clock, no I/O.
//!
//! Timing follows the PARIS convention: one unit is 1.2/WPM seconds, a dash is 3 units, the gap inside a character 1,
//! between characters 3 and between words 7. Every edge is placed from its ideal time since the start, never by
//! adding rounded lengths, so timing errors cannot build up however long the message is.

/// Letters, figures and punctuation (ITU-R M.1677-1), plus `!`, `&`, `;`, `_`, `$` in common amateur use.
pub const CHARS: [(char, &str); 54] = [
    ('A', ".-"), ('B', "-..."), ('C', "-.-."), ('D', "-.."), ('E', "."), ('F', "..-."), ('G', "--."), ('H', "...."),
    ('I', ".."), ('J', ".---"), ('K', "-.-"), ('L', ".-.."), ('M', "--"), ('N', "-."), ('O', "---"), ('P', ".--."),
    ('Q', "--.-"), ('R', ".-."), ('S', "..."), ('T', "-"), ('U', "..-"), ('V', "...-"), ('W', ".--"), ('X', "-..-"),
    ('Y', "-.--"), ('Z', "--.."),
    ('0', "-----"), ('1', ".----"), ('2', "..---"), ('3', "...--"), ('4', "....-"), ('5', "....."), ('6', "-...."),
    ('7', "--..."), ('8', "---.."), ('9', "----."),
    ('.', ".-.-.-"), (',', "--..--"), ('?', "..--.."), ('/', "-..-."), ('=', "-...-"), ('+', ".-.-."), ('-', "-....-"),
    ('(', "-.--."), (')', "-.--.-"), ('\'', ".----."), (':', "---..."), ('"', ".-..-."), ('@', ".--.-."),
    ('!', "-.-.--"), ('&', ".-..."), (';', "-.-.-."), ('_', "..--.-"), ('$', "...-..-"),
];
/// Prosigns: letters sent as one character, with no gap between them.
pub const PROSIGNS: [(&str, &str); 11] = [
    ("<AR>", ".-.-."), ("<SK>", "...-.-"), ("<BT>", "-...-"), ("<KN>", "-.--."), ("<AS>", ".-..."), ("<SOS>", "...---..."),
    ("<KA>", "-.-.-"), ("<BK>", "-...-.-"), ("<VE>", "...-."), ("<HH>", "........"), ("<CL>", "-.-..-.."),
];
/// What a received code is shown as. Five codes are both a prosign and a punctuation mark (`<AR>` is `+`); on the
/// amateur bands the prosign is nearly always meant, so it is shown, and `alternative` keeps the other reading.
pub fn decode(code: &str) -> Option<&'static str> {
    if let Some((t, _)) = PROSIGNS.iter().find(|(_, c)| *c == code) { return Some(t); }
    const TEXT: [&str; 54] = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", ".", ",", "?", "/", "=", "+", "-", "(", ")", "'", ":", "\"", "@", "!", "&", ";", "_", "$"];
    CHARS.iter().position(|(_, c)| *c == code).map(|i| TEXT[i])
}
/// The other meaning of a shown prosign, where the code is ambiguous: `<AR>` could be `+`.
pub fn alternative(shown: &str) -> Option<char> {
    let code = PROSIGNS.iter().find(|(t, _)| *t == shown)?.1;
    CHARS.iter().find(|(_, c)| *c == code).map(|(ch, _)| *ch)
}

/// One character or prosign of an outgoing message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol { pub text: String, pub code: &'static str, pub word_start: bool }
/// A message ready to send, and everything in it that Morse cannot carry (never dropped silently).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Encoded { pub symbols: Vec<Symbol>, pub unsupported: Vec<String> }
/// What to do with characters that have no Morse code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// Report them; the message must not be sent until they are fixed.
    Reject,
    /// Send `?` in their place (still reported).
    Question,
}

/// Text to Morse symbols. Case and white space are normalised, typographic quotes and dashes become plain ones,
/// and `<XX>` is a prosign.
pub fn encode(text: &str, policy: Unsupported) -> Encoded {
    let mut out = Encoded::default();
    let mut word_start = false;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() { word_start = !out.symbols.is_empty(); rest = &rest[c.len_utf8()..]; continue; }
        let (shown, code, used) = if c == '<' {
            let end = rest.find('>').map_or(c.len_utf8(), |i| i + 1);
            let t = rest[..end].to_uppercase();
            let code = PROSIGNS.iter().find(|(p, _)| *p == t).map(|(_, c)| *c);
            (t, code, end)
        } else {
            let plain = match c { '\u{2018}' | '\u{2019}' => '\'', '\u{201C}' | '\u{201D}' => '"', '\u{2013}' | '\u{2014}' | '\u{2212}' => '-', c => c.to_ascii_uppercase() };
            (plain.to_string(), CHARS.iter().find(|(k, _)| *k == plain).map(|(_, c)| *c), c.len_utf8())
        };
        rest = &rest[used..];
        match code {
            Some(code) => { out.symbols.push(Symbol { text: shown, code, word_start }); word_start = false; },
            None => {
                out.unsupported.push(shown);
                if policy == Unsupported::Question { out.symbols.push(Symbol { text: "?".into(), code: "..--..", word_start }); word_start = false; }
            },
        }
    }
    out
}
impl Encoded {
    /// Readable Morse: `-.-. --.- / -.. .`
    pub fn morse(&self) -> String {
        let mut s = String::new();
        for (i, y) in self.symbols.iter().enumerate() { if i > 0 { s.push_str(if y.word_start { " / " } else { " " }); } s.push_str(y.code); }
        s
    }
    /// The text as it will be sent.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for y in &self.symbols { if y.word_start { s.push(' '); } s.push_str(&y.text); }
        s
    }
}

pub const MIN_WPM: f64 = 5.0;
pub const MAX_WPM: f64 = 50.0;
/// Element and gap lengths in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing { pub unit: f64, pub char_gap: f64, pub word_gap: f64 }
impl Timing {
    /// `wpm` is the character speed. With `overall` below it, the gaps between characters and words are stretched
    /// (Farnsworth, ARRL's formula) so that the message as a whole runs at `overall` words per minute.
    pub fn new(wpm: f64, overall: Option<f64>) -> Self {
        let w = wpm.clamp(MIN_WPM, MAX_WPM);
        let unit = 1.2 / w;
        match overall.filter(|f| f.is_finite() && *f > 0.0 && *f < w) {
            Some(f) => {
                let f = f.max(1.0);
                let extra = (60.0 * w - 37.2 * f) / (f * w);   // seconds of gap in one PARIS: 4 character gaps and a word gap
                Self { unit, char_gap: 3.0 * extra / 19.0, word_gap: 7.0 * extra / 19.0 }
            },
            None => Self { unit, char_gap: 3.0 * unit, word_gap: 7.0 * unit },
        }
    }
}
/// Key-down from `on` to `off` (seconds from the start of the message), part of symbol `symbol`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark { pub on: f64, pub off: f64, pub symbol: usize }
/// Every key-down of a message. `start` is when the first begins and `first` the index of the first symbol.
pub fn schedule(symbols: &[Symbol], t: &Timing, start: f64, first: usize) -> Vec<Mark> {
    // Count units, character gaps and word gaps separately and multiply, so no error accumulates.
    let (mut units, mut chars, mut words) = (0u64, 0u64, 0u64);
    let mut out = Vec::new();
    for (i, s) in symbols.iter().enumerate() {
        if i > 0 { if s.word_start { words += 1; } else { chars += 1; } }
        for (j, e) in s.code.bytes().enumerate() {
            if j > 0 { units += 1; }
            let at = |u: u64| start + u as f64 * t.unit + chars as f64 * t.char_gap + words as f64 * t.word_gap;
            let n = if e == b'-' { 3 } else { 1 };
            out.push(Mark { on: at(units), off: at(units + n), symbol: first + i });
            units += n;
        }
    }
    out
}
/// Seconds from the first key-down to the last key-up.
pub fn duration(symbols: &[Symbol], t: &Timing) -> f64 { schedule(symbols, t, 0.0, 0).last().map_or(0.0, |m| m.off) }

/// Turns key-downs into a keyed sine wave at any sample rate. The phase never jumps, and each edge is a raised cosine
/// centred on its ideal time (so lengths at half amplitude are exact and key clicks are suppressed).
pub struct Keyer { marks: Vec<Mark>, next: usize, n: u64, rate: f64, phase: f64, step: f64, amp: f64, rise: f64, stop_at: Option<f64> }
/// Rise and fall time of each element, unless the speed needs it shorter.
pub const RISE_S: f64 = 0.006;
impl Keyer {
    /// `unit` is the dot length, which limits the rise time at high speed.
    pub fn new(marks: Vec<Mark>, unit: f64, rate: f64, tone_hz: f64, amp: f64) -> Self {
        Self { marks, next: 0, n: 0, rate, phase: 0.0, step: std::f64::consts::TAU * tone_hz / rate, amp: amp.clamp(0.0, 1.0), rise: RISE_S.min(unit * 0.3), stop_at: None }
    }
    /// Add key-downs after the ones already there (times from the same start).
    pub fn append(&mut self, more: Vec<Mark>) { self.marks.extend(more); }
    /// Change the tone without a phase jump (simulated drift).
    pub fn detune(&mut self, tone_hz: f64) { self.step = std::f64::consts::TAU * tone_hz / self.rate; }
    /// Seconds generated so far.
    pub fn elapsed(&self) -> f64 { self.n as f64 / self.rate }
    /// Time of the last key-up.
    pub fn end(&self) -> f64 { self.marks.last().map_or(0.0, |m| m.off) }
    /// The symbol on the air at time `t`: the one being sent, or the next if `t` is in a gap.
    pub fn symbol_at(&self, t: f64) -> Option<usize> {
        let i = self.marks.partition_point(|m| m.off <= t);
        self.marks.get(i).map(|m| m.symbol)
    }
    /// Stop cleanly: fade out over the rise time, then end.
    pub fn stop(&mut self) { if self.stop_at.is_none() { self.stop_at = Some(self.elapsed()); } }
    fn ramp(&self, x: f64) -> f64 {
        if self.rise <= 0.0 { return if x >= 0.0 { 1.0 } else { 0.0 }; }
        let p = (x / self.rise + 0.5).clamp(0.0, 1.0);
        0.5 - 0.5 * (std::f64::consts::PI * p).cos()
    }
    /// The next sample, or None when the message (or the fade after `stop`) is over.
    pub fn sample(&mut self) -> Option<f32> {
        let t = self.elapsed();
        if let Some(s) = self.stop_at { if t >= s + self.rise { return None; } }
        while self.marks.get(self.next).is_some_and(|m| t > m.off + self.rise) { self.next += 1; }
        let m = self.marks.get(self.next)?;
        let mut env = self.ramp(t - m.on).min(1.0 - self.ramp(t - m.off));
        if let Some(s) = self.stop_at { env *= 1.0 - self.ramp(t - s - self.rise / 2.0); }
        let v = self.amp * env * self.phase.sin();
        self.phase = (self.phase + self.step) % std::f64::consts::TAU;
        self.n += 1;
        Some(v as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn enc(t: &str) -> Encoded { encode(t, Unsupported::Reject) }

    /// Written out by hand from ITU-R M.1677-1 and common amateur practice, in a different form from the table above
    /// (1 = dot, 3 = dash), so a typing slip in one is not repeated in the other.
    const FIXTURE: &str = "A13 B3111 C3131 D311 E1 F1131 G331 H1111 I11 J1333 K313 L1311 M33 N31 O333 P1331 Q3313 R131 S111 T3 U113 V1113 \
        W133 X3113 Y3133 Z3311 033333 113333 211333 311133 411113 511111 631111 733111 833311 933331 .131313 ,331133 ?113311 \
        /31131 =31113 +13131 -311113 (31331 )313313 '133331 :333111 \"131131 @133131 !313133 &13111 ;313131 _113313 $1113113";
    #[test] fn every_character_matches_the_independent_fixture() {
        let mut n = 0;
        for item in FIXTURE.split_whitespace() {
            let c = item.chars().next().unwrap();
            let want: String = item[c.len_utf8()..].chars().map(|d| if d == '1' { '.' } else { '-' }).collect();
            let got = enc(&c.to_string());
            assert!(got.unsupported.is_empty());
            assert_eq!(got.symbols.len(), 1, "{c}"); assert_eq!(got.symbols[0].code, want, "{c}");
            n += 1;
        }
        assert_eq!(n, CHARS.len());
    }
    #[test] fn prosigns_are_their_letters_run_together() {
        for (p, code) in PROSIGNS {
            let letters: String = p.trim_matches(['<', '>']).chars().map(|c| enc(&c.to_string()).symbols[0].code).collect();
            assert_eq!(letters, code, "{p}");
            assert_eq!(enc(p).symbols, vec![Symbol { text: p.into(), code, word_start: false }]);
        }
        assert_eq!(enc("ar").symbols.len(), 2);   // ordinary letters stay letters
        assert_eq!(enc("73 <sk>").text(), "73 <SK>");
    }
    #[test] fn no_two_entries_share_a_code_except_the_known_prosign_pairs() {
        for (i, (a, ca)) in CHARS.iter().enumerate() { for (b, cb) in &CHARS[i + 1..] { assert_ne!(ca, cb, "{a} {b}"); } }
        let shared: Vec<_> = PROSIGNS.iter().filter_map(|(p, _)| alternative(p).map(|c| (*p, c))).collect();
        assert_eq!(shared, vec![("<AR>", '+'), ("<BT>", '='), ("<KN>", '('), ("<AS>", '&')]);
        for (c, code) in CHARS { let d = decode(code).unwrap(); assert!(d == c.to_string() || alternative(d) == Some(c), "{c}"); }
        assert_eq!(decode("......."), None);
    }
    #[test] fn unsupported_characters_are_reported_never_dropped() {
        let e = encode("HI \u{20AC}5 #1 <ZZ>", Unsupported::Reject);
        assert_eq!(e.unsupported, vec!["\u{20AC}", "#", "<ZZ>"]);
        assert_eq!(encode("A#B", Unsupported::Question).text(), "A?B");
        assert_eq!(encode("A#B", Unsupported::Question).unsupported, vec!["#"]);
        assert_eq!(enc("it\u{2019}s \u{2013} ok").text(), "IT'S - OK");
        assert_eq!(enc("a < b").unsupported, vec!["<"]);
        assert_eq!(enc("  k0abc/p\n\n k ").text(), "K0ABC/P K");
        assert_eq!(enc("CQ DE").morse(), "-.-. --.- / -.. .");
    }
    #[test] fn paris_is_exactly_fifty_units() {
        for wpm in [5.0, 13.0, 20.0, 50.0] {
            let t = Timing::new(wpm, None);
            let s = enc("PARIS PARIS").symbols;
            let m = schedule(&s, &t, 0.0, 0);
            let second = m.iter().find(|m| m.symbol == 5).unwrap().on;
            assert!((second - 60.0 / wpm).abs() < 1e-9, "{wpm}: {second}");
            assert!((m[0].off - m[0].on - t.unit).abs() < 1e-12);       // P: dot
            assert!((m[1].off - m[1].on - 3.0 * t.unit).abs() < 1e-12);  // dash
            assert!((m[1].on - m[0].off - t.unit).abs() < 1e-12);        // gap inside a character, counted once
            let (p_end, a_start) = (m.iter().rfind(|m| m.symbol == 0).unwrap().off, m.iter().find(|m| m.symbol == 1).unwrap().on);
            assert!((a_start - p_end - 3.0 * t.unit).abs() < 1e-12);
            let (s_end, p2) = (m.iter().rfind(|m| m.symbol == 4).unwrap().off, second);
            assert!((p2 - s_end - 7.0 * t.unit).abs() < 1e-12);
        }
    }
    #[test] fn farnsworth_keeps_the_characters_and_slows_the_message() {
        let t = Timing::new(18.0, Some(6.0));
        assert!((t.unit - 1.2 / 18.0).abs() < 1e-12);
        let s = enc("PARIS PARIS").symbols;
        let second = schedule(&s, &t, 0.0, 0).iter().find(|m| m.symbol == 5).unwrap().on;
        assert!((second - 10.0).abs() < 1e-6, "one PARIS at 6 WPM takes 10 s, got {second}");
        assert!((t.word_gap / t.char_gap - 7.0 / 3.0).abs() < 1e-12);
        assert_eq!(Timing::new(18.0, Some(25.0)), Timing::new(18.0, None));
    }
    /// Key-down edges measured from the audio itself, at half amplitude.
    fn edges(x: &[f32], rate: f64, amp: f64) -> Vec<(f64, bool)> {
        let win = (rate / 1000.0) as usize;
        let env: Vec<f64> = (0..x.len()).map(|i| x[i.saturating_sub(win)..(i + win).min(x.len())].iter().fold(0.0f64, |m, v| m.max(f64::from(v.abs())))).collect();
        let mut out = Vec::new(); let mut on = false;
        for (i, e) in env.iter().enumerate() { if (*e > amp / 2.0) != on { on = !on; out.push((i as f64 / rate, on)); } }
        out
    }
    #[test] fn a_long_message_does_not_drift_at_the_radios_fractional_rate() {
        // 10 minutes at the nG transmit rate, 4807.69... Hz, where a dot is not a whole number of samples.
        let rate = crate::tx::NG_TX_HZ;
        let t = Timing::new(23.0, None);
        let s = enc(&"PARIS ".repeat(230)).symbols;
        let marks = schedule(&s, &t, 0.0, 0);
        let last = *marks.last().unwrap();
        let mut k = Keyer::new(marks, t.unit, rate, 700.0, 0.8);
        let mut x = Vec::new(); while let Some(v) = k.sample() { x.push(v); }
        let end = edges(&x, rate, 0.8).last().unwrap().0;
        assert!((last.off - (230.0 * 60.0 / 23.0 - 7.0 * t.unit)).abs() < 1e-6);
        assert!((end - last.off).abs() < 0.002, "last key-up at {end}, ideal {}", last.off);
    }
    #[test] fn the_tone_is_continuous_shaped_and_never_clips() {
        let rate = 4807.692307692308;
        let t = Timing::new(20.0, None);
        let mut k = Keyer::new(schedule(&enc("ES").symbols, &t, 0.0, 0), t.unit, rate, 600.0, 1.0);
        let mut x = Vec::new(); while let Some(v) = k.sample() { x.push(f64::from(v)); }
        assert!(x.iter().all(|v| v.abs() <= 1.0));
        let biggest = x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
        assert!(biggest <= std::f64::consts::TAU * 600.0 / rate * 1.05, "a phase or level jump: {biggest}");
        // Key clicks: energy 400 Hz away from the carrier is at least 50 dB down.
        let power = |f: f64| { let (mut a, mut b) = (0.0, 0.0); for (i, v) in x.iter().enumerate() { let p = std::f64::consts::TAU * f * i as f64 / rate; a += v * p.cos(); b += v * p.sin(); } a * a + b * b };
        let clicks = (0..20).map(|i| power(1000.0 + 7.0 * f64::from(i))).fold(0.0, f64::max);
        assert!(10.0 * (clicks / power(600.0)).log10() < -50.0, "{}", 10.0 * (clicks / power(600.0)).log10());
    }
    #[test] fn stopping_fades_out_within_milliseconds() {
        let t = Timing::new(5.0, None);
        let mut k = Keyer::new(schedule(&enc("T").symbols, &t, 0.0, 0), t.unit, 4807.69, 600.0, 0.8);
        for _ in 0..500 { k.sample().unwrap(); }
        k.stop();
        let mut tail = Vec::new(); while let Some(v) = k.sample() { tail.push(v); }
        assert!(tail.len() <= 30, "{} samples", tail.len());
        assert!(tail.last().unwrap().abs() < 0.05);
    }
    #[test] fn appended_text_and_progress() {
        let t = Timing::new(20.0, None);
        let (a, b) = (enc("E").symbols, enc("T").symbols);
        let mut k = Keyer::new(schedule(&a, &t, 0.0, 0), t.unit, 4807.69, 600.0, 0.8);
        let start = k.end() + t.word_gap;
        k.append(schedule(&b, &t, start, 1));
        assert!((k.end() - 11.0 * t.unit).abs() < 1e-9);
        assert_eq!(k.symbol_at(0.01), Some(0)); assert_eq!(k.symbol_at(t.unit * 2.0), Some(1)); assert_eq!(k.symbol_at(5.0), None);
    }
}
