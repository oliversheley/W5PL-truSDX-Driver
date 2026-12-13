//! A small Hamlib `rigctld`-compatible server protocol, so loggers, JS8Call and other Hamlib programs can read and
//! set the radio's frequency through BierWave (Hamlib rig model 2, "NET rigctl", host 127.0.0.1:4532).
//! Line-based: one command per line, short (`f`) or long (`\get_freq`) names, answers as rigctld prints them.
//! PTT (`T 1`) keys only when the engine has transmit audio for it: a program playing into the BierWave TX sound
//! device, captured by the app. Otherwise it is refused, so Hamlib can never key a silent carrier.
//! Responses were matched against Hamlib 4.5.5's own rigctld and are checked with its rigctl client in tests/.

/// What the protocol needs from the engine.
pub trait Rig {
    /// Dial frequency the radio last reported.
    fn freq(&self)->Option<u64>;
    /// Ask the radio to tune; Err with a Hamlib error code if refused.
    fn tune(&mut self,hz:u64)->Result<(),i32>;
    /// Whether the radio is transmitting (for `t`).
    fn transmitting(&self)->bool;
    /// The mode name last set by this client: USB or PKTUSB (both are the radio's USB; Hamlib clients set to
    /// Data/Pkt expect to read back what they set).
    fn mode(&self)->&'static str;
    fn set_mode(&mut self,mode:&'static str);
    /// Key or un-key for a Hamlib program; Err with a Hamlib error code if refused.
    fn set_ptt(&mut self,on:bool)->Result<(),i32>;
}
/// True for a line from a web browser (an HTTP request sent to this port by a web page). The connection is closed:
/// a page must not be able to retune the radio by posting "F 7300000" as a request body.
pub fn looks_like_http(line:&str)->bool {
    let l=line.trim_start();
    ["GET ","POST ","PUT ","HEAD ","OPTIONS ","DELETE ","PATCH ","CONNECT "].iter().any(|m|l.starts_with(m))
        || l.contains("HTTP/1.") || l.contains("HTTP/2") || l.to_ascii_lowercase().starts_with("host:")
        || l.to_ascii_lowercase().starts_with("origin:") || header_form(l)
}
/// "Name: value", the form of every HTTP header line. No rigctl command looks like that.
fn header_form(l:&str)->bool {
    let Some((name,rest))=l.split_once(':') else { return false };
    !name.is_empty() && name.bytes().all(|b|b.is_ascii_alphanumeric()||b"!#$%&'*+.^_`|~-".contains(&b)) && rest.starts_with([' ','\t'])
}
/// Longest command line accepted; a longer one is dropped whole, never cut short and run.
pub const MAX_LINE:usize=256;
/// Hamlib error codes used here.
pub const RIG_EINVAL:i32=-1;
pub const RIG_ENAVAIL:i32=-11;
pub const RIG_EIO:i32=-6;

/// Hamlib mode bits offered: USB 0x4 and PKTUSB 0x400 (the radio's USB either way; the only modes it accepts).
const MODES:&str="0x404";
fn dump_state()->String {
    let range=format!("100000.000000 60000000.000000 {MODES} -1 -1 0x1 0x0\n");
    let tx=format!("100000.000000 60000000.000000 {MODES} 100 5000 0x1 0x0\n");
    let end="0 0 0 0 0 0 0\n";
    [
        "1\n2\n0\n", &range, end, &tx, end,
        &format!("{MODES} 1\n"), "0 0\n",
        "0x404 2400\n", "0 0\n",
        "0\n0\n0\n0\n", "\n\n",
        "0x0\n0x0\n0x0\n0x0\n0x0\n0x0\n",
        "vfo_ops=0x0\nptt_type=0x1\ntargetable_vfo=0x0\nhas_set_vfo=0\nhas_get_vfo=1\nhas_set_freq=1\nhas_get_freq=1\n",
        "has_set_conf=0\nhas_get_conf=0\nhas_power2mW=0\nhas_mW2power=0\ntimeout=0\nrig_model=2\n",
        concat!("rigctld_version=BierWave engine ",env!("CARGO_PKG_VERSION"),"\n"), "done\n",
    ].concat()
}
fn rprt(code:i32)->String { format!("RPRT {code}\n") }

/// Answer one command line. Returns the reply text and whether the client asked to close.
pub fn respond(line:&str,rig:&mut impl Rig)->(String,bool) {
    let line=line.trim();
    // Extended-response prefixes (+ ; | ,) are accepted and answered in the plain form, which Hamlib clients read too.
    let line=line.trim_start_matches(['+',';','|',',']);
    let mut words=line.split_whitespace();
    let Some(cmd)=words.next() else { return (String::new(),false) };
    let args:Vec<&str>=words.collect();
    let reply=match cmd {
        "q"|"Q"|"\\quit"=>return (String::new(),true),
        "\\chk_vfo"=>"0\n".into(),
        "\\dump_state"=>dump_state(),
        "\\get_powerstat"=>"1\n".into(),
        "f"|"\\get_freq"=>match rig.freq() { Some(hz)=>format!("{hz}\n"), None=>rprt(RIG_EIO) },
        "F"|"\\set_freq"=>{
            let hz=args.first().and_then(|a|a.parse::<f64>().ok()).filter(|v|v.is_finite());
            match hz.map(|v|v.round() as u64) {
                Some(hz) if (100_000..=60_000_000).contains(&hz)=>rprt(match rig.tune(hz) { Ok(())=>0, Err(c)=>c }),
                _=>rprt(RIG_EINVAL),
            }
        },
        "m"|"\\get_mode"=>format!("{}\n2400\n",rig.mode()),
        "M"|"\\set_mode"=>match args.first() {
            Some(&"USB")=>{ rig.set_mode("USB"); rprt(0) },
            Some(&"PKTUSB")=>{ rig.set_mode("PKTUSB"); rprt(0) },
            Some(_)=>rprt(RIG_ENAVAIL), None=>rprt(RIG_EINVAL),
        },
        "v"|"\\get_vfo"=>"VFOA\n".into(),
        "V"|"\\set_vfo"=>match args.first() { Some(&"VFOA")|Some(&"currVFO")|Some(&"Main")=>rprt(0), _=>rprt(RIG_ENAVAIL) },
        "t"|"\\get_ptt"=>format!("{}\n",u8::from(rig.transmitting())),
        "s"|"\\get_split_vfo"=>"0\nVFOA\n".into(),
        "S"|"\\set_split_vfo"=>match args.first() { Some(&"0")=>rprt(0), _=>rprt(RIG_ENAVAIL) },
        // Hamlib PTT values: 0 off, 1 on, 2 on (mic), 3 on (data).
        "T"|"\\set_ptt"=>match args.first().and_then(|a|a.parse::<u8>().ok()) {
            Some(0)=>rprt(match rig.set_ptt(false) { Ok(())=>0, Err(c)=>c }),
            Some(1..=3)=>rprt(match rig.set_ptt(true) { Ok(())=>0, Err(c)=>c }),
            _=>rprt(RIG_EINVAL),
        },
        _=>rprt(RIG_ENAVAIL),
    };
    (reply,false)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fake { hz:Option<u64>, tx:bool, tuned:Vec<u64>, refuse:bool, mode:&'static str }
    impl Rig for Fake {
        fn freq(&self)->Option<u64> { self.hz }
        fn tune(&mut self,hz:u64)->Result<(),i32> { if self.refuse { return Err(RIG_ENAVAIL); } self.tuned.push(hz); self.hz=Some(hz); Ok(()) }
        fn transmitting(&self)->bool { self.tx }
        fn mode(&self)->&'static str { self.mode }
        fn set_mode(&mut self,m:&'static str) { self.mode=m; }
        fn set_ptt(&mut self,on:bool)->Result<(),i32> { if self.refuse && on { return Err(RIG_ENAVAIL); } self.tx=on; Ok(()) }
    }
    fn fake()->Fake { Fake{hz:Some(7_074_000),tx:false,tuned:vec![],refuse:false,mode:"USB"} }
    #[test] fn data_mode_reads_back_and_browsers_are_recognised() {
        let mut r=fake();
        assert_eq!(respond("M PKTUSB 2400",&mut r).0,"RPRT 0\n"); assert_eq!(respond("m",&mut r).0,"PKTUSB\n2400\n");
        for l in ["POST / HTTP/1.1","GET /x HTTP/1.1","Host: 127.0.0.1:4532","Origin: https://evil.example","Content-Type: text/plain","Accept: */*"] { assert!(looks_like_http(l),"{l}"); }
        for l in ["F 7074000","f","\\dump_state","M USB 2400"] { assert!(!looks_like_http(l),"{l}"); }
    }
    #[test] fn answers_like_rigctld() {
        let mut r=fake();
        assert_eq!(respond("f",&mut r).0,"7074000\n");
        assert_eq!(respond("\\get_freq",&mut r).0,"7074000\n");
        assert_eq!(respond("F 14074000.000000",&mut r).0,"RPRT 0\n"); assert_eq!(r.tuned,[14_074_000]);
        assert_eq!(respond("F 5",&mut r).0,"RPRT -1\n");
        assert_eq!(respond("F",&mut r).0,"RPRT -1\n");
        assert_eq!(respond("m",&mut r).0,"USB\n2400\n");
        assert_eq!(respond("M LSB 2400",&mut r).0,"RPRT -11\n");
        assert_eq!(respond("t",&mut r).0,"0\n");
        assert_eq!(respond("T 1",&mut r).0,"RPRT 0\n"); assert_eq!(respond("t",&mut r).0,"1\n");
        assert_eq!(respond("T 0",&mut r).0,"RPRT 0\n"); assert_eq!(respond("t",&mut r).0,"0\n");
        assert_eq!(respond("T 3",&mut r).0,"RPRT 0\n"); respond("T 0",&mut r);
        assert_eq!(respond("T x",&mut r).0,"RPRT -1\n");
        assert_eq!(respond("+f",&mut r).0,"14074000\n");
        assert_eq!(respond("nonsense",&mut r).0,"RPRT -11\n");
        assert!(respond("q",&mut r).1);
        assert_eq!(respond("   ",&mut r),(String::new(),false));
    }
    #[test] fn reports_refusals_and_unknown_dial() {
        let mut r=Fake{hz:None,refuse:true,..fake()};
        assert_eq!(respond("f",&mut r).0,"RPRT -6\n");
        assert_eq!(respond("F 7074000",&mut r).0,"RPRT -11\n");
        assert_eq!(respond("T 1",&mut r).0,"RPRT -11\n");   // the engine refused to key
    }
    #[test] fn dump_state_shape() {
        let d=dump_state();
        assert!(d.starts_with("1\n2\n0\n") && d.ends_with("done\n"));
        assert_eq!(d.matches("0 0 0 0 0 0 0\n").count(),2);
    }
}
