# Firmware and field-report audit — 2026-12-07

Scope: our development driver, legacy 2.00x CAT documentation, public nG announcements, upstream operator reports and competing application bug reports. This is a software audit, not an nG hardware qualification. The official nG download page and forum could not be retrieved during this audit, and no authoritative nG byte-level protocol or source snapshot was obtained.

## Evidence and implications

- [DL2MAN CAT protocol](https://dl2man.de/5-trusdx-details/): 115200 baud on recent legacy firmware; DTR high, RTS low in receive; unsigned 8-bit audio begins with US and ends at a semicolon; documented RX rate 7825 Hz. The old driver uses measured 7812 Hz and deliberately uses two stop bits for TX pacing, based on W5PL's 2.00x tests. Do not assume the nG sample rate or pacing is the same.
- [DL2MAN July 25 development status](https://www.youtube.com/watch?v=Ctun_5zIkZc), [August 14 nG introduction](https://www.youtube.com/watch?v=dgML9BnG-2s), [October overview](https://www.f5git.ovh/2026/10/trusdx-ng-next-generation-firmware.html?m=0): rewritten firmware, AGC, calibration wizard, ALC, PA protection and streaming improvements are reported. Exact CAT commands, rates, protection telemetry and compatibility remain unverified. Avoid EEPROM/calibration writes or guessed queries.
- [FT8CN issue 123](https://github.com/N0BOY/FT8CN/issues/123): community analysis of split US marker and a reproducible parser exception. Also reports of radio audio disappearing while CAT still works, and intermittent USB/RFI symptoms. These are not evidence of the same exact bug in our Python code; they motivate split-boundary tests and independent stream monitoring.
- [W5PL issue 1](https://github.com/jwheeler188/W5PL-truSDX-Driver/issues/1): garbled TX despite valid CAT/PTT; upstream fixed legacy pacing. [Issue 2](https://github.com/jwheeler188/W5PL-truSDX-Driver/issues/2): operator G4BWQ reported post-TX audio loss resolved by disabling Semi-QSK and automatic CQ, and low RF power affected by audio gain and radio TX drive. These settings and fixes refer to 2.00x, not verified nG settings. [Issue 3](https://github.com/jwheeler188/W5PL-truSDX-Driver/issues/3): positive Arch Linux operating report.
- [W5PL release notes](https://github.com/jwheeler188/W5PL-truSDX-Driver/releases): 2.00x front-panel resets, boot loops, TX pacing and audio recovery. [Other community review](https://www.truehamfashion.com/2024/05/trusdx-for-digital-modes-review.html): reports loss of RX audio requiring restart.

## Confirmed code findings and pushed changes

| Finding | Change |
| --- | --- |
| RX semicolon delimiter treated as audio; previous test expected the false sample | Strip framing bytes and correct regression expectation |
| USB read boundaries could break CAT/US parsing | Incremental parser retains candidates and markers across fragments; all split positions and one-byte reads tested |
| Marker-only and delimiter-only input could mark RX audio fresh | Update RX freshness only for actual parsed samples |
| Parser state could outlive PTT and swallow a new US marker or TX error | Epoch invalidation on key/unkey; reset buffer and invalidate old RX freshness |
| Default physical serial RTS was high outside receive-only | DTR high and RTS low at local open, retaining compatibility CLI flag; USB hardware may still glitch lines on open |
| RX-only denylist was too narrow | Explicit supported CAT subset; reject unsupported setters and malformed commands; headless remains fixed dial |
| Arbitrary setters interrupted the keyed audio stream | Refuse unrelated commands during TX; queue only recognized FA/FB/MD changes |
| Deferred commands poisoned actual frequency cache and grew indefinitely | Coalesce latest command per type; keep cached reply until radio actually reports a new value |
| Buffered commands could survive a disconnected radio | Drop pending CAT input before startup; emergency unkey latches explicit RX/restart requirement |
| Unchecked block sizes, TX sample rate and buffer settings | Validate at entry; require TX sample rate to fit selected serial line format |
| Serial descriptions may be missing | Null-safe discovery |
| Fixed 7812 vs documented 7825 Hz assumption | Add --rx-rate and matching TCI --source-rate, expose measured continuous received sample throughput in JSON. Retain prior default pending real measurements. |

## Unresolved issues / release blockers

1. Strict framed and legacy unmarked audio are inherently different. Legacy fallback cannot unambiguously distinguish arbitrary unmarked U8 bytes from ASCII-looking CAT; strict mode may discard audio from old firmware. Do not select strict mode automatically for nG without evidence.
2. Queue size is chunk-based, not sample-time-based; jitter and the inherited sample-repeat/drop correction need real waveform and latency testing. TCI linear interpolation and UDP do not guarantee correct sample timing or loss detection. No claim of weak-signal decode sensitivity improvement.
3. Legacy remote bridge still shares writes and watchdog across threads; its parser and loss-of-USB uncertain state require dedicated tests. Use local USB for initial tests; no unattended remote TX.
4. WSJT-X/Hamlib may need additional benign CAT commands; the receive-only allowlist deliberately rejects unknown commands. Verify against actual clients rather than silently forwarding new setters. Legacy 2.00x IF field emulation is not validated on nG.
5. No direct evidence that nG retains 2.00x menu layout, sample rate, error codes, return-to-RX timing, supported CAT sensors, or calibration behavior. Do not automate gain, calibration, band hopping or power control based on old menus. No hardware SWR, PA current, voltage or RF confirmation.
6. A serial write/flush or native audio call can still block. Physical unkey confirmation and power-off remain necessary after an uncertain state. Software RX mode is not a hardware interlock. Firmware CQ/VOX settings, USB line transitions and physical PTT are outside the software's control.
7. Before distribution: original source licensing notices remain applicable; no signed/notarized package or hardware qualification has been completed.

## Receive-only evidence collection

Confirm the exact nG version shown on the radio, board/band variant, OS and USB device path. Start with actual radio in USB, correct dial and all hardware TX automation disabled; disable TX in WSJT-X and use a suitable dummy load for initial bench checks. Do not change calibration settings through CAT.

    ./macOS/trusdx.sh --receive-only --cat-tcp 4542 --json-status -v --rawlog ng-rx.txt

Run first with legacy compatibility defaults. Collect several minutes of reception, measured RX throughput, logs and WSJT-X decoding observations. After that, compare an explicitly framed run using --strict-rx-framing. Set --rx-rate only after observing the rate; headless TCI source-rate must match. The diagnostic rate estimates sample arrival throughput, not a precision oscillator calibration. Raw logs contain radio/serial data; inspect before sharing.

Test USB reconnect and repeat RX-only reception. Record firmware identity and sample framing before enabling any licensed supervised RF tests. Use dummy load, independent RF meter and suitable power limits for eventual TX tests. Keep the pull request draft.

## Verification

The phase 4 parser/recovery commit 7a7824d passed the macOS, Windows and Linux workflow [47973289220](https://github.com/oliversheley/W5PL-truSDX-Driver/actions/runs/47973289220). The subsequent rate-diagnostics commit has additional tests; see current CI for results. The tests are simulated or loopback and do not establish actual nG behavior.

## Update: nG operating guide and further bench reports (2026-12-07)

- [DL2MAN nG guide, section 9](https://dl2man.de/ng): 115200 8N1; RX 7812.5 B/s unsigned 8-bit; **TX consumed at
  4807.69 B/s, surplus discarded** (resample to 4808 Hz, nothing above 2404 Hz); TX audio starts at the first byte
  ≥ 0x80 (no `US`); start with ~150 ms of 0x80, keep the wire lead ~40 ms in 10–20 ms blocks, end with ~60 ms of
  0x80 then `;` `RX;` `UA2;`; `;` in TX audio maps to 0x3A, and in RX the firmware shifts 0x3B to 0x3C; new
  `AG0nn;`/`GTn;` (no answer). Changelog: nG0.244 sends nothing unrequested after power-on; nG0.246 ends every reply
  with `;`. The driver's `--firmware ng` profile implements this; it is not yet tested on air.
- The 7825 Hz on the legacy page disagrees with the nG guide (7812.5), a bench measurement on 2.x (7812.3, sdroxide
  PR 498) and other drivers (7812.5). The 7812 default stays (64 ppm from 7812.5, absorbed by the buffers).
- [sdroxide PR 498](https://github.com/dividebysandwich/sdroxide/pull/498) bench on 2.x: opening the port resets the
  radio and toggling DTR resets it again (DTR is wired to the processor reset). The driver holds DTR high and never
  toggles it; each reconnect still resets the radio, which the 3 s startup wait covers.
- macOS: tcdrain is known to hang (CPython issue 97001) and multi-second tcdrain stalls were measured with this
  radio ([trusdx-mac-audio-bridge 0.3.0](https://github.com/jasiek/trusdx-mac-audio-bridge/releases/tag/v0.3.0)).
  The driver's drain no longer calls tcdrain once the output queue is empty.
