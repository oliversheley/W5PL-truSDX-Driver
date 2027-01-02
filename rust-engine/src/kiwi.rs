//! A KiwiSDR as a receive-only stand-in for the radio: real off-air audio for testing the waterfall, decoders,
//! transcription and WSJT-X without the (tr)uSDX.
//!
//! `KiwiRadio` speaks the same nG wire protocol as the radio and the simulator (`UA2;` starts the stream, `US` +
//! unsigned 8-bit samples at 7812.5/s, `FA;`/`FAn;` read and set the dial, `MD;`/`MDn;` the mode), so the engine's
//! radio worker drives it unchanged. Behind it a thread holds one audio connection to the Kiwi (the WebSocket the
//! Kiwi's own web page uses: `/<timestamp>/SND`, text `SET` commands, binary `MSG` and `SND` frames, as in the
//! kiwiclient project), tunes the Kiwi when the dial or mode changes, and converts its 16-bit audio (normally 12 kHz)
//! to the radio's format. It never transmits: `TX` is refused as a radio's protection would refuse it.
//!
//! Etiquette: a Kiwi has only a few listener slots. This takes one, identifies itself with the operator's callsign,
//! sends the keepalive the Kiwi expects, and leaves when the engine stops. A Kiwi that says it is busy, needs a
//! password, is down or ends the session is not retried.
use std::collections::VecDeque;
use std::io::{self,Read,Write};
use std::net::{TcpStream,ToSocketAddrs};
use std::sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}};
use std::thread;
use std::time::{Duration,Instant,SystemTime,UNIX_EPOCH};
use tungstenite::{Message,client::client,protocol::WebSocket};

pub const RX_HZ:f64=7812.5;
/// Marks a connect error that must not be retried.
const FINAL:&str=" (not retried)";

/// Where to listen and who we are.
#[derive(Clone,Debug,PartialEq)]
pub struct KiwiConfig { pub host:String, pub port:u16, pub ident:String, pub password:String }

impl KiwiConfig {
    /// "host", "host:port" or "http://host:port/..." (port defaults to 8073).
    pub fn parse(spec:&str,ident:&str,password:&str)->Result<Self,String> {
        let s=spec.trim().trim_start_matches("http://").trim_start_matches("ws://");
        let s=s.split(['/','?','#']).next().unwrap_or("");
        if s.is_empty() || s.contains(char::is_whitespace) { return Err("expected a KiwiSDR address, host or host:port".into()); }
        let (host,port)=match s.rsplit_once(':') {
            Some((h,p)) if !h.is_empty()=>(h.to_string(),p.parse::<u16>().map_err(|_|"bad KiwiSDR port")?),
            _=>(s.to_string(),8073),
        };
        if port==0 { return Err("bad KiwiSDR port".into()); }
        // The ident goes into a space-separated command: keep it to callsign-like characters.
        let ident:String=ident.chars().filter(|c|c.is_ascii_alphanumeric() || "/-_".contains(*c)).take(32).collect();
        let password:String=password.chars().filter(|c|!c.is_whitespace()).take(64).collect();
        Ok(Self{host,port,ident:if ident.is_empty() {"BierWave".into()} else {ident},password})
    }
    pub fn label(&self)->String { format!("{}:{}",self.host,self.port) }
}

/// The Kiwi demodulator settings for a radio dial and MD mode code, matching what the (tr)uSDX would put in its
/// receive audio: sidebands with the dial as the carrier, CW as upper sideband with the signal at a 700 Hz tone.
pub fn tune_command(hz:u64,mode:u8)->String {
    let (m,lo,hi,khz)=match mode {
        1=>("lsb",-3800,-100,hz as f64/1000.0),
        3=>("usb",100,3800,(hz as f64-700.0)/1000.0),
        4=>("nbfm",-3800,3800,hz as f64/1000.0),
        5=>("am",-3800,3800,hz as f64/1000.0),
        _=>("usb",100,3800,hz as f64/1000.0),
    };
    format!("SET mod={m} low_cut={lo} high_cut={hi} freq={khz:.3}")
}

/// Why a Kiwi session ended, in the operator's terms.
fn kiwi_message(name:&str,value:&str)->Option<String> {
    Some(match name {
        "too_busy"=>format!("the KiwiSDR is full (all {value} listener slots taken); try another or later"),
        "badp"=>match value { "0"=>return None, "1"=>"the KiwiSDR needs a password".into(), "5"=>"the KiwiSDR allows one connection per listener, and another from here is open".into(), _=>format!("the KiwiSDR refused the connection (code {value})") },
        "down"=>"the KiwiSDR is down or being updated".into(),
        "redirect"=>"the KiwiSDR redirects to another address; use that address instead".into(),
        "inactivity_timeout"|"camp_disconnect"=>"the KiwiSDR ended the session (time limit)".into(),
        _=>return None,
    })
}

/// Converts the Kiwi's 16-bit samples to unsigned 8-bit at 7812.5/s (linear interpolation; the Kiwi's passband
/// already ends below 3.9 kHz).
struct Converter { from:f64, pos:f64, prev:f64 }
impl Converter {
    fn new(from:f64)->Self { Self{from,pos:0.0,prev:0.0} }
    fn push(&mut self,samples:&[i16],out:&mut VecDeque<u8>) {
        let step=self.from/RX_HZ;
        for &s in samples {
            let cur=f64::from(s);
            // Output points fall between prev (at -1) and cur (at 0).
            while self.pos<=1.0 {
                let v=self.prev+(cur-self.prev)*self.pos;
                let mut b=(128.0+v/256.0).round().clamp(0.0,255.0) as u8;
                if b==b';' { b=b'<'; }   // as the radio's firmware does: ';' ends an audio segment
                out.push_back(b);
                self.pos+=step;
            }
            self.pos-=1.0;
            self.prev=cur;
        }
    }
}

#[derive(Default)]
struct Shared {
    audio:VecDeque<u8>,
    /// Command for the Kiwi thread (a retune), sent as soon as it can.
    outbox:Vec<String>,
    /// Set when the session can't go on: the reason, and whether retrying would be impolite.
    ended:Option<(String,bool)>,
    rate:Option<f64>,
    rssi:Option<f64>,
    /// Message names the Kiwi sent before audio started, to explain a silent Kiwi.
    seen:Vec<String>,
}

struct Wire { streaming:bool, need_marker:bool, cmd:Vec<u8>, out:VecDeque<u8>, hz:u64, mode:u8 }

pub struct KiwiRadio { cfg:KiwiConfig, shared:Arc<Mutex<Shared>>, stop:Arc<AtomicBool>, wire:Wire, thread:Option<thread::JoinHandle<()>>, report:Option<Arc<Mutex<Option<String>>>>,
    ts:u64, wf_thread:Option<thread::JoinHandle<()>> }

/// The Kiwi's wide waterfall, shown on the Tuner tab: what the app asks for (zoom 0-14 and centre in kHz; None
/// closes it) and the rows that arrive. It rides on the audio session (same timestamp, as the Kiwi's own web page
/// does), so it is the same listener, not another slot; a Kiwi that refuses it is not asked again until the app
/// asks afresh (a new generation).
#[derive(Default)]
pub struct WfState { pub want:Option<(u8,f64)>, pub rows:VecDeque<WfRow>, pub error:Option<String>, pub generation:u64 }
/// One waterfall line: the frequency of its first bin, the span it covers, and 1024 levels (dBm + 255).
#[derive(Clone,Debug,PartialEq)]
pub struct WfRow { pub start_hz:f64, pub span_hz:f64, pub bins:Vec<u8> }
pub const WF_BINS:f64=1024.0;
pub const WF_MAX_ZOOM:i32=14;
const WF_ROWS_KEPT:usize=8;

impl KiwiRadio {
    /// Connect and wait (up to 15 s) until the Kiwi starts sending audio, so a refusal shows at once.
    pub fn connect(cfg:KiwiConfig,hz:u64)->Result<Self,String> {
        let shared=Arc::new(Mutex::new(Shared::default()));
        let stop=Arc::new(AtomicBool::new(false));
        let ts=SystemTime::now().duration_since(UNIX_EPOCH).map_or(0,|d|d.as_secs());
        let ws=open(&cfg,ts,"SND")?;
        let (sh,st,c)=(shared.clone(),stop.clone(),cfg.clone());
        let first=tune_command(hz,2);
        let thread=thread::spawn(move||session(ws,&c,&first,&sh,&st));
        let mut r=Self{cfg,shared,stop,wire:Wire{streaming:false,need_marker:false,cmd:Vec::new(),out:VecDeque::new(),hz,mode:2},thread:Some(thread),report:None,ts,wf_thread:None};
        let t=Instant::now();
        loop {
            { let s=r.shared.lock().unwrap();
              if let Some((why,fatal))=&s.ended { return Err(format!("{}: {why}{}",r.cfg.label(),if *fatal {FINAL} else {""})); }
              if s.rate.is_some() && !s.audio.is_empty() { break; } }
            if t.elapsed()>Duration::from_secs(15) {
                let seen=r.shared.lock().unwrap().seen.join(" ");
                r.close();
                return Err(format!("{}: no audio from the KiwiSDR within 15 s{}",r.cfg.label(),if seen.is_empty() {" (it sent nothing)".to_string()} else {format!(" (it sent: {seen})")}));
            }
            thread::sleep(Duration::from_millis(20));
        }
        eprintln!("KiwiSDR {} connected as {} ({} Hz audio)",r.cfg.label(),r.cfg.ident,r.shared.lock().unwrap().rate.unwrap_or(0.0));
        Ok(r)
    }
    /// Whether a connect error is one that must not be retried (busy, password, down, time limit).
    pub fn is_final(error:&str)->bool { error.ends_with(FINAL) }
    /// When this session ends for good (busy, password, down, time limit), the reason is written here, so the
    /// supervisor doesn't reconnect.
    pub fn report_end_to(&mut self,slot:Arc<Mutex<Option<String>>>) { self.report=Some(slot); }
    pub fn rssi(&self)->Option<f64> { self.shared.lock().unwrap().rssi }
    /// Serve the wide waterfall into `wf` for as long as this session lasts (only while the app asks for it).
    pub fn attach_waterfall(&mut self,wf:Arc<Mutex<WfState>>) {
        let (cfg,ts,stop)=(self.cfg.clone(),self.ts,self.stop.clone());
        self.wf_thread=Some(thread::spawn(move||wf_manager(&cfg,ts,&wf,&stop)));
    }
    fn close(&mut self) {
        self.stop.store(true,Ordering::Relaxed);
        if let Some(h)=self.thread.take() { let _=h.join(); }
        if let Some(h)=self.wf_thread.take() { let _=h.join(); }
    }

    fn reply(&mut self,r:&[u8]) {
        let w=&mut self.wire;
        if w.streaming { w.out.push_back(b';'); }
        w.out.extend(r.iter().copied());
        if w.streaming { w.need_marker=true; }
    }
    fn retune(&mut self) { let c=tune_command(self.wire.hz,self.wire.mode); self.shared.lock().unwrap().outbox.push(c); }
    fn command(&mut self) {
        let c=String::from_utf8_lossy(&self.wire.cmd).trim_start_matches(';').to_string();
        self.wire.cmd.clear();
        match c.as_str() {
            ""=>{},
            "UA1"|"UA2"=>{ self.reply(format!("{c};").as_bytes()); if !self.wire.streaming { self.wire.streaming=true; self.wire.need_marker=true; self.shared.lock().unwrap().audio.clear(); } },
            "UA0"=>self.wire.streaming=false,
            "FA"=>{ let r=format!("FA{:011};",self.wire.hz); self.reply(r.as_bytes()); },
            "MD"=>{ let r=format!("MD{};",self.wire.mode); self.reply(r.as_bytes()); },
            // Never transmits: like a radio whose protection refuses to key, it just keeps receiving.
            "TX"|"TX0"|"RX"=>{},
            _=>if let Some(d)=c.strip_prefix("FA") {
                    if let Ok(hz)=d.parse::<u64>() { if d.len()==11 && (10_000..=30_000_000).contains(&hz) { self.wire.hz=hz; self.retune(); } }
               } else if let Some(d)=c.strip_prefix("MD") {
                    if let Ok(m)=d.parse::<u8>() { if (1..=5).contains(&m) { self.wire.mode=m; self.retune(); } }
               },
        }
    }
}
impl Drop for KiwiRadio {
    fn drop(&mut self) {
        let fin=self.shared.lock().unwrap().ended.clone().filter(|(_,f)|*f);
        if let (Some((why,_)),Some(slot))=(fin,&self.report) { *slot.lock().unwrap()=Some(format!("{}: {why}",self.cfg.label())); }
        self.close();
    }
}

impl Write for KiwiRadio {
    fn write(&mut self,data:&[u8])->io::Result<usize> {
        if let Some((why,_))=self.shared.lock().unwrap().ended.clone() { return Err(io::Error::new(io::ErrorKind::BrokenPipe,why)); }
        for &b in data {
            if b==b';' { self.command(); self.wire.cmd.push(b';'); } else if self.wire.cmd.len()<64 { self.wire.cmd.push(b); }
        }
        Ok(data.len())
    }
    fn flush(&mut self)->io::Result<()> { Ok(()) }
}

impl Read for KiwiRadio {
    /// Like the serial port: returns what has arrived, or TimedOut after 10 ms.
    fn read(&mut self,buf:&mut [u8])->io::Result<usize> {
        let deadline=Instant::now()+Duration::from_millis(10);
        loop {
            {
                let mut s=self.shared.lock().unwrap();
                if let Some((why,_))=&s.ended { return Err(io::Error::new(io::ErrorKind::BrokenPipe,why.clone())); }
                if self.wire.streaming && !s.audio.is_empty() {
                    if self.wire.need_marker { self.wire.out.extend(*b"US"); self.wire.need_marker=false; }
                    self.wire.out.extend(s.audio.drain(..));
                } else if !self.wire.streaming { s.audio.clear(); }
            }
            if !self.wire.out.is_empty() {
                let n=buf.len().min(self.wire.out.len());
                for b in buf.iter_mut().take(n) { *b=self.wire.out.pop_front().unwrap(); }
                return Ok(n);
            }
            if Instant::now()>=deadline { return Err(io::Error::new(io::ErrorKind::TimedOut,"kiwi read timeout")); }
            thread::sleep(Duration::from_millis(2));
        }
    }
}

fn open(cfg:&KiwiConfig,ts:u64,kind:&str)->Result<WebSocket<TcpStream>,String> {
    let addr=(cfg.host.as_str(),cfg.port).to_socket_addrs().map_err(|e|format!("{}: {e}",cfg.label()))?
        .next().ok_or_else(||format!("{}: address not found",cfg.label()))?;
    let tcp=TcpStream::connect_timeout(&addr,Duration::from_secs(10)).map_err(|e| if e.kind()==io::ErrorKind::ConnectionRefused {
        format!("{}: connection refused: the KiwiSDR is offline or the port is wrong (check the address on its web page)",cfg.label())
    } else { format!("{}: {e}",cfg.label()) })?;
    tcp.set_read_timeout(Some(Duration::from_secs(10))).ok();
    tcp.set_nodelay(true).ok();
    let url=format!("ws://{}:{}/{ts}/{kind}",cfg.host,cfg.port);
    let (ws,_)=client(url.as_str(),tcp).map_err(|e|format!("{}: not a KiwiSDR or not reachable ({e})",cfg.label()))?;
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(200))).ok();
    Ok(ws)
}

/// Opens the waterfall when the app wants it and closes it when it doesn't. After a refusal or a lost connection it
/// waits until the app asks again (a new request), so a Kiwi is never hammered.
fn wf_manager(cfg:&KiwiConfig,ts:u64,wf:&Mutex<WfState>,stop:&AtomicBool) {
    let mut blocked_gen:Option<u64>=None;
    while !stop.load(Ordering::Relaxed) {
        let (want,generation)={ let w=wf.lock().unwrap(); (w.want,w.generation) };
        if want.is_none() || blocked_gen==Some(generation) { thread::sleep(Duration::from_millis(200)); continue; }
        let result=open(cfg,ts,"W/F").and_then(|ws|wf_session(ws,cfg,wf,stop));
        if let Err(e)=result {
            eprintln!("KiwiSDR waterfall: {e}");
            let mut w=wf.lock().unwrap(); w.error=Some(e); blocked_gen=Some(w.generation);
        }
    }
}

/// Decodes one binary waterfall frame ("W/F", a skipped byte, x_bin, flags|zoom and sequence as little-endian
/// u32s, then 8-bit levels) into a row, given the Kiwi's bandwidth.
pub fn wf_row(data:&[u8],bandwidth_hz:f64)->Option<WfRow> {
    if data.len()<4+12+16 || &data[..3]!=b"W/F" { return None; }
    let body=&data[4..];
    let x_bin=u32::from_le_bytes(body[0..4].try_into().ok()?);
    let zoom=(u32::from_le_bytes(body[4..8].try_into().ok()?) & 0xFFFF) as i32;
    if !(0..=WF_MAX_ZOOM).contains(&zoom) { return None; }
    let per_bin=bandwidth_hz/(WF_BINS*f64::from(1u32<<WF_MAX_ZOOM));
    Some(WfRow{ start_hz:f64::from(x_bin)*per_bin, span_hz:bandwidth_hz/f64::from(1u32<<zoom), bins:body[12..].to_vec() })
}

fn wf_session(mut ws:WebSocket<TcpStream>,cfg:&KiwiConfig,wf:&Mutex<WfState>,stop:&AtomicBool)->Result<(),String> {
    let send=|ws:&mut WebSocket<TcpStream>,c:&str|ws.send(Message::text(c.to_string())).map_err(|e|format!("connection lost: {e}"));
    send(&mut ws,&format!("SET auth t=kiwi p={}",cfg.password))?;
    let opened=Instant::now();
    let mut bandwidth=30e6;
    let mut sent:Option<(u8,f64)>=None;
    let mut configured=false;
    let mut last_keepalive=Instant::now();
    let mut last_row=Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) { let _=ws.close(None); return Ok(()); }
        let want=wf.lock().unwrap().want;
        let Some(w)=want else { let _=ws.close(None); return Ok(()); };
        // Set up once the Kiwi has had a moment to answer the login.
        if !configured && opened.elapsed()>Duration::from_millis(1000) {
            for c in ["SET maxdb=0 mindb=-100","SET wf_speed=3","SET wf_comp=0",&format!("SET ident_user={}",cfg.ident),"SET keepalive"] { send(&mut ws,c)?; }
            configured=true; last_row=Instant::now();
        }
        if configured && sent!=Some(w) {
            send(&mut ws,&format!("SET zoom={} cf={:.3}",w.0.min(WF_MAX_ZOOM as u8),w.1))?;
            sent=Some(w);
        }
        if configured && last_keepalive.elapsed()>=Duration::from_secs(1) { send(&mut ws,"SET keepalive")?; last_keepalive=Instant::now(); }
        if configured && last_row.elapsed()>Duration::from_secs(15) { return Err("the KiwiSDR sent no waterfall".into()); }
        let msg=match ws.read() {
            Ok(m)=>m,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::TimedOut)=>continue,
            Err(e)=>return Err(format!("connection lost: {e}")),
        };
        let data:Vec<u8>=match msg { Message::Binary(b)=>b.to_vec(), Message::Text(t)=>t.as_bytes().to_vec(), Message::Close(_)=>return Err("the KiwiSDR closed the waterfall".into()), _=>continue };
        if data.len()<3 { continue; }
        if &data[..3]==b"MSG" {
            let text=String::from_utf8_lossy(data.get(4..).unwrap_or(&[])).to_string();
            for pair in text.split_whitespace() {
                let (name,value)=pair.split_once('=').unwrap_or((pair,""));
                if let Some(why)=kiwi_message(name,value) { let _=ws.close(None); return Err(why.replace("listener slots","waterfall slots")); }
                if name=="bandwidth" { if let Ok(b)=value.parse::<f64>() { if b>1e6 { bandwidth=b; } } }
            }
        } else if let Some(row)=wf_row(&data,bandwidth) {
            last_row=Instant::now();
            let mut st=wf.lock().unwrap();
            st.error=None;
            st.rows.push_back(row);
            while st.rows.len()>WF_ROWS_KEPT { st.rows.pop_front(); }
        }
    }
}

/// The Kiwi side: authenticate, set up the receiver once the Kiwi says its sample rate, then pass audio through,
/// forward retunes and keep the session alive.
fn session(mut ws:WebSocket<TcpStream>,cfg:&KiwiConfig,first_tune:&str,shared:&Mutex<Shared>,stop:&AtomicBool) {
    let end=|why:String,fatal:bool| { let mut s=shared.lock().unwrap(); if s.ended.is_none() { s.ended=Some((why,fatal)); } };
    let send=|ws:&mut WebSocket<TcpStream>,c:&str|ws.send(Message::text(c.to_string())).map_err(|e|e.to_string());
    if let Err(e)=send(&mut ws,&format!("SET auth t=kiwi p={}",cfg.password)) { end(format!("connection lost: {e}"),false); return; }
    let mut conv:Option<Converter>=None;
    let mut last_keepalive=Instant::now();
    let mut last_audio=Instant::now();
    let mut configured=false;
    let mut samples:Vec<i16>=Vec::with_capacity(1024);
    while !stop.load(Ordering::Relaxed) {
        let pending=std::mem::take(&mut shared.lock().unwrap().outbox);
        for c in pending { if configured { if let Err(e)=send(&mut ws,&c) { end(format!("connection lost: {e}"),false); return; } } }
        if configured && last_keepalive.elapsed()>=Duration::from_secs(1) {
            if let Err(e)=send(&mut ws,"SET keepalive") { end(format!("connection lost: {e}"),false); return; }
            last_keepalive=Instant::now();
        }
        if configured && last_audio.elapsed()>Duration::from_secs(10) { end("the KiwiSDR stopped sending audio".into(),false); return; }
        let msg=match ws.read() {
            Ok(m)=>m,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::TimedOut)=>continue,
            Err(tungstenite::Error::ConnectionClosed|tungstenite::Error::AlreadyClosed)=>{ end("the KiwiSDR closed the connection".into(),configured); return; },
            Err(e)=>{ end(format!("connection lost: {e}"),false); return; },
        };
        let data:Vec<u8>=match msg { Message::Binary(b)=>b.to_vec(), Message::Text(t)=>t.as_bytes().to_vec(), Message::Close(_)=>{ end("the KiwiSDR closed the connection".into(),configured); return; }, _=>continue };
        if data.len()<3 { continue; }
        match &data[..3] {
            b"MSG"=>{
                // The byte after the tag is a separator (kiwiclient skips it too).
                let text=String::from_utf8_lossy(data.get(4..).unwrap_or(&[])).to_string();
                for pair in text.split_whitespace() {
                    let (name,value)=pair.split_once('=').unwrap_or((pair,""));
                    if !configured { let mut s=shared.lock().unwrap(); if s.seen.len()<40 { s.seen.push(if value.len()<24 {pair.to_string()} else {name.to_string()}); } }
                    if let Some(why)=kiwi_message(name,value) { end(why,true); let _=ws.close(None); return; }
                    match name {
                        "audio_rate"=>{ if let Ok(r)=value.parse::<f64>() { let _=send(&mut ws,&format!("SET AR OK in={} out=44100",r as u32)); } },
                        "sample_rate"=>{
                            let Ok(rate)=value.parse::<f64>() else { continue };
                            if !(6000.0..=48000.0).contains(&rate) { end(format!("unexpected audio rate {rate}"),true); return; }
                            conv=Some(Converter::new(rate));
                            shared.lock().unwrap().rate=Some(rate);
                            for c in ["SET squelch=0 max=0","SET genattn=0","SET gen=0 mix=-1",first_tune,
                                      "SET agc=1 hang=0 thresh=-100 slope=6 decay=1000 manGain=50","SET compression=0",
                                      &format!("SET ident_user={}",cfg.ident),"SET keepalive"] {
                                if let Err(e)=send(&mut ws,c) { end(format!("connection lost: {e}"),false); return; }
                            }
                            configured=true; last_keepalive=Instant::now(); last_audio=Instant::now();
                        },
                        _=>{},
                    }
                }
            },
            b"SND"=>{
                // flags (1), sequence (4, little-endian), S-meter (2, big-endian), then samples.
                let body=&data[3..];
                if body.len()<7 { continue; }
                let flags=body[0];
                let smeter=u16::from_be_bytes([body[5],body[6]]);
                let payload=&body[7..];
                if flags & 0x18!=0 { end("the KiwiSDR sent compressed or stereo audio, which BierWave doesn't read".into(),true); return; }
                samples.clear();
                samples.extend(payload.chunks_exact(2).map(|p| if flags & 0x80!=0 { i16::from_le_bytes([p[0],p[1]]) } else { i16::from_be_bytes([p[0],p[1]]) }));
                if let Some(c)=conv.as_mut() {
                    let mut s=shared.lock().unwrap();
                    c.push(&samples,&mut s.audio);
                    let excess=s.audio.len().saturating_sub(16_000);   // ~2 s: drop the oldest if nobody reads
                    s.audio.drain(..excess);
                    s.rssi=Some(0.1*f64::from(smeter)-127.0);
                }
                last_audio=Instant::now();
            },
            _=>{},
        }
    }
    let _=ws.close(None);
    let _=ws.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use tungstenite::accept;
    #[test] fn waterfall_session_against_a_fake_kiwi() {
        let l=TcpListener::bind("127.0.0.1:0").unwrap(); let port=l.local_addr().unwrap().port();
        let server=thread::spawn(move||{
            let (tcp,_)=l.accept().unwrap();
            let mut path=String::new();
            let mut ws=tungstenite::accept_hdr(tcp,|req:&tungstenite::handshake::server::Request,resp|{ path=req.uri().path().to_string(); Ok(resp) }).unwrap();
            ws.send(Message::binary(b"MSG\0bandwidth=30000000 wf_setup".to_vec())).unwrap();
            ws.get_ref().set_read_timeout(Some(Duration::from_millis(50))).unwrap();
            let mut cmds=Vec::new(); let t=Instant::now();
            while t.elapsed()<Duration::from_secs(6) {
                match ws.read() {
                    Ok(Message::Text(c))=>{
                        let c=c.to_string();
                        if c.starts_with("SET zoom=") {
                            let per_bin=30e6/(WF_BINS*16384.0);
                            let mut f=b"W/F\0".to_vec();
                            f.extend(((7_000_000.0/per_bin) as u32).to_le_bytes()); f.extend(7u32.to_le_bytes()); f.extend(1u32.to_le_bytes());
                            f.extend([100u8;1024]);
                            ws.send(Message::binary(f)).unwrap();
                        }
                        cmds.push(c);
                    },
                    Ok(Message::Close(_))=>break,
                    Ok(_)=>{},
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(),io::ErrorKind::WouldBlock|io::ErrorKind::TimedOut)=>{},
                    Err(_)=>break,
                }
            }
            (path,cmds)
        });
        let cfg=KiwiConfig::parse(&format!("127.0.0.1:{port}"),"KB0NDD","").unwrap();
        let wf=Arc::new(Mutex::new(WfState{want:Some((7,7100.0)),..Default::default()}));
        let stop=Arc::new(AtomicBool::new(false));
        let (w2,s2,c2)=(wf.clone(),stop.clone(),cfg.clone());
        let mgr=thread::spawn(move||wf_manager(&c2,1234,&w2,&s2));
        let t=Instant::now(); while t.elapsed()<Duration::from_secs(5) && wf.lock().unwrap().rows.is_empty() { thread::sleep(Duration::from_millis(20)); }
        let row=wf.lock().unwrap().rows.front().cloned().expect("a waterfall row");
        assert!((row.start_hz-7_000_000.0).abs()<3.0 && (row.span_hz-30e6/128.0).abs()<0.01);
        wf.lock().unwrap().want=None;                      // the app leaves the Tuner: the waterfall closes
        let (path,cmds)=server.join().unwrap();
        stop.store(true,Ordering::Relaxed); mgr.join().unwrap();
        assert_eq!(path,"/1234/W/F","same session timestamp as the audio");
        assert!(cmds.iter().any(|c|c=="SET zoom=7 cf=7100.000"),"{cmds:?}");
        assert!(cmds.iter().any(|c|c=="SET wf_comp=0") && cmds.iter().any(|c|c.starts_with("SET auth t=kiwi")));
    }
    #[test] fn waterfall_frame_decodes_to_frequency_span_and_levels() {
        // Zoom 6 (30 MHz / 64 = 468.75 kHz) starting at 14.0 MHz.
        let per_bin=30e6/(WF_BINS*16384.0);
        let x_bin=(14_000_000.0/per_bin).round() as u32;
        let mut f=b"W/F\0".to_vec();
        f.extend(x_bin.to_le_bytes()); f.extend((6u32 | 0x1_0000).to_le_bytes()); f.extend(7u32.to_le_bytes());
        f.extend((0..1024).map(|i|(i%256) as u8));
        let r=wf_row(&f,30e6).unwrap();
        assert!((r.start_hz-14_000_000.0).abs()<2.0,"{}",r.start_hz);
        assert!((r.span_hz-468_750.0).abs()<0.01);
        assert_eq!(r.bins.len(),1024); assert_eq!(r.bins[300],44);
        assert!(wf_row(b"SND....",30e6).is_none());
    }

    #[test] fn addresses_and_idents() {
        let c=KiwiConfig::parse("http://kiwi.example.net:8074/?f=14074usb","KB0NDD","").unwrap();
        assert_eq!((c.host.as_str(),c.port,c.ident.as_str()),("kiwi.example.net",8074,"KB0NDD"));
        assert_eq!(KiwiConfig::parse("sdr.example.org","","").unwrap().port,8073);
        assert_eq!(KiwiConfig::parse("sdr.example.org","K0ABC p=x","").unwrap().ident,"K0ABCpx");
        assert_eq!(KiwiConfig::parse("sdr.example.org","","").unwrap().ident,"BierWave");
        assert!(KiwiConfig::parse("","K0ABC","").is_err());
        assert!(KiwiConfig::parse("host:notaport","K0ABC","").is_err());
    }
    #[test] fn tuning_matches_the_radios_audio() {
        assert_eq!(tune_command(14_074_000,2),"SET mod=usb low_cut=100 high_cut=3800 freq=14074.000");
        assert_eq!(tune_command(7_200_000,1),"SET mod=lsb low_cut=-3800 high_cut=-100 freq=7200.000");
        assert_eq!(tune_command(14_100_000,3),"SET mod=usb low_cut=100 high_cut=3800 freq=14099.300");
        assert_eq!(tune_command(5_000_000,5),"SET mod=am low_cut=-3800 high_cut=3800 freq=5000.000");
    }
    #[test] fn converts_12_khz_audio_to_the_radio_rate() {
        let mut c=Converter::new(12000.0);
        let mut out=VecDeque::new();
        let tone:Vec<i16>=(0..12000).map(|i|(8000.0*(std::f64::consts::TAU*1000.0*i as f64/12000.0).sin()) as i16).collect();
        c.push(&tone,&mut out);
        assert!((out.len() as f64-7812.5).abs()<3.0,"{}",out.len());
        assert!(!out.contains(&b';'));
        let peak=out.iter().map(|&b|(i32::from(b)-128).abs()).max().unwrap();
        assert!((28..=33).contains(&peak),"peak {peak}");   // 8000/256 ≈ 31
    }

    /// A small fake KiwiSDR: checks the handshake and commands, then sends audio frames.
    fn fake_kiwi(busy:bool)->(u16,thread::JoinHandle<Vec<String>>) {
        let l=TcpListener::bind("127.0.0.1:0").unwrap();
        let port=l.local_addr().unwrap().port();
        let h=thread::spawn(move|| {
            let (s,_)=l.accept().unwrap();
            let mut ws=accept(s).unwrap();
            let mut got=Vec::new();
            let text=|ws:&mut WebSocket<TcpStream>,got:&mut Vec<String>| loop {
                if let Ok(Message::Text(t))=ws.read() { got.push(t.to_string()); return; }
            };
            text(&mut ws,&mut got);   // auth
            if busy { ws.send(Message::binary(b"MSG\x00too_busy=4".to_vec())).unwrap(); let _=ws.read(); return got; }
            ws.send(Message::binary(b"MSG\x00audio_rate=12000".to_vec())).unwrap();
            ws.send(Message::binary(b"MSG\x00sample_rate=12000.000".to_vec())).unwrap();
            for _ in 0..10 { text(&mut ws,&mut got); }   // AR OK and the receiver set-up
            ws.get_ref().set_read_timeout(Some(Duration::from_millis(5))).unwrap();
            let mut phase=0.0f64;
            for seq in 0u32..60 {
                let mut f=b"SND".to_vec(); f.push(0); f.extend(seq.to_le_bytes()); f.extend(900u16.to_be_bytes());
                for _ in 0..512 { phase+=std::f64::consts::TAU*700.0/12000.0; f.extend(((6000.0*phase.sin()) as i16).to_be_bytes()); }
                if ws.send(Message::binary(f)).is_err() { break; }
                thread::sleep(Duration::from_millis(40));
                while let Ok(Message::Text(t))=ws.read() { got.push(t.to_string()); }
            }
            got
        });
        (port,h)
    }

    #[test] fn talks_to_a_kiwi_and_streams_its_audio_like_the_radio() {
        let (port,h)=fake_kiwi(false);
        let cfg=KiwiConfig::parse(&format!("127.0.0.1:{port}"),"KB0NDD","").unwrap();
        let mut r=KiwiRadio::connect(cfg,14_074_000).unwrap();
        r.write_all(b";UA2;FA;").unwrap();
        let mut buf=[0u8;4096]; let mut got=Vec::new(); let t=Instant::now();
        while got.len()<3000 && t.elapsed()<Duration::from_secs(3) { if let Ok(n)=r.read(&mut buf) { got.extend_from_slice(&buf[..n]); } }
        let text=String::from_utf8_lossy(&got);
        assert!(text.contains("UA2;") && text.contains("FA00014074000;") && got.windows(2).any(|w|w==b"US"),"{}",&text[..60.min(text.len())]);
        assert!((r.rssi().unwrap()-(-37.0)).abs()<0.01);
        r.write_all(b";FA00007030000;MD3;TX0;").unwrap();
        thread::sleep(Duration::from_millis(300));
        drop(r);
        let cmds=h.join().unwrap();
        assert_eq!(cmds[0],"SET auth t=kiwi p=");
        assert!(cmds.contains(&"SET AR OK in=12000 out=44100".to_string()));
        assert!(cmds.contains(&"SET ident_user=KB0NDD".to_string()));
        assert!(cmds.contains(&"SET mod=usb low_cut=100 high_cut=3800 freq=14074.000".to_string()));
        assert!(cmds.contains(&"SET mod=usb low_cut=100 high_cut=3800 freq=7029.300".to_string()),"{cmds:?}");
        assert!(cmds.iter().any(|c|c=="SET keepalive"));
        assert!(!cmds.iter().any(|c|c.contains("TX")),"never asks the Kiwi to transmit");
    }

    #[test] fn a_full_kiwi_is_reported_and_not_retried() {
        let (port,h)=fake_kiwi(true);
        let cfg=KiwiConfig::parse(&format!("127.0.0.1:{port}"),"KB0NDD","").unwrap();
        let e=KiwiRadio::connect(cfg,14_074_000).err().unwrap();
        assert!(e.contains("full") && KiwiRadio::is_final(&e),"{e}");
        h.join().unwrap();
    }
}
