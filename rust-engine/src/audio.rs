//! Bounded audio queue and stateful band-limited nominal-rate interpolation.
use std::collections::VecDeque;
pub struct AudioQueue { samples: VecDeque<f32>, capacity: usize, pub dropped: u64, pub missing: u64, pub waiting: u64 }
impl AudioQueue {
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0);
        Self { samples: VecDeque::with_capacity(capacity), capacity, dropped: 0, missing: 0, waiting: 0 }
    }
    pub fn push(&mut self, samples: impl IntoIterator<Item=f32>) {
        for s in samples {
            if self.samples.len() == self.capacity { self.samples.pop_front(); self.dropped += 1; }
            self.samples.push_back(s);
        }
    }
    pub fn fill(&mut self, output: &mut [f32]) {
        for s in output {
            *s = self.samples.pop_front().unwrap_or_else(|| { self.missing += 1; 0.0 });
        }
    }
    pub fn len(&self) -> usize { self.samples.len() }
    pub fn is_empty(&self) -> bool { self.samples.is_empty() }
    pub fn clear(&mut self) { self.samples.clear(); }
}
// 32-tap Blackman-windowed sinc, 256 fractional phases. The kernel is
// precomputed once, not per sample. A fixed 15-input-sample delay permits
// causal streaming without a per-chunk transient or a future-data read.
const TAPS:usize=32;
const PHASES:usize=256;
// Phase is kept in units of 1/(target*SCALE) so the input step can be trimmed in parts per million.
const SCALE:u64=1_000_000;
/// Largest ratio trim accepted, in ppm (0.5%); the clock-drift controller stays well inside this.
pub const MAX_RATE_PPM:i32=5000;
pub struct Resampler {
    source:u32, target:u32, phase:u64, started:bool, ppm:i32,
    history:[f32;TAPS], kernels:Vec<[f32;TAPS]>,
    pub clipped:u64,
}
impl Resampler {
    pub fn new(source:u32,target:u32)->Option<Self> {
        if source==0 || target<source || target>192_000 || source<1000 {return None;}
        let mut kernels=Vec::with_capacity(PHASES+1);
        for p in 0..=PHASES {
            let fractional=p as f64/PHASES as f64;
            let mut k=[0.0f32;TAPS]; let mut sum=0.0;
            for (n,coeff) in k.iter_mut().enumerate() {
                let x=n as f64-15.0-fractional;
                let arg=std::f64::consts::PI*0.92*x;
                let sinc=if arg.abs()<1e-12 {0.92}else{0.92*arg.sin()/arg};
                let window=0.42+0.5*(std::f64::consts::PI*x/16.0).cos()+0.08*(std::f64::consts::TAU*x/16.0).cos();
                let w=if x.abs()<=16.0{sinc*window}else{0.0};
                *coeff=w as f32; sum+=w;
            }
            for c in &mut k {*c/=sum as f32;}
            kernels.push(k);
        }
        Some(Self{source,target,phase:0,started:false,ppm:0,history:[0.0;TAPS],kernels,clipped:0})
    }
    /// Trim the conversion ratio by `ppm` parts per million: positive produces fewer output samples per input
    /// sample (the radio's clock is fast), negative more. Takes effect smoothly from the next output sample: the
    /// polyphase kernel already interpolates any fractional position, so no sample is dropped or repeated.
    pub fn set_rate_ppm(&mut self,ppm:i32) { self.ppm=ppm.clamp(-MAX_RATE_PPM,MAX_RATE_PPM); }
    pub fn reset(&mut self) {self.phase=0;self.started=false;self.history.fill(0.0);}
    pub fn push(&mut self,data:&[u8],mut out:impl FnMut(f32)) {
        for &b in data {
            self.history.copy_within(1..,0);
            self.history[TAPS-1]=(f32::from(b)-128.0)/128.0;
            if !self.started {self.started=true;continue;}
            let modulus=u64::from(self.target)*SCALE;
            let step=u64::from(self.source)*(SCALE as i64+i64::from(self.ppm)) as u64;
            while self.phase<modulus {
                let p=((self.phase*PHASES as u64+modulus/2)/modulus) as usize;
                let sample=self.history.iter().zip(&self.kernels[p]).map(|(x,k)|x*k).sum::<f32>();
                if sample.abs()>1.0 {self.clipped+=1;}
                out(sample.clamp(-1.0,1.0));
                self.phase+=step;
            }
            self.phase-=modulus;
        }
    }
}
/// TCI 2.1 Stream header (ExpertSDR3/TCI, "TCI Protocol 2.1"): receiver, sample_rate, format (3 = float32), codec,
/// crc, length (float samples in data, both channels), type (1 = RX audio), channels, count (packet counter),
/// reserv[7]. WSJT-X/JTDX read only the first seven words; channels was previously written to the count word.
pub fn tci_rx_frame(mono: &[f32], count: u32) -> Option<Vec<u8>> {
    if mono.is_empty() || mono.len() > 4096 || mono.iter().any(|x| !x.is_finite() || x.abs() > 1.0) { return None; }
    let fields = [0u32,48000,3,0,0,(mono.len()*2) as u32,1,2,count,0,0,0,0,0,0,0];
    let mut out = Vec::with_capacity(64+8*mono.len());
    for field in fields { out.extend(field.to_le_bytes()); }
    for sample in mono { out.extend(sample.to_le_bytes()); out.extend(sample.to_le_bytes()); }
    Some(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn queue_bounded_and_silence() {
        let mut q=AudioQueue::new(2);
        q.push([1.0,0.5,0.25]);
        let mut out=[0.0;3]; q.fill(&mut out);
        assert_eq!(out,[0.5,0.25,0.0]); assert_eq!((q.dropped,q.missing),(1,1));
    }
    #[test] fn resample_chunk_invariant() {
        let bytes: Vec<u8>=(0..=255).cycle().take(7813).collect();
        let mut a=Resampler::new(7812,48000).unwrap(); let mut whole=Vec::new();
        a.push(&bytes,|v| whole.push(v));
        let mut b=Resampler::new(7812,48000).unwrap(); let mut split=Vec::new();
        for chunk in bytes.chunks(37) { b.push(chunk,|v| split.push(v)); }
        assert_eq!(whole,split); assert_eq!(whole.len(),48000);
    }
    fn tone_amplitude(data:&[f32],freq:f64)->f64 {
        let (mut re,mut im)=(0.0,0.0);
        for (i,&v) in data.iter().enumerate() {
            let phase=std::f64::consts::TAU*freq*i as f64/48000.0;
            re+=f64::from(v)*phase.cos(); im+=f64::from(v)*phase.sin();
        }
        2.0*re.hypot(im)/data.len() as f64
    }
    #[test] fn high_audio_tone_and_image_rejection() {
        let rate=7812;
        let raw:Vec<u8>=(0..2*rate+1).map(|i|(128.0+48.0*(std::f64::consts::TAU*2800.0*i as f64/rate as f64).sin()).round() as u8).collect();
        let mut resampler=Resampler::new(rate,48000).unwrap(); let mut result=Vec::new();
        resampler.push(&raw,|s|result.push(s));
        let usable=&result[48000..96000];
        let tone=tone_amplitude(usable,2800.0);
        let image=tone_amplitude(usable,rate as f64-2800.0);
        assert!(tone>0.33 && tone<0.41,"tone amplitude {tone}");
        assert!(image<0.01,"spectral image {image}");
        assert_eq!(resampler.clipped,0);
    }
    #[test] fn wspr_length_sample_accounting_and_silence() {
        let rate=7812u32;
        // 110.6 s at nominal input rate, accelerated (no RF waveform).
        let n=(u64::from(rate)*1106/10) as usize;
        let mut r=Resampler::new(rate,48000).unwrap();
        let mut count=0u64;
        for chunk in (0..n).step_by(512) {
            let block=[128u8;512];
            r.push(&block[..(n-chunk).min(512)],|v|{assert_eq!(v,0.0);count+=1;});
        }
        let expected=((n as u64-1)*48000).div_ceil(u64::from(rate));
        assert_eq!(count,expected); assert_eq!(r.clipped,0);
    }
    #[test] fn rate_trim_changes_output_count_without_glitches() {
        // One second of a 1 kHz tone at 7812 Hz, trimmed by +3000 ppm: about 0.3% fewer output samples, and the
        // waveform stays continuous (no dropped or repeated samples, so no step larger than the tone's own slope).
        let rate=7812u32;
        let raw:Vec<u8>=(0..=rate).map(|i|(128.0+96.0*(std::f64::consts::TAU*1000.0*f64::from(i)/f64::from(rate)).sin()).round() as u8).collect();
        let mut plain=Resampler::new(rate,48000).unwrap(); let mut a=Vec::new(); plain.push(&raw,|s|a.push(s));
        let mut trimmed=Resampler::new(rate,48000).unwrap(); trimmed.set_rate_ppm(3000); let mut b=Vec::new();
        trimmed.push(&raw[..3906],|s|b.push(s)); trimmed.set_rate_ppm(-3000); trimmed.push(&raw[3906..],|s|b.push(s));
        assert_eq!(a.len(),48000);
        assert!((b.len() as i64-48000).abs()<=2,"+/-3000 ppm halves cancel: {}",b.len());
        let mut c=Vec::new(); let mut r=Resampler::new(rate,48000).unwrap(); r.set_rate_ppm(3000); r.push(&raw,|s|c.push(s));
        let expected=48000.0/1.003; assert!((c.len() as f64-expected).abs()<2.0,"{}",c.len());
        let max_step=|v:&[f32]|v.windows(2).map(|w|(w[1]-w[0]).abs()).fold(0.0f32,f32::max);
        assert!(max_step(&b[200..])<=max_step(&a[200..])*1.01+1e-4);
        let mut q=Resampler::new(rate,48000).unwrap(); q.set_rate_ppm(i32::MAX); assert_eq!(q.ppm,MAX_RATE_PPM);
    }
    #[test] fn invalid_rates() { assert!(Resampler::new(0,48000).is_none()); assert!(Resampler::new(48000,7812).is_none()); }
    #[test] fn tci_frame_layout() {
        let f=tci_rx_frame(&[0.5,-0.25],7).unwrap();
        let word=|i:usize|u32::from_le_bytes(f[4*i..4*i+4].try_into().unwrap());
        assert_eq!(f.len(),80);
        assert_eq!((0..7).map(word).collect::<Vec<_>>(),[0,48000,3,0,0,4,1]);
        assert_eq!((word(7),word(8)),(2,7));                       // channels, packet count
        assert!((9..16).all(|i|word(i)==0));                         // reserv[7]
        assert_eq!(&f[64..68],&0.5f32.to_le_bytes()); assert_eq!(&f[68..72],&0.5f32.to_le_bytes());
        assert!(tci_rx_frame(&[f32::NAN],0).is_none());
    }
}
