# BierWave field notes: likely issues, compatibility and feature ideas

Compiled 2026-12-08 from forum and project research before the first radio arrives. Each item says what was reported,
what BierWave already does about it, and what is still open. Check every item against the real radio; forum reports are
anecdotal and firmware changes often.

## 1. The big one: which firmware is on the radio

The (tr)uSDX ships with one of two firmware families, and they are not compatible on the wire.

| | nG (DL2MAN "next generation") | 2.00x (classic) |
|---|---|---|
| RX audio rate | 7812.5 B/s | 7825 B/s |
| TX audio rate | 4807.69 B/s (20 MHz / (64 x 65)); faster input is discarded | 11520 B/s, or the arrival rate if sent continuously |
| TX passband | low-passed below 2404 Hz | wider |
| `;` escape in audio | 0x3B -> 0x3A | 0x3B -> 0x3C |
| Level control | `AG0nn;` (00-31), `GTn;` (0 off, 1 on, 2 DIGI), no reply to either | TS-480 subset (`AG0`, etc.) |
| Serial | ~113,636 baud in practice (115200 nominal, -1.36%) | 115200 since 2.00t |

**BierWave today:** RX works on both (`--legacy` framing for 2.00x; the rate trim absorbs 7825 vs 7812.5). TX is nG only.
As of this commit, `--tx` together with `--legacy` is refused, so a 2.00x radio cannot be keyed with wrongly paced audio.

**Open:**
- Detect the family automatically. Candidates are the version on the boot screen, the `ID;` reply, and the escape byte
  seen in the RX stream (0x3C appears only on 2.00x). The repo's Python driver transmits on 2.00x at 10473 B/s and was
  tested on air on 2026-11-08, so a 2.00x TX path is possible later.
- On arrival: read the version on the radio's boot screen before anything else.

## 2. Serial and USB

- **Opening the port resets the radio.** DTR is wired to reset. Hamlib and some apps reopen the port and reboot the radio
  mid-session. *BierWave:* opens once, holds the port, waits 3 s for boot. Done.
- **CH340 USB chip:** use Apple's built-in driver. The WCH vendor driver is a common source of trouble on macOS.
  Port names vary (`tty.usbserial-110`, `-410`, and so on). *BierWave:* lists ports. Feature: auto-pick the CH340 port.
- **The "US" audio marker can be split across reads.** It crashed other apps' parsers (FT8CN #123). *BierWave:* the parser
  is incremental and tested byte by byte. Done.
- **RX stream stalls after TX.** The Mac audio bridge project resets with `UA0`/`UA1` and has a 2 s stall watchdog.
  *BierWave:* sends `RX;` `UA2;` after TX and retries UA2 a bounded number of times. Open: an RX stall watchdog during
  long sessions, with the UA reset, shown in Diagnostics.
- **Don't send CAT queries during TX.** *BierWave:* no tuning or stream restarts while transmitting. Done.
- **Plain `TX;` keys the microphone, not CAT audio.** Use `TX0;`. *BierWave:* uses `TX0;`. Done.
- **Cable and RF problems.** A Digirig cable with the mic/key plug inserted broke CAT for one user. Others needed ferrite
  chokes on USB and the coax. Semi-QSK destabilises CAT on 12 V. Advice for the operator: turn Semi-QSK off, use clip-on
  ferrites, use a real dummy load for first TX, and keep the coax away from the USB cable.
- **2.00t was buggy, and 2.00w changed CAT and broke FT8CN.** If the radio is on 2.00x, note the exact letter.

## 3. nG specifics

- **TX blocked by protections:** nG refuses TX for SWR, ID and undervoltage, showing "TX BLOCKED: SWR/ID/U</U>".
  On USB power only (below 6 V) the current limit is 300 mA, so output is well under 0.5 W.
  Feature: show "radio refused TX (check SWR or supply)" when keyed but no TX audio is consumed.
- **BAND menu can show the wrong band after a CAT QSY.** This is cosmetic on the radio, and the dial is still right. *BierWave:*
  confirms the tune by reading the radio's frequency back. Done.
- **Firmware fixes worth having:** nG0.244 (no unsolicited output after power-on) and nG0.246 (CAT reply termination).
  Current version is nG0.256. Feature: warn below 0.246.
- **TX offset:** nothing above 2404 Hz can be sent, and the filter rolls off around 2.1 kHz. *BierWave:* the README says to keep
  WSJT-X TX offset at 200-2000 Hz. Open: clamp or warn automatically.

## 4. Audio level and signal quality

- **8-bit audio is easy to overdrive.** Bridge authors warn that a high level splatters. Keep WSJT-X Pwr low, aim for the
  lowest drive that gives full power, and check on a second receiver (KiwiSDR) if possible.
- **Frequency drift:** the stock radio uses an uncompensated 27 MHz crystal. Expect drift in the first minutes after power-on
  and as the PA heats during long FT8 overs. A TCXO upgrade board exists. *BierWave:* the drift trim handles the audio clock, not
  RF drift. Feature: a "warming up" note for the first 10-15 minutes, and a drift readout from decoded stations' offsets.
- **Duty cycle:** FT8 runs 50% duty cycle at full carrier, which is hard on the BS170 PA. Keep power modest and watch heat. *BierWave:*
  has a per-over TX time limit. Feature: an optional cooldown or duty cap.

## 5. WSJT-X and TCI

- **TCI PTT never arrives (open bug here):** WSJT-X 3.0.2 has not sent `trx` to BierWave in tests. Every macOS TCI guide
  says to set PTT Method to **CAT** with a TCI rig. Check that setting first, then capture WSJT-X's CAT trace.
- **WSJT-X needs one Retry after an engine restart.** This is WSJT-X behaviour and can't be fixed from our side.
- **macOS audio note in the WSJT-X guide:** with external audio devices, TX audio can jump to the built-in device after a
  few overs; 44100 Hz is the suggested workaround. TCI avoids Core Audio entirely, which is one reason to prefer it.
- **JS8Call-improved** (2.4+, active, Mac builds) does not advertise TCI. JS8 users need Hamlib plus a virtual audio
  device, or a later TCI release. Feature candidate: a rigctld-compatible port.
- Other TCI servers drop a PTT-owning client that stops answering keepalives and unkey after about 15 s. *BierWave:* unkeys
  when the owning client disconnects or the watchdog trips. Done.

## 6. Status after BierWave 0.5 (2026-12-08)

BierWave supports nG firmware only. Everything from the list below was built and tested against the simulated radio
(no real radio yet, no transmission).

| Item | Status |
|---|---|
| Firmware check | Done: measured from the receive rate after 30 s (nG 7812.5 Hz, 2.00x 7825 Hz). Transmit is refused on anything but nG. Green "nG" chip in the top bar. |
| 2.00x transmit | Not built: nG only, by decision. `--tx --legacy` is refused. |
| RX stall watchdog | Done: `;UA0;UA2;` reset after 2 s of no audio, counted in Diagnostics. |
| TX offset check | Done: the engine measures the transmitted tone; warns above 2050 Hz and above the 2404 Hz limit. The app also warns as soon as WSJT-X's TX offset is above 2000 Hz. |
| Radio refused TX | Done: if receive audio keeps arriving 0.6 s after `TX0;`, the engine un-keys and says to check SWR, ID and supply. Not a lockout. Assumes nG stops streaming while keyed (true per the nG guide; confirm on the radio). |
| Drive helper | Done: clipping and very-low-level warnings per transmission. AGC (Off/On/DIGI, `GTn;`) and volume (`AG0nn;`) controls, re-applied on every connect. |
| Warm-up and drift | Done: "Warming up" for 15 min after the port opens; drift in Hz/min from WSJT-X decodes. |
| Port auto-select | Done: Settings defaults to Automatic (the CH340). Warns if WCH's driver is in use. |
| Hamlib port | Done: rigctld-compatible on 127.0.0.1:4532 (frequency and mode; PTT refused). Checked with Hamlib 4.5.5's rigctl (tests/hamlib.sh, also in CI). |
| PSK Reporter | Was already there; added a "Heard by" list (farthest first, SNR, band, age). |
| Log interleaving | Found during testing and fixed: engine log lines could split status and waterfall lines. |

### To confirm on the radio
- nG does not answer the set command `FAn;` (only the `FA;` query). The engine's FA reply counting depends on it; a capture of one tune will show.
- nG stops its receive stream while keyed (radio-refused detection depends on it).
- After a reconnect, `auto` waits for the radio in the same USB socket.

### WSJT-X TCI PTT: resolved, not a bug (2026-12-08)

The earlier "WSJT-X never sends `trx`" came from how the tests clicked WSJT-X. Background clicks through macOS accessibility
toggle a Qt check button's look (Tune and Test PTT turn red) without running its click handler, so WSJT-X never asked
for PTT. Re-tested with WSJT-X's own trace log (a `wsjtx_log_config.ini` in `~/Library/Preferences` writing to a folder
of your choice) and real mouse clicks, against the simulated radio:
- Receive-only engine: `trx:0,true` sent by WSJT-X, refused by BierWave in 0.4 ms (`trx:0,false`).
- Transmit enabled, Technician, 28.1246 MHz: keyed and confirmed in 9 ms (dial re-read included), 6.8 s of tune audio
  (33,288 bytes, 15 bytes underrun, none dropped, 343 TCI audio packets), un-key confirmed in 58 ms.
- BierWave's transmit check reported 31% clipping with WSJT-X's Pwr slider at maximum, and a tone of 1180 Hz against a
  1500 Hz TX offset. That mismatch is still to be explained.
- After a refused key, WSJT-X re-sends the key request when Tune is released, then the release ~0.3 s later.

## 7. Original feature list, by value

1. Firmware family detection with a version chip (nG 0.256 / 2.00x), and TX enabled only for a supported family.
2. 2.00x TX path (11520 Hz pacing, 0x3C escape), validated on a dummy load.
3. RX stall watchdog with an automatic UA reset, counted in Diagnostics.
4. TX-offset clamp or warning above 2000 Hz on nG.
5. "Radio refused TX" detection (SWR, ID, low voltage) with a plain-English hint.
6. Drive-level helper for `AG0nn`/`GT2` (DIGI) on nG, plus an overdrive warning.
7. Warm-up and drift indicator.
8. Auto-select the CH340 port, and warn if the WCH driver is installed.
9. A Hamlib (rigctld) compatible port for JS8Call, fldigi and loggers.
10. PSK Reporter / WSPRnet spot view for "where did my signal go".

## First transmit on the radio (2026-12-09, dummy load)

WSJT-X Tune on 14.074 MHz + 1500 Hz exposed a TCI transmit bug: we asked for 960 in the TX_CHRONO `length`
word as stereo frames, but WSJT-X/JTDX treat `length` as floats over both channels. They fill 960 floats
(480 frames) and send a 1920-float buffer whose second half is uninitialised memory. Result: "non-finite
sample" rejections, 111 k underrun bytes, 10.8 % clipping and a tone of 910 Hz (the 1180 Hz seen on the
simulator had the same cause). Fixed in 20a9694 (request 2 x frames, read only `length` floats). Retest:
tone 1500 Hz, clipping 0.00 %, underrun 55 bytes (lead-in only), 33 790 bytes sent in about 7 s
(4 808 B/s expected), receive resumed after un-key.

## Dummy-load test matrix (2026-12-09, mains then LiPo battery)

| Test | Result |
|---|---|
| FT8 free-text over (Tx5 "DUMMY LOAD", 20 m) | 13 s, 65 946 B sent, max tone 1540 Hz, 0 % clip, 9 B underrun |
| HALT TX during Tune | un-keyed, WSJT-X halted over UDP |
| Tune at 14.1987 MHz (phone segment) | refused; WSJT-X now halted too (it ignores trx:false while tuning) |
| Tune on 40 m | 1500 Hz, 0 % clip |
| 30 s limit (battery) | un-keyed at 30.0 s, one warning, one WSJT-X halt, locked out until restart |
| Firmware check after a band change (battery) | first window read 7805 Hz (unknown, TX blocked), nG on the next minute; warning now logged once |

Notes: WSJT-X 3.0 has its own ~90 s Tune timeout, shorter than our 150 s default. After Xcode Run, a second
idle BierWave copy sometimes appeared (two menu-bar items); quit the one that says "Engine stopped".

## Modes and the Tuner tab (2026-12-09, radio on battery, dummy load)

- nG over CAT: `MD1;` LSB, `MD2;` USB and `MD3;` CW are set and read back. `MD4;` (FM) and `MD5;` (AM) are
  ignored: the radio keeps its mode. The Tuner strikes those buttons through after the first try and hears
  AM broadcast in USB on the carrier.
- The radio was found in **LSB at 14.074 MHz**: the band had been changed to 80 m on the front panel (80 m
  and 40 m default to LSB) and BierWave tuned back by frequency only. Transmissions after that went out on
  LSB (into the dummy load). Fixes: the engine now reads the mode (`MD;`) on connect and sets USB if needed,
  asks `MD;` with the dial before every key-up, and refuses to key unless the radio reports USB.
- Each retune pauses the radio's audio briefly. Counted as a slow clock, a band sweep read -0.5 % and the
  firmware check fell to "unknown (7764.7 Hz)"; the 7805 Hz reading after a band change was the same effect.
  A retune now starts a new sample-rate window.
- Tuner tab checks on the radio: open → `TUNER on`, three WSJT-X Tunes refused ("the Tuner tab has the
  radio") and WSJT-X halted each time, WSJT-X input silent. Leave → USB set and confirmed, back to 14.074 MHz,
  WSJT-X audio back, a Tune then transmitted normally (1500 Hz, 0 % clip). 20 m sweep: 117 steps in ~90 s.
  Range scan 14.150-14.350 in 5 kHz steps ran at ~0.75 s a stop; on the dummy load it stopped once (+16 dB,
  likely an internal spur).
- The live signal meter compares a 40 Hz average with the median; the raw strongest bin sat 14-17 dB above
  the median on noise alone. Default squelch 15 dB.

## Emergency readiness (2026-12-09, dummy load)

- Re-arm without restart: a 15 s limit tripped. Clicking Re-arm transmit cleared the lockout, and the next Tune keyed normally with the engine still running.
- Fast start: with "Any frequency — I am responsible" on, the same radio (CH340 has no USB serial, so it is matched as vid:pid@port) showed nG* about 5 s after connect instead of waiting for the 60 s receive-rate check. The rate check still ran in the background and confirmed nG.
- Keyboard push-to-talk: voice armed on 14.230 MHz USB. Holding the backtick key with the BierWave window in front keyed the radio (ON AIR, "Voice: transmitting at 14230000 Hz USB"). Releasing it un-keyed within one status tick. The key does nothing when the window is not in front, or while typing in a text field.
- A rebuilt app can trigger the macOS microphone prompt again the first time voice is armed.
- Afterwards: data segments for Amateur Extra, 150 s limit, Enable TX off, receive-only on 14.074 FT8, WSJT-X reconnected.

## CW Messenger: to confirm on the radio

Written and tested without a radio. None of this has been transmitted yet; the steps are in `cw-messenger.md`.

- A shaped tone in USB: clean, on dial + tone, no clicks, no audible opposite sideband or carrier. At what TX drive?
- STOP during a long message: how long until the radio receives again?
- USB cable pulled while keyed: does the radio un-key, and after how long? (About 20 ms is what the guide's
  buffer description suggests; unverified.)
- Decoding real signals: slow hand keying, fading, a crowded band.
