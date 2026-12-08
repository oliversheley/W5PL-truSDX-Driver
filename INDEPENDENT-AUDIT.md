# Independent engineering audit — development/independent-audit

Date: 2026-12-07. Base: `development/reliability-audit` at f6588e5 (77 tests passing). Scope: the whole driver, the
network bridge, the TCI receive bridge, the native macOS supervisor, the tests and the existing audit documents.

No radio, no RF and no Mac were available. Everything below is labelled as **verified** (reproduced here by running
real code or a real external program), **simulated** (a model of the radio, the clock or the client), **spec**
(checked against a published specification), or **review** (found by reading the code, not reproduced).

## How it was checked

- Every module and every change since `main` was read; upstream (`main`) was used to tell inherited behaviour
  from new behaviour.
- The 77 tests were run, then read for what they actually exercise. New tests were also run against the
  unmodified base branch, to confirm that they fail there (they are not tautological).
- **Hamlib:** `rigctl` 4.5.5 (Ubuntu package), model 2028 (Kenwood TS-480), against the driver's real TCP CAT
  server and CAT threads, with the test suite's simulated radio behind them. Hamlib's current `RIG_MODEL_TRUSDX`
  reuses the same Kenwood/TS-480 functions, but the newer Hamlib could not be built in this sandbox, so the
  dedicated truSDX model and WSJT-X itself were **not** run.
- **TCI:** frames checked against *TCI Protocol 2.1* (ExpertSDR3/TCI) and against WSJT-X's and JTDX's
  `Data_Stream` declarations. Queue behaviour was simulated with a virtual clock and jittered packet arrival.
- **CAT protocol:** DL2MAN's (tr)uSDX CAT page (TS-480 subset, UA/US streaming extensions, DTR high and RTS low in
  receive, RTS high may key CW/PTT). The nG firmware protocol is still unpublished; nothing here is nG-verified.

## Findings by severity

### Critical

**C1. The driver could not start with its default options (verified, fixed).** Commit a5f4d90 added a check that
the TX rate fits the serial line: `tx_rate <= 115200 // (9 + stop_bits)`. With the default 2 stop bits that is
`10472`, and the default rate is `10473`. Every documented command, including `./macOS/trusdx.sh --receive-only`
and the native receiver app, exited at once with `error: invalid audio block/rate`. No test ran the entry point,
so all 77 passed. Fix: the limit is the rounded line capacity (115200/11 = 10472.7 → 10473; 11520 with 1 stop bit),
the checks moved into `validate_args()`, and new tests run the real script as `__main__` with the defaults and
with the documented command lines.

### High

**H1. Receive-only mode broke Hamlib frequency and PTT polling (verified, fixed).** Hamlib's Kenwood backend sends
`FR0;` (receive on VFO A) and `FW;` (filter query) while polling. Receive-only rejected both with `?;`, so
`rigctl` `get_freq`, `set_freq` and `get_ptt` failed with `Protocol error` in receive-only mode, although they work
in normal mode. That is the recommended first-test mode. `FR0;`, `FT0;` (VFO A, no split) and `FW;` are now
allowed. None of them keys the radio; `FR1;`, `FT1;`, `FW` setters and all TX/KY commands stay refused. After the
fix, rigctl `f`, `m`, `F`, `M` and `t` succeed in receive-only mode. Real WSJT-X with the truSDX Hamlib model is
still unverified.

**H2. The TCI bridge could not hold a long receive session (simulated, fixed).** Nothing tied the bridge's 48 kHz
output clock to the radio's sample clock. In a virtual-clock simulation (10 min, jittered 1–5 ms packet arrival,
bridge set to 7812 Hz):

| Radio rate | Before | After |
| --- | --- | --- |
| 7825 Hz (documented) | queue grew to the 0.5 s cap (480 ms latency); 25,051 samples dropped | 80–84 ms, no drops |
| 7800 Hz | 3,815 of 30,000 blocks padded with silence | 40–44 ms, no gaps |
| 7812 Hz | 7 short gaps (queue sat near empty) | ~61 ms, no gaps |

Fix: audio starts once 80 ms is queued (and restarts that way after an underrun). The queue is then held near
80 ms by dropping or repeating up to 4 samples per 960-sample block (at most 0.42%, one sample at 48 kHz =
20.8 µs). A regression test runs the same simulation. Not measured with a real radio or decoder.

### Medium

**M1. The network bridge opened the radio with RTS high (spec, fixed, hardware-unverified).** pyserial asserts RTS
on open unless told otherwise, and the bridge only lowered it with `--rts-low`. DL2MAN's CAT spec says RTS low in
receive and that RTS high may key CW/PTT. The local driver already forced RTS low on this branch; the bridge now
does the same, and `--rts-low` is accepted but no longer needed. USB adapters may still glitch the lines on open.

**M2. The bridge had several unsynchronised writers to the radio (review, fixed, not reproduced).** The client
thread (`forward`), the watchdog (`unkey` and its `;RX;` `;UA2;` retry loop) and the stop handler all wrote to the
serial port, and the retry loop runs while the laptop may be forwarding CAT. A safety `;RX;` could land inside a
forwarded command. All radio writes now go through one lock. A stress test with a PTY in place of the radio did
not reproduce an interleave before or after the change; the fix rests on review.

**M3. TCI frames put `channels` in the wrong header word and never counted packets (spec, fixed).** TCI 2.1:
`receiver, sample_rate, format, codec, crc, length, type, channels, count, reserv[7]`. The bridge wrote `channels`
into the `count` word. WSJT-X and JTDX ignore words 7–15, so they were unaffected; TCI ≥1.9 clients were not. The
old test asserted the wrong layout (it restated the code); the new one asserts the spec.

**M4. The TCI server ignored set commands it would not apply (spec, fixed).** TCI 2.1 servers answer an unsupported
set with the current value. Silence left a client (e.g. a WSJT-X band change) waiting for its timeout. Recognised
reads and sets are now answered with the unchanged fixed dial, USB, no split and TX off. Nothing tunes or transmits.

**M5. On Windows another local process could take over the TCP CAT port (review, fixed).** `SO_REUSEADDR` on
Windows lets a second socket bind the same port. The listener now uses `SO_EXCLUSIVEADDRUSE` on Windows. The
regression test is only meaningful on the Windows CI runner.

**M6. The simulated radio's IF reply was malformed, so IF handling was never tested (verified, fixed).** The
fixture returned 37 bytes; a TS-480 IF reply is 38. Hamlib rejected it (`expected = 37, got 36`), and the driver's
IF synthesis (which requires 38 bytes) never ran in any test. The fixture is now 38 bytes, and new tests cover IF
synthesis and `--forward-if`.

### Low

- **L1. Refused PTT was left to time out (fixed).** Under watchdog lockout, `KY`, and in headless mode, refused
  commands now get `?;` at once instead of three 500 ms Hamlib timeouts.
- **L2. Idle wake-ups (verified, reduced).** The CAT/TX thread polled every 1 ms even when no transmission was
  possible. It now polls every 5 ms in plain receive, and every 1 ms when TX is or may be active (or with VOX).
  Harness: about 2,050 down to 1,320 voluntary context switches per second; 4.6% down to 3.1% of one core (Linux
  container, including the simulated radio). Not measured on Apple Silicon.
- **L3. Deprecation warnings (fixed).** `datetime.utcnow()` is deprecated in Python 3.12+, and the warning prints
  because the driver runs as `__main__`. It now uses a timezone-aware equivalent with the same log format.
- **L4. Documentation contradicted the branch (fixed).** The manual said Ctrl+C restarts the driver, that starting it
  again kills a running copy, and that RTS is high by default. The bridge script had lost its executable bit.

## Follow-up decisions (implemented after the first review)

1. **Driver VOX removed.** `handle_vox` keyed only when a 20 ms block's minimum was exactly 64 and its maximum
   exactly 191 (full scale before the original's `// 512` became `// 256`), and with `--vox` set, every other block
   un-keyed even a CAT transmission. A working VOX would key the radio on any loud audio, and digital modes have CAT
   PTT, so `--vox` is gone (argparse now rejects it). The radio's own front-panel VOX should still be OFF.
2. **Safety trips are a breaker.** A duration, duty, clipping, client-loss or radio-error trip, and any emergency
   un-key, now locks TX out until the driver is restarted. The app's `RX;` is still always sent to the radio, but it
   no longer clears the lockout. WSJT-X sends `RX;` after every transmission, so before this a trip only lasted
   until the app's own un-key. Refused TX prints what to do.
3. **Bounded drain.** Every radio `ser.flush()` (tcdrain, no timeout on macOS/Linux) became `drain()`. It polls
   `out_waiting` and raises `SerialTimeoutException` if the queue makes no progress for 1 s, which the existing paths
   treat as an uncertain TX (emergency RX, lockout). Ports without `out_waiting` (socket://) still use `flush()`.
   **Hardware-unverified:** a CH340 that reports `out_waiting` wrongly would turn into a false trip, and once the
   kernel queue is empty the final tcdrain can still wait on the adapter. Watch for `radio output stalled` on the M4.

## Findings not changed (hardware needed)

1. **The RX elastic buffer counts USB chunks, not samples (review, inherited, on-air tested by W5PL).** Chunks are a
   few to a few hundred bytes, so both the latency band (6–30 chunks) and the correction rate (one sample per chunk)
   vary with USB timing. A sample-based jitter buffer with a bounded correction rate (like the TCI fix) is
   recommended, but only after measuring real chunk sizes with `--rawlog`/`-v` on the M4.
2. **TX sample timing depends on the CH340 baud accuracy (review).** The radio plays each byte as it arrives, so the
   UART clock sets the TX sample rate. Any mismatch with the audio clock slowly grows or drains the 40 ms prefill
   over a 111 s WSPR transmission. Measure it with a dummy load and a calibrated receiver before relying on long
   transmissions.
3. **If the TX worker does not stop, the driver exits without attempting RX (review).** This is deliberate (no
   second writer). With the bounded drain this is now much less likely, but the warning stays.
4. **`/tmp/trusdx` lives in shared `/tmp` (review).** Another local user could pre-create the name. This is low risk
   on a single-user Mac; a per-user path (`$TMPDIR`) with a compatibility symlink would close it.
5. **Strict versus legacy RX framing, nG protocol and sample rate:** unchanged and still unverified; see
   FIRMWARE-AUDIT.md.
6. **The network bridge keeps its own per-transmission safety un-key** (mute until the driver's `RX;`), not a
   breaker. The driver's own 150 s watchdog trips first and is now a breaker.

## What the tests do and do not show

- **Verified here:** startup validation and entry point; CAT parsing and splitting; receive-only allowlist against
  real Hamlib (TS-480 model); IF synthesis; TCP CAT loopback, disconnect and exclusive bind; the network bridge's
  stall un-key, mute-until-RX and loopback-only default, run as a real process on a PTY.
- **Simulated:** all radio behaviour (`FakeRadio` follows measured 2.00x behaviour, not nG); radio and audio clocks;
  TCI queue behaviour.
- **Not tested:** any physical (tr)uSDX or nG firmware; RF state; CH340 modem lines; PortAudio/BlackHole/CoreAudio;
  WSJT-X, JS8Call or JTDX GUIs; Hamlib's dedicated truSDX model; the Swift app (no macOS here, so it relies on CI
  for its build); Windows behaviour except through CI; long-duration memory and CPU on Apple Silicon.

## Verification

- Before: 77 tests, all passing, while the driver could not start.
- After: 91 tests, all passing locally on Linux (Python 3.13, `-W error::DeprecationWarning`). Compile check passes.
- 14 tests were added and 3 TCI tests rewritten. Run against the unmodified base branch, the command-line,
  receive-only Hamlib, refused-PTT, idle-poll, TCI priming/drift and TCI layout/reply tests fail there. The IF
  synthesis, bridge smoke and exclusive-bind tests pass on both. That is expected: the driver's IF logic was sound
  (only the fixture was wrong), the bridge tests guard existing behaviour, and the bind test only means something
  on Windows.
- CI run [47977687498](https://github.com/oliversheley/W5PL-truSDX-Driver/actions/runs/47977687498) at 0db4776:
  Ubuntu 91/91, macOS 91/91 plus the native arm64 app build, Windows 91 with 89 passed and the 2 PTY bridge tests
  skipped. The exclusive-bind test passed on Windows.

## Recommended next steps (in order)

1. Run the receive-only qualification in FIRMWARE-AUDIT.md on the M4 with this branch: driver start, rigctl/WSJT-X
   CAT with the DL2MAN model, `--json-status` observed RX rate, and `-v` chunk statistics.
2. Replace the chunk-count RX elastic buffer with a sample-based one, using the measured chunk sizes.
3. Once licensed: un-key timing and the bounded drain on a dummy load with an independent RF indicator.
4. Try the TCI bridge with WSJT-X's TCI client on 40 m or 20 m WSPR reception before relying on it.
