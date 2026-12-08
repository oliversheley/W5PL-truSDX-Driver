//! Minimal JSON writing for the engine's one-line app messages (no serde dependency).
pub fn json_str(s:&str)->String {
    let mut out=String::with_capacity(s.len()+2);
    out.push('"');
    for c in s.chars() {
        match c { '"'=>out.push_str("\\\""), '\\'=>out.push_str("\\\\"), c if (c as u32)<0x20=>out.push_str(&format!("\\u{:04x}",c as u32)), c=>out.push(c) }
    }
    out.push('"'); out
}
pub fn json_opt<T:std::fmt::Display>(v:Option<T>)->String { v.map_or("null".into(),|v|v.to_string()) }
/// A float as a JSON number (non-finite values become null).
pub fn json_num(v:f64)->String { if v.is_finite() { format!("{v}") } else { "null".into() } }
#[cfg(test)]
mod tests { use super::*;
    #[test] fn escapes() { assert_eq!(json_str("a\"b\\c\n"),r#""a\"b\\c\u000a""#); assert_eq!(json_num(f64::NAN),"null"); assert_eq!(json_num(0.25),"0.25"); assert_eq!(json_opt(None::<u8>),"null"); }
}
