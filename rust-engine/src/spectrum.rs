//! Receive-audio spectrum for the app's waterfall: 1024-point FFT of the radio's own 7812.5 Hz unsigned 8-bit
//! stream (7.6 Hz per bin, 0-3906 Hz above the dial), Hann window, one line every ~200 ms. No dependencies.
pub const N:usize=1024;
pub const BINS:usize=N/2;
/// Quantisation of the published spectrum: byte = (dB + 120) * 2, so 0 = -120 dBFS and 240 = 0 dBFS.
pub fn quantise_db(db:f32)->u8 { ((db.clamp(-120.0,7.5)+120.0)*2.0).round() as u8 }

pub struct Analyzer { ring:Vec<f32>, pos:usize, filled:usize, since:usize, every:usize, window:Vec<f32>, twiddle:Vec<(f32,f32)> }
impl Analyzer {
    /// `every`: input samples between spectra (1562 = ~200 ms at 7812.5 Hz).
    pub fn new(every:usize)->Self {
        let window=(0..N).map(|i|(0.5-0.5*(std::f64::consts::TAU*i as f64/N as f64).cos()) as f32).collect();
        let twiddle=twiddles(N);
        Self{ring:vec![0.0;N],pos:0,filled:0,since:0,every:every.max(1),window,twiddle}
    }
    pub fn reset(&mut self) { self.filled=0; self.since=0; }
    pub fn set_every(&mut self,every:usize) { self.every=every.max(1); }
    /// Feed raw receive bytes; returns a fresh quantised spectrum when one is due.
    pub fn push(&mut self,bytes:&[u8])->Option<Vec<u8>> {
        let mut out=None;
        for &b in bytes {
            self.ring[self.pos]=(f32::from(b)-128.0)/128.0;
            self.pos=(self.pos+1)%N; self.filled=(self.filled+1).min(N); self.since+=1;
            if self.filled==N && self.since>=self.every { self.since=0; out=Some(self.spectrum()); }
        }
        out
    }
    fn spectrum(&self)->Vec<u8> {
        let mut re:Vec<f32>=(0..N).map(|i|self.ring[(self.pos+i)%N]*self.window[i]).collect();
        let mut im=vec![0.0f32;N];
        fft(&mut re,&mut im,&self.twiddle);
        // Normalise so a full-scale sine reads 0 dBFS (Hann coherent gain 0.5).
        let scale=4.0/N as f32;
        (0..BINS).map(|k|{ let m=(re[k]*re[k]+im[k]*im[k]).sqrt()*scale; quantise_db(20.0*(m.max(1e-9)).log10()) }).collect()
    }
}
/// Factors for an `n`-point `fft` (n a power of two).
pub fn twiddles(n:usize)->Vec<(f32,f32)> { (0..n/2).map(|k|{ let a=-std::f64::consts::TAU*k as f64/n as f64; (a.cos() as f32,a.sin() as f32) }).collect() }
/// In-place radix-2 FFT.
pub fn fft(re:&mut [f32],im:&mut [f32],tw:&[(f32,f32)]) {
    let n=re.len();
    let mut j=0;
    for i in 1..n { let mut bit=n>>1; while j&bit!=0 { j^=bit; bit>>=1; } j|=bit; if i<j { re.swap(i,j); im.swap(i,j); } }
    let mut len=2;
    while len<=n {
        let step=n/len;
        for start in (0..n).step_by(len) {
            for k in 0..len/2 {
                let (wr,wi)=tw[k*step];
                let (a,b)=(start+k,start+k+len/2);
                let (xr,xi)=(re[b]*wr-im[b]*wi,re[b]*wi+im[b]*wr);
                re[b]=re[a]-xr; im[b]=im[a]-xi; re[a]+=xr; im[a]+=xi;
            }
        }
        len<<=1;
    }
}
pub fn hex(bins:&[u8])->String { bins.iter().map(|b|format!("{b:02x}")).collect() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn tone_lands_in_the_right_bin_at_the_right_level() {
        let mut a=Analyzer::new(1024);
        let rate=7812.5; let f=1500.0;
        let bytes:Vec<u8>=(0..2048).map(|i|(128.0+127.0*(std::f64::consts::TAU*f*i as f64/rate).sin()).round() as u8).collect();
        let mut last=None; for c in bytes.chunks(100) { if let Some(s)=a.push(c) { last=Some(s); } }
        let s=last.expect("a spectrum");
        assert_eq!(s.len(),BINS);
        let peak=s.iter().enumerate().max_by_key(|(_,v)|**v).unwrap().0;
        assert_eq!(peak,(f*N as f64/rate).round() as usize);           // bin 197 = 1500 Hz / 7.63 Hz
        let db=f32::from(s[peak])/2.0-120.0;
        assert!((-1.5..=0.5).contains(&db),"full-scale tone at {db} dBFS");
        assert!(f32::from(s[20])/2.0-120.0 < -60.0,"far bins are quiet");
    }
    #[test] fn cadence_and_reset() {
        let mut a=Analyzer::new(1562);
        assert!(a.push(&[128;1023]).is_none());
        let n=(0..10).filter(|_|a.push(&[128;1562]).is_some()).count();
        assert_eq!(n,10);
        a.reset(); assert!(a.push(&[128;1000]).is_none());
        assert_eq!(hex(&[0,15,255]),"000fff");
        assert_eq!(quantise_db(-200.0),0); assert_eq!(quantise_db(0.0),240);
    }
}
