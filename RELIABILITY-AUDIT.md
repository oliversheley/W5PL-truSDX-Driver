# Reliability audit — development branch

Status: experimental; not a release. The upstream repository and this fork's main branch are unchanged. Existing upstream credits and license notices remain intact.

## Changes and rationale

- Track uncertain TX before the first keying write. Try emergency RX on normal teardown and after reconnect if an earlier attempt failed. A sent RX command is **not** proof that the radio stopped transmitting.
- Use monotonic time for elapsed-time calculations, retry deadlines and test timing; retain UTC only for diagnostic timestamps.
- Reset stale RX timestamps, queued commands, caches and audio state on reconnect, retaining the uncertain-PTT latch.
- Bound the software receive queue to 80 chunks; cap individual serial reads to 512 bytes and drain buffered CAT delimiters. This is a memory/backlog limit, not a measured latency guarantee.
- Join per-connection workers before closing their resources or starting a new connection. If a worker fails to exit, stop instead of reconnecting over a live worker.
- Select named audio devices by direction and uniqueness using a single PortAudio instance. Missing or ambiguous named devices are errors rather than silent fallback. Require an unambiguous local radio port or use --serial-port.
- Add --receive-only: refuse driver PTT, TX/KY CAT commands and control-line/VOX PTT, set local radio RTS low. It is not a hardware interlock and does not override the radio's front panel or firmware.
- Request orderly shutdown on SIGINT/SIGTERM. The macOS launcher refuses to kill an existing driver process.
- Reject nonfinite TX gain. Add regression cases.

## Verification record

On the development driver at commit 5dff9fd0a43110e50e066ca8bb9883fbfbd7a001:

- 7 isolated Python checks passed: audio device direction/ambiguity, serial ambiguity/override, bounded queue, connection reset, worker join, shutdown flag, nonfinite gain rejection.
- 9 isolated Python checks passed: normal key/unkey, TX startup write failure, RX write failure, flush failure, unavailable serial port, receive-only refusal, shutdown refusal, stale RX stream refusal, idle cleanup.
- The functions were extracted from the pushed source and fingerprint-matched before execution (FNV-1a 32-bit: 10a44a82 and d74a029a). The harness used mock ports, audio metadata and a virtual clock for PTT checks. These are isolated function checks, not a complete execution of the repository tests.
- **Full suite verified:** GitHub Actions manual run [47968337656](https://github.com/oliversheley/W5PL-truSDX-Driver/actions/runs/47968337656) completed successfully at commit 89fb3c7cea749214704e0c9265a840b27f14c602. All three job logs were inspected: macOS 31/31 (16.323 s), Windows 31/31 (14.147 s), Ubuntu 31/31 (14.025 s), 93/93 total, zero failures/errors. The push and pull_request workflows for the same commit also reported success. Hardware remains simulated; PortAudio/BlackHole integration and actual RF behavior are not established by these tests.
- Real radio, macOS CoreAudio/BlackHole, nG firmware, sleep/wake, audio quality, duty-cycle and RF-state tests are not yet performed.

Run the full test suite on a clone:

    python3 -m venv .test-venv
    source .test-venv/bin/activate
    python -m pip install pyserial
    python -m compileall -q trusdx-txrx.py tests
    python -m unittest discover -s tests -v

The upstream Actions workflow also tests Linux, macOS and Windows. Enable Actions in this fork if disabled, then run the tests workflow on the development branch. Do not merge before full tests pass and remaining hardware-critical issues are reviewed.

## macOS validation (receive first)

Install Homebrew/Python and BlackHole 2ch following the upstream manual, then:

    git clone -b development/reliability-audit https://github.com/oliversheley/W5PL-truSDX-Driver.git
    cd W5PL-truSDX-Driver
    ./macOS/install.sh
    ./macOS/trusdx.sh --receive-only -v

WSJT-X: select DL2MAN (tr)uSDX or Kenwood TS-480, /tmp/trusdx, 115200 baud, PTT CAT, USB, BlackHole 2ch input/output. Disable all transmission in the app and verify the radio is receiving. The software receive-only option is defense in depth, not an assurance against hardware PTT. Use Ctrl+C for graceful stop.

If auto-detection finds multiple adapters, use --serial-port with the confirmed physical device path. Do not guess. Capture the exact nG firmware version, radio board/band variant and macOS version with test results.

## Release gates and known limitations

1. Full software suite on Linux, macOS and Windows: passed at 89fb3c7. Explicit compile checks were not run as a separate CI step; the tested driver was imported successfully on all three platforms.
2. On M4/macOS: receive-only FT8/WSPR decoding, 24–168 hour run, memory/CPU metrics, USB removal/reconnect and sleep/wake. Verify clean shutdown and stable CAT path.
3. On a suitable dummy load and at minimum/zero RF output where supported: qualified operator checks actual RF state with independent instrumentation; repeated FT8 and full ~111-second WSPR transmissions, software errors, serial interruptions and CAT disconnects. Do not test transmission until authorized, and avoid overheating the radio/dummy load.
4. Validate exact nG firmware protocol, audio timing and front-panel crash behavior. Existing timing constants target firmware 2.00x and have not been validated for nG.
5. Review unresolved blocking risks: serial flush and PortAudio calls may still block; a software timeout cannot unkey a radio over a physically disconnected USB connection. Thread shutdown timeout stops the process rather than racing a second serial writer; physical power-off may be necessary. TCP disconnect PTT behavior, maximum TX duration guard, robust device identity across reconnects, and parser fragmentation need more validation.
6. Only then consider native CoreAudio virtual device/app, menu bar UI, signed installer, and cross-platform distribution. Existing installer is script-based and requires BlackHole/PortAudio; no new signed package has been created.

No hardware pass, certification or production release is claimed.

## Phase 2 — TX watchdog, CAT transport and native receiver

- Default software TX duration limit: 150 seconds, configurable with --max-tx-seconds. Measured from the initial key write, not the last repeated PTT command. Timeout, TCP CAT session loss/replacement or a radio TX-audio error requests RX and latches a lockout until explicit RX or process restart. The lockout survives reconnects. A watchdog sharing the sole writer cannot preempt a blocked native call or guarantee RF off.
- TCP CAT tracks connection generations, preserves fragmented CAT commands, bounds buffering and socket waits, detects lost sessions, and closes its listener at process exit. TCP disconnection detection does not extend to the legacy virtual serial/PTY interface.
- Radio writes must report their complete length. Partial write failures preserve uncertain PTT state and attempt recovery. Audio reads wait for a full 20 ms block.
- Added tests for watchdog thresholds, repeated PTT, lockout, real loopback TCP disconnect, short serial writes, and an accelerated 5,530-block (~110.6 s simulated) WSPR-length audio path. These do not generate or validate a WSPR waveform over RF.
- Native Swift/AppKit receive-only supervisor and local .app builder added; actual audio still uses Python, PortAudio and BlackHole. The app is not notarized and has not been run on a physical Mac.
- CI compile checks added on all platforms, plus native macOS arm64 build. [Run 47969730849](https://github.com/oliversheley/W5PL-truSDX-Driver/actions/runs/47969730849) at 27886aa: Ubuntu 44/44, Windows 44/44, macOS 44/44 (132/132); all compile checks and native app build passed. A prior Windows run measured the USB quiet interval as 187 ms using the coarse monotonic clock. At 8bb9ac2 the test measurement was switched to perf_counter without weakening the assertion or changing the driver delay. Recheck CI for that revision.
- Apple recommends an Audio Server Driver Plug-in for virtual audio devices rather than AudioDriverKit. This is the selected direction for a future separate CoreAudio endpoint; no HAL plug-in is installed or implemented. See macOS/RECEIVER.md.

Remaining: real M4/BlackHole/WSJT-X reception and shutdown, exact nG firmware qualification, RF-independent confirmation of RX, blocked-call and cable-disconnection failure modes, real WSPR transmit endurance, native virtual audio endpoint, signing and packaging. Do not consider simulated test success to be hardware qualification.

## Phase 3 — station toolkit

Protection guards, JSON telemetry, passive WSPR SQLite logger, offline audio calibration, experimental headless TCI RX-only transport, native status/menu-bar UI and localhost remote bridge defaults are implemented. See [STATION-TOOLKIT.md](STATION-TOOLKIT.md) for usage, design decisions and limitations. CI run [47971367430](https://github.com/oliversheley/W5PL-truSDX-Driver/actions/runs/47971367430) at e821b1c passed 63 tests per platform, 189/189 total; native arm64 build passed. Later commits add live loopback TCI testing and development packaging. Check the latest CI results before use. All radio/telemetry/RF behavior remains hardware-unverified. No production release or signed installer has been made.
