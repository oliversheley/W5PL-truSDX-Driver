//! Transmit core for (tr)uSDX nG firmware: US band-plan check, 48 kHz -> 4807.69 Hz conversion, nG wire format and
//! pacing, TCI transmit frames. Pure logic with no I/O, so every rule is unit-testable.
//!
//! nG transmit format (DL2MAN nG operating guide, section 9, dl2man.de/ng): the radio consumes transmit audio at
//! 4807.69 B/s (20 MHz / (64 x 65)) and discards anything faster; audio starts at the first byte >= 0x80 after
//! `TX0;` (no `US`); start with about 150 ms of 0x80, keep the wire lead near 40 ms in 10-20 ms blocks, end with
//! about 60 ms of 0x80 and then `;` `RX;` `UA2;`; 0x3B (`;`) is forbidden in audio and maps to 0x3A; nothing above
//! 2404 Hz can be sent.
use std::collections::VecDeque;
use std::time::Duration;

/// nG transmit sample rate in bytes (samples) per second.
pub const NG_TX_HZ:f64=20_000_000.0/(64.0*65.0);
/// Highest audio frequency the nG transmit path can carry (Nyquist of 4807.69 Hz).
pub const NG_MAX_AUDIO_HZ:u64=2404;

// ---------------------------------------------------------------------------------------------------------------
// Band plan

/// US licence class whose privileges are enforced, ITU Region 2. Segments checked against 47 CFR 97.301(b)-(e)
/// and 97.305(c) (RTTY/data rows). Advanced has the same HF data segments as General and Novice the same as
/// Technician, so the two legacy classes map onto those.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum License { Technician, General, Extra }
impl License {
    pub fn parse(s:&str)->Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "technician"|"tech"|"novice"=>Some(Self::Technician),
            "general"|"advanced"=>Some(Self::General),
            "extra"=>Some(Self::Extra),
            _=>None,
        }
    }
    pub fn segments(self)->&'static [(u64,u64)] {
        match self { Self::Technician=>&TECHNICIAN_DATA_SEGMENTS, Self::General=>&GENERAL_DATA_SEGMENTS, Self::Extra=>&EXTRA_DATA_SEGMENTS }
    }
}
/// Where RTTY/data emissions (FT8, FT4, WSPR, JS8) are authorised for Amateur Extra in ITU Region 2 (47 CFR
/// 97.305(c) data rows intersected with 97.301(b)), in Hz. 60 m is deliberately absent everywhere: it is
/// channelised with centre-frequency and power rules that this check does not model.
pub const EXTRA_DATA_SEGMENTS:[(u64,u64);9]=[
    (1_800_000,2_000_000),(3_500_000,3_600_000),(7_000_000,7_125_000),(10_100_000,10_150_000),
    (14_000_000,14_150_000),(18_068_000,18_110_000),(21_000_000,21_200_000),(24_890_000,24_930_000),
    (28_000_000,28_300_000)];
/// General (and Advanced): 97.301(d)/(c) — the bottom 25 kHz of 80, 40, 20 and 15 m are Extra-only.
pub const GENERAL_DATA_SEGMENTS:[(u64,u64);9]=[
    (1_800_000,2_000_000),(3_525_000,3_600_000),(7_025_000,7_125_000),(10_100_000,10_150_000),
    (14_025_000,14_150_000),(18_068_000,18_110_000),(21_025_000,21_200_000),(24_890_000,24_930_000),
    (28_000_000,28_300_000)];
/// Technician (and Novice): 97.301(e) — on HF, data only on 10 m (80, 40 and 15 m are CW only). 200 W PEP limit.
pub const TECHNICIAN_DATA_SEGMENTS:[(u64,u64);1]=[(28_000_000,28_300_000)];
/// What the engine checks before keying. `Segments` keys only inside the licence's data segments.
/// `AnyFrequency` (--allow-any-frequency) does no frequency check at all: the control operator takes
/// responsibility, for example under the emergency provisions of 47 CFR 97.403. Every other safeguard stays.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum TxPolicy { Segments(License), AnyFrequency }
impl TxPolicy {
    pub fn check(&self,dial_hz:Option<u64>)->Result<(),String> {
        match (self,dial_hz) {
            (Self::AnyFrequency,_)=>Ok(()),
            (Self::Segments(_),None)=>Err("the radio has not reported its dial frequency".into()),
            (Self::Segments(l),Some(hz))=>tx_allowed(*l,hz),
        }
    }
}
/// Can a USB data transmission on this dial stay inside an authorised data segment? The whole possible signal,
/// dial to dial + 2404 Hz, must fit, so the audio offset WSJT-X picks can never put RF outside the segment.
pub fn tx_allowed(license:License,dial_hz:u64)->Result<(),String> {
    let segments=license.segments();
    let top=dial_hz+NG_MAX_AUDIO_HZ;
    if segments.iter().any(|&(lo,hi)|dial_hz>=lo && top<=hi) { Ok(()) }
    else { Err(format!("dial {dial_hz} Hz: {dial_hz}-{top} Hz is not inside a data segment authorised for {license:?}")) }
}

// ---------------------------------------------------------------------------------------------------------------
// Phone (SSB voice) from the Tuner tab

/// Where phone emissions are authorised in ITU Region 2 (47 CFR 97.301 and 97.305; ARRL band chart). 60 m is left
/// out on purpose: its rules are in transition (five channels vs 5.3515-5.3665 MHz), so the engine does not guess.
pub const EXTRA_PHONE_SEGMENTS:[(u64,u64);8]=[
    (1_800_000,2_000_000),(3_600_000,4_000_000),(7_125_000,7_300_000),(14_150_000,14_350_000),
    (18_110_000,18_168_000),(21_200_000,21_450_000),(24_930_000,24_990_000),(28_300_000,29_700_000)];
pub const GENERAL_PHONE_SEGMENTS:[(u64,u64);8]=[
    (1_800_000,2_000_000),(3_800_000,4_000_000),(7_175_000,7_300_000),(14_225_000,14_350_000),
    (18_110_000,18_168_000),(21_275_000,21_450_000),(24_930_000,24_990_000),(28_300_000,29_700_000)];
pub const TECHNICIAN_PHONE_SEGMENTS:[(u64,u64);1]=[(28_300_000,28_500_000)];
/// Lowest and highest audio the radio passes on transmit: the nG CAT audio runs at 4807.69 Hz, so voice is
/// band-limited to ~2.4 kHz; 100 Hz below is the low edge of SSB speech.
pub const PHONE_LOW_HZ:u64=100;
impl License {
    pub fn phone_segments(self)->&'static [(u64,u64)] {
        match self { Self::Technician=>&TECHNICIAN_PHONE_SEGMENTS, Self::General=>&GENERAL_PHONE_SEGMENTS, Self::Extra=>&EXTRA_PHONE_SEGMENTS }
    }
}
/// Can SSB voice on this dial and sideband (radio MD code 1 LSB, 2 USB) stay inside a phone segment? The whole
/// occupied band (dial-2404..dial-100 for LSB, dial+100..dial+2404 for USB) must fit.
pub fn phone_allowed(policy:Option<TxPolicy>,dial_hz:Option<u64>,mode:Option<u8>)->Result<(),String> {
    let (lo,hi)=match (mode,dial_hz) {
        (Some(1),Some(d))=>(d.saturating_sub(NG_MAX_AUDIO_HZ),d.saturating_sub(PHONE_LOW_HZ)),
        (Some(2),Some(d))=>(d+PHONE_LOW_HZ,d+NG_MAX_AUDIO_HZ),
        (Some(m),_) if m!=1 && m!=2=>return Err("voice needs USB or LSB".into()),
        (None,_)=>return Err("the radio has not reported its mode".into()),
        (_,None)=>return Err("the radio has not reported its dial frequency".into()),
        _=>unreachable!(),
    };
    match policy {
        None=>Err("transmit is disabled (start with --tx)".into()),
        Some(TxPolicy::AnyFrequency)=>Ok(()),
        Some(TxPolicy::Segments(l))=>{
            if l.phone_segments().iter().any(|&(a,b)|lo>=a && hi<=b) { Ok(()) }
            else { Err(format!("{lo}-{hi} Hz is not inside a phone segment authorised for {l:?}")) }
        },
    }
}

// ---------------------------------------------------------------------------------------------------------------
// CW from the CW Messenger: a shaped tone in USB, which is emission A1A on the air (J2A by generation; 47 CFR
// 97.3(c)(1) counts both as CW)

/// CW is authorised on every frequency the licensee may use (47 CFR 97.305(a)), so these are the whole HF allocations of
/// 97.301(b)-(e) in ITU Region 2. 60 m is left out here too.
pub const EXTRA_CW_SEGMENTS:[(u64,u64);9]=[
    (1_800_000,2_000_000),(3_500_000,4_000_000),(7_000_000,7_300_000),(10_100_000,10_150_000),(14_000_000,14_350_000),
    (18_068_000,18_168_000),(21_000_000,21_450_000),(24_890_000,24_990_000),(28_000_000,29_700_000)];
pub const GENERAL_CW_SEGMENTS:[(u64,u64);13]=[
    (1_800_000,2_000_000),(3_525_000,3_600_000),(3_800_000,4_000_000),(7_025_000,7_125_000),(7_175_000,7_300_000),(10_100_000,10_150_000),
    (14_025_000,14_150_000),(14_225_000,14_350_000),(18_068_000,18_168_000),(21_025_000,21_200_000),(21_275_000,21_450_000),
    (24_890_000,24_990_000),(28_000_000,29_700_000)];
pub const TECHNICIAN_CW_SEGMENTS:[(u64,u64);4]=[(3_525_000,3_600_000),(7_025_000,7_125_000),(21_025_000,21_200_000),(28_000_000,28_500_000)];
/// Room kept on each side of the tone: the shaped keying's sidebands, and the radio's own frequency error.
pub const CW_HALF_WIDTH_HZ:u64=150;
/// May a CW tone at dial + `tone` (USB) go out? Only the signal itself must fit, not the whole audio passband.
pub fn cw_allowed(policy:Option<TxPolicy>,dial_hz:Option<u64>,tone:f64)->Result<(),String> {
    let l=match policy { None=>return Err("transmit is disabled (start with --tx)".into()), Some(TxPolicy::AnyFrequency)=>return Ok(()), Some(TxPolicy::Segments(l))=>l };
    let rf=dial_hz.ok_or("the radio has not reported its dial frequency")?+tone.round() as u64;
    let segments:&[(u64,u64)]=match l { License::Technician=>&TECHNICIAN_CW_SEGMENTS, License::General=>&GENERAL_CW_SEGMENTS, License::Extra=>&EXTRA_CW_SEGMENTS };
    if segments.iter().any(|&(a,b)|rf>=a+CW_HALF_WIDTH_HZ && rf+CW_HALF_WIDTH_HZ<=b) { Ok(()) }
    else { Err(format!("{rf} Hz (dial + tone) is not inside a CW segment authorised for {l:?}")) }
}

// ---------------------------------------------------------------------------------------------------------------
// 48 kHz -> 4807.69 Hz conversion

const HALF:usize=480;           // taps either side: 961-tap Blackman-windowed sinc
const PHASES:usize=128;
const CUTOFF_HZ:f64=2250.0;     // -6 dB point; flat to ~2100 Hz, <-70 dB from ~2400 Hz (the nG Nyquist)
const INPUT_HZ:f64=48_000.0;
/// Band-limiting fractional-rate decimator from 48 kHz to NG_TX_HZ. Stateful across calls.
pub struct Downsampler { buf:Vec<f32>, base:u64, pos:f64, step:f64, table:Vec<[f32;2*HALF+1]> }
impl Default for Downsampler { fn default()->Self { Self::new() } }
impl Downsampler {
    pub fn new()->Self {
        let fc=CUTOFF_HZ/INPUT_HZ;
        let mut table=Vec::with_capacity(PHASES+1);
        for p in 0..=PHASES {
            let frac=p as f64/PHASES as f64;
            let mut k=[0.0f32;2*HALF+1]; let mut sum=0.0;
            for (j,c) in k.iter_mut().enumerate() {
                let d=j as f64-HALF as f64-frac;          // distance from the output instant, in input samples
                let x=2.0*fc*d;
                let sinc=if x.abs()<1e-12 {1.0} else {(std::f64::consts::PI*x).sin()/(std::f64::consts::PI*x)};
                let w=d/(HALF as f64+1.0);
                let window=if w.abs()<1.0 {0.42+0.5*(std::f64::consts::PI*w).cos()+0.08*(std::f64::consts::TAU*w).cos()} else {0.0};
                let v=2.0*fc*sinc*window; *c=v as f32; sum+=v;
            }
            for c in &mut k { *c/=sum as f32; }      // unity DC gain at every phase
            table.push(k);
        }
        // HALF samples of silence before the signal so the first output is centred on the first input sample.
        Self { buf:vec![0.0;HALF], base:0, pos:HALF as f64, step:INPUT_HZ/NG_TX_HZ, table }
    }
    pub fn push(&mut self,input:&[f32],mut out:impl FnMut(f32)) {
        self.buf.extend_from_slice(input);
        let end=self.base+self.buf.len() as u64;
        while (self.pos.floor() as u64)+HALF as u64+1<end {
            let i=self.pos.floor() as u64; let frac=self.pos-i as f64;
            let p=(frac*PHASES as f64).round() as usize;
            let (i,k)=if p==PHASES {(i+1,&self.table[0])} else {(i,&self.table[p])};
            let start=(i-HALF as u64-self.base) as usize;
            let s:f32=self.buf[start..start+2*HALF+1].iter().zip(k.iter()).map(|(x,c)|x*c).sum();
            out(s);
            self.pos+=self.step;
        }
        let keep_from=(self.pos.floor() as u64).saturating_sub(HALF as u64+1).max(self.base);
        let drop=(keep_from-self.base) as usize;
        if drop>0 { self.buf.drain(..drop); self.base=keep_from; }
    }
}

/// Float sample (-1..1) to the radio's unsigned 8-bit transmit byte; 0x3B (`;`) would end the stream, so it is
/// sent as 0x3A (one LSB, as the nG guide prescribes).
pub fn encode(x:f32)->u8 {
    let v=(x.clamp(-1.0,1.0)*127.0).round() as i32+128;
    let b=v.clamp(1,255) as u8;
    if b==b';' {b':'} else {b}
}

// ---------------------------------------------------------------------------------------------------------------
// nG wire format and pacing

fn bytes_for(ms:u64)->u64 { (NG_TX_HZ*ms as f64/1000.0).round() as u64 }
const LEAD_MS:u64=60;      // top the wire lead up to 60 ms; it falls to ~40 ms before the next top-up
const LEADIN_MS:u64=160;   // silence before the app's audio (guide: about 150 ms)
const TAIL_MS:u64=60;      // silence after the audio (guide: about 60 ms)
/// Most audio held between the TCI client and the wire; more means the client is ahead of real time.
pub const MAX_QUEUED_MS:u64=500;

/// Turns queued transmit bytes into paced writes for one transmission. Time is passed in, never read.
pub struct TxPacer { start:Duration, written:u64, pub underrun_bytes:u64, end_at:Option<u64>, finished:bool }
impl TxPacer {
    /// Bytes to write to key the radio: `TX0;` followed by the first part of the lead-in silence.
    pub fn key(now:Duration)->(Self,Vec<u8>) {
        let lead=bytes_for(LEAD_MS);
        let mut out=b"TX0;".to_vec(); out.extend(std::iter::repeat_n(0x80u8,lead as usize));
        (Self{start:now,written:lead,underrun_bytes:0,end_at:None,finished:false},out)
    }
    /// Bytes to write now so the radio stays about 40-60 ms ahead: lead-in silence first, then queued audio,
    /// padded with silence (counted) if the app has not delivered enough.
    /// Start ending the transmission: the next pumps send the 60 ms silence tail, paced like audio so the radio's
    /// buffer never holds more than the usual lead (it discards surplus, and the un-key command must not be lost),
    /// then `;RX;;UA2;`.
    pub fn begin_unkey(&mut self) { if self.end_at.is_none() { self.end_at=Some(self.written+bytes_for(TAIL_MS)); } }
    /// True once un-keying has begun (the tail is being sent).
    pub fn unkeying(&self)->bool { self.end_at.is_some() }
    /// True once the tail and the un-key command have been returned by pump.
    pub fn finished(&self)->bool { self.finished }
    pub fn pump(&mut self,now:Duration,queue:&mut VecDeque<u8>)->Vec<u8> {
        if self.finished { return Vec::new(); }
        let consumed=(now.saturating_sub(self.start).as_secs_f64()*NG_TX_HZ) as u64;
        let target=consumed+bytes_for(LEAD_MS);
        let leadin=bytes_for(LEADIN_MS);
        let mut out=Vec::new();
        if let Some(end)=self.end_at {
            let upto=target.min(end);
            while self.written<upto { out.push(0x80); self.written+=1; }
            if self.written>=end { out.extend_from_slice(b";RX;;UA2;"); self.finished=true; }
            return out;
        }
        if self.written<target {
            // Called every few ms by the radio worker, so each write is a small block (<= 20 ms) and the lead
            // tops up to 60 ms without overshooting.
            for _ in 0..(target-self.written) {
                let b=if self.written<leadin {0x80} else { queue.pop_front().unwrap_or_else(||{self.underrun_bytes+=1;0x80}) };
                out.push(b); self.written+=1;
            }
        }
        out
    }
    /// Bytes the next `pump` will take from the queue (none during the lead-in or the tail).
    pub fn wanted(&self,now:Duration)->usize {
        if self.end_at.is_some() { return 0; }
        let target=(now.saturating_sub(self.start).as_secs_f64()*NG_TX_HZ) as u64+bytes_for(LEAD_MS);
        target.saturating_sub(self.written.max(bytes_for(LEADIN_MS))) as usize
    }
    /// Seconds of audio the radio has not played yet (the wire lead) at `now`.
    pub fn lead_seconds(&self,now:Duration)->f64 {
        self.written as f64/NG_TX_HZ-now.saturating_sub(self.start).as_secs_f64()
    }
}
/// Bytes that end a transmission at once (shutdown or failure paths, where there is no time to pace): the silence
/// tail, then `;RX;` and the streaming command. Normal un-keying uses TxPacer::begin_unkey.
pub fn unkey_bytes(ua:&[u8])->Vec<u8> {
    let mut out=vec![0x80u8;bytes_for(TAIL_MS) as usize];
    out.extend_from_slice(b";RX;;"); out.extend_from_slice(ua); out
}

// ---------------------------------------------------------------------------------------------------------------
// TCI transmit frames

/// TCI 2.1 TX_CHRONO (type 3) header asking the client for `frames` stereo frames at 48 kHz. `length` counts
/// float samples over both channels (TCI 2.1), so it is 2 x frames. WSJT-X and JTDX fill exactly `length` floats
/// and allocate twice that, leaving the rest of the packet uninitialised (TCITransceiver::readAudioData with
/// bytesPerFrame = 2), so asking for `frames` here would return only half the audio followed by junk.
pub fn tx_chrono_frame(frames:u32,count:u32)->Vec<u8> {
    let fields=[0u32,48000,3,0,0,2*frames,3,2,count,0,0,0,0,0,0,0];
    fields.iter().flat_map(|f|f.to_le_bytes()).collect()
}
/// Left channel of a TCI TX_AUDIO_STREAM (type 2) packet: 64-byte header, float32 stereo at 48 kHz. Only the
/// first `length` floats (both channels) are audio: WSJT-X sends a buffer twice that size whose second half is
/// uninitialised memory (stale audio or NaN), so the payload size must not set the frame count.
pub fn parse_tx_audio(msg:&[u8])->Result<Vec<f32>,&'static str> {
    if msg.len()<64 || !(msg.len()-64).is_multiple_of(8) { return Err("bad length"); }
    let word=|i:usize|u32::from_le_bytes(msg[4*i..4*i+4].try_into().unwrap());
    if word(6)!=2 { return Err("not a TX audio stream"); }
    if word(1)!=48000 || word(2)!=3 { return Err("not 48 kHz float32"); }
    let floats=(word(5) as usize).min((msg.len()-64)/4);
    let frames=floats/2;
    if frames>8192 { return Err("too long"); }
    let mut left=Vec::with_capacity(frames);
    for f in 0..frames {
        let o=64+8*f;
        let v=f32::from_le_bytes(msg[o..o+4].try_into().unwrap());
        if !v.is_finite() { return Err("non-finite sample"); }
        left.push(v.clamp(-1.0,1.0));
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n:u64)->Duration { Duration::from_millis(n) }

    #[test] fn extra_class_data_segments() {
        for ok in [1_840_000,3_573_000,7_074_000,7_078_000,10_136_000,14_074_000,14_095_600,18_100_000,21_074_000,24_915_000,28_074_000] {
            assert!(tx_allowed(License::Extra,ok).is_ok(),"{ok}");
        }
        // phone segments, band edges (signal would cross them), 60 m (not modelled), out of band
        for bad in [7_150_000,14_200_000,14_148_000,18_110_000,18_108_000,24_929_000,28_299_000,5_357_000,13_999_000,29_000_000,1_799_000] {
            assert!(tx_allowed(License::Extra,bad).is_err(),"{bad}");
        }
        assert_eq!(License::parse("Extra"),Some(License::Extra));
        assert_eq!(License::parse("ham"),None);   // unknown: refused, never guessed
    }
    #[test] fn general_class_keeps_out_of_the_extra_only_slices() {
        for ok in [1_840_000,3_573_000,7_074_000,10_136_000,14_074_000,14_080_000,18_100_000,21_074_000,24_915_000,28_074_000] {
            assert!(tx_allowed(License::General,ok).is_ok(),"{ok}");
        }
        // Extra-only bottom 25 kHz (e.g. FT8 DX expeditions below 14.025), a signal crossing 14.025, phone, 60 m
        for bad in [3_510_000,7_010_000,14_010_000,14_023_000,21_010_000,7_150_000,14_200_000,5_357_000,28_299_000] {
            assert!(tx_allowed(License::General,bad).is_err(),"{bad}");
        }
        assert_eq!(License::parse("General"),Some(License::General));
        assert_eq!(License::parse("advanced"),Some(License::General));
    }
    #[test] fn technician_class_transmits_data_only_on_ten_metres() {
        for ok in [28_074_000,28_180_000,28_000_000] { assert!(tx_allowed(License::Technician,ok).is_ok(),"{ok}"); }
        for bad in [3_573_000,7_074_000,14_074_000,21_074_000,24_915_000,28_299_000,28_400_000,50_313_000] {
            assert!(tx_allowed(License::Technician,bad).is_err(),"{bad}");
        }
        assert_eq!(License::parse("Technician"),Some(License::Technician));
        assert_eq!(License::parse("novice"),Some(License::Technician));
    }

    fn tone_power(x:&[f32],f:f64,rate:f64)->f64 {
        let (mut re,mut im)=(0.0,0.0);
        for (i,&v) in x.iter().enumerate() { let a=std::f64::consts::TAU*f*i as f64/rate; re+=f64::from(v)*a.cos(); im+=f64::from(v)*a.sin(); }
        2.0*re.hypot(im)/x.len() as f64
    }
    fn downsample_tone(f:f64,seconds:f64,chunk:usize)->Vec<f32> {
        let n=(48000.0*seconds) as usize;
        let x:Vec<f32>=(0..n).map(|i|(0.8*(std::f64::consts::TAU*f*i as f64/48000.0).sin()) as f32).collect();
        let mut d=Downsampler::new(); let mut out=Vec::new();
        for c in x.chunks(chunk) { d.push(c,|v|out.push(v)); }
        out
    }
    #[test] fn any_frequency_policy_skips_only_the_frequency_check() {
        assert!(TxPolicy::AnyFrequency.check(Some(14_230_000)).is_ok());
        assert!(TxPolicy::AnyFrequency.check(Some(5_357_000)).is_ok());
        assert!(TxPolicy::AnyFrequency.check(None).is_ok());
        assert!(TxPolicy::Segments(License::Extra).check(Some(14_230_000)).is_err());
        assert!(TxPolicy::Segments(License::Extra).check(None).is_err());
    }
    #[test] fn downsampler_rate_passband_and_alias_rejection() {
        let y=downsample_tone(1500.0,2.0,960);
        let expected=2.0*NG_TX_HZ;
        assert!((y.len() as f64-expected).abs()<=HALF as f64/9.0+2.0,"{} vs {expected}",y.len());
        let settled=&y[200..y.len()-200];
        let a=tone_power(settled,1500.0,NG_TX_HZ);
        assert!((a-0.8).abs()<0.02,"1500 Hz passband level {a}");
        // a 3000 Hz input tone (above the nG Nyquist) must not alias into the band (it would land at 1808 Hz)
        let z=downsample_tone(3000.0,2.0,960);
        let alias=tone_power(&z[200..z.len()-200],NG_TX_HZ-3000.0,NG_TX_HZ);
        assert!(alias<0.8*1e-3,"alias {alias}");          // better than -60 dB
    }
    #[test] fn downsampler_is_chunk_invariant() {
        let a=downsample_tone(1000.0,0.5,960); let b=downsample_tone(1000.0,0.5,37);
        assert_eq!(a.len(),b.len());
        assert!(a.iter().zip(&b).all(|(x,y)|(x-y).abs()<1e-6));
    }
    #[test] fn encoding_never_emits_a_delimiter() {
        assert_eq!(encode(0.0),128); assert_eq!(encode(1.0),255); assert_eq!(encode(-1.0),1);
        for i in -2000..=2000 { assert_ne!(encode(i as f32/2000.0),b';'); }
        assert_eq!(encode((b';' as f32-128.0)/127.0),b':');
    }
    #[test] fn pacer_lead_in_lead_and_underrun() {
        let (mut p,first)=TxPacer::key(ms(0));
        assert!(first.starts_with(b"TX0;"));
        assert!(first[4..].iter().all(|&b|b==0x80));
        let mut q:VecDeque<u8>=VecDeque::new();
        let mut all=first[4..].to_vec();
        let mut max_lead=0.0f64; let mut min_lead=1.0f64;
        for t in (5..=3000).step_by(5) {              // 3 s, pumped every 5 ms
            while q.len()<200 { q.push_back(0x90); }      // app audio always available
            all.extend(p.pump(ms(t),&mut q));
            let l=p.lead_seconds(ms(t)); max_lead=max_lead.max(l); min_lead=min_lead.min(l);
        }
        // the lead-in is silence even though audio was waiting, and is exactly ~160 ms
        let leadin=all.iter().take_while(|&&b|b==0x80).count();
        assert_eq!(leadin as u64,bytes_for(LEADIN_MS));
        assert_eq!(p.underrun_bytes,0);
        assert!(max_lead<=0.061 && min_lead>=0.054,"lead {min_lead}..{max_lead}");   // never runs dry, never floods
        assert!((all.len() as f64/NG_TX_HZ-3.06).abs()<0.01,"total {}",all.len());
        // app audio stops: padded with silence and counted, never a gap on the wire
        let before=p.underrun_bytes; q.clear();
        let more=p.pump(ms(3100),&mut q);
        assert!(!more.is_empty() && more.iter().all(|&b|b==0x80));
        assert_eq!(p.underrun_bytes-before,more.len() as u64);
    }
    #[test] fn paced_unkey_keeps_the_lead_and_ends_with_rx() {
        let (mut p,_)=TxPacer::key(ms(0));
        let mut q:VecDeque<u8>=std::iter::repeat_n(0x90u8,100_000).collect();
        let mut all=Vec::new();
        for t in (5..=1000).step_by(5) { all.extend(p.pump(ms(t),&mut q)); }
        p.begin_unkey();
        let mut t=1000; let mut max_lead=0.0f64;
        while !p.finished() { t+=5; all.extend(p.pump(ms(t),&mut q)); max_lead=max_lead.max(p.lead_seconds(ms(t))); assert!(t<2000); }
        assert!(max_lead<=0.061,"lead during the tail {max_lead}");
        assert!(all.ends_with(b";RX;;UA2;"));
        let tail=&all[..all.len()-9]; let silence=tail.iter().rev().take_while(|&&b|b==0x80).count();
        assert_eq!(silence as u64,bytes_for(TAIL_MS));
        assert!(p.pump(ms(t+100),&mut q).is_empty());
    }
    #[test] fn pacer_reports_unkeying_once_begun() {
        let (mut p,_)=TxPacer::key(ms(0)); let mut q=VecDeque::new();
        assert!(!p.unkeying()); p.pump(ms(10),&mut q);
        p.begin_unkey(); assert!(p.unkeying()); p.begin_unkey(); assert!(p.unkeying());
    }
    #[test] fn unkey_sequence() {
        let u=unkey_bytes(b"UA2;");
        let tail=bytes_for(60) as usize;
        assert!(u[..tail].iter().all(|&b|b==0x80));
        assert_eq!(&u[tail..],b";RX;;UA2;");
    }
    #[test] fn tci_tx_frames() {
        let c=tx_chrono_frame(960,5);
        let w=|i:usize|u32::from_le_bytes(c[4*i..4*i+4].try_into().unwrap());
        assert_eq!(c.len(),64); assert_eq!((w(1),w(2),w(5),w(6),w(7),w(8)),(48000,3,1920,3,2,5));
        let mut pkt=Vec::new();
        for f in [0u32,48000,3,0,0,1920,2,0,0,0,0,0,0,0,0,0] { pkt.extend(f.to_le_bytes()); }
        for i in 0..960 { pkt.extend((i as f32/1000.0).to_le_bytes()); pkt.extend((-1.0f32).to_le_bytes()); }
        let left=parse_tx_audio(&pkt).unwrap();
        assert_eq!(left.len(),960); assert_eq!(left[500],0.5);
        let mut wrong=pkt.clone(); wrong[24]=1; assert!(parse_tx_audio(&wrong).is_err());   // RX type
        let mut rate=pkt.clone(); rate[4..8].copy_from_slice(&12000u32.to_le_bytes()); assert!(parse_tx_audio(&rate).is_err());
        let mut nan=pkt; nan[64..68].copy_from_slice(&f32::NAN.to_le_bytes()); assert!(parse_tx_audio(&nan).is_err());
        assert!(parse_tx_audio(&[0;70]).is_err());
    }
    /// What WSJT-X 3.0 actually sends for a chrono asking `length` = L floats: L floats of audio (L/2 frames),
    /// then another L floats of uninitialised buffer. Seen on the radio as "non-finite sample" and as clipping.
    #[test] fn cw_segments_follow_license_and_the_signal_itself() {
        let p=|l|Some(TxPolicy::Segments(l)); let (t,g,x)=(p(License::Technician),p(License::General),p(License::Extra));
        for ok in [7_030_000,14_060_000,14_250_000,3_550_000,10_120_000,21_050_000,28_060_000,18_150_000,1_810_000] { assert!(cw_allowed(g,Some(ok),600.0).is_ok(),"{ok}"); }
        // Extra-only slices, 60 m, 30 m edge, out of band
        for bad in [7_010_000,14_010_000,7_150_000,14_200_000,21_250_000,3_700_000,5_332_000,10_149_500,14_349_500] { assert!(cw_allowed(g,Some(bad),600.0).is_err(),"{bad}"); }
        assert!(cw_allowed(x,Some(7_010_000),600.0).is_ok() && cw_allowed(x,Some(14_200_000),600.0).is_ok());
        assert!(cw_allowed(x,Some(6_999_500),600.0).is_err(),"100 Hz inside the edge is too close");
        assert!(cw_allowed(x,Some(6_999_500),700.0).is_ok(),"the dial may sit below the edge: the signal is inside");
        for ok in [3_550_000,7_030_000,21_060_000,28_400_000] { assert!(cw_allowed(t,Some(ok),600.0).is_ok(),"{ok}"); }
        for bad in [14_060_000,10_120_000,7_200_000,28_600_000,18_080_000,1_810_000] { assert!(cw_allowed(t,Some(bad),600.0).is_err(),"{bad}"); }
        assert!(cw_allowed(x,None,600.0).is_err() && cw_allowed(None,Some(7_030_000),600.0).is_err());
        assert!(cw_allowed(Some(TxPolicy::AnyFrequency),None,600.0).is_ok());
    }
    #[test] fn phone_segments_follow_license_and_sideband() {
        let x=Some(TxPolicy::Segments(License::Extra)); let g=Some(TxPolicy::Segments(License::General));
        assert!(phone_allowed(x,Some(14_200_000),Some(2)).is_ok());
        assert!(phone_allowed(g,Some(14_200_000),Some(2)).is_err(),"General phone starts at 14.225");
        assert!(phone_allowed(x,Some(14_150_000),Some(2)).is_ok());
        assert!(phone_allowed(x,Some(14_150_000),Some(1)).is_err(),"LSB at the edge spills into the data segment");
        assert!(phone_allowed(x,Some(14_349_000),Some(2)).is_err(),"USB at the top edge spills out of the band");
        assert!(phone_allowed(x,Some(7_200_000),Some(1)).is_ok());
        assert!(phone_allowed(x,Some(7_126_000),Some(1)).is_err());
        assert!(phone_allowed(x,Some(3_850_000),Some(1)).is_ok() && phone_allowed(g,Some(3_750_000),Some(1)).is_err());
        assert!(phone_allowed(x,Some(5_357_000),Some(2)).is_err(),"60 m phone is not offered");
        assert!(phone_allowed(x,Some(14_074_000),Some(2)).is_err(),"FT8 is in the data segment");
        assert!(phone_allowed(x,Some(14_200_000),Some(3)).is_err(),"CW mode is not voice");
        assert!(phone_allowed(x,Some(14_200_000),None).is_err() && phone_allowed(x,None,Some(2)).is_err());
        assert!(phone_allowed(None,Some(14_200_000),Some(2)).is_err());
        assert!(phone_allowed(Some(TxPolicy::Segments(License::Technician)),Some(28_400_000),Some(2)).is_ok());
    }
    #[test] fn wsjtx_tx_audio_with_junk_tail() {
        let c=tx_chrono_frame(960,0);
        let len=u32::from_le_bytes(c[20..24].try_into().unwrap());
        let mut pkt=Vec::new();
        for f in [0u32,48000,3,0,0,len,2,0,0,0,0,0,0,0,0,0] { pkt.extend(f.to_le_bytes()); }
        for i in 0..len/2 { let v=i as f32/2000.0; pkt.extend(v.to_le_bytes()); pkt.extend(v.to_le_bytes()); }
        for i in 0..len { pkt.extend((if i%3==0 {f32::NAN} else {7.5e3}).to_le_bytes()); }
        let left=parse_tx_audio(&pkt).unwrap();
        assert_eq!(left.len(),960);                    // exactly the 20 ms asked for
        assert_eq!(left[959],959.0/2000.0);            // and none of the junk
    }
}
