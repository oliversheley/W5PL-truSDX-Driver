#![forbid(unsafe_code)]
use std::{env, error::Error, io::{self,Read,Write}, net::{TcpListener,TcpStream}, sync::{Arc,Mutex,atomic::{AtomicBool,Ordering}}, thread, time::{Duration,Instant}};
use trusdx_engine::{capture::{Capture,MAX_CAPTURE,replay},audio::{AudioQueue,Resampler,tci_rx_frame,MAX_RATE_PPM},protocol::{Parser,Framing,Event},tci::Session};
use tungstenite::{Message,accept_hdr_with_config,handshake::server::{Request,Response},protocol::WebSocketConfig};
type Result<T> = std::result::Result<T,Box<dyn Error + Send + Sync>>;
const BLOCK:usize=960;
const TUNE_TIMEOUT:Duration=Duration::from_millis(1500);
const PREFILL:usize=3*BLOCK;
const MAX_QUEUE:usize=12*BLOCK;
// The radio's sample clock never matches the nominal --rx-rate exactly (7812 vs the documented 7825 Hz is
// 0.17%). After priming, a proportional controller trims the resampler ratio (Resampler::set_rate_ppm) to hold the
// queue near TARGET (80 ms). The queue error is smoothed (EMA, ~0.4 s) so USB/frame jitter does not modulate the
// pitch; loop time constant ~10 s; steady-state offset ~= drift_ppm / RATE_GAIN samples (~17 ms at 0.17%).
const TARGET:usize=4*BLOCK;
const RATE_GAIN:f64=2.0;        // ppm per sample of queue error
const ERROR_SMOOTHING:f64=0.05; // per 20 ms frame
struct Rx { queue:AudioQueue, last:Option<Instant>, samples:u64, malformed:u64, connected:bool, streaming:bool, idle_samples:u64, primed:bool, epoch:u64, source_epoch:u64, rate_start:Option<Instant>, rate_samples:u64, resample_clips:u64, rate_ppm:i32, queue_error:f64, frames:u32,
    /// Dial last reported by the radio (FA reply), and a tuning request waiting for the radio worker.
    radio_hz:Option<u64>, tune:Option<u64> }
impl Rx {
    fn new()->Self { Self {queue:AudioQueue::new(MAX_QUEUE),last:None,samples:0,malformed:0,connected:false,streaming:false,idle_samples:0,primed:false,epoch:0,source_epoch:0,rate_start:None,rate_samples:0,resample_clips:0,rate_ppm:0,queue_error:0.0,frames:0,radio_hz:None,tune:None} }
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
    fn observed_rate(&self)->Option<f64> {
        let (start,last)=(self.rate_start?,self.last?);
        let duration=last.saturating_duration_since(start).as_secs_f64();
        if duration>=5.0 && last.elapsed()<Duration::from_millis(500) { Some(self.rate_samples as f64/duration) } else { None }
    }
}
struct Options { port:Option<String>, simulate:bool, hz:u64, rate:u32, listen:u16, framing:Framing, seconds:Option<u64>, capture:Option<String>, stop_bits:u8 }
fn parse(args:impl Iterator<Item=String>)->Result<Options> {
    let mut o=Options {port:None,simulate:false,hz:0,rate:7812,listen:50001,framing:Framing::Strict,seconds:None,capture:None,stop_bits:1};
    let mut it=args;
    while let Some(key)=it.next() {
        match key.as_str() {
            "--simulate"=>o.simulate=true,
            "--strict"=>o.framing=Framing::Strict,
            "--legacy"=>o.framing=Framing::Legacy,
            "--stop-bits"=>o.stop_bits=it.next().ok_or("missing stop bits")?.parse()?,
            "--port"=>o.port=Some(it.next().ok_or("missing port")?),
            "--dial-hz"=>o.hz=it.next().ok_or("missing dial")?.parse()?,
            "--rx-rate"=>o.rate=it.next().ok_or("missing rate")?.parse()?,
            "--listen"=>o.listen=it.next().ok_or("missing listen port")?.parse()?,
            "--seconds"=>o.seconds=Some(it.next().ok_or("missing seconds")?.parse()?),
            "--capture"=>o.capture=Some(it.next().ok_or("missing capture path")?),
            _=>return Err(format!("unknown argument {key}").into()),
        }
    }
    if o.simulate==o.port.is_some() || !(100_000..=60_000_000).contains(&o.hz) ||
        !(7000..=9000).contains(&o.rate) || o.listen==0 || o.seconds==Some(0) || !matches!(o.stop_bits,1|2) || (o.simulate && o.capture.is_some()) {
        return Err("choose exactly one of --simulate or --port DEVICE, provide --dial-hz, valid RX rate and port".into());
    }
    Ok(o)
}
fn stopped(stop:&AtomicBool)->bool { stop.load(Ordering::Relaxed) }
/// Dial from an FA reply ("FA00014074000;"), if it is one.
fn fa_hz(reply:&[u8])->Option<u64> {
    let digits=reply.strip_prefix(b"FA")?.strip_suffix(b";")?;
    if digits.len()!=11 || !digits.iter().all(u8::is_ascii_digit) { return None; }
    std::str::from_utf8(digits).ok()?.parse().ok()
}
/// Set-and-query command for a tuning request: the radio does not answer FAn; the FA; query confirms the result.
fn tune_command(hz:u64)->Vec<u8> { format!(";FA{hz:011};FA;").into_bytes() }
fn push_audio(shared:&Mutex<Rx>, resample:&mut Resampler, bytes:&[u8]) {
    let mut rx=shared.lock().expect("RX mutex");
    if bytes.is_empty() { return; }
    let now=Instant::now();
    if rx.last.is_none_or(|t|now.saturating_duration_since(t)>Duration::from_millis(500)) {
        rx.queue.clear(); rx.primed=false; resample.reset(); rx.rate_start=Some(now); rx.rate_samples=0;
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
    rx.samples+=bytes.len() as u64;
    rx.last=Some(now);
}
fn serial_rx(port:&str,rate:u32,framing:Framing,shared:&Mutex<Rx>,stop:&AtomicBool,capture_path:Option<String>,stop_bits:u8)->Result<()> {
    let mut capture=match capture_path { Some(p)=>Some(Capture::new(std::io::BufWriter::new(std::fs::OpenOptions::new().write(true).create_new(true).open(p)?),MAX_CAPTURE)),None=>None };
    // The serialport API cannot guarantee glitch-free RTS during open. The radio
    // must be physically safe before connecting; this engine has no PTT command.
    let mut serial=serialport::new(port,115200).stop_bits(if stop_bits==2 {serialport::StopBits::Two}else{serialport::StopBits::One})
        .flow_control(serialport::FlowControl::None).dtr_on_open(true)
        .timeout(Duration::from_millis(100)).open()?;
    serial.write_request_to_send(false)?;
    serial.write_data_terminal_ready(true)?;
    for _ in 0..30 { if stopped(stop) { return Ok(()); } thread::sleep(Duration::from_millis(100)); }
    // Manually configure USB and dial on radio. Do not change frequency/mode or EEPROM.
    let operation=(|| -> Result<()> {
    serial.write_all(b";UA2;FA;")?;   // start streaming; read the actual dial
    shared.lock().unwrap().connected=true;
    let mut parser=Parser::new(framing);
    let mut resample=Resampler::new(rate,48000).ok_or("invalid RX rate")?;
    let mut buf=[0u8;512];
    let mut last_retry=Instant::now();
    let mut retries=0u8;
    while !stopped(stop) {
        match serial.read(&mut buf) {
            Ok(0)=>thread::sleep(Duration::from_millis(1)),
            Ok(n)=>{
              if let Some(c)=capture.as_mut() { c.append(&buf[..n])?; }
              for event in parser.feed(&buf[..n],false) {
                match event {
                    Event::Audio(a)=>push_audio(shared,&mut resample,&a),
                    Event::Cat(c)=>if let Some(hz)=fa_hz(&c) { shared.lock().unwrap().radio_hz=Some(hz); },
                    Event::Malformed=>shared.lock().unwrap().malformed+=1,
                }
              }
            },
            Err(e) if e.kind()==io::ErrorKind::TimedOut || e.kind()==io::ErrorKind::Interrupted=>{},
            Err(e)=>return Err(e.into()),
        }
        // This thread is the radio port's only writer; tuning requests from the TCI client come through Rx.
        let tune=shared.lock().unwrap().tune.take();
        if let Some(hz)=tune { serial.write_all(&tune_command(hz))?; }
        let stale=shared.lock().unwrap().last.map_or(true,|t|t.elapsed()>Duration::from_secs(2));
        if !stale { retries=0; }
        if stale && last_retry.elapsed()>Duration::from_secs(3u64 << retries.min(3)) {
            if retries>=5 { return Err("No usable RX audio after bounded retries; check firmware, USB and settings".into()); }
            parser.reset();
            serial.write_all(b";UA2;")?;
            retries+=1;
            last_retry=Instant::now();
        }
    }
    Ok(())
    })();
    // Attempt stream cleanup even on read/capture/retry errors. No RF-off claim.
    let cleanup=serial.write_all(b";UA0;");
    if let Err(ref e)=cleanup { eprintln!("RX stream stop failed: {e}"); }
    let capture_result=if let Some(c)=capture {
        let count=c.len(); let result=c.into_inner().flush(); println!("Captured {count} raw bytes"); result
    } else { Ok(()) };
    operation?;
    cleanup?;
    capture_result?;
    Ok(())
}
fn simulated(rate:u32,shared:&Mutex<Rx>,stop:&AtomicBool) {
    let mut r=Resampler::new(rate,48000).unwrap();
    let mut cursor=0u64;
    let start=Instant::now();
    { let mut rx=shared.lock().unwrap(); rx.connected=true; rx.radio_hz=None; }
    while !stopped(stop) {
        let expected=(start.elapsed().as_secs_f64()*rate as f64) as u64;
        { let mut rx=shared.lock().unwrap(); if let Some(hz)=rx.tune.take() { rx.radio_hz=Some(hz); } }  // simulated radio tunes at once
        let n=expected.saturating_sub(cursor).min(512);
        if n>0 {
            let samples:Vec<u8>=(cursor..cursor+n).map(|i|(128.0+48.0*(std::f64::consts::TAU*1000.0*i as f64/rate as f64).sin()) as u8).collect();
            push_audio(shared,&mut r,&samples); cursor+=n;
        }
        thread::sleep(Duration::from_millis(5));
    }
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
        self.inner.set_read_timeout(Some(Self::remaining(self.read_until)?))?;
        let limit=self.handshake_left.unwrap_or(usize::MAX).min(buf.len());
        if limit==0 && !buf.is_empty() {return Err(io::Error::new(io::ErrorKind::InvalidData,"handshake byte limit exceeded"));}
        let n=self.inner.read(&mut buf[..limit])?;
        if let Some(left)=&mut self.handshake_left {*left-=n;}
        Ok(n)
    }
}
impl Write for BudgetSocket {
    fn write(&mut self,buf:&[u8])->io::Result<usize> {
        self.inner.set_write_timeout(Some(Self::remaining(self.write_until)?))?;
        self.inner.write(buf)
    }
    fn flush(&mut self)->io::Result<()> { self.inner.flush() }
}

struct SessionCleanup<'a>(&'a Mutex<Rx>);
impl Drop for SessionCleanup<'_> {
    fn drop(&mut self) { if let Ok(mut rx)=self.0.lock() { rx.set_streaming(false); } }
}
fn serve_client(stream:TcpStream,hz:u64,shared:&Mutex<Rx>,stop:&AtomicBool)->Result<()> {
    let _cleanup=SessionCleanup(shared);
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_millis(250)))?;
    stream.set_nodelay(true)?;
    let cfg=WebSocketConfig::default().read_buffer_size(8192).write_buffer_size(0).max_write_buffer_size(32768).max_message_size(Some(4096)).max_frame_size(Some(4096));
    let mut ws=accept_hdr_with_config(BudgetSocket::new(stream,Duration::from_secs(2)),|req:&Request,response:Response| {
        if req.headers().contains_key("origin") {
            let err=tungstenite::http::Response::builder().status(403).body(Some("Browser origin refused".into())).unwrap();
            Err(err)
        } else { Ok(response) }
    },Some(cfg)).map_err(|e|format!("handshake: {e}"))?;
    ws.get_mut().handshake_left=None;
    ws.get_mut().arm(Duration::from_millis(5),Duration::from_millis(250));
    let mut s=Session::new(hz);
    { let mut rx=shared.lock().unwrap(); rx.set_streaming(false); if let Some(r)=rx.radio_hz { s.hz=r; } }
    let mut pending_tune:Option<(u64,Instant)>=None;
    for msg in s.initial() { ws.send(Message::Text(msg.into()))?; }
    let mut deadline=Instant::now();
    while !stopped(stop) {
        ws.get_mut().arm(Duration::from_millis(5),Duration::from_millis(250));
        match ws.read() {
            Ok(Message::Text(msg))=>{
                let old_epoch=s.epoch;
                let replies=s.commands(msg.as_str());
                if old_epoch != s.epoch {
                    let mut rx=shared.lock().unwrap(); rx.set_streaming(s.streaming);
                    deadline=Instant::now();
                }
                if let Some(want)=s.tune_request.take() {
                    let mut rx=shared.lock().unwrap(); rx.tune=Some(want); rx.radio_hz=None;   // stale until FA reply
                    pending_tune=Some((want,Instant::now()));
                }
                // Commit the stream state before acknowledging it to the client.
                for reply in replies { ws.send(Message::Text(reply.into()))?; }
            },
            Ok(Message::Close(_))=>break,
            Ok(_)=>{},
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(),io::ErrorKind::TimedOut|io::ErrorKind::WouldBlock)=>{},
            Err(tungstenite::Error::ConnectionClosed)=>break,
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
        let now=Instant::now();
        if now>=deadline {
            if s.streaming { let frame=shared.lock().unwrap().frame(); ws.send(Message::Binary(frame.into()))?; }
            else { shared.lock().unwrap().queue.clear(); }
            deadline+=Duration::from_millis(20);
            if deadline<now { deadline=now+Duration::from_millis(20); shared.lock().unwrap().primed=false; }
        }
    }
    ws.get_mut().arm(Duration::from_millis(5),Duration::from_millis(100));
    let _=ws.close(None);
    Ok(())
}
fn run(o:Options)->Result<()> {
    let listener=TcpListener::bind(("127.0.0.1",o.listen))?;
    listener.set_nonblocking(true)?;
    let shared=Arc::new(Mutex::new(Rx::new()));
    let stop=Arc::new(AtomicBool::new(false));
    let sig=stop.clone();
    ctrlc::set_handler(move||sig.store(true,Ordering::Relaxed))?;
    let (worker_shared,worker_stop)=(shared.clone(),stop.clone());
    let port=o.port.clone(); let rate=o.rate; let framing=o.framing; let capture=o.capture; let stop_bits=o.stop_bits;
    let worker=thread::spawn(move|| {
        let result=if let Some(p)=port {
            serial_rx(&p,rate,framing,&worker_shared,&worker_stop,capture,stop_bits)
        } else { simulated(rate,&worker_shared,&worker_stop); Ok(()) };
        if let Err(ref e)=result { eprintln!("Radio transport failed: {e}"); worker_stop.store(true,Ordering::Relaxed); }
        let mut rx=worker_shared.lock().unwrap(); rx.connected=false; rx.queue.clear(); rx.last=None;
        result
    });
    println!("RX-only TCI lab: ws://127.0.0.1:{}; dial metadata {} Hz; {}",o.listen,o.hz,if o.simulate {"SIMULATED TONE"} else {"PHYSICAL RADIO"});
    let started=Instant::now();
    let status_shared=shared.clone(); let status_stop=stop.clone();
    let status_worker=thread::spawn(move|| {
        while !stopped(&status_stop) {
            let line={ let rx=status_shared.lock().unwrap();
              let fresh=rx.last.map_or(false,|t|t.elapsed()<Duration::from_millis(500));
              format!("RX connected={} fresh={} streaming={} input_samples={} idle_samples={} malformed={} queue={} dropped={} missing={} prefill_silence={} resample_clips={} rate_trim_ppm={} radio_dial_hz={} observed_hz={}",rx.connected,fresh,rx.streaming,rx.samples,rx.idle_samples,rx.malformed,rx.queue.len(),rx.queue.dropped,rx.queue.missing,rx.queue.waiting,rx.resample_clips,rx.rate_ppm,rx.radio_hz.map_or("unknown".to_string(),|h|h.to_string()),rx.observed_rate().map_or("unknown".to_string(),|v|format!("{v:.2}"))) };
            println!("{line}");
            for _ in 0..10 { if stopped(&status_stop) {break;} thread::sleep(Duration::from_millis(100)); }
        }
    });
    // Time limit is managed independently so a connected client cannot defeat it.
    let timer=o.seconds.map(|secs| { let stop=stop.clone(); thread::spawn(move|| { while !stopped(&stop) && started.elapsed()<Duration::from_secs(secs) { thread::sleep(Duration::from_millis(50)); } stop.store(true,Ordering::Relaxed); }) });
    while !stopped(&stop) {
        match listener.accept() {
            Ok((stream,_))=>if let Err(e)=serve_client(stream,o.hz,&shared,&stop) { eprintln!("TCI client: {e}"); },
            Err(e) if e.kind()==io::ErrorKind::WouldBlock=>thread::sleep(Duration::from_millis(20)),
            Err(e)=>{ eprintln!("Listener failed: {e}"); stop.store(true,Ordering::Relaxed); }
        }

    }
    stop.store(true,Ordering::Relaxed);
    let result=worker.join().map_err(|_|"radio worker panicked")?;
    if let Some(t)=timer { let _=t.join(); }
    status_worker.join().map_err(|_|"status worker panicked")?;
    result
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
    if args==["--list"] {
        for p in serialport::available_ports()? { println!("{} {:?}",p.port_name,p.port_type); }
        return Ok(());
    }
    if args.is_empty() || args==["--help"] {
        println!("Experimental RECEIVE-ONLY engine. No hardware TX command path.\n  --list\n  --simulate --dial-hz 7038600 [--seconds 10]\n  --port DEVICE --dial-hz HZ [--legacy] [--stop-bits 1|2] [--rx-rate HZ] [--listen PORT] [--capture NEWFILE]\n  --replay CAPTURE NEW.wav RATE [--legacy]\nSet actual radio manually. No hardware interlock. Ctrl+C stops.");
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
            serve_client(stream,7038600,&radio,&flag)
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
        let server=thread::spawn(move|| { let (st,_)=listener.accept().unwrap(); serve_client(st,7_038_600,&radio,&flag) });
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
            serve_client(socket,7038600,&Mutex::new(Rx::new()),&AtomicBool::new(false))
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
