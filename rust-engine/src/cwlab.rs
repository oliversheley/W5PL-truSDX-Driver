//! The CW practice room, a separate process (`bierwave-engine --cw-lab`). It knows nothing about serial ports, the
//! radio or keying: it only turns text into sound and simulated or recorded sound into text, so nothing done here can
//! transmit. The app plays its TRUSDX_AUDIO lines through the Mac's speaker and nowhere else.
//!
//! Commands, one per line: `CWM settings` as in the live receiver; `PREVIEW`, `TONE`, `SIM`, `SEND`, `WAV`, `EXPORT`,
//! `STOP`. Answers: the receiver's lines, TRUSDX_CWP (preview), TRUSDX_CWL (state of the practice) and TRUSDX_ACK.
use crate::cwio::{base64, number, words, Console};
use crate::cwsim::{self, Channel, Rng, Signal, Source, RATE};
use crate::jsonl::{json_num, json_str};
use crate::morse::{self, Encoded, Keyer, Timing, Unsupported};
use crate::qso;
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How a message is to be sent: shared by preview, practice and the radio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sending { pub wpm: f64, pub overall: Option<f64>, pub tone: f64, pub level: f64 }
impl Default for Sending { fn default() -> Self { Self { wpm: 18.0, overall: None, tone: 600.0, level: 0.7 } } }
impl Sending {
    pub fn parse(args: &str) -> Result<Self, String> {
        let mut s = Self::default();
        for (k, v) in words(args) {
            match k {
                "wpm" => s.wpm = number(v, morse::MIN_WPM, morse::MAX_WPM, "speed")?,
                "overall" => s.overall = if v == "0" { None } else { Some(number(v, 2.0, morse::MAX_WPM, "overall speed")?) },   // 0: normal spacing
                "tone" => s.tone = number(v, 200.0, 2000.0, "tone")?,
                "level" => s.level = number(v, 0.05, 1.0, "drive")?,
                _ => return Err(format!("unknown setting {k}")),
            }
        }
        Ok(s)
    }
    pub fn timing(&self) -> Timing { Timing::new(self.wpm, self.overall) }
    pub fn keyer(&self, e: &Encoded, start: f64, rate: f64) -> Keyer { let t = self.timing(); Keyer::new(morse::schedule(&e.symbols, &t, start, 0), t.unit, rate, self.tone, self.level) }
}
/// Text before symbol `at`, that symbol, and the text after it: what the composer highlights while sending.
pub fn progress(e: &Encoded, at: Option<usize>, sent: bool) -> (String, String, String) {
    let (mut a, mut b, mut c) = (String::new(), String::new(), String::new());
    let now = at.unwrap_or(if sent { e.symbols.len() } else { 0 });
    for (i, y) in e.symbols.iter().enumerate() {
        let t = if i < now { &mut a } else if i == now && at.is_some() { if y.word_start { a.push(' '); } b.push_str(&y.text); continue } else { &mut c };
        if y.word_start { t.push(' '); } t.push_str(&y.text);
    }
    (a, b, c)
}
/// Fill in a template and describe what would be sent. `args`: settings, TAB, template, then TAB NAME=value...
pub fn preview(args: &str) -> Result<String, String> {
    let mut f = args.split('\t');
    let head = f.next().unwrap_or(""); let (seq, head) = head.trim().split_once(' ').unwrap_or((head.trim(), ""));
    let s = Sending::parse(head)?;
    let template = f.next().unwrap_or("");
    let vars: Vec<(&str, &str)> = f.filter_map(|v| v.split_once('=')).collect();
    let (text, missing) = qso::expand(template, |n| vars.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string()));
    let e = morse::encode(&text, Unsupported::Reject);
    let list = |v: &[String]| v.iter().map(|x| json_str(x)).collect::<Vec<_>>().join(",");
    Ok(format!("TRUSDX_CWP {{\"seq\":{},\"text\":{},\"sends\":{},\"missing\":[{}],\"unsupported\":[{}],\"morse\":{},\"seconds\":{},\"chars\":{}}}", seq.parse::<u64>().unwrap_or(0), json_str(&text), json_str(&e.text()), list(&missing), list(&e.unsupported), json_str(&e.morse()), json_num((morse::duration(&e.symbols, &s.timing()) * 10.0).round() / 10.0), e.symbols.len()))
}

/// A simulated operator who answers what you send.
struct Partner { rng: Rng, me: String, call: String, overs: Vec<String>, last: String, slower: f64 }
impl Partner {
    fn new(seed: u64, me: &str) -> Self { let mut rng = Rng::new(seed); let (call, overs) = cwsim::contact(&mut rng); Self { rng, me: me.into(), call, overs, last: String::new(), slower: 1.0 } }
    fn say(&mut self, text: String) -> String { let me = if self.me.is_empty() { "OM" } else { &self.me }; self.last = text.replace("{MYCALL}", me); self.last.clone() }
    /// What they answer, or None if what was sent calls for no answer.
    fn answer(&mut self, sent: &str) -> Option<String> {
        let w: Vec<&str> = sent.split_whitespace().collect(); let has = |t: &str| w.contains(&t);
        if has("QRS") { self.slower = (self.slower * 0.75).max(0.4); return Some(self.last.clone()).filter(|l| !l.is_empty()); }
        if has("AGN") || has("?") || has("RPT") { return Some(self.last.clone()).filter(|l| !l.is_empty()); }
        if has("CQ") { let (c, o) = cwsim::contact(&mut self.rng); self.call = c; self.overs = o; let t = format!("{{MYCALL}} DE {0} {0} K", self.call); return Some(self.say(t)); }
        if has("73") || has("<SK>") { let t = self.overs[2].clone(); return Some(self.say(t)); }
        if has("DE") || has("RST") || has("NAME") || has("K") || has("BK") { let t = self.overs[1].clone(); return Some(self.say(t)); }
        None
    }
}

enum Play { Nothing, Air, File { bytes: Vec<u8>, at: usize, fast: bool } }
pub struct Lab {
    console: Console, play: Play, source: Source, channel: Channel, station: Signal, kind: String,
    partner: Option<Partner>, script: VecDeque<String>, sent: String, reply_at: Option<u64>,
    own: Option<(Keyer, Encoded, bool, bool)>,       // your sending: keyer, text, decode it too, expects an answer
    samples: u64, state_at: u64, lines: Vec<String>, seed: u64, mycall: String, hidden: bool,
}
impl Lab {
    pub fn new(seed: u64) -> Self {
        let c = Channel { noise: 0.02, ..Default::default() };
        Self { console: Console::new(), play: Play::Nothing, source: Source::new(&c), channel: c, station: Signal::default(), kind: String::new(), partner: None, script: VecDeque::new(), sent: String::new(), reply_at: None, own: None, samples: 0, state_at: 0, lines: Vec::new(), seed, mycall: String::new(), hidden: false }
    }
    pub fn take(&mut self) -> Vec<String> { let mut l = std::mem::take(&mut self.lines); l.extend(self.console.take()); l }
    fn now(&self) -> f64 { self.samples as f64 / RATE }
    fn next_seed(&mut self) -> u64 { self.seed = self.seed.wrapping_add(1); self.seed }
    pub fn command(&mut self, line: &str) -> Result<String, String> {
        let (cmd, args) = line.split_once(' ').unwrap_or((line, ""));
        match cmd {
            "CWM" => { for (k, v) in words(args) { if k == "mycall" { self.mycall = v.to_ascii_uppercase(); } } self.console.command(args)?; Ok("receiver set".into()) },
            "PREVIEW" => { let l = preview(args)?; self.lines.push(l); Ok(String::new()) },
            // SIM kind=text|calls|qso|partner wpm= overall= tone= snr= noise= drift= fade= period= jitter= crashes= qrm=0..6 <TAB> text
            "SIM" => self.start(args),
            // SEND settings loop=0|1 <TAB> text: your sending, heard in the speaker and decoded when loop=1.
            "SEND" | "TONE" => {
                let (head, text) = args.split_once('\t').ok_or("nothing to send")?;
                let decode = words(head).any(|w| w == ("loop", "1"));
                let s = Sending::parse(&head.replace("loop=1", "").replace("loop=0", ""))?;
                let e = morse::encode(text, Unsupported::Reject);
                if !e.unsupported.is_empty() { return Err(format!("no Morse code for {}", e.unsupported.join(" "))); }
                if e.symbols.is_empty() { return Err("nothing to send".into()); }
                if self.own.is_some() { return Err("already sending".into()); }
                // What was being received ends here: a half-heard character belongs to them, not to your text.
                self.end_of_audio();
                self.reply_at = None;
                self.own = Some((s.keyer(&e, 0.15, RATE), e, decode, cmd == "SEND")); self.state();
                Ok("sending to the speaker only".into())
            },
            "ABORT" => { if let Some((k, ..)) = self.own.as_mut() { k.stop(); } Ok("stopped".into()) },
            "STOP" => { self.play = Play::Nothing; self.own = None; self.partner = None; self.script.clear(); self.reply_at = None; self.console.flush(); self.state(); Ok("stopped".into()) },
            // WAV fast=0|1 <TAB> path
            "WAV" => {
                let (head, path) = args.split_once('\t').ok_or("no file")?;
                let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
                if size > cwsim::MAX_WAV as u64 { return Err("that file is too long".into()); }
                let bytes = cwsim::read_wav(&std::fs::read(path).map_err(|e| e.to_string())?)?;
                let secs = bytes.len() as f64 / RATE;
                self.partner = None; self.reply_at = None; self.sent.clear(); self.kind = "file".into();
                self.play = Play::File { bytes, at: 0, fast: words(head).any(|w| w == ("fast", "1")) }; self.console.command("reset")?; self.state();
                Ok(format!("playing {secs:.1} s"))
            },
            // EXPORT path: the current simulated conditions and text as a WAV file.
            "EXPORT" => {
                if self.sent.is_empty() || self.kind == "file" { return Err("start a simulation first".into()); }
                let mut c = self.channel.clone(); c.signals.insert(0, Signal { text: self.sent.clone(), ..self.station.clone() });
                let f = std::fs::OpenOptions::new().write(true).create_new(true).open(args).map_err(|e| e.to_string())?;
                let b = cwsim::render(&c, 1.0); cwsim::write_wav(std::io::BufWriter::new(f), &b).map_err(|e| e.to_string())?;
                Ok(format!("saved {:.1} s", b.len() as f64 / RATE))
            },
            _ => Err("unknown command".into()),
        }
    }
    fn start(&mut self, args: &str) -> Result<String, String> {
        let (head, text) = args.split_once('\t').unwrap_or((args, ""));
        let mut g = Signal::default(); let mut c = Channel { noise: 0.02, reference: 0.02, seed: self.next_seed(), ..Default::default() };
        let (mut kind, mut qrm) = ("text".to_string(), 0);
        for (k, v) in words(head) {
            match k {
                "kind" => kind = v.into(),
                "wpm" => g.wpm = number(v, 5.0, 50.0, "speed")?,
                "overall" => g.overall = Some(number(v, 0.0, 50.0, "overall speed")?).filter(|x| *x > 0.0),
                "tone" => g.tone_hz = number(v, 200.0, 2500.0, "tone")?,
                "snr" => g.snr_db = number(v, -20.0, 60.0, "signal")?,
                "noise" => c.noise = number(v, 0.0, 0.3, "noise")?,
                "drift" => g.drift_hz_min = number(v, -300.0, 300.0, "drift")?,
                "fade" => g.fade_db = number(v, 0.0, 40.0, "fading")?,
                "period" => g.fade_s = number(v, 0.5, 60.0, "fading period")?,
                "jitter" => g.jitter = number(v, 0.0, 0.4, "timing error")?,
                "crashes" => c.impulses = number(v, 0.0, 20.0, "static crashes")?,
                "qrm" => qrm = number(v, 0.0, 6.0, "other stations")? as usize,
                "hide" => self.hidden = v == "1",
                _ => return Err(format!("unknown setting {k}")),
            }
        }
        if c.noise > 0.0 { c.reference = c.noise; }
        let mut rng = Rng::new(c.seed);
        for i in 0..qrm {
            let side = if i % 2 == 0 { 1.0 } else { -1.0 }; let hz = (g.tone_hz + side * (90.0 + 85.0 * (i / 2) as f64)).clamp(220.0, 2300.0);
            let call = cwsim::callsign(&mut rng);
            c.signals.push(Signal { text: format!("CQ CQ DE {call} {call} K ").repeat(40), tone_hz: hz, wpm: 14.0 + 3.0 * i as f64, snr_db: g.snr_db - 3.0 + 6.0 * rng.uniform(), start_s: 1.0 + 3.0 * rng.uniform(), ..Default::default() });
        }
        self.partner = None; self.script.clear(); self.reply_at = None; self.sent.clear();
        match kind.as_str() {
            "text" => { let e = morse::encode(text, Unsupported::Reject); if !e.unsupported.is_empty() { return Err(format!("no Morse code for {}", e.unsupported.join(" "))); } if e.symbols.is_empty() { return Err("enter some text to send".into()); } self.script.push_back(e.text()); },
            "calls" => self.script.extend((0..10).map(|_| cwsim::callsign(&mut rng))),
            "qso" => { let (_, overs) = cwsim::contact(&mut rng); let me = if self.mycall.is_empty() { "W1AW".into() } else { self.mycall.clone() }; self.script.extend(overs.into_iter().map(|o| o.replace("{MYCALL}", &me))); },
            "partner" => { let mut p = Partner::new(c.seed, &self.mycall); let cq = p.overs[0].clone(); self.script.push_back(p.say(cq)); self.partner = Some(p); },
            _ => return Err("kind must be text, calls, qso or partner".into()),
        }
        self.kind = kind; self.station = g; self.channel = c; self.source = Source::new(&self.channel); self.play = Play::Air;
        self.console.command("reset")?;
        self.reply_at = Some(self.samples + (0.5 * RATE) as u64); self.state();
        Ok("practice started: nothing is transmitted".into())
    }
    /// The next thing the simulated station sends joins the channel now.
    fn transmit(&mut self, text: String) {
        let mut s = Signal { text: text.clone(), start_s: 0.3, ..self.station.clone() };
        if let Some(p) = &self.partner { s.wpm = (s.wpm * p.slower).max(5.0); }
        let seed = self.next_seed(); self.source.add(&s, self.channel.reference, seed);
        if !self.sent.is_empty() { self.sent.push(' '); } self.sent.push_str(&text); self.state();
    }
    fn state(&mut self) {
        self.state_at = self.samples;
        let (kind, pos, total) = match &self.play { Play::Nothing => ("", 0.0, 0.0), Play::Air => (self.kind.as_str(), 0.0, 0.0), Play::File { bytes, at, .. } => ("file", *at as f64 / RATE, bytes.len() as f64 / RATE) };
        let own = self.own.as_ref().map_or("null".into(), |(k, e, ..)| { let (a, b, c) = progress(e, k.symbol_at(k.elapsed()), k.elapsed() > 1.0); format!("{{\"sent\":{},\"now\":{},\"rest\":{},\"elapsed\":{:.1},\"total\":{:.1}}}", json_str(&a), json_str(&b), json_str(&c), k.elapsed(), k.end()) });
        let l = format!("TRUSDX_CWL {{\"kind\":{},\"busy\":{},\"answer\":{},\"hidden\":{},\"position\":{pos:.1},\"length\":{total:.1},\"own\":{own}}}", json_str(kind), !self.script.is_empty() || !self.source.idle(), json_str(&self.sent), self.hidden);
        self.lines.push(l);
    }
    /// Print what is in hand, after a silence long enough for the filters to settle, ahead of any line that follows.
    fn end_of_audio(&mut self) { self.console.push(&vec![128; (0.6 * RATE) as usize]); self.console.flush(); let l = self.console.take(); self.lines.extend(l); }
    /// Advance the simulation by `n` samples of real time.
    pub fn step(&mut self, n: usize) {
        if let Play::File { bytes, at, fast: true } = &mut self.play {
            // As fast as it decodes, a second at a time so that commands are still answered.
            let end = (*at + RATE as usize).min(bytes.len()); self.console.push(&bytes[*at..end]); *at = end;
            self.samples += n as u64; self.after(); return;
        }
        let mut out: Option<Vec<u8>> = match &mut self.play {
            Play::Nothing => None,
            Play::Air => Some(self.source.bytes(n)),
            Play::File { bytes, at, .. } => { let end = (*at + n).min(bytes.len()); let b = bytes[*at..end].to_vec(); *at = end; Some(b) },
        };
        if let Some((k, e, decode, answer)) = self.own.as_mut() {
            // A radio hears nothing while it sends, so your own tone replaces the band.
            let mut done = false;
            let mine: Vec<u8> = (0..n).map(|_| cwsim::to_byte(k.sample().map_or_else(|| { done = true; 0.0 }, f64::from))).collect();
            if *decode { self.console.push(&mine); }
            self.lines.push(format!("TRUSDX_AUDIO {}", base64(&mine)));
            if done {
                let (text, answer, whole) = (e.text(), *answer, k.elapsed() >= k.end());
                // Its last characters come before the line that says it is over, so the app keeps them with it.
                let decode = *decode; self.own = None;
                if decode { self.end_of_audio(); }
                if let Some(reply) = self.partner.as_mut().filter(|_| answer && whole).and_then(|p| p.answer(&text)) { self.script.push_back(reply); self.reply_at = Some(self.samples + RATE as u64); }
                self.state();
            }
            out = None;
        }
        if let Some(b) = out { self.console.push(&b); self.lines.push(format!("TRUSDX_AUDIO {}", base64(&b))); }
        self.samples += n as u64; self.after();
    }
    fn after(&mut self) {
        if matches!(&self.play, Play::File { bytes, at, .. } if *at >= bytes.len()) { self.console.flush(); self.play = Play::Nothing; self.state(); }
        if matches!(self.play, Play::Air) && self.own.is_none() && self.source.idle() {
            match self.reply_at {
                None if !self.script.is_empty() => self.reply_at = Some(self.samples + (1.2 * RATE) as u64),
                Some(t) if self.samples >= t => { self.reply_at = None; if let Some(x) = self.script.pop_front() { self.transmit(x); } },
                _ => {},
            }
        }
        if self.samples - self.state_at > if self.own.is_some() { RATE as u64 / 10 } else { RATE as u64 / 2 } { self.state(); }
    }
    pub fn seconds(&self) -> f64 { self.now() }
}

/// Run until stdin closes.
pub fn run(input: impl BufRead + Send + 'static) {
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || { for l in input.lines() { let Ok(l) = l else { break }; if tx.send(l).is_err() { break; } } });
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let mut lab = Lab::new(seed); let start = Instant::now(); let mut made = 0u64;
    loop {
        loop {
            match rx.try_recv() {
                Ok(l) => {
                    let cmd = l.split(' ').next().unwrap_or("").to_string();
                    let (ok, why) = match lab.command(l.trim_end_matches(['\r', '\n'])) { Ok(w) => (true, w), Err(w) => (false, w) };
                    if !(ok && why.is_empty()) { lab.lines.push(format!("TRUSDX_ACK {{\"cmd\":{},\"ok\":{ok},\"detail\":{}}}", json_str(&cmd), json_str(&why))); }
                },
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        let due = (start.elapsed().as_secs_f64() * RATE) as u64;
        // After a sleep, carry on from now instead of racing to catch up.
        if due > made + RATE as u64 { made = due - 160; }
        lab.step((due - made) as usize); made = due;
        let lines = lab.take();
        if !lines.is_empty() { let mut o = std::io::stdout().lock(); for l in lines { if writeln!(o, "{l}").is_err() { return; } } if o.flush().is_err() { return; } }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn drive(l: &mut Lab, secs: f64) -> Vec<String> { let mut v = Vec::new(); for _ in 0..(secs * 50.0) as usize { l.step(156); v.extend(l.take()); } v }
    fn text(v: &[String]) -> String { v.iter().filter(|l| l.starts_with("TRUSDX_CWM")).flat_map(|l| l.split("\"id\":0,\"t\":\"").skip(1).map(|p| p.split('"').next().unwrap().to_string()).collect::<Vec<_>>()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ") }
    fn answer(v: &[String]) -> String { v.iter().rfind(|l| l.starts_with("TRUSDX_CWL")).and_then(|l| l.split("\"answer\":\"").nth(1)).map(|l| l.split('"').next().unwrap().to_string()).unwrap_or_default() }
    #[test] fn previews() {
        let p = preview("7 wpm=20\t{HISCALL} DE {MYCALL} é\tMYCALL=N0XYZ\tHISCALL=").unwrap();
        assert!(p.contains("\"seq\":7") && p.contains("\"missing\":[\"HISCALL\"]") && p.contains("é\"]") , "{p}");
        let p = preview("1 wpm=20\tPARIS").unwrap(); assert!(p.contains("\"seconds\":2.6") && p.contains("\"chars\":5"), "{p}");    // 43 units of 60 ms
        assert!(preview("1 wpm=90\tX").is_err());
        // What the app sends for normal spacing, and a stretched one.
        assert_eq!(Sending::parse("wpm=18 overall=0 tone=600 level=0.70"), Ok(Sending::default())); assert_eq!(Sending::parse("overall=8").unwrap().overall, Some(8.0)); assert!(Sending::parse("overall=1").is_err());
    }
    #[test] fn highlights_what_is_being_sent() {
        let e = morse::encode("CQ DE <SK>", Unsupported::Reject);
        let p = |a, s| { let (x, y, z) = progress(&e, a, s); [x, y, z] };
        assert_eq!(p(Some(2), true), ["CQ ", "D", "E <SK>"]); assert_eq!(p(None, false), ["", "", "CQ DE <SK>"]); assert_eq!(p(None, true), ["CQ DE <SK>", "", ""]);
    }
    #[test] fn copies_practice_text() {
        let mut l = Lab::new(3); l.command("SIM kind=text wpm=25 snr=15\tcq test de k0abc k").unwrap();
        let v = drive(&mut l, 14.0); assert_eq!(text(&v), "CQ TEST DE K0ABC K"); assert_eq!(answer(&v), "CQ TEST DE K0ABC K");
        assert!(v.iter().any(|l| l.starts_with("TRUSDX_AUDIO")));
        assert!(l.command("SIM kind=text\té").is_err() && l.command("SIM kind=text wpm=3\tA").is_err() && l.command("TX0;").is_err());
    }
    #[test] fn partner_answers_and_loopback_reads_your_own_sending() {
        let mut l = Lab::new(5); l.command("CWM mycall=N0XYZ").unwrap(); l.command("SIM kind=partner wpm=30 snr=20").unwrap();
        let v = drive(&mut l, 20.0); let cq = answer(&v); assert!(cq.starts_with("CQ CQ CQ DE") && text(&v).contains(&cq), "{cq} / {}", text(&v));
        let call = cq.split(' ').nth(4).unwrap().to_string();
        l.command(&format!("SEND wpm=30 loop=1\t{call} DE N0XYZ N0XYZ K")).unwrap();
        let v = drive(&mut l, 12.0); assert!(text(&v).contains(&format!("{call} DE N0XYZ N0XYZ K")), "{}", text(&v));
        let over = v.iter().rposition(|l| l.starts_with("TRUSDX_CWL") && !l.contains("\"own\":null")).unwrap(); let end = over + 1 + v[over + 1..].iter().position(|l| l.contains("\"own\":null")).unwrap();
        assert!(text(&v[..end]).ends_with("N0XYZ K"), "the whole echo comes before the end of the over: {}", text(&v[..end]));
        let states: Vec<bool> = v[..end].iter().filter(|l| l.starts_with("TRUSDX_CWM")).map(|l| l.contains("\"state\":\"decoding\"")).collect();
        let first = states.iter().position(|s| *s).unwrap(); assert!(states[first..].iter().all(|s| *s), "steady while text is being read");
        let v = drive(&mut l, 40.0); let a = answer(&v); assert!(a.contains(&format!("N0XYZ DE {call} GA")), "{a}"); assert!(text(&v).contains("UR RST"), "{}", text(&v));
    }
    #[test] fn breaking_in_keeps_their_text_apart_from_yours() {
        for cut in 0..12 {
            let mut l = Lab::new(5); l.command("SIM kind=text wpm=20 snr=20\tCQ CQ CQ CQ CQ CQ CQ CQ").unwrap(); drive(&mut l, 5.0 + 0.1 * f64::from(cut));
            l.command("SEND wpm=20 loop=1\tTEST DE N0XYZ").unwrap(); let v = drive(&mut l, 14.0);
            let from = v.iter().position(|l| l.starts_with("TRUSDX_CWL") && !l.contains("\"own\":null")).unwrap(); let to = from + v[from..].iter().position(|l| l.contains("\"own\":null")).unwrap();
            assert_eq!(text(&v[from..to]), "TEST DE N0XYZ", "cut {cut}");
        }
    }
    #[test] fn wav_out_and_in() {
        let p = std::env::temp_dir().join(format!("cwlab-{}.wav", std::process::id())); let _ = std::fs::remove_file(&p);
        let mut l = Lab::new(9); assert!(l.command("EXPORT /nonexistent").is_err());
        l.command("SIM kind=text wpm=20\tTNX FER QSO 73").unwrap(); drive(&mut l, 2.0);
        l.command(&format!("EXPORT {}", p.display())).unwrap(); assert!(l.command(&format!("EXPORT {}", p.display())).is_err(), "never overwrites");
        l.command(&format!("WAV fast=1\t{}", p.display())).unwrap(); let v = drive(&mut l, 1.0); let _ = std::fs::remove_file(&p);
        assert_eq!(text(&v), "TNX FER QSO 73");
    }
}
