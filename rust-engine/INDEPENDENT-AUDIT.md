# Independent audit — Rust engine (2026-12-07)

The Python branch's independent audit ([PR #3](https://github.com/oliversheley/W5PL-truSDX-Driver/pull/3),
`INDEPENDENT-AUDIT.md` on `development/independent-audit`) was mapped onto this engine. The engine is receive-only
and TCI-only, so several Python findings have no counterpart here. No radio, RF or Mac was used.

| Python finding | Rust engine | Action |
| --- | --- | --- |
| C1 driver could not start with defaults | Not present: README and Swift command lines parse, and the simulator runs | Regression test for the documented argument sets |
| H1 receive-only rejected Hamlib's FR0;/FT0;/FW; | No Kenwood CAT server; `protocol::rx_query` is unused | None. If a CAT server is added, Hamlib's Kenwood backend also sends FR0;, FT0; and FW; while polling |
| H2 TCI queue had no clock-drift control | **Present** (simulated, 10 min): a 7800 Hz radio got ~22,000 samples of inserted silence in the second half; a 7825 Hz radio sat at the 240 ms cap and dropped ~39,000 samples | Continuous ratio control: a proportional controller on the smoothed queue error trims the sinc resampler's step in ppm (`Resampler::set_rate_ppm`, ±5000 ppm limit), so no sample is ever dropped or repeated. Simulated afterwards: no gaps or drops at 7800, 7812 or 7825 Hz; the trim settles at −1518 / +18 / +1682 ppm against true offsets of −1536 / 0 / +1664 ppm; queue 42–81 ms after each frame. Shown as `rate_trim_ppm` in the status line |
| M1 bridge opened the radio with RTS high | Already sets RTS low and DTR high after open; a glitch at open remains possible | None |
| M2 unsynchronised radio writers | Single owner of the serial port | None |
| M3 TCI `channels` in the wrong header word, no packet count | **Present** (same layout) | Header per TCI 2.1: channels in word 7, incrementing count in word 8, reset at each stream start |
| M4 TCI ignored unsupported set commands | **Partly present**: vfo was answered, but modulation, split, rx_enable, dds and audio format sets with other values got no reply | Every recognised read or set for receiver 0 is answered with the unchanged fixed state |
| M5 Windows TCP port takeover | Rust's `TcpListener` sets no reuse option on Windows, so another local process using `SO_REUSEADDR` may be able to bind the same 127.0.0.1 port | **Not changed.** Closing it needs `SO_EXCLUSIVEADDRUSE`, which means a new dependency (socket2) or `unsafe` code (forbidden in this crate). The port carries receive audio only, with no PTT, so this is recorded as a low, Windows-only risk |
| M6 malformed IF fixture | No IF synthesis | None |
| L1 refused PTT not answered | No CAT PTT path | None |
| Follow-up: safety trips must act as a breaker | `safety::Safety` already does: a fault locks, a completed RX write or new audio leaves it `LockedOut`, and only `explicit_recovery()` clears it (test `wspr_and_deadline`). Still simulation-only, not wired to hardware | None |
| Follow-up: VOX removed, bounded serial drain | No VOX and no TX writes in this engine | None |
| L2 1 ms idle polling | Serial reads block (100 ms timeout); the TCI loop wakes every 5 ms while a client is connected | None |

Verification: `cargo test --locked --all-targets` and `--release` pass (34 tests); clippy correctness lint is
clean, with the same two style warnings as before. A real WebSocket client against the release binary in
`--simulate` mode got the fixed-state replies to tuning attempts, then 250 consecutive frames with channels 2,
packet counts 0–249 in order, and no silent frames after priming. Not tested: physical radio, nG firmware, WSJT-X's
TCI client, and Windows (the workflow runs on push to `development/rust-engine` or by manual dispatch).
