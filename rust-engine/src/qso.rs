//! Reading a contact: callsigns, reports, names and places in decoded text, and filling in message templates.
//! It only ever suggests; nothing here sends or logs anything.

fn letters(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase()) }
/// Is this a plausible amateur callsign (with or without /P, /QRP, F/... and the like)?
pub fn is_call(s: &str) -> bool { base_call(s).is_some() }
/// The callsign itself, without portable prefixes and suffixes.
pub fn base_call(s: &str) -> Option<&str> {
    if s.len() > 14 { return None; }
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() > 3 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())) { return None; }
    parts.into_iter().filter(|p| core(p)).max_by_key(|p| p.len())
}
fn core(s: &str) -> bool {
    if !(3..=7).contains(&s.len()) || !s.is_ascii() { return false; }
    let Some(i) = s.rfind(|c: char| c.is_ascii_digit()) else { return false };
    let (prefix, suffix) = (&s[..i], &s[i + 1..]);
    if !letters(suffix) || suffix.len() > 4 { return false; }
    let p: Vec<bool> = prefix.bytes().map(|b| b.is_ascii_uppercase()).collect();
    match p.as_slice() {
        [true] => "BFGIKMNRW".contains(prefix),
        [true, _] => !prefix.starts_with('Q'),
        [false, true] => !prefix.starts_with(['0', '1']),
        [false, true, true] => prefix.starts_with('3'),
        _ => false,
    }
}
/// A Maidenhead grid: 4 or 6 characters. RR73 is a sign-off, not a place.
pub fn is_grid(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() == 4 || b.len() == 6) && s != "RR73" && b[..2].iter().all(|c| (b'A'..=b'R').contains(c)) && b[2..4].iter().all(u8::is_ascii_digit)
        && b[4..].iter().all(|c| (b'A'..=b'X').contains(&c.to_ascii_uppercase()))
}
/// A signal report, with cut numbers written out (5NN is 599).
pub fn report(s: &str) -> Option<String> {
    let t = s.replace('N', "9"); let b = t.as_bytes();
    (b.len() == 3 && (b'1'..=b'5').contains(&b[0]) && b[1..].iter().all(|c| (b'1'..=b'9').contains(c))).then_some(t)
}

/// What the text of one station says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// The station sending, if it has identified; every other callsign heard, latest last.
    pub call: Option<String>, pub calls: Vec<String>,
    pub cq: bool, pub to_me: bool, pub ending: bool,
    pub rst: Option<String>, pub name: Option<String>, pub qth: Option<String>, pub grid: Option<String>,
}
const STOPS: [&str; 30] = ["BK", "K", "KN", "<KN>", "<AR>", "<BT>", "<SK>", "AR", "SK", "=", ".", "NAME", "OP", "NM", "RIG", "PWR", "ANT", "RST", "UR", "HW", "WX", "DE", "ES", "QTH", "TNX", "TU", "FB", "GRID", "AGE", "CPY"];
/// What a run of text that should begin with a callsign says: the callsign as often as it is there, and what follows.
/// A K at the end may belong to the callsign or mean "over": then both are returned, the likelier last, and no more.
fn run_of_calls(s: &str) -> Option<Vec<&str>> {
    let mut found: Vec<(&str, usize, &str)> = Vec::new();      // callsign, times, what follows
    for n in (3..=s.len().min(14)).rev() {
        let x = &s[..n]; if !is_call(x) || report_not_call(x) { continue; }
        let (mut rest, mut times) = (&s[n..], 1);
        while let Some(r) = rest.strip_prefix(x) { rest = r; times += 1; }
        let cut = rest.len() > 1 && x.starts_with(rest);       // the second time broke off
        if rest.is_empty() || cut || ["K", "KN", "<KN>", "<AR>", "<SK>", "<BT>", "AR", "BK", "EE"].contains(&rest) { found.push((x, times + usize::from(cut), rest)); }
    }
    if let Some(&(x, times, rest)) = found.iter().filter(|f| f.1 > 1).max_by_key(|f| f.1) { let mut v = vec![x; times.min(2)]; if !rest.is_empty() && !x.starts_with(rest) { v.push(rest); } return Some(v); }
    // Four letters after the digit are rare, and a K after three is not. The two dits of a goodbye are no part of a /1.
    if found.len() > 1 { found.retain(|f| !(f.0.contains('/') && f.0.ends_with("EE")) && base_call(f.0).is_some_and(|b| b.len() - b.rfind(|c: char| c.is_ascii_digit()).map_or(0, |i| i + 1) < 4)); }
    (!found.is_empty()).then(|| found.iter().map(|f| f.0).collect())
}
/// UR 5NN without the space looks like a Ukrainian callsign.
fn report_not_call(s: &str) -> bool { s == "UR5NN" }
/// Some leave no space between words: CQCQDEK0ABCK0ABCK is CQ CQ DE K0ABC K0ABC K. None if it is an ordinary word.
fn split_run(t: &str) -> Option<Vec<&str>> {
    if t == "UR5NN" { return Some(vec!["UR", "5NN"]); }
    if !t.is_ascii() || t.len() < 5 || is_call(t) { return None; }
    let (mut v, mut s) = (Vec::new(), t);
    while let Some(r) = s.strip_prefix("CQ") { v.push("CQ"); s = r; }
    if s.is_empty() { return Some(v); }
    for (i, _) in s.match_indices("DE") {
        let Some(mut who) = run_of_calls(&s[i + 2..]) else { continue };
        let mut to = if i == 0 { Vec::new() } else { match run_of_calls(&s[..i]) { Some(c) => c, None => continue } };
        // Two different readings: neither is certain to be the sender.
        let sure = who.len() == 1 || who[0] == who[1] || !is_call(who[1]);
        v.append(&mut to); if sure { v.push("DE"); } v.append(&mut who);
        return Some(v);
    }
    let mut who = run_of_calls(s)?; if v.is_empty() && who.first() != who.get(1) { return None; }
    v.append(&mut who); Some(v)
}
pub fn analyse(text: &str, mycall: &str) -> Facts {
    let w: Vec<&str> = text.split_whitespace().map(|t| t.trim_matches([',', '.', '?', ';', ':', '='])).filter(|t| !t.is_empty()).flat_map(|t| split_run(t).unwrap_or_else(|| vec![t])).collect();
    let mine = |c: &str| !mycall.is_empty() && base_call(c).is_some_and(|b| Some(b) == base_call(mycall));
    let mut f = Facts::default();
    let skip = |mut i: usize| { while w.get(i).is_some_and(|t| ["IS", "HR", "HERE", "NR", "NEAR"].contains(t)) { i += 1; } i };
    for (i, &t) in w.iter().enumerate() {
        match t {
            "CQ" => { f.cq = true; f.ending = false; },
            "73" | "<SK>" | "SK" | "CL" => f.ending = true,
            "NAME" | "OP" | "NM" => if let Some(n) = w.get(skip(i + 1)) { if letters(n) && (2..=12).contains(&n.len()) && !STOPS.contains(n) { f.name = Some((*n).into()); } },
            "QTH" => {
                let from = skip(i + 1);
                let mut v: Vec<&str> = w[from.min(w.len())..].iter().take_while(|t| !STOPS.contains(t) && !t.contains('▯') && !is_call(t) && !is_grid(t)).take(8).copied().collect();
                // Usually sent twice.
                if v.len() % 2 == 0 && v[..v.len() / 2] == v[v.len() / 2..] { v.truncate(v.len() / 2); }
                v.truncate(4);
                if !v.is_empty() && v[0].len() > 1 { f.qth = Some(v.join(" ")); }
            },
            _ => {},
        }
        if is_grid(t) { f.grid = Some(t.into()); }
        if let Some(r) = report(t) { if i > 0 && (["RST", "UR", "RPT"].contains(&w[i - 1]) || report(w[i - 1]).as_ref() == Some(&r)) { f.rst = Some(r); } }
        if is_call(t) {
            if mine(t) { f.to_me |= w.get(i + 1).is_some_and(|n| *n == "DE" || *n == t); continue; }
            f.calls.retain(|c| c != t); f.calls.push(t.into());
            // "DE X" or "DE X X": X is the one sending.
            if i > 0 && w[i - 1] == "DE" { f.call = Some(t.into()); }
        }
    }
    if f.cq { f.call = f.call.or_else(|| f.calls.last().cloned()); }
    f
}

/// Fill in a template's {NAMES}. Returns the text and the names that have no value.
pub fn expand(template: &str, value: impl Fn(&str) -> Option<String>) -> (String, Vec<String>) {
    let (mut out, mut missing) = (String::new(), Vec::new());
    let mut rest = template;
    while let Some(a) = rest.find('{') {
        out.push_str(&rest[..a]);
        let Some(b) = rest[a..].find('}') else { rest = &rest[a..]; break };
        let name = rest[a + 1..a + b].trim().to_ascii_uppercase();
        match value(&name).filter(|v| !v.trim().is_empty()) {
            Some(v) => out.push_str(v.trim()),
            None => { out.push_str(&rest[a..=a + b]); if !missing.contains(&name) { missing.push(name); } },
        }
        rest = &rest[a + b + 1..];
    }
    out.push_str(rest);
    (out, missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn callsigns() {
        for c in ["W1AW", "K0ABC", "KB0XYZ", "G4ABC", "DL2MAN", "9A1A", "2E0ABC", "VK2XYZ", "JA1ABC", "3DA0AB", "A61AB", "W1AW/4", "F/DL2MAN", "K1ABC/QRP", "VP8/G4ABC/P", "N1A"] { assert!(is_call(c), "{c}"); }
        for c in ["CQ", "579", "5NN", "599K", "QTH", "R5", "73", "DENVER", "", "/", "W1", "1AA1A", "Q1ABC", "EM28", "K0ABCDE", "W▯AW", "//", "5W", "100W", "40M"] { assert!(!is_call(c), "{c}"); }
        assert_eq!(base_call("F/DL2MAN/P"), Some("DL2MAN"));
    }
    #[test] fn reads_a_contact() {
        let f = analyse("CQ CQ CQ DE K0ABC K0ABC K", "N0XYZ");
        assert!(f.cq && !f.to_me && f.call.as_deref() == Some("K0ABC"));
        let f = analyse("N0XYZ DE K0ABC UR RST 5NN 5NN NAME BOB BOB QTH ST LOUIS MO ST LOUIS MO BK", "N0XYZ");
        assert!(f.to_me && !f.cq);
        assert_eq!((f.call.as_deref(), f.rst.as_deref(), f.name.as_deref(), f.qth.as_deref()), (Some("K0ABC"), Some("599"), Some("BOB"), Some("ST LOUIS MO")));
        assert_eq!(f.calls, ["K0ABC"]);
        let f = analyse("GRID EM28 TNX FER QSO 73 <SK>", ""); assert!(f.ending); assert_eq!(f.grid.as_deref(), Some("EM28"));
        assert_eq!(analyse("UR 73 RR73 QTH", ""), Facts { ending: true, ..Default::default() });
        assert_eq!(analyse("NAME ▯O▯ QTH ▯▯", ""), Facts::default());      // doubtful copy is not reported as fact
    }
    #[test] fn words_run_together() {
        let call = |t: &str| { let f = analyse(t, "N0XYZ"); (f.call, f.calls) };
        let one = |c: &str| (Some(c.to_string()), vec![c.to_string()]);
        for t in ["CQCQDEK0ABCK0ABCK", "CQCQDEK0ABC", "CQ CQ DEK0ABC K0ABC", "N0XYZDEK0ABC", "N0XYZ DEK0ABCK", "CQCQK0ABC", "CQ DE K0ABCK0ABC", "CQCQDEK0ABCK0A", "N0XYZN0XYZDEK0ABCKN"] { assert_eq!(call(t), one("K0ABC"), "{t}"); }
        assert_eq!(call("CQ CQCQDEKD3KOKD"), one("KD3KO"));     // heard on 40 m
        assert_eq!(call("CQDEK3Y/1K3Y/1"), one("K3Y/1"));
        assert_eq!(call("DEK3Y/1EE"), one("K3Y/1"));
        assert_eq!(call("K8EDDEK9UIY"), (Some("K9UIY".into()), vec!["K8ED".into(), "K9UIY".into()]));
        // KD3KOK, or KD3KO and "over"? Both are offered.
        assert_eq!(call("CQCQDEKD3KOK"), (Some("KD3KO".into()), vec!["KD3KOK".into(), "KD3KO".into()]));
        assert_eq!(call("N0XYZ DEKD3KOK").0, None);
        assert!(analyse("N0XYZDEK0ABC", "N0XYZ").to_me && analyse("CQCQCQ", "").cq);
        assert_eq!(analyse("UR5NN", "").rst.as_deref(), Some("599"));
        for t in ["DECEMBER", "DE73", "MODE", "5NN5NN", "DENVER", "FREEPORT", "599599", "DEK", "CODE4U", "INDEX", "K0▯BCDEK0ABC", "DE", "DEDEDE", "QRP5WDE"] { assert_eq!(analyse(t, "").calls, Vec::<String>::new(), "{t}"); }
        assert_eq!(analyse("DEK1DEF", "").call.as_deref(), Some("K1DEF")); assert_eq!(analyse("K1DEW", "").calls, ["K1DEW"]);
    }
    #[test] fn templates() {
        let v = |n: &str| match n { "MYCALL" => Some("N0XYZ".into()), "RST" => Some(String::new()), _ => None };
        assert_eq!(expand("{HISCALL} DE {MYCALL} {mycall} UR {RST} {RST} K", v), ("{HISCALL} DE N0XYZ N0XYZ UR {RST} {RST} K".into(), vec!["HISCALL".into(), "RST".into()]));
        assert_eq!(expand("CQ <SK>", v), ("CQ <SK>".into(), vec![]));
        assert_eq!(expand("A {B", v), ("A {B".into(), vec![]));
    }
}
