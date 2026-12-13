//! BierWave's virtual audio devices for macOS: an AudioServerPlugIn, loaded by the system's audio server
//! (coreaudiod), that adds two loopback sound devices.
//!
//! - **BierWave RX**: BierWave plays the radio's receive audio into it; JS8Call (or fldigi, a modem...) records it.
//! - **BierWave TX**: JS8Call plays its transmit audio into it; BierWave records it and sends it to the radio.
//!
//! Each device is a loopback: what any program plays into its output comes out of its input. 48 kHz, stereo, 32-bit
//! float. This is the same idea as BlackHole, written for BierWave's one job and named so the setup is obvious.
//!
//! Everything macOS-specific is in `driver`; `core` holds the ring buffer and clock, which are tested on any OS.
//! A fault here can disturb all of the Mac's audio, so the driver is deliberately small: no controls, one fixed
//! format, no configuration changes, and every entry point catches panics instead of unwinding into coreaudiod.
pub mod core;
#[cfg(not(test))]
mod driver;
