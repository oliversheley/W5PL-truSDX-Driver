//! Experimental fixed-dial, receive-only TCI subset. No radio write path.
pub struct Session { pub hz: u64, pub streaming: bool, pub epoch:u64 }
impl Session {
    pub fn new(hz: u64) -> Self { Self { hz, streaming: false, epoch:0 } }
    pub fn initial(&self) -> Vec<String> {
        let hz=self.hz;
        vec!["protocol:truSDX-RX-Lab,2.0;".into(),"device:truSDX fixed RX;".into(),
            "receive_only:true;".into(),"trx_count:1;".into(),"channels_count:1;".into(),"channel_count:1;".into(),
            format!("vfo_limits:{hz},{hz};"),"if_limits:-3000,3000;".into(),
            "modulations_list:usb;".into(),"modulation:0,usb;".into(),
            format!("dds:0,{hz};"),format!("vfo:0,0,{hz};"),"if:0,0,0;".into(),
            "split_enable:0,false;".into(),"trx:0,false;".into(),"rx_enable:0,true;".into(),
            "tx_enable:0,false;".into(),"audio_samplerate:48000;".into(),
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
                ("vfo","0,0")=>Some(format!("vfo:0,0,{};",self.hz)),
                ("vfo",v) if v.starts_with("0,0,")=>Some(format!("vfo:0,0,{};",self.hz)),
                ("modulation","0"|"0,usb")=>Some("modulation:0,usb;".into()),
                ("trx",_)=>Some("trx:0,false;".into()),
                ("tx_enable",_)=>Some("tx_enable:0,false;".into()),
                ("split_enable","0"|"0,false")=>Some("split_enable:0,false;".into()),
                ("rx_enable","0"|"0,true")=>Some("rx_enable:0,true;".into()),
                ("audio_samplerate",""|"48000")=>Some("audio_samplerate:48000;".into()),
                ("audio_stream_sample_type",""|"float32")=>Some("audio_stream_sample_type:float32;".into()),
                ("audio_stream_channels",""|"2")=>Some("audio_stream_channels:2;".into()),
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
        assert_eq!(s.commands("trx:0,true,tci;tx_enable:0,true;vfo:0,0,14074000;"),["trx:0,false;","tx_enable:0,false;","vfo:0,0,7038600;"]);
        assert_eq!(s.hz,7038600);
        assert!(!s.streaming);
        assert!(s.commands("audio_start:0").is_empty());
        assert_eq!(s.commands("audio_start:0;"),["audio_start:0;"]);
        assert!(s.streaming);
        let epoch=s.epoch;
        s.commands("audio_stop:0;audio_start:0;");
        assert_eq!(s.epoch,epoch+2);
        assert!(s.initial().contains(&"channel_count:1;".into()));
    }
}
