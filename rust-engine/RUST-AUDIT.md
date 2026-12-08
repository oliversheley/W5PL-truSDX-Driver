# Rust conversion and field-report audit — 2026-12-07

Scope: independent Rust branch only. The Python reference branch is retained for the independent review. The goal is a robust receive-only research build, not a production or TX qualification.

## Evidence reviewed

- [DL2MAN legacy CAT details](https://dl2man.de/5-trusdx-details/): indexed documentation specifies 115200, 8N1, no flow control, DTR high and RTS low for RX; 7825 nominal receive samples/s. Full page access was incomplete; the public legacy firmware source [uSDXOpen](https://github.com/GW8RDI/uSDXOpen/blob/main/usdx.ino) independently shows the unsigned audio offset of 128, semicolon reserved as stream terminator and US restart markers. The fork is not nG source.
- [FT8CN issue 123](https://github.com/N0BOY/FT8CN/issues/123) and [issue 42](https://github.com/N0BOY/FT8CN/issues/42): fragmented markers, no audio with working CAT, firmware/board/USB differences. These are operator reports, not proof that nG has identical defects.
- [W5PL releases](https://github.com/jwheeler188/W5PL-truSDX-Driver/releases): legacy 2.00x front-panel resets, RX recovery, and TX serial pacing. Two-stop-bit workaround was used for legacy TX, not a validated nG RX requirement.
- [nG announcement overview](https://www.f5git.ovh/2026/10/trusdx-ng-next-generation-firmware.html?m=0): AGC, ALC, calibration and audio streaming changes. No authoritative nG wire-format source or capture available; no automatic firmware detection or undocumented commands added.
- [WSJT-X TCI issue 63](https://github.com/WSJTX/wsjtx/issues/63), [client source](https://github.com/WSJTX/wsjtx/blob/master/Transceiver/TCITransceiver.cpp), [header](https://github.com/WSJTX/wsjtx/blob/master/Transceiver/TCITransceiver.hpp), [Quisk TCI notes](https://www.james.ahlstrom.name/tci.html): RX length is total floats, 64-byte header, normalized float audio, audio_start/stop echo needed, channel_count spelling differs. Keep our real vendor identity. TX convention deliberately not implemented.
- [serialport documentation](https://docs.rs/serialport/latest/serialport/struct.SerialPortBuilder.html), [port enumeration](https://github.com/serialport/serialport-rs): line assertions during open can be platform-dependent, macOS lists callout and dial-in aliases. Explicitly set DTR/RTS after open; prefer verified /dev/cu.* device. No claim of glitch-free hardware PTT.
- [Tungstenite configuration](https://docs.rs/tungstenite/latest/tungstenite/protocol/struct.WebSocketConfig.html), [RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2023-0065.html): bound buffers and handshake. Locked 0.30.0 is newer than the historical fixed 0.20.1 threshold; this is not a full dependency vulnerability scan.
- [Rubato resampler documentation](https://docs.rs/rubato/latest/rubato/): sinc filtering suppresses spectral images; independent clocks may require adaptive ratio correction. Our precomputed small filter is a tested nominal-rate implementation, not a claim of equal DSP quality to Rubato.

## Findings and changes

| Issue | Remedy |
|---|---|
| Inherited unframed fallback may accept noise as RX | Strict US framing default; explicit --legacy compatibility option. |
| 8N2 inherited from legacy TX pacing | Default documented 8N1; optional --stop-bits 2. |
| Error paths skipped UA0 cleanup | Attempt stream stop and capture flush even after read/write/retry errors; return original failure. |
| DTR builder can silently fail | Explicit DTR high and RTS low after open; physical glitch risk remains. |
| Zero-byte reads spin / empty input appears fresh | Backoff on zero read; do not refresh timestamp with empty chunks. |
| Streaming restart could reuse filter history | Session epoch invalidates filter and queue, including stop/start in one message. |
| Immediate frame start produces avoidable underruns | 60 ms startup prefill, 240 ms bounded sample queue; distinguish prefill from actual underrun. |
| Linear interpolation attenuates high tones and creates images | 32-tap Blackman-windowed sinc, 256 fractional phases; synthetic tone, image rejection and WSPR-length sample-count tests. |
| Sample rate was only a constant | Arrival-rate estimate after continuous reception, not a calibrated oscillator measurement; report resampler clipping. |
| Socket timeout could be renewed repeatedly during handshake | Absolute operation deadlines, 16 KiB handshake byte limit, bounded WS buffers; Origin rejection remains. |
| TCI negotiation only emitted one channel-count spelling | Announce both; echo actual fixed dial on unsupported tuning attempts, do not silently pretend tune succeeded. |
| Testing only debug Rust | Debug and optimized release test suite, correctness lint, native package build. |
| Parser coverage only a few values/splits | Full legal unsigned PCM alphabet, randomized chunking and bounded random-noise state tests. |

## Migration gaps / release gates

Rust does not yet implement the Python toolkit's physical TX, WSPR database, calibration tools beyond replay and diagnostics, actual CAT frequency feedback, automatic reconnect, full conventional audio/CAT support, remote radio service, band hopping, or firmware-specific telemetry. The simulated safety model is not connected to physical TX. No hardware tests of nG, real WSJT-X/JS8Call, USB sleep/wake, receive sensitivity, RF confirmation or long-duration real-time operation. No signed/notarized package. Clock drift is absorbed by continuous ratio trimming of the sinc resampler (added in the independent audit), driven by queue occupancy; it is not a calibrated oscillator measurement. Strict default may reject firmware that sends unmarked audio; use explicit legacy only after documenting captures. Software cannot guarantee RTS behavior at serial open or RF off. No claim that all public forums were available or all defects found.

For bench qualification: confirm firmware and board, physically disable automatic TX, suitable dummy load, verified serial path, disable TX in WSJT-X; compare strict and legacy raw captures, rate and replay; then test actual WSPR/FT8 decodes and compare to a conventional receiver. Do not merge into the Python review branch. No hardware TX command is implemented in this Rust runtime.

## Update: nG operating guide (2026-12-07)

DL2MAN's [nG guide, section 9](https://dl2man.de/ng) gives 115200 8N1, RX 7812.5 B/s unsigned 8-bit, a `;` that never
occurs in RX audio (0x3B is shifted to 0x3C), and nothing sent unrequested after power-on (nG0.244). This engine's
receive path already matches: 8N1 default, strict `US` framing, `UA2` start, drift control absorbing the 64 ppm
between the 7812 default and 7812.5. The guide's transmit format (4807.69 B/s, no `US`, lead-in and tail silence)
matters only once TX exists here; the Python driver's `--firmware ng` profile records it. The Swift app now holds a
latency-critical, no-idle-sleep activity while the engine runs.
