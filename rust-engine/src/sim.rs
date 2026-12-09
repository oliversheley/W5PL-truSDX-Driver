//! Simulated (tr)uSDX with nG firmware behind a byte stream, for --simulate and tests. It speaks the wire protocol
//! the real radio does (DL2MAN nG guide, section 9), so the engine's real radio worker drives it exactly as it
//! drives the USB port: `UA2;` starts the receive stream (`US` + unsigned 8-bit samples at 7812.5/s, 0x3B never
//! sent), `FA;` is answered inside the stream, `FAn;` tunes, `TX0;` keys, transmit audio starts at the first byte
//! >= 0x80 and ends at `;`, and the radio plays it at 4807.69 B/s. Everything the engine writes is recorded.
use std::collections::VecDeque;
use std::io::{self,Read,Write};
use std::sync::{Arc,Mutex};
use std::time::{Duration,Instant};
use crate::tx::NG_TX_HZ;

pub const RX_HZ:f64=7812.5;

/// What the simulated radio saw, for assertions and diagnostics.
#[derive(Default,Debug,Clone)]
pub struct SimLog {
    pub commands:Vec<String>,
    /// Transmit audio bytes in the order the radio received them, one Vec per transmission.
    pub transmissions:Vec<Vec<u8>>,
    /// Largest amount of transmit audio queued ahead of playback, in seconds (the wire lead).
    pub max_lead_s:f64,
    /// Time the radio's transmit buffer was empty while keyed after audio had started (each gap holds the carrier).
    pub starved_s:f64,
    pub keyed:bool,
    pub hz:u64,
    /// Operating mode as the radio's MD code (1 LSB, 2 USB, 3 CW, 4 FM, 5 AM); 0 until set (reported as USB).
    pub mode:u8,
}

struct State {
    log:SimLog, streaming:bool, keyed:bool, tx_audio:bool, cmd:Vec<u8>, out:VecDeque<u8>, need_marker:bool,
    rx_start:Instant, rx_emitted:u64, tone_phase:f64,
    tx_first:Option<Instant>, tx_bytes:u64, last_level:f64, last_write:Option<Instant>,
    unplugged:bool, noise:u64,
    /// Fault injection: a receive stream that stops until `UA0;`, and a radio whose protection refuses to key.
    stalled:bool, refuse_tx:bool,
    /// Most bytes one read returns (a CH340 delivers small USB packets); 0 for no limit.
    read_limit:usize,
}

/// Cloneable handle: one side is the port the engine reads and writes, the other the log tests inspect.
#[derive(Clone)]
pub struct SimRadio(Arc<Mutex<State>>);
impl SimRadio {
    pub fn new(hz:u64)->Self {
        Self(Arc::new(Mutex::new(State{log:SimLog{hz,..Default::default()},streaming:false,keyed:false,tx_audio:false,
            cmd:Vec::new(),out:VecDeque::new(),need_marker:false,rx_start:Instant::now(),rx_emitted:0,tone_phase:0.0,
            tx_first:None,tx_bytes:0,last_level:0.0,last_write:None,unplugged:false,noise:0x9E37_79B9_7F4A_7C15,stalled:false,refuse_tx:false,read_limit:0})))
    }
    pub fn log(&self)->SimLog { self.0.lock().unwrap().log.clone() }
    /// Change the dial as an operator turning the knob would: nothing is sent to the engine.
    pub fn front_panel_tune(&self,hz:u64) { self.0.lock().unwrap().log.hz=hz; }
    /// Change the mode on the front panel (MD code): nothing is sent to the engine.
    pub fn front_panel_mode(&self,m:u8) { self.0.lock().unwrap().log.mode=m; }
    /// Pull the USB cable: every later read and write fails, as a vanished serial device does.
    pub fn unplug(&self) { self.0.lock().unwrap().unplugged=true; }
    /// The receive stream stops (as reported after TX on some radios) and stays stopped until `UA0;` resets it.
    pub fn stall(&self) { self.0.lock().unwrap().stalled=true; }
    /// Refuse to key, as nG does on high SWR, a missing ID or low supply ("TX BLOCKED"): `TX0;` is ignored and the
    /// radio keeps receiving.
    pub fn refuse_tx(&self) { self.0.lock().unwrap().refuse_tx=true; }
    /// Deliver at most `n` bytes per read, as USB packets do; replies then straddle reads like on a real radio.
    pub fn limit_reads(&self,n:usize) { self.0.lock().unwrap().read_limit=n; }
}
impl State {
    fn reply(&mut self,r:&[u8]) {
        if self.streaming && !self.keyed { self.out.push_back(b';'); }   // a reply ends the audio segment
        self.out.extend(r.iter().copied());
        if self.streaming && !self.keyed { self.need_marker=true; }
    }
    fn command(&mut self) {
        let c=String::from_utf8_lossy(&self.cmd).trim_start_matches(';').to_string();
        self.cmd.clear();
        if c.is_empty() { return; }
        self.log.commands.push(c.clone());
        match c.as_str() {
            "UA1"|"UA2"=>{ self.reply(format!("{c};").as_bytes()); if !self.streaming { self.streaming=true; self.need_marker=true; self.rx_start=Instant::now(); self.rx_emitted=0; } },
            "UA0"=>{ self.streaming=false; self.stalled=false; },
            "FA"=>{ let r=format!("FA{:011};",self.log.hz); self.reply(r.as_bytes()); },
            "MD"=>{ let r=format!("MD{};",if self.log.mode==0 {2} else {self.log.mode}); self.reply(r.as_bytes()); },
            "TX0"|"TX" if self.refuse_tx=>{},
            "TX0"|"TX"=>{ self.keyed=true; self.log.keyed=true; self.log.transmissions.push(Vec::new()); self.tx_first=None; self.tx_bytes=0; },
            "RX"=>{ self.keyed=false; self.log.keyed=false; self.tx_audio=false; if self.streaming { self.need_marker=true; self.rx_start=Instant::now(); self.rx_emitted=0; } },
            _=>if let Some(d)=c.strip_prefix("FA") { if let Ok(hz)=d.parse() { if d.len()==11 { self.log.hz=hz; } } }
               else if let Some(d)=c.strip_prefix("MD") { if let Ok(m)=d.parse::<u8>() { if (1..=5).contains(&m) && !self.keyed { self.log.mode=m; } } },
        }
    }
    fn tx_byte(&mut self,b:u8,now:Instant) {
        let first=*self.tx_first.get_or_insert(now);
        // Radio buffer level just before this byte: bytes received minus bytes played since the first one.
        let played=now.saturating_duration_since(first).as_secs_f64()*NG_TX_HZ;
        let level=self.tx_bytes as f64-played;
        if level<0.0 {
            // Empty since the previous write: count the starved time once per gap.
            let since=self.last_write.map_or(0.0,|t|now.saturating_duration_since(t).as_secs_f64());
            self.log.starved_s+=(-level/NG_TX_HZ).min(since);
            self.tx_first=Some(now-Duration::from_secs_f64(self.tx_bytes as f64/NG_TX_HZ));
        }
        self.tx_bytes+=1;
        self.last_level=level.max(0.0)+1.0;
        self.log.max_lead_s=self.log.max_lead_s.max(self.last_level/NG_TX_HZ);
        if let Some(t)=self.log.transmissions.last_mut() { t.push(b); }
    }
}
impl Write for SimRadio {
    fn write(&mut self,data:&[u8])->io::Result<usize> {
        let mut s=self.0.lock().unwrap();
        if s.unplugged { return Err(io::Error::new(io::ErrorKind::BrokenPipe,"device not configured")); }
        let now=Instant::now();
        for &b in data {
            if s.tx_audio {
                if b==b';' { s.tx_audio=false; s.cmd.clear(); s.cmd.push(b';'); } else { s.tx_byte(b,now); }
                continue;
            }
            if s.keyed && b>=0x80 && s.cmd.iter().all(|&c|c==b';') { s.tx_audio=true; s.cmd.clear(); s.tx_byte(b,now); continue; }
            if b==b';' { s.command(); s.cmd.push(b';'); } else { s.cmd.push(b); }
        }
        s.last_write=Some(now);
        Ok(data.len())
    }
    fn flush(&mut self)->io::Result<()> { Ok(()) }
}
impl Read for SimRadio {
    /// Like a serial port with a 10 ms timeout: returns what is due, or TimedOut.
    fn read(&mut self,buf:&mut [u8])->io::Result<usize> {
        let deadline=Instant::now()+Duration::from_millis(10);
        loop {
            {
                let mut s=self.0.lock().unwrap();
                if s.unplugged { return Err(io::Error::new(io::ErrorKind::BrokenPipe,"device not configured")); }
                if s.streaming && !s.keyed && !s.stalled {
                    let due=(s.rx_start.elapsed().as_secs_f64()*RX_HZ) as u64;
                    if due>s.rx_emitted {
                        if s.need_marker { s.out.extend(*b"US"); s.need_marker=false; }
                        for _ in s.rx_emitted..due {
                            // 1 kHz test tone at 3/8 of full scale over band-like noise (about 3 LSB rms, roughly Gaussian),
                            // so the spectrum looks like a real receiver rather than quantisation spurs.
                            // 0x3B is shifted to 0x3C as the firmware does.
                            s.tone_phase+=std::f64::consts::TAU*1000.0/RX_HZ;
                            let mut n=0.0;
                            for _ in 0..4 { s.noise^=s.noise<<13; s.noise^=s.noise>>7; s.noise^=s.noise<<17; n+=(s.noise>>40) as f64/16_777_216.0-0.5; }
                            let mut v=(128.0+48.0*s.tone_phase.sin()+n*5.2).round().clamp(0.0,255.0) as u8;
                            if v==b';' { v=b'<'; }
                            s.out.push_back(v);
                        }
                        s.rx_emitted=due;
                    }
                }
                if !s.out.is_empty() {
                    let n=buf.len().min(s.out.len()).min(if s.read_limit>0 {s.read_limit} else {usize::MAX});
                    for b in buf.iter_mut().take(n) { *b=s.out.pop_front().unwrap(); }
                    return Ok(n);
                }
            }
            if Instant::now()>=deadline { return Err(io::Error::new(io::ErrorKind::TimedOut,"sim read timeout")); }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn streams_answers_and_records_tx() {
        let mut r=SimRadio::new(7_038_600);
        r.write_all(b";UA2;FA;").unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let mut buf=[0u8;4096]; let mut got=Vec::new();
        while let Ok(n)=r.read(&mut buf) { got.extend_from_slice(&buf[..n]); if got.len()>200 { break; } }
        let text=String::from_utf8_lossy(&got);
        assert!(text.contains("UA2;") && text.contains("FA00007038600;") && got.windows(2).any(|w|w==b"US"));
        r.write_all(b";FA00014074000;").unwrap(); assert_eq!(r.log().hz,14_074_000);
        r.write_all(b"TX0;").unwrap(); r.write_all(&[0x80,0x90,0x3A]).unwrap(); r.write_all(b";RX;;UA2;").unwrap();
        let log=r.log();
        assert_eq!(log.transmissions,vec![vec![0x80,0x90,0x3A]]);
        assert!(!log.keyed);
        assert!(log.commands.ends_with(&["TX0".into(),"RX".into(),"UA2".into()]));
    }
}
