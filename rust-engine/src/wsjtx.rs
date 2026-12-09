//! WSJT-X UDP message protocol (NetworkMessage.hpp, schema 2/3), the feed GridTracker and JTAlert use.
//! Parses what WSJT-X sends (heartbeat, status, decodes, clear, QSO logged, close, WSPR decodes) into one-line JSON
//! for the macOS app, and encodes the few requests the app may send back (reply, halt TX, free text).
//! Qt QDataStream encoding: big-endian integers, bool as one byte, double as IEEE 754 big-endian,
//! strings as quint32 length + UTF-8 (0xffffffff = null), QTime as ms since midnight, QDateTime as Julian day + QTime + spec.
use crate::jsonl::{json_str,json_num};

pub const MAGIC:u32=0xadbc_cbda;
const SCHEMA:u32=2;

struct Reader<'a> { b:&'a [u8], p:usize }
impl<'a> Reader<'a> {
    fn take(&mut self,n:usize)->Option<&'a [u8]> { let s=self.b.get(self.p..self.p.checked_add(n)?)?; self.p+=n; Some(s) }
    fn u8(&mut self)->Option<u8> { Some(self.take(1)?[0]) }
    fn bool(&mut self)->Option<bool> { Some(self.u8()?!=0) }
    fn u32(&mut self)->Option<u32> { Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?)) }
    fn i32(&mut self)->Option<i32> { Some(i32::from_be_bytes(self.take(4)?.try_into().ok()?)) }
    fn u64(&mut self)->Option<u64> { Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?)) }
    fn i64(&mut self)->Option<i64> { Some(i64::from_be_bytes(self.take(8)?.try_into().ok()?)) }
    fn f64(&mut self)->Option<f64> { Some(f64::from_be_bytes(self.take(8)?.try_into().ok()?)) }
    fn utf8(&mut self)->Option<String> {
        let n=self.u32()?;
        if n==u32::MAX { return Some(String::new()); }
        if n>4096 { return None; }
        Some(String::from_utf8_lossy(self.take(n as usize)?).into_owned())
    }
    /// QDateTime as Unix seconds (UTC and local both treated as UTC; WSJT-X sends UTC).
    fn datetime(&mut self)->Option<Option<f64>> {
        let jd=self.i64()?; let ms=self.u32()?; let spec=self.u8()?;
        let offset=match spec { 2=>f64::from(self.i32()?), 3=>{ self.utf8()?; 0.0 }, _=>0.0 };
        if ms==u32::MAX || jd==0 { return Some(None); }
        Some(Some((jd-2_440_588) as f64*86_400.0+f64::from(ms)/1000.0-offset))
    }
}

/// One WSJT-X datagram as an app line (`TRUSDX_WSJTX_*`/`TRUSDX_DECODE`/...) plus the sender's id.
#[derive(Debug,PartialEq)]
pub struct Parsed { pub id:String, pub kind:u32, pub line:Option<String>,
    /// For a new (not replayed) decode: its audio offset in Hz and message, for the drift tracker.
    pub decode:Option<(u32,String)> }

pub fn parse(datagram:&[u8])->Option<Parsed> {
    let mut r=Reader{b:datagram,p:0};
    if r.u32()?!=MAGIC { return None; }
    let schema=r.u32()?; if !(1..=3).contains(&schema) { return None; }
    let kind=r.u32()?; let id=r.utf8()?;
    let idj=json_str(&id);
    let mut decode=None;
    let line=match kind {
        0=>{ let max=r.u32()?; let version=r.utf8().unwrap_or_default(); let revision=r.utf8().unwrap_or_default();
             Some(format!("TRUSDX_WSJTX_HEARTBEAT {{\"id\":{idj},\"max_schema\":{max},\"version\":{},\"revision\":{}}}",json_str(&version),json_str(&revision))) },
        1=>{
            let dial=r.u64()?; let mode=r.utf8()?; let dx_call=r.utf8()?; let report=r.utf8()?; let tx_mode=r.utf8()?;
            let tx_enabled=r.bool()?; let transmitting=r.bool()?; let decoding=r.bool()?; let rx_df=r.u32()?; let tx_df=r.u32()?;
            let de_call=r.utf8()?; let de_grid=r.utf8()?; let dx_grid=r.utf8()?;
            let watchdog=r.bool().unwrap_or(false); let sub_mode=r.utf8().unwrap_or_default(); let fast=r.bool().unwrap_or(false);
            let _special=r.u8(); let _tolerance=r.u32(); let period=r.u32().unwrap_or(0);
            let config=r.utf8().unwrap_or_default(); let tx_message=r.utf8().unwrap_or_default();
            Some(format!(concat!("TRUSDX_WSJTX_STATUS {{\"id\":{},\"dial_hz\":{},\"mode\":{},\"dx_call\":{},\"report\":{},\"tx_mode\":{},",
                "\"tx_enabled\":{},\"transmitting\":{},\"decoding\":{},\"rx_df\":{},\"tx_df\":{},\"de_call\":{},\"de_grid\":{},\"dx_grid\":{},",
                "\"tx_watchdog\":{},\"sub_mode\":{},\"fast\":{},\"tr_period_s\":{},\"config\":{},\"tx_message\":{}}}"),
                idj,dial,json_str(&mode),json_str(&dx_call),json_str(&report),json_str(&tx_mode),tx_enabled,transmitting,decoding,rx_df,tx_df,
                json_str(&de_call),json_str(&de_grid),json_str(&dx_grid),watchdog,json_str(&sub_mode),fast,
                if period==u32::MAX {0} else {period},json_str(&config),json_str(&tx_message)))
        },
        2=>{
            let new=r.bool()?; let time=r.u32()?; let snr=r.i32()?; let dt=r.f64()?; let df=r.u32()?;
            let mode=r.utf8()?; let message=r.utf8()?; let low=r.bool().unwrap_or(false); let off_air=r.bool().unwrap_or(false);
            if new && !off_air { decode=Some((df,message.clone())); }
            Some(format!("TRUSDX_DECODE {{\"id\":{idj},\"new\":{new},\"time_ms\":{time},\"snr\":{snr},\"dt\":{},\"df\":{df},\"mode\":{},\"message\":{},\"low_confidence\":{low},\"off_air\":{off_air}}}",
                json_num(dt),json_str(&mode),json_str(&message)))
        },
        3=>Some(format!("TRUSDX_WSJTX_CLEAR {{\"id\":{idj}}}")),
        5=>{
            let off=r.datetime()?; let dx_call=r.utf8()?; let dx_grid=r.utf8()?; let freq=r.u64()?; let mode=r.utf8()?;
            let sent=r.utf8()?; let rcvd=r.utf8()?; let power=r.utf8()?; let comments=r.utf8()?; let name=r.utf8()?;
            let on=r.datetime()?; let operator=r.utf8().unwrap_or_default(); let my_call=r.utf8().unwrap_or_default(); let my_grid=r.utf8().unwrap_or_default();
            let opt=|t:Option<f64>|t.map_or("null".to_string(),|v|format!("{v:.0}"));
            Some(format!(concat!("TRUSDX_QSO {{\"id\":{},\"time_off\":{},\"time_on\":{},\"dx_call\":{},\"dx_grid\":{},\"freq_hz\":{},\"mode\":{},",
                "\"rst_sent\":{},\"rst_rcvd\":{},\"tx_power\":{},\"comments\":{},\"name\":{},\"operator\":{},\"my_call\":{},\"my_grid\":{}}}"),
                idj,opt(off),opt(on),json_str(&dx_call),json_str(&dx_grid),freq,json_str(&mode),json_str(&sent),json_str(&rcvd),json_str(&power),
                json_str(&comments),json_str(&name),json_str(&operator),json_str(&my_call),json_str(&my_grid)))
        },
        6=>Some(format!("TRUSDX_WSJTX_CLOSE {{\"id\":{idj}}}")),
        10=>{
            let new=r.bool()?; let time=r.u32()?; let snr=r.i32()?; let dt=r.f64()?; let freq=r.u64()?; let drift=r.i32()?;
            let call=r.utf8()?; let grid=r.utf8()?; let power=r.i32()?; let off_air=r.bool().unwrap_or(false);
            Some(format!("TRUSDX_WSPR {{\"id\":{idj},\"new\":{new},\"time_ms\":{time},\"snr\":{snr},\"dt\":{},\"freq_hz\":{freq},\"drift\":{drift},\"call\":{},\"grid\":{},\"dbm\":{power},\"off_air\":{off_air}}}",
                json_num(dt),json_str(&call),json_str(&grid)))
        },
        _=>None,
    };
    Some(Parsed{id,kind,line,decode})
}

struct Writer(Vec<u8>);
impl Writer {
    fn new(kind:u32,id:&str)->Self { let mut w=Writer(Vec::new()); w.u32(MAGIC); w.u32(SCHEMA); w.u32(kind); w.utf8(id); w }
    fn u32(&mut self,v:u32) { self.0.extend(v.to_be_bytes()); }
    fn bool(&mut self,v:bool) { self.0.push(u8::from(v)); }
    fn utf8(&mut self,s:&str) { self.u32(s.len() as u32); self.0.extend(s.as_bytes()); }
}
/// Reply (type 4): as if the operator double-clicked that decode in WSJT-X. Fields must echo the decode.
pub struct ReplyTo<'a> { pub time_ms:u32, pub snr:i32, pub dt:f64, pub df:u32, pub mode:&'a str, pub message:&'a str, pub low_confidence:bool }
pub fn reply(id:&str,d:&ReplyTo)->Vec<u8> {
    let mut w=Writer::new(4,id); w.u32(d.time_ms); w.u32(d.snr as u32); w.0.extend(d.dt.to_be_bytes()); w.u32(d.df);
    w.utf8(d.mode); w.utf8(d.message); w.bool(d.low_confidence); w.0.push(0); w.0
}
/// Halt Tx (type 8). `auto_only` false stops a transmission in progress.
pub fn halt_tx(id:&str,auto_only:bool)->Vec<u8> { let mut w=Writer::new(8,id); w.bool(auto_only); w.0 }
/// Free Text (type 9): sets WSJT-X's free-text message; `send` also queues it for the next transmit period.
pub fn free_text(id:&str,text:&str,send:bool)->Vec<u8> { let mut w=Writer::new(9,id); w.utf8(text); w.bool(send); w.0 }
/// Configure (type 15) with only the mode set: switches WSJT-X to FT8, FT4, WSPR, JT65 and so on. Every other field
/// says "no change" (empty text, maximum quint32). WSJT-X may also move to its own default frequency for that mode.
pub fn configure_mode(id:&str,mode:&str)->Vec<u8> {
    let mut w=Writer::new(15,id);
    w.utf8(mode); w.u32(u32::MAX); w.utf8(""); w.bool(false); w.u32(u32::MAX); w.u32(u32::MAX); w.utf8(""); w.utf8(""); w.bool(false);
    w.0
}

#[cfg(test)]
mod tests {
    use super::*;
    fn head(kind:u32,id:&str)->Writer { Writer::new(kind,id) }
    #[test] fn decode_round_trip_and_escaping() {
        let mut w=head(2,"WSJT-X"); w.bool(true); w.u32(70_935_000); w.u32((-12i32) as u32); w.0.extend(0.2f64.to_be_bytes()); w.u32(1435);
        w.utf8("~"); w.utf8("CQ W5PL EM13 \"x\""); w.bool(false); w.bool(false);
        let p=parse(&w.0).unwrap();
        assert_eq!((p.id.as_str(),p.kind),("WSJT-X",2));
        assert_eq!(p.line.unwrap(),r#"TRUSDX_DECODE {"id":"WSJT-X","new":true,"time_ms":70935000,"snr":-12,"dt":0.2,"df":1435,"mode":"~","message":"CQ W5PL EM13 \"x\"","low_confidence":false,"off_air":false}"#);
    }
    #[test] fn status_with_and_without_newer_fields() {
        let mut w=head(1,"WSJT-X"); w.0.extend(14_074_000u64.to_be_bytes());
        for s in ["FT8","K1JT","-10","FT8"] { w.utf8(s); }
        w.bool(true); w.bool(false); w.bool(true); w.u32(1500); w.u32(1200);
        for s in ["W5PL","EM13","FN20"] { w.utf8(s); }
        let old=w.0.clone();
        w.bool(false); w.u32(u32::MAX); w.bool(false); w.0.push(0); w.u32(10); w.u32(15); w.utf8("Default"); w.utf8("K1JT W5PL EM13");
        let full=parse(&w.0).unwrap().line.unwrap();
        assert!(full.contains("\"dial_hz\":14074000") && full.contains("\"tr_period_s\":15") && full.contains("\"tx_message\":\"K1JT W5PL EM13\"") && full.contains("\"tx_enabled\":true"),"{full}");
        let short=parse(&old).unwrap().line.unwrap();   // older WSJT-X: trailing fields absent
        assert!(short.contains("\"de_grid\":\"EM13\"") && short.contains("\"tr_period_s\":0"),"{short}");
    }
    #[test] fn qso_logged_times_are_unix_seconds() {
        let mut w=head(5,"WSJT-X");
        // 2025-01-26 19:42:30 UTC = JD 2460702, 70950000 ms
        let dt=|w:&mut Writer,ms:u32|{ w.0.extend(2_460_702i64.to_be_bytes()); w.u32(ms); w.0.push(1); };
        dt(&mut w,70_950_000); for s in ["K1JT","FN20"] { w.utf8(s); } w.0.extend(14_074_000u64.to_be_bytes());
        for s in ["FT8","-10","-14","5","","Joe"] { w.utf8(s); } dt(&mut w,70_890_000); for s in ["","W5PL","EM13"] { w.utf8(s); }
        let l=parse(&w.0).unwrap().line.unwrap();
        assert!(l.contains("\"time_off\":1737920550") && l.contains("\"time_on\":1737920490") && l.contains("\"name\":\"Joe\""),"{l}");
    }
    #[test] fn garbage_and_truncation_are_rejected_not_panicking() {
        assert!(parse(&[]).is_none());
        assert!(parse(&[0,1,2,3,0,0,0,2,0,0,0,2]).is_none());
        let mut w=head(2,"WSJT-X"); w.bool(true); w.u32(1);
        for n in 0..w.0.len() { let _=parse(&w.0[..n]); }
        assert!(parse(&w.0).is_none(),"decode cut short");
        let mut huge=head(2,"x"); huge.u32(1); huge.u32(u32::MAX-1);
        assert!(parse(&huge.0).is_none());
        assert_eq!(parse(&head(99,"x").0).unwrap().line,None);   // unknown types are ignored
    }
    #[test] fn configure_changes_only_the_mode() {
        let m=configure_mode("WSJT-X","WSPR");
        let head:Vec<u8>=[MAGIC,SCHEMA,15,6].iter().flat_map(|v|v.to_be_bytes()).collect();
        assert_eq!(&m[..16],&head[..]); assert_eq!(&m[16..22],b"WSJT-X");
        let mut r=&m[22..];
        let mut take=|n:usize|{ let (a,b)=r.split_at(n); r=b; a.to_vec() };
        assert_eq!(take(4),4u32.to_be_bytes()); assert_eq!(take(4),b"WSPR");
        assert_eq!(take(4),u32::MAX.to_be_bytes());                 // tolerance: no change
        assert_eq!(take(4),0u32.to_be_bytes());                     // submode: empty
        assert_eq!(take(1),[0]);                                     // fast mode off
        assert_eq!(take(4),u32::MAX.to_be_bytes()); assert_eq!(take(4),u32::MAX.to_be_bytes());   // T/R period, Rx DF
        assert_eq!(take(4),0u32.to_be_bytes()); assert_eq!(take(4),0u32.to_be_bytes());           // DX call, grid
        assert_eq!(take(1),[0]); assert!(r.is_empty());
    }
    #[test] fn outgoing_messages_have_the_wsjtx_layout() {
        let r=reply("WSJT-X",&ReplyTo{time_ms:1000,snr:-5,dt:0.1,df:1706,mode:"~",message:"CQ WA9ABC EN50",low_confidence:false});
        assert_eq!(&r[..12],&[0xad,0xbc,0xcb,0xda,0,0,0,2,0,0,0,4]);
        assert_eq!(&r[12..22],b"\0\0\0\x06WSJT-X");
        assert_eq!(*r.last().unwrap(),0);   // no keyboard modifiers
        let h=halt_tx("WSJT-X",false); assert_eq!(h.len(),23); assert_eq!(h[22],0);
        let f=free_text("WSJT-X","CQ W5PL EM13",true); assert_eq!(*f.last().unwrap(),1);
    }
}
