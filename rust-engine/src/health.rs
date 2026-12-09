//! Radio health checks that need no extra hardware: which firmware family the radio runs (from its receive sample
//! rate), the pitch and drive level of transmit audio, and the radio's frequency drift (from WSJT-X decodes).
//! All pure and time-free so they can be tested exactly; the engine feeds them.
use std::collections::HashMap;
use crate::tx::NG_MAX_AUDIO_HZ;

// ---------------------------------------------------------------------------------------------------------------
// Firmware family

/// nG streams receive audio at 20 MHz / 2560 = 7812.5 Hz; the classic 2.00x firmware at 7825 Hz.
pub const NG_RX_HZ:f64=7812.5;
pub const CLASSIC_RX_HZ:f64=7825.0;
/// Seconds of receive audio needed before the rate is trusted, summed over unbroken stretches of at least
/// MIN_STRETCH_S (each transmission breaks the stream). The two families are 12.5 Hz apart; a 15 ms timing error at
/// each end of a 10 s stretch is 0.2%, but over 60 s in total the error is under 2 Hz, inside the 6 Hz guard.
pub const FIRMWARE_WINDOW_S:f64=60.0;
pub const MIN_STRETCH_S:f64=10.0;
/// Largest distance from a family's rate that still counts as that family (half the gap is 6.25 Hz).
pub const FIRMWARE_TOLERANCE_HZ:f64=6.0;

#[derive(Clone,Copy,Debug,PartialEq)]
pub enum Firmware {
    /// Not enough receive audio yet.
    Unknown,
    /// Receive rate matches nG: transmit is supported.
    Ng,
    /// Receive rate matches the classic 2.00x firmware: BierWave does not transmit on it.
    Classic,
    /// A steady rate that matches neither (wrong --rx-rate is not the cause: this is the radio's own clock).
    Other(f64),
}
impl Firmware {
    pub fn label(self)->String {
        match self { Firmware::Unknown=>"checking".into(), Firmware::Ng=>"nG".into(), Firmware::Classic=>"2.00x".into(), Firmware::Other(r)=>format!("unknown ({r:.1} Hz)") }
    }
    /// Reason transmit must stay off, if any. Transmit waits for the check: a 2.00x radio given nG-paced audio
    /// would put a starved, garbled signal on the air.
    pub fn tx_block(self)->Option<String> {
        match self {
            Firmware::Unknown=>Some("the radio's firmware is still being checked from its receive rate (about a minute of receiving after connecting)".into()),
            Firmware::Classic=>Some("the radio runs 2.00x firmware (receive rate 7825 Hz); BierWave transmits on nG firmware only".into()),
            Firmware::Other(r)=>Some(format!("the radio's receive rate ({r:.1} Hz) matches no known firmware (dropped USB data can also cause this); transmit stays off while it is re-measured")),
            Firmware::Ng=>None,
        }
    }
}
/// Classify from a measured receive rate over `window_s` seconds.
pub fn classify(rate:Option<f64>,window_s:f64)->Firmware {
    let Some(r)=rate else { return Firmware::Unknown };
    if window_s<FIRMWARE_WINDOW_S || !r.is_finite() { return Firmware::Unknown; }
    if (r-NG_RX_HZ).abs()<=FIRMWARE_TOLERANCE_HZ { Firmware::Ng }
    else if (r-CLASSIC_RX_HZ).abs()<=FIRMWARE_TOLERANCE_HZ { Firmware::Classic }
    else { Firmware::Other(r) }
}

// ---------------------------------------------------------------------------------------------------------------
// Transmit audio: pitch and drive

/// Highest transmit tone that passes cleanly. nG cuts off at 2404 Hz and its filter rolls off from about 2.1 kHz;
/// FT8 occupies 50 Hz above the offset, so WSJT-X's TX offset should stay at or below 2000 Hz.
pub const TX_PITCH_WARN_HZ:f64=2050.0;
/// Samples at or beyond this magnitude are clipped by the 8-bit encoder.
pub const CLIP_LEVEL:f32=0.999;

/// Measures the tone frequency (zero crossings over 200 ms windows) and clipping of the transmit audio at 48 kHz.
/// FT8, FT4 and WSPR are a single tone at any instant, so zero crossings give the pitch to a few hertz.
#[derive(Default,Debug,Clone)]
pub struct ToneMeter {
    prev_sign:i8, crossings:u32, window:u32, sum_sq:f64,
    /// Pitch of the latest audible window and the highest in this transmission.
    pub last_hz:Option<f64>, pub max_hz:Option<f64>,
    /// Samples seen and clipped in this transmission, and the peak magnitude.
    pub samples:u64, pub clipped:u64, pub peak:f32,
}
const WINDOW:u32=9600;   // 200 ms at 48 kHz
const HYST:f32=0.002;    // ignore crossings in the noise floor
impl ToneMeter {
    pub fn new()->Self { Self::default() }
    pub fn push(&mut self,samples:&[f32]) {
        for &v in samples {
            self.samples+=1; self.window+=1; self.sum_sq+=f64::from(v)*f64::from(v);
            let a=v.abs();
            self.peak=self.peak.max(a);
            if a>=CLIP_LEVEL { self.clipped+=1; }
            let sign=if v>HYST {1} else if v< -HYST {-1} else {0};
            if sign!=0 { if self.prev_sign==-1 && sign==1 { self.crossings+=1; } self.prev_sign=sign; }
            if self.window>=WINDOW {
                let rms=(self.sum_sq/f64::from(self.window)).sqrt();
                if rms>0.003 {
                    let hz=f64::from(self.crossings)*48000.0/f64::from(self.window);
                    self.last_hz=Some(hz); self.max_hz=Some(self.max_hz.map_or(hz,|m:f64|m.max(hz)));
                } else { self.last_hz=None; }
                self.window=0; self.crossings=0; self.sum_sq=0.0;
            }
        }
    }
    /// Fraction of this transmission's samples that clipped.
    pub fn clip_fraction(&self)->f64 { if self.samples==0 {0.0} else { self.clipped as f64/self.samples as f64 } }
    /// Operator-facing warnings for this transmission, most important first.
    pub fn warnings(&self)->Vec<String> {
        let mut w=Vec::new();
        if let Some(hz)=self.max_hz.filter(|h|*h>TX_PITCH_WARN_HZ) {
            w.push(if hz>NG_MAX_AUDIO_HZ as f64 {
                format!("TX audio at {hz:.0} Hz is above the nG limit ({NG_MAX_AUDIO_HZ} Hz): nothing is transmitted. Set WSJT-X's TX offset to 2000 Hz or lower.")
            } else {
                format!("TX audio at {hz:.0} Hz is in the nG filter roll-off: output is reduced. Set WSJT-X's TX offset to 2000 Hz or lower.")
            });
        }
        if self.clip_fraction()>0.001 {
            w.push(format!("TX audio is clipping ({:.1}% of samples): lower WSJT-X's Pwr slider until the TX meter stays below 0 dBFS.",self.clip_fraction()*100.0));
        } else if self.samples>=48000 && self.peak>0.0 && self.peak<0.1 {
            w.push("TX audio is very low (below -20 dBFS): the radio's output will be low. Raise WSJT-X's Pwr slider.".into());
        }
        w
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Frequency drift from WSJT-X decodes

/// Sender of an FT8/FT4 standard message: "CQ K1ABC FN42" and "CQ DX K1ABC FN42" -> K1ABC, "W9XYZ K1ABC -10" -> K1ABC.
/// Free text and compound messages return None.
pub fn sender(message:&str)->Option<String> {
    let t:Vec<&str>=message.split_whitespace().collect();
    let call=match t.as_slice() {
        ["CQ",c,..] if looks_like_call(c)=>c,
        ["CQ",_,c,..] if looks_like_call(c)=>c,
        [_,c,..] if looks_like_call(c)=>c,
        _=>return None,
    };
    Some(call.trim_matches(|c|c=='<'||c=='>').to_string())
}
fn looks_like_call(s:&str)->bool {
    let s=s.trim_matches(|c|c=='<'||c=='>');
    (3..=11).contains(&s.len()) && s.chars().all(|c|c.is_ascii_alphanumeric()||c=='/')
        && s.chars().any(|c|c.is_ascii_digit()) && s.chars().any(|c|c.is_ascii_alphabetic())
}
/// Estimates how fast the radio's own frequency is moving. Every station's audio offset (DF) shifts by the same amount
/// when the radio drifts, so the median rate of change across stations heard more than once is the radio's drift
/// (stations' own drift averages out). Positive: decodes move up in the passband, i.e. the radio is drifting down.
#[derive(Default)]
pub struct DriftTracker { last:HashMap<String,(f64,f64)>, rates:Vec<(f64,f64)> }
/// Pairs of decodes further apart than this are ignored (the station may have moved its offset).
const MAX_GAP_S:f64=180.0;
/// Rates older than this are forgotten.
const KEEP_S:f64=900.0;
impl DriftTracker {
    pub fn new()->Self { Self::default() }
    /// One decode: when (seconds, monotonic), its audio offset in Hz, and the message.
    pub fn decode(&mut self,t:f64,df:f64,message:&str) {
        let Some(call)=sender(message) else { return };
        if let Some((t0,df0))=self.last.insert(call,(t,df)) {
            let dt=t-t0;
            if (10.0..=MAX_GAP_S).contains(&dt) {
                let rate=(df-df0)/dt*60.0;
                if rate.abs()<=30.0 { self.rates.push((t,rate)); }   // larger jumps are a new offset, not drift
            }
        }
        self.rates.retain(|(when,_)|t-when<=KEEP_S);
        if self.last.len()>2000 { self.last.retain(|_,(when,_)|t-*when<=MAX_GAP_S); }
    }
    /// Median drift in Hz per minute, with the number of measurements; None until there are at least 5.
    pub fn estimate(&self)->Option<(f64,usize)> {
        if self.rates.len()<5 { return None; }
        let mut v:Vec<f64>=self.rates.iter().map(|(_,r)|*r).collect();
        v.sort_by(f64::total_cmp);
        let n=v.len();
        let m=if n%2==1 { v[n/2] } else { (v[n/2-1]+v[n/2])/2.0 };
        Some((m,n))
    }
}
/// Minutes after the radio powers up (the engine resets it when opening the port) during which its uncompensated
/// crystal is still warming and drifting.
pub const WARMUP_S:u64=15*60;

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(hz:f64,amp:f32,secs:f64)->Vec<f32> {
        (0..(48000.0*secs) as usize).map(|i|amp*(std::f64::consts::TAU*hz*i as f64/48000.0).sin() as f32).collect()
    }
    #[test] fn classifies_firmware_by_rate() {
        assert_eq!(classify(None,60.0),Firmware::Unknown);
        assert_eq!(classify(Some(7812.4),59.0),Firmware::Unknown);           // too soon to trust
        assert_eq!(classify(Some(7812.9),61.0),Firmware::Ng);
        assert_eq!(classify(Some(7807.0),61.0),Firmware::Ng);
        assert_eq!(classify(Some(7824.2),61.0),Firmware::Classic);
        assert_eq!(classify(Some(7830.5),61.0),Firmware::Classic);
        assert!(matches!(classify(Some(7818.75),61.0),Firmware::Other(_)));   // exactly between: neither
        assert!(matches!(classify(Some(7900.0),61.0),Firmware::Other(_)));
        assert!(Firmware::Ng.tx_block().is_none() && Firmware::Unknown.tx_block().is_some());
        assert!(Firmware::Classic.tx_block().is_some() && Firmware::Other(7900.0).tx_block().is_some());
    }
    #[test] fn measures_pitch_and_warns_above_the_ng_passband() {
        let mut m=ToneMeter::new(); m.push(&tone(1500.0,0.5,1.0));
        assert!((m.max_hz.unwrap()-1500.0).abs()<10.0,"{:?}",m.max_hz);
        assert!(m.warnings().is_empty(),"{:?}",m.warnings());
        let mut hi=ToneMeter::new(); hi.push(&tone(2200.0,0.5,1.0));
        assert!(hi.warnings()[0].contains("roll-off"));
        let mut out=ToneMeter::new(); out.push(&tone(2600.0,0.5,1.0));
        assert!(out.warnings()[0].contains("nothing is transmitted"));
    }
    #[test] fn silence_has_no_pitch() {
        let mut m=ToneMeter::new(); m.push(&vec![0.0;48000]); assert!(m.max_hz.is_none() && m.warnings().is_empty());
    }
    #[test] fn warns_on_clipping_and_on_very_low_drive() {
        let mut c=ToneMeter::new(); c.push(&tone(1000.0,1.3,1.0).iter().map(|v|v.clamp(-1.0,1.0)).collect::<Vec<_>>());
        assert!(c.warnings().iter().any(|w|w.contains("clipping")),"{:?}",c.warnings());
        let mut l=ToneMeter::new(); l.push(&tone(1000.0,0.05,1.0));
        assert!(l.warnings().iter().any(|w|w.contains("very low")));
    }
    #[test] fn finds_the_sender() {
        assert_eq!(sender("CQ K1ABC FN42").as_deref(),Some("K1ABC"));
        assert_eq!(sender("CQ DX K1ABC FN42").as_deref(),Some("K1ABC"));
        assert_eq!(sender("W9XYZ K1ABC -10").as_deref(),Some("K1ABC"));
        assert_eq!(sender("W9XYZ <PJ4/K1ABC> RR73").as_deref(),Some("PJ4/K1ABC"));
        assert_eq!(sender("TNX BOB 73 GL"),None);
    }
    #[test] fn drift_is_the_median_across_stations() {
        let mut d=DriftTracker::new();
        // The radio drifts so that every station's offset rises 2 Hz per minute; one station also drifts on its own.
        for slot in 0..6 {
            let t=f64::from(slot)*15.0;
            for (i,call) in ["K1AA","K2BB","K3CC","K4DD","K5EE"].iter().enumerate() {
                let own=if i==4 {10.0*t/60.0} else {0.0};
                d.decode(t,500.0+100.0*i as f64+2.0*t/60.0+own,&format!("CQ {call} FN42"));
            }
        }
        let (rate,n)=d.estimate().unwrap();
        assert!((rate-2.0).abs()<0.01,"{rate}"); assert!(n>=5);
        // A station that changes its offset is a jump, not drift.
        let mut j=DriftTracker::new(); j.decode(0.0,500.0,"CQ K1AA FN42"); j.decode(15.0,1500.0,"CQ K1AA FN42"); assert!(j.rates.is_empty());
    }
}
