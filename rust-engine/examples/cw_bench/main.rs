//! Repeatable CW decoder benchmark. `cargo run --release --example cw_bench -- [grid|hard|quiet|cpu|all] [--old]`
//! SNR is dB in 2500 Hz (see cwsim.rs). Every run uses fixed seeds, so results can be compared between versions.
mod goertzel;
use goertzel::CwDecoder;
use bierwave_engine::{cwdec::Item, cwrx::{Config, Receiver}, cwsim::*};
use std::time::Instant;

struct Out { text: String, hz: f64, wpm: f64, first: Option<f64>, sure: (usize, usize) }
fn run(audio: &[u8], old: bool, tone: Option<f64>) -> Out {
    let mut o = Out { text: String::new(), hz: 0.0, wpm: 0.0, first: None, sure: (0, 0) };
    if old {
        let mut d = CwDecoder::new(tone.unwrap_or(0.0));
        for (i, c) in audio.chunks(156).enumerate() { d.push(c); let t = d.take_text(); if !t.trim().is_empty() && o.first.is_none() { o.first = Some(i as f64 * 0.02); } o.text += &t; }
        o.hz = d.tone_hz(); o.wpm = d.wpm(); return o;
    }
    let mut r = Receiver::new(Config { tone, ..Default::default() });
    for (i, c) in audio.chunks(156).enumerate() {
        r.push(c);
        for e in r.take() { match e.item { Item::Space => o.text.push(' '), Item::Char(c) => { if o.first.is_none() { o.first = Some(i as f64 * 0.02); } if c.margin >= 4.0 { o.sure.0 += 1 } else { o.sure.1 += 1 } o.text += c.text.unwrap_or("*"); } } }
        if let Some(v) = r.selected() { if v.copying { o.hz = v.hz; o.wpm = v.wpm; } }
    }
    r.flush(); for e in r.take() { match e.item { Item::Space => o.text.push(' '), Item::Char(c) => o.text += c.text.unwrap_or("*") } }
    o
}
fn distance<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() { let mut d = row[0]; row[0] = i + 1; for (j, y) in b.iter().enumerate() { let n = (d + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1); d = row[j + 1]; row[j + 1] = n; } }
    row[b.len()]
}
#[derive(Default, Clone)]
struct Score { chars: usize, errs: usize, words: usize, werrs: usize, calls: usize, hits: usize, acq: f64, acqn: usize, dw: f64, df: f64, n: usize }
impl Score {
    fn add(&mut self, sent: &str, calls: &[String], o: &Out, s: &Signal, secs: f64) {
        let norm = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let (a, b) = (norm(sent), norm(&o.text));
        self.chars += a.chars().count(); self.errs += distance(&a.chars().collect::<Vec<_>>(), &b.chars().collect::<Vec<_>>());
        let (wa, wb): (Vec<_>, Vec<_>) = (a.split(' ').collect(), b.split(' ').collect());
        self.words += wa.len(); self.werrs += distance(&wa, &wb);
        for c in calls { self.calls += 1; if wb.contains(&c.as_str()) { self.hits += 1; } }
        if let Some(f) = o.first { self.acq += f - s.start_s; self.acqn += 1; }
        self.n += 1; self.dw += (o.wpm - s.wpm).abs() / s.wpm; self.df += (o.hz - (s.tone_hz + s.drift_hz_min * secs / 60.0)).abs();
    }
    fn cer(&self) -> f64 { 100.0 * self.errs as f64 / self.chars.max(1) as f64 }
    fn line(&self) -> String { format!("CER {:5.1}%  WER {:5.1}%  calls {:3.0}%  first text {:4.1} s  speed {:4.1}%  tone {:4.1} Hz", self.cer(), 100.0 * self.werrs as f64 / self.words.max(1) as f64, 100.0 * self.hits as f64 / self.calls.max(1) as f64, self.acq / self.acqn.max(1) as f64, 100.0 * self.dw / self.n.max(1) as f64, self.df / self.n.max(1) as f64) }
}
fn message(rng: &mut Rng) -> (String, Vec<String>) {
    let (a, b) = (callsign(rng), callsign(rng));
    (format!("CQ CQ DE {a} {a} K {a} DE {b} UR RST 579 579 NAME BOB QTH DENVER CO BK"), vec![a, b])
}
fn trial(old: bool, seed: u64, f: impl Fn(&mut Signal, &mut Channel)) -> Score {
    let mut rng = Rng::new(seed); let (text, calls) = message(&mut rng);
    let mut s = Signal { text: text.clone(), ..Default::default() }; let mut c = Channel { seed: seed * 7 + 1, ..Default::default() };
    f(&mut s, &mut c); let text = s.text.clone(); c.signals.insert(0, s.clone());
    let audio = render(&c, 1.5); let o = run(&audio, old, None);
    if std::env::var("SHOW").is_ok() { println!("   {text}\n   {}", o.text); }
    let mut r = Score::default(); r.add(&text, &calls, &o, &s, audio.len() as f64 / RATE); r
}
fn many(old: bool, n: u64, f: impl Fn(&mut Signal, &mut Channel) + Sync) -> Score {
    let parts: Vec<Score> = std::thread::scope(|t| { let hs: Vec<_> = (0..n).map(|i| { let f = &f; t.spawn(move || trial(old, 100 + i, f)) }).collect(); hs.into_iter().map(|h| h.join().unwrap()).collect() });
    let mut r = Score::default();
    for p in parts { r.chars += p.chars; r.errs += p.errs; r.words += p.words; r.werrs += p.werrs; r.calls += p.calls; r.hits += p.hits; r.acq += p.acq; r.acqn += p.acqn; r.dw += p.dw; r.df += p.df; r.n += p.n; }
    r
}
const WPMS: [f64; 9] = [5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 50.0];
const TONES: [f64; 6] = [400.0, 500.0, 600.0, 700.0, 800.0, 1000.0];
const SNRS: [f64; 7] = [30.0, 20.0, 10.0, 5.0, 0.0, -5.0, -10.0];
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect(); let old = args.iter().any(|a| a == "--old");
    let what = args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or("all".into()); let on = |k: &str| what == k || what == "all";
    println!("decoder: {}", if old { "Goertzel threshold (old)" } else { "maximum likelihood" });
    if on("grid") {
        println!("Character error rate %, machine sending, average of {} tones", TONES.len()); print!(" WPM |"); for s in SNRS { print!("{s:>7.0} dB"); } println!();
        for w in WPMS { print!("{w:>4} |"); for s in SNRS {
            let r = many(old, TONES.len() as u64, |g, c| { g.wpm = w; g.snr_db = s; g.tone_hz = TONES[(c.seed as usize / 7 - 100) % 6]; if w < 9.0 { g.text = g.text.split(" K ").next().unwrap().into(); } });
            print!("{:>10.1}", r.cer()); } println!(); }
    }
    if what == "one" {     // WPM=.. SNR=..: shows the text
        let v = |k: &str| std::env::var(k).unwrap().parse::<f64>().unwrap(); let (w, n) = (v("WPM"), v("SNR"));
        println!("{}", many(old, TONES.len() as u64, |g, c| { g.wpm = w; g.snr_db = n; g.tone_hz = TONES[(c.seed as usize / 7 - 100) % 6]; if w < 9.0 { g.text = g.text.split(" K ").next().unwrap().into(); } }).line());
    }
    if what == "soak" {     // hours of contacts through the whole receive side, waterfall included
        let rss = || std::fs::read_to_string("/proc/self/statm").ok().and_then(|t| t.split(' ').nth(1).and_then(|v| v.parse::<f64>().ok())).map_or(0.0, |p| p * 4096.0 / 1e6);
        let hours: f64 = std::env::var("HOURS").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let mut c = bierwave_engine::cwio::Console::new(); c.command("fall=1 row=100 fft=2048 others=2").unwrap();
        let (mut rng, mut secs, mut chars, mut errs, mut worst, mut last) = (Rng::new(1), 0.0, 0, 0, 0.0f64, String::new()); let (t, mut first) = (Instant::now(), 0.0);
        while secs < hours * 3600.0 {
            let (text, _) = message(&mut rng); let s = Signal { text: text.clone(), tone_hz: 450.0 + 400.0 * rng.uniform(), wpm: 12.0 + 20.0 * rng.uniform(), snr_db: 10.0, jitter: 0.04, start_s: 12.0, ..Default::default() };
            let a = render(&Channel { signals: vec![s], seed: rng.next_u64(), ..Default::default() }, 1.0); let mut got = String::new();
            for b in a.chunks(160) { let x = Instant::now(); c.push(b); worst = worst.max(x.elapsed().as_secs_f64()); for l in c.take() { if l.starts_with("TRUSDX_CWM") { got.extend(l.split("\"id\":0,\"t\":\"").skip(1).map(|p| p.split('"').next().unwrap().to_string())); last = l; } } }
            secs += a.len() as f64 / RATE; let g: Vec<char> = got.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect(); let w: Vec<char> = text.chars().collect(); errs += distance(&w, &g); chars += w.len();
            if first == 0.0 && secs > 300.0 { first = rss(); }
        }
        println!("{:.1} h of audio in {:.0} s ({:.1}% of one core); CER {:.2}% of {chars}; memory {first:.1} MB after 5 min, {:.1} MB at the end; slowest 20 ms block {:.0} ms; character delay {}", secs / 3600.0, t.elapsed().as_secs_f64(), 100.0 * t.elapsed().as_secs_f64() / secs, 100.0 * errs as f64 / chars as f64, rss(), worst * 1000.0, last.split("\"latency\":").nth(1).and_then(|l| l.split(',').next()).unwrap_or("?"));
    }
    if what == "sure" {     // how well "doubtful" marks the wrong characters
        for (name, snr, jit, fade) in [("clean +20 dB", 20.0, 0.0, 0.0), ("hand 10%, +5 dB", 5.0, 0.1, 0.0), ("-7 dB", -7.0, 0.05, 0.0), ("fade 15 dB, +3 dB", 3.0, 0.08, 15.0)] {
            let mut bins = vec![(0usize, 0usize); 8];
            for seed in 0..12u64 {
                let mut rng = Rng::new(500 + seed); let (text, _) = message(&mut rng);
                let s = Signal { text, snr_db: snr, jitter: jit, fade_db: fade, wpm: 18.0, ..Default::default() };
                let c = Channel { signals: vec![s.clone()], seed: 40 + seed, ..Default::default() }; let a = render(&c, 1.0);
                let truth = keying(&s, &mut Rng::new(c.seed)); let syms = bierwave_engine::morse::encode(&s.text, bierwave_engine::morse::Unsupported::Reject).symbols;
                let mut r = Receiver::new(Config::default());
                for b in a.chunks(156) { r.push(b); for e in r.take() { if let Item::Char(c) = e.item {
                    // Right if the character really sent at this time is the same one (times are 24 ms + filter late).
                    let at = (c.start + c.end) / 2.0 - 0.07; let best = truth.iter().min_by(|x, y| ((x.on + x.off) / 2.0 - at).abs().total_cmp(&((y.on + y.off) / 2.0 - at).abs())).unwrap();
                    let ok = Some(syms[best.symbol].text.as_str()) == c.text || syms[best.symbol].code == c.code;
                    let i = ((c.margin.max(0.0) / 2.0) as usize).min(7); bins[i].0 += 1; if !ok { bins[i].1 += 1; }
                } } }
            }
            println!("{name:<20} {}", bins.iter().enumerate().map(|(i, b)| format!("{}+: {}/{}", i * 2, b.1, b.0)).collect::<Vec<_>>().join("  "));
        }
    }
    if on("hard") {
        let n = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
        let only = std::env::var("ONLY").unwrap_or_default();
        let show = |name: &str, r: Score| println!("{name:<34} {}", r.line());
        if "clean, +20 dB, 20 WPM".contains(&only) { show("clean, +20 dB, 20 WPM", many(old, n, |_, _| {})); }
        if "hand sent 8%, +10 dB".contains(&only) { show("hand sent 8%, +10 dB", many(old, n, |g, _| { g.jitter = 0.08; g.snr_db = 10.0; })); }
        if "hand sent 15%, +10 dB".contains(&only) { show("hand sent 15%, +10 dB", many(old, n, |g, _| { g.jitter = 0.15; g.snr_db = 10.0; })); }
        if "fading 15 dB / 6 s, +5 dB peak".contains(&only) { show("fading 15 dB / 6 s, +5 dB peak", many(old, n, |g, _| { g.fade_db = 15.0; g.fade_s = 6.0; g.snr_db = 5.0; })); }
        if "fading 20 dB / 3 s, +10 dB peak".contains(&only) { show("fading 20 dB / 3 s, +10 dB peak", many(old, n, |g, _| { g.fade_db = 20.0; g.fade_s = 3.0; g.snr_db = 10.0; })); }
        if "drift 30 Hz/min, 0 dB".contains(&only) { show("drift 30 Hz/min, 0 dB", many(old, n, |g, _| { g.drift_hz_min = 30.0; g.snr_db = 0.0; })); }
        if "static crashes 3/s, +5 dB".contains(&only) { show("static crashes 3/s, +5 dB", many(old, n, |g, c| { c.impulses = 3.0; g.snr_db = 5.0; })); }
        if "QRM +60 Hz same level, +10 dB".contains(&only) { show("QRM +60 Hz same level, +10 dB", many(old, n, |g, c| { g.snr_db = 10.0; c.signals.push(Signal { text: "TEST DE W1AW W1AW TEST DE W1AW W1AW TEST TEST DE W1AW".into(), tone_hz: 660.0, snr_db: 9.0, wpm: 24.0, start_s: 1.5, ..Default::default() }); })); }
        if "QRM +100 Hz 10 dB stronger".contains(&only) { show("QRM +100 Hz 10 dB stronger", many(old, n, |g, c| { g.snr_db = 5.0; c.signals.push(Signal { text: "TEST DE W1AW W1AW TEST DE W1AW W1AW TEST TEST DE W1AW".into(), tone_hz: 700.0, snr_db: 15.0, wpm: 24.0, start_s: 4.0, ..Default::default() }); })); }
        if "Farnsworth 18/8, +10 dB".contains(&only) { show("Farnsworth 18/8, +10 dB", many(old, n, |g, _| { g.wpm = 18.0; g.overall = Some(8.0); g.snr_db = 10.0; })); }
        if "hand 10%, fade 10 dB, -2 dB, 15 WPM".contains(&only) { show("hand 10%, fade 10 dB, -2 dB, 15 WPM", many(old, n, |g, _| { g.jitter = 0.10; g.fade_db = 10.0; g.snr_db = -2.0; g.wpm = 15.0; })); }
    }
    if on("quiet") {
        let count: Vec<(usize, usize)> = std::thread::scope(|t| { let hs: Vec<_> = (0..12u64).map(|i| t.spawn(move || { let c = Channel { seed: 900 + i, impulses: if i % 3 == 0 { 2.0 } else { 0.0 }, noise: [0.01, 0.03, 0.1][i as usize % 3], ..Default::default() }; let a = Source::new(&c).bytes((300.0 * RATE) as usize); let o = run(&a, old, if i % 2 == 0 { None } else { Some(600.0) }); (o.text.split_whitespace().map(str::len).sum::<usize>(), run(&vec![128u8; (20.0 * RATE) as usize], old, None).text.trim().len()) })).collect(); hs.into_iter().map(|h| h.join().unwrap()).collect() });
        println!("False characters in 60 minutes of noise (20 of them with static crashes): {}; in digital silence: {}", count.iter().map(|c| c.0).sum::<usize>(), count.iter().map(|c| c.1).sum::<usize>());
    }
    if on("cpu") && !old {
        for others in [0, 2, 4, 8] {
            let sig = |i: usize| Signal { text: "CQ CQ DE K0ABC K0ABC K ".repeat(2), tone_hz: 350.0 + 90.0 * i as f64, wpm: 16.0 + i as f64 * 2.0, snr_db: 15.0, ..Default::default() };
            let a = render(&Channel { signals: (0..=others).map(sig).collect(), ..Default::default() }, 0.0);
            let mut r = Receiver::new(Config { others, ..Default::default() }); let t = Instant::now(); let mut worst = 0.0f64;
            for c in a.chunks(156) { let x = Instant::now(); r.push(c); r.take(); worst = worst.max(x.elapsed().as_secs_f64()); }
            let secs = a.len() as f64 / RATE; println!("{} decoder(s): {:.2}% of one core, {:.0}x real time, slowest 20 ms block {:.1} ms", others + 1, 100.0 * t.elapsed().as_secs_f64() / secs, secs / t.elapsed().as_secs_f64(), worst * 1000.0);
        }
    }
}
