# CW Messenger

Read, compose and send Morse code from one tab: click a signal on the waterfall, read it as text, type a reply,
check it, and press Transmit. The same tab has a practice room that needs no radio.

## What has been checked, and how

| | Simulated | Dummy load | On the air |
|---|---|---|---|
| Decoding | Yes: benchmarks below | Not yet | Yes, through KiwiSDRs, 2027-01-02: see below. Not yet with the (tr)uSDX |
| Sending CW as a tone in USB | Yes: the real radio worker against the simulated nG radio | **Not yet** | **Not yet** |
| Stop, time limit, cable pulled, other programs refused | Yes, same way | **Not yet** | No |
| The transmit path it uses (USB audio, pacing, un-keying) | Yes | Yes, with WSJT-X audio, 2026-12-09 | See the field notes |

## Hardware support

| Function | State | Source |
|---|---|---|
| Keying or sending CW by a USB command | **Not available.** DL2MAN's nG guide (section 9) documents none, and none is guessed | nG guide |
| CW as a shaped audio tone in USB | Used. On the air it is ordinary CW at dial + tone | nG guide, streaming transmit |
| Highest tone | 2404 Hz (the nG transmit stream is 4807.69 samples/s) | nG guide |
| Receiving while sending (break-in) | Not available: nG stops receive audio while keyed | nG guide |
| What the radio does if the computer vanishes while keyed | **Unverified.** Keep the radio within reach | |
| 2.00x firmware | Receive only, as elsewhere in BierWave | |

There is one sending method, so there is nothing to fall back to. The set-up sheet and the line under the composer
both name it.

## How it works

- `morse.rs`: characters, prosigns, ITU timing and Farnsworth spacing. Times are exact fractions of a sample, so a
  long message does not drift. The tone is phase-continuous with 6 ms raised-cosine edges. Text with no Morse code is
  refused and named, never dropped.
- `cwdec.rs`: the decoder. It weighs whole dots, dashes and gaps at 14 speeds (5-48 WPM) together and prints text once
  every surviving reading agrees (a maximum-likelihood search). It prints nothing until the signal is clearly Morse:
  the gaps between key-downs must be silent, which they never are in FT8, and the first letters must agree on that.
  So the first text from a new station comes about 1-2 s later than it could; after that there is no extra delay.
- `cwrx.rs`: finds signals, follows drift, filters, and reads up to 8 others beside the chosen one. It never moves
  from a signal you clicked to a stronger neighbour.
- A change of the dial starts a new line and forgets who was heard. A nudge that keeps the station in range does not: it is
  followed to its new pitch on the same line (with Auto; not with a tone you chose yourself).
- Callsigns are also found where a station leaves no space between words (`CQCQDEK0ABCK0ABCK`). If the last K could be
  part of the callsign or mean "over", both are offered.
- `cwtx.rs` and the radio worker in `main.rs`: one message on the air. `cwlab.rs`: the practice room.
- `qso.rs`: callsigns, reports, names, places and grids in the text, and the reply templates.

Practice runs in a second copy of the engine (`bierwave-engine --cw-lab`) which opens no port and contains no call
into the transmit code. The app never sends a practice command to the radio's engine, or the other way round.

App commands: `CWM on|off|key=value...` (receiver; see `cwio.rs`), `CWX arm on|off`, `CWX send SETTINGS<TAB>TEXT`,
`CWX add TEXT`, `CWX abort`. Output: `TRUSDX_CWM`, `_CWF`, `_CWQ`, `_CWX`, and from practice `_CWL` and `_CWP`.

## Transmit safety

- CW transmit is off at every start and after any fault, lost connection, sleep, or leaving the tab. It is never
  turned back on by the program, and a message is never sent again by itself.
- It can be enabled only with Enable TX on. The first time, that is for a dummy-load test; it stays available once
  you say the test was good.
- Before keying, the engine asks the radio for its frequency and mode. It must be in USB, and the tone with 150 Hz on
  each side must be inside a CW segment for your licence (47 CFR 97.301 and 97.305(a); 60 m is left out). A change of
  dial while sending is checked again and ends the message if it leaves the segment.
- While CW transmit is on, WSJT-X, Hamlib and packet cannot key, and WSJT-X cannot retune.
- A message that would not fit the time limit is refused before it starts. The engine's own timer ends anything that
  runs over, and locks transmit out.
- STOP or Esc fades the tone out in 6 ms and returns to receive, within 0.25 s in the simulated tests.
- If the computer falls more than 0.1 s behind, the message is ended rather than sent badly.
- "Receiving" is shown only when receive audio has arrived. If the engine cannot tell, it says **UNKNOWN: may be
  transmitting**. These are software checks: with the cable out or the Mac frozen, only the radio's own controls or
  its power switch can stop it.

## Dummy-load test

Do this before any antenna is connected. You need a 50 ohm dummy load and a second receiver that can hear CW.

1. Connect the dummy load. Set your callsign and licence class. Plug in the radio: the app connects and starts
   receiving. In CW Messenger press Turn on transmit, if it is shown. Wait for the firmware label to say nG (about a minute).
2. Open CW Messenger and choose your band from Band. Turn off "Reply on their frequency" and set Own tone to 600 Hz.
3. Press CW TX off, then Enable for a test. The radio must still be receiving: nothing may key yet.
4. Type TEST DE and your callsign. Press Listen and check it in the speaker. Press Transmit.
5. On the second receiver, tuned to the frequency shown under the composer, check: one tone, no second tone on the
   other side of the dial, no clicks, correct spacing, the right frequency within the radio's usual error. Lower TX
   drive if the tone is rough or the field notes' clipping warning appears.
6. Check that the radio returns to receive and the waterfall moves again.
7. Send a long message and press STOP part way. The tone must end at once.
8. Send a long message and pull the USB cable. Note what the radio does and for how long, then switch it off if it
   stays keyed. The app must say the connection was lost and CW transmit must be off after reconnecting.
9. Set a 15 s limit and try a longer message: it must be refused.
10. Answer "Was the signal clean?" Write the results into `field-notes.md`.

## Measurements

Signal strength is the tone's power while the key is down, over the noise in a 2500 Hz bandwidth. Simulated signals,
6 tones from 400 to 1000 Hz, character errors in %. Repeat with `cargo run --release --example cw_bench -- grid`
(also `hard`, `quiet`, `cpu`, `sure`, `soak`; add `--old` for the previous decoder).

| WPM | +30 to +10 dB | +5 dB | 0 dB | -5 dB | -10 dB |
|---|---|---|---|---|---|
| 5 | 0.0 | 0.0 | 3.3 | 3.3 | 3.3 |
| 10 | 0.0 | 0.0 | 1.1 | 1.1 | 2.3 |
| 15 | 0.0 | 0.0 | 0.0 | 1.3 | 9.8 |
| 20 | 0.0 | 0.0 | 0.0 | 0.0 | 16.6 |
| 25 | 0.0 | 0.0 | 0.0 | 0.0 | 27.9 |
| 30 | 0.0 | 0.0 | 0.0 | 2.8 | 52.5 |
| 35 | 0.0 | 0.0 | 0.9 | 6.0 | 98.3 |
| 40 | 0.0 | 0.0 | 1.1 | 9.6 | 96.6 |
| 50 | 0.0 | 1.5 | 6.0 | 22.4 | 97.9 |

- False characters: none in 60 minutes of noise or in digital silence. Text from a new signal is not shown while it is only short letters standing alone (`E T T M`), which is what noise makes. The first letters must also be clearly better than any other reading, or have truly silent gaps; a weak station needs a few more letters than a strong one before it appears. Text stops when its letters become mere guesses.
- Three hours of simulated contacts at +10 dB, 12-32 WPM: 0.05% character errors in 14,220 characters, 2.9% of one
  core, memory 18.8 MB after 5 minutes and 19.9 MB at the end, text 0.25 s behind the sound on average.
- Characters marked doubtful were wrong 14-37% of the time in noise and fading; the others about 2% at worst.

The CPU figures are from a cloud Linux machine, not a Mac. Real signals have problems the simulator does not.

## Off the air

Recorded through KiwiSDRs on 2027-01-02 (UTC), 80, 40 and 20 m, with `--capture`, then run through the receiver with
`cargo run --release --example cw_replay -- FILE lo=300 hi=1200 others=2`. There is no exact text to count errors
against, except for the 14.100 MHz beacons, which send known callsigns.

- Letters printed from 180 s of FT8 on 7.074 MHz: 2062 before the silent-gap check, 40 with it.
- Contacts, a traffic net and CQ calls on 80 and 40 m read as plain text with a wrong or doubtful letter here and there.
- Beacons KH6RS and LU4AA were read on 14.100 MHz near 0 to -7 dB; one pass of KH6RS at -12 dB had a wrong letter.
- When two stations a few Hz apart answer each other very quickly, a last letter can still be lost.

## Limits

- Word spaces are often wrong for the first few words of Farnsworth sending, until the gaps have been learned.
- Under about 0 dB, and above 35 WPM, expect errors. Two signals closer than about 60 Hz are not separated reliably.
- Reading other signals costs about 3% of a core each. It is experimental.
- Names and places are found by common phrases (NAME, OP, QTH), so unusual wording is missed. Nothing heard is
  filled in, sent or logged until you click.
