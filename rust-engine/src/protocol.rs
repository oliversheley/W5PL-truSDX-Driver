//! Incremental USB CAT / unsigned PCM8 parser, with bounded CAT frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing { Strict, Legacy }
#[derive(Debug, PartialEq, Eq)]
pub enum Event { Audio(Vec<u8>), Cat(Vec<u8>), Malformed }
#[derive(Default, Debug, PartialEq, Eq)]
enum State { #[default] Boundary, Cat, Audio, Discard }
pub struct Parser {
    framing: Framing,
    state: State,
    pending: Vec<u8>,
    /// Receive audio bytes that arrived while transmitting (ignored). A radio that keeps streaming after `TX0;`
    /// did not switch to transmit.
    pub ignored_audio: u64,
}
impl Parser {
    pub const MAX_CAT: usize = 128;
    pub fn new(framing: Framing) -> Self {
        Self { framing, state: State::Boundary, pending: Vec::new(), ignored_audio: 0 }
    }
    pub fn reset(&mut self) { self.state = State::Boundary; self.pending.clear(); }
    pub fn feed(&mut self, input: &[u8], tx_possible: bool) -> Vec<Event> {
        let mut events = Vec::new();
        let mut samples = Vec::new();
        fn flush(samples: &mut Vec<u8>, events: &mut Vec<Event>) {
            if !samples.is_empty() { events.push(Event::Audio(std::mem::take(samples))); }
        }
        for &b in input {
            match self.state {
                State::Audio => {
                    if b == b';' {
                        flush(&mut samples, &mut events);
                        self.state = State::Boundary;
                    } else if !tx_possible { samples.push(b); } else { self.ignored_audio += 1; }
                }
                State::Discard => if b == b';' { self.state = State::Boundary; },
                State::Boundary => {
                    if b == b';' { continue; }
                    if b.is_ascii_uppercase() || b == b'?' {
                        self.pending.push(b);
                        self.state = State::Cat;
                    } else if self.framing == Framing::Legacy && !tx_possible {
                        self.state = State::Audio;
                        samples.push(b);
                    } else {
                        events.push(Event::Malformed);
                        self.state = State::Discard;
                    }
                }
                State::Cat => {
                    if self.pending == b"U" && b == b'S' {
                        self.pending.clear();
                        self.state = State::Audio;
                    } else if b == b';' {
                        self.pending.push(b);
                        if valid_reply(&self.pending) {
                            events.push(Event::Cat(std::mem::take(&mut self.pending)));
                        } else {
                            self.pending.clear();
                            events.push(Event::Malformed);
                        }
                        self.state = State::Boundary;
                    } else if self.pending.len() >= Self::MAX_CAT - 1 {
                        self.pending.clear();
                        events.push(Event::Malformed);
                        self.state = State::Discard;
                    } else if !(32..=126).contains(&b) {
                        if self.framing == Framing::Legacy && !tx_possible {
                            samples.append(&mut self.pending);
                            samples.push(b);
                            self.state = State::Audio;
                        } else {
                            self.pending.clear();
                            events.push(Event::Malformed);
                            self.state = State::Discard;
                        }
                    } else { self.pending.push(b); }
                }
            }
        }
        flush(&mut samples, &mut events);
        events
    }
}
fn valid_reply(d: &[u8]) -> bool {
    if d == b"?;" || d == b"E;" { return true; }
    d.len() >= 3 && d.ends_with(b";") &&
        d[..2].iter().all(u8::is_ascii_uppercase) &&
        d[2..d.len()-1].iter().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b" +-".contains(b))
}
/// Only passive read commands allowed by the first hardware prototype.
pub fn rx_query(d: &[u8]) -> bool {
    matches!(d, b"FA;" | b"FB;" | b"MD;" | b"IF;" | b"ID;")
}
#[cfg(test)]
mod tests {
    use super::*;
    fn collect(chunks: &[&[u8]]) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut p = Parser::new(Framing::Strict);
        let (mut audio, mut cat) = (Vec::new(), Vec::new());
        for chunk in chunks {
            for e in p.feed(chunk, false) {
                match e { Event::Audio(a) => audio.extend(a), Event::Cat(c) => cat.push(c), Event::Malformed => panic!("invalid frame") }
            }
        }
        (audio, cat)
    }
    #[test] fn every_split() {
        let wire = b"US\x80\x81;FA00014074000;US\x82\x83;MD2;";
        for i in 0..=wire.len() {
            assert_eq!(collect(&[&wire[..i], &wire[i..]]), (vec![128,129,130,131], vec![b"FA00014074000;".to_vec(), b"MD2;".to_vec()]));
        }
        let parts: Vec<_> = wire.chunks(1).collect();
        assert_eq!(collect(&parts), collect(&[wire]));
    }
    #[test] fn marker_is_not_audio() {
        let mut p = Parser::new(Framing::Strict);
        assert!(p.feed(b"US;;", false).is_empty());
    }
    #[test] fn bounded_and_recovers() {
        let mut p = Parser::new(Framing::Strict);
        assert_eq!(p.feed(&vec![b'F'; 10000], false), vec![Event::Malformed]);
        assert!(p.pending.len() <= Parser::MAX_CAT);
        assert_eq!(p.feed(b";US\x80;", false), vec![Event::Audio(vec![128])]);
    }
    #[test] fn reset_before_tx_error() {
        let mut p = Parser::new(Framing::Strict);
        p.feed(b"US\x80", false);
        p.reset();
        assert!(p.feed(b"E", true).is_empty());
        assert_eq!(p.feed(b";", true), vec![Event::Cat(b"E;".to_vec())]);
    }
    #[test] fn legacy_audio_and_tx_inhibit() {
        let mut p = Parser::new(Framing::Legacy);
        assert_eq!(p.feed(b"\x80\x81;", false), vec![Event::Audio(vec![128,129])]);
        assert_eq!(p.feed(b"\x80\x81;", true), vec![Event::Malformed]);
    }
    #[test] fn all_legal_audio_byte_values_and_random_chunks() {
        // Legacy firmware reserves ';' and bumps that sample to the next value.
        let expected:Vec<u8>=(0..=255).filter(|b|*b!=b';').collect();
        let mut wire=b"US".to_vec(); wire.extend(&expected); wire.extend(b";FA00007038600;");
        let mut seed=0x1234_5678u32;
        for _ in 0..256 {
            let mut at=0; let mut chunks=Vec::new();
            while at<wire.len() {
                seed=seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let end=(at+1+(seed as usize%31)).min(wire.len());
                chunks.push(&wire[at..end]); at=end;
            }
            assert_eq!(collect(&chunks),(expected.clone(),vec![b"FA00007038600;".to_vec()]));
        }
    }
    #[test] fn random_noise_never_grows_cat_state_unbounded() {
        let mut seed=1u32;
        let mut parser=Parser::new(Framing::Strict);
        for _ in 0..10000 {
            let bytes:Vec<u8>=(0..17).map(|_|{seed=seed.wrapping_mul(1664525).wrapping_add(1013904223);(seed>>24) as u8}).collect();
            parser.feed(&bytes,false);
            assert!(parser.pending.len()<=Parser::MAX_CAT);
        }
        parser.reset();
        assert_eq!(parser.feed(b"US\x80;",false),vec![Event::Audio(vec![128])]);
    }
    #[test] fn reject_setters() {
        for d in [b"TX0;".as_slice(), b"KY TEST;", b"FA00007040000;", b"FA;TX;", b"RX;", b"tx;"] {
            assert!(!rx_query(d));
        }
        assert!(rx_query(b"FA;"));
    }
}
