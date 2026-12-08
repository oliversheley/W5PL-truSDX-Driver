# Rust engine lab

A clean, independent Rust implementation in this directory. Branched from Python audit commit f6588e5. The existing Python driver, tests, and independent review branch are not modified. It is a new engine, not a fully qualified replacement. The existing license notices apply; new Rust code is GPL-3.0-or-later.

## Build and simulate

Install stable Rust with rustup. From the repository root:

    cd rust-engine
    cargo test --all-targets
    cargo build --release
    cargo run --release -- --simulate --dial-hz 7038600 --seconds 10

The simulation produces an artificial 1 kHz tone; it is not a WSPR or FT8 signal and cannot transmit. The engine listens on localhost:50001 by default. Only one client is served at a time; browser Origins are refused. Do not expose the port. The TCI dialect is an experimental RX-only subset; WSJT-X interoperability remains untested on real hardware.

## Physical radio: receive-only bench experiment

    cargo run --release -- --list
    cargo run --release -- --port /dev/cu.YOUR_RADIO --dial-hz 7038600

Use the actual device path. Set the radio manually to USB and the correct dial, turn off radio VOX/automatic TX, disable TX in your digital application and use a suitable dummy load initially. Never rely on this program as a hardware interlock. The serial library sets RTS low immediately after open but cannot prevent transient line assertions at open; use a physically safe bench setup. This engine has no TX command sender. It sends legacy UA2/UA0 for streaming control, with bounded UA2 retries; actual nG support is not established. Ctrl+C stops the service.

Set --strict to require US frames (legacy unmarked fallback is ambiguous). --rx-rate accepts 7000–9000 Hz, default 7812, pending measurement. Dial frequency is user-supplied metadata, not live CAT feedback. No tuning commands, RF measurements or TX audio are implemented.

## Architecture

- protocol: incremental bounded CAT/audio parser and passive-query allowlist.
- audio: bounded queue, explicit dropped/missing samples, nominal-rate interpolation and TCI frame serialization.
- safety: typed, testable PTT model; simulated only, not connected to hardware TX.
- tci: fixed frequency command negotiation, rejects TX and tuning.
- main: single owner of serial device; shared bounded RX audio state, localhost WebSocket transport, Ctrl+C, simulated radio.

Remaining gates: full byte-level nG qualification, actual WSJT-X reception, calibrated resampling and clock tracking, reconnect management, authenticated local supervision, safe hardware TX, native Swift UI integration, propagation storage, dependency lockfile and security audit, sustained performance metrics, signed packages. Rust's memory safety does not guarantee real-time latency or prevent firmware faults. No production release.

