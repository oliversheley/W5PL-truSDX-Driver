//! One CW over, sent as an audio tone through the radio's USB transmit audio. Pure logic: the radio worker in main.rs
//! decides whether it may key, and asks this for exactly the audio the radio needs next.
//!
//! nG firmware has no documented command to key or send CW over USB (DL2MAN nG guide, section 9), so the radio stays
//! in USB and a clean, shaped tone is transmitted: on the air that is an ordinary CW signal at dial + tone. This is the
//! only method there is; nothing here switches to another one.
use crate::cwlab::{progress, Sending};
use crate::jsonl::{json_opt, json_str};
use crate::morse::{self, Encoded, Keyer, Unsupported};
use crate::tx::{encode, TxPacer, NG_TX_HZ};
use std::collections::VecDeque;
use std::time::Duration;

/// Silence the radio worker adds around the tone (lead-in, tail), and a margin below the transmit time limit, seconds.
const OVERHEAD_S: f64 = 1.2;
/// The worker may fall this far behind before the over is ended: what goes out would no longer be Morse.
const STALL_S: f64 = 0.10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State { Idle, Preparing, Sending, Aborting, Returning, Done, Aborted, Refused, Fault }
impl State { pub fn name(self) -> &'static str { match self { Self::Idle => "idle", Self::Preparing => "preparing", Self::Sending => "sending", Self::Aborting => "aborting", Self::Returning => "returning", Self::Done => "done", Self::Aborted => "aborted", Self::Refused => "refused", Self::Fault => "fault" } } }

struct Job { set: Sending, text: Encoded, keyer: Keyer, drained: bool, lead: f64 }
pub struct CwTx {
    /// The operator has enabled CW transmit in this session. Never set by anything else; cleared by any fault, a lost
    /// connection or the Tuner.
    pub armed: bool,
    /// An over is wanted or under way; it belongs to the CW Messenger.
    pub req: bool,
    pub state: State, why: Option<String>, job: Option<Job>, rf_hz: Option<f64>,
    /// Times the wire ran dry during an over (this session).
    pub gaps: u64, dry: bool, waiting: bool,
}
impl Default for CwTx { fn default() -> Self { Self { armed: false, req: false, state: State::Idle, why: None, job: None, rf_hz: None, gaps: 0, dry: false, waiting: false } } }
impl CwTx {
    pub fn active(&self) -> bool { matches!(self.state, State::Preparing | State::Sending | State::Aborting | State::Returning) }
    pub fn tone(&self) -> f64 { self.job.as_ref().map_or(600.0, |j| j.set.tone) }
    /// Get an over ready: `settings TAB text`. `limit` is the transmit time limit in seconds.
    pub fn prepare(&mut self, args: &str, limit: f64) -> Result<String, String> {
        if !self.armed { return Err("CW transmit is not enabled".into()); }
        if self.req || self.active() { return Err("already transmitting".into()); }
        let (head, text) = args.split_once('\t').ok_or("nothing to send")?;
        let set = Sending::parse(head)?;
        let e = Self::encode(text)?;
        let keyer = set.keyer(&e, 0.01, NG_TX_HZ);
        let secs = keyer.end() + OVERHEAD_S;
        if secs > limit { return Err(format!("that would take {secs:.0} s and the transmit limit is {limit:.0} s: shorten it or send faster")); }
        self.job = Some(Job { set, text: e, keyer, drained: false, lead: 0.0 });
        self.req = true; self.state = State::Preparing; self.why = None; self.rf_hz = None; self.dry = false;
        Ok(format!("{secs:.1} s"))
    }
    fn encode(text: &str) -> Result<Encoded, String> {
        let e = morse::encode(text, Unsupported::Reject);
        if !e.unsupported.is_empty() { return Err(format!("no Morse code for {}", e.unsupported.join(" "))); }
        if e.symbols.is_empty() { return Err("nothing to send".into()); }
        Ok(e)
    }
    /// Add words to the over now on the air, after the ones already there.
    pub fn append(&mut self, text: &str, limit: f64) -> Result<String, String> {
        let more = Self::encode(text)?;
        if self.state != State::Sending { return Err("the over has ended: send it as a new one".into()); }
        let Some(j) = self.job.as_mut().filter(|j| !j.drained) else { return Err("the over has ended: send it as a new one".into()) };
        let t = j.set.timing();
        let start = (j.keyer.end() + t.word_gap).max(j.keyer.elapsed() + 0.05);
        let secs = start + morse::duration(&more.symbols, &t) + OVERHEAD_S;
        if secs > limit { return Err(format!("that would take the over to {secs:.0} s and the transmit limit is {limit:.0} s")); }
        j.keyer.append(morse::schedule(&more.symbols, &t, start, j.text.symbols.len()));
        for (i, mut s) in more.symbols.into_iter().enumerate() { if i == 0 { s.word_start = true; } j.text.symbols.push(s); }
        Ok(format!("{secs:.1} s in all"))
    }
    /// The radio worker keyed the radio on `dial`.
    pub fn keyed(&mut self, dial: Option<u64>) { self.state = State::Sending; self.rf_hz = dial.map(|d| d as f64 + self.tone()); }
    /// End now: the tone fades out over a few milliseconds and the radio returns to receive.
    pub fn abort(&mut self, why: &str) {
        if self.state == State::Sending { if let Some(j) = self.job.as_mut() { j.keyer.stop(); } self.state = State::Aborting; self.why.get_or_insert_with(|| why.into()); }
        else if self.state == State::Preparing { self.end(State::Aborted, Some(why.into())); }
    }
    /// It never got on the air.
    pub fn refuse(&mut self, why: &str) { self.end(State::Refused, Some(why.into())); }
    /// Something went wrong; transmitting needs to be enabled again.
    pub fn fault(&mut self, why: &str) { let was = self.req || self.active(); self.armed = false; if was { self.end(State::Fault, Some(why.into())); } }
    fn end(&mut self, s: State, why: Option<String>) { self.req = false; self.state = s; self.why = why; if s != State::Fault { self.job = None; } }
    /// Put the audio the next write needs into `queue`. True when the over is complete and the radio should un-key.
    pub fn fill(&mut self, p: &TxPacer, now: Duration, queue: &mut VecDeque<u8>) -> bool {
        let lead = p.lead_seconds(now);
        if lead < 0.0 { if !self.dry { self.gaps += 1; } self.dry = true; } else { self.dry = false; }
        if lead < -STALL_S && self.state == State::Sending { self.abort("the computer fell behind, so the over was ended"); }
        let Some(j) = self.job.as_mut() else { return true };
        j.lead = lead.max(0.0);
        if j.drained { return true; }
        let want = p.wanted(now);
        while queue.len() < want { match j.keyer.sample() { Some(v) => queue.push_back(encode(v)), None => { j.drained = true; queue.resize(want, 0x80); } } }
        false
    }
    /// The un-key command has been written.
    pub fn unkeyed(&mut self) { self.req = false; if self.state == State::Sending { self.state = State::Returning; } self.waiting = true; }
    /// Receive audio has arrived since the un-key: only now is the radio known to be receiving.
    pub fn receiving(&mut self) {
        if !self.waiting { return; }
        self.waiting = false;
        match self.state { State::Returning => self.state = State::Done, State::Aborting => self.state = State::Aborted, _ => {} }
    }
    /// `unknown`: the radio may be transmitting without anyone being able to tell.
    pub fn json(&self, unknown: bool, keyed: bool) -> String {
        let (a, b, c, t, total) = match &self.job {
            Some(j) => { let t = (j.keyer.elapsed() - j.lead).max(0.0); let (a, b, c) = progress(&j.text, if self.state == State::Preparing { None } else { j.keyer.symbol_at(t) }, self.state != State::Preparing); (a, b, c, t.min(j.keyer.end()), j.keyer.end()) },
            None => Default::default(),
        };
        format!("TRUSDX_CWX {{\"armed\":{},\"state\":\"{}\",\"keyed\":{keyed},\"why\":{},\"unknown\":{unknown},\"sent\":{},\"now\":{},\"rest\":{},\"elapsed\":{t:.1},\"total\":{total:.1},\"rf_hz\":{},\"gaps\":{}}}",
            self.armed, self.state.name(), json_opt(self.why.as_deref().map(json_str)), json_str(&a), json_str(&b), json_str(&c), json_opt(self.rf_hz.map(|f| format!("{f:.0}"))), self.gaps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }
    fn ready(text: &str) -> CwTx { let mut c = CwTx { armed: true, ..Default::default() }; c.prepare(&format!("wpm=25 tone=600\t{text}"), 60.0).unwrap(); c.keyed(Some(7_030_000)); c }
    /// Run the pacer every `step` ms; returns the audio after the 160 ms lead-in.
    fn air(c: &mut CwTx, step: u64, mut each: impl FnMut(u64, &mut CwTx)) -> Vec<u8> {
        let (mut p, first) = TxPacer::key(ms(0)); let mut q = VecDeque::new(); let mut out = first[4..].to_vec(); let mut t = 0;
        while !p.finished() { t += step; each(t, c); if !p.unkeying() && c.fill(&p, ms(t), &mut q) { p.begin_unkey(); } out.extend(p.pump(ms(t), &mut q)); assert!(t < 60_000); }
        assert!(p.underrun_bytes == 0, "no padding inside the over"); c.unkeyed();
        out
    }
    #[test] fn needs_enabling_and_sendable_text_within_the_limit() {
        let mut c = CwTx::default(); assert!(c.prepare("wpm=20\tCQ", 60.0).unwrap_err().contains("not enabled"));
        c.armed = true;
        for bad in ["wpm=20", "wpm=20\t", "wpm=20\tÉ", "wpm=99\tCQ", "tone=5\tCQ"] { assert!(c.prepare(bad, 60.0).is_err(), "{bad}"); }
        assert!(c.prepare(&format!("wpm=5\t{}", "CQ ".repeat(30)), 60.0).unwrap_err().contains("limit")); assert!(!c.req);
        c.prepare("wpm=20\tCQ", 60.0).unwrap(); assert!(c.prepare("wpm=20\tCQ", 60.0).is_err(), "one at a time");
    }
    #[test] fn audio_is_exact_and_progress_follows_it() {
        let mut c = ready("CQ TEST"); let mut seen = Vec::new();
        let a = air(&mut c, 5, |_, c| { let j = c.json(false, true); let s = j.split("\"now\":\"").nth(1).unwrap().split('"').next().unwrap().to_string(); if seen.last() != Some(&s) { seen.push(s); } });
        assert_eq!(seen.iter().filter(|s| !s.is_empty()).cloned().collect::<String>(), "CQTEST");
        // The same bytes whatever the worker's rhythm.
        let b = air(&mut ready("CQ TEST"), 13, |_, _| {});
        let body = |v: &[u8]| { let v = v.strip_suffix(b";RX;;UA2;").unwrap(); let f = v.iter().position(|b| *b != 0x80).unwrap(); let l = v.iter().rposition(|b| *b != 0x80).unwrap(); v[f..=l].to_vec() };
        assert!(body(&a) == body(&b));
        assert_eq!(c.state, State::Returning); c.receiving(); assert_eq!(c.state, State::Done); assert!(!c.active());
    }
    #[test] fn abort_is_quick_and_clean() {
        let mut c = ready("CQ CQ CQ CQ"); let mut at = 0;
        let a = air(&mut c, 5, |t, c| if t == 1000 { c.abort("stopped"); at = t; });
        assert!(a.len() as f64 / NG_TX_HZ < 1.0 + 0.006 + 0.06 + 0.06 + 0.01, "{}", a.len() as f64 / NG_TX_HZ);
        assert_eq!(c.state, State::Aborting); c.receiving(); assert_eq!(c.state, State::Aborted);
    }
    #[test] fn words_can_be_added_while_sending_but_not_after() {
        let mut c = ready("CQ"); let mut ok = false;
        let long = air(&mut c, 5, |t, c| if t == 300 { ok = c.append("DE W1AW", 60.0).is_ok(); assert!(c.append("É", 60.0).is_err()); assert!(c.append(&"CQ ".repeat(200), 60.0).is_err()); });
        assert!(ok); let whole = air(&mut ready("CQ DE W1AW"), 5, |_, _| {}); assert!((long.len() as i64 - whole.len() as i64).abs() < 60, "{} {}", long.len(), whole.len());
        assert!(c.append("K", 60.0).is_err());
    }
    #[test] fn a_stalled_computer_ends_the_over() {
        let mut c = ready("CQ CQ CQ"); let (p, _) = TxPacer::key(ms(0)); let mut q = VecDeque::new();
        c.fill(&p, ms(10), &mut q); assert_eq!((c.gaps, c.state), (0, State::Sending));
        c.fill(&p, ms(100), &mut q); assert_eq!((c.gaps, c.state), (1, State::Sending));
        c.fill(&p, ms(400), &mut q); assert_eq!((c.gaps, c.state), (1, State::Aborting));
    }
    #[test] fn a_fault_disables_transmit() { let mut c = ready("CQ"); c.fault("cable"); assert!(!c.armed && !c.req && c.state == State::Fault && c.json(true, false).contains("\"unknown\":true")); }
}
