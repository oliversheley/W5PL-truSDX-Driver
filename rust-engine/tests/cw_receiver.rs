//! The CW receiver against synthetic signals and independently made recordings.
use bierwave_engine::{cwdec::Item, cwrx::{Config, Event, Receiver}, cwsim::*};

fn listen(r: &mut Receiver, audio: &[u8]) -> Vec<Event> { let mut v = Vec::new(); for c in audio.chunks(160) { r.push(c); v.extend(r.take()); } v }
fn text(ev: &[Event], id: u32) -> String {
    ev.iter().filter(|e| e.id == id).map(|e| match &e.item { Item::Space => " ".to_string(), Item::Char(c) => c.text.unwrap_or("▯").to_string() }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}
fn copy(cfg: Config, c: &Channel) -> (String, Receiver) { let mut r = Receiver::new(cfg); let mut e = listen(&mut r, &render(c, 1.0)); r.flush(); e.extend(r.take()); (text(&e, 0), r) }
fn one(s: Signal) -> Channel { Channel { signals: vec![s], ..Default::default() } }

/// Every supported speed and every tone, machine sent at +20 dB: not one error allowed.
fn clean(wpm: f64) {
    const TEXT: &str = "CQ DE W1AW/7 UR 579 JKLM XYZ?";
    std::thread::scope(|t| for tone in [400.0, 500.0, 600.0, 700.0, 800.0, 1000.0] { t.spawn(move || {
        let body = if wpm < 10.0 { "CQ DE W1AW/7" } else { TEXT };
        let (got, r) = copy(Config::default(), &one(Signal { text: body.into(), wpm, tone_hz: tone, ..Default::default() }));
        assert_eq!(got, body, "{wpm} WPM, {tone} Hz");
        let v = r.selected().unwrap(); assert!((v.hz - tone).abs() < 1.5 && (v.wpm / wpm - 1.0).abs() < 0.05, "{v:?}");
    }); });
}
#[test] fn clean_copy_slow() { clean(5.0); clean(10.0); }
#[test] fn clean_copy_medium() { clean(15.0); clean(20.0); clean(25.0); }
#[test] fn clean_copy_fast() { clean(30.0); clean(35.0); clean(40.0); clean(50.0); }

#[test] fn independent_recordings() {
    for (data, want) in [(&include_bytes!("fixtures/cw_clean_22wpm_650hz.u8")[..], "CQ CQ DE VE3QRS/7 VE3QRS/7 <AR> K"), (include_bytes!("fixtures/cw_weak_15wpm_540hz.u8"), "N0XYZ DE G4ABC UR 559 559 <BT>"), (include_bytes!("fixtures/cw_hand_18wpm_drift.u8"), "QTH BOISE ID? 73 <SK> EE")] {
        let mut r = Receiver::new(Config::default()); let mut e = listen(&mut r, data); r.flush(); e.extend(r.take());
        assert_eq!(text(&e, 0).replace('+', "<AR>").replace('=', "<BT>"), want);
    }
}
#[test] fn weak_signal() { let (t, _) = copy(Config::default(), &one(Signal { text: "CQ CQ DE K0ABC K0ABC K".into(), snr_db: -5.0, ..Default::default() })); assert_eq!(t, "CQ CQ DE K0ABC K0ABC K"); }
#[test] fn silence_and_noise_print_nothing() {
    let mut r = Receiver::new(Config { tone: Some(600.0), ..Default::default() }); assert!(listen(&mut r, &vec![128; 120_000]).is_empty());
    for tone in [None, Some(600.0)] {
        let mut r = Receiver::new(Config { tone, ..Default::default() });
        let e = listen(&mut r, &Source::new(&Channel { seed: 77, noise: 0.05, ..Default::default() }).bytes((60.0 * RATE) as usize)); assert_eq!(text(&e, 0), "");
    }
}
#[test] fn a_steady_carrier_is_not_text() {
    let mut k = Rng::new(4);
    let a: Vec<u8> = (0..(20.0 * RATE) as usize).map(|i| to_byte(0.2 * (std::f64::consts::TAU * 700.0 * i as f64 / RATE).sin() + 0.02 * k.normal())).collect();
    for tone in [None, Some(700.0)] { let mut r = Receiver::new(Config { tone, ..Default::default() }); let e = listen(&mut r, &a); assert!(text(&e, 0).len() <= 1, "{}", text(&e, 0)); }
}
#[test] fn follows_drift_unless_locked() {
    let s = Signal { text: "CQ CQ DE K0ABC K0ABC K CQ CQ DE K0ABC K0ABC K".into(), drift_hz_min: 60.0, ..Default::default() };
    let (t, r) = copy(Config::default(), &one(s.clone())); assert_eq!(t, s.text); let end = 600.0 + 60.0 * (render(&one(s.clone()), 0.0).len() as f64 / RATE) / 60.0;
    assert!((r.selected().unwrap().hz - end).abs() < 6.0, "{} {end}", r.selected().unwrap().hz);
    let (_, r) = copy(Config { tone: Some(600.0), track: false, ..Default::default() }, &one(s)); assert_eq!(r.selected().unwrap().hz, 600.0);
}
#[test] fn keeps_its_signal_when_a_stronger_one_appears() {
    let want = "CQ CQ DE K0ABC K0ABC K0ABC K";
    let c = Channel { signals: vec![Signal { text: want.into(), snr_db: 5.0, ..Default::default() }, Signal { text: "VVV VVV DE W1AW W1AW W1AW W1AW".into(), tone_hz: 720.0, snr_db: 20.0, start_s: 4.0, wpm: 24.0, ..Default::default() }], ..Default::default() };
    assert_eq!(copy(Config::default(), &c).0, want);
}
#[test] fn several_signals_at_once() {
    let c = Channel { signals: vec![
        Signal { text: "CQ CQ DE K0ABC K0ABC K CQ CQ DE K0ABC K0ABC K".into(), tone_hz: 600.0, snr_db: 15.0, ..Default::default() },
        Signal { text: "TEST DE G4XYZ G4XYZ TEST DE G4XYZ G4XYZ".into(), tone_hz: 750.0, wpm: 26.0, snr_db: 12.0, ..Default::default() },
        Signal { text: "QRZ? DE JA1ABC JA1ABC K QRZ? DE JA1ABC".into(), tone_hz: 480.0, wpm: 16.0, snr_db: 12.0, ..Default::default() }], ..Default::default() };
    let mut r = Receiver::new(Config { tone: Some(600.0), others: 4, ..Default::default() }); let e = listen(&mut r, &render(&c, 1.0));
    assert_eq!(text(&e, 0), c.signals[0].text);
    let all: Vec<String> = (1..8).map(|i| text(&e, i)).collect();
    assert!(all.iter().any(|t| t.contains("DE G4XYZ G4XYZ")) && all.iter().any(|t| t.contains("DE JA1ABC JA1ABC")), "{all:?}");
    assert!(r.nearby().len() <= 4);
}
#[test] fn clicking_a_signal_reads_what_it_already_sent() {
    let c = Channel { signals: vec![Signal { text: "CQ CQ CQ DE K0ABC K0ABC K CQ CQ".into(), snr_db: 20.0, ..Default::default() }, Signal { text: "CQ DE G4XYZ G4XYZ K CQ DE G4XYZ".into(), tone_hz: 800.0, snr_db: 10.0, ..Default::default() }], ..Default::default() };
    let a = render(&c, 0.5); let half = (7.0 * RATE) as usize; let mut r = Receiver::new(Config::default());
    listen(&mut r, &a[..half]); assert!((r.selected().unwrap().hz - 600.0).abs() < 3.0);
    r.configure(Config { tone: Some(811.0), ..*r.config() });     // clicked a little off
    assert!((r.selected().unwrap().hz - 800.0).abs() < 3.0, "snaps to the signal");
    let e = listen(&mut r, &a[half..]); assert!(text(&e, 0).starts_with("CQ DE G4XYZ G4XYZ K"), "{}", text(&e, 0));
}
#[test] fn farnsworth_settles_on_real_words() {
    let s = Signal { text: "CQ CQ DE K0ABC K0ABC K UR RST 579 579 NAME BOB".into(), wpm: 18.0, overall: Some(8.0), ..Default::default() };
    let (t, _) = copy(Config::default(), &one(s)); assert!(t.ends_with("K0ABC K0ABC K UR RST 579 579 NAME BOB"), "{t}"); assert_eq!(t.replace(' ', ""), "CQCQDEK0ABCK0ABCKURRST579579NAMEBOB");
}
#[test] fn a_fixed_speed_and_a_change_of_sender() {
    let (t, r) = copy(Config { wpm: Some(20.0), ..Default::default() }, &one(Signal { text: "TEST DE K0ABC".into(), jitter: 0.05, ..Default::default() })); assert_eq!(t, "TEST DE K0ABC"); assert!((r.selected().unwrap().wpm - 20.0).abs() < 2.0);
    let c = Channel { signals: vec![Signal { text: "CQ DE K0ABC K0ABC K".into(), wpm: 13.0, ..Default::default() }, Signal { text: "K0ABC DE W1XYZ W1XYZ UR 599 599 BK".into(), wpm: 28.0, start_s: 23.0, tone_hz: 610.0, ..Default::default() }], ..Default::default() };
    assert_eq!(copy(Config::default(), &c).0, "CQ DE K0ABC K0ABC K K0ABC DE W1XYZ W1XYZ UR 599 599 BK");
}

/// Eight tones 6.25 Hz apart, one every 0.16 s without a break, for 12.64 s of every 15: an FT8 signal.
fn ft8(seed: u64, hz: f64, level: f64, secs: f64) -> Vec<f64> {
    let (mut x, mut phase, mut tone) = (seed, 0.0f64, 0.0);
    (0..(secs * RATE) as usize).map(|i| {
        let t = i as f64 / RATE;
        if i % 1250 == 0 { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); tone = (x >> 61) as f64 * 6.25; }
        phase += std::f64::consts::TAU * (hz + tone) / RATE;
        if t % 15.0 < 12.64 { level * phase.sin() } else { 0.0 }
    }).collect()
}
#[test] fn ft8_is_not_text() {
    let noise = render(&Channel { signals: vec![], ..Default::default() }, 30.0);
    for seed in 1..3u64 {
        let (a, b) = (ft8(seed, 480.0 + 90.0 * seed as f64, 0.12, 30.0), ft8(seed + 9, 900.0 + 31.0 * seed as f64, 0.05, 30.0));
        let audio: Vec<u8> = noise.iter().zip(a.iter().zip(&b)).map(|(n, (a, b))| (f64::from(*n) + 128.0 * (a + b)).round().clamp(0.0, 255.0) as u8).collect();
        let mut r = Receiver::new(Config { others: 2, ..Default::default() }); let ev = listen(&mut r, &audio);
        let n = ev.iter().filter(|e| matches!(e.item, Item::Char(_))).count();
        assert!(n <= 6, "seed {seed}: {n} characters from FT8: {} / {} / {}", text(&ev, 0), text(&ev, 1), text(&ev, 2));
    }
}
/// What noise and passing signals look like: one or two elements at a time, far apart. Short words are still words.
#[test] fn lone_short_letters_are_not_text() {
    let say = |t: &str| copy(Config::default(), &one(Signal { text: t.into(), snr_db: 10.0, ..Default::default() })).0;
    for t in ["E T T M E", "T T T N", "E E I N M"] { assert_eq!(say(t), ""); }
    for t in ["TEST TEST", "I AM AT A TEA", "TNX ES 73 TU E E"] { assert_eq!(say(t), t); }
    assert_eq!(say("E T T M CQ DE K0ABC").split_once("CQ").map(|x| x.1), Some(" DE K0ABC"));
}
/// A long letter after a word space is not a pause: once a station is being copied, each letter appears as it is finished.
#[test] fn long_letters_are_not_held_back() {
    let mut r = Receiver::new(Config::default());
    let mut e = listen(&mut r, &render(&one(Signal { text: "UR RST 579 579 K0ABC".into(), snr_db: 15.0, ..Default::default() }), 1.0)); r.flush(); e.extend(r.take());
    assert_eq!(text(&e, 0), "UR RST 579 579 K0ABC");
    for c in e.iter().filter_map(|e| if let Item::Char(c) = &e.item { Some(c) } else { None }).skip(5) { assert!(c.delay < 1.0, "{:?} came {:.1} s late", c.text, c.delay); }
}
/// Hum on a strong transmitter puts a weaker copy on either side. A real station there is still read.
#[test] fn echoes_of_a_strong_signal_are_not_stations() {
    let s = |text: &str, tone_hz: f64, snr_db: f64, wpm: f64| Signal { text: text.into(), tone_hz, snr_db, wpm, ..Default::default() };
    let t = "CQ CQ DE K0ABC K0ABC K CQ CQ DE K0ABC K";
    let c = Channel { signals: vec![s(t, 700.0, 22.0, 20.0), s(t, 580.0, 9.0, 20.0), s(t, 820.0, 9.0, 20.0), s("TEST DE G4XYZ G4XYZ TEST DE G4XYZ", 1000.0, 9.0, 24.0)], ..Default::default() };
    let mut r = Receiver::new(Config { others: 4, ..Default::default() }); let mut e = listen(&mut r, &render(&c, 1.0)); r.flush(); e.extend(r.take());
    assert_eq!(text(&e, 0), t);
    let all: Vec<String> = (1..12).map(|i| text(&e, i)).filter(|t| !t.is_empty()).collect();
    assert!(all.len() == 1 && all[0].contains("DE G4XYZ G4XYZ"), "{all:?}");
}
/// Seldom sent, and so harder to believe, but still read when it is sent.
#[test] fn rare_punctuation_is_still_read() {
    let t = "TEST: A) ; \"B\" @ C! = D, E. F? G/P <KA> DE K0ABC";
    let c = Channel { signals: vec![Signal { text: t.into(), tone_hz: 700.0, snr_db: 3.0, wpm: 20.0, ..Default::default() }], ..Default::default() };
    let mut r = Receiver::new(Config::default()); let mut e = listen(&mut r, &render(&c, 1.0)); r.flush(); e.extend(r.take());
    assert_eq!(text(&e, 0).replace("<BT>", "="), t);
}
#[test] fn a_reply_a_little_off_frequency_is_printed_once() {
    for off in [8.0, 14.0, 20.0] {
        let c = Channel { signals: vec![Signal { text: "CQ CQ DE K8ABC K8ABC K".into(), tone_hz: 600.0, wpm: 22.0, snr_db: 18.0, ..Default::default() },
            Signal { text: "K9XYZ K9XYZ".into(), tone_hz: 600.0 + off, wpm: 26.0, snr_db: 15.0, start_s: 20.0, ..Default::default() }], ..Default::default() };
        let (t, _) = copy(Config::default(), &c);
        assert_eq!(t.matches("9XYZ").count(), 2, "{off} Hz: {t}"); assert_eq!(t.matches("K8ABC").count(), 2, "{off} Hz: {t}");
    }
}
/// Two stations 15 Hz apart, the second starting as soon as the first stops: the first one's last letter is not lost.
#[test] fn a_quick_reply_does_not_cut_the_last_letter() {
    let mut got = String::new();
    for (i, wait) in [0.25, 0.4, 0.6, 0.9].into_iter().enumerate() {
        let a = Signal { text: "CQ DE K9UIY K9UIY".into(), tone_hz: 615.0, wpm: 25.0, snr_db: 18.0, ..Default::default() };
        let end = render(&one(a.clone()), 0.0).len() as f64 / RATE;
        let b = Signal { text: "K9UIY DE K8ED K8ED".into(), tone_hz: 600.0, wpm: 22.0, snr_db: 18.0, start_s: end + wait, ..Default::default() };
        let (t, _) = copy(Config::default(), &Channel { signals: vec![a, b], seed: 40 + i as u64, ..Default::default() });
        got += &format!("{wait} s: {t}\n");
    }
    assert_eq!(got.matches("K9UIY").count(), 12, "\n{got}"); assert!(got.matches("K8ED").count() == 8, "\n{got}");
}
/// Whoever replies is rarely exactly on frequency. Their first letter is heard mistuned, and must be read again, not guessed.
#[test] fn the_first_letter_of_an_off_frequency_reply() {
    let mut wrong = String::new();
    for (off, wpm) in [(15.0, 22.0), (15.0, 30.0), (22.0, 18.0), (22.0, 22.0), (8.0, 30.0)] { for i in 0..12 {
        let wait = [0.35, 0.5, 0.7, 0.9][i % 4];
        let a = Signal { text: "CQ DE K9UIY K9UIY".into(), tone_hz: 600.0 + off, wpm: 25.0, snr_db: 18.0, ..Default::default() };
        let end = render(&one(a.clone()), 0.0).len() as f64 / RATE;
        let b = Signal { text: "K9UIY DE K8ED K8ED".into(), tone_hz: 600.0, wpm, snr_db: 18.0, start_s: end + wait, ..Default::default() };
        let (t, _) = copy(Config::default(), &Channel { signals: vec![a, b], seed: 60 + i as u64, ..Default::default() });
        if t.matches("K9UIY").count() != 3 || t.matches("K8ED").count() != 2 { wrong += &format!("{off} Hz, {wpm} WPM, {wait} s: {t}\n"); }
    } }
    assert!(wrong.is_empty(), "\n{wrong}");
}
