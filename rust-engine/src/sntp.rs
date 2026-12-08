//! Minimal SNTP (RFC 4330) client for the app's clock check. FT8 and WSPR need the Mac's clock within about a
//! second of UTC; this measures the offset against a time server without changing anything.
use std::net::{ToSocketAddrs,UdpSocket};
use std::time::{Duration,SystemTime,UNIX_EPOCH};

const NTP_UNIX_OFFSET:f64=2_208_988_800.0;

fn to_ntp(t:f64)->[u8;8] {
    let secs=t+NTP_UNIX_OFFSET;
    let whole=secs.floor();
    let mut out=[0u8;8];
    out[..4].copy_from_slice(&(whole as u64 as u32).to_be_bytes());
    out[4..].copy_from_slice(&(((secs-whole)*4_294_967_296.0) as u64 as u32).to_be_bytes());
    out
}
fn from_ntp(b:&[u8])->f64 {
    let s=f64::from(u32::from_be_bytes(b[..4].try_into().unwrap()));
    let f=f64::from(u32::from_be_bytes(b[4..8].try_into().unwrap()))/4_294_967_296.0;
    s+f-NTP_UNIX_OFFSET
}
pub fn now()->f64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_secs_f64()).unwrap_or(0.0) }

/// Result of one query: how far the local clock is from the server (positive = local clock is behind), and the round trip.
#[derive(Debug,Clone,Copy,PartialEq)]
pub struct Offset { pub offset_s:f64, pub rtt_s:f64, pub stratum:u8 }

/// Validate a server reply to a request sent at `t1`, received at `t4` (both local Unix seconds).
pub fn evaluate(reply:&[u8],t1_sent:&[u8;8],t1:f64,t4:f64)->Result<Offset,String> {
    if reply.len()<48 { return Err("short reply".into()); }
    let mode=reply[0]&7; let stratum=reply[1];
    if mode!=4 && mode!=5 { return Err(format!("unexpected mode {mode}")); }
    if stratum==0 { return Err("server refused (kiss-of-death)".into()); }
    if reply[24..32]!=t1_sent[..] { return Err("reply does not match the request".into()); }
    let (t2,t3)=(from_ntp(&reply[32..40]),from_ntp(&reply[40..48]));
    if t3<t2 { return Err("server timestamps out of order".into()); }
    Ok(Offset{offset_s:((t2-t1)+(t3-t4))/2.0, rtt_s:((t4-t1)-(t3-t2)).max(0.0), stratum})
}

pub fn query(server:&str,timeout:Duration)->Result<Offset,String> {
    let addr=(server,123).to_socket_addrs().map_err(|e|format!("{server}: {e}"))?.next().ok_or("no address")?;
    let sock=UdpSocket::bind(if addr.is_ipv4() {"0.0.0.0:0"} else {"[::]:0"}).map_err(|e|e.to_string())?;
    sock.set_read_timeout(Some(timeout)).map_err(|e|e.to_string())?;
    let mut req=[0u8;48]; req[0]=0x1b;   // LI 0, version 3, client
    let t1=now(); let stamp=to_ntp(t1); req[40..48].copy_from_slice(&stamp);
    sock.send_to(&req,addr).map_err(|e|e.to_string())?;
    let mut buf=[0u8;512];
    loop {
        let (n,from)=sock.recv_from(&mut buf).map_err(|e|format!("no reply from {server}: {e}"))?;
        let t4=now();
        if from.ip()!=addr.ip() { continue; }
        return evaluate(&buf[..n],&stamp,t1,t4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reply_for(req:&[u8],t2:f64,t3:f64,stratum:u8)->Vec<u8> {
        let mut r=vec![0u8;48]; r[0]=0x24; r[1]=stratum;
        r[24..32].copy_from_slice(&req[40..48]); r[32..40].copy_from_slice(&to_ntp(t2)); r[40..48].copy_from_slice(&to_ntp(t3)); r
    }
    #[test] fn offset_and_round_trip_arithmetic() {
        let t1=1_700_000_000.0; let stamp=to_ntp(t1); let mut req=[0u8;48]; req[40..48].copy_from_slice(&stamp);
        // server clock 2.5 s ahead, 40 ms each way, 1 ms processing
        let r=reply_for(&req,t1+0.040+2.5,t1+0.041+2.5,2);
        let o=evaluate(&r,&stamp,t1,t1+0.081).unwrap();
        assert!((o.offset_s-2.5).abs()<1e-3,"{o:?}"); assert!((o.rtt_s-0.080).abs()<1e-3,"{o:?}");
        assert!((from_ntp(&to_ntp(t1))-t1).abs()<1e-6);
    }
    #[test] fn bad_replies_are_rejected() {
        let t1=1_700_000_000.0; let stamp=to_ntp(t1); let mut req=[0u8;48]; req[40..48].copy_from_slice(&stamp);
        assert!(evaluate(&reply_for(&req,t1,t1,0),&stamp,t1,t1).unwrap_err().contains("kiss"));
        let mut other=reply_for(&req,t1,t1,2); other[24]^=1;
        assert!(evaluate(&other,&stamp,t1,t1).unwrap_err().contains("match"));
        assert!(evaluate(&[0u8;20],&stamp,t1,t1).is_err());
        let mut client=reply_for(&req,t1,t1,2); client[0]=0x23;
        assert!(evaluate(&client,&stamp,t1,t1).is_err());
    }
    #[test] fn query_against_a_local_server() {
        let server=UdpSocket::bind("127.0.0.1:0").unwrap(); let port=server.local_addr().unwrap().port();
        let h=std::thread::spawn(move||{ let mut b=[0u8;48]; let (_,from)=server.recv_from(&mut b).unwrap(); let t=now()-1.25; server.send_to(&reply_for(&b,t,t,1),from).unwrap(); });
        // query() always uses port 123; exercise the same path through evaluate with a socket on the test port.
        let sock=UdpSocket::bind("127.0.0.1:0").unwrap(); sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut req=[0u8;48]; req[0]=0x1b; let t1=now(); let stamp=to_ntp(t1); req[40..48].copy_from_slice(&stamp);
        sock.send_to(&req,("127.0.0.1",port)).unwrap();
        let mut buf=[0u8;64]; let (n,_)=sock.recv_from(&mut buf).unwrap();
        let o=evaluate(&buf[..n],&stamp,t1,now()).unwrap();
        assert!((o.offset_s+1.25).abs()<0.05,"{o:?}");
        h.join().unwrap();
    }
}
