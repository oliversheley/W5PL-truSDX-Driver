//! Run an off-air recording (`--capture FILE`, raw radio stream) through the CW receiver, to see what it makes of it.
//!   cargo run --release --example cw_replay -- FILE [tone=HZ] [lo=HZ] [hi=HZ] [others=N] [from=S] [to=S] [detail=1]
//! Prints one line per over and signal: start time, tone, speed, text. Doubtful characters are in lower case.
use bierwave_engine::{cwdec::Item, cwrx::{Config, Receiver, RATE}, protocol::{Event, Framing, Parser}};
use std::collections::BTreeMap;
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let raw = std::fs::read(&args[0]).expect("recording");
    let mut cfg = Config { lo: 300.0, hi: 3300.0, others: 8, ..Default::default() };
    let (mut from, mut to, mut detail) = (0.0, 1e9, false);
    for a in &args[1..] {
        let (k, v) = a.split_once('=').expect("key=value"); let n: f64 = v.parse().expect("number");
        match k { "tone" => cfg.tone = Some(n), "lo" => cfg.lo = n, "hi" => cfg.hi = n, "others" => cfg.others = n as usize, "sens" => cfg.sensitivity = n, "bw" => cfg.bandwidth = n, "from" => from = n, "to" => to = n, "detail" => detail = n > 0.0, _ => panic!("unknown {k}") }
    }
    let mut audio = Vec::new();
    for e in Parser::new(Framing::Strict).feed(&raw, false) { if let Event::Audio(b) = e { audio.extend(b); } }
    let cut = |s: f64| ((s * RATE) as usize).min(audio.len());
    let (mut r, mut lines, mut n) = (Receiver::new(cfg), BTreeMap::<u32, (f64, f64, f64, f64, String)>::new(), 0usize);
    let print = |id: u32, l: &(f64, f64, f64, f64, String)| if !l.4.trim().is_empty() { println!("{:7.1} {id:3} {:5.0} Hz {:4.1} wpm {:5.1} dB  {}", l.0, l.1, l.2, l.3, l.4) };
    let mut ends = BTreeMap::<u32, f64>::new();
    for c in audio[cut(from)..cut(to)].chunks(160) {
        r.push(c); n += c.len(); let now = from + n as f64 / RATE;
        let mut views = r.nearby(); views.extend(r.selected());
        for e in r.take() {
            let v = views.iter().find(|v| v.id == e.id); let (hz, wpm, snr) = v.map_or((0.0, 0.0, 0.0), |v| (v.hz, v.wpm, v.snr_db));
            let l = lines.entry(e.id).or_insert((now, hz, wpm, snr, String::new()));
            match e.item { Item::Space => l.4.push(' '), Item::Char(c) => {
                let t = c.text.unwrap_or("▯"); l.4 += &if c.margin < 2.0 { t.to_lowercase() } else { t.to_string() };
                let gap = (c.start - ends.insert(e.id, c.end).unwrap_or(f64::NAN)) * wpm / 1.2;
                if detail { println!("    #{} {now:.1} {t} {} gap {gap:.1} margin {:.1} filled {:.2} {snr:.0} dB {wpm:.0} wpm", e.id, c.code, c.margin, c.filled.unwrap_or(f64::NAN)); }
            } }
            (l.1, l.2, l.3) = (hz, wpm, snr);
        }
        let done: Vec<u32> = lines.iter().filter(|(id, l)| l.4.len() > 110 || views.iter().find(|v| v.id == **id).is_none_or(|v| v.quiet_s > 6.0)).map(|(id, _)| *id).collect();
        for id in done { if let Some(l) = lines.remove(&id) { print(id, &l); } }
    }
    for (id, l) in &lines { print(*id, l); }
}
