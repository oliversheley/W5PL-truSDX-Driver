# Rust engine lab

A clean, independent Rust implementation in this directory. Branched from Python audit commit f6588e5. The existing Python driver, tests, and independent review branch are not modified. It is a new engine, not a fully qualified replacement. The existing license notices apply; new Rust code is GPL-3.0-or-later.

## Build and simulate

Install stable Rust with rustup. From the repository root:

    cd rust-engine
    cargo test --locked --all-targets
    cargo build --locked --release
    cargo run --locked --release -- --simulate --dial-hz 7038600 --seconds 10

The simulation produces an artificial 1 kHz tone; it is not a WSPR or FT8 signal and cannot transmit. The engine listens on localhost:50001 by default. Only one client is served at a time; browser Origins are refused. Do not expose the port. The TCI dialect is an experimental RX-only subset; WSJT-X interoperability remains untested on real hardware.

## Physical radio: receive-only bench experiment

    cargo run --locked --release -- --list
    cargo run --locked --release -- --port /dev/cu.YOUR_RADIO --dial-hz 7038600

Use the actual device path (Apple's built-in CH340 driver names it /dev/cu.usbserial-NNNN; if a /dev/cu.wchusbserialNNNN also appears, an old WCH driver is installed beside Apple's and only one of the two works: remove the WCH driver). Opening the port resets the radio (its DTR line is wired to the processor reset), which the 3 s startup wait covers. Set the radio manually to USB and the correct dial, turn off radio VOX/automatic TX, disable TX in your digital application and use a suitable dummy load initially. Never rely on this program as a hardware interlock. The serial library sets RTS low immediately after open but cannot prevent transient line assertions at open; use a physically safe bench setup. This engine has no TX command sender. It sends legacy UA2/UA0 for streaming control, with bounded UA2 retries and best-effort UA0 cleanup even on errors; actual nG support is not established. Ctrl+C stops the service.

Strict US framing is now the default, following the published legacy protocol; use --legacy explicitly for unmarked audio (ambiguous, can misclassify bytes). The receive-only serial format defaults to 115200 8N1; --stop-bits 2 is an explicit compatibility option. The older two-stop-bit pacing workaround was for TX, not established as required for RX. Neither profile establishes nG compatibility. --rx-rate accepts 7000–9000 Hz, default 7812, pending measurement. The dial now comes from the radio: the engine reads it with FA; at startup, and a TCI client (WSJT-X) can change it. A tuning request is sent as FAn;FA; by the serial worker, the port's only writer, and answered only once the radio reports the new dial, or with the unchanged dial after 1.5 s; --dial-hz is just the starting assumption until the radio answers. Mode stays as set on the radio (USB). No RF measurements or TX audio are implemented.

## Architecture

- protocol: incremental bounded CAT/audio parser and passive-query allowlist.
- audio: bounded queue, explicit dropped/missing samples, band-limited windowed-sinc nominal-rate interpolation and TCI frame serialization.
- safety: typed, testable PTT model; simulated only, not connected to hardware TX.
- tci: command negotiation; tuning requests go to the radio worker and are confirmed by the radio's FA reply; rejects TX.
- main: single owner of serial device; shared bounded RX audio state, localhost WebSocket transport, Ctrl+C, simulated radio.

Remaining gates: full byte-level nG qualification, actual WSJT-X reception, hardware calibration and clock tracking, reconnect management, authenticated local supervision, safe hardware TX, propagation storage, dependency security audit, sustained performance metrics, signed packages. Rust's memory safety does not guarantee real-time latency or prevent firmware faults. No production release.


## Native Apple Silicon development app

    bash macos/build.sh
    open "build/truSDX Rust Receiver.app"

The Swift controller launches the bundled standalone Rust executable directly. It defaults to a simulated tone, supports explicit serial device selection, manual frequency metadata and RX sample-rate setting, and displays live RX diagnostics and a menu-bar indicator. It has no transmit controls. No Python, PortAudio or BlackHole installation is required on this experimental path. CI produces platform executables and an unsigned macOS app archive. The app is not notarized, and GUI interactions and radio behavior require physical Mac testing.

## Capture and replay

    cargo run --locked --release -- --port /dev/cu.YOUR_RADIO --dial-hz 7038600 --capture ng-rx.bin
    cargo run --locked --release -- --replay ng-rx.bin ng-rx.wav 7812
    cargo run --locked --release -- --replay ng-rx.bin ng-rx-legacy.wav 7812 --legacy

Capture is opt-in, capped at 16 MiB and refuses overwriting files. Replay strips CAT framing and writes native-rate mono 16-bit PCM without accessing the radio. Compare strict versus legacy parsing against real nG captures. The capture contains serial data; review before sharing. It is not timestamped and cannot establish arrival jitter or oscillator accuracy.

## Independent development boundaries

All additions are under rust-engine/ and its separate .github/workflows/rust-engine.yml workflow. The original Python files and branch refs are untouched. Do not merge this lab into the Python review branch without explicit review. No TX is wired to hardware: the safety state machine is tested independently, not deployed as a hardware interlock. The runtime stops on device failure rather than reconnecting indefinitely. It uses bounded UA2 retries, and counts intentionally unused idle audio separately from lost queued audio. A blocked serial or OS operation remains a potential issue; no hard real-time guarantee. The lockfile was generated by Cargo on CI and committed; subsequent builds use --locked.

## Rust-specific hardening audit

Read [RUST-AUDIT.md](RUST-AUDIT.md) for source evidence, engineering changes, migration gaps and test scope. Strict framing and 8N1 are now defaults. The audio queue uses a 60 ms prefill and 240 ms maximum software sample buffer. This does not include operating-system, USB or client latency. The resampler uses a fixed nominal rate and a 32-tap windowed-sinc kernel. After the 60 ms prefill, a proportional controller trims the resampling ratio in parts per million to hold the queue near 80 ms, which absorbs the difference between the radio's real sample clock and --rx-rate without dropping or repeating samples (simulated with 7800, 7812 and 7825 Hz radios: no gaps or drops, trim settles within ~20 ppm of the true offset; shown as rate_trim_ppm). The trim is a by-product of buffer control, not a calibrated clock measurement. TCI frames carry the TCI 2.1 header (channels 2, incrementing packet count), and recognised set commands are answered with the unchanged fixed state. See [INDEPENDENT-AUDIT.md](INDEPENDENT-AUDIT.md). Diagnostics distinguish deliberate buffering/idle silence, queue loss, resampler clipping, and estimated continuous sample arrival rate. TCI is still a one-client, localhost-only experiment; the configured dial is metadata, not hardware feedback.