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

Use the actual device path (Apple's built-in CH340 driver names it /dev/cu.usbserial-NNNN; if a /dev/cu.wchusbserialNNNN also appears, an old WCH driver is installed beside Apple's and only one of the two works: remove the WCH driver). Opening the port resets the radio (its DTR line is wired to the processor reset), which the 3 s startup wait covers. Set the radio manually to USB and the correct dial, turn off radio VOX/automatic TX, disable TX in your digital application and use a suitable dummy load initially. Never rely on this program as a hardware interlock. The serial library sets RTS low immediately after open but cannot prevent transient line assertions at open; use a physically safe bench setup. Without --tx it sends no TX command. It sends UA2/UA0 for streaming control, with bounded UA2 retries and best-effort UA0 cleanup even on errors; actual nG support is not established. Ctrl+C stops the service.

Strict US framing is now the default, following the published legacy protocol; use --legacy explicitly for unmarked audio (ambiguous, can misclassify bytes). The receive-only serial format defaults to 115200 8N1; --stop-bits 2 is an explicit compatibility option. The older two-stop-bit pacing workaround was for TX, not established as required for RX. Neither profile establishes nG compatibility. --rx-rate accepts 7000–9000 Hz, default 7812, pending measurement. The dial now comes from the radio: the engine reads it with FA; at startup, and a TCI client (WSJT-X) can change it. A tuning request is sent as FAn;FA; by the serial worker, the port's only writer, and answered only once the radio reports the new dial, or with the unchanged dial after 1.5 s; --dial-hz is just the starting assumption until the radio answers. Mode stays as set on the radio (USB). No RF measurements are implemented; transmit is described below.

## Transmit (nG firmware, experimental)

    cargo run --locked --release -- --port /dev/cu.usbserial-NNNN --dial-hz 14074000 --tx --license extra

Without `--tx` the engine is receive-only, as before. With it, WSJT-X's TCI client can key the radio:

- **Format:** DL2MAN's nG transmit format (operating guide section 9): `TX0;`, about 160 ms of silence, audio
  converted from 48 kHz to 4807.69 samples/s through a band-limiting filter (flat to ~2.1 kHz, below -70 dB from
  the 2404 Hz limit), the wire lead held at 40-60 ms, a paced 60 ms silence tail, then `;RX;` and `;UA2;`. This is
  the nG format only; 2.00x firmware is not supported for transmit here. **Keep WSJT-X's TX audio offset between
  about 200 and 2000 Hz**: nothing above 2404 Hz can be sent, and the filter rolls off above ~2.1 kHz.
- **Licence check:** before every key-down the engine asks the radio for its dial (`FA;`) and keys only if the whole
  possible signal, dial to dial + 2404 Hz, lies inside an Amateur Extra data segment (47 CFR 97.305(c) with 97.301(b),
  Region 2): 160 m, 3.500-3.600, 7.000-7.125, 30 m, 14.000-14.150, 18.068-18.110, 21.000-21.200, 24.890-24.930,
  28.000-28.300 MHz. 60 m is refused (channelised rules not modelled). Only `extra` is implemented.
- **Frequency override:** `--tx --allow-any-frequency` (instead of `--license`) switches the frequency check off
  completely: any dial the radio reports, including phone segments and 60 m. Staying within your privileges is then
  the control operator's responsibility, as it always is under Part 97, and the override is there for cases such as
  emergency communications (47 CFR 97.403). The startup banner says so, and every transmission made with it is
  logged with its dial. Everything else below still applies.
- **Safety breaker:** keying needs live receive audio. A transmission longer than `--max-tx-seconds` (default 150,
  enough for WSPR), the TCI client disconnecting, or a radio write failure un-keys the radio and locks transmit out
  until the engine is restarted; WSJT-X's routine un-key does not clear it. Ctrl+C while transmitting un-keys first.
- **What is verified:** against the simulated nG radio over the real worker and TCI server: a WSJT-X-style client
  keys within 1 s, a 1500 Hz tone arrives at the radio at the right level and frequency, the radio's buffer never
  runs dry or holds more than 60 ms, and every refusal and trip above. **Not yet verified on the radio or on air.**
  First transmissions: a dummy load, low TX Drive, and an independent RF indicator.

## Architecture

- protocol: incremental bounded CAT/audio parser and passive-query allowlist.
- audio: bounded queue, explicit dropped/missing samples, band-limited windowed-sinc nominal-rate interpolation and TCI frame serialization.
- safety: typed PTT state machine, now driving the radio worker's keying (breaker on any trip).
- tx: licence data segments, 48 kHz to 4807.69 Hz conversion, nG wire format and pacing, TCI transmit frames.
- sim: simulated nG radio behind a byte stream; --simulate and the end-to-end tests run the real worker against it.
- tci: command negotiation; tuning requests go to the radio worker and are confirmed by the radio's FA reply; rejects TX.
- main: single owner of serial device; shared bounded RX audio state, localhost WebSocket transport, Ctrl+C, simulated radio.

Remaining gates: full byte-level nG qualification, actual WSJT-X reception, hardware calibration and clock tracking, reconnect management, authenticated local supervision, safe hardware TX, propagation storage, dependency security audit, sustained performance metrics, signed packages. Rust's memory safety does not guarantee real-time latency or prevent firmware faults. No production release.


## macOS app (SwiftUI, macOS 14+)

    bash macos/build.sh
    open build/app.noindex/BierWave.app

Tabs: **Operate** (frequency, band and mode presets, transmit with HALT TX, audio meters and monitor; spectrum /
waterfall / combined scope; Decode, Messages and Band Activity with a detail card to call, log or copy),
**CW Messenger** (read, reply in and practise Morse code), **Logbook** (voice and CW logging, search and edit, ADIF import and export, QRZ and LoTW upload, recording, transcription and the CW decoder), **Map** (stations heard, PSK Reporter "who hears me", grey line,
solar conditions), **Tools** (DT timing, clock check, capture and replay, diagnostics, log) and **Settings**.
A menu-bar item shows `BierWave · Off / RX / TX / LOCK / ?`.

How it fits together:
- The app runs the bundled Rust engine with `--app --wsjtx-udp 2237`. The engine owns the radio (serial, keying,
  limits, lockout) and serves TCI to WSJT-X. It prints one JSON status line a second, a spectrum line about five
  times a second (512 bins of 7.6 Hz over the 0-3.9 kHz USB audio; byte = (dBFS+120)x2) and WSJT-X UDP traffic as
  JSON; the app sends commands on stdin (`TUNE`, `HALT`, `MONITOR`, `SPECTRUM`, `CLOCK`, `WSJTX_REPLY`,
  `WSJTX_HALT`, `WSJTX_FREETEXT`).
- If the app quits or crashes, the engine sees stdin close, un-keys and exits.
- If the USB link drops, the engine waits for the radio, reopens it and resumes receiving only. A drop while
  transmitting is a safety trip: transmit stays locked out until the engine restarts.
- WSJT-X: Settings > Radio: rig "TCI Client", server 127.0.0.1:50001. Settings > Reporting: UDP Server
  127.0.0.1 port 2237 and tick Accept UDP requests (needed for Call, free text and HALT TX).
- The app never starts a transmission itself; WSJT-X does the keying through TCI and the engine's checks apply.

Online services (each can be turned off in Settings): PSK Reporter reception reports of your callsign (every
5 minutes, their limit), hamqsl.com solar data (every 30 minutes), callook.info lookups (US licences), QRZ logbook
uploads (your API key is kept in the macOS Keychain) and LoTW uploads through ARRL's TQSL with your own certificate.
Field mode (automatic on battery) slows the spectrum to every 600 ms.

Performance: the app uses macOS 14 Observation, so panels redraw only for data they show; the waterfall colours
only each new line. The engine needs well under 1% of one core.

### KiwiSDR as a test source

Settings > Radio > Connection > **KiwiSDR** receives from a KiwiSDR instead of the radio: add Kiwis by name and
address (host:port, as in the Kiwi's web address; a password only if the Kiwi needs one) and pick one. The engine
(`src/kiwi.rs`, `--kiwi HOST[:PORT] --kiwi-user CALLSIGN`) opens the Kiwi's audio WebSocket, identifies as your
callsign, converts its 12 kHz audio to the radio's 7812.5 Hz format and serves it through the same path as the radio,
so the waterfall, Tuner, CW decoder, transcription, recording and WSJT-X all work on it, and tuning or changing mode
in BierWave retunes the Kiwi. It is receive only: transmit arguments are never passed and `TX` is refused. One
listener slot is used, with the keepalive the Kiwi expects; a Kiwi that is full, needs a password, is down or ends the
session is not retried. `--capture` works with `--kiwi` for off-air test recordings (`--replay` makes a WAV).

### Logbook tab: voice and CW contacts

- **Log a contact:** type the call and press Return. Frequency and mode (SSB for either sideband) come from the radio,
  the start time from when you typed the call, the end time from when you log; reports default to 59 or 599.
  Double-click a row to edit it (times in UTC), or search by call, name, country, band or mode.
- **Offline lookups** (Settings > Reference data, downloaded once): AD1C's cty.dat gives country, continent, CQ and
  ITU zones and the beam heading and distance (set your grid) for any callsign, including portable forms such as
  VP2E/K0ABC; the FCC's weekly amateur file, kept as a small SQLite database, gives US licensees' name, class and
  location. The FCC database is used before callook.info, so lookups work with no network. Exports add COUNTRY, CQZ,
  ITUZ and CONT.
- **ADIF import** adds contacts not already in the log (same call, band and mode within 2 minutes).
- **Record** writes the receive audio exactly as the radio sends it (8-bit, 7812 Hz WAV) to Music > BierWave
  Recordings; contacts logged while recording link to the file.
- **Transcribe (experimental):** Apple's on-device speech recogniser (no audio leaves the Mac; needs Dictation's
  on-device model). It does well on strong, clear SSB and poorly near the noise. Callsigns it hears in phonetics
  ("Kilo Zero Alpha Bravo Charlie") are offered as candidates; nothing is logged until you press Log. Transcripts
  are kept as one text file per UTC day.
- **CW decoder** (engine, `src/cw.rs`; app command `CW auto|<Hz>|0`, output `TRUSDX_CW {...}`): finds the strongest
  steady tone and turns it into text, with the CW Messenger's decoder. For choosing signals, replying and practice, use
  the CW Messenger tab: [docs/cw-messenger.md](docs/cw-messenger.md).

### CW Messenger tab

Read, compose and send Morse code, with a practice room that needs no radio. nG documents no USB command for CW, so it
is sent as a shaped tone in USB. CW transmit starts off, and **has been tested only on the simulated radio**: run the
dummy-load test in [docs/cw-messenger.md](docs/cw-messenger.md) first. That page also has the measurements, the safety
rules and the limits.

### Signing

CI builds an ad-hoc signed app (first launch: right-click, Open). For a Developer ID signed and notarised build,
add these repository secrets; the workflow then signs, notarises and staples automatically (`macos/sign.sh`):
`MACOS_CERT_P12` (base64 of the Developer ID Application certificate exported as .p12), `MACOS_CERT_PASSWORD`,
`AC_API_KEY_P8` (base64 of an App Store Connect API key), `AC_API_KEY_ID`, `AC_API_ISSUER`.

CI also runs the app in snapshot mode (`TRUSDX_SNAPSHOT_DIR=dir`) against the simulated radio, a TCI client and
a demo WSJT-X feed labelled `DEMO` with example callsigns (`macos/ci/`), and uploads a PNG of every tab.

## JS8Call and other sound-card programs

`audio-driver/` builds **BierWave Audio**, two virtual sound devices (BierWave RX, BierWave TX). Turn on
Settings > Sound devices in the app, then set the program to: input BierWave RX, output BierWave TX, rig
Hamlib NET rigctl at 127.0.0.1:4532, PTT by CAT. The app plays receive audio into BierWave RX and sends what the
program plays into BierWave TX to the engine (`DATA on|off`, `TXAUDIO <base64 f32le 48 kHz>`). A Hamlib `T 1`
keys only while that link is on, and the over gets the same checks as WSJT-X's (data segments for the dial the
radio reports, USB, not in the Tuner, firmware, time limit); it un-keys if the audio stops. Never on a KiwiSDR.

## Packet modem and KISS TNC (Reticulum, APRS)

`--kiss 8001` (on by default in the app) runs a built-in HF packet modem: 300 baud AFSK, mark 1600 Hz and space
1800 Hz in the USB passband, HDLC framing with CRC-16/X.25, five decoders spread ±60 Hz for mistuned stations.
It serves KISS over TCP on 127.0.0.1:8001 (Dire Wolf's port), so no other software sits between the radio and
the client. Frames are carried as-is: AX.25 for APRS, raw packets for Reticulum.

Reticulum (`~/.reticulum/config`):

```
  [[BierWave HF Packet]]
    type = TCPClientInterface
    interface_enabled = true
    target_host = 127.0.0.1
    target_port = 8001
    kiss_framing = True
    bitrate = 300
```

Transmit waits for a clear channel (carrier detect plus KISS p-persistence and slot time, which clients may set),
then keys through the same path as WSJT-X: licence data segments for the dial the radio reports, USB, not while
the Tuner has the radio, the time limit and the safety state. With a KiwiSDR, or without `--tx`, it receives
only and counts frames it could not send.

## Capture and replay

    cargo run --locked --release -- --port /dev/cu.YOUR_RADIO --dial-hz 7038600 --capture ng-rx.bin
    cargo run --locked --release -- --replay ng-rx.bin ng-rx.wav 7812
    cargo run --locked --release -- --replay ng-rx.bin ng-rx-legacy.wav 7812 --legacy

Capture is opt-in, capped at 16 MiB and refuses overwriting files. Replay strips CAT framing and writes native-rate mono 16-bit PCM without accessing the radio. Compare strict versus legacy parsing against real nG captures. The capture contains serial data; review before sharing. It is not timestamped and cannot establish arrival jitter or oscillator accuracy.

## Independent development boundaries

All additions are under rust-engine/ and its separate .github/workflows/rust-engine.yml workflow. The original Python files and branch refs are untouched. Do not merge this lab into the Python review branch without explicit review. No TX is wired to hardware: the safety state machine is tested independently, not deployed as a hardware interlock. The runtime stops on device failure rather than reconnecting indefinitely. It uses bounded UA2 retries, and counts intentionally unused idle audio separately from lost queued audio. A blocked serial or OS operation remains a potential issue; no hard real-time guarantee. The lockfile was generated by Cargo on CI and committed; subsequent builds use --locked.

## Rust-specific hardening audit

Read [RUST-AUDIT.md](RUST-AUDIT.md) for source evidence, engineering changes, migration gaps and test scope. Strict framing and 8N1 are now defaults. The audio queue uses a 60 ms prefill and 240 ms maximum software sample buffer. This does not include operating-system, USB or client latency. The resampler uses a fixed nominal rate and a 32-tap windowed-sinc kernel. After the 60 ms prefill, a proportional controller trims the resampling ratio in parts per million to hold the queue near 80 ms, which absorbs the difference between the radio's real sample clock and --rx-rate without dropping or repeating samples (simulated with 7800, 7812 and 7825 Hz radios: no gaps or drops, trim settles within ~20 ppm of the true offset; shown as rate_trim_ppm). The trim is a by-product of buffer control, not a calibrated clock measurement. TCI frames carry the TCI 2.1 header (channels 2, incrementing packet count), and recognised set commands are answered with the unchanged fixed state. See [INDEPENDENT-AUDIT.md](INDEPENDENT-AUDIT.md). Diagnostics distinguish deliberate buffering/idle silence, queue loss, resampler clipping, and estimated continuous sample arrival rate. TCI is still a one-client, localhost-only experiment; the configured dial is metadata, not hardware feedback.