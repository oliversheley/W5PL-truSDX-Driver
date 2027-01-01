# BierWave Audio: virtual sound devices for macOS (Rust)

An AudioServerPlugIn that adds two loopback sound devices, so programs without TCI (JS8Call, fldigi, software
modems) can exchange audio with BierWave without BlackHole or any other third-party driver:

| Device | BierWave | The other program |
|---|---|---|
| **BierWave RX** | plays the radio's receive audio into it | records from it (its input) |
| **BierWave TX** | records the other program's transmit audio from it | plays into it (its output) |

Each device is a loopback at 48 kHz, stereo, 32-bit float: what is played into its output comes out of its input.

- `src/core.rs`: ring buffer and device clock, tested on any OS (`cargo test`).
- `src/driver.rs`: the AudioServerPlugIn interface, by hand (no bindings crate). Every entry point catches panics,
  there are no controls or configuration changes, and only one fixed format, to keep the code that runs inside the
  Mac's audio system small.
- `harness.c`: loads the built driver the way the audio server does and checks its devices, formats, clock and
  loopback, without installing anything.
- `build.sh`: builds `target/BierWaveAudio.driver` (Rust static library linked as a Mach-O bundle, ad-hoc signed).
- `install.sh`: run as root: copies the driver to `/Library/Audio/Plug-Ins/HAL` world-readable and without
  extended attributes (the audio service runs as its own user and checks the signature), then restarts the audio
  service. `install.sh --remove` uninstalls.

Verified 2026-12-12 on macOS 27.2.1 (Apple silicon): harness passes; installed, both devices appear in System
Settings > Sound and in `system_profiler SPAudioDataType` as BierWave, Virtual, 2 in/2 out, 48000 Hz.
