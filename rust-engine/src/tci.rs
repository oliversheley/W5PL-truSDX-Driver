//! Experimental TCI subset. Tuning and push-to-talk requests are handed to the radio worker, which decides and
//! confirms; the session itself never claims a frequency or a transmit state the radio has not reached.
/// Dial range accepted for tuning (the (tr)uSDX covers 160-10 m; the CLI accepts the same range).
pub const MIN_HZ:u64=100_000;
pub const MAX_HZ:u64=60_000_000;
pub struct Session { pub hz: u64, pub streaming: bool, pub epoch:u64, pub tune_request:Option<u64>,
    /// Transmit is possible only when the engine was started with --tx (and a licence).
    pub tx_enabled:bool, pub transmitting:bool, pub ptt_request:Option<bool> }
fn return_current_dial(hz:u64)->Option<String> { Some(format!("vfo:0,0,{hz};")) }   // no retune while keyed
impl Session {
    pub fn new(hz: u64) -> Self { Self { hz, streaming: false, epoch:0, tune_request:None, tx_enabled:false, transmitting:false, ptt_request:None } }
    pub fn with_tx(hz:u64)->Self { Self { tx_enabled:true, ..Self::new(hz) } }
    pub fn initial(&self) -> Vec<String> {
        let hz=self.hz;
        vec!["protocol:truSDX-RX-Lab,2.0;".into(),"device:truSDX fixed RX;".into(),
            format!("receive_only:{};",!self.tx_enabled),"trx_count:1;".into(),"channels_count:1;".into(),"channel_count:1;".into(),
            format!("vfo_limits:{MIN_HZ},{MAX_HZ};"),"if_limits:-3000,3000;".into(),
            "modulations_list:usb;".into(),"modulation:0,usb;".into(),
            format!("dds:0,{hz};"),format!("vfo:0,0,{hz};"),"if:0,0,0;".into(),
            "split_enable:0,false;".into(),"trx:0,false;".into(),"rx_enable:0,true;".into(),
            format!("tx_enable:0,{};",self.tx_enabled),"audio_samplerate:48000;".into(),
            "audio_stream_sample_type:float32;".into(),"audio_stream_channels:2;".into(),
            "start;".into(),"ready;".into()]
    }
    pub fn commands(&mut self, msg:&str) -> Vec<String> {
        if msg.len()>4096 { return Vec::new(); }
        let mut replies=Vec::new();
        let lower=msg.to_ascii_lowercase();
        for cmd in lower.split_inclusive(';').filter_map(|s| s.strip_suffix(';')) {
            let (name,args)=cmd.trim().split_once(':').unwrap_or((cmd.trim(),""));
            let reply=match (name,args) {
                ("audio_start","0")=>{if !self.streaming {self.epoch=self.epoch.wrapping_add(1);} self.streaming=true;Some("audio_start:0;".into())},
                ("audio_stop","0")=>{if self.streaming {self.epoch=self.epoch.wrapping_add(1);} self.streaming=false;Some("audio_stop:0;".into())},
                // TCI 2.1: an unsupported set is answered with the current value. Every recognised read or set
                // for receiver 0 gets the unchanged fixed state; staying silent left clients waiting for their
                // timeout. Nothing here tunes, changes mode or enables TX.
                // A tuning request is answered once the radio reports its new dial (see main::serve_client), or
                // with the unchanged dial if it does not; the client must never be told a frequency the radio
                // has not confirmed.
                ("vfo",v) if v.starts_with("0,0,")=>{
                    if self.transmitting { return_current_dial(self.hz) } else {
                    match v[4..].parse::<u64>() {
                        Ok(hz) if (MIN_HZ..=MAX_HZ).contains(&hz) && hz!=self.hz=>{ self.tune_request=Some(hz); None },
                        _=>Some(format!("vfo:0,0,{};",self.hz)),
                    }}
                },
                ("vfo","0,0")=>Some(format!("vfo:0,0,{};",self.hz)),
                ("dds",v) if v=="0" || v.starts_with("0,")=>Some(format!("dds:0,{};",self.hz)),
                ("modulation",v) if v=="0" || v.starts_with("0,")=>Some("modulation:0,usb;".into()),
                // PTT: with --tx the radio worker keys or refuses and serve_client confirms; without it, refused.
                ("trx","0")=>Some(format!("trx:0,{};",self.transmitting)),
                ("trx",v) if v.starts_with("0,true")=>{ if self.tx_enabled { self.ptt_request=Some(true); None } else { Some("trx:0,false;".into()) } },
                ("trx",v) if v.starts_with("0,false")=>{ if self.transmitting || self.ptt_request==Some(true) { self.ptt_request=Some(false); None } else { Some("trx:0,false;".into()) } },
                ("trx",_)=>Some(format!("trx:0,{};",self.transmitting)),
                ("tx_enable",_)=>Some(format!("tx_enable:0,{};",self.tx_enabled)),
                ("split_enable",v) if v=="0" || v.starts_with("0,")=>Some("split_enable:0,false;".into()),
                ("rx_enable",v) if v=="0" || v.starts_with("0,")=>Some("rx_enable:0,true;".into()),
                ("audio_samplerate",_)=>Some("audio_samplerate:48000;".into()),
                ("audio_stream_sample_type",_)=>Some("audio_stream_sample_type:float32;".into()),
                ("audio_stream_channels",_)=>Some("audio_stream_channels:2;".into()),
                _=>None,
            };
            if let Some(r)=reply { replies.push(r); }
        }
        replies
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn refusal() {
        let mut s=Session::new(7038600);
        assert_eq!(s.commands("trx:0,true,tci;tx_enable:0,true;vfo:0,0,14074000;"),["trx:0,false;","tx_enable:0,false;"]);
        assert_eq!(s.hz,7038600);                         // unchanged until the radio confirms
        assert_eq!(s.tune_request,Some(14074000));
        s.tune_request=None;
        assert_eq!(s.commands("vfo:0,0,7038600;vfo:0,0,99;vfo:0,0,99999999999;vfo:0,0,abc;"),
            ["vfo:0,0,7038600;","vfo:0,0,7038600;","vfo:0,0,7038600;","vfo:0,0,7038600;"]);
        assert_eq!(s.tune_request,None);
        assert!(!s.streaming);
        assert!(s.commands("audio_start:0").is_empty());
        assert_eq!(s.commands("audio_start:0;"),["audio_start:0;"]);
        assert!(s.streaming);
        let epoch=s.epoch;
        s.commands("audio_stop:0;audio_start:0;");
        assert_eq!(s.epoch,epoch+2);
        assert!(s.initial().contains(&"channel_count:1;".into()));
    }
    #[test] fn ptt_only_with_tx_enabled() {
        let mut rx=Session::new(14_074_000);
        assert_eq!(rx.commands("trx:0,true;"),["trx:0,false;"]); assert_eq!(rx.ptt_request,None);
        assert!(rx.initial().contains(&"tx_enable:0,false;".into()));
        let mut tx=Session::with_tx(14_074_000);
        assert!(tx.initial().contains(&"tx_enable:0,true;".into()) && tx.initial().contains(&"receive_only:false;".into()));
        assert!(tx.commands("trx:0,true;").is_empty()); assert_eq!(tx.ptt_request,Some(true));  // answered after keying
        tx.ptt_request=None; tx.transmitting=true;
        assert_eq!(tx.commands("trx:0;"),["trx:0,true;"]);
        assert_eq!(tx.commands("vfo:0,0,7074000;"),["vfo:0,0,14074000;"]);                      // no retune while keyed
        assert_eq!(tx.tune_request,None);
        assert!(tx.commands("trx:0,false;").is_empty()); assert_eq!(tx.ptt_request,Some(false));
        tx.ptt_request=None; tx.transmitting=false;
        assert_eq!(tx.commands("trx:0,false;"),["trx:0,false;"]);                                // already unkeyed
    }
    #[test] fn unsupported_sets_get_current_state() {
        let mut s=Session::new(7038600);
        assert_eq!(s.commands("modulation:0,lsb;split_enable:0,true;audio_samplerate:12000;audio_stream_channels:1;dds:0,14074000;"),
            ["modulation:0,usb;","split_enable:0,false;","audio_samplerate:48000;","audio_stream_channels:2;","dds:0,7038600;"]);
        assert_eq!(s.hz,7038600);
        assert!(s.commands("vfo:1,0,14074000;rx_enable:1,true;").is_empty());  // only receiver 0 exists
        assert!(!s.streaming);
    }
}
