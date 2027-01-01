//! The parts of the driver that don't touch macOS: the loopback ring buffer and the device clock. Kept free of FFI
//! so they can be tested anywhere.

/// Frames in each device's ring buffer and in one period of its clock (about 0.34 s at 48 kHz).
pub const RING_FRAMES: usize = 16_384;
/// Channels on every stream (stereo, so programs that expect a stereo device are happy; BierWave uses the left).
pub const CHANNELS: usize = 2;
pub const SAMPLE_RATE: f64 = 48_000.0;

/// A loopback buffer: what a program plays into the device's output comes out of its input. Positions are the
/// device's sample times, so writer and reader stay aligned without sharing any other state.
pub struct Ring {
    data: Vec<f32>,
}

impl Default for Ring {
    fn default() -> Self { Self::new() }
}

impl Ring {
    pub fn new() -> Self { Self { data: vec![0.0; RING_FRAMES * CHANNELS] } }

    fn start(sample_time: f64) -> usize {
        // Sample times are whole numbers in practice; negative or non-finite ones are treated as 0.
        let t = if sample_time.is_finite() && sample_time > 0.0 { sample_time as u64 } else { 0 };
        (t % RING_FRAMES as u64) as usize
    }

    /// Write interleaved frames into the ring at `sample_time`. Core Audio has already mixed every program playing
    /// into the device, so this overwrites: a writer with no reader can't build up a stale, clipped mess.
    pub fn write(&mut self, sample_time: f64, src: &[f32]) {
        let frames = (src.len() / CHANNELS).min(RING_FRAMES);
        let mut pos = Self::start(sample_time);
        for f in 0..frames {
            for c in 0..CHANNELS {
                let v = src[f * CHANNELS + c];
                let slot = &mut self.data[pos * CHANNELS + c];
                *slot = if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
            }
            pos = (pos + 1) % RING_FRAMES;
        }
    }

    /// Copy interleaved frames out of the ring at `sample_time`, clearing them, so a stopped writer leaves silence
    /// rather than the last third of a second repeating.
    pub fn take_out(&mut self, sample_time: f64, dst: &mut [f32]) {
        let frames = (dst.len() / CHANNELS).min(RING_FRAMES);
        let mut pos = Self::start(sample_time);
        for f in 0..frames {
            for c in 0..CHANNELS {
                let slot = &mut self.data[pos * CHANNELS + c];
                dst[f * CHANNELS + c] = *slot;
                *slot = 0.0;
            }
            pos = (pos + 1) % RING_FRAMES;
        }
    }

    pub fn clear(&mut self) { self.data.iter_mut().for_each(|v| *v = 0.0); }
}

/// The device clock, as Core Audio wants it: a series of zero time stamps, one per trip around the ring, derived
/// from the host clock. `ticks_per_second` is the host clock's rate (mach_absolute_time ticks).
#[derive(Debug, Clone)]
pub struct Clock {
    anchor: u64,
    periods: u64,
    ticks_per_period: f64,
}

impl Clock {
    pub fn new(ticks_per_second: f64) -> Self {
        Self { anchor: 0, periods: 0, ticks_per_period: ticks_per_second / SAMPLE_RATE * RING_FRAMES as f64 }
    }
    /// IO starts: count from now.
    pub fn start(&mut self, now: u64) { self.anchor = now; self.periods = 0; }

    /// The latest zero time stamp at or before `now`: (sample time, host time).
    pub fn zero_time_stamp(&mut self, now: u64) -> (f64, u64) {
        // Move on by as many periods as have passed (normally one at a time).
        loop {
            let next = self.anchor as f64 + (self.periods + 1) as f64 * self.ticks_per_period;
            if next <= now as f64 { self.periods += 1 } else { break }
        }
        let host = self.anchor + (self.periods as f64 * self.ticks_per_period) as u64;
        ((self.periods * RING_FRAMES as u64) as f64, host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_played_comes_back_out_once() {
        let mut r = Ring::new();
        let src: Vec<f32> = (0..512 * CHANNELS).map(|i| (i % 97) as f32 / 200.0).collect();
        r.write(1000.0, &src);
        let mut dst = vec![0.0; src.len()];
        r.take_out(1000.0, &mut dst);
        assert_eq!(dst, src);
        r.take_out(1000.0, &mut dst);
        assert!(dst.iter().all(|&v| v == 0.0), "read once, then silence");
    }

    #[test]
    fn wraps_around_the_ring_and_overwrites() {
        let mut r = Ring::new();
        let start = (RING_FRAMES - 10) as f64 + 5.0 * RING_FRAMES as f64;
        r.write(start, &vec![0.9f32; 40 * CHANNELS]);
        r.write(start, &vec![0.25f32; 40 * CHANNELS]);
        let mut dst = vec![0.0; 40 * CHANNELS];
        r.take_out(start, &mut dst);
        assert!(dst.iter().all(|&v| (v - 0.25).abs() < 1e-6));
        r.write(0.0, &[2.0, -2.0, f32::NAN, 0.1]);
        let mut d = vec![0.0; 4];
        r.take_out(0.0, &mut d);
        assert_eq!(d, vec![1.0, -1.0, 0.0, 0.1], "clipped, and NaN silenced");
    }

    #[test]
    fn clock_steps_one_ring_per_period() {
        let tps = 24_000_000.0; // Apple silicon's mach tick rate
        let mut c = Clock::new(tps);
        c.start(1_000);
        let period = tps / SAMPLE_RATE * RING_FRAMES as f64;
        assert_eq!(c.zero_time_stamp(1_000), (0.0, 1_000));
        assert_eq!(c.zero_time_stamp(1_000 + period as u64 - 1).0, 0.0);
        let (s, h) = c.zero_time_stamp(1_000 + period as u64 + 5);
        assert_eq!(s, RING_FRAMES as f64);
        assert_eq!(h, 1_000 + period as u64);
        let (s, _) = c.zero_time_stamp(1_000 + (period * 10.5) as u64);
        assert_eq!(s, 10.0 * RING_FRAMES as f64, "catches up after a gap");
    }
}
