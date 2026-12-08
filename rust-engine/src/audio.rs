//! Bounded audio queue and stateful nominal-rate interpolation.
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
pub struct Resampler { source: u32, target: u32, phase: u64, prev: Option<f32> }
impl Resampler {
    pub fn new(source: u32, target: u32) -> Option<Self> {
        if source == 0 || target < source || target > 192_000 || source < 1000 { return None; }
        Some(Self { source, target, phase: 0, prev: None })
    }
    pub fn reset(&mut self) { self.phase = 0; self.prev = None; }
    pub fn push(&mut self, data: &[u8], mut out: impl FnMut(f32)) {
        for &b in data {
            let sample = (f32::from(b) - 128.0) / 128.0;
            if let Some(prev) = self.prev {
                while self.phase < u64::from(self.target) {
                    out(prev + (sample-prev) * (self.phase as f32 / self.target as f32));
                    self.phase += u64::from(self.source);
                }
                self.phase -= u64::from(self.target);
            }
            self.prev = Some(sample);
        }
    }
}
pub fn tci_rx_frame(mono: &[f32]) -> Option<Vec<u8>> {
    if mono.is_empty() || mono.len() > 4096 || mono.iter().any(|x| !x.is_finite() || x.abs() > 1.0) { return None; }
    let fields = [0u32,48000,3,0,0,(mono.len()*2) as u32,1,0,2,0,0,0,0,0,0,0];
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
    #[test] fn invalid_rates() { assert!(Resampler::new(0,48000).is_none()); assert!(Resampler::new(48000,7812).is_none()); }
    #[test] fn tci_frame_layout() {
        let f=tci_rx_frame(&[0.5,-0.25]).unwrap();
        assert_eq!(f.len(),80); assert_eq!(&f[20..24],&4u32.to_le_bytes());
        assert_eq!(&f[64..68],&0.5f32.to_le_bytes()); assert_eq!(&f[68..72],&0.5f32.to_le_bytes());
        assert!(tci_rx_frame(&[f32::NAN]).is_none());
    }
}
