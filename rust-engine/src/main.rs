#![forbid(unsafe_code)]
use std::{env, error::Error, io::{self,Read,Write}, net::{TcpListener,TcpStream}, sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}}, thread, time::{Duration,Instant}};
use std::collections::VecDeque;
use std::net::{SocketAddr,UdpSocket};
use bierwave_engine::{cw::CwDecoder,packet,kiwi::{self,KiwiConfig,KiwiRadio},capture::{Capture,MAX_CAPTURE,replay},audio::{AudioQueue,Resampler,tci_rx_frame,MAX_RATE_PPM},protocol::{Parser,Framing,Event},tci::Session,
    safety::{Safety,RadioState,Fault},sim::SimRadio,spectrum::{self,Analyzer},wsjtx,sntp,jsonl::{json_str,json_opt},tx::{self,License,TxPolicy,TxPacer,Downsampler,NG_TX_HZ,phone_allowed,cw_allowed},cwtx::CwTx,cwio::Console,cwlab,
    health::{self,Firmware,ToneMeter,DriftTracker},rigctl,ports};
use tungstenite::{Message,accept_hdr_with_config,handshake::server::{Request,Response},protocol::WebSocketConfig};
/// Log lines go to stderr in one write each, so they can never split a line on stdout when both share a pipe.
macro_rules! eprintln {
    ($($t:tt)*) => {{ let line=format!("{}\n",format_args!($($t)*)); let _=std::io::Write::write_all(&mut std::io::stderr().lock(),line.as_bytes()); }};
}
type Result<T> = std::result::Result<T,Box<dyn Error + Send + Sync>>;
const BLOCK:usize=960;
const TUNE_TIMEOUT:Duration=Duration::from_millis(1500);
const PREFILL:usize=3*BLOCK;
const MAX_QUEUE:usize=12*BLOCK;
/// Receive samples between waterfall lines: ~200 ms at the radio's 7812.5 Hz.
const SPECTRUM_EVERY:usize=1562;
// The radio's sample clock never matches the nominal --rx-rate exactly (7812 vs the documented 7825 Hz is
// 0.17%). After priming, a proportional controller trims the resampler ratio (Resampler::set_rate_ppm) to hold the
// queue near TARGET (80 ms). The queue error is smoothed (EMA, ~0.4 s) so USB/frame jitter does not modulate the
// pitch; loop time constant ~10 s; steady-state offset ~= drift_ppm / RATE_GAIN samples (~17 ms at 0.17%).
const TARGET:usize=4*BLOCK;
const RATE_GAIN:f64=2.0;        // ppm per sample of queue error
const ERROR_SMOOTHING:f64=0.05; // per 20 ms frame
/// Transmit state shared by the TCI session (requests, audio) and the radio worker (decides, keys, paces).
struct TxShared {
    policy:Option<TxPolicy>, safety:Safety, key_req:Option<bool>, keyed:bool, refused:Option<String>,
    queue:VecDeque<u8>, client:Option<u64>, underrun_bytes:u64, dropped_bytes:u64, transmissions:u64,
    /// When the worker asked the radio for its dial before keying; keying waits for an FA reply newer than this.
    dial_asked:Option<Instant>,
    /// Bytes written to the radio while keyed, and the peak of the latest TX audio block (for the app's meter).
    sent_bytes:u64, level:Option<(f32,Instant)>,
    /// Pitch and drive of the transmission in progress, and of the last one (kept for its warnings).
    tone:ToneMeter, last_tone:Option<ToneMeter>,
    /// The radio kept receiving after TX0; (it refused to transmit: SWR, ID or supply protection).
    radio_refused:Option<String>,
    /// Voice from the app's Tuner tab: armed (PHONE on), this request or over is push-to-talk (not TCI), when the
    /// last microphone block arrived, and the converter for it.
    phone:bool, phone_req:bool, voice_at:Option<Instant>, voice_down:Downsampler,
    /// Data from a sound-device program (JS8Call...) through the BierWave TX device: the app is capturing it
    /// (DATA on), and this request or over was keyed through the Hamlib port. Its audio arrives like voice
    /// (voice_at, voice_down) but it gets the same checks as WSJT-X: data segments, USB, not in the Tuner.
    data_link:bool, data_req:bool,
    /// The over in progress (or the last one) was voice: its checks are about drive, not WSJT-X tones.
    voice_over:bool,
    /// An over from the CW Messenger, and when the radio worker last ran (read by the status thread: if it stops while
    /// keyed, nobody knows what the radio is doing).
    cw:CwTx, beat:Instant,
}
/// After a voice over: drive advice for the microphone, not WSJT-X's Pwr slider or tone offset.
fn voice_warnings(t:&ToneMeter)->Vec<String> {
    if t.clip_fraction()>0.01 { vec![format!("Voice clipped on {:.1}% of samples: lower Mic gain in the Talk panel",t.clip_fraction()*100.0)] }
    else if t.samples>=48000 && t.peak>0.0 && t.peak<0.1 { vec!["Voice drive was low (below -20 dBFS): raise Mic gain or speak closer to the microphone".into()] }
    else { Vec::new() }
}
/// Safety-watchdog owners for push-to-talk and Hamlib data overs (TCI sessions count up from 1).
const PHONE_OWNER:u64=u64::MAX;
const DATA_OWNER:u64=u64::MAX-1;
const CW_OWNER:u64=u64::MAX-2;
/// A keyed radio whose worker has not run for this long may be transmitting with nobody in control.
const WORKER_STALL:Duration=Duration::from_millis(400);
impl TxShared {
    /// The over (or request) belongs to the app (voice, Hamlib data or CW), not to a TCI client.
    fn app_owned(&self)->bool { self.phone_req || self.data_req || self.cw.req }
    /// The safety watchdog's owner for the over in hand.
    fn owner(&self)->Option<u64> { if self.cw.req {Some(CW_OWNER)} else if self.phone_req {Some(PHONE_OWNER)} else if self.data_req {Some(DATA_OWNER)} else {self.client} }
    /// The radio may be transmitting and the engine cannot tell.
    fn unknown(&self)->bool { (self.keyed && self.beat.elapsed()>WORKER_STALL) || (!self.keyed && self.safety.state==RadioState::TxUncertain) }
}
/// Push-to-talk un-keys when microphone audio stops arriving for this long (app hung or mic lost).
const VOICE_STALL:Duration=Duration::from_millis(700);
impl TxShared {
    fn new(policy:Option<TxPolicy>,max_tx:Duration)->Self {
        Self{policy,safety:Safety::new(policy.is_none(),max_tx),key_req:None,keyed:false,refused:None,
            queue:VecDeque::new(),client:None,underrun_bytes:0,dropped_bytes:0,transmissions:0,dial_asked:None,sent_bytes:0,level:None,tone:ToneMeter::new(),last_tone:None,radio_refused:None,
            phone:false,phone_req:false,voice_at:None,voice_down:Downsampler::new(),voice_over:false,data_link:false,data_req:false,cw:CwTx::default(),beat:Instant::now()}
    }
}
struct Rx { tx:TxShared, queue:AudioQueue, last:Option<Instant>, samples:u64, malformed:u64, connected:bool, streaming:bool, idle_samples:u64, primed:bool, epoch:u64, source_epoch:u64, rate_start:Option<Instant>, rate_samples:u64, resample_clips:u64, rate_ppm:i32, queue_error:f64, frames:u32,
    /// Dial last reported by the radio (FA reply), and a tuning request waiting for the radio worker.
    radio_hz:Option<u64>, tune:Option<u64>, dial_at:Option<Instant>,
    /// Waterfall feed: analyser of every received byte (streaming or not) and the latest quantised spectrum.
    analyzer:Analyzer, spectrum:Option<(u64,Vec<u8>)>,
    /// Receive audio level: smoothed mean square of the radio's samples (full-scale sine = 0.5).
    level:f64,
    /// Raw receive bytes for the app's monitor (speaker) output, when enabled; and radio reconnections so far.
    monitor:Option<Vec<u8>>, reconnects:u32, reconnecting:bool,
    /// Morse decoder on the receive audio, when the app turns it on.
    cw:Option<CwDecoder>,
    /// The CW Messenger's receiver: audio and settings on their way to its thread, and its lines for the app.
    cwm:Option<CwFeed>, cwm_out:Vec<String>,
    /// A KiwiSDR is the source: its network-paced audio says nothing about radio firmware, so don't measure it.
    no_fw_check:bool,
    /// KiwiSDR source: a Kiwi to switch to (app command KIWI), the one connected now, why the last one ended (full,
    /// down...), the callsign we identify as, and the dial to resume on across a reconnect or switch.
    /// The Kiwi's wide waterfall for the Tuner (asked for with the WF command; rows go to the app).
    kiwi_wf:Arc<Mutex<kiwi::WfState>>,
    kiwi_next:Option<KiwiConfig>, kiwi_now:Option<String>, kiwi_error:Option<String>, kiwi_ended:bool, kiwi_ident:String, resume_hz:Option<u64>,
    /// Packet modem (KISS TNC): the demodulator, frames heard for KISS clients, frames from clients to send, the
    /// TNC parameters they set, and counts.
    packet:Option<packet::Demod>, kiss_out:Vec<Vec<u8>>, kiss_tx:VecDeque<Vec<u8>>, kiss:KissParams, kiss_clients:u32, packet_tx:u64, packet_dropped:u64,
    /// TCI session activity, for diagnostics: loop passes, text and binary messages received.
    tci_loops:u64, tci_text:u64, tci_binary:u64,
    /// Radio commands from the app or Hamlib clients, written by the worker when not transmitting.
    cat_out:Vec<u8>,
    /// The radio's mode as its MD code (1 LSB, 2 USB, 3 CW, 4 FM, 5 AM) from the last MD reply; whether a mode change
    /// this session is still waiting for that reply; and whether the app's Tuner tab has the radio (receive only).
    radio_mode:Option<u8>, mode_unconfirmed:bool, tuner:bool,
    /// The engine set a mode other than USB this session (so it sets USB again when it stops).
    mode_touched:bool,
    /// A retune or mode change was just sent: the radio pauses its audio briefly, so the sample-rate measurement
    /// (firmware check, radio clock) starts a new window instead of counting the pause as a slow clock.
    rate_restart:bool,
    /// Receive-stream restarts by the stall watchdog; firmware family (latched once measured); when the port was
    /// opened (which resets the radio, so it is also when the radio powered up).
    rx_restarts:u64, firmware:Firmware, radio_up:Option<Instant>,
    /// Last target asked of the radio, until its FA reply arrives (Hamlib clients read the dial right after setting it).
    tune_target:Option<u64>,
    /// Radio drift from WSJT-X decodes; the serial port in use and any driver warning.
    drift:DriftTracker, port_name:Option<String>, driver_warning:Option<String>,
    /// Emergency fast start (--trust-ng, any-frequency only): the USB serial of a radio confirmed as nG before. When
    /// the connected radio's serial matches, transmit is allowed at once while the receive-rate check still runs.
    port_serial:Option<String>, trust_ng:Option<String>, fw_trusted:bool,
    /// Receive volume (AG0, 0-31) and AGC mode (GT: 0 off, 1 on, 2 DIGI) last sent to the radio.
    volume:Option<u8>, agc:Option<u8>, rigctl_clients:u32,
    /// FA; queries written to the radio and not yet answered. The dial is trusted for a licence check only when
    /// none are outstanding, so an answer to an earlier question is never taken for the current dial.
    fa_pending:u32,
    /// Receive-rate evidence for the firmware check, summed over unbroken stretches of at least 10 s:
    /// samples and seconds (transmissions split receive into stretches).
    fw_samples:u64, fw_secs:f64 }
impl Rx {
    #[cfg_attr(not(test),allow(dead_code))]
    fn new()->Self { Self::with_tx(None,Duration::from_secs(150)) }
    fn with_tx(policy:Option<TxPolicy>,max_tx:Duration)->Self { Self {tx:TxShared::new(policy,max_tx),queue:AudioQueue::new(MAX_QUEUE),last:None,samples:0,malformed:0,connected:false,streaming:false,idle_samples:0,primed:false,epoch:0,source_epoch:0,rate_start:None,rate_samples:0,resample_clips:0,rate_ppm:0,queue_error:0.0,frames:0,radio_hz:None,tune:None,dial_at:None,analyzer:Analyzer::new(SPECTRUM_EVERY),spectrum:None,level:0.0,monitor:None,cw:None,cwm:None,cwm_out:Vec::new(),no_fw_check:false,kiwi_wf:Arc::new(Mutex::new(kiwi::WfState::default())),kiwi_next:None,kiwi_now:None,kiwi_error:None,kiwi_ended:false,kiwi_ident:String::new(),resume_hz:None,packet:None,kiss_out:Vec::new(),kiss_tx:VecDeque::new(),kiss:KissParams::default(),kiss_clients:0,packet_tx:0,packet_dropped:0,reconnects:0,reconnecting:false,tci_loops:0,tci_text:0,tci_binary:0,
        cat_out:Vec::new(),radio_mode:None,mode_unconfirmed:false,tuner:false,mode_touched:false,rate_restart:false,rx_restarts:0,firmware:Firmware::Unknown,radio_up:None,tune_target:None,drift:DriftTracker::new(),port_name:None,driver_warning:None,volume:None,agc:None,rigctl_clients:0,fa_pending:0,fw_samples:0,fw_secs:0.0,port_serial:None,trust_ng:None,fw_trusted:false} }
    fn set_streaming(&mut self, active:bool) {
        self.streaming=active; self.epoch=self.epoch.wrapping_add(1); self.primed=false; self.queue.clear(); self.frames=0;
    }
    fn frame(&mut self)->Vec<u8> {
        if self.last.is_none_or(|t|t.elapsed()>Duration::from_millis(500)) {
            self.queue.clear(); self.primed=false;
        }
        let mut samples=[0.0;BLOCK];
        if !self.primed && self.queue.len()>=PREFILL { self.primed=true; }
        if self.primed {
            self.queue_error+=(self.queue.len() as f64-TARGET as f64-self.queue_error)*ERROR_SMOOTHING;
            self.rate_ppm=(self.queue_error*RATE_GAIN).round().clamp(-f64::from(MAX_RATE_PPM),f64::from(MAX_RATE_PPM)) as i32;
            self.queue.fill(&mut samples);
            if self.queue.is_empty() { self.primed=false; }
        } else { self.queue.waiting+=BLOCK as u64; }
        let count=self.frames; self.frames=self.frames.wrapping_add(1);
        tci_rx_frame(&samples,count).expect("finite bounded samples")
    }
    /// Seconds of unbroken receive audio behind observed_rate.
    fn rate_window(&self)->f64 { match (self.rate_start,self.last) { (Some(s),Some(l))=>l.saturating_duration_since(s).as_secs_f64(), _=>0.0 } }
    fn observed_rate(&self)->Option<f64> {
        let (start,last)=(self.rate_start?,self.last?);
        let duration=last.saturating_duration_since(start).as_secs_f64();
        if duration>=5.0 && last.elapsed()<Duration::from_millis(500) { Some(self.rate_samples as f64/duration) } else { None }
    }
}
/// Receive audio waiting for the CW Messenger's decoder (bounded), and what to do with it.
#[derive(Default)]
struct CwFeed { audio:VecDeque<u8>, settings:Vec<String>, gap:bool, dropped:u64,
    /// Where the audio comes from; how much of `audio` is from before that changed, and by how many Hz (None: another receiver).
    dial:Option<u64>, kiwi:Option<String>, moved:Option<(usize,Option<f64>)>, skip:usize }
const CW_BACKLOG:usize=31_250;   // 4 s
impl CwFeed {
    fn push(&mut self,bytes:&[u8],dial:Option<u64>,kiwi:Option<&String>) {
        // (Both are None for a moment while they change.)
        if let Some(hz)=dial { if let Some(old)=self.dial.replace(hz) { if old!=hz { self.change(Some(hz as f64-old as f64),kiwi.is_some()); } } }
        if let Some(k)=kiwi { if self.kiwi.as_ref()!=Some(k) { if self.kiwi.replace(k.clone()).is_some() { self.change(None,true); } } }
        // What is still on its way is from the old frequency.
        let n=self.skip.min(bytes.len()); self.skip-=n;
        self.audio.extend(&bytes[n..]);
        let n=self.audio.len().saturating_sub(CW_BACKLOG);
        if n>0 { self.audio.drain(..n); self.dropped+=n as u64; if let Some(m)=self.moved.as_mut() { m.0=m.0.saturating_sub(n); } }
    }
    fn change(&mut self,by:Option<f64>,kiwi:bool) {
        self.moved=Some(match self.moved { Some((n,was))=>{ self.audio.truncate(n); (n,was.zip(by).map(|(a,b)|a+b)) }, None=>(self.audio.len(),by) });
        self.skip=if kiwi { 4_700 } else { 1_600 };   // 0.6 s over the network, 0.2 s over the cable
    }
}
/// The CW Messenger's decoder. It has its own thread, so however busy it is the radio worker never waits for it.
fn cw_receiver(shared:&Mutex<Rx>,stop:&AtomicBool) {
    let mut console:Option<Console>=None;
    while !stopped(stop) {
        let (audio,settings,gap,dropped,moved)={
            let mut rx=shared.lock().unwrap();
            let quiet=rx.last.is_none_or(|t|t.elapsed()>Duration::from_millis(500));
            match rx.cwm.as_mut() {
                None=>{ console=None; (Vec::new(),Vec::new(),false,0,None) },
                Some(f)=>{ let n=f.moved.map_or(f.audio.len(),|m|m.0).min(1600); if let Some(m)=f.moved.as_mut() { m.0-=n; }
                    let moved=if f.moved.is_some_and(|m|m.0==0) { f.moved.take() } else { None };
                    (f.audio.drain(..n).collect::<Vec<u8>>(),std::mem::take(&mut f.settings),f.audio.is_empty() && (std::mem::take(&mut f.gap) || quiet),f.dropped,moved) },
            }
        };
        let idle=audio.is_empty();
        if !idle || gap || moved.is_some() || !settings.is_empty() {
            let c=console.get_or_insert_with(Console::new);
            c.dropped=dropped;
            let mut lines=Vec::new();
            for s in settings { if let Err(e)=c.command(&s) { lines.push(format!("TRUSDX_ACK {{\"cmd\":\"CWM\",\"ok\":false,\"detail\":{}}}",json_str(&e))); } }
            for b in audio.chunks(160) { c.push(b); }
            if gap { c.flush(); }
            if let Some((_,by))=moved { c.moved(by); }
            lines.extend(c.take());
            // Switched off while this block was being decoded: its text is not wanted any more.
            if !lines.is_empty() { let mut rx=shared.lock().unwrap(); if rx.cwm.is_some() { rx.cwm_out.extend(lines); let n=rx.cwm_out.len().saturating_sub(600); rx.cwm_out.drain(..n); } }
        }
        if idle { thread::sleep(Duration::from_millis(15)); }
    }
}
struct Options { port:Option<String>, simulate:bool, kiwi:Option<KiwiConfig>, kiwi_spec:Option<String>, kiwi_ident:String, kiwi_password:String, hz:u64, rate:u32, listen:u16, framing:Framing, seconds:Option<u64>, capture:Option<String>, stop_bits:u8,
    tx:bool, license:Option<License>, any_frequency:bool, max_tx:u64, app:bool, wsjtx_port:Option<u16>, rigctld:Option<u16>, trust_ng:Option<String>, kiss:Option<u16> }
fn parse(args:impl Iterator<Item=String>)->Result<Options> {
    let mut o=Options {port:None,simulate:false,kiwi:None,kiwi_spec:None,kiwi_ident:String::new(),kiwi_password:String::new(),hz:0,rate:7812,listen:50001,framing:Framing::Strict,seconds:None,capture:None,stop_bits:1,
        tx:false,license:None,any_frequency:false,max_tx:150,app:false,wsjtx_port:None,rigctld:None,trust_ng:None,kiss:None};
    let mut it=args;
    while let Some(key)=it.next() {
        match key.as_str() {
            "--simulate"=>o.simulate=true,
            "--kiwi"=>o.kiwi_spec=Some(it.next().ok_or("missing KiwiSDR address")?),
            "--kiwi-user"=>o.kiwi_ident=it.next().ok_or("missing KiwiSDR user name")?,
            "--kiwi-password"=>o.kiwi_password=it.next().ok_or("missing KiwiSDR password")?,
            "--strict"=>o.framing=Framing::Strict,
            "--legacy"=>o.framing=Framing::Legacy,
            "--stop-bits"=>o.stop_bits=it.next().ok_or("missing stop bits")?.parse()?,
            "--port"=>o.port=Some(it.next().ok_or("missing port")?),
            "--dial-hz"=>o.hz=it.next().ok_or("missing dial")?.parse()?,
            "--rx-rate"=>o.rate=it.next().ok_or("missing rate")?.parse()?,
            "--listen"=>o.listen=it.next().ok_or("missing listen port")?.parse()?,
            "--seconds"=>o.seconds=Some(it.next().ok_or("missing seconds")?.parse()?),
            "--capture"=>o.capture=Some(it.next().ok_or("missing capture path")?),
            "--tx"=>o.tx=true,
            "--app"=>o.app=true,
            "--wsjtx-udp"=>o.wsjtx_port=Some(it.next().ok_or("missing WSJT-X UDP port")?.parse()?),
            "--license"=>o.license=Some(License::parse(&it.next().ok_or("missing licence class")?).ok_or("--license: technician, general or extra")?),
            "--allow-any-frequency"=>o.any_frequency=true,
            "--trust-ng"=>o.trust_ng=Some(it.next().filter(|v|!v.is_empty() && v.len()<=64).ok_or("--trust-ng needs the radio's USB serial")?),
            "--rigctld"=>o.rigctld=Some(it.next().ok_or("missing rigctld port")?.parse()?),
            "--kiss"=>o.kiss=Some(it.next().ok_or("missing KISS port")?.parse()?),
            "--max-tx-seconds"=>o.max_tx=it.next().ok_or("missing seconds")?.parse()?,
            _=>return Err(format!("unknown argument {key}").into()),
        }
    }
    if let Some(spec)=o.kiwi_spec.take() {
        if o.simulate || o.port.is_some() { return Err("choose one source: --simulate, --port DEVICE or --kiwi HOST[:PORT]".into()); }
        if o.tx { return Err("a KiwiSDR is a receiver: --tx can't be used with --kiwi".into()); }
        o.kiwi=Some(KiwiConfig::parse(&spec,&o.kiwi_ident,&o.kiwi_password)?);
        // Checked as the simulator's slot below, then put back. Capture is allowed: off-air test recordings.
        o.simulate=o.capture.is_none(); if o.capture.is_some() { o.port=Some(String::new()); }
    }
    if o.simulate==o.port.is_some() || !(100_000..=60_000_000).contains(&o.hz) ||
        !(7000..=9000).contains(&o.rate) || o.listen==0 || o.seconds==Some(0) || !matches!(o.stop_bits,1|2) || (o.simulate && o.capture.is_some()) {
        return Err("choose exactly one of --simulate or --port DEVICE, provide --dial-hz, valid RX rate and port".into());
    }
    if o.tx && o.license.is_none() && !o.any_frequency {
        return Err("--tx needs --license CLASS (checked against its data segments) or --allow-any-frequency".into());
    }
    if o.kiwi.is_some() { o.simulate=false; o.port=None; }
    if o.any_frequency && !o.tx { return Err("--allow-any-frequency only applies with --tx".into()); }
    if o.trust_ng.is_some() && !o.any_frequency { return Err("--trust-ng only applies with --allow-any-frequency".into()); }
    // Transmit is written for nG firmware (4807.69 B/s, 0x3B->0x3A). 2.00x firmware plays 11520 Hz and escapes to
    // 0x3C, so nG-paced audio would be starved and garbled on air. Refuse rather than transmit a bad signal.
    if o.tx && o.framing==Framing::Legacy { return Err("--tx is nG firmware only; transmit on 2.00x (--legacy) firmware is not supported yet".into()); }
    if o.wsjtx_port.is_some() && !o.app { return Err("--wsjtx-udp needs --app".into()); }
    if o.wsjtx_port==Some(0) || o.wsjtx_port==Some(o.listen) { return Err("invalid WSJT-X UDP port".into()); }
    if o.rigctld==Some(0) || o.rigctld==Some(o.listen) { return Err("invalid rigctld port".into()); }
    if !o.tx { o.license=None; }
    if !(1..=300).contains(&o.max_tx) { return Err("--max-tx-seconds must be 1-300 (a WSPR transmission is ~111 s)".into()); }
    Ok(o)
}
fn stopped(stop:&AtomicBool)->bool { stop.load(Ordering::Relaxed) }
/// Dial from an FA reply ("FA00014074000;"), if it is one.
fn fa_hz(reply:&[u8])->Option<u64> {
    let digits=reply.strip_prefix(b"FA")?.strip_suffix(b";")?;
    if digits.len()!=11 || !digits.iter().all(u8::is_ascii_digit) { return None; }
    std::str::from_utf8(digits).ok()?.parse().ok()
}
/// Mode from an MD reply ("MD2;"), if it is one: the radio's code 1-5.
fn md_mode(reply:&[u8])->Option<u8> {
    match reply { [b'M',b'D',d,b';'] if (b'1'..=b'5').contains(d) => Some(d-b'0'), _=>None }
}
/// The radio's MD code for a mode name, and the name for a code.
fn mode_code(name:&str)->Option<u8> {
    match name.to_ascii_lowercase().as_str() { "lsb"=>Some(1), "usb"=>Some(2), "cw"=>Some(3), "fm"=>Some(4), "am"=>Some(5), _=>None }
}
fn mode_name(code:u8)->&'static str { match code { 1=>"LSB", 2=>"USB", 3=>"CW", 4=>"FM", 5=>"AM", _=>"?" } }
/// Set-and-query command for a tuning request: the radio does not answer FAn; the FA; query confirms the result.
fn tune_command(hz:u64)->Vec<u8> { format!(";FA{hz:011};FA;").into_bytes() }
/// FA; queries (each gets one FA reply) in bytes about to be written. Tuning writes are counted where they are sent.
fn fa_queries(bytes:&[u8])->u32 { bytes.windows(4).filter(|w|*w==b";FA;").count() as u32 }
fn push_audio(shared:&Mutex<Rx>, resample:&mut Resampler, bytes:&[u8]) {
    let mut rx=shared.lock().expect("RX mutex");
    if bytes.is_empty() { return; }
    let now=Instant::now();
    if rx.rate_restart {
        // Seen on the radio: a band sweep read the clock 0.5 % slow, and a band change gave 7805 Hz (not nG).
        rx.rate_restart=false;
        let (window,count)=(rx.rate_window(),rx.rate_samples);
        if window>=health::MIN_STRETCH_S { rx.fw_samples+=count; rx.fw_secs+=window; }
        rx.rate_start=Some(now); rx.rate_samples=0;
    }
    if rx.last.is_none_or(|t|now.saturating_duration_since(t)>Duration::from_millis(500)) {
        // The unbroken stretch that just ended counts toward the firmware check if it was long enough.
        let (window,count)=(rx.rate_window(),rx.rate_samples);
        if window>=health::MIN_STRETCH_S { rx.fw_samples+=count; rx.fw_secs+=window; }
        rx.queue.clear(); rx.primed=false; resample.reset(); rx.rate_start=Some(now); rx.rate_samples=0; rx.analyzer.reset();
    } else { rx.rate_samples+=bytes.len() as u64; }
    if rx.epoch!=rx.source_epoch { resample.reset(); rx.source_epoch=rx.epoch; }
    resample.set_rate_ppm(rx.rate_ppm);
    if rx.streaming {
        resample.push(bytes,|s|rx.queue.push(std::iter::once(s)));
        rx.resample_clips=resample.clipped;
    } else {
        rx.idle_samples+=bytes.len() as u64;
        resample.reset();
    }
    let ms=bytes.iter().map(|&b|{ let v=(f64::from(b)-128.0)/128.0; v*v }).sum::<f64>()/bytes.len() as f64;
    let k=(bytes.len() as f64/1500.0).min(1.0);   // ~0.2 s time constant at 7812 Hz
    rx.level+=(ms-rx.level)*k;
    if let Some(m)=rx.monitor.as_mut() { if m.len()<16_000 { m.extend_from_slice(bytes); } }
    if let Some(d)=rx.cw.as_mut() { d.push(bytes); }
    if let Some(mut f)=rx.cwm.take() { f.push(bytes,rx.radio_hz,rx.kiwi_now.as_ref()); rx.cwm=Some(f); }
    rx.tx.cw.receiving();
    if let Some(d)=rx.packet.as_mut() {
        let frames=d.push(bytes);
        if !frames.is_empty() {
            for f in &frames { eprintln!("Packet: received {} bytes",f.len()); }
            if rx.kiss_clients>0 { rx.kiss_out.extend(frames); }
        }
    }
    if let Some(bins)=rx.analyzer.push(bytes) { let seq=rx.spectrum.as_ref().map_or(1,|(n,_)|n+1); rx.spectrum=Some((seq,bins)); }
    rx.samples+=bytes.len() as u64;
    rx.last=Some(now);
    // Ng and Classic are latched for the session; Unknown, Other and a trusted nG keep being re-measured.
    if !rx.no_fw_check && (!matches!(rx.firmware,Firmware::Ng|Firmware::Classic) || rx.fw_trusted) {
        let (mut samples,mut secs)=(rx.fw_samples,rx.fw_secs);
        let w=rx.rate_window();
        if w>=health::MIN_STRETCH_S { samples+=rx.rate_samples; secs+=w; }
        let f=health::classify((secs>0.0).then(||samples as f64/secs),secs);
        // Compare the family, not the value: Other carries the measured rate, which changes on every chunk, and
        // comparing it logged the same warning hundreds of times a second on the radio.
        if rx.fw_trusted {
            // The measurement settles the trust: confirmed, or the radio is not what was trusted.
            if f==Firmware::Ng { rx.fw_trusted=false; eprintln!("Radio firmware: nG confirmed (receive rate)"); }
            else if f!=Firmware::Unknown {
                rx.fw_trusted=false; rx.firmware=f;
                eprintln!("WARNING: the trusted radio measured as {}: {}",f.label(),f.tx_block().unwrap_or_default());
            }
        } else {
            if std::mem::discriminant(&f)!=std::mem::discriminant(&rx.firmware) && f!=Firmware::Unknown {
                if let Some(why)=f.tx_block() { eprintln!("WARNING: {why}"); } else { eprintln!("Radio firmware: {} (receive rate)",f.label()); }
            }
            if f!=Firmware::Unknown { rx.firmware=f; }
        }
    }
    rx.tx.safety.received_audio();   // receive audio is the evidence the radio is up and not transmitting
}
#[derive(Clone)]
struct WorkerCfg { rate:u32, framing:Framing, capture:Option<String>, engine_start:Instant }
/// Open the radio's serial port. On a reconnection, first wait (interruptibly) for the device to reappear.
fn open_serial(port:&str,stop_bits:u8,first:bool,stop:&AtomicBool)->Result<Box<dyn serialport::SerialPort>> {
    if !first {
        while !std::path::Path::new(port).exists() { if stopped(stop) { return Err("stopped".into()); } thread::sleep(Duration::from_millis(500)); }
    }
    // The serialport API cannot guarantee glitch-free RTS during open, and opening resets the radio (its DTR is
    // wired to the processor reset). The radio must be physically safe before connecting.
    let mut serial=serialport::new(port,115200).stop_bits(if stop_bits==2 {serialport::StopBits::Two}else{serialport::StopBits::One})
        .flow_control(serialport::FlowControl::None).dtr_on_open(true)
        .timeout(Duration::from_millis(10)).open()?;   // short: the worker also paces transmit audio
    serial.write_request_to_send(false)?;
    serial.write_data_terminal_ready(true)?;
    for _ in 0..30 { if stopped(stop) { return Ok(serial); } thread::sleep(Duration::from_millis(100)); }
    Ok(serial)
}
/// The system's serial ports, with USB ids where known.
fn list_ports()->Vec<ports::Port> {
    serialport::available_ports().unwrap_or_default().into_iter().map(|p|ports::Port{
        usb:match &p.port_type { serialport::SerialPortType::UsbPort(u)=>Some((u.vid,u.pid)), _=>None },
        serial:match &p.port_type { serialport::SerialPortType::UsbPort(u)=>u.serial_number.clone(), _=>None }, name:p.port_name }).collect()
}
/// The port to open: as given, or with `auto` the (tr)uSDX's CH340. Records the port and any driver warning.
/// With `auto`, a reconnection accepts only the device found the first time (`first`).
fn resolve_port(spec:&str,shared:&Mutex<Rx>,first:&mut Option<ports::Port>)->Result<String> {
    let list=list_ports();
    let name=if spec!="auto" { spec.to_string() }
        else if let Some(f)=first.as_ref() { ports::find_again(&list,f).ok_or("waiting for the same radio to return")? }
        else { let n=ports::pick(&list)?; *first=list.iter().find(|p|p.name==n).cloned(); n };
    let warn=(ports::wch_driver_in_use(&list) || name.contains("wchusbserial")).then(||ports::WCH_DRIVER_WARNING.to_string());
    if let Some(w)=&warn { eprintln!("WARNING: {w}"); }
    let mut rx=shared.lock().unwrap(); rx.driver_warning=warn; rx.port_name=Some(name.clone());
    // The radio's identity for the emergency fast start: its USB serial, or (CH340 chips usually have none) its
    // USB ids and port name, which on macOS encodes the physical USB socket.
    rx.port_serial=list.iter().find(|p|p.name==name).and_then(|p| p.serial.clone().filter(|s|!s.is_empty())
        .or_else(|| p.usb.map(|(v,pid)|format!("{v:04x}:{pid:04x}@{}",p.name))));
    Ok(name)
}
/// Hamlib's view of the engine: the dial, tuning through the radio worker, and the transmit state.
struct HamlibRig<'a>(&'a Mutex<Rx>,&'static str);
impl rigctl::Rig for HamlibRig<'_> {
    fn mode(&self)->&'static str { self.1 }
    fn set_mode(&mut self,m:&'static str) { self.1=m; }
    fn freq(&self)->Option<u64> { let rx=self.0.lock().unwrap(); rx.radio_hz.or(rx.tune_target).or(rx.resume_hz) }
    fn tune(&mut self,hz:u64)->std::result::Result<(),i32> {
        let mut rx=self.0.lock().unwrap();
        // The Tuner's hold locks transmit; a Hamlib program (JS8Call) may still tune, since tuning never keys.
        if rx.tuner { eprintln!("Hamlib: tuning to {hz} Hz while the Tuner has the radio (transmit stays locked)"); }
        if rx.tx.keyed || rx.tx.key_req==Some(true) { eprintln!("Hamlib: tune to {hz} Hz refused while transmitting"); return Err(rigctl::RIG_ENAVAIL); }
        // A KiwiSDR between sessions (switching, full): remember the dial for the next one instead of failing.
        if !rx.connected && rx.no_fw_check { rx.resume_hz=Some(hz); return Ok(()); }
        if !rx.connected { eprintln!("Hamlib: tune to {hz} Hz refused: the radio isn't connected yet"); return Err(rigctl::RIG_EIO); }
        rx.tune=Some(hz); rx.radio_hz=None; rx.tune_target=Some(hz); Ok(())
    }
    fn transmitting(&self)->bool { self.0.lock().unwrap().tx.keyed }
    /// PTT from a Hamlib program (JS8Call...). Its audio must be coming from the BierWave TX device through the
    /// app; the over then gets every check WSJT-X's do (licence data segments for the dial the radio reports, USB,
    /// not in the Tuner, firmware, safety state, time limit) in the radio worker.
    fn set_ptt(&mut self,on:bool)->std::result::Result<(),i32> {
        let mut rx=self.0.lock().unwrap();
        if !on { if rx.tx.data_req { rx.tx.key_req=Some(false); } return Ok(()); }
        if rx.tx.policy.is_none() { eprintln!("Hamlib PTT refused: transmit is disabled"); return Err(rigctl::RIG_ENAVAIL); }
        if !rx.tx.data_link { eprintln!("Hamlib PTT refused: BierWave isn't capturing the BierWave TX device"); return Err(rigctl::RIG_ENAVAIL); }
        if rx.tuner { eprintln!("Hamlib PTT refused: the Tuner tab has the radio"); return Err(rigctl::RIG_ENAVAIL); }
        if rx.tx.cw.armed { eprintln!("Hamlib PTT refused: CW transmit is enabled in the CW Messenger"); return Err(rigctl::RIG_ENAVAIL); }
        if (rx.tx.keyed || rx.tx.key_req==Some(true)) && !rx.tx.data_req { eprintln!("Hamlib PTT refused: another transmission is on the air"); return Err(rigctl::RIG_ENAVAIL); }
        rx.tx.data_req=true; rx.tx.key_req=Some(true); rx.tx.refused=None;
        rx.tx.voice_at=Some(Instant::now()); rx.tx.voice_down=Downsampler::new();
        Ok(())
    }
}
const RIGCTL_MAX_CLIENTS:u32=8;
const RIGCTL_IDLE:Duration=Duration::from_secs(600);
/// Hamlib rigctld-compatible server: frequency, mode and (with the BierWave TX audio link) PTT for Hamlib programs.
fn serve_rigctl(listener:TcpListener,shared:Arc<Mutex<Rx>>,stop:Arc<AtomicBool>) {
    while !stopped(&stop) {
        match listener.accept() {
            Ok((stream,_))=>{
                { let mut rx=shared.lock().unwrap(); if rx.rigctl_clients>=RIGCTL_MAX_CLIENTS { continue; } rx.rigctl_clients+=1; }
                let (shared,stop)=(shared.clone(),stop.clone());
                thread::spawn(move|| {
                    // Released however the client ends, a panic included.
                    struct Slot<'a>(&'a Mutex<Rx>);
                    impl Drop for Slot<'_> { fn drop(&mut self) { if let Ok(mut rx)=self.0.lock() { rx.rigctl_clients=rx.rigctl_clients.saturating_sub(1); } } }
                    let _slot=Slot(&shared);
                    if let Err(e)=rigctl_client(stream,&shared,&stop) { eprintln!("Hamlib client: {e}"); }
                });
            },
            Err(e) if e.kind()==io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(50)),
            Err(e)=>{ eprintln!("Hamlib listener failed: {e}"); return; },
        }
    }
}
fn rigctl_client(stream:TcpStream,shared:&Mutex<Rx>,stop:&AtomicBool)->io::Result<()> {
    prepare_stream(&stream)?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut out=stream.try_clone()?;
    let mut reader=stream;
    let mut line=Vec::new(); let mut buf=[0u8;512]; let mut overlong=false;
    let mut rig=HamlibRig(shared,"USB");
    let mut heard=Instant::now();
    while !stopped(stop) {
        let n=match reader.read(&mut buf) {
            Ok(0)=>return Ok(()),
            Ok(n)=>n,
            Err(e) if matches!(e.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::TimedOut|io::ErrorKind::Interrupted)=>{
                if heard.elapsed()>RIGCTL_IDLE { return Ok(()); }   // a silent client gives its slot back
                continue
            },
            Err(e)=>return Err(e),
        };
        heard=Instant::now();
        for &b in &buf[..n] {
            if b!=b'\n' { if line.len()<rigctl::MAX_LINE { line.push(b); } else { overlong=true; } continue; }
            let text=String::from_utf8_lossy(&line).to_string(); line.clear();
            // No rigctl command is that long: it is abuse or a web page (whose header lines can be made long).
            if overlong { eprintln!("Hamlib port: closed a connection that sent an over-long line"); return Ok(()); }
            if rigctl::looks_like_http(&text) { eprintln!("Hamlib port: refused a web browser request"); return Ok(()); }
            let (reply,close)=rigctl::respond(&text,&mut rig);
            if close { return Ok(()); }
            out.write_all(reply.as_bytes())?;
        }
    }
    Ok(())
}
/// Run the radio worker; if the transport fails and `reconnect` is set, wait for the radio and run it again.
/// A failure while keyed is a safety trip (transmit locked out until restart). After any reconnection the engine
/// receives only until the TCI client asks to transmit again; a capture covers the first session only.
fn supervise<P:Read+Write>(mut open:impl FnMut(bool,&AtomicBool)->Result<P>,cfg:WorkerCfg,shared:&Mutex<Rx>,stop:&AtomicBool,reconnect:bool)->Result<()> {
    let mut first=true; let mut backoff=1u64;
    loop {
        let mut port=match open(first,stop) {
            Ok(p)=>p,
            Err(e)=>{
                if first || !reconnect || stopped(stop) { return if stopped(stop) && !first { Ok(()) } else { Err(e) }; }
                eprintln!("Radio not reopened ({e}); retrying in {backoff} s");
                for _ in 0..backoff*10 { if stopped(stop) { return Ok(()); } thread::sleep(Duration::from_millis(100)); }
                backoff=(backoff*2).min(30); continue;
            },
        };
        if stopped(stop) { return Ok(()); }
        if !first {
            let mut rx=shared.lock().unwrap(); rx.reconnecting=false; rx.reconnects+=1;
            // Opening the port resets the radio (DTR), so it restarts receiving; a lockout from a trip still stands.
            if rx.tx.safety.state==RadioState::TxUncertain { rx.tx.safety.rx_write_completed(); }
            eprintln!("Radio reconnected; receiving (transmit needs a new request)");
        }
        let session=Instant::now();
        let run_cfg=WorkerCfg{capture:if first {cfg.capture.clone()} else {None},..cfg.clone()};
        first=false;
        let result=radio_loop(&mut port,run_cfg,shared,stop);
        drop(port);
        {
            let mut rx=shared.lock().unwrap();
            rx.resume_hz=rx.tune_target.or(rx.radio_hz).or(rx.resume_hz);
            rx.connected=false; rx.queue.clear(); rx.last=None; rx.radio_hz=None; rx.tune=None; rx.tune_target=None; rx.cat_out.clear(); rx.fa_pending=0; rx.radio_mode=None;
            if rx.tx.keyed && result.is_err() { rx.tx.safety.fault(Fault::Transport); eprintln!("WARNING: radio connection lost while transmitting; transmit locked out. Check the radio is receiving."); }
            let keyed=rx.tx.keyed;
            rx.tx.cw.fault(if keyed {"the connection to the radio was lost while transmitting: check that it is receiving"} else {"the connection to the radio was lost"});   // CW must be enabled again after any break
            rx.tx.keyed=false; rx.tx.key_req=None; rx.tx.queue.clear(); rx.tx.dial_asked=None;
            rx.tx.safety.disconnected();
        }
        match result {
            Ok(())=>return Ok(()),
            Err(e) if !reconnect || stopped(stop)=>return Err(e),
            Err(e)=>{
                if session.elapsed()>Duration::from_secs(60) { backoff=1; }
                shared.lock().unwrap().reconnecting=true;
                if shared.lock().unwrap().kiwi_next.is_some() { backoff=1; continue; }   // a KiwiSDR switch: reopen now
                eprintln!("Radio connection lost: {e}. Waiting for it to return.");
                for _ in 0..backoff*10 { if stopped(stop) { return Ok(()); } thread::sleep(Duration::from_millis(100)); }
                backoff=(backoff*2).min(30);
            },
        }
    }
}
/// The radio worker: the radio port's only reader and writer. Receives and parses the stream, applies tuning,
/// decides and performs keying, paces transmit audio, enforces the transmit watchdog, and always tries to leave
/// the radio receiving with streaming stopped. Generic so the simulated radio runs exactly the same code.
fn radio_loop<P:Read+Write>(port:&mut P,cfg:WorkerCfg,shared:&Mutex<Rx>,stop:&AtomicBool)->Result<()> {
    let mut capture=match &cfg.capture { Some(p)=>Some(Capture::new(std::io::BufWriter::new(std::fs::OpenOptions::new().write(true).create_new(true).open(p)?),MAX_CAPTURE)),None=>None };
    let mut pacer:Option<TxPacer>=None;
    let operation=(|| -> Result<()> {
    port.write_all(b";UA2;FA;MD;")?;   // start streaming; read the actual dial and mode
    { let mut rx=shared.lock().unwrap(); rx.connected=true; rx.tx.safety.connected(); rx.radio_up=Some(Instant::now()); rx.firmware=Firmware::Unknown; rx.fw_samples=0; rx.fw_secs=0.0; rx.fa_pending=1;
      rx.fw_trusted=false;
      if rx.tx.policy==Some(TxPolicy::AnyFrequency) && rx.trust_ng.is_some() && rx.trust_ng==rx.port_serial {
          rx.firmware=Firmware::Ng; rx.fw_trusted=true;
          eprintln!("Radio firmware: nG, trusted from an earlier session (same radio); the receive-rate check still runs");
      } }
    let mut parser=Parser::new(cfg.framing);
    let mut resample=Resampler::new(cfg.rate,48000).ok_or("invalid RX rate")?;
    let mut buf=[0u8;512];
    let mut last_retry=Instant::now();
    let mut retries=0u8;
    // While keyed: when TX0; went out, bytes received since, and that count when the grace period ended.
    let mut keyed_at:Option<(Instant,Option<u64>)>=None;
    let mut keyed_bytes=0u64;
    let mut last_md=Instant::now();
    while !stopped(stop) {
        if shared.lock().unwrap().kiwi_next.is_some() { return Err("switching to another KiwiSDR".into()); }
        match port.read(&mut buf) {
            Ok(0)=>thread::sleep(Duration::from_millis(1)),
            Ok(n)=>{
              if let Some(c)=capture.as_mut() { c.append(&buf[..n])?; }
              // nG sends nothing while keyed but short replies, so any stream of bytes means it did not key.
              if keyed_at.is_some() { keyed_bytes+=n as u64; }
              for event in parser.feed(&buf[..n],pacer.is_some()) {
                match event {
                    Event::Audio(a)=>push_audio(shared,&mut resample,&a),
                    Event::Cat(c) if md_mode(&c).is_some()=>{
                        let mut rx=shared.lock().unwrap(); let m=md_mode(&c);
                        // The first answer after connecting: a mode left on the front panel (80 m and 40 m default to
                        // LSB) would block transmit or put FT8 on the wrong sideband, so the engine sets USB, unless
                        // the Tuner has the radio.
                        if rx.radio_mode.is_none() && m!=Some(2) && !rx.tuner && !rx.mode_unconfirmed {
                            eprintln!("The radio was in {}; setting USB for the digital modes",mode_name(m.unwrap_or(0)));
                            rx.cat_out.extend(b";MD2;MD;"); rx.mode_unconfirmed=true;
                        } else { rx.mode_unconfirmed=false; }
                        rx.radio_mode=m;
                    },
                    Event::Cat(c)=>if let Some(hz)=fa_hz(&c) {
                        let mut rx=shared.lock().unwrap();
                        rx.radio_hz=Some(hz); rx.dial_at=Some(Instant::now()); rx.fa_pending=rx.fa_pending.saturating_sub(1);
                        if rx.fa_pending==0 { rx.tune_target=None; }
                        // A dial reported while transmitting must still be inside the policy; if not, end the over.
                        if let (Some(p),Some(policy))=(pacer.as_mut(),rx.tx.policy) {
                            let inside=if rx.tx.cw.req { cw_allowed(Some(policy),Some(hz),rx.tx.cw.tone()) } else { policy.check(Some(hz)) };
                            if let Err(why)=inside {
                                p.begin_unkey(); rx.tx.queue.clear();
                                eprintln!("WARNING: the radio reports {hz} Hz while transmitting ({why}); un-keying");
                                rx.tx.cw.abort(&format!("stopped: {why}"));
                                rx.tx.refused=Some(format!("transmission stopped: {why}"));
                            }
                        }
                    },
                    Event::Malformed=>shared.lock().unwrap().malformed+=1,
                }
              }
            },
            Err(e) if e.kind()==io::ErrorKind::TimedOut || e.kind()==io::ErrorKind::Interrupted=>{},
            Err(e)=>return Err(e.into()),
        }
        // Everything that writes is decided under the lock and written after it.
        let now=cfg.engine_start.elapsed();
        let (write,event)=transmit_step(shared,&mut pacer,now);
        if !write.is_empty() {
            if pacer.is_some() || event.is_some() { shared.lock().unwrap().tx.sent_bytes+=write.len() as u64; }
            let queries=fa_queries(&write);
            if queries>0 && pacer.is_none() && !matches!(event,Some(TxEvent::Unkeyed)) { shared.lock().unwrap().fa_pending+=queries; }
            if let Err(e)=port.write_all(&write) {
                if pacer.is_some() || matches!(event,Some(TxEvent::Unkeyed)) {
                    let _=port.write_all(b";RX;");   // one more try; RF state is unknown either way
                    let mut rx=shared.lock().unwrap(); rx.tx.safety.disconnected();
                }
                return Err(format!("radio write failed{}: {e}",if pacer.is_some() {" while transmitting: check the radio is receiving; TX locked out"} else {""}).into());
            }
        }
        match event {
            Some(TxEvent::Keyed)=>{ if let Some(f)=shared.lock().unwrap().cwm.as_mut() { f.gap=true; } parser.reset(); keyed_at=Some((Instant::now(),None)); keyed_bytes=0; },
            Some(TxEvent::Unkeyed)=>{ parser.reset(); keyed_at=None; last_retry=Instant::now(); shared.lock().unwrap().tx.safety.rx_write_completed(); },
            None=>{},
        }
        // nG stops its receive stream while transmitting. If it keeps streaming well after TX0; it did not key:
        // its protections refused (TX BLOCKED: SWR, missing ID or low supply). Stop sending audio it cannot use.
        if let Some((since,base))=keyed_at.as_mut() {
            if base.is_none() && since.elapsed()>RADIO_REFUSAL_GRACE { *base=Some(keyed_bytes); }   // count only after the grace
            if base.is_some_and(|b|keyed_bytes-b>RADIO_REFUSAL_BYTES) {
                let why="the radio did not switch to transmit (it kept receiving). Its protection may have blocked TX: check SWR and the antenna, the ID setting, and the supply voltage.".to_string();
                eprintln!("WARNING: {why}");
                // Un-key here, in the worker: a request through key_req could be overwritten by the client.
                if let Some(p)=pacer.as_mut() { p.begin_unkey(); }
                let mut rx=shared.lock().unwrap(); rx.tx.cw.abort(&why); rx.tx.radio_refused=Some(why); rx.tx.queue.clear();
                keyed_at=None;
            }
        }
        if pacer.is_some() { continue; }   // no tuning or stream restarts while transmitting
        let cat=std::mem::take(&mut shared.lock().unwrap().cat_out);
        if !cat.is_empty() { port.write_all(&cat)?; shared.lock().unwrap().rate_restart=true; }
        // While the Tuner has the radio, keep its mode current (the operator may also change it on the radio).
        // Each question pauses the radio's audio briefly, so it restarts the rate window, and polling waits until the
        // firmware is confirmed (seen on the radio: polling from connect read 7803 Hz, "unknown firmware").
        let poll={ let rx=shared.lock().unwrap(); rx.tuner && rx.firmware==Firmware::Ng && !rx.tx.keyed };
        if poll && last_md.elapsed()>Duration::from_secs(2) {
            port.write_all(b";MD;")?; last_md=Instant::now(); shared.lock().unwrap().rate_restart=true;
        }
        // Tuning requests from the TCI client come through Rx.
        let tune=shared.lock().unwrap().tune.take();
        if let Some(hz)=tune { port.write_all(&tune_command(hz))?; let mut rx=shared.lock().unwrap(); rx.fa_pending+=1; rx.rate_restart=true; }
        let stale=shared.lock().unwrap().last.is_none_or(|t|t.elapsed()>Duration::from_secs(2));
        if !stale { retries=0; }
        if stale && last_retry.elapsed()>Duration::from_secs(3u64 << retries.min(3)) {
            if retries>=5 { return Err("No usable RX audio after bounded retries; check firmware, USB and settings".into()); }
            parser.reset();
            // Stop and restart the stream (the Mac audio bridge's fix for a receive stream that stalls after TX).
            port.write_all(b";UA0;UA2;")?;
            retries+=1;
            { let mut rx=shared.lock().unwrap(); if rx.connected && rx.samples>0 { rx.rx_restarts+=1; eprintln!("Receive audio stalled; restarting the stream"); } }
            last_retry=Instant::now();
        }
    }
    Ok(())
    })();
    // Leave the radio receiving, even after errors: un-key first if a transmission may be in progress.
    let keyed=pacer.is_some() || shared.lock().map(|rx|rx.tx.keyed).unwrap_or(true);
    if keyed {
        match port.write_all(&tx::unkey_bytes(b"UA0;")) {
            Ok(())=>{ eprintln!("Engine stopping while transmitting: sent RX (RF state not verified)"); if let Ok(mut rx)=shared.lock() { rx.tx.keyed=false; rx.tx.safety.rx_write_completed(); } },
            Err(e)=>eprintln!("WARNING: un-key failed ({e}); the radio may still be transmitting. Check it and switch it off if necessary."),
        }
    }
    // A mode the Tuner set must not outlive the engine: the next program to key the radio expects USB.
    let restore_usb=shared.lock().map(|rx|rx.mode_touched || rx.tuner).unwrap_or(true);
    let cleanup=port.write_all(if restore_usb {b";UA0;MD2;".as_slice()} else {b";UA0;".as_slice()});
    if let Err(ref e)=cleanup { eprintln!("RX stream stop failed: {e}"); }
    let capture_result=if let Some(c)=capture {
        let count=c.len(); let result=c.into_inner().flush(); println!("Captured {count} raw bytes"); result
    } else { Ok(()) };
    operation?;
    cleanup?;
    capture_result?;
    Ok(())
}
enum TxEvent { Keyed, Unkeyed }
const RADIO_REFUSAL_GRACE:Duration=Duration::from_millis(600);
const RADIO_REFUSAL_BYTES:u64=2000;   // ~0.26 s of receive audio
const DIAL_CONFIRM_TIMEOUT:Duration=Duration::from_millis(500);
/// One transmit decision for the radio worker. Returns the bytes to write and what they do. The worker, not the
/// TCI session, decides: licence segment for the radio's reported dial, the safety state (receiving, not locked
/// out), the watchdog (duration, client still connected). A trip locks transmit out until the engine restarts.
fn transmit_step(shared:&Mutex<Rx>,pacer:&mut Option<TxPacer>,now:Duration)->(Vec<u8>,Option<TxEvent>) {
    let mut rx=shared.lock().unwrap();
    rx.tx.beat=Instant::now();
    let request=rx.tx.key_req.take();
    if pacer.is_none() {
        // No request (or a cancelled one): forget any dial question, so the next request asks afresh and never
        // keys on an answer the radio gave before its knob was turned.
        if request!=Some(true) { rx.tx.dial_asked=None; if rx.tx.cw.req { rx.tx.cw.abort("stopped before it was sent"); } return (Vec::new(),None); }
        // A tune not yet sent would move the dial after the check below: send it first, then decide.
        if rx.tune.is_some() && rx.tx.dial_asked.is_none() { rx.tx.key_req=Some(true); return (Vec::new(),None); }
        // The licence check must use the dial the radio reports now, not a cached one (the knob may have
        // moved): ask, and key only on an FA reply that arrived after the question.
        if matches!(rx.tx.policy,Some(TxPolicy::Segments(_))) {
            match rx.tx.dial_asked {
                // MD; goes first: the radio answers in order, so the mode is current by the time the FA reply is.
                None=>{ rx.tx.dial_asked=Some(Instant::now()); rx.tx.key_req=Some(true); return (b";MD;FA;".to_vec(),None); },
                // Only an answer newer than the question, with no other question outstanding, is the current dial.
                Some(asked) if !(rx.dial_at.is_some_and(|t|t>asked) && rx.fa_pending==0 && rx.tune.is_none())=>{
                    if asked.elapsed()<DIAL_CONFIRM_TIMEOUT { rx.tx.key_req=Some(true); return (Vec::new(),None); }
                    rx.tx.dial_asked=None; rx.fa_pending=0;   // a lost reply must not block every later request
                    let why="the radio did not confirm its dial frequency".to_string();
                    eprintln!("TX refused: {why}"); if rx.tx.cw.req { rx.tx.cw.refuse(&why); } rx.tx.refused=Some(why); return (Vec::new(),None);
                },
                Some(_)=>{ rx.tx.dial_asked=None; },
            }
        }
        let phone=rx.tx.phone_req;
        let reason=if phone {
            // Push-to-talk from the Tuner: phone segments for the licence, the whole sideband inside, USB or LSB.
            (!rx.tx.phone).then(||"voice is not armed in the Tuner tab".to_string())
            .or_else(||rx.mode_unconfirmed.then(||"the radio has not confirmed its mode yet".to_string()))
            .or_else(||phone_allowed(rx.tx.policy,rx.radio_hz,rx.radio_mode).err())
        } else {
            // CW is checked for where its tone lands; everything else for the whole passband.
            if rx.tx.cw.req {
                (!rx.tx.cw.armed).then(||"CW transmit is not enabled".to_string()).or_else(||cw_allowed(rx.tx.policy,rx.radio_hz,rx.tx.cw.tone()).err())
                    .or_else(||rx.radio_mode.is_none().then(||"the radio has not reported its mode".to_string()))
            } else if rx.tx.cw.armed { Some("CW transmit is enabled in the CW Messenger: turn it off there first".to_string()) }
            else { match rx.tx.policy {
                None=>Some("transmit is disabled (start with --tx)".to_string()),
                Some(p)=>p.check(rx.radio_hz).err(),
            } }.or_else(||rx.tuner.then(||"the Tuner tab has the radio: transmit is locked until you go back to Operate".to_string()))
            .or_else(||rx.mode_unconfirmed.then(||"the radio has not confirmed USB after a mode change".to_string()))
            .or_else(||rx.radio_mode.filter(|m|*m!=2).map(|m|format!("the radio is in {}, not USB",mode_name(m))))
        }
        .or_else(||rx.firmware.tx_block()).or_else(|| match rx.tx.safety.state {
            RadioState::Receiving=>None,
            RadioState::LockedOut|RadioState::TxUncertain=>Some("transmit is locked out after a safety trip: check the radio, then restart the engine".to_string()),
            _=>Some("the radio is not streaming receive audio".to_string()),
        });
        let data=rx.tx.data_req;
        let client=rx.tx.owner();
        if reason.is_none() && rx.tx.safety.request_tx(now,client.unwrap_or(0)) {
            if rx.tx.policy==Some(TxPolicy::AnyFrequency) {   // every such transmission is on record
                eprintln!("NOTICE: transmitting at {} with frequency checks disabled (--allow-any-frequency): the control operator is responsible",
                    rx.radio_hz.map_or("an unreported dial".to_string(),|h|format!("{h} Hz")));
            }
            let (p,bytes)=TxPacer::key(now);
            *pacer=Some(p);
            rx.tx.safety.key_write_completed();
            rx.tx.keyed=true; rx.tx.transmissions+=1; rx.tx.tone=ToneMeter::new(); rx.tx.radio_refused=None; rx.tx.voice_over=phone;
            if phone { rx.tx.voice_at=Some(Instant::now()); eprintln!("Voice: transmitting at {} Hz {}",rx.radio_hz.unwrap_or(0),mode_name(rx.radio_mode.unwrap_or(0))); }
            if rx.tx.cw.req { let hz=rx.radio_hz; rx.tx.cw.keyed(hz); eprintln!("CW over: transmitting at {} Hz + {:.0} Hz tone",hz.unwrap_or(0),rx.tx.cw.tone()); }
            if data { rx.tx.voice_at=Some(Instant::now()); eprintln!("Data over (packet modem or Hamlib PTT): transmitting at {} Hz",rx.radio_hz.unwrap_or(0)); }
            let streaming=rx.streaming; rx.set_streaming(streaming);   // drop queued receive audio: none while keyed
            return (bytes,Some(TxEvent::Keyed));
        }
        let why=reason.unwrap_or_else(||"refused by the safety state".to_string());
        eprintln!("TX refused: {why}");
        if rx.tx.cw.req { rx.tx.cw.refuse(&why); }
        rx.tx.refused=Some(why); rx.tx.phone_req=false; rx.tx.data_req=false;
        return (Vec::new(),None);
    }
    let phone=rx.tx.phone_req;
    let data=rx.tx.data_req;
    let cw=rx.tx.cw.req;
    let client=rx.tx.owner();
    let fault=rx.tx.safety.watchdog(now,client);
    let stalled=(phone || data) && !pacer.as_ref().is_some_and(|p|p.unkeying()) && rx.tx.voice_at.is_none_or(|t|t.elapsed()>VOICE_STALL);
    if stalled { eprintln!("{}: audio stopped arriving; un-keying",if phone {"Voice"} else {"Data"}); }
    let p=pacer.as_mut().unwrap();
    // The watchdog keeps reporting the fault until the tail is out; say so once.
    if let (Some(f),false)=(fault,p.unkeying()) {
        eprintln!("WARNING: transmit stopped ({f:?}). TX is locked out until the engine is restarted; check the radio is receiving.");
    }
    if let (Some(f),true)=(fault,cw) { rx.tx.cw.armed=false; rx.tx.cw.abort(&format!("the safety watchdog ended the over ({f:?}); transmit is locked out")); }
    // A CW tone fades out first (6 ms), so that stopping makes no click; everything else ends where it is.
    if fault.is_some() || (request==Some(false) && !cw) || stalled { p.begin_unkey(); rx.tx.queue.clear(); }
    if cw && !p.unkeying() {
        if request==Some(false) { rx.tx.cw.abort("stopped by the operator"); }
        let t=&mut rx.tx;
        if t.cw.fill(p,now,&mut t.queue) { p.begin_unkey(); }
    }
    let bytes=p.pump(now,&mut rx.tx.queue);
    if p.finished() {
        // The paced 60 ms tail and ;RX;;UA2; are in this write.
        rx.tx.underrun_bytes+=p.underrun_bytes;
        rx.tx.keyed=false; rx.tx.queue.clear();
        let tone=std::mem::take(&mut rx.tx.tone);
        if cw { rx.tx.cw.unkeyed(); rx.tx.last_tone=None; *pacer=None; return (bytes,Some(TxEvent::Unkeyed)); }
        if phone {
            // Pitch limits are for WSJT-X tones; for a voice, only drive matters.
            for w in voice_warnings(&tone) { eprintln!("TX check: {w}"); }
            rx.tx.phone_req=false; rx.tx.voice_at=None;
        } else {
            for w in tone.warnings() { eprintln!("TX check: {w}"); }
            if data { rx.tx.data_req=false; rx.tx.voice_at=None; }
        }
        rx.tx.last_tone=Some(tone);
        *pacer=None;
        return (bytes,Some(TxEvent::Unkeyed));
    }
    (bytes,None)
}
// A socket timeout is per syscall, not a total handshake/read budget.
// A trickling peer must not indefinitely delay shutdown or 20 ms audio scheduling.
struct BudgetSocket { inner:TcpStream, read_until:Instant, write_until:Instant, handshake_left:Option<usize> }
impl BudgetSocket {
    fn new(inner:TcpStream, budget:Duration)->Self {
        let end=Instant::now()+budget;
        Self{inner,read_until:end,write_until:end,handshake_left:Some(16384)}
    }
    fn arm(&mut self, read:Duration, write:Duration) {
        let now=Instant::now(); self.read_until=now+read; self.write_until=now+write;
    }
    fn remaining(end:Instant)->io::Result<Duration> {
        let left=end.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(io::Error::new(io::ErrorKind::TimedOut,"socket operation budget expired")) } else { Ok(left) }
    }
}
impl Read for BudgetSocket {
    fn read(&mut self,buf:&mut [u8])->io::Result<usize> {
        self.inner.set_read_timeout(Some(Self::remaining(self.read_until)?)).map_err(peer_gone)?;
        let limit=self.handshake_left.unwrap_or(usize::MAX).min(buf.len());
        if limit==0 && !buf.is_empty() {return Err(io::Error::new(io::ErrorKind::InvalidData,"handshake byte limit exceeded"));}
        let n=self.inner.read(&mut buf[..limit])?;
        if let Some(left)=&mut self.handshake_left {*left-=n;}
        Ok(n)
    }
}
impl Write for BudgetSocket {
    fn write(&mut self,buf:&[u8])->io::Result<usize> {
        self.inner.set_write_timeout(Some(Self::remaining(self.write_until)?)).map_err(peer_gone)?;
        self.inner.write(buf)
    }
    fn flush(&mut self)->io::Result<()> { self.inner.flush() }
}

/// macOS refuses socket options (EINVAL) once the peer has closed the connection; that is a hang-up, not a fault.
fn peer_gone(e:io::Error)->io::Error {
    if e.kind()==io::ErrorKind::InvalidInput { io::Error::new(io::ErrorKind::ConnectionAborted,"client closed the connection") } else { e }
}
fn hung_up(e:&tungstenite::Error)->bool {
    match e {
        tungstenite::Error::ConnectionClosed|tungstenite::Error::AlreadyClosed=>true,
        tungstenite::Error::Protocol(tungstenite::error::ProtocolError::ResetWithoutClosingHandshake)=>true,
        tungstenite::Error::Io(e)=>matches!(e.kind(),io::ErrorKind::ConnectionAborted|io::ErrorKind::ConnectionReset|io::ErrorKind::BrokenPipe|io::ErrorKind::UnexpectedEof),
        _=>false,
    }
}
struct SessionCleanup<'a>(&'a Mutex<Rx>);
impl Drop for SessionCleanup<'_> {
    // A client that goes away while keyed trips the watchdog (owner no longer connected): the worker un-keys and
    // locks transmit out until restart.
    fn drop(&mut self) { if let Ok(mut rx)=self.0.lock() { rx.set_streaming(false); rx.tx.client=None; if !rx.tx.app_owned() { rx.tx.key_req=None; rx.tx.queue.clear(); } } }
}
const TX_CONFIRM_TIMEOUT:Duration=Duration::from_millis(900);   // WSJT-X waits 1000 ms for trx confirmation
const TX_CHRONO_FRAMES:u32=960;                                // 20 ms at 48 kHz per request
/// On macOS (BSD) an accepted socket inherits the listener's non-blocking mode, unlike Linux. The session relies
/// on blocking reads with short timeouts to pace itself; a non-blocking socket made it spin at 100% CPU.
fn prepare_stream(stream:&TcpStream)->io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))
}
/// One TCI session. It ends when the client leaves, the engine stops, or a newer client connects (`owner` moves
/// on): WSJT-X opens a fresh connection for "Test CAT" and after settings changes, sometimes before the old one
/// has closed, and it gives up after 2 s if nobody answers.
fn serve_client(stream:TcpStream,hz:u64,shared:&Mutex<Rx>,stop:&AtomicBool,owner:&AtomicU64,session_id:u64)->Result<()> {
    let _cleanup=SessionCleanup(shared);
    prepare_stream(&stream)?;
    stream.set_write_timeout(Some(Duration::from_millis(250)))?;
    stream.set_nodelay(true)?;
    let cfg=WebSocketConfig::default().read_buffer_size(8192).write_buffer_size(0).max_write_buffer_size(32768).max_message_size(Some(65536)).max_frame_size(Some(65536));   // TX audio: 64 + 960*8 bytes
    let mut ws=accept_hdr_with_config(BudgetSocket::new(stream,Duration::from_secs(2)),|req:&Request,response:Response| {
        if req.headers().contains_key("origin") {
            let err=tungstenite::http::Response::builder().status(403).body(Some("Browser origin refused".into())).unwrap();
            Err(err)
        } else { Ok(response) }
    },Some(cfg)).map_err(|e|format!("handshake: {e}"))?;
    ws.get_mut().handshake_left=None;
    ws.get_mut().arm(Duration::from_millis(5),Duration::from_millis(250));
    let mut s=Session::new(hz);
    {
        let mut rx=shared.lock().unwrap(); rx.set_streaming(false); if let Some(r)=rx.radio_hz { s.hz=r; }
        s.tx_enabled=rx.tx.policy.is_some(); rx.tx.client=Some(session_id);
    }
    let mut pending_tune:Option<(u64,Instant)>=None;
    let mut pending_ptt:Option<(bool,Instant)>=None;
    let mut down=Downsampler::new();
    let mut chrono:u32=0;
    for msg in s.initial() { ws.send(Message::Text(msg.into()))?; }
    let mut deadline=Instant::now();
    let mut logged=0u32;
    while !stopped(stop) && owner.load(Ordering::Relaxed)==session_id {
        ws.get_mut().arm(Duration::from_millis(5),Duration::from_millis(250));
        let read=ws.read();
        { let mut rx=shared.lock().unwrap(); rx.tci_loops+=1;
          match &read { Ok(Message::Text(_))=>rx.tci_text+=1, Ok(Message::Binary(_))=>rx.tci_binary+=1, _=>{} } }
        if let Ok(Message::Text(m))=&read { if logged<40 { logged+=1; eprintln!("TCI <- {}",m.as_str().chars().take(120).collect::<String>()); } }
        match read {
            Ok(Message::Text(msg))=>{
                let old_epoch=s.epoch;
                let replies=s.commands(msg.as_str());
                if old_epoch != s.epoch {
                    let mut rx=shared.lock().unwrap(); rx.set_streaming(s.streaming);
                    deadline=Instant::now();
                }
                if let Some(want)=s.ptt_request.take() {
                    let mut rx=shared.lock().unwrap();
                    if rx.tx.app_owned() && (rx.tx.keyed || rx.tx.key_req.is_some()) {
                        // Push-to-talk or a Hamlib data over owns this: a TCI request neither keys nor un-keys it.
                        eprintln!("TCI PTT ignored: another program's transmission is on the air");
                        if want { rx.tx.refused=Some("another program's transmission is on the air".into()); }
                    } else { rx.tx.key_req=Some(want); rx.tx.refused=None; rx.tx.phone_req=false; rx.tx.data_req=false; }
                    pending_ptt=Some((want,Instant::now()));
                }
                if let Some(want)=s.tune_request.take() {
                    let mut rx=shared.lock().unwrap();
                    if rx.tuner || rx.tx.cw.armed { eprintln!("TCI tune to {want} Hz ignored: {} has the radio",if rx.tuner {"the Tuner tab"} else {"the CW Messenger"}); }
                    else { rx.tune=Some(want); rx.radio_hz=None; pending_tune=Some((want,Instant::now())); }   // stale until FA reply
                }
                // Commit the stream state before acknowledging it to the client.
                for reply in replies { ws.send(Message::Text(reply.into()))?; }
            },
            Ok(Message::Binary(data)) if s.transmitting=>{
                match tx::parse_tx_audio(&data) {
                    Ok(left)=>{
                        let peak=left.iter().fold(0.0f32,|m,v|m.max(v.abs()));
                        let mut bytes=Vec::with_capacity(left.len()/9+2);
                        down.push(&left,|v|bytes.push(tx::encode(v)));
                        let mut rx=shared.lock().unwrap();
                        rx.tx.level=Some((peak,Instant::now()));
                        rx.tx.tone.push(&left);
                        rx.tx.queue.extend(bytes);
                        let max=(NG_TX_HZ*tx::MAX_QUEUED_MS as f64/1000.0) as usize;
                        while rx.tx.queue.len()>max { rx.tx.queue.pop_front(); rx.tx.dropped_bytes+=1; }
                    },
                    Err(e)=>eprintln!("TCI TX audio ignored: {e}"),
                }
            },
            Ok(Message::Close(_))=>break,
            Ok(_)=>{},
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(),io::ErrorKind::TimedOut|io::ErrorKind::WouldBlock)=>{},
            Err(e) if hung_up(&e)=>break,
            Err(e)=>return Err(e.into()),
        }
        if let Some((want,since))=pending_tune {
            let reported=shared.lock().unwrap().radio_hz;
            let answer=match reported {
                Some(hz)=>{ s.hz=hz; Some(hz) },                                     // confirmed (or radio refused)
                None if since.elapsed()>TUNE_TIMEOUT=>Some(s.hz),                    // no confirmation: unchanged
                None=>None,
            };
            if let Some(hz)=answer {
                pending_tune=None;
                if hz!=want { eprintln!("TCI tune to {want} Hz not confirmed; radio reports {hz} Hz"); }
                ws.send(Message::Text(format!("vfo:0,0,{hz};").into()))?;
                ws.send(Message::Text(format!("dds:0,{hz};").into()))?;
            }
        }
        let tuner=shared.lock().unwrap().tuner;
        if pending_tune.is_none() && !tuner {   // while the Tuner scans, the client keeps its own dial
            let reported=shared.lock().unwrap().radio_hz;
            if let Some(hz)=reported.filter(|h|*h!=s.hz) {   // tuned by the app or the front panel
                s.hz=hz;
                ws.send(Message::Text(format!("vfo:0,0,{hz};").into()))?;
                ws.send(Message::Text(format!("dds:0,{hz};").into()))?;
            }
        }
        // PTT: confirm only what the radio worker actually did.
        // A push-to-talk over is not this client's: it is never reported as keyed to TCI (WSJT-X would send audio).
        let (keyed,refused)={ let mut rx=shared.lock().unwrap(); (rx.tx.keyed && !rx.tx.app_owned(),rx.tx.refused.take()) };
        if let Some((want,since))=pending_ptt {
            let done=if want { keyed || refused.is_some() } else { !keyed };
            let expired=since.elapsed()>TX_CONFIRM_TIMEOUT;
            if done || expired {
                if want && !keyed && expired {
                    // Too slow: cancel the request unless the worker keyed meanwhile (checked under the lock).
                    let mut rx=shared.lock().unwrap(); if !rx.tx.keyed { rx.tx.key_req=None; }
                }
                let state={ let rx=shared.lock().unwrap(); rx.tx.keyed && !rx.tx.app_owned() };
                pending_ptt=None;
                if state && !s.transmitting { down=Downsampler::new(); chrono=0; }
                s.transmitting=state;
                ws.send(Message::Text(format!("trx:0,{state};").into()))?;
            }
        } else if s.transmitting && !keyed {
            s.transmitting=false;                      // the worker un-keyed on its own (watchdog)
            ws.send(Message::Text("trx:0,false;".into()))?;
        }
        let now=Instant::now();
        if now>=deadline {
            if s.transmitting {
                // TCI transmit: ask the client for the next 20 ms; it answers with TX_AUDIO_STREAM.
                ws.send(Message::Binary(tx::tx_chrono_frame(TX_CHRONO_FRAMES,chrono).into()))?; chrono=chrono.wrapping_add(1);
            } else if s.streaming {
                // Keep the queue draining while the Tuner has the radio, but send the client nothing to decode.
                let frame=shared.lock().unwrap().frame();
                if !tuner { ws.send(Message::Binary(frame.into()))?; }
            }
            else { shared.lock().unwrap().queue.clear(); }
            deadline+=Duration::from_millis(20);
            if deadline<now { deadline=now+Duration::from_millis(20); shared.lock().unwrap().primed=false; }
        }
    }
    ws.get_mut().arm(Duration::from_millis(5),Duration::from_millis(100));
    // Engine shutting down (not replaced by a newer client): tell the client the radio is off. WSJT-X ignores a
    // closed socket and would keep showing a dead link; "stop;" makes it report a rig failure, retry once, and
    // offer Retry, so it reconnects when the engine is back.
    if stopped(stop) { let _=ws.send(Message::Text("stop;".into())); }
    let _=ws.close(None);
    Ok(())
}
fn status_text(rx:&Rx)->String {
    let fresh=rx.last.is_some_and(|t|t.elapsed()<Duration::from_millis(500));
    format!("RX connected={} fresh={} streaming={} input_samples={} idle_samples={} malformed={} queue={} dropped={} missing={} prefill_silence={} resample_clips={} rate_trim_ppm={} radio_dial_hz={} observed_hz={} tx_state={:?} tx_keyed={} tx_count={} tx_underrun_bytes={} tx_dropped_bytes={}",rx.connected,fresh,rx.streaming,rx.samples,rx.idle_samples,rx.malformed,rx.queue.len(),rx.queue.dropped,rx.queue.missing,rx.queue.waiting,rx.resample_clips,rx.rate_ppm,rx.radio_hz.map_or("unknown".to_string(),|h|h.to_string()),rx.observed_rate().map_or("unknown".to_string(),|v|format!("{v:.2}")),rx.tx.safety.state,rx.tx.keyed,rx.tx.transmissions,rx.tx.underrun_bytes,rx.tx.dropped_bytes)
}
/// Fixed engine settings echoed in every app status line.
struct StatusMeta { listen:u16, simulate:bool, kiwi:Option<String>, policy:Option<TxPolicy>, max_tx:u64, dial:u64, wsjtx_port:Option<u16>, wsjtx_seen:Arc<Mutex<Option<WsjtxPeer>>>, rigctld:Option<u16>, kiss:Option<u16> }
/// Transmit audio from the app (Tuner voice, or a program's BierWave TX audio): base64 float32 little-endian mono
/// at 48 kHz, ~20 ms a line. Taken only while that kind of over is requested or keyed; never acknowledged.
fn app_audio(shared:&Mutex<Rx>,b64:&str,data:bool)->String {
    let Some(bytes)=base64_decode(b64.trim()) else { return String::new() };
    let samples:Vec<f32>=bytes.chunks_exact(4).map(|b|f32::from_le_bytes([b[0],b[1],b[2],b[3]])).collect();
    if samples.is_empty() || samples.len()>9600 || samples.iter().any(|v|!v.is_finite()) { return String::new(); }
    let mut rx=shared.lock().unwrap();
    let mine=if data { rx.tx.data_req } else { rx.tx.phone_req };
    if !(mine && (rx.tx.keyed || rx.tx.key_req==Some(true))) { return String::new(); }
    rx.tx.voice_at=Some(Instant::now());
    if !rx.tx.keyed { return String::new(); }   // still asking the radio for its dial and mode
    queue_tx_audio(&mut rx,&samples);
    String::new()
}
/// 48 kHz mono transmit audio into the radio's transmit queue (voice, sound-device data or the packet modem).
fn queue_tx_audio(rx:&mut Rx,samples:&[f32]) {
    let peak=samples.iter().fold(0.0f32,|m,v|m.max(v.abs()));
    let mut out=Vec::with_capacity(samples.len()/9+2);
    rx.tx.voice_down.push(samples,|v|out.push(tx::encode(v)));
    rx.tx.level=Some((peak,Instant::now()));
    rx.tx.tone.push(samples);
    rx.tx.queue.extend(out);
    let max=(NG_TX_HZ*tx::MAX_QUEUED_MS as f64/1000.0) as usize;
    while rx.tx.queue.len()>max { rx.tx.queue.pop_front(); rx.tx.dropped_bytes+=1; }
}

/// KISS TNC parameters, in KISS units (10 ms; persistence 0..255).
#[derive(Clone,Copy,Debug)]
struct KissParams { txdelay:u8, persist:u8, slot:u8, txtail:u8 }
impl Default for KissParams { fn default()->Self { KissParams{txdelay:40,persist:63,slot:20,txtail:3} } }
const KISS_MAX_CLIENTS:u32=4;
const KISS_MAX_QUEUE:usize=32;

/// KISS TCP server (Dire Wolf's interface): Reticulum's TCPClientInterface with kiss_framing, APRS clients, etc.
/// Frames heard go to every client; frames from any client are queued for the packet transmitter.
fn serve_kiss(listener:TcpListener,shared:Arc<Mutex<Rx>>,stop:Arc<AtomicBool>) {
    let mut clients:Vec<(TcpStream,packet::KissDecoder)>=Vec::new();
    let mut buf=[0u8;2048];
    while !stopped(&stop) {
        match listener.accept() {
            Ok((c,addr))=>{
                if clients.len() as u32>=KISS_MAX_CLIENTS { eprintln!("KISS: refused {addr} (client limit)"); }
                else if c.set_nonblocking(true).is_ok() { let _=c.set_nodelay(true); eprintln!("KISS: client connected ({addr})"); clients.push((c,packet::KissDecoder::default())); }
            },
            Err(e) if e.kind()==io::ErrorKind::WouldBlock=>{},
            Err(e)=>{ eprintln!("KISS listener failed: {e}"); return; },
        }
        let mut dead=Vec::new();
        for (i,(c,dec)) in clients.iter_mut().enumerate() {
            loop {
                match c.read(&mut buf) {
                    Ok(0)=>{ dead.push(i); break; },
                    Ok(n)=>for k in dec.push(&buf[..n]) {
                        let mut rx=shared.lock().unwrap();
                        match k {
                            packet::Kiss::Data(d) if !d.is_empty() && d.len()<=packet::MAX_FRAME=>{
                                if rx.kiss_tx.len()<KISS_MAX_QUEUE { rx.kiss_tx.push_back(d); } else { rx.packet_dropped+=1; eprintln!("Packet: transmit queue full; frame dropped"); }
                            },
                            packet::Kiss::TxDelay(v)=>rx.kiss.txdelay=v,
                            packet::Kiss::Persist(v)=>rx.kiss.persist=v,
                            packet::Kiss::SlotTime(v)=>rx.kiss.slot=v,
                            packet::Kiss::TxTail(v)=>rx.kiss.txtail=v,
                            _=>{},
                        }
                    },
                    Err(e) if e.kind()==io::ErrorKind::WouldBlock=>break,
                    Err(_)=>{ dead.push(i); break; },
                }
            }
        }
        let out=std::mem::take(&mut shared.lock().unwrap().kiss_out);
        for f in out {
            let wire=packet::kiss_encode(&f);
            for (i,(c,_)) in clients.iter_mut().enumerate() {
                c.set_nonblocking(false).ok(); c.set_write_timeout(Some(Duration::from_secs(2))).ok();
                if c.write_all(&wire).is_err() { dead.push(i); }
                c.set_nonblocking(true).ok();
            }
        }
        dead.sort_unstable(); dead.dedup();
        for i in dead.into_iter().rev() { clients.remove(i); eprintln!("KISS: client disconnected"); }
        shared.lock().unwrap().kiss_clients=clients.len() as u32;
        thread::sleep(Duration::from_millis(20));
    }
}

/// Packet transmitter: waits for a clear channel (carrier sense plus p-persistence, as KISS TNCs do), keys the radio
/// through the same checks as WSJT-X (licence data segments, USB, not in the Tuner, time limit, safety state),
/// sends the queued frames as one AFSK burst, and un-keys.
fn packet_transmitter(shared:Arc<Mutex<Rx>>,stop:Arc<AtomicBool>) {
    let mut seed=0x9E37_79B9_7F4A_7C15u64 ^ u64::from(std::process::id());
    let mut rand=move||{ seed^=seed<<13; seed^=seed>>7; seed^=seed<<17; (seed>>56) as u8 };
    let mut told_off=false;
    while !stopped(&stop) {
        thread::sleep(Duration::from_millis(20));
        let params={
            let mut rx=shared.lock().unwrap();
            if rx.kiss_tx.is_empty() { continue; }
            if rx.tx.policy.is_none() {
                let n=rx.kiss_tx.len() as u64; rx.kiss_tx.clear(); rx.packet_dropped+=n;
                if !told_off { eprintln!("Packet: transmit is off (receive only{}); frames are not sent",if rx.no_fw_check {": KiwiSDR"} else {""}); told_off=true; }
                continue;
            }
            let busy=rx.packet.as_ref().is_some_and(packet::Demod::busy);
            if busy || rx.tuner || rx.tx.cw.armed || rx.tx.keyed || rx.tx.key_req.is_some() || !rx.connected { None } else { Some(rx.kiss) }
        };
        let Some(p)=params else { thread::sleep(Duration::from_millis(100)); continue; };
        // p-persistence: transmit now with probability (P+1)/256, else wait a slot and listen again.
        if rand()>p.persist { thread::sleep(Duration::from_millis(u64::from(p.slot).max(1)*10)); continue; }
        let frames:Vec<Vec<u8>>={
            let mut rx=shared.lock().unwrap();
            let mut v=Vec::new(); let mut bytes=0;
            while let Some(f)=rx.kiss_tx.front() { if !v.is_empty() && bytes+f.len()>1500 { break; } bytes+=f.len(); v.push(rx.kiss_tx.pop_front().unwrap()); if v.len()>=4 { break; } }
            v
        };
        let audio=packet::modulate(&frames,u32::from(p.txdelay)*10,u32::from(p.txtail)*10,0.5);
        { let mut rx=shared.lock().unwrap();
          rx.tx.data_req=true; rx.tx.key_req=Some(true); rx.tx.refused=None;
          rx.tx.voice_at=Some(Instant::now()); rx.tx.voice_down=Downsampler::new(); }
        // Wait for the radio worker to key (it re-reads the dial for the licence check first).
        let t=Instant::now();
        let keyed=loop {
            thread::sleep(Duration::from_millis(10));
            let mut rx=shared.lock().unwrap();
            rx.tx.voice_at=Some(Instant::now());
            if rx.tx.keyed { break true; }
            if let Some(why)=rx.tx.refused.clone() { eprintln!("Packet: not sent ({why})"); break false; }
            if !rx.tx.data_req || t.elapsed()>Duration::from_secs(3) { rx.tx.key_req=None; rx.tx.data_req=false; eprintln!("Packet: not sent (the radio didn't key)"); break false; }
        };
        if !keyed { shared.lock().unwrap().packet_dropped+=frames.len() as u64; continue; }
        eprintln!("Packet: sending {} frame(s), {:.1} s",frames.len(),audio.len() as f64/packet::TX_RATE);
        let ahead=(NG_TX_HZ*0.15) as usize;
        let mut ok=true;
        for block in audio.chunks(960) {
            loop {
                let rx=shared.lock().unwrap();
                if !rx.tx.keyed || !rx.tx.data_req { ok=false; break; }
                if rx.tx.queue.len()<ahead { break; }
                drop(rx); thread::sleep(Duration::from_millis(5));
            }
            if !ok { break; }
            let mut rx=shared.lock().unwrap();
            rx.tx.voice_at=Some(Instant::now());
            queue_tx_audio(&mut rx,block);
        }
        // Let the queue drain to the radio, then un-key.
        while ok && !stopped(&stop) {
            let mut rx=shared.lock().unwrap();
            if !rx.tx.keyed { break; }
            rx.tx.voice_at=Some(Instant::now());
            if rx.tx.queue.is_empty() { break; }
            drop(rx); thread::sleep(Duration::from_millis(10));
        }
        let mut rx=shared.lock().unwrap();
        if rx.tx.data_req { rx.tx.key_req=Some(false); }
        if ok { rx.packet_tx+=frames.len() as u64; } else { rx.packet_dropped+=frames.len() as u64; eprintln!("Packet: burst cut short (transmit stopped)"); }
    }
}
/// Morse decoder output for the app: new text (may be empty), the tone, speed and whether a signal is held.
fn cw_json(d:&CwDecoder,text:&str)->String {
    format!("TRUSDX_CW {{\"text\":{},\"hz\":{:.0},\"wpm\":{:.1},\"locked\":{}}}",json_str(text),d.tone_hz(),d.wpm(),d.locked())
}
/// One-line machine-readable status for the macOS app (`TRUSDX_STATUS {...}`, once a second with --app).
fn status_json(rx:&Rx,m:&StatusMeta,uptime:Duration)->String {
    // Transmit checks: the over in progress, else the last one.
    let tone=if rx.tx.keyed { Some(&rx.tx.tone) } else { rx.tx.last_tone.as_ref() };
    let fresh=rx.last.is_some_and(|t|t.elapsed()<Duration::from_millis(500));
    let policy=match m.policy { None=>"receive_only".to_string(), Some(TxPolicy::AnyFrequency)=>"any_frequency".into(), Some(TxPolicy::Segments(l))=>format!("{l:?}").to_lowercase() };
    format!(concat!("{{\"uptime_s\":{:.1},\"simulated\":{},\"kiwi\":{},\"tci_port\":{},\"start_dial_hz\":{},\"connected\":{},\"fresh\":{},\"streaming\":{},",
        "\"radio_dial_hz\":{},\"observed_hz\":{},\"input_samples\":{},\"idle_samples\":{},\"malformed\":{},\"queue\":{},\"dropped\":{},\"missing\":{},",
        "\"prefill_silence\":{},\"resample_clips\":{},\"rate_trim_ppm\":{},\"tx_policy\":{},\"max_tx_s\":{},\"tx_state\":{},\"tx_keyed\":{},",
        "\"tx_fault\":{},\"tx_refused\":{},\"tx_count\":{},\"tx_underrun_bytes\":{},\"tx_dropped_bytes\":{},\"client\":{},",
        "\"rx_level_dbfs\":{},\"tx_level_dbfs\":{},\"tx_sent_bytes\":{},\"wsjtx_port\":{},\"wsjtx\":{},\"tune_pending\":{},",
        "\"reconnects\":{},\"reconnecting\":{},\"monitor\":{},\"tci_loops\":{},\"tci_text\":{},\"tci_binary\":{},",
        "\"firmware\":{},\"firmware_tx_block\":{},\"rx_restarts\":{},\"radio_up_s\":{},\"warming_up\":{},\"drift_hz_min\":{},\"drift_n\":{},",
        "\"tx_pitch_hz\":{},\"tx_pitch_max_hz\":{},\"tx_clip_pct\":{},\"tx_warnings\":{},\"radio_refused\":{},",
        "\"port\":{},\"driver_warning\":{},\"volume\":{},\"agc\":{},\"rigctld_port\":{},\"rigctld_clients\":{},",
        "\"radio_mode\":{},\"mode_unconfirmed\":{},\"tuner\":{},\"phone\":{},\"phone_keyed\":{},\"phone_block\":{},\"port_serial\":{},\"fw_trusted\":{},\"data_link\":{},\"data_keyed\":{},\"kiwi_error\":{},\"kiwi_ended\":{},\"kiss_port\":{},\"kiss_clients\":{},\"packet_rx\":{},\"packet_tx\":{},\"packet_dropped\":{},\"packet_busy\":{},\"wf_error\":{}}}"),
        uptime.as_secs_f64(),m.simulate,json_opt(rx.kiwi_now.as_deref().or(m.kiwi.as_deref()).map(json_str)),m.listen,m.dial,rx.connected,fresh,rx.streaming,json_opt(rx.radio_hz),json_opt(rx.observed_rate().map(|v|format!("{v:.2}"))),
        rx.samples,rx.idle_samples,rx.malformed,rx.queue.len(),rx.queue.dropped,rx.queue.missing,rx.queue.waiting,rx.resample_clips,rx.rate_ppm,
        json_str(&policy),m.max_tx,json_str(&format!("{:?}",rx.tx.safety.state)),rx.tx.keyed,json_opt(rx.tx.safety.last_fault.map(|f|json_str(&format!("{f:?}")))),
        json_opt(rx.tx.refused.as_deref().map(json_str)),rx.tx.transmissions,rx.tx.underrun_bytes,rx.tx.dropped_bytes,rx.tx.client.is_some(),
        if fresh && rx.level>0.0 { format!("{:.1}",(10.0*(2.0*rx.level).log10()).max(-120.0)) } else { "null".into() },
        rx.tx.level.filter(|(_,t)|t.elapsed()<Duration::from_secs(1)).map_or("null".into(),|(p,_)|format!("{:.1}",(20.0*f64::from(p).max(1e-6).log10()).max(-120.0))),
        rx.tx.sent_bytes,json_opt(m.wsjtx_port),m.wsjtx_seen.lock().map(|p|p.as_ref().map_or("null".to_string(),|(_,id,_)|json_str(id))).unwrap_or_else(|_|"null".into()),rx.tune.is_some(),
        rx.reconnects,rx.reconnecting,rx.monitor.is_some(),rx.tci_loops,rx.tci_text,rx.tci_binary,
        json_str(&rx.firmware.label()),json_opt(rx.firmware.tx_block().map(|w|json_str(&w))),rx.rx_restarts,
        json_opt(rx.radio_up.map(|t|t.elapsed().as_secs())),rx.radio_up.is_some_and(|t|t.elapsed().as_secs()<health::WARMUP_S),
        json_opt(rx.drift.estimate().map(|(r,_)|format!("{r:.2}"))),rx.drift.estimate().map_or(0,|(_,n)|n),
        json_opt(tone.and_then(|t|t.last_hz).map(|h|format!("{h:.0}"))),json_opt(tone.and_then(|t|t.max_hz).map(|h|format!("{h:.0}"))),
        tone.map_or("null".into(),|t|format!("{:.2}",t.clip_fraction()*100.0)),
        format!("[{}]",tone.map(|t|if rx.tx.voice_over {voice_warnings(t)} else {t.warnings()}).unwrap_or_default().iter().map(|w|json_str(w)).collect::<Vec<_>>().join(",")),
        json_opt(rx.tx.radio_refused.as_deref().map(json_str)),
        json_opt(rx.port_name.as_deref().map(json_str)),json_opt(rx.driver_warning.as_deref().map(json_str)),json_opt(rx.volume),json_opt(rx.agc),
        json_opt(m.rigctld),rx.rigctl_clients,
        json_opt(rx.radio_mode.map(|c|json_str(mode_name(c)))),rx.mode_unconfirmed,rx.tuner,
        rx.tx.phone,rx.tx.phone_req && rx.tx.keyed,json_opt(phone_allowed(rx.tx.policy,rx.radio_hz,rx.radio_mode).err().map(|e|json_str(&e))),
        json_opt(rx.port_serial.as_deref().map(json_str)),rx.fw_trusted,rx.tx.data_link,rx.tx.data_req && rx.tx.keyed,json_opt(rx.kiwi_error.as_deref().map(json_str)),rx.kiwi_ended,json_opt(m.kiss),rx.kiss_clients,rx.packet.as_ref().map_or(0,|d|d.frames),rx.packet_tx,rx.packet_dropped,rx.packet.as_ref().is_some_and(packet::Demod::busy),json_opt(rx.kiwi_wf.lock().unwrap().error.as_deref().map(json_str)))
}
/// The WSJT-X instance last heard on UDP: where to send replies, its id, and when it was heard.
type WsjtxPeer=(SocketAddr,String,Instant);
fn wsjtx_loop(sock:&UdpSocket,peer:&Mutex<Option<WsjtxPeer>>,shared:&Mutex<Rx>,stop:&AtomicBool,out:&mut impl Write) {
    let mut buf=[0u8;8192];
    let start=Instant::now();
    while !stopped(stop) {
        match sock.recv_from(&mut buf) {
            Ok((n,from))=>if let Some(p)=wsjtx::parse(&buf[..n]) {
                *peer.lock().unwrap()=if p.kind==6 { None } else { Some((from,p.id.clone(),Instant::now())) };
                if let Some((df,msg))=&p.decode { shared.lock().unwrap().drift.decode(start.elapsed().as_secs_f64(),f64::from(*df),msg); }
                if let Some(line)=p.line { let _=writeln!(out,"{line}"); let _=out.flush(); }
            },
            Err(e) if matches!(e.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::TimedOut|io::ErrorKind::Interrupted)=>{},
            Err(e)=>{ eprintln!("WSJT-X UDP: {e}"); thread::sleep(Duration::from_millis(200)); },
        }
    }
}
/// One app command; returns the acknowledgement (JSON). Tuning and WSJT-X requests never key the radio themselves.
/// Write whole lines to stdout; an error means the app is gone.
fn emit(lines:&[String])->io::Result<()> {
    if lines.is_empty() { return Ok(()); }
    let mut out=io::stdout().lock();
    for l in lines { writeln!(out,"{l}")?; }
    out.flush()
}
fn command_loop(input:impl io::BufRead,shared:&Mutex<Rx>,udp:Option<&UdpSocket>,peer:&Mutex<Option<WsjtxPeer>>,stop:&AtomicBool) {
    for line in input.lines() {
        let Ok(line)=line else { break };
        let reply=app_command(line.trim_end(),shared,udp,peer);
        if !reply.is_empty() && emit(&[format!("TRUSDX_ACK {reply}")]).is_err() { break; }
    }
    if !stopped(stop) { eprintln!("App closed; stopping the engine (radio returns to receive)"); }
    stop.store(true,Ordering::Relaxed);
}
fn base64(data:&[u8])->String {
    const A:&[u8;64]=b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out=String::with_capacity(data.len().div_ceil(3)*4);
    for c in data.chunks(3) {
        let n=(u32::from(c[0])<<16)|(u32::from(*c.get(1).unwrap_or(&0))<<8)|u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 { out.push(if i<=c.len() { A[(n>>(18-6*i)&63) as usize] as char } else { '=' }); }
    }
    out
}
/// Standard base64 (with or without padding); None on any other character.
fn base64_decode(text:&str)->Option<Vec<u8>> {
    let mut out=Vec::with_capacity(text.len()*3/4); let (mut acc,mut bits)=(0u32,0);
    for c in text.bytes() {
        let v=match c { b'A'..=b'Z'=>c-b'A', b'a'..=b'z'=>c-b'a'+26, b'0'..=b'9'=>c-b'0'+52, b'+'=>62, b'/'=>63, b'='=>break, _=>return None };
        acc=(acc<<6)|u32::from(v); bits+=6;
        if bits>=8 { bits-=8; out.push((acc>>bits) as u8); }
    }
    Some(out)
}
fn app_command(line:&str,shared:&Mutex<Rx>,udp:Option<&UdpSocket>,peer:&Mutex<Option<WsjtxPeer>>)->String {
    let ack=|cmd:&str,ok:bool,why:&str|format!("{{\"cmd\":{},\"ok\":{ok},\"detail\":{}}}",json_str(cmd),json_str(why));
    let (cmd,rest)=line.split_once(' ').unwrap_or((line,""));
    let to_wsjtx=|bytes:Vec<u8>|->String {
        let target=peer.lock().unwrap().clone();
        match (udp,target) {
            (Some(sock),Some((addr,_,_)))=>match sock.send_to(&bytes,addr) { Ok(_)=>ack(cmd,true,"sent to WSJT-X"), Err(e)=>ack(cmd,false,&e.to_string()) },
            (None,_)=>ack(cmd,false,"WSJT-X UDP is not enabled"),
            (_,None)=>ack(cmd,false,"WSJT-X has not been heard on UDP yet"),
        }
    };
    let id=||peer.lock().unwrap().as_ref().map_or("WSJT-X".to_string(),|(_,id,_)|id.clone());
    match cmd {
        "TUNE"=>{
            let Ok(hz)=rest.trim().parse::<u64>() else { return ack(cmd,false,"bad frequency") };
            if !(100_000..=60_000_000).contains(&hz) { return ack(cmd,false,"frequency out of range"); }
            let mut rx=shared.lock().unwrap();
            if rx.tx.keyed || rx.tx.key_req==Some(true) { return ack(cmd,false,"not while transmitting"); }
            if !rx.connected { return ack(cmd,false,"radio not connected"); }
            rx.tune=Some(hz); rx.radio_hz=None; rx.tune_target=Some(hz);
            ack(cmd,true,&format!("tuning to {hz} Hz"))
        },
        "HALT"=>{
            let mut rx=shared.lock().unwrap();
            let keyed=rx.tx.keyed;
            rx.tx.key_req=Some(false); rx.tx.queue.clear();
            ack(cmd,true,if keyed {"un-keying"} else {"not transmitting"})
        },
        "WSJTX_HALT"=>to_wsjtx(wsjtx::halt_tx(&id(),false)),
        // Expert receive: the Tuner tab takes the radio. Transmit is refused, TCI clients get no audio or dial
        // changes, and Hamlib cannot tune. Leaving sets USB again, and transmit stays refused until the radio
        // confirms it.
        "TUNER"=>{
            let mut rx=shared.lock().unwrap();
            match rest.trim() {
                "on"=>{
                    if rx.tx.keyed || rx.tx.key_req==Some(true) { return ack(cmd,false,"not while transmitting"); }
                    rx.tuner=true; rx.tx.key_req=None; rx.tx.cw.armed=false;
                    ack(cmd,true,"Tuner has the radio: transmit locked")
                },
                "off"=>{
                    rx.tuner=false; rx.tx.phone=false;
                    if rx.tx.phone_req { rx.tx.key_req=Some(false); }
                    if rx.connected { rx.cat_out.extend(b";MD2;MD;"); rx.mode_unconfirmed=true; }
                    ack(cmd,true,"Tuner released the radio: setting USB")
                },
                _=>ack(cmd,false,"expected on or off"),
            }
        },
        // Voice from the Tuner tab. PHONE arms it (Tuner only), PTT keys and un-keys, VOICE carries microphone audio:
        // base64 float32 little-endian mono at 48 kHz, ~20 ms a line, no acknowledgement.
        "PHONE"=>{
            let mut rx=shared.lock().unwrap();
            match rest.trim() {
                "on"=>{
                    if !rx.tuner { return ack(cmd,false,"voice is only from the Tuner tab"); }
                    if rx.tx.policy.is_none() { return ack(cmd,false,"transmit is disabled (start with --tx)"); }
                    rx.tx.phone=true; ack(cmd,true,"voice armed")
                },
                "off"=>{ rx.tx.phone=false; if rx.tx.phone_req { rx.tx.key_req=Some(false); } ack(cmd,true,"voice off") },
                _=>ack(cmd,false,"expected on or off"),
            }
        },
        "PTT"=>{
            let mut rx=shared.lock().unwrap();
            match rest.trim() {
                "on"=>{
                    if !rx.tx.phone { return ack(cmd,false,"voice is not armed"); }
                    if (rx.tx.keyed || rx.tx.key_req==Some(true)) && !rx.tx.phone_req { return ack(cmd,false,"another transmission is on the air"); }
                    rx.tx.phone_req=true; rx.tx.key_req=Some(true); rx.tx.refused=None;
                    rx.tx.voice_at=Some(Instant::now()); rx.tx.voice_down=Downsampler::new();
                    ack(cmd,true,"keying")
                },
                "off"=>{ if rx.tx.phone_req { rx.tx.key_req=Some(false); } ack(cmd,true,"un-keying") },
                _=>ack(cmd,false,"expected on or off"),
            }
        },
        "VOICE"=>app_audio(shared,rest,false),
        // Data from a sound-device program (JS8Call, fldigi, a modem): DATA on/off says the app is capturing the
        // BierWave TX device; TXAUDIO carries that audio (same format as VOICE). Keying is by the Hamlib port.
        "DATA"=>{
            let mut rx=shared.lock().unwrap();
            match rest.trim() {
                "on"=>{ rx.tx.data_link=true; ack(cmd,true,"data audio link on: Hamlib PTT can key with BierWave TX audio") },
                "off"=>{ rx.tx.data_link=false; if rx.tx.data_req { rx.tx.key_req=Some(false); } ack(cmd,true,"data audio link off") },
                _=>ack(cmd,false,"expected on or off"),
            }
        },
        "TXAUDIO"=>app_audio(shared,rest,true),
        // WF <zoom 0-14> <centre Hz> | WF off: the Kiwi's wide waterfall for the Tuner (KiwiSDR source only).
        "WF"=>{
            let rx=shared.lock().unwrap();
            if !rx.no_fw_check { return ack(cmd,false,"the wide waterfall needs a KiwiSDR source"); }
            let mut wf=rx.kiwi_wf.lock().unwrap();
            let a:Vec<&str>=rest.split_whitespace().collect();
            match a.as_slice() {
                ["off"]=>{ wf.want=None; wf.rows.clear(); ack(cmd,true,"waterfall off") },
                [z,hz]=>match (z.parse::<u8>(),hz.parse::<f64>()) {
                    (Ok(z),Ok(hz)) if z<=kiwi::WF_MAX_ZOOM as u8 && (0.0..=32e6).contains(&hz)=>{
                        if wf.want.is_none() { wf.generation+=1; wf.error=None; }
                        wf.want=Some((z,hz/1000.0)); String::new()
                    },
                    _=>ack(cmd,false,"expected WF <zoom 0-14> <centre Hz> or WF off"),
                },
                _=>ack(cmd,false,"expected WF <zoom 0-14> <centre Hz> or WF off"),
            }
        },
        // KIWI host[:port] [password]: switch the KiwiSDR source live (ports and clients stay connected).
        "KIWI"=>{
            let mut rx=shared.lock().unwrap();
            if !rx.no_fw_check { return ack(cmd,false,"the source isn't a KiwiSDR"); }
            let mut parts=rest.trim().splitn(2,' ');
            let spec=parts.next().unwrap_or("");
            match KiwiConfig::parse(spec,&rx.kiwi_ident.clone(),parts.next().unwrap_or("").trim()) {
                Ok(k)=>{ let l=k.label(); rx.kiwi_next=Some(k); rx.kiwi_error=None; rx.kiwi_ended=false; rx.kiwi_wf.lock().unwrap().error=None; ack(cmd,true,&format!("switching to KiwiSDR {l}")) },
                Err(e)=>ack(cmd,false,&e),
            }
        },
        // After a safety trip (time limit, lost client, transport error): re-arm without restarting, once the radio is
        // seen receiving again (fresh receive audio is the evidence it is not transmitting).
        "REARM"=>{
            let mut rx=shared.lock().unwrap();
            if rx.tx.keyed { return ack(cmd,false,"still transmitting"); }
            if rx.tx.safety.state!=RadioState::LockedOut { return ack(cmd,false,"transmit is not locked out"); }
            if !rx.last.is_some_and(|t|t.elapsed()<Duration::from_millis(500)) { return ack(cmd,false,"the radio is not streaming receive audio: check it first"); }
            let fault=rx.tx.safety.last_fault;
            if !rx.tx.safety.explicit_recovery() { return ack(cmd,false,"cannot re-arm yet"); }
            rx.tx.safety.last_fault=None; rx.tx.safety.received_audio();
            eprintln!("Transmit re-armed by the operator after {fault:?}");
            ack(cmd,true,"transmit re-armed")
        },
        "MODE"=>{
            let Some(m)=mode_code(rest.trim()) else { return ack(cmd,false,"expected usb, lsb, cw, am or fm") };
            let mut rx=shared.lock().unwrap();
            if !rx.connected { return ack(cmd,false,"radio not connected"); }
            if rx.tx.keyed || rx.tx.key_req==Some(true) { return ack(cmd,false,"not while transmitting"); }
            if m!=2 && !rx.tuner { return ack(cmd,false,"modes other than USB only from the Tuner tab"); }
            rx.cat_out.extend(format!(";MD{m};MD;").bytes()); rx.mode_unconfirmed=true;
            if m!=2 { rx.mode_touched=true; }
            ack(cmd,true,&format!("mode {}",mode_name(m)))
        },
        // nG receive controls. The radio does not answer either command; the last value sent is reported.
        "AGC"=>{
            let v=match rest.trim() { "off"=>0u8, "on"=>1, "digi"=>2, _=>return ack(cmd,false,"expected off, on or digi") };
            let mut rx=shared.lock().unwrap();
            if !rx.connected { return ack(cmd,false,"radio not connected"); }
            if rx.tx.keyed { return ack(cmd,false,"not while transmitting"); }
            rx.cat_out.extend(format!(";GT{v};").bytes()); rx.agc=Some(v);
            ack(cmd,true,&format!("AGC {}",rest.trim()))
        },
        "VOLUME"=>{
            let Some(v)=rest.trim().parse::<u8>().ok().filter(|v|*v<=31) else { return ack(cmd,false,"expected 0 to 31") };
            let mut rx=shared.lock().unwrap();
            if !rx.connected { return ack(cmd,false,"radio not connected"); }
            if rx.tx.keyed { return ack(cmd,false,"not while transmitting"); }
            rx.cat_out.extend(format!(";AG0{v:02};").bytes()); rx.volume=Some(v);
            ack(cmd,true,&format!("volume {v}"))
        },
        "WSJTX_MODE"=>{
            let mode=rest.trim();
            if !["FT8","FT4","WSPR","JT65","JT9","FST4","Q65","MSK144"].contains(&mode) { return ack(cmd,false,"unknown mode"); }
            to_wsjtx(wsjtx::configure_mode(&id(),mode))
        },
        "MONITOR"=>{
            let on=rest.trim()=="1";
            let mut rx=shared.lock().unwrap();
            rx.monitor=if on { Some(Vec::new()) } else { None };
            ack(cmd,true,if on {"monitor audio on"} else {"monitor audio off"})
        },
        "CW"=>{
            // "CW 0" off, "CW auto" find the tone, "CW 700" listen at 700 Hz.
            let arg=rest.trim();
            let mut rx=shared.lock().unwrap();
            if arg=="0" || arg.eq_ignore_ascii_case("off") { rx.cw=None; return ack(cmd,true,"CW decoder off"); }
            let hz=if arg.eq_ignore_ascii_case("auto") || arg.is_empty() { 0.0 } else {
                match arg.parse::<f64>() { Ok(h) if (200.0..=2500.0).contains(&h)=>h, _=>return ack(cmd,false,"expected off, auto or a tone of 200 to 2500 Hz") }
            };
            rx.cw=Some(CwDecoder::new(hz));
            ack(cmd,true,&if hz==0.0 {"CW decoder on, finding the tone".to_string()} else {format!("CW decoder on at {hz:.0} Hz")})
        },
        // CWM on | off | key=value... : the CW Messenger's receiver (see cwio::Console::command). Listening only.
        "CWM"=>{
            let mut rx=shared.lock().unwrap();
            match rest.trim() {
                "on"=>{ if rx.cwm.is_none() { rx.cwm=Some(CwFeed::default()); } ack(cmd,true,"CW receiver on") },
                "off"=>{ rx.cwm=None; rx.cwm_out.clear(); ack(cmd,true,"CW receiver off") },
                s=>match rx.cwm.as_mut() { Some(f) if f.settings.len()<100=>{ f.settings.push(s.to_string()); String::new() }, _=>ack(cmd,false,"the CW receiver is off") },
            }
        },
        // CWX arm on|off | send SETTINGS<TAB>TEXT | add TEXT | abort: CW from the CW Messenger. Only `send` transmits, only
        // after `arm on`, and only if the radio worker's checks pass; each `send` is one over.
        "CWX"=>{
            let (what,text)=rest.split_once(' ').unwrap_or((rest,""));
            let mut rx=shared.lock().unwrap();
            let limit=rx.tx.safety.max_tx().as_secs_f64();
            let r=match (what,text.trim()) {
                ("arm","on")=>if rx.tx.policy.is_none() { Err("transmit is off for this connection (receive only)".into()) }
                    else if rx.tuner { Err("the Tuner tab has the radio".into()) }
                    else if !rx.connected { Err("the radio is not connected".into()) }
                    else if rx.tx.keyed || rx.tx.key_req.is_some() { Err("another transmission is on the air".into()) }
                    else if rx.tx.safety.state==RadioState::LockedOut { Err("transmit is locked out after a safety trip: check the radio and re-arm first".into()) }
                    else { rx.tx.cw.armed=true; Ok("CW transmit enabled: audio tone in USB".into()) },
                ("arm","off")=>{
                    // A request still waiting goes with its text: left behind, it would key the radio for nobody.
                    if rx.tx.cw.req && !rx.tx.keyed { rx.tx.key_req=None; rx.tx.dial_asked=None; }
                    rx.tx.cw.armed=false; rx.tx.cw.abort("CW transmit was turned off"); Ok("CW transmit off".into()) },
                ("send",_)=>if rx.tx.keyed || rx.tx.key_req.is_some() { Err("another transmission is on the air".into()) } else {
                    let r=rx.tx.cw.prepare(text,limit);
                    if r.is_ok() { rx.tx.key_req=Some(true); rx.tx.refused=None; rx.tx.phone_req=false; rx.tx.data_req=false; }
                    r
                },
                ("add",_)=>rx.tx.cw.append(text,limit),
                ("abort",_)=>{ if rx.tx.cw.req { rx.tx.key_req=Some(false); } Ok("stopping".into()) },
                _=>Err("expected arm, send, add or abort".into()),
            };
            match r { Ok(w)=>ack(cmd,true,&w), Err(w)=>ack(cmd,false,&w) }
        },
        "SPECTRUM"=>{
            let Ok(ms)=rest.trim().parse::<u64>() else { return ack(cmd,false,"expected milliseconds") };
            if !(100..=2000).contains(&ms) { return ack(cmd,false,"interval must be 100 to 2000 ms"); }
            shared.lock().unwrap().analyzer.set_every((ms as f64*7.8125).round() as usize);
            ack(cmd,true,&format!("spectrum every {ms} ms"))
        },
        "CLOCK"=>{
            let server=if rest.trim().is_empty() {sntp::DEFAULT_SERVER.to_string()} else {rest.trim().to_string()};
            if server.len()>253 || !server.chars().all(|c|c.is_ascii_alphanumeric()||".-:, ".contains(c)) { return ack(cmd,false,"bad server name"); }
            thread::spawn(move|| {
                let servers=sntp::expand(&server);
                let line=match sntp::query_many(&servers,Duration::from_secs(3)) {
                    Ok((o,ok,asked))=>format!("TRUSDX_CLOCK {{\"server\":{},\"ok\":true,\"offset_ms\":{:.1},\"rtt_ms\":{:.1},\"stratum\":{},\"answered\":{ok},\"asked\":{asked}}}",json_str(&server),o.offset_s*1000.0,o.rtt_s*1000.0,o.stratum),
                    Err(e)=>format!("TRUSDX_CLOCK {{\"server\":{},\"ok\":false,\"error\":{}}}",json_str(&server),json_str(&e)),
                };
                let _=emit(&[line]);
            });
            ack(cmd,true,"checking clock")
        },
        "WSJTX_FREETEXT"=>{
            let Some((send,text))=rest.split_once('\t') else { return ack(cmd,false,"expected SEND<TAB>TEXT") };
            if text.len()>40 { return ack(cmd,false,"message too long"); }
            to_wsjtx(wsjtx::free_text(&id(),text,send=="1"))
        },
        "WSJTX_REPLY"=>{
            let f:Vec<&str>=rest.split('\t').collect();
            let parsed=(|| Some(wsjtx::ReplyTo{time_ms:f.first()?.parse().ok()?,snr:f.get(1)?.parse().ok()?,dt:f.get(2)?.parse().ok()?,
                df:f.get(3)?.parse().ok()?,mode:f.get(4)?,message:f.get(5)?,low_confidence:f.get(6)==Some(&"1")}))();
            match parsed { Some(r)=>to_wsjtx(wsjtx::reply(&id(),&r)), None=>ack(cmd,false,"expected TIME<TAB>SNR<TAB>DT<TAB>DF<TAB>MODE<TAB>MESSAGE") }
        },
        _=>ack(cmd,false,"unknown command"),
    }
}
fn run(o:Options)->Result<()> {
    let listener=TcpListener::bind(("127.0.0.1",o.listen)).map_err(|e| if e.kind()==io::ErrorKind::AddrInUse {
        format!("TCI port {} is already in use, probably by an engine left over from an earlier session. Quit it (Activity Monitor: *wave-engine) or pick another TCI port.",o.listen).into()
    } else { Box::<dyn Error + Send + Sync>::from(e) })?;
    listener.set_nonblocking(true)?;
    let policy=if !o.tx { None } else if o.any_frequency { Some(TxPolicy::AnyFrequency) } else { o.license.map(TxPolicy::Segments) };
    let shared=Arc::new(Mutex::new(Rx::with_tx(policy,Duration::from_secs(o.max_tx))));
    shared.lock().unwrap().trust_ng=o.trust_ng.clone();
    shared.lock().unwrap().no_fw_check=o.kiwi.is_some();
    if let Some(k)=&o.kiwi { shared.lock().unwrap().kiwi_ident=k.ident.clone(); }
    let engine_start=Instant::now();
    let stop=Arc::new(AtomicBool::new(false));
    let sig=stop.clone();
    ctrlc::set_handler(move||sig.store(true,Ordering::Relaxed))?;
    let (worker_shared,worker_stop)=(shared.clone(),stop.clone());
    let port=o.port.clone(); let stop_bits=o.stop_bits; let hz=o.hz; let kiwi=o.kiwi.clone();
    let cfg=WorkerCfg{rate:o.rate,framing:o.framing,capture:o.capture.clone(),engine_start};
    let worker=thread::spawn(move|| {
        let result=if let Some(p)=port {
            // A physical radio that disappears (cable bumped, Mac slept) is waited for and reopened, receive only.
            let resolve_shared=worker_shared.clone();
            let mut found:Option<ports::Port>=None;
            supervise(|first,stop| {
                // With `auto`, a reconnection waits for the same radio (same USB serial, or same port and USB ids),
                // so plug it back into the same USB socket; another device is never opened in its place.
                let name=loop {
                    match resolve_port(&p,&resolve_shared,&mut found) {
                        Ok(n)=>break n,
                        Err(e) if first=>return Err(e),
                        Err(_)=>{ if stopped(stop) { return Err("stopped".into()); } thread::sleep(Duration::from_millis(500)); },
                    }
                };
                open_serial(&name,stop_bits,first,stop)
            },cfg,&worker_shared,&worker_stop,true)
        } else if let Some(k)=kiwi {
            // The engine (and its TCI, Hamlib and WSJT-X ports) stays up whatever the Kiwi does. Kiwis are other
            // people's receivers, so they are never hammered: a Kiwi that can't be reached, sends no audio, is full,
            // needs a password, is down or ends the session is not retried; only a link that was working and dropped
            // is reopened, at 10, 30 and 60 s, then left. The app picks another (KIWI command) to switch live.
            let ended=Arc::new(Mutex::new(None::<String>));
            let dial=worker_shared.clone();
            let mut current=k;
            let mut gave_up=false;
            let mut worked=false;      // this Kiwi delivered audio since it was picked
            let mut retries=0u32;
            supervise(|_first,stop| {
                let mut wait_until:Option<Instant>=None;
                loop {
                    if stopped(stop) { return Err("stopped".into()); }
                    let next={ let mut rx=dial.lock().unwrap(); let n=rx.kiwi_next.take(); if n.is_some() { rx.kiwi_error=None; rx.kiwi_ended=false; } n };
                    if let Some(n)=next { eprintln!("KiwiSDR: switching to {}",n.label()); current=n; gave_up=false; worked=false; retries=0; wait_until=None; ended.lock().unwrap().take(); }
                    if let Some(why)=ended.lock().unwrap().take() {
                        eprintln!("KiwiSDR {} ended: {why}; pick another KiwiSDR (ports stay open)",current.label());
                        let mut rx=dial.lock().unwrap(); rx.kiwi_error=Some(why); rx.kiwi_ended=true; rx.kiwi_now=None; gave_up=true;
                    }
                    if gave_up || wait_until.is_some_and(|t|Instant::now()<t) { thread::sleep(Duration::from_millis(200)); continue; }
                    let hz=dial.lock().unwrap().resume_hz.unwrap_or(hz);
                    match KiwiRadio::connect(current.clone(),hz) {
                        Ok(mut r)=>{
                            r.report_end_to(ended.clone());
                            let wf=dial.lock().unwrap().kiwi_wf.clone();
                            r.attach_waterfall(wf);
                            let mut rx=dial.lock().unwrap(); rx.kiwi_now=Some(current.label()); rx.kiwi_error=None; rx.kiwi_ended=false;
                            worked=true; retries=0;
                            return Ok(r);
                        },
                        Err(e)=>{
                            let retry=worked && !KiwiRadio::is_final(&e) && retries<3;
                            let wait=[10,30,60][retries.min(2) as usize];
                            let why=e.replace(" (not retried)",""); let why=why.strip_prefix(&format!("{}: ",current.label())).unwrap_or(&why).to_string();
                            eprintln!("KiwiSDR {}: {why}{}",current.label(),if retry {format!("; trying again in {wait} s")} else {"; not retried: pick another KiwiSDR (ports stay open)".into()});
                            let mut rx=dial.lock().unwrap(); rx.kiwi_error=Some(why); rx.kiwi_ended=!retry; rx.kiwi_now=None;
                            if retry { retries+=1; wait_until=Some(Instant::now()+Duration::from_secs(wait)); } else { gave_up=true; }
                        },
                    }
                }
            },cfg,&worker_shared,&worker_stop,true)
        } else { supervise(|_,_|Ok(SimRadio::new(hz)),cfg,&worker_shared,&worker_stop,false) };
        if let Err(ref e)=result { eprintln!("Radio transport failed: {e}"); worker_stop.store(true,Ordering::Relaxed); }
        result
    });
    println!("TCI engine: ws://127.0.0.1:{}; starting dial {} Hz; {}; {}",o.listen,o.hz,if let Some(k)=&o.kiwi {format!("KIWISDR {} (receive only, as {})",k.label(),k.ident)} else if o.simulate {"SIMULATED nG RADIO".into()} else {"PHYSICAL RADIO".to_string()},
        match policy {
            Some(TxPolicy::Segments(l))=>format!("TRANSMIT ENABLED for {l:?} data segments, {} s limit (nG firmware format)",o.max_tx),
            Some(TxPolicy::AnyFrequency)=>format!("TRANSMIT ENABLED ON ANY FREQUENCY (--allow-any-frequency): no band or segment check; the control operator is responsible; {} s limit",o.max_tx),
            None=>"receive only".into() });
    let started=Instant::now();
    let rigctld_port=match o.rigctld {
        Some(port)=>match TcpListener::bind(("127.0.0.1",port)) {
            Ok(l)=>{ l.set_nonblocking(true)?; let (sh,st)=(shared.clone(),stop.clone()); thread::spawn(move||serve_rigctl(l,sh,st)); println!("Hamlib (rigctld) server: 127.0.0.1:{port} (frequency, mode; PTT only with the BierWave TX sound link)"); Some(port) },
            Err(e)=>{ eprintln!("WARNING: Hamlib port {port} unavailable ({e}); continuing without it"); None },
        },
        None=>None,
    };
    let kiss_port=match o.kiss {
        Some(port)=>match TcpListener::bind(("127.0.0.1",port)) {
            Ok(l)=>{
                l.set_nonblocking(true)?;
                shared.lock().unwrap().packet=Some(packet::Demod::new());
                let (sh,st)=(shared.clone(),stop.clone()); thread::spawn(move||serve_kiss(l,sh,st));
                let (sh,st)=(shared.clone(),stop.clone()); thread::spawn(move||packet_transmitter(sh,st));
                println!("KISS TNC: 127.0.0.1:{port} (300 baud AFSK 1600/1800 Hz; {})",if o.tx {"transmits through the same checks as WSJT-X"} else {"receive only"});
                Some(port)
            },
            Err(e)=>{ eprintln!("WARNING: KISS port {port} unavailable ({e}); is Dire Wolf running? Continuing without the packet modem"); None },
        },
        None=>None,
    };
    let peer:Arc<Mutex<Option<WsjtxPeer>>>=Arc::new(Mutex::new(None));
    let udp=match o.wsjtx_port {
        Some(port)=>{
            // A busy port (GridTracker, JTAlert) must not stop the radio: receive and TCI work without the UDP feed.
            match UdpSocket::bind(("127.0.0.1",port)) {
                Ok(sock)=>{
                    sock.set_read_timeout(Some(Duration::from_millis(200)))?;
                    let (rsock,rpeer,rstop)=(sock.try_clone()?,peer.clone(),stop.clone());
                    let rshared=shared.clone();
                    thread::spawn(move||wsjtx_loop(&rsock,&rpeer,&rshared,&rstop,&mut io::stdout()));
                    Some(sock)
                },
                Err(e)=>{
                    eprintln!("WARNING: WSJT-X UDP port {port} unavailable ({e}); another program (GridTracker, JTAlert?) may be using it. Continuing without decodes in the app; use WSJT-X's multicast UDP option or a different port.");
                    None
                },
            }
        },
        None=>None,
    };
    if o.app {
        // Commands from the macOS app, one per line on stdin. The thread is not joined: stdin may stay open.
        // If the app goes away (stdin closes), stop: the worker un-keys and leaves the radio receiving.
        let (cshared,cpeer,cstop)=(shared.clone(),peer.clone(),stop.clone());
        thread::spawn(move||command_loop(io::stdin().lock(),&cshared,udp.as_ref(),&cpeer,&cstop));
        // Belt and braces: if the app dies, this process is handed to launchd. Stop then even if stdin somehow
        // stays open (another process holding the pipe), so an orphan never keeps the radio or the TCI port.
        let (wstop,parent)=(stop.clone(),std::os::unix::process::parent_id());
        thread::spawn(move|| while !stopped(&wstop) {
            if std::os::unix::process::parent_id()!=parent { eprintln!("App went away; stopping the engine"); wstop.store(true,Ordering::Relaxed); break; }
            thread::sleep(Duration::from_millis(500));
        });
    }
    if o.app { let (sh,st)=(shared.clone(),stop.clone()); thread::spawn(move||cw_receiver(&sh,&st)); }
    let status_shared=shared.clone(); let status_stop=stop.clone();
    let status_worker={ let meta=StatusMeta{listen:o.listen,simulate:o.simulate,kiwi:o.kiwi.as_ref().map(KiwiConfig::label),policy,max_tx:o.max_tx,dial:o.hz,wsjtx_port:o.wsjtx_port,wsjtx_seen:peer.clone(),rigctld:rigctld_port,kiss:kiss_port}; let app=o.app;
      thread::spawn(move|| {
        let mut tick=0u32; let mut sent=0u64; let mut armed=false;
        while !stopped(&status_stop) {
            // Lines are built under the lock and written after it, so a slow reader can never stall the radio worker.
            let mut lines=Vec::new();
            { let mut rx=status_shared.lock().unwrap();
              if app {
                  if let Some((seq,bins))=rx.spectrum.as_ref().filter(|(n,_)|*n!=sent) { sent = *seq; lines.push(format!("TRUSDX_SPECTRUM {}",spectrum::hex(bins))); }
                  if let Some(m)=rx.monitor.as_mut().filter(|m|!m.is_empty()) { lines.push(format!("TRUSDX_AUDIO {}",base64(m))); m.clear(); }
                  { let mut wf=rx.kiwi_wf.lock().unwrap();
                    for r in wf.rows.drain(..) { lines.push(format!("TRUSDX_WF {{\"start\":{:.1},\"span\":{:.1},\"bins\":\"{}\"}}",r.start_hz,r.span_hz,base64(&r.bins))); } }
                  if let Some(d)=rx.cw.as_mut() { let text=d.take_text(); if !text.is_empty() || tick.is_multiple_of(10) { lines.push(cw_json(d,&text)); } }
                  lines.append(&mut rx.cwm_out);
                  if rx.tx.cw.active() || rx.tx.unknown() || rx.tx.cw.armed!=armed || tick.is_multiple_of(5) { armed=rx.tx.cw.armed; lines.push(rx.tx.cw.json(rx.tx.unknown(),rx.tx.keyed)); }
              }
              if tick.is_multiple_of(10) { lines.push(if app { format!("TRUSDX_STATUS {}",status_json(&rx,&meta,started.elapsed())) } else { status_text(&rx) }); }
            }
            if emit(&lines).is_err() { eprintln!("App output closed; stopping"); status_stop.store(true,Ordering::Relaxed); }
            tick=tick.wrapping_add(1);
            thread::sleep(Duration::from_millis(100));
        }
    }) };
    // Time limit is managed independently so a connected client cannot defeat it.
    let timer=o.seconds.map(|secs| { let stop=stop.clone(); thread::spawn(move|| { while !stopped(&stop) && started.elapsed()<Duration::from_secs(secs) { thread::sleep(Duration::from_millis(50)); } stop.store(true,Ordering::Relaxed); }) });
    serve_tci(listener,o.hz,&shared,&stop);
    let result=worker.join().map_err(|_|"radio worker panicked")?;
    if let Some(t)=timer { let _=t.join(); }
    status_worker.join().map_err(|_|"status worker panicked")?;
    result
}
/// Accept TCI clients until the engine stops. The newest client wins: the previous session notices within one
/// read slice and cleans up before the new one starts.
fn serve_tci(listener:TcpListener,hz:u64,shared:&Arc<Mutex<Rx>>,stop:&Arc<AtomicBool>) {
    let mut session_id=0u64;
    let owner=Arc::new(AtomicU64::new(0));
    let mut session:Option<thread::JoinHandle<()>>=None;
    while !stopped(stop) {
        match listener.accept() {
            Ok((stream,_))=>{
                // Newest client wins: the previous session notices within one read slice and cleans up first.
                session_id+=1; owner.store(session_id,Ordering::Relaxed);
                if let Some(old)=session.take() { if !old.is_finished() { eprintln!("TCI: new client connected; closing the previous session"); } let _=old.join(); }
                let (shared,stop,owner,hz,id)=(shared.clone(),stop.clone(),owner.clone(),hz,session_id);
                session=Some(thread::spawn(move|| { if let Err(e)=serve_client(stream,hz,&shared,&stop,&owner,id) { eprintln!("TCI client: {e}"); } }));
            },
            Err(e) if e.kind()==io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(20)),
            Err(e)=>{ eprintln!("Listener failed: {e}"); stop.store(true,Ordering::Relaxed); }
        }

    }
    stop.store(true,Ordering::Relaxed);
    drop(listener);   // refuse new connections before the session says "stop;", so a retry finds nothing half-alive
    if let Some(s)=session.take() { let _=s.join(); }
}
fn main()->Result<()> {
    let args:Vec<String>=env::args().skip(1).collect();
    if args.first().map(String::as_str)==Some("--replay") {
        if !(args.len()==4 || args.len()==5 && matches!(args[4].as_str(),"--strict"|"--legacy")) { return Err("usage: --replay CAPTURE NEW.wav RATE [--strict|--legacy]".into()); }
        let rate:u32=args[3].parse()?;
        if !(7000..=9000).contains(&rate) { return Err("invalid RX rate".into()); }
        let input=std::fs::File::open(&args[1])?;
        if input.metadata()?.len()>MAX_CAPTURE { return Err("capture exceeds 16 MiB".into()); }
        let output=std::fs::OpenOptions::new().write(true).create_new(true).open(&args[2])?;
        let stats=replay(input,output,rate,if args.get(4).is_some_and(|v|v=="--legacy") {Framing::Legacy}else{Framing::Strict})?;
        println!("{stats:?}"); return Ok(());
    }
    // The CW practice room: no radio, no ports, nothing that can key. See cwlab.rs.
    if args==["--cw-lab"] { cwlab::run(io::BufReader::new(io::stdin())); return Ok(()); }
    if args==["--list"] {
        let list=list_ports();
        for p in &list { println!("{}{}",p.name,if ports::is_ch340(p) {"  <- (tr)uSDX (CH340)"} else {""}); }
        match ports::pick(&list) { Ok(n)=>println!("auto: {n}"), Err(e)=>println!("auto: {e}") }
        if ports::wch_driver_in_use(&list) { println!("WARNING: {}",ports::WCH_DRIVER_WARNING); }
        return Ok(());
    }
    if args.is_empty() || args==["--help"] {
        println!("Experimental (tr)uSDX nG TCI engine. Receive only unless --tx is given.\n  --list\n  --simulate --dial-hz 7038600 [--seconds 10]\n  --kiwi HOST[:PORT] --kiwi-user CALLSIGN [--kiwi-password P] --dial-hz HZ   (a KiwiSDR as a receive-only test source)\n  --port DEVICE|auto --dial-hz HZ [--legacy] [--stop-bits 1|2] [--rx-rate HZ] [--listen PORT] [--rigctld 4532] [--kiss 8001] [--capture NEWFILE]\n       [--tx (--license technician|general|extra | --allow-any-frequency) [--max-tx-seconds 150]] [--app [--wsjtx-udp 2237]]\n  --replay CAPTURE NEW.wav RATE [--legacy]\nTransmit uses the nG firmware format and only inside your licence's data segments, unless\n--allow-any-frequency (no frequency check; the control operator is responsible). A safety trip locks TX out\nuntil restart. Software is not a hardware interlock. Ctrl+C stops.");
        return Ok(());
    }
    run(parse(args.into_iter())?)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn args<'a>(a:&'a [&'a str])->impl Iterator<Item=String>+'a { a.iter().map(|s|s.to_string()) }
    #[test] fn invalid_cli() {
        let options=parse(args(&["--simulate","--dial-hz","7038600"])).unwrap();
        assert_eq!(options.framing,Framing::Strict); assert_eq!(options.stop_bits,1);
        let legacy=parse(args(&["--simulate","--dial-hz","7038600","--legacy","--stop-bits","2"])).unwrap();
        assert_eq!(legacy.framing,Framing::Legacy); assert_eq!(legacy.stop_bits,2);
        assert!(parse(args(&["--simulate","--dial-hz","7038600","--stop-bits","3"])).is_err());
        assert!(parse(args(&["--simulate","--port","foo","--dial-hz","7038600"])).is_err());
        assert!(parse(args(&["--port","foo","--dial-hz","7038600","--rx-rate","0"])).is_err());
        assert!(parse(args(&["--port","foo","--dial-hz","7038600","--tx"])).is_err());
    }
    #[test] fn documented_command_lines_parse() {
        // README and the Swift controller's argument sets must start: a rejected default option would stop the
        // engine before it opens anything (the Python branch shipped exactly that failure).
        for argv in [&["--simulate","--dial-hz","7038600","--seconds","10"][..],
                     &["--port","/dev/cu.X","--dial-hz","7038600"],
                     &["--port","/dev/cu.X","--dial-hz","7038600","--capture","ng-rx.bin"],
                     &["--dial-hz","7038600","--rx-rate","7812","--simulate"],
                     &["--dial-hz","7038600","--rx-rate","7825","--port","/dev/cu.X","--legacy"],
                     &["--port","COM5","--dial-hz","14095600","--stop-bits","2","--listen","50002"]] {
            assert!(parse(args(argv)).is_ok(),"{argv:?}");
        }
    }
    #[test] fn actual_loopback_audio_and_ptt_refusal() {
        let listener=TcpListener::bind(("127.0.0.1",0)).unwrap();
        let addr=listener.local_addr().unwrap();
        let shared=Arc::new(Mutex::new(Rx::new()));
        let stop=Arc::new(AtomicBool::new(false));
        let (radio,flag)=(shared.clone(),stop.clone());
        let server=thread::spawn(move|| {
            let (stream,_)=listener.accept().unwrap();
            serve_client(stream,7038600,&radio,&flag,&AtomicU64::new(1),1)
        });
        let stream=TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
        let (mut client,_)=tungstenite::client(format!("ws://{addr}"),stream).unwrap();
        loop {
            if client.read().unwrap().into_text().unwrap().as_str()=="ready;" { break; }
        }
        client.send(Message::Text("trx:0,true,tci;".into())).unwrap();
        assert_eq!(client.read().unwrap().into_text().unwrap().as_str(),"trx:0,false;");
        client.send(Message::Text("audio_start:0;".into())).unwrap();
        assert_eq!(client.read().unwrap().into_text().unwrap().as_str(),"audio_start:0;");
        {
            let mut rx=shared.lock().unwrap();
            assert!(rx.streaming,"audio_start ACK preceded stream state commit");
            rx.queue.push([0.5;4800]); rx.last=Some(Instant::now());
        }
        let mut heard=false;
        for _ in 0..20 {
            if let Message::Binary(f)=client.read().unwrap() {
                assert_eq!(f.len(),64+960*8);
                assert_eq!(&f[4..8],&48000u32.to_le_bytes());
                assert_eq!(&f[24..28],&1u32.to_le_bytes());
                if f[64..].iter().any(|b|*b!=0) { heard=true; break; }
            }
        }
        stop.store(true,Ordering::Relaxed);
        let _=client.close(None);
        assert!(server.join().unwrap().is_ok());
        assert!(heard);
    }
    #[test] fn transmit_options() {
        assert!(parse(args(&["--simulate","--dial-hz","7038600","--tx"])).is_err());                       // needs a policy
        let k=parse(args(&["--kiwi","sdr.example.org:8074","--kiwi-user","KB0NDD","--dial-hz","14074000","--app"])).unwrap();
        assert_eq!(k.kiwi.as_ref().map(|k|(k.label(),k.ident.clone())),Some(("sdr.example.org:8074".to_string(),"KB0NDD".to_string())));
        assert!(!k.simulate && k.port.is_none());
        assert!(parse(args(&["--kiwi","sdr.example.org","--simulate","--dial-hz","14074000"])).is_err());      // one source
        assert!(parse(args(&["--kiwi","sdr.example.org","--port","auto","--dial-hz","14074000"])).is_err());
        assert!(parse(args(&["--kiwi","sdr.example.org","--dial-hz","14074000","--tx","--license","extra"])).is_err()); // receive only
        let c=parse(args(&["--kiwi","sdr.example.org","--dial-hz","14074000","--capture","x.bin"])).unwrap();   // off-air test recordings
        assert!(c.kiwi.is_some() && c.port.is_none() && !c.simulate && c.capture.is_some());
        assert!(parse(args(&["--simulate","--dial-hz","7038600","--allow-any-frequency"])).is_err());      // only with --tx
        assert!(parse(args(&["--simulate","--dial-hz","7038600","--legacy","--tx","--license","extra"])).is_err()); // nG only
        let any=parse(args(&["--simulate","--dial-hz","7038600","--tx","--allow-any-frequency"])).unwrap();
        assert!(any.tx && any.any_frequency && any.license.is_none());
        let seg=parse(args(&["--simulate","--dial-hz","7038600","--tx","--license","extra"])).unwrap();
        assert_eq!(seg.license,Some(License::Extra));
        assert_eq!(parse(args(&["--simulate","--dial-hz","7038600","--tx","--license","general"])).unwrap().license,Some(License::General));
        assert!(parse(args(&["--simulate","--dial-hz","7038600","--tx","--license","foo"])).is_err());
    }
    #[test] fn app_status_is_one_line_of_valid_json() {
        let mut rx=Rx::with_tx(Some(TxPolicy::Segments(License::Extra)),Duration::from_secs(150));
        rx.tx.refused=Some("dial 7300000 Hz is \"outside\" data\nsegments \\ x".into());
        rx.radio_hz=Some(7_074_000);
        let m=StatusMeta{listen:50001,simulate:true,kiwi:None,policy:Some(TxPolicy::Segments(License::Extra)),max_tx:150,dial:7_074_000,wsjtx_port:None,wsjtx_seen:Arc::new(Mutex::new(None)),rigctld:Some(4532),kiss:None};
        let line=status_json(&rx,&m,Duration::from_millis(1500));
        assert!(!line.contains('\n'));
        for part in ["\"tx_policy\":\"extra\"","\"radio_dial_hz\":7074000","\"observed_hz\":null","\"tx_fault\":null","\"tci_port\":50001",
            "\"tx_refused\":\"dial 7300000 Hz is \\\"outside\\\" data\\u000asegments \\\\ x\""] {
            assert!(line.contains(part),"{part} missing from {line}");
        }
        assert_eq!(line.matches('{').count(),1); assert!(line.starts_with('{') && line.ends_with('}'));
    }
    #[test] fn waterfall_feed_follows_receive_audio() {
        let shared=Mutex::new(Rx::new()); let mut r=Resampler::new(7812,48000).unwrap();
        let tone:Vec<u8>=(0..4000).map(|i|(128.0+100.0*(std::f64::consts::TAU*1000.0*f64::from(i)/7812.5).sin()) as u8).collect();
        push_audio(&shared,&mut r,&tone);
        let (seq,bins)=shared.lock().unwrap().spectrum.clone().expect("spectrum while idle (no TCI client)");
        assert!(seq>=1 && bins.len()==spectrum::BINS);
        assert_eq!(bins.iter().enumerate().max_by_key(|(_,v)|**v).unwrap().0,131);   // 1000 Hz / 7.63 Hz
    }
    #[test] fn fa_reply_parsing_and_tune_command() {
        assert_eq!(fa_hz(b"FA00014074000;"),Some(14_074_000));
        for bad in [&b"FA0001407400;"[..],b"FB00014074000;",b"FA0001407400X;",b"FA00014074000",b"MD2;"] { assert_eq!(fa_hz(bad),None); }
        assert_eq!(tune_command(7_038_600),b";FA00007038600;FA;".to_vec());
    }
    /// Connect a real WebSocket client, ask for a frequency, return the vfo reply and how long it took.
    fn tune_over_tci(radio_confirms:bool)->(String,String,Duration) {
        let listener=TcpListener::bind(("127.0.0.1",0)).unwrap();
        let addr=listener.local_addr().unwrap();
        let shared=Arc::new(Mutex::new(Rx::new()));
        shared.lock().unwrap().radio_hz=Some(7_038_600);
        let stop=Arc::new(AtomicBool::new(false));
        let (radio,flag)=(shared.clone(),stop.clone());
        let server=thread::spawn(move|| { let (st,_)=listener.accept().unwrap(); serve_client(st,7_038_600,&radio,&flag,&AtomicU64::new(1),1) });
        // Stand-in radio worker: takes the request like serial_rx does and, if it "confirms", reports the dial.
        let (worker_rx,worker_stop)=(shared.clone(),stop.clone());
        let worker=thread::spawn(move|| { let mut sent=None; while !worker_stop.load(Ordering::Relaxed) {
            { let mut rx=worker_rx.lock().unwrap(); if let Some(hz)=rx.tune.take() { sent=Some(hz); if radio_confirms { rx.radio_hz=Some(hz); } } }
            thread::sleep(Duration::from_millis(10)); } sent });
        let stream=TcpStream::connect(addr).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        let (mut client,_)=tungstenite::client(format!("ws://{addr}"),stream).unwrap();
        loop { if client.read().unwrap().into_text().unwrap().as_str()=="ready;" { break; } }
        let t0=Instant::now();
        client.send(Message::Text("vfo:0,0,14074000;".into())).unwrap();
        let mut texts=Vec::new();
        while texts.len()<2 { if let Message::Text(t)=client.read().unwrap() { texts.push(t.to_string()); } }
        let took=t0.elapsed();
        stop.store(true,Ordering::Relaxed); let _=client.close(None);
        assert!(server.join().unwrap().is_ok());
        assert_eq!(worker.join().unwrap(),Some(14_074_000),"request must reach the radio worker");
        (texts[0].clone(),texts[1].clone(),took)
    }
    #[test] fn tci_tuning_is_confirmed_by_the_radio() {
        let (vfo,dds,took)=tune_over_tci(true);
        assert_eq!((vfo.as_str(),dds.as_str()),("vfo:0,0,14074000;","dds:0,14074000;"));
        assert!(took<TUNE_TIMEOUT);
    }
    #[test] fn unconfirmed_tuning_reports_the_unchanged_dial() {
        let (vfo,_,took)=tune_over_tci(false);
        assert_eq!(vfo,"vfo:0,0,7038600;");               // never claim a frequency the radio did not report
        assert!(took>=TUNE_TIMEOUT);
    }
    #[test] fn idle_rx_is_not_an_overflow() {
        let shared=Mutex::new(Rx::new()); let mut r=Resampler::new(7812,48000).unwrap();
        push_audio(&shared,&mut r,&[128;1000]);
        let mut rx=shared.lock().unwrap();
        assert_eq!(rx.idle_samples,1000); assert_eq!(rx.queue.dropped,0); assert!(rx.queue.is_empty());
        rx.streaming=true; drop(rx);
        push_audio(&shared,&mut r,&[128;100]);
        assert!(!shared.lock().unwrap().queue.is_empty());
    }
    #[test] fn prefill_preserves_audio_and_session_reset() {
        let mut r=Rx::new(); r.last=Some(Instant::now()); r.set_streaming(true);
        r.queue.push([0.5;BLOCK]);
        assert!(r.frame()[64..].iter().all(|b|*b==0)); assert_eq!(r.queue.len(),BLOCK);
        r.queue.push([0.5;2*BLOCK]); assert!(r.frame()[64..].iter().any(|b|*b!=0));
        assert_eq!(r.queue.len(),2*BLOCK); assert!(r.primed);
        assert!(r.rate_ppm<0,"below the 80 ms target: produce slightly more samples");
        r.set_streaming(false); r.set_streaming(true);
        assert!(r.queue.is_empty()); assert!(!r.primed);
    }
    #[test] fn expired_socket_budget_is_enforced_before_read() {
        let listener=TcpListener::bind(("127.0.0.1",0)).unwrap();
        let client=TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_peer,_)=listener.accept().unwrap();
        let mut stream=BudgetSocket::new(client,Duration::ZERO);
        assert_eq!(stream.read(&mut [0;1]).unwrap_err().kind(),io::ErrorKind::TimedOut);
        assert_eq!(stream.write(b"x").unwrap_err().kind(),io::ErrorKind::TimedOut);
    }
    #[test] fn handshake_byte_budget_is_enforced() {
        let listener=TcpListener::bind(("127.0.0.1",0)).unwrap();
        let mut client=TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server,_)=listener.accept().unwrap();
        client.write_all(b"abcd").unwrap();
        let mut stream=BudgetSocket::new(server,Duration::from_secs(2));
        stream.handshake_left=Some(3);
        let mut data=[0;3]; stream.read_exact(&mut data).unwrap();
        assert_eq!(&data,b"abc");
        assert_eq!(stream.read(&mut [0;1]).unwrap_err().kind(),io::ErrorKind::InvalidData);
        stream.handshake_left=None;
        let mut next=[0;1]; stream.read_exact(&mut next).unwrap(); assert_eq!(&next,b"d");
    }
    #[test] fn browser_origin_is_rejected() {
        use tungstenite::client::IntoClientRequest;
        let listener=TcpListener::bind(("127.0.0.1",0)).unwrap();
        let addr=listener.local_addr().unwrap();
        let server=thread::spawn(move|| {
            let (socket,_)=listener.accept().unwrap();
            serve_client(socket,7038600,&Mutex::new(Rx::new()),&AtomicBool::new(false),&AtomicU64::new(1),1)
        });
        let client=TcpStream::connect(addr).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut req=format!("ws://{addr}").into_client_request().unwrap();
        req.headers_mut().insert("origin","https://example.com".parse().unwrap());
        let response=tungstenite::client(req,client);
        assert!(matches!(response,Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(ref res))) if res.status().as_u16()==403));
        assert!(server.join().unwrap().is_err());
    }
    #[test] fn empty_chunk_is_not_fresh_audio() {
        let shared=Mutex::new(Rx::new()); let mut resampler=Resampler::new(7812,48000).unwrap();
        push_audio(&shared,&mut resampler,&[]); assert!(shared.lock().unwrap().last.is_none());
    }
    #[test] fn stale_frame_is_silence() {
        let mut r=Rx::new(); r.queue.push([0.5;960]); r.last=Some(Instant::now()-Duration::from_secs(1));
        let f=r.frame(); assert!(f[64..].iter().all(|x|*x==0)); assert_eq!(r.queue.missing,0); assert_eq!(r.queue.waiting,960);
    }
}
#[cfg(test)]
mod drift_tests {
    use super::*;
    /// Virtual-time model: the radio delivers samples at `ratio` times the nominal rate in jittered 1-5 ms
    /// bursts; the resampler turns each into 48 kHz output scaled by the controller's current ratio trim
    /// (1 / (1 + ppm)); the TCI side takes one 960-sample frame every 20 ms. Returns (silence inserted
    /// after warm-up, i.e. missing plus re-prime samples; dropped samples; min and max queue level) over the
    /// second half.
    pub(super) fn simulate(ratio:f64,seconds:u32)->(u64,u64,usize,usize,i32) {
        let mut rx=Rx::new(); rx.set_streaming(true);
        let (mut t,mut next,mut acc,mut seed)=(0.0f64,0.02f64,0.0f64,7u32);
        let (mut lo,mut hi,mut missing_at_half)=(usize::MAX,0usize,None);
        while t<f64::from(seconds) {
            seed=seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let dt=0.001+0.004*f64::from(seed>>8)/f64::from(1u32<<24);
            t+=dt; acc+=48000.0*ratio*dt/(1.0+f64::from(rx.rate_ppm)*1e-6);
            let n=acc as usize; acc-=n as f64;
            rx.queue.push(std::iter::repeat_n(0.5f32,n)); rx.last=Some(Instant::now());
            while next<=t {
                rx.frame(); next+=0.02;
                if t>f64::from(seconds)/2.0 {
                    missing_at_half.get_or_insert(rx.queue.missing+rx.queue.waiting);
                    lo=lo.min(rx.queue.len()); hi=hi.max(rx.queue.len());
                }
            }
        }
        (rx.queue.missing+rx.queue.waiting-missing_at_half.unwrap_or(0),rx.queue.dropped,lo,hi,rx.rate_ppm)
    }
    #[test] fn clock_drift_is_absorbed_without_gaps_or_drops() {
        // Before drift control: a 7800 Hz radio got ~22,000 samples of inserted silence in the second five
        // minutes, and a 7825 Hz radio sat at the 240 ms queue cap dropping ~39,000 samples. The controller must
        // also settle to the actual clock error rather than hunt.
        for (rate,ratio) in [(7800,7800.0/7812.0),(7812,1.0),(7825,7825.0/7812.0)] {
            let (silence,dropped,lo,hi,ppm)=simulate(ratio,300);
            println!("DRIFT radio {rate} Hz: queue {lo}..{hi} samples after a frame, trim {ppm} ppm");
            assert_eq!((silence,dropped),(0,0),"radio at {rate} Hz");
            assert!(lo>=BLOCK && hi<TARGET+2*BLOCK,"radio at {rate} Hz: queue {lo}..{hi}");
            let drift_ppm=(ratio-1.0)*1e6;
            assert!((f64::from(ppm)-drift_ppm).abs()<250.0,"radio at {rate} Hz: trim {ppm} ppm vs drift {drift_ppm:.0}");
        }
    }
}
#[cfg(test)]
mod tx_end_to_end {
    //! The real radio worker and TCI server against the simulated nG radio, with a client that behaves like
    //! WSJT-X's TCI transceiver: trx:0,true; then answer each TX_CHRONO with that many frames of audio.
    use super::*;
    use bierwave_engine::sim::SimLog;
    type Ws=tungstenite::WebSocket<TcpStream>;
    struct Station { shared:Arc<Mutex<Rx>>, stop:Arc<AtomicBool>, radio:SimRadio, worker:Option<thread::JoinHandle<Result<()>>>, server:Option<thread::JoinHandle<Result<()>>>, ws:Option<Ws> }
    impl Station {
        fn start(dial:u64,license:Option<License>,max_tx:Duration)->Self { Self::start_with(dial,license.map(TxPolicy::Segments),max_tx) }
        fn start_with(dial:u64,policy:Option<TxPolicy>,max_tx:Duration)->Self {
            let shared=Arc::new(Mutex::new(Rx::with_tx(policy,max_tx)));
            let stop=Arc::new(AtomicBool::new(false));
            let radio=SimRadio::new(dial);
            let (ws_,wst,mut port)=(shared.clone(),stop.clone(),radio.clone());
            let cfg=WorkerCfg{rate:7812,framing:Framing::Strict,capture:None,engine_start:Instant::now()};
            let worker=thread::spawn(move||radio_loop(&mut port,cfg,&ws_,&wst));
            let listener=TcpListener::bind(("127.0.0.1",0)).unwrap(); let addr=listener.local_addr().unwrap();
            let (ss,st)=(shared.clone(),stop.clone());
            let server=thread::spawn(move||{ let (c,_)=listener.accept().unwrap(); serve_client(c,dial,&ss,&st,&AtomicU64::new(1),1) });
            let stream=TcpStream::connect(addr).unwrap(); stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let (mut ws,_)=tungstenite::client(format!("ws://{addr}"),stream).unwrap();
            loop { if let Message::Text(t)=ws.read().unwrap() { if t.as_str()=="ready;" { break; } } }
            let st=Station{shared,stop,radio,worker:Some(worker),server:Some(server),ws:Some(ws)};
            st.wait(|s|s.shared.lock().unwrap().tx.safety.state==RadioState::Receiving,3.0);   // receive audio seen
            st.shared.lock().unwrap().firmware=Firmware::Ng;   // the real check needs a minute of receive audio
            st
        }
        fn wait(&self,cond:impl Fn(&Self)->bool,secs:f64)->bool { let t=Instant::now(); while t.elapsed().as_secs_f64()<secs { if cond(self) {return true;} thread::sleep(Duration::from_millis(10)); } cond(self) }
        fn ws(&mut self)->&mut Ws { self.ws.as_mut().unwrap() }
        fn text(&mut self,timeout:f64)->Option<String> {
            let t=Instant::now();
            while t.elapsed().as_secs_f64()<timeout { match self.ws().read() { Ok(Message::Text(m))=>return Some(m.to_string()), Ok(_)=>{}, Err(_)=>return None } }
            None
        }
        /// Act like WSJT-X while keyed: answer TX_CHRONO requests with a tone; return any text received.
        fn transmit_for(&mut self,secs:f64,tone_hz:f64,phase:&mut f64)->Vec<String> {
            let t=Instant::now(); let mut texts=Vec::new();
            while t.elapsed().as_secs_f64()<secs {
                match self.ws().read() {
                    Ok(Message::Binary(b)) if b.len()>=64 && u32::from_le_bytes(b[24..28].try_into().unwrap())==3=>{
                        let frames=u32::from_le_bytes(b[20..24].try_into().unwrap()) as usize;
                        let mut pkt=Vec::new();
                        for f in [0u32,48000,3,0,0,frames as u32,2,0,0,0,0,0,0,0,0,0] { pkt.extend(f.to_le_bytes()); }
                        for _ in 0..frames { *phase+=std::f64::consts::TAU*tone_hz/48000.0; let v=(0.5*phase.sin()) as f32; pkt.extend(v.to_le_bytes()); pkt.extend(v.to_le_bytes()); }
                        self.ws().send(Message::Binary(pkt.into())).unwrap();
                    },
                    Ok(Message::Text(m))=>texts.push(m.to_string()),
                    Ok(_)=>{}, Err(_)=>break,
                }
            }
            texts
        }
        fn log(&self)->SimLog { self.radio.log() }
        fn finish(mut self)->(SimLog,Result<()>) {
            if let Some(mut ws)=self.ws.take() { let _=ws.close(None); }
            thread::sleep(Duration::from_millis(100));
            self.stop.store(true,Ordering::Relaxed);
            let _=self.server.take().unwrap().join();
            let r=self.worker.take().unwrap().join().unwrap();
            (self.radio.log(),r)
        }
    }
    fn tone_level(bytes:&[u8],f:f64)->f64 {
        let (mut re,mut im)=(0.0,0.0);
        for (i,&b) in bytes.iter().enumerate() { let v=(f64::from(b)-128.0)/127.0; let a=std::f64::consts::TAU*f*i as f64/NG_TX_HZ; re+=v*a.cos(); im+=v*a.sin(); }
        2.0*re.hypot(im)/bytes.len() as f64
    }

    #[test] fn wsjtx_style_transmission_reaches_the_radio_in_ng_format() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"),"keying must be confirmed within WSJT-X's 1 s");
        let mut phase=0.0;
        let texts=st.transmit_for(2.0,1500.0,&mut phase);
        assert!(texts.is_empty(),"{texts:?}");
        st.ws().send(Message::Text("trx:0,false;".into())).unwrap();
        let mut reply=None; for _ in 0..50 { if let Some(t)=st.text(0.1) { reply=Some(t); break; } }
        assert_eq!(reply.as_deref(),Some("trx:0,false;"));
        assert!(st.wait(|s|s.shared.lock().unwrap().tx.safety.state==RadioState::Receiving,2.0),"receive resumes");
        let (log,r)=st.finish(); r.unwrap();
        assert_eq!(log.transmissions.len(),1);
        let tx=&log.transmissions[0];
        let secs=tx.len() as f64/NG_TX_HZ;
        assert!((2.0..2.6).contains(&secs),"transmitted {secs:.2} s");
        let leadin=tx.iter().take_while(|&&b|b==0x80).count() as f64/NG_TX_HZ;
        assert!(leadin>=0.15,"lead-in {leadin}");
        assert!(!tx.contains(&b';'));
        let body=&tx[(0.4*NG_TX_HZ) as usize..tx.len()-(0.2*NG_TX_HZ) as usize];
        let level=tone_level(body,1500.0);
        assert!((0.45..0.55).contains(&level),"1500 Hz arrives at the radio at level {level}");
        assert!(tone_level(body,1700.0)<0.02,"tone is clean");
        assert!(log.max_lead_s<0.075,"wire lead {:.3} s",log.max_lead_s);
        assert!(log.starved_s<0.03,"radio buffer ran dry for {:.3} s",log.starved_s);
        let c=&log.commands; let k=c.iter().position(|x|x=="TX0").unwrap();
        assert_eq!(&c[k..k+3],&["TX0".to_string(),"RX".into(),"UA2".into()]);
    }
    #[test] fn dial_outside_licence_data_segment_never_keys() {
        for dial in [14_200_000,5_357_000,14_148_000] {   // 20 m phone, 60 m (not modelled), signal crossing 14.150
            let mut st=Station::start(dial,Some(License::Extra),Duration::from_secs(150));
            st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
            assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"),"{dial}");
            let (log,r)=st.finish(); r.unwrap();
            assert!(log.transmissions.is_empty() && !log.commands.contains(&"TX0".into()),"{dial}");
        }
    }
    #[test] fn dial_moved_on_the_front_panel_is_caught_before_keying() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        st.radio.front_panel_tune(14_230_000);                // the engine still believes 14.074 MHz
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        // The fresh dial read is also reported to the client (vfo/dds) before the refusal.
        let mut texts=Vec::new();
        while let Some(t)=st.text(1.0) { let done=t.starts_with("trx:"); texts.push(t); if done { break; } }
        assert_eq!(texts.last().map(String::as_str),Some("trx:0,false;"),"{texts:?}");
        assert!(texts.contains(&"vfo:0,0,14230000;".to_string()),"{texts:?}");
        let (log,_)=st.finish();
        assert!(!log.commands.contains(&"TX0".into()));
    }
    #[test] fn allow_any_frequency_keys_outside_data_segments_but_keeps_the_breaker() {
        for dial in [14_230_000,5_357_000,7_200_000] {        // 20 m phone, 60 m, 40 m phone
            let mut st=Station::start_with(dial,Some(TxPolicy::AnyFrequency),Duration::from_secs(1));
            st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
            assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"),"{dial}");
            let mut phase=0.0;
            assert_eq!(st.transmit_for(1.6,1000.0,&mut phase),["trx:0,false;"],"time limit still applies at {dial}");
            st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
            assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"),"breaker still applies at {dial}");
            let (log,_)=st.finish();
            assert_eq!(log.transmissions.len(),1);
        }
    }
    #[test] fn receive_only_engine_never_keys() {
        let mut st=Station::start(14_074_000,None,Duration::from_secs(150));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"));
        let (log,_)=st.finish();
        assert!(!log.commands.contains(&"TX0".into()));
    }
    #[test] fn time_limit_unkeys_and_locks_out_until_restart() {
        let mut st=Station::start(7_074_000,Some(License::Extra),Duration::from_secs(1));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        let mut phase=0.0;
        let texts=st.transmit_for(1.6,1000.0,&mut phase);
        assert_eq!(texts,["trx:0,false;"],"the engine tells the client it un-keyed");
        assert!(!st.log().keyed);
        // WSJT-X's routine RX; and a new attempt do not clear the breaker
        st.ws().send(Message::Text("trx:0,false;trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"));
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"));
        assert!(st.wait(|s|s.shared.lock().unwrap().tx.safety.state==RadioState::LockedOut,2.0));
        let (log,_)=st.finish();
        assert_eq!(log.transmissions.len(),1);
        let secs=log.transmissions[0].len() as f64/NG_TX_HZ;
        assert!(secs<1.2,"stopped after {secs:.2} s");
    }
    #[test] fn client_disconnect_while_keyed_unkeys_and_locks_out() {
        let mut st=Station::start(7_074_000,Some(License::Extra),Duration::from_secs(150));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        let mut phase=0.0; st.transmit_for(0.5,1000.0,&mut phase);
        drop(st.ws.take());                                   // WSJT-X crashes or the socket drops
        assert!(st.wait(|s|!s.log().keyed,2.0),"radio un-keyed after the client vanished");
        assert!(st.wait(|s|s.shared.lock().unwrap().tx.safety.state==RadioState::LockedOut,3.0));
        let _=st.finish();
    }
    #[test] fn shutdown_while_keyed_unkeys_the_radio() {
        let mut st=Station::start(7_074_000,Some(License::Extra),Duration::from_secs(150));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        let mut phase=0.0; st.transmit_for(0.3,1000.0,&mut phase);
        st.stop.store(true,Ordering::Relaxed);               // Ctrl+C
        let (log,_)=st.finish();
        assert!(!log.keyed);
        let c=&log.commands; assert_eq!(c.last().map(String::as_str),Some("UA0"));
        assert!(c.contains(&"RX".into()));
    }
    fn no_peer()->Mutex<Option<WsjtxPeer>> { Mutex::new(None) }
    #[test] fn accepted_tci_socket_waits_instead_of_spinning() {
        // Reproduce macOS: the accepted socket comes back non-blocking.
        let listener=TcpListener::bind(("127.0.0.1",0)).unwrap(); listener.set_nonblocking(true).unwrap();
        let _client=TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let stream=loop { match listener.accept() { Ok((s,_))=>break s, Err(_)=>thread::sleep(Duration::from_millis(5)) } };
        stream.set_nonblocking(true).unwrap();
        prepare_stream(&stream).unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(60))).unwrap();
        let t=Instant::now(); let mut b=[0u8;8];
        let r=(&stream).read(&mut b);
        assert!(r.is_err() && t.elapsed()>=Duration::from_millis(45),"read must wait for its timeout, not return at once ({:?})",t.elapsed());
    }
    /// Runs the supervisor over a sequence of simulated radios (each "reconnection" opens the next one).
    fn supervised(radios:Vec<SimRadio>)->(Arc<Mutex<Rx>>,Arc<AtomicBool>,thread::JoinHandle<Result<()>>) {
        let shared=Arc::new(Mutex::new(Rx::with_tx(Some(TxPolicy::Segments(License::Extra)),Duration::from_secs(150))));
        let stop=Arc::new(AtomicBool::new(false));
        let (s,st)=(shared.clone(),stop.clone());
        let h=thread::spawn(move|| {
            let mut next=radios.into_iter();
            let cfg=WorkerCfg{rate:7812,framing:Framing::Strict,capture:None,engine_start:Instant::now()};
            supervise(move|_,_|next.next().ok_or_else(||"no more radios".into()),cfg,&s,&st,true)
        });
        (shared,stop,h)
    }
    fn until(cond:impl Fn()->bool,secs:f64)->bool { let t=Instant::now(); while t.elapsed().as_secs_f64()<secs { if cond() {return true;} thread::sleep(Duration::from_millis(10)); } cond() }
    #[test] fn unplugged_radio_is_reopened_and_receives_again() {
        let (a,b)=(SimRadio::new(14_074_000),SimRadio::new(14_074_000));
        let (shared,stop,h)=supervised(vec![a.clone(),b.clone()]);
        assert!(until(||shared.lock().unwrap().tx.safety.state==RadioState::Receiving,3.0));
        a.unplug();
        assert!(until(||shared.lock().unwrap().reconnecting,2.0),"supervisor noticed the loss");
        assert!(until(||{ let rx=shared.lock().unwrap(); rx.reconnects==1 && rx.tx.safety.state==RadioState::Receiving && rx.radio_hz==Some(14_074_000) },5.0));
        assert!(shared.lock().unwrap().tx.safety.last_fault.is_none(),"losing the radio while receiving is not a trip");
        stop.store(true,Ordering::Relaxed); h.join().unwrap().unwrap();
        assert_eq!(b.log().commands.last().map(String::as_str),Some("UA0"));
    }
    #[test] fn radio_lost_while_transmitting_locks_transmit_out_after_reconnect() {
        let (a,b)=(SimRadio::new(14_074_000),SimRadio::new(14_074_000));
        let (shared,stop,h)=supervised(vec![a.clone(),b.clone()]);
        assert!(until(||shared.lock().unwrap().tx.safety.state==RadioState::Receiving,3.0));
        { let mut rx=shared.lock().unwrap(); assert!(rx.tx.safety.request_tx(Duration::from_secs(1),1)); rx.tx.safety.key_write_completed(); rx.tx.keyed=true; }
        a.unplug();
        assert!(until(||shared.lock().unwrap().reconnects==1,6.0));
        assert!(until(||shared.lock().unwrap().tx.safety.state==RadioState::LockedOut,3.0),"{:?}",shared.lock().unwrap().tx.safety.state);
        let rx=shared.lock().unwrap();
        assert_eq!(rx.tx.safety.last_fault,Some(Fault::Transport));
        assert!(!rx.tx.keyed && rx.tx.key_req.is_none());
        drop(rx);
        stop.store(true,Ordering::Relaxed); h.join().unwrap().unwrap();
        assert!(!b.log().commands.iter().any(|c|c.starts_with("TX")),"never re-keyed: {:?}",b.log().commands);
    }
    #[test] fn closing_the_app_stops_the_engine_and_commands_answer() {
        let shared=Mutex::new(Rx::new()); let stop=AtomicBool::new(false); let peer=no_peer();
        command_loop(io::Cursor::new("MONITOR 1\nSPECTRUM 50\nSPECTRUM 400\nCLOCK bad host!\n"),&shared,None,&peer,&stop);
        assert!(stopped(&stop),"EOF on stdin stops the engine");
        assert!(shared.lock().unwrap().monitor.is_some());
        let mut r=Resampler::new(7812,48000).unwrap();
        push_audio(&shared,&mut r,&[128u8;100]);
        assert_eq!(shared.lock().unwrap().monitor.as_ref().unwrap().len(),100);
        assert!(app_command("SPECTRUM 50",&shared,None,&peer).contains("\"ok\":false"));
        assert!(app_command("CLOCK bad host!",&shared,None,&peer).contains("bad server"));
        assert!(app_command("MONITOR 0",&shared,None,&peer).contains("off")); assert!(shared.lock().unwrap().monitor.is_none());
        assert!(app_command("CW auto",&shared,None,&peer).contains("finding the tone")); assert!(shared.lock().unwrap().cw.is_some());
        assert!(app_command("CW 700",&shared,None,&peer).contains("at 700 Hz"));
        assert!(app_command("CW 5000",&shared,None,&peer).contains("\"ok\":false"));
        assert!(app_command("CW 0",&shared,None,&peer).contains("off")); assert!(shared.lock().unwrap().cw.is_none());
        assert_eq!(cw_json(&CwDecoder::new(700.0),"CQ \"X\""),"TRUSDX_CW {\"text\":\"CQ \\\"X\\\"\",\"hz\":700,\"wpm\":20.0,\"locked\":false}");
        assert_eq!(base64(b""),""); assert_eq!(base64(b"f"),"Zg=="); assert_eq!(base64(b"fo"),"Zm8="); assert_eq!(base64(b"foobar"),"Zm9vYmFy");
        assert_eq!(base64(&[0xff,0xfe,0x80]),"//6A");
    }
    #[test] fn a_new_tci_client_takes_over_from_one_that_has_not_closed() {
        // WSJT-X's "Test CAT" (and its reconnects) open a new connection before the old one is gone, and give up
        // if no "start;" arrives within 2 s. One client at a time, served in order, made that fail every time.
        let shared=Arc::new(Mutex::new(Rx::with_tx(Some(TxPolicy::Segments(License::Extra)),Duration::from_secs(150))));
        let stop=Arc::new(AtomicBool::new(false));
        let listener=TcpListener::bind(("127.0.0.1",0)).unwrap(); listener.set_nonblocking(true).unwrap();
        let addr=listener.local_addr().unwrap();
        let server={ let (sh,st)=(shared.clone(),stop.clone()); thread::spawn(move||serve_tci(listener,14_074_000,&sh,&st)) };
        let connect=|| {
            let stream=TcpStream::connect(addr).unwrap(); stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let (mut ws,_)=tungstenite::client(format!("ws://{addr}"),stream).unwrap();
            let t=Instant::now(); let mut seen=Vec::new();
            loop { if let Message::Text(m)=ws.read().unwrap() { seen.push(m.to_string()); if m.as_str()=="ready;" { break; } } }
            (ws,seen,t.elapsed())
        };
        let (mut first,_,_)=connect();
        let (mut second,seen,took)=connect();
        assert!(took<Duration::from_secs(1),"second client waited {took:?}");
        assert!(seen.iter().any(|m|m=="start;") && seen.iter().any(|m|m=="tx_enable:0,true;"),"{seen:?}");
        // The first session has ended: its socket is closed rather than left open and silent.
        let t=Instant::now(); let mut closed=false;
        while t.elapsed()<Duration::from_secs(2) { match first.read() { Ok(Message::Close(_))|Err(_)=>{ closed=true; break; }, Ok(_)=>{} } }
        assert!(closed,"old session still open");
        assert_eq!(shared.lock().unwrap().tx.client,Some(2));
        second.send(Message::Text("vfo:0,0;".into())).unwrap();
        let mut answered=false;
        for _ in 0..20 { if let Ok(Message::Text(m))=second.read() { if m.as_str()=="vfo:0,0,14074000;" { answered=true; break; } } }
        assert!(answered,"new session answers commands");
        // Engine stopping: the client is told the radio is off, and nothing answers on the port afterwards.
        stop.store(true,Ordering::Relaxed);
        let mut told=false;
        for _ in 0..200 { match second.read() { Ok(Message::Text(m)) if m.as_str()=="stop;"=>{ told=true; break; }, Ok(_)=>{}, Err(_)=>break } }
        assert!(told,"client not told the engine stopped");
        server.join().unwrap();
        assert!(TcpStream::connect(addr).is_err(),"listener still open after stop");
    }
    #[test] fn app_tuning_reaches_the_radio_and_the_tci_client_but_never_while_keyed() {
        let mut st=Station::start(7_074_000,Some(License::Extra),Duration::from_secs(150));
        let ack=app_command("TUNE 14074000",&st.shared,None,&no_peer());
        assert!(ack.contains("\"ok\":true"),"{ack}");
        let mut seen=Vec::new();
        while let Some(t)=st.text(1.5) { let done=t=="vfo:0,0,14074000;"; seen.push(t); if done { break; } }
        assert!(seen.iter().any(|t|t=="vfo:0,0,14074000;"),"client told about the new dial: {seen:?}");
        assert_eq!(st.shared.lock().unwrap().radio_hz,Some(14_074_000));
        for bad in ["TUNE 99","TUNE x","TUNE 70000000"] { assert!(app_command(bad,&st.shared,None,&no_peer()).contains("\"ok\":false"),"{bad}"); }
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        let mut phase=0.0; let texts=st.transmit_for(0.4,1000.0,&mut phase);
        assert!(texts.iter().any(|t|t=="trx:0,true;"),"{texts:?}");
        let ack=app_command("TUNE 7074000",&st.shared,None,&no_peer());
        assert!(ack.contains("not while transmitting"),"{ack}");
        // HALT from the app un-keys; the client is told.
        assert!(app_command("HALT",&st.shared,None,&no_peer()).contains("un-keying"));
        let texts=st.transmit_for(0.6,1000.0,&mut phase);
        assert!(texts.iter().any(|t|t=="trx:0,false;"),"{texts:?}");
        assert!(!st.shared.lock().unwrap().tx.keyed);
        let (log,_)=st.finish();
        assert!(!log.keyed);
        assert_eq!(log.commands.iter().filter(|c|c.starts_with("FA00014074000")).count(),1);
        assert!(!log.commands.iter().any(|c|c.starts_with("FA00007074000")),"no retune while keyed: {:?}",log.commands);
    }
    #[test] fn wsjtx_udp_decodes_reach_the_app_and_replies_reach_wsjtx() {
        let engine=UdpSocket::bind("127.0.0.1:0").unwrap(); engine.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let fake=UdpSocket::bind("127.0.0.1:0").unwrap(); fake.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let peer=Arc::new(Mutex::new(None)); let stop=Arc::new(AtomicBool::new(false));
        let shared=Arc::new(Mutex::new(Rx::new()));
        assert!(app_command("WSJTX_HALT",&shared,Some(&engine),&peer).contains("not been heard"));
        assert!(app_command("WSJTX_MODE RTTY",&shared,Some(&engine),&peer).contains("unknown mode"));
        // A decode from "WSJT-X"
        let mut d=Vec::new();
        for v in [wsjtx::MAGIC,2,2,6] { d.extend(v.to_be_bytes()); } d.extend(b"WSJT-X"); d.push(1);
        for v in [70_935_000u32,(-10i32) as u32] { d.extend(v.to_be_bytes()); } d.extend(0.2f64.to_be_bytes()); d.extend(1706u32.to_be_bytes());
        for t in ["~","CQ WA9ABC EN50"] { d.extend((t.len() as u32).to_be_bytes()); d.extend(t.as_bytes()); } d.extend([0,0]);
        fake.send_to(&d,engine.local_addr().unwrap()).unwrap();
        let (es,ep,est,esh)=(engine.try_clone().unwrap(),peer.clone(),stop.clone(),shared.clone());
        let reader=thread::spawn(move||{ let mut out=Vec::new(); wsjtx_loop(&es,&ep,&esh,&est,&mut out); out });
        let t=Instant::now(); while peer.lock().unwrap().is_none() && t.elapsed()<Duration::from_secs(2) { thread::sleep(Duration::from_millis(10)); }
        let ack=app_command("WSJTX_REPLY 70935000\t-10\t0.2\t1706\t~\tCQ WA9ABC EN50\t0",&shared,Some(&engine),&peer);
        assert!(ack.contains("\"ok\":true"),"{ack}");
        let mut buf=[0u8;512]; let (n,_)=fake.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[8..12],&4u32.to_be_bytes()); assert!(buf[..n].windows(14).any(|w|w==b"CQ WA9ABC EN50"));
        assert!(app_command("WSJTX_FREETEXT 0\tCQ W5PL EM13",&shared,Some(&engine),&peer).contains("\"ok\":true"));
        let (n,_)=fake.recv_from(&mut buf).unwrap(); assert_eq!(&buf[8..12],&9u32.to_be_bytes()); assert_eq!(buf[n-1],0);
        assert!(app_command("WSJTX_MODE WSPR",&shared,Some(&engine),&peer).contains("\"ok\":true"));
        let (_,_)=fake.recv_from(&mut buf).unwrap(); assert_eq!(&buf[8..12],&15u32.to_be_bytes());
        assert!(app_command("WSJTX_FREETEXT 1\tTHIS MESSAGE IS FAR TOO LONG FOR ANY FT8 FREE TEXT",&shared,Some(&engine),&peer).contains("too long"));
        stop.store(true,Ordering::Relaxed);
        let out=String::from_utf8(reader.join().unwrap()).unwrap();
        assert!(out.starts_with("TRUSDX_DECODE {") && out.contains("\"message\":\"CQ WA9ABC EN50\""),"{out}");
    }
    // ---- Field-notes features (nG health checks, radio controls, Hamlib) ----
    fn meta()->StatusMeta { StatusMeta{listen:50001,simulate:true,kiwi:None,policy:None,max_tx:150,dial:14_074_000,wsjtx_port:None,wsjtx_seen:Arc::new(Mutex::new(None)),rigctld:None,kiss:None} }
    #[test] fn stalled_receive_stream_is_restarted_and_counted() {
        let st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        st.radio.stall();
        assert!(st.wait(|s|s.shared.lock().unwrap().rx_restarts>=1,9.0),"watchdog restarted the stream");
        let n=st.shared.lock().unwrap().samples;
        assert!(st.wait(|s|s.shared.lock().unwrap().samples>n+2000,2.0),"audio flows again");
        let c=st.log().commands; let k=c.iter().rposition(|x|x=="UA0").unwrap();
        assert_eq!(c.get(k+1).map(String::as_str),Some("UA2"));
        assert!(status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO).contains("\"rx_restarts\":1"));
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn a_radio_that_refuses_to_key_is_detected_and_released() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        st.radio.refuse_tx();
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        let mut phase=0.0; let texts=st.transmit_for(2.0,1500.0,&mut phase);
        assert!(texts.iter().any(|t|t=="trx:0,false;"),"engine un-keys on its own: {texts:?}");
        let rx=st.shared.lock().unwrap();
        assert!(rx.tx.radio_refused.as_deref().unwrap().contains("did not switch to transmit"));
        assert!(rx.tx.safety.last_fault.is_none(),"a refusal is not a safety trip");
        assert!(status_json(&rx,&meta(),Duration::ZERO).contains("\"radio_refused\":\"the radio did not"));
        drop(rx); let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn a_refusal_is_detected_without_dial_checks_and_with_small_reads() {
        let mut st=Station::start_with(14_200_000,Some(TxPolicy::AnyFrequency),Duration::from_secs(150));
        st.shared.lock().unwrap().firmware=Firmware::Ng;
        st.radio.limit_reads(16); st.radio.refuse_tx();
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        let mut phase=0.0; let texts=st.transmit_for(2.0,1500.0,&mut phase);
        assert!(texts.iter().any(|t|t=="trx:0,false;"),"{texts:?}");
        assert!(st.shared.lock().unwrap().tx.radio_refused.is_some());
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn a_normal_over_is_not_mistaken_for_a_refusal() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        let mut phase=0.0; let texts=st.transmit_for(2.0,1500.0,&mut phase);
        assert!(texts.is_empty(),"{texts:?}");
        assert!(st.shared.lock().unwrap().tx.radio_refused.is_none());
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn transmit_waits_for_the_firmware_check() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        st.shared.lock().unwrap().firmware=Firmware::Unknown;
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"));
        let (log,r)=st.finish(); r.unwrap();
        assert!(!log.commands.contains(&"TX0".into()));
    }
    #[test] fn firmware_check_sums_stretches_split_by_transmissions() {
        let shared=Mutex::new(Rx::new()); let mut r=Resampler::new(7812,48000).unwrap();
        // One 35 s stretch already closed by a transmission, and the current 35 s stretch, both at the nG rate.
        // Neither alone reaches a minute; together they do.
        {
            let mut rx=shared.lock().unwrap(); let now=Instant::now();
            rx.rate_start=Some(now-Duration::from_secs(35)); rx.rate_samples=(35.0*7812.5) as u64; rx.last=Some(now);
        }
        push_audio(&shared,&mut r,&[128;8]);
        assert_eq!(shared.lock().unwrap().firmware,Firmware::Unknown,"35 s is not enough");
        { let mut rx=shared.lock().unwrap(); rx.fw_samples=(35.0*7812.5) as u64; rx.fw_secs=35.0; }
        push_audio(&shared,&mut r,&[128;8]);
        assert_eq!(shared.lock().unwrap().firmware,Firmware::Ng,"35 s + 35 s at 7812.5 Hz is nG");
        // A gap closes the current stretch into the sum.
        let mut rx=shared.lock().unwrap(); rx.last=Some(Instant::now()-Duration::from_secs(2)); let before=rx.fw_secs; drop(rx);
        push_audio(&shared,&mut r,&[128;8]);
        assert!(shared.lock().unwrap().fw_secs>before+30.0);
    }
    #[test] fn a_tune_just_before_keying_is_checked_at_the_new_dial() {
        // H1: rigctl/TCI tunes to phone (14.300) and WSJT-X keys in the same moment. The licence check must
        // use the dial after the tune, never the answer to an older question.
        // Small reads make the old dial's reply arrive after the key question, as on real USB (the audit's repro).
        for run in 0..20 {
            let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
            st.radio.limit_reads(16);
            st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
            { let mut rx=st.shared.lock().unwrap(); rx.tune=Some(14_300_000); rx.tune_target=Some(14_300_000); rx.radio_hz=None; }
            let mut got=None; for _ in 0..30 { if let Some(t)=st.text(0.1) { if t.starts_with("trx:") { got=Some(t); break; } } }
            assert_eq!(got.as_deref(),Some("trx:0,false;"),"run {run}");
            let (log,r)=st.finish(); r.unwrap();
            assert_eq!(log.hz,14_300_000); assert!(!log.commands.contains(&"TX0".into()),"run {run}: keyed in the phone segment");
        }
    }
    #[test] fn a_cancelled_request_never_leaves_a_stale_dial_for_the_next_over() {
        // N1, step by step through the worker's decision: request (dial asked), cancel, an old answer arrives,
        // the knob moves, request again. The second request must ask the radio afresh, not key on the old answer.
        let shared=Mutex::new(Rx::with_tx(Some(TxPolicy::Segments(License::Extra)),Duration::from_secs(150)));
        let mut pacer=None; let t=Duration::from_secs(1);
        { let mut rx=shared.lock().unwrap(); rx.radio_hz=Some(14_074_000); rx.firmware=Firmware::Ng; rx.tx.safety.connected(); rx.tx.safety.received_audio(); rx.tx.key_req=Some(true); }
        let (w,e)=transmit_step(&shared,&mut pacer,t); assert_eq!(w,b";MD;FA;"); assert!(e.is_none());
        shared.lock().unwrap().tx.key_req=None;                                   // HALT
        let (w,_)=transmit_step(&shared,&mut pacer,t); assert!(w.is_empty());
        assert!(shared.lock().unwrap().tx.dial_asked.is_none(),"cancel forgets the question");
        { let mut rx=shared.lock().unwrap(); rx.dial_at=Some(Instant::now()); rx.fa_pending=0; rx.tx.key_req=Some(true); }  // old answer, then a new request
        let (w,e)=transmit_step(&shared,&mut pacer,t);
        assert_eq!(w,b";MD;FA;","asks again"); assert!(e.is_none() && pacer.is_none(),"did not key on the old answer");
    }
    #[test] fn classic_firmware_never_keys() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        st.shared.lock().unwrap().firmware=Firmware::Classic;
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"));
        let (log,r)=st.finish(); r.unwrap();
        assert!(!log.commands.contains(&"TX0".into()));
    }
    #[test] fn high_tx_offset_is_reported_after_the_over() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        let mut phase=0.0; st.transmit_for(1.0,2300.0,&mut phase);
        st.ws().send(Message::Text("trx:0,false;".into())).unwrap();
        assert!(st.wait(|s|!s.shared.lock().unwrap().tx.keyed,2.0));
        let line=status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO);
        assert!(line.contains("roll-off") && line.contains("\"tx_pitch_max_hz\":23"),"{line}");
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn packet_frame_goes_out_through_the_radio_and_decodes_back() {
        let st=Station::start(14_105_000,Some(License::Extra),Duration::from_secs(150));
        assert!(st.wait(|s|s.shared.lock().unwrap().radio_mode==Some(2),3.0),"radio in USB");
        let frame:Vec<u8>=(0..120u32).map(|i|(i*29+7) as u8).collect();
        { let mut rx=st.shared.lock().unwrap(); rx.packet=Some(packet::Demod::new()); rx.kiss_tx.push_back(frame.clone()); }
        let (sh,stp)=(st.shared.clone(),st.stop.clone());
        let txer=thread::spawn(move||packet_transmitter(sh,stp));
        assert!(st.wait(|s|s.shared.lock().unwrap().packet_tx==1,20.0),"burst sent");
        assert!(st.wait(|s|{ let rx=s.shared.lock().unwrap(); !rx.tx.keyed && !rx.tx.data_req },3.0),"un-keyed afterwards");
        let sent=st.radio.log().transmissions.last().cloned().unwrap();
        // What the radio transmitted (8-bit audio at the nG transmit rate), heard back at the receive rate.
        let step=tx::NG_TX_HZ/packet::RX_RATE; let mut heard=vec![128u8;3000]; let mut t=0.0;
        while (t as usize)+1<sent.len() { let i=t as usize; let f=t-i as f64; heard.push((f64::from(sent[i])*(1.0-f)+f64::from(sent[i+1])*f).round() as u8); t+=step; }
        heard.extend([128u8;3000]);
        assert_eq!(packet::Demod::new().push(&heard),vec![frame]);
        st.stop.store(true,Ordering::Relaxed); txer.join().unwrap();
    }
    #[test] fn kiss_tcp_server_passes_frames_both_ways() {
        let shared=Arc::new(Mutex::new(Rx::with_tx(None,Duration::from_secs(150))));
        let stop=Arc::new(AtomicBool::new(false));
        let l=TcpListener::bind(("127.0.0.1",0)).unwrap(); let port=l.local_addr().unwrap().port(); l.set_nonblocking(true).unwrap();
        let (sh,st)=(shared.clone(),stop.clone()); let h=thread::spawn(move||serve_kiss(l,sh,st));
        let mut c=TcpStream::connect(("127.0.0.1",port)).unwrap(); c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let data=vec![0x42,packet::FEND,0x43];
        c.write_all(&packet::kiss_encode(&data)).unwrap();
        c.write_all(&[packet::FEND,0x01,25,packet::FEND]).unwrap();
        let t=Instant::now(); while t.elapsed()<Duration::from_secs(3) && (shared.lock().unwrap().kiss_tx.is_empty() || shared.lock().unwrap().kiss.txdelay!=25) { thread::sleep(Duration::from_millis(10)); }
        { let rx=shared.lock().unwrap(); assert_eq!(rx.kiss_tx.front(),Some(&data)); assert_eq!(rx.kiss.txdelay,25); assert_eq!(rx.kiss_clients,1); }
        shared.lock().unwrap().kiss_out.push(vec![7,packet::FEND,8]);
        let mut got=[0u8;16]; let n=c.read(&mut got).unwrap();
        assert_eq!(&got[..n],&packet::kiss_encode(&[7,packet::FEND,8])[..]);
        stop.store(true,Ordering::Relaxed); h.join().unwrap();
    }
    #[test] fn packet_is_not_sent_without_transmit() {
        let shared=Arc::new(Mutex::new(Rx::with_tx(None,Duration::from_secs(150))));
        let stop=Arc::new(AtomicBool::new(false));
        { let mut rx=shared.lock().unwrap(); rx.connected=true; rx.kiss_tx.push_back(vec![1;20]); }
        let (sh,st)=(shared.clone(),stop.clone());
        let h=thread::spawn(move||packet_transmitter(sh,st));
        let t=Instant::now(); while t.elapsed()<Duration::from_secs(1) && shared.lock().unwrap().packet_dropped==0 { thread::sleep(Duration::from_millis(10)); }
        let rx=shared.lock().unwrap(); assert_eq!((rx.packet_dropped,rx.packet_tx,rx.tx.key_req),(1,0,None)); drop(rx);
        stop.store(true,Ordering::Relaxed); h.join().unwrap();
    }
    #[test] fn kiwi_switch_command_and_hamlib_between_sessions() {
        let shared=Mutex::new(Rx::with_tx(None,Duration::from_secs(150)));
        let peer=Mutex::new(None);
        assert!(app_command("KIWI sdr.example.org:8074",&shared,None,&peer).contains("\"ok\":false"),"only for a Kiwi source");
        assert!(app_command("WF 6 14175000",&shared,None,&peer).contains("\"ok\":false"),"waterfall only for a Kiwi");
        { let mut rx=shared.lock().unwrap(); rx.no_fw_check=true; rx.kiwi_ident="KB0NDD".into(); rx.kiwi_error=Some("the KiwiSDR closed the connection".into()); rx.kiwi_ended=true; }
        let status=||status_json(&shared.lock().unwrap(),&StatusMeta{kiwi:Some("a:1".into()),..meta()},Duration::ZERO);
        assert!(status().contains("\"kiwi\":\"a:1\""),"still a receiver, never offered as a transmitter");
        assert!(status().contains("\"kiwi_error\":\"the KiwiSDR closed the connection\",\"kiwi_ended\":true"));
        assert!(app_command("KIWI sdr.example.org:8074",&shared,None,&peer).contains("\"ok\":true"));
        assert!(status().contains("\"kiwi_error\":null,\"kiwi_ended\":false"),"the last one's trouble is not the next one's");
        // The wide waterfall: asked for, re-aimed without a new request, and closed.
        assert!(app_command("WF 6 14175000",&shared,None,&peer).is_empty());
        { let rx=shared.lock().unwrap(); let wf=rx.kiwi_wf.lock().unwrap(); assert_eq!((wf.want,wf.generation),(Some((6,14175.0)),1)); }
        app_command("WF 8 14074000",&shared,None,&peer);
        { let rx=shared.lock().unwrap(); let wf=rx.kiwi_wf.lock().unwrap(); assert_eq!((wf.want,wf.generation),(Some((8,14074.0)),1)); }
        assert!(app_command("WF off",&shared,None,&peer).contains("\"ok\":true"));
        assert!(app_command("WF 15 1",&shared,None,&peer).contains("\"ok\":false"));
        let next=shared.lock().unwrap().kiwi_next.clone().unwrap();
        assert_eq!((next.label(),next.ident),("sdr.example.org:8074".to_string(),"KB0NDD".to_string()));
        // Not connected (switching): Hamlib tuning is remembered for the next Kiwi, and read back.
        let mut rig=HamlibRig(&shared,"USB");
        assert_eq!(rigctl::Rig::tune(&mut rig,7_078_000),Ok(()));
        assert_eq!(rigctl::Rig::freq(&rig),Some(7_078_000));
    }
    #[test] fn tuner_modes_lock_transmit_until_usb_is_confirmed() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        let peer=Mutex::new(None);
        assert!(st.wait(|s|s.shared.lock().unwrap().radio_mode==Some(2),2.0),"startup reads the mode");
        // Away from USB only from the Tuner tab.
        assert!(app_command("MODE am",&st.shared,None,&peer).contains("only from the Tuner"));
        assert!(app_command("TUNER on",&st.shared,None,&peer).contains("\"ok\":true"));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"),"the Tuner locks transmit");
        assert!(st.radio.log().transmissions.is_empty());
        // TCI clients cannot move the dial under the Tuner.
        st.ws().send(Message::Text("vfo:0,0,7074000;".into())).unwrap();
        assert!(app_command("MODE am",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(st.wait(|s|s.log().mode==5 && s.shared.lock().unwrap().radio_mode==Some(5),2.0),"AM set and read back");
        st.radio.front_panel_mode(3);                                // the operator picks CW on the radio
        st.shared.lock().unwrap().firmware=Firmware::Ng;             // polling starts once the firmware is confirmed
        assert!(st.wait(|s|s.shared.lock().unwrap().radio_mode==Some(3),4.0),"the Tuner polls the mode");
        assert_eq!(st.radio.log().hz,14_074_000,"a TCI tune was ignored while the Tuner had the radio");
        assert!(status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO).contains("\"radio_mode\":\"CW\",\"mode_unconfirmed\":false,\"tuner\":true"));
        // Leaving: USB again, and transmit works once the radio confirms it.
        assert!(app_command("TUNER off",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(st.wait(|s|{ let rx=s.shared.lock().unwrap(); rx.radio_mode==Some(2) && !rx.mode_unconfirmed },2.0));
        assert_eq!(st.radio.log().mode,2);
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        st.ws().send(Message::Text("trx:0,false;".into())).unwrap();
        assert!(st.wait(|s|!s.shared.lock().unwrap().tx.keyed,2.0));
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn front_panel_mode_change_is_caught_before_keying() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        assert!(st.wait(|s|s.shared.lock().unwrap().radio_mode==Some(2),2.0));
        st.radio.front_panel_mode(5);                               // the engine still believes USB
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"));
        assert!(st.radio.log().transmissions.is_empty(),"never keyed in AM");
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn stopping_after_the_tuner_sets_usb_again() {
        let st=Station::start(7_074_000,None,Duration::from_secs(150));
        let peer=Mutex::new(None);
        assert!(app_command("TUNER on",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(app_command("MODE lsb",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(st.wait(|s|s.log().mode==1,2.0));
        let radio=st.radio.clone();
        let (_,r)=st.finish(); r.unwrap();
        assert_eq!(radio.log().mode,2,"engine stop restores USB: {:?}",radio.log().commands);
    }
    #[test] fn a_front_panel_lsb_is_set_to_usb_on_connect() {
        // Seen on the radio: after the band was changed on the front panel to 80 m (LSB), BierWave tuned back to
        // 20 m by frequency only, and the radio stayed in LSB.
        let radio=SimRadio::new(14_074_000); radio.front_panel_mode(1);
        let shared=Arc::new(Mutex::new(Rx::with_tx(None,Duration::from_secs(150))));
        let stop=Arc::new(AtomicBool::new(false));
        let (sh,sp,mut port)=(shared.clone(),stop.clone(),radio.clone());
        let cfg=WorkerCfg{rate:7812,framing:Framing::Strict,capture:None,engine_start:Instant::now()};
        let worker=thread::spawn(move||radio_loop(&mut port,cfg,&sh,&sp));
        let t=Instant::now();
        while t.elapsed()<Duration::from_secs(3) && !(radio.log().mode==2 && shared.lock().unwrap().radio_mode==Some(2)) { thread::sleep(Duration::from_millis(20)); }
        assert_eq!((radio.log().mode,shared.lock().unwrap().radio_mode),(2,Some(2)),"{:?}",radio.log().commands);
        stop.store(true,Ordering::SeqCst); worker.join().unwrap().unwrap();
    }
    /// 20 ms of a 1 kHz tone at 48 kHz as a VOICE line.
    fn voice_line(n:u32)->String {
        let mut b=Vec::new();
        for i in 0..960u32 { let t=(n*960+i) as f32/48000.0; b.extend((0.3*(2.0*std::f32::consts::PI*1000.0*t).sin()).to_le_bytes()); }
        format!("VOICE {}",base64(&b))
    }
    #[test] fn base64_round_trip() {
        for len in 0..40 { let d:Vec<u8>=(0..len).map(|i|(i*37+5) as u8).collect(); assert_eq!(base64_decode(&base64(&d)),Some(d)); }
        assert_eq!(base64_decode("A!"),None);
    }
    #[test] fn push_to_talk_from_the_tuner_on_a_phone_frequency() {
        let st=Station::start(14_200_000,Some(License::Extra),Duration::from_secs(150));
        let peer=Mutex::new(None);
        assert!(st.wait(|s|s.shared.lock().unwrap().radio_mode==Some(2),2.0));
        assert!(app_command("PHONE on",&st.shared,None,&peer).contains("only from the Tuner"));
        assert!(app_command("PTT on",&st.shared,None,&peer).contains("not armed"));
        assert!(app_command("TUNER on",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(app_command("PHONE on",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(app_command("PTT on",&st.shared,None,&peer).contains("\"ok\":true"));
        // The app streams the microphone every 20 ms.
        let t=Instant::now(); let mut n=0;
        while t.elapsed()<Duration::from_millis(1500) {
            assert_eq!(app_command(&voice_line(n),&st.shared,None,&peer),"","VOICE is not acknowledged");
            n+=1; thread::sleep(Duration::from_millis(20));
        }
        assert!(st.shared.lock().unwrap().tx.keyed,"keyed on 14.200 USB as Extra");
        assert!(status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO).contains("\"phone\":true,\"phone_keyed\":true,\"phone_block\":null"));
        assert!(app_command("PTT off",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(st.wait(|s|!s.shared.lock().unwrap().tx.keyed,2.0));
        let status=status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO);
        assert!(!status.contains("WSJT-X"),"voice overs get microphone advice, not WSJT-X advice: {status}");
        let log=st.radio.log();
        assert_eq!(log.transmissions.len(),1);
        assert!(log.transmissions[0].len()>4000,"about a second of voice reached the radio: {} bytes",log.transmissions[0].len());
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn push_to_talk_stops_when_the_microphone_stops() {
        let st=Station::start(14_200_000,Some(License::Extra),Duration::from_secs(150));
        let peer=Mutex::new(None);
        assert!(st.wait(|s|s.shared.lock().unwrap().radio_mode==Some(2),2.0));
        app_command("TUNER on",&st.shared,None,&peer); app_command("PHONE on",&st.shared,None,&peer);
        app_command("PTT on",&st.shared,None,&peer);
        for n in 0..25 { app_command(&voice_line(n),&st.shared,None,&peer); thread::sleep(Duration::from_millis(20)); }
        assert!(st.shared.lock().unwrap().tx.keyed);
        // No more VOICE lines and no PTT off (the app hung): un-keyed within the stall limit plus the tail.
        assert!(st.wait(|s|!s.shared.lock().unwrap().tx.keyed,1.5),"a silent microphone un-keys");
        assert!(!st.shared.lock().unwrap().tx.phone_req);
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn push_to_talk_refused_outside_phone_privileges() {
        let st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        let peer=Mutex::new(None);
        assert!(st.wait(|s|s.shared.lock().unwrap().radio_mode==Some(2),2.0));
        app_command("TUNER on",&st.shared,None,&peer); app_command("PHONE on",&st.shared,None,&peer);
        app_command("PTT on",&st.shared,None,&peer);
        for n in 0..20 { app_command(&voice_line(n),&st.shared,None,&peer); thread::sleep(Duration::from_millis(20)); }
        // Refused (the TCI session takes the message): the request is dropped and the status says why.
        assert!(st.wait(|s|{ let rx=s.shared.lock().unwrap(); !rx.tx.phone_req && rx.tx.key_req.is_none() },1.0));
        assert!(status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO).contains("is not inside a phone segment authorised for Extra"));
        assert!(st.radio.log().transmissions.is_empty(),"never keyed in the FT8 data segment");
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn tci_cannot_ride_or_end_a_push_to_talk_over() {
        let mut st=Station::start(14_200_000,Some(License::Extra),Duration::from_secs(150));
        let peer=Mutex::new(None);
        assert!(st.wait(|s|s.shared.lock().unwrap().radio_mode==Some(2),2.0));
        app_command("TUNER on",&st.shared,None,&peer); app_command("PHONE on",&st.shared,None,&peer);
        app_command("PTT on",&st.shared,None,&peer);
        let mut n=0;
        while !st.shared.lock().unwrap().tx.keyed && n<60 { app_command(&voice_line(n),&st.shared,None,&peer); n+=1; thread::sleep(Duration::from_millis(20)); }
        assert!(st.shared.lock().unwrap().tx.keyed);
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        for _ in 0..10 { app_command(&voice_line(n),&st.shared,None,&peer); n+=1; thread::sleep(Duration::from_millis(20)); }
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,false;"),"WSJT-X is never told it is transmitting");
        st.ws().send(Message::Text("trx:0,false;".into())).unwrap();
        for _ in 0..15 { app_command(&voice_line(n),&st.shared,None,&peer); n+=1; thread::sleep(Duration::from_millis(20)); }
        assert!(st.shared.lock().unwrap().tx.keyed,"a TCI un-key does not end the voice over");
        app_command("TUNER off",&st.shared,None,&peer);
        assert!(st.wait(|s|!s.shared.lock().unwrap().tx.keyed,2.0),"leaving the Tuner ends it");
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn rearm_after_a_time_limit_trip_without_restarting() {
        let mut st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(1));
        let peer=Mutex::new(None);
        assert!(app_command("REARM",&st.shared,None,&peer).contains("not locked out"));
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        assert_eq!(st.text(1.0).as_deref(),Some("trx:0,true;"));
        let mut phase=0.0; st.transmit_for(1.6,1500.0,&mut phase);
        assert!(st.wait(|s|{ let rx=s.shared.lock().unwrap(); !rx.tx.keyed && rx.tx.safety.state==RadioState::LockedOut },3.0),"the 1 s limit trips");
        assert!(status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO).contains("\"tx_fault\":\"Timeout\""));
        assert!(app_command("REARM",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO).contains("\"tx_fault\":null"));
        assert_eq!(st.shared.lock().unwrap().tx.safety.state,RadioState::Receiving);
        st.ws().send(Message::Text("trx:0,true;".into())).unwrap();
        let mut got=None; for _ in 0..5 { got=st.text(1.0); if got.as_deref()==Some("trx:0,true;") { break; } }
        assert_eq!(got.as_deref(),Some("trx:0,true;"),"keys again after re-arming");
        st.ws().send(Message::Text("trx:0,false;".into())).unwrap();
        assert!(st.wait(|s|!s.shared.lock().unwrap().tx.keyed,2.0));
        assert_eq!(st.radio.log().transmissions.len(),2);
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn rearm_needs_live_receive_audio() {
        let mut rx=Rx::with_tx(Some(TxPolicy::Segments(License::Extra)),Duration::from_secs(150));
        rx.tx.safety.connected(); rx.tx.safety.received_audio(); rx.tx.safety.fault(Fault::Transport);
        let shared=Mutex::new(rx); let peer=Mutex::new(None);
        assert!(app_command("REARM",&shared,None,&peer).contains("not streaming receive audio"));
        shared.lock().unwrap().last=Some(Instant::now());
        assert!(app_command("REARM",&shared,None,&peer).contains("\"ok\":true"));
    }
    /// Run the worker on a simulated radio with the given policy, trusted serial and port serial; return once
    /// the worker has connected.
    fn trusted_worker(policy:Option<TxPolicy>,trust:Option<&str>,serial:Option<&str>)->(Arc<Mutex<Rx>>,Arc<AtomicBool>,thread::JoinHandle<Result<()>>) {
        let radio=SimRadio::new(14_200_000);
        let shared=Arc::new(Mutex::new(Rx::with_tx(policy,Duration::from_secs(150))));
        { let mut rx=shared.lock().unwrap(); rx.trust_ng=trust.map(String::from); rx.port_serial=serial.map(String::from); }
        let stop=Arc::new(AtomicBool::new(false));
        let (sh,sp,mut port)=(shared.clone(),stop.clone(),radio.clone());
        let cfg=WorkerCfg{rate:7812,framing:Framing::Strict,capture:None,engine_start:Instant::now()};
        let worker=thread::spawn(move||radio_loop(&mut port,cfg,&sh,&sp));
        let t=Instant::now(); while t.elapsed()<Duration::from_secs(2) && !shared.lock().unwrap().connected { thread::sleep(Duration::from_millis(5)); }
        thread::sleep(Duration::from_millis(50));
        (shared,stop,worker)
    }
    #[test] fn emergency_fast_start_trusts_only_the_same_radio_in_any_frequency_mode() {
        let any=Some(TxPolicy::AnyFrequency);
        for (policy,trust,serial,expect) in [
            (any,Some("A1B2"),Some("A1B2"),true),                                       // same radio: trusted at once
            (any,Some("A1B2"),Some("ZZZZ"),false),                                      // another radio: full check
            (any,Some("A1B2"),None,false),                                              // no serial: full check
            (Some(TxPolicy::Segments(License::Extra)),Some("A1B2"),Some("A1B2"),false), // licence mode: never
        ] {
            let (shared,stop,worker)=trusted_worker(policy,trust,serial);
            { let rx=shared.lock().unwrap(); assert_eq!((rx.firmware==Firmware::Ng,rx.fw_trusted),(expect,expect),"{policy:?} {trust:?} {serial:?}"); }
            stop.store(true,Ordering::SeqCst); worker.join().unwrap().unwrap();
        }
    }
    #[test] fn args_for_fast_start() {
        fn args(a:&[&str])->std::vec::IntoIter<String> { a.iter().map(|s|s.to_string()).collect::<Vec<_>>().into_iter() }
        assert!(parse(args(&["--simulate","--dial-hz","7038600","--tx","--license","extra","--trust-ng","A1"])).is_err(),"only with any frequency");
        assert!(parse(args(&["--simulate","--dial-hz","7038600","--tx","--allow-any-frequency","--trust-ng"])).is_err());
        assert_eq!(parse(args(&["--simulate","--dial-hz","7038600","--tx","--allow-any-frequency","--trust-ng","A1"])).unwrap().trust_ng.as_deref(),Some("A1"));
    }
    #[test] fn md_replies_parse_strictly() {
        assert_eq!(md_mode(b"MD2;"),Some(2)); assert_eq!(md_mode(b"MD5;"),Some(5));
        for bad in [&b"MD0;"[..],b"MD6;",b"MD;",b"MD22;",b"FA00014074000;"] { assert_eq!(md_mode(bad),None); }
        assert_eq!((mode_code("USB"),mode_code("am"),mode_code("rtty")),(Some(2),Some(5),None));
    }
    #[test] fn agc_and_volume_reach_the_radio() {
        let st=Station::start(14_074_000,None,Duration::from_secs(150));
        let peer=Mutex::new(None);
        assert!(app_command("AGC digi",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(app_command("VOLUME 15",&st.shared,None,&peer).contains("\"ok\":true"));
        assert!(app_command("VOLUME 32",&st.shared,None,&peer).contains("\"ok\":false"));
        assert!(app_command("AGC loud",&st.shared,None,&peer).contains("\"ok\":false"));
        assert!(st.wait(|s|{ let c=s.log().commands; c.contains(&"GT2".into()) && c.contains(&"AG015".into()) },2.0),"{:?}",st.log().commands);
        let line=status_json(&st.shared.lock().unwrap(),&meta(),Duration::ZERO);
        assert!(line.contains("\"volume\":15") && line.contains("\"agc\":2"),"{line}");
        let (_,r)=st.finish(); r.unwrap();
    }
    #[test] fn hamlib_clients_read_and_set_the_dial_but_cannot_key() {
        let st=Station::start(14_074_000,Some(License::Extra),Duration::from_secs(150));
        let l=TcpListener::bind(("127.0.0.1",0)).unwrap(); l.set_nonblocking(true).unwrap(); let addr=l.local_addr().unwrap();
        let (sh,sp)=(st.shared.clone(),st.stop.clone()); let srv=thread::spawn(move||serve_rigctl(l,sh,sp));
        let mut c=TcpStream::connect(addr).unwrap(); c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut ask=|q:&str,lines:usize|->String { c.write_all(q.as_bytes()).unwrap(); let mut out=String::new(); let mut b=[0u8;1];
            while out.matches('\n').count()<lines { if c.read(&mut b).unwrap()==0 { break; } out.push(b[0] as char); } out };
        assert_eq!(ask("f\n",1),"14074000\n");
        assert_eq!(ask("F 7074000\n",1),"RPRT 0\n");
        assert_eq!(ask("f\n",1),"7074000\n");   // the target, until the radio confirms
        assert!(st.wait(|s|s.log().hz==7_074_000 && s.shared.lock().unwrap().radio_hz==Some(7_074_000),2.0));
        assert_eq!(ask("T 1\n",1),"RPRT -11\n");

        assert_eq!(ask("t\n",1),"0\n");
        assert!(st.shared.lock().unwrap().rigctl_clients==1);
        drop(c);
        assert!(st.wait(|s|s.shared.lock().unwrap().rigctl_clients==0,2.0));
        // An over-long line closes the connection; so does any line in HTTP header form.
        for bad in [format!("GET /{} HTTP/1.1\n","a".repeat(300)),"Content-Type: text/plain\n".to_string()] {
            let mut c2=TcpStream::connect(addr).unwrap(); c2.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            c2.write_all(bad.as_bytes()).unwrap(); c2.write_all(b"F 3500000\n").unwrap();
            let mut sink=Vec::new(); let _=c2.read_to_end(&mut sink);
            assert!(!String::from_utf8_lossy(&sink).contains("RPRT 0"),"{bad}");
        }
        // A web page posting to the port is cut off before its body can retune the radio.
        let mut web=TcpStream::connect(addr).unwrap(); web.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        web.write_all(b"POST / HTTP/1.1\r\nHost: 127.0.0.1:4532\r\n\r\n\nF 3500000\n").unwrap();
        let mut sink=Vec::new(); let _=web.read_to_end(&mut sink);
        assert!(!String::from_utf8_lossy(&sink).contains("RPRT 0"));
        thread::sleep(Duration::from_millis(200));
        assert_ne!(st.log().hz,3_500_000,"a web page retuned the radio");
        let (log,r)=st.finish(); r.unwrap(); srv.join().unwrap();
        assert!(!log.commands.contains(&"TX0".into()));
    }
    #[test] fn decodes_feed_the_drift_estimate() {
        let mut rx=Rx::new();
        for slot in 0..6 { for (i,call) in ["K1AA","K2BB","K3CC"].iter().enumerate() {
            rx.drift.decode(f64::from(slot)*15.0,500.0+100.0*i as f64-f64::from(slot)*0.75,&format!("CQ {call} FN42")); } }
        let line=status_json(&rx,&meta(),Duration::ZERO);
        assert!(line.contains("\"drift_hz_min\":-3.00"),"{line}");
    }


    // -----------------------------------------------------------------------------------------------------------
    // CW Messenger (simulated radio only)
    fn cmd(st:&Station,line:&str)->String { app_command(line,&st.shared,None,&Mutex::new(None)) }
    fn cw_state(st:&Station)->String { let rx=st.shared.lock().unwrap(); rx.tx.cw.state.name().to_string() }
    fn cw_over(st:&Station)->bool { !st.shared.lock().unwrap().tx.cw.active() }
    /// What a listener copies from transmit audio the simulated radio received.
    fn copied(audio:&[u8])->(String,f64) {
        use bierwave_engine::{cwrx::{Config,Receiver},cwdec::Item,cwsim};
        let x:Vec<f64>=audio.iter().map(|&b|(f64::from(b)-128.0)/127.0).collect();
        let mut y:Vec<u8>=cwsim::resample(&x,NG_TX_HZ).into_iter().map(cwsim::to_byte).collect(); y.extend(vec![128;4000]);
        let mut r=Receiver::new(Config::default()); r.push(&y); r.flush();
        let t=r.take().iter().map(|e|match &e.item { Item::Space=>" ".into(), Item::Char(c)=>c.text.unwrap_or("?").to_string() }).collect::<String>();
        (t.split_whitespace().collect::<Vec<_>>().join(" "),r.selected().map_or(0.0,|v|v.hz))
    }
    #[test] fn cw_over_is_checked_sent_exactly_and_returns_to_receive() {
        let st=Station::start(7_030_000,Some(License::General),Duration::from_secs(60));
        assert!(cmd(&st,"CWX send wpm=30\tCQ").contains("not enabled"),"off until the operator enables it");
        assert!(cmd(&st,"CWX arm on").contains("\"ok\":true"));
        thread::sleep(Duration::from_millis(200)); assert!(st.log().transmissions.is_empty(),"enabling sends nothing");
        assert!(cmd(&st,"CWX send wpm=30 tone=650 level=0.7\tcq de n0xyz <ar>").contains("\"ok\":true"));
        assert!(st.wait(|s|cw_state(s)=="sending",1.0)); assert!(cmd(&st,"CWX send wpm=30\tK").contains("\"ok\":false"),"one over at a time");
        assert!(st.wait(cw_over,15.0)); assert_eq!(cw_state(&st),"done");
        let (log,r)=st.finish(); assert!(r.is_ok());
        assert_eq!(log.transmissions.len(),1); let (text,hz)=copied(&log.transmissions[0]);
        assert!(text=="CQ DE N0XYZ <AR>" || text=="CQ DE N0XYZ +","{text}"); assert!((hz-650.0).abs()<2.0,"{hz}");
        assert!(log.starved_s<0.001 && !log.keyed && log.max_lead_s<0.09,"{} {}",log.starved_s,log.max_lead_s);
        assert!(!log.transmissions[0].contains(&b';') && !log.transmissions[0].iter().any(|b|*b>=250 || *b<=5),"no delimiter, no clipping");
    }
    #[test] fn cw_turned_off_before_keying_never_keys() {
        let st=Station::start(7_030_000,Some(License::Extra),Duration::from_secs(60));
        for how in ["CWX arm off","TUNER on","CWX abort","HALT"] {
            cmd(&st,"CWX arm on");
            // The worker first asks the radio for its dial and mode, so this lands while the request is waiting.
            assert!(cmd(&st,"CWX send wpm=20\tCQ").contains("\"ok\":true")); cmd(&st,how); if how=="TUNER on" { cmd(&st,"CWX arm off"); }
            assert!(st.wait(cw_over,1.0),"{how}"); thread::sleep(Duration::from_millis(300));
            assert!(st.log().transmissions.is_empty() && !st.log().keyed && !st.log().commands.iter().any(|c|c.starts_with("TX")),"{how}");
            cmd(&st,"TUNER off");
        }
        st.finish().1.unwrap();
    }
    #[test] fn cw_abort_and_halt_stop_within_a_moment() {
        for how in ["CWX abort","HALT"] {
            let st=Station::start(14_060_000,Some(License::Extra),Duration::from_secs(60));
            cmd(&st,"CWX arm on"); cmd(&st,"CWX send wpm=15\tCQ CQ CQ CQ CQ"); assert!(st.wait(|s|s.log().keyed,2.0));
            thread::sleep(Duration::from_millis(700)); let t=Instant::now(); cmd(&st,how);
            assert!(st.wait(|s|!s.log().keyed,1.0)); assert!(t.elapsed()<Duration::from_millis(250),"{how}: {:?}",t.elapsed());
            assert!(st.wait(cw_over,2.0)); assert_eq!(cw_state(&st),"aborted");
            thread::sleep(Duration::from_millis(400)); assert_eq!(st.log().transmissions.len(),1,"not repeated"); st.finish().1.unwrap();
        }
    }
    #[test] fn cw_is_refused_where_it_may_not_go() {
        // Outside the licence's segments, including a knob turned since; in another mode; too long for the limit.
        let st=Station::start(7_010_000,Some(License::General),Duration::from_secs(20)); cmd(&st,"CWX arm on");
        cmd(&st,"CWX send wpm=20\tCQ"); assert!(st.wait(|s|cw_state(s)=="refused",2.0));
        assert!(cmd(&st,&format!("CWX send wpm=10\t{}","CQ ".repeat(20))).contains("limit"));
        cmd(&st,"TUNE 7030000"); assert!(st.wait(|s|s.shared.lock().unwrap().radio_hz==Some(7_030_000),2.0));
        st.radio.front_panel_tune(7_160_000); cmd(&st,"CWX send wpm=20\tCQ"); assert!(st.wait(|s|cw_state(s)=="refused",2.0));
        st.radio.front_panel_tune(7_030_000); st.radio.front_panel_mode(3); cmd(&st,"CWX send wpm=20\tCQ"); assert!(st.wait(|s|cw_state(s)=="refused",2.0));
        assert!(st.log().transmissions.is_empty()); st.finish().1.unwrap();
        // CW may be sent where data may not (phone part of 20 m), and a receive-only engine can't be enabled at all.
        let st=Station::start(14_250_000,Some(License::General),Duration::from_secs(20)); cmd(&st,"CWX arm on"); cmd(&st,"CWX send wpm=40\tE"); assert!(st.wait(|s|cw_state(s)=="done",3.0)); st.finish().1.unwrap();
        let st=Station::start(7_030_000,None,Duration::from_secs(20)); assert!(cmd(&st,"CWX arm on").contains("receive only") && cmd(&st,"CWX send wpm=20\tCQ").contains("not enabled")); assert!(st.finish().0.transmissions.is_empty());
    }
    #[test] fn cw_and_other_programs_never_share_the_transmitter() {
        let mut st=Station::start(7_074_000,Some(License::Extra),Duration::from_secs(60)); cmd(&st,"CWX arm on");
        st.ws().send(Message::Text("trx:0,true,tci;".into())).unwrap(); thread::sleep(Duration::from_millis(400));
        assert!(st.log().transmissions.is_empty(),"WSJT-X is refused while CW is enabled");
        { let mut h=HamlibRig(&st.shared,"USB"); st.shared.lock().unwrap().tx.data_link=true; assert!(rigctl::Rig::set_ptt(&mut h,true).is_err()); }
        cmd(&st,"CWX send wpm=20\tCQ CQ"); assert!(st.wait(|s|s.log().keyed,2.0));
        // The TCI client keys, un-keys, then leaves: the over goes on.
        st.ws().send(Message::Text("trx:0,false;".into())).unwrap(); let _=st.ws.take().unwrap().close(None);
        thread::sleep(Duration::from_millis(500)); assert!(st.log().keyed,"another client's un-key or departure does not touch the over");
        assert!(st.wait(cw_over,10.0)); assert_eq!(cw_state(&st),"done");
        assert_eq!(copied(&st.log().transmissions[0]).0,"CQ CQ");
        // Opening the Tuner turns CW transmit off.
        cmd(&st,"TUNER on"); assert!(!st.shared.lock().unwrap().tx.cw.armed && cmd(&st,"CWX arm on").contains("Tuner")); st.finish().1.unwrap();
    }
    #[test] fn cw_cable_pulled_while_sending_reports_unknown_and_never_resumes() {
        let st=Station::start(7_030_000,Some(License::Extra),Duration::from_secs(60)); cmd(&st,"CWX arm on"); cmd(&st,"CWX send wpm=15\tCQ CQ CQ"); assert!(st.wait(|s|s.log().keyed,2.0));
        st.radio.unplug(); assert!(st.wait(|s|s.worker.as_ref().unwrap().is_finished(),3.0));
        { let rx=st.shared.lock().unwrap(); assert_ne!(rx.tx.safety.state,RadioState::Receiving); }
        // As `supervise` leaves it between connections.
        let (shared,stop)=(st.shared.clone(),Arc::new(AtomicBool::new(false)));
        { let mut rx=shared.lock().unwrap(); rx.tx.keyed=true; rx.connected=false; }
        let second=SimRadio::new(7_030_000); let log=second.clone(); let mut opens=0;
        let (s2,stop2)=(shared.clone(),stop.clone()); let cfg=WorkerCfg{rate:7812,framing:Framing::Strict,capture:None,engine_start:Instant::now()};
        let broken=st.radio.clone();
        let h=thread::spawn(move||supervise(|_,_|{ opens+=1; Ok(if opens==1 {broken.clone()} else {second.clone()}) },cfg,&s2,&stop2,true));
        let t=Instant::now(); let mut unknown=false;
        while t.elapsed()<Duration::from_secs(5) && !shared.lock().unwrap().connected { unknown|=shared.lock().unwrap().tx.unknown(); thread::sleep(Duration::from_millis(5)); }
        assert!(unknown,"between the break and the reconnection nobody knows what the radio does");
        thread::sleep(Duration::from_millis(1500));
        { let rx=shared.lock().unwrap(); assert!(!rx.tx.cw.armed && !rx.tx.cw.req && !rx.tx.keyed); assert_eq!(rx.tx.cw.state.name(),"fault"); }
        assert!(log.log().transmissions.is_empty(),"nothing is sent after a reconnection"); stop.store(true,Ordering::Relaxed); let _=h.join().unwrap(); let _=st.finish();
    }
    #[test] fn cw_time_limit_ends_the_over_and_locks_out() {
        let st=Station::start(7_030_000,Some(License::Extra),Duration::from_secs(3)); cmd(&st,"CWX arm on");
        assert!(cmd(&st,"CWX send wpm=10\tCQ CQ").contains("limit"));
        cmd(&st,"CWX send wpm=40\tCQ"); assert!(st.wait(|s|s.log().keyed,1.0));
        st.shared.lock().unwrap().tx.cw.append(&"CQ ".repeat(8),100.0).unwrap();    // as if the length check had been wrong
        assert!(st.wait(|s|!s.log().keyed,4.0)); let rx=st.shared.lock().unwrap(); assert!(!rx.tx.cw.armed && rx.tx.safety.state!=RadioState::Receiving); drop(rx); st.finish().1.unwrap();
    }
    #[test] fn cw_audio_from_before_a_dial_change_is_kept_apart() {
        let mut f=CwFeed::default();
        f.push(&[1;1000],None,None); f.push(&[1;1000],Some(7_030_000),None); assert!(f.moved.is_none());
        f.push(&[2;2000],Some(7_031_000),None); assert_eq!((f.moved,f.audio.len()),(Some((2000,Some(1000.0))),2400));
        // Moved again before the first was dealt with: the sound in between is dropped, the distances add up.
        f.push(&[3;2000],Some(7_030_500),None); assert_eq!((f.moved,f.audio.len()),(Some((2000,Some(500.0))),2400)); assert!(f.audio.iter().all(|b|*b!=2));
        f.push(&[3;CW_BACKLOG],None,None); assert_eq!((f.moved,f.audio.len()),(Some((0,Some(500.0))),CW_BACKLOG));
        let (a,b)=("a".to_string(),"b".to_string()); let mut f=CwFeed::default();
        f.push(&[1;100],Some(1),Some(&a)); f.push(&[1;100],Some(1),None); f.push(&[1;100],Some(1),Some(&a)); assert!(f.moved.is_none());
        f.push(&[1;100],Some(1),Some(&b)); assert_eq!((f.moved,f.audio.len()),(Some((300,None)),300));
    }
    #[test] fn cw_receiver_hears_the_radio_and_never_slows_it() {
        let st=Station::start(7_030_000,None,Duration::from_secs(20)); let (sh,stop)=(st.shared.clone(),st.stop.clone()); let h=thread::spawn(move||cw_receiver(&sh,&stop));
        assert!(cmd(&st,"CWM fall=1").contains("off")); cmd(&st,"CWM on"); cmd(&st,"CWM fall=1 lo=300 hi=1200 tone=auto"); cmd(&st,"CWM bw=5");
        assert!(st.wait(|s|{ let o=&s.shared.lock().unwrap().cwm_out; o.iter().any(|l|l.starts_with("TRUSDX_CWF")) && o.iter().any(|l|l.contains("\"hz\":1000")) && o.iter().any(|l|l.contains("\"ok\":false")) },6.0),"the simulated radio's 1 kHz tone is found");
        // A decoder that has stopped loses audio, not the radio worker.
        { let mut rx=st.shared.lock().unwrap(); let f=rx.cwm.as_mut().unwrap(); f.audio.extend(vec![128;CW_BACKLOG]); }
        thread::sleep(Duration::from_millis(300)); assert!(st.shared.lock().unwrap().cwm.as_ref().unwrap().audio.len()<=CW_BACKLOG);
        cmd(&st,"CWM off"); thread::sleep(Duration::from_millis(100)); assert!(st.shared.lock().unwrap().cwm_out.is_empty()); st.finish().1.unwrap(); h.join().unwrap();
    }
}
