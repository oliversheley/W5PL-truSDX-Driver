# W5PL Driver for DL2MAN (tr)uSDX — User Manual

**Version:** beta 2026-11-08 · **Platforms:** macOS, Windows (Intel/AMD and ARM64), Linux (untested)
**Based on:** [trusdx-audio](https://github.com/threeme3/trusdx-audio) by SQ3SWF and PE1NNZ

---

## Contents
1. [What the driver does](#1-what-the-driver-does)
2. [Before you start](#2-before-you-start)
3. [Radio settings](#3-radio-settings)
4. [Installing](#4-installing)
   - [Windows (Intel/AMD)](#41-windows-intelamd) · [Windows on ARM](#42-windows-on-arm) · [macOS](#43-macos) · [Linux](#44-linux)
5. [Configuring WSJT-X](#5-configuring-wsjt-x)
6. [First test (0 W)](#6-first-test-0-w)
7. [Everyday operation](#7-everyday-operation)
8. [Setting the receive level](#8-setting-the-receive-level)
9. [Other digital-mode programs](#9-other-digital-mode-programs)
10. [Command-line options](#10-command-line-options)
11. [Network CAT (`--cat-tcp`)](#11-network-cat---cat-tcp)
   - [Radio on another computer (network radio)](#111-radio-on-another-computer-network-radio)
12. [Troubleshooting](#12-troubleshooting)
13. [Logs and reporting a problem](#13-logs-and-reporting-a-problem)
14. [Updating and uninstalling](#14-updating-and-uninstalling)
15. [Building from source](#15-building-from-source)
16. [How it works](#16-how-it-works)
17. [Known limitations](#17-known-limitations)
18. [Credits and license](#18-credits-and-license)

---

## 1. What the driver does

The DL2MAN (tr)uSDX can carry both **CAT control and audio over its single USB cable**, using its *CAT streaming*
protocol. Digital-mode programs like WSJT-X don't understand that protocol: they expect a serial port for CAT and a
sound card for audio. This driver sits in between:

```
 WSJT-X ──CAT──▶ virtual serial port ─┐                       ┌──▶ (tr)uSDX
        ◀─audio─ virtual audio cable ─┼──▶  W5PL driver  ◀──USB┤    CAT + RX/TX audio
                                      ┘                       └──  (CH340 USB-serial, 115200 baud)
```

- **CAT:** WSJT-X talks to a virtual serial port (Windows `COM8`, macOS/Linux `/tmp/trusdx`) or a local network port
  (`127.0.0.1:4542`). The driver forwards the commands to the radio.
- **Receive audio:** the radio streams 8-bit audio at 7812 samples/s over USB. The driver plays it into a virtual audio
  cable, which WSJT-X records from.
- **Transmit audio:** WSJT-X plays into the virtual audio cable. The driver records it and streams it to the radio at
  10473 samples/s while it is keyed, evenly spaced (2 stop bits per byte).
- **PTT:** WSJT-X keys the radio by CAT (recommended). RTS/DTR (Windows, COM8) also works.

No audio cables or external sound card are needed: a laptop, the (tr)uSDX, a USB cable and an antenna.

### What this version fixes
Compared to the factory driver, it fixes **the radio staying stuck in transmit** and **rough transmit audio**, slow and retried CAT commands,
Hamlib "protocol error" / timeout messages, receive audio jumping to 100%, and short receive-audio gaps. It adds
macOS and Windows-on-ARM support and network CAT. The full list, with measurements, is in [CHANGES.md](CHANGES.md).

---

## 2. Before you start

You need:
- A **DL2MAN (tr)uSDX** with firmware **R2.00u or newer** (tested: **2.00x**). CAT streaming needs a 2.00 firmware.
- A **USB data cable** (not a charge-only cable).
- **WSJT-X** (tested: v3.3.0-beta5 with Hamlib 4.7.2; older WSJT-X 2.x also works with the TS-480 rig model).
- One of:
  - **Windows 10/11**, Intel/AMD or ARM64 (Snapdragon / Copilot+ PCs);
  - **macOS** 12 or newer, Intel or Apple Silicon (tested: macOS 13);
  - **Linux** with PulseAudio or PipeWire (Debian/Ubuntu, Fedora, Arch, openSUSE, Raspberry Pi OS). Not yet tested.
- Optional: the radio's **12 V supply** for full power. USB power alone gives very little output.

> **Safety:** do your first transmit tests at **0 W** or into a dummy load (section 6). If the radio ever stays
> keyed, **switch the radio off**, then send a log (section 13).

---

## 3. Radio settings

| Setting | Value | Why |
|---|---|---|
| Firmware | **R2.00u or newer** (tested 2.00x) | CAT audio streaming |
| Menu 2.4 **Semi-QSK** | **OFF** | Semi-QSK switches back to RX on its own during digital transmissions |
| **VOX** | **OFF** | Let WSJT-X key the radio by CAT. Check it if you used a Digirig or other sound-card interface before: those setups often have VOX on |
| **Volume** | **10–12** | Sets the receive audio level sent to WSJT-X. See section 8 |
| Mode | **USB** (not CW) | WSJT-X sets and keeps it with *Mode: USB* (section 5). Firmware 2.00x left in CW crashes repeatedly |
| **Filter** (1.3) | **3000** (or Full) | FT8 signals use 200–3000 Hz; narrower filters cut off callers |
| **NR** (1.9) | **0** (off) | Noise reduction averages the audio and smears FT8 tones |
| **TX Drive** (3.3) | sets your power: **start low**, raise as needed | WSJT-X's Pwr slider changes the power too when TX Drive is below 8 (section 5) |
| **CQ Interval** (4.1) | **0** | **Check this one.** Any other value makes the radio send its own CW CQ message by itself, that many seconds after each transmission ends, in USB too (seen at 5 s on a test radio: a beep after every FT8 transmission). It may still be set from CW operating, and a crash can reset it |
| CW Decoder (2.1), if your firmware has it | OFF | Not needed for digital modes. 2.00x has no such menu item |
| Calibration (8.1–8.4: PA Bias, Ref freq, IQ Phase) | your calibrated values | Write them down: a crash can reset them (section 17) |

> **Set the filter, volume and TX Drive on the radio before you start WSJT-X, then leave the radio's controls alone
> while WSJT-X is connected.** On firmware 2.00x, pressing the radio's buttons or turning its knobs while CAT audio
> streams and WSJT-X polls can crash the radio (it reboots). See [section 17](#17-known-limitations). Power and filter
> width can't be set over CAT on this firmware; frequency and mode can, and WSJT-X does that safely.

The driver turns the radio's speaker off while it runs (use `--unmute` to keep it on).

### 3.1 Firmware nG (experimental, not yet tested on air)

DL2MAN's rewritten **nG** firmware keeps the same receive streaming but changes transmit (nG operating guide,
section 9, dl2man.de/ng). Start the driver with **`--firmware ng`**, for example `./trusdx.sh --firmware ng`.

- **Transmit audio rate:** nG plays transmit audio at 4807.69 samples/s and discards anything faster; the guide
  lists "pitch too high, waterfall stretched, no decode" as the symptom. `--firmware ng` sends 4808 S/s (the 2.00x
  default of 10473 is refused) with 8N1, starts each transmission with about 160 ms of silence, keeps the wire
  lead near 40–60 ms, and ends with 60 ms of silence followed by `;RX;` and `;UA2;`.
- **Keep transmit audio below about 2300 Hz.** At 4808 S/s nothing above 2404 Hz can be sent, so set WSJT-X's TX
  audio offset (the red marker) below about 2300 Hz. Receive is unaffected.
- **AGC:** the guide recommends AGC = **DIGI** for digital modes; set it in the radio's menu.
- **BAND menu after a CAT frequency change** can show the band last chosen by hand. The guide calls this a known
  display error: the relays and transmit settings follow the real frequency.
- The firmware version is shown under menu **5.1 FW**; note it when reporting results.

---

## 4. Installing

> **Only one driver at a time.** Only one program can use the radio's USB port. Don't run the factory driver and
> this one together, and don't start two copies.

### 4.1 Windows (Intel/AMD)

1. Download **`Setup_W5PL_truSDX_Driver_beta_x64.exe`** from the release page.
2. Run it. Windows SmartScreen may warn about an unrecognised app: click **More info → Run anyway** (the installer
   isn't code-signed).
3. **If the factory "truSDX Driver" (or an earlier beta) is installed,** setup asks:
   **Yes** = remove it now (recommended), **No** = keep it, **Cancel** = stop. It must be removed *before* installing,
   because its uninstaller also removes the COM8/COM9 virtual port pair that this driver uses. Setup reinstalls the
   pair afterwards.
4. Setup installs, in order:
   - the driver program (`C:\Program Files\W5PL Driver for DL2MAN (tr)uSDX\`);
   - **VSPE**, a virtual serial port pair **COM8 ↔ COM9** (the driver uses COM9, WSJT-X uses COM8);
   - the **CH340** USB driver for the radio: connect the radio by USB and click **INSTALL** when asked;
   - **VB-Audio CABLE**, the virtual audio cable: click **Install Driver**. You may ignore the web page it opens.
5. Restart Windows if VB-CABLE asks you to.
6. Start **W5PL Driver for DL2MAN (tr)uSDX** from the Start menu. A console window opens. When it shows
   **`(tr)uSDX driver OK!`**, start WSJT-X (section 5: Serial Port **COM8**).

If **COM8 or COM9 already exists** (for example, Windows gave the radio's USB port COM8), the driver warns about a
conflict: in Device Manager → Ports → USB-SERIAL CH340 → Port Settings → Advanced, give the radio another COM number.

### 4.2 Windows on ARM

Windows on ARM runs the driver program emulated, but device drivers must be native ARM64, and the free VSPE virtual
COM port is x86/x64 only. So the ARM64 edition uses **network CAT** instead of COM8.

1. Download **`Setup_W5PL_truSDX_Driver_beta_arm64.exe`** and run it (SmartScreen: **More info → Run anyway**).
2. If an older "truSDX Driver" is installed, choose **Yes** to remove it first.
3. Setup installs the driver, the **CH340 v3.9+** USB driver (ARM64) and the current **VB-CABLE** (ARM64).
4. At the end it reminds you: in WSJT-X set **Serial Port** to **`127.0.0.1:4542`** and **PTT Method** to **CAT**.
5. Start **W5PL Driver for DL2MAN (tr)uSDX** from the Start menu. Its shortcut already includes `--cat-tcp 4542`.
   The console shows `CAT over TCP: set the WSJT-X Serial Port to 127.0.0.1:4542`.

RTS/DTR PTT isn't available on ARM (there is no COM port); use CAT PTT.

### 4.3 macOS

Works on Intel and Apple Silicon Macs. Everything except BlackHole and PortAudio stays inside the driver folder.

1. Install **Homebrew** if you don't have it: https://brew.sh
2. Install **BlackHole 2ch** (the virtual audio cable), then **restart the Mac**:
   ```bash
   brew install --cask blackhole-2ch
   ```
   It asks for your password, because it installs an audio driver.
3. Download and unzip the release (`W5PL-truSDX-Driver-…-macos-linux.zip`). Keep the folder together; you can move it
   anywhere first (for example, to your Applications or Documents folder).
4. In Terminal, run the installer once:
   ```bash
   cd path/to/W5PL-truSDX-Driver/macOS
   ./install.sh
   ```
   It installs PortAudio (Homebrew) and builds a private Python environment in `macOS/.venv`. On Apple Silicon with an
   Intel (Rosetta) Homebrew, it automatically builds an Intel environment to match.
5. Start the driver: double-click **`Start W5PL truSDX Driver.command`** in the `macOS` folder, or run
   `./trusdx.sh`. The first time, macOS may block the double-click: right-click → **Open** → **Open**.
6. When it shows **`(tr)uSDX driver OK!`**, start WSJT-X (section 5: Serial Port **`/tmp/trusdx`**).

Leave the Terminal window open while operating. To stop the driver, press **Ctrl+C** and wait for it to exit (it
un-keys the radio first). If a copy is already running, `./trusdx.sh` refuses to start a second one; stop the first
with Ctrl+C in its window.

### 4.4 Linux

> **Not yet tested on Linux.** The driver code is shared with macOS (where it is tested), and the Linux scripts follow
> the factory driver's Linux instructions, but nobody has run this release on Linux yet. Please test at 0 W first and
> report what you find.

1. Download and unzip the release, then run the installer:
   ```bash
   cd path/to/W5PL-truSDX-Driver/linux
   ./install.sh
   ```
   It uses your package manager (apt, dnf, pacman or zypper) to install Python 3, pyaudio, pyserial and `pactl`, and:
   - adds you to the **`dialout`** group (**`uucp`** on Arch) for access to the radio's port. **Log out and back in
     once** afterwards;
   - offers to remove **brltty**, a Braille-display service that grabs the radio's CH340 USB port on Ubuntu and Debian
     (answer **no** if you use a Braille display);
   - adds a **udev rule** so **ModemManager** ignores the radio's USB port (CH340, 1a86:7523). ModemManager keeps working
     for real modems; without the rule it can grab the radio for a few seconds after you plug it in;
   - sets up audio: with **PulseAudio or PipeWire** nothing is needed now (the launcher creates the device). On systems
     **without** them, or with `./install.sh --alsa`, it sets up the **ALSA loopback** (`snd-aloop`, loaded at boot) and
     adds the devices `trusdx_rx` / `trusdx_tx` to your `~/.asoundrc` (they convert sample rates for every program).
2. Start the driver:
   ```bash
   ./trusdx.sh
   ```
   With PulseAudio/PipeWire it creates a virtual audio device called **`TRUSDX`** (a "null sink") and connects the driver
   to it automatically. Without them (or with `./trusdx.sh --alsa`) it uses the ALSA loopback from step 1.
3. In WSJT-X use Serial Port **`/tmp/trusdx`** (or `127.0.0.1:4542` with `--cat-tcp 4542`) and audio:

   | Audio system | WSJT-X Input | WSJT-X Output |
   |---|---|---|
   | PulseAudio / PipeWire | `Monitor of TRUSDX` | `TRUSDX` |
   | ALSA loopback | `trusdx_rx` | `trusdx_tx` |

If the driver's audio doesn't reach WSJT-X, open **pavucontrol** while the driver runs: on the *Playback* tab set the
driver (python3) to **TRUSDX**, and on the *Recording* tab set it to **Monitor of TRUSDX**.

The driver no longer offers VOX PTT (`--vox` was removed): use CAT PTT.

---

## 5. Configuring WSJT-X

Start the driver first and wait for `(tr)uSDX driver OK!`, then start WSJT-X.

### File → Settings → Radio

| Setting | Windows x64 | Windows ARM64 | macOS | Linux |
|---|---|---|---|---|
| **Rig** | `DL2MAN (tr)uSDX` or `Kenwood TS-480` | same | same | same |
| **Serial Port** | **`COM8`** | **`127.0.0.1:4542`** | **`/tmp/trusdx`** (type it in) | **`/tmp/trusdx`** (type it in) |
| Baud Rate | 115200 | 115200 | 115200 | 115200 |
| Data Bits / Stop Bits / Handshake | Default | Default | Default | Default |
| Poll Interval | **2–5 s** (any works) | same | same | same |
| **PTT Method** | **CAT** (RTS/DTR also works) | **CAT** | **CAT** | **CAT** |
| **Mode** | **USB** | USB | USB | USB |
| Split Operation | None | None | None | None |
| Force Control Lines (DTR / RTS) | **Low / Low** (see below) | **blank** | **blank** | **blank** |
| Transmit Audio Source | either | either | either | either |

**Poll Interval:** any value works with this driver. On firmware 2.00x, a few seconds (2–5 s) means less CAT traffic
while you operate, which seemed to make the front-panel crash (section 17) less likely.

**Force Control Lines:** on **Windows (COM8)** set DTR **Low** and RTS **Low**. The driver treats DTR or RTS on COM8 as
PTT, and a program that opens COM8 with them high **keys the radio without you pressing TX** (seen 2026-11-09: the
radio transmitted silence until WSJT-X let go of the port). If all your programs use CAT PTT, start the driver with
**`--no-rtsdtr`** instead; that turns RTS/DTR PTT off completely. The driver window now prints "KEYED by RTS/DTR"
whenever this happens. On macOS and Linux leave both blank: the CAT port is a virtual port, and Hamlib reports an error
when WSJT-X tries to force its control lines.

**Mode: USB** makes WSJT-X put the radio in USB by CAT (safe), including if it was left in another mode. *None* also
works, but then the radio must already be in USB.

**Which rig model?**
- **`DL2MAN (tr)uSDX`** is listed in newer WSJT-X versions with a recent Hamlib (tested: WSJT-X v3.3.0-beta5,
  Hamlib 4.7.2). Use it if your WSJT-X has it.
- **`Kenwood TS-480`** works on any WSJT-X version: the (tr)uSDX speaks the TS-480 CAT dialect and the driver reports
  itself as a TS-480. If TS-480 is missing, TS-440 also works.
- Both behave the same with this driver.

### File → Settings → Audio

| Setting | Windows | macOS | Linux |
|---|---|---|---|
| Input (Soundcard) | **CABLE Output** | **BlackHole 2ch** | **Monitor of TRUSDX** |
| Output (Soundcard) | **CABLE Input** | **BlackHole 2ch** | **TRUSDX** |

(The Windows names look crossed but are right: WSJT-X *records* from the cable's output and *plays* into its input.)

Click **Test CAT**. It should turn **green**. Then **Test PTT**: the radio should show transmit, and return to receive
when you click it again. Click **OK**.

### Other WSJT-X settings that work well

| Where | Setting | Recommended |
|---|---|---|
| Settings → General | Tx watchdog | **6–10 min** (stops transmitting if nobody answers) |
| Settings → General | Disable Tx after sending 73 | your choice: off = straight on to the next caller (section "Auto Seq" below) |
| Settings → Reporting | **Enable PSK Reporter Spotting** | **on**: lets you see on pskreporter.info who hears you, and how well |
| Settings → Reporting | Accept UDP requests | on only if you use a companion program (GridTracker, JTAlert) |
| Main window | **Auto Seq** | **on**, with **CQ: First** (or Max Dist) |
| Main window | **Hold Tx Freq** | **on**, with **Tx** on a clear spot between about **500 and 2000 Hz** |
| Main window | **Pwr** slider | near the top for FT8 (below) |
| Decode menu | depth | **Normal**. Deep can finish too late to answer a caller in the next slot (decodes arrive ~14 s into the slot with this radio's audio delay) |
| Computer clock | | synchronised (macOS/Windows automatic time is fine; WSJT-X's DT values should mostly be within ±0.5 s) |

The WSJT-X **input level meter often reads 50–75 dB** with this radio, higher than the usual "about 30 dB" advice.
That's normal: the radio sends 8-bit audio, and one 8-bit step already reads about 48 dB. Only red (clipping) is a
problem (section 8).

### Transmit level
Set the output power with the radio's **TX Drive** (menu 3.3). The WSJT-X **Pwr** slider (bottom right) also changes
the power when TX Drive is below 8: a lower slider means less RF. FT8 sends one steady tone at a time, so a high level
doesn't distort it as long as the audio stays below full scale; near the top of the slider (just below the maximum) is
right. For voice-like modes with a changing envelope, use a lower setting.

> **The Pwr slider is uneven, and that's normal** (thanks G4BWQ, issue 2). The slider works in dB: from 0 dB at the top
> to about −45 dB at the bottom, and −20 dB is already only 1/10 of the full audio level. The audio to the radio is
> 8-bit, so at −30 dB only about 4 of its 128 steps are used. The result: almost no power over most of the slider, then
> a jump to full power near the top, and overdrive past that. **Leave the slider near the top and set the power with TX
> Drive.** For FT8 you can also use TX Drive 8: the radio then sends full power at any audio level, and the slider no
> longer matters. Start the driver with `-v` to see each transmission's level (`TX audio peak 95% of full scale, 0 …
> clipped`): aim just under 100% with no clipping (section 10, `--tx-gain`).

### Auto Seq: answering callers
With **Auto Seq** ticked, the drop-down below it decides what happens when someone answers your CQ: **CQ: None** never
answers callers by itself (you double-click), **CQ: First** answers the first caller, **CQ: Max Dist** the farthest.
**Settings → General → "Disable Tx after sending 73"** stops transmitting after each QSO; untick it to go straight on to
the next caller (you are still the control operator: stay at the station). Put your Tx frequency between about 500 and
2000 Hz; many stations' receive filters cut off signals near 2700 Hz.

### Hearing receive audio on the computer (optional)
The driver sends receive audio only to the virtual cable. To also hear it on speakers or headphones:
- **macOS:** Audio MIDI Setup → **+** → **Create Multi-Output Device**, tick **BlackHole 2ch** (primary) and your
  speakers (with **Drift Correction**), then start the driver with `--rx-audio "Multi-Output"`. Keep WSJT-X on
  BlackHole 2ch.
- **Windows:** Control Panel → Sound → Recording → **CABLE Output** → Properties → Listen → tick **Listen to this device**
  and choose your speakers.
- **Linux (PulseAudio/PipeWire):** `pactl load-module module-loopback source=TRUSDX.monitor`.

---

## 6. First test (0 W)

Do this with the radio's power set to **0 W** (menu), or into a dummy load, before connecting an antenna:

1. Start the driver, then WSJT-X. **Test CAT** must be green.
2. Click **Tune** for about 10 s, then click it again to stop. Repeat three times. The radio must show transmit, then go
   back to the **S-meter** within a fraction of a second each time.
3. On an FT8 frequency, click **CQ** and **Enable Tx** for 2–3 full slots (12.6 s each). The radio must return to the
   S-meter at the end of every slot, and the waterfall must keep running between transmissions.
4. Connect the antenna and repeat at low power.

If the radio stays keyed at any point: **switch the radio off**, then follow section 13.

> If the radio has crashed or rebooted since you last checked, look at **TX Drive** before a 0 W test: a crash can
> reset it (section 17).

---

## 7. Everyday operation

1. Connect the radio by USB and switch it on.
2. Start the driver (Start menu on Windows; `Start W5PL truSDX Driver.command` on macOS; `./trusdx.sh` on Linux).
3. Wait for `(tr)uSDX driver OK!`, then start WSJT-X.
4. Operate from WSJT-X. **Don't use the radio's buttons or knobs while WSJT-X is connected** (section 17). To change
   something on the radio, close WSJT-X first (the driver can keep running), change it, then start WSJT-X again.
5. When you're done, close WSJT-X, then close the driver window.

**Unplugging or switching off the radio** while the driver runs is fine: the driver shows `truSDX device not found`
until the radio is back, then reconnects by itself. WSJT-X may show a rig error during that time; click **Retry**, or
**Test CAT** in Settings, once the driver shows OK again.

**If the radio crashes and reboots** (usually after its controls were used while WSJT-X was connected), the driver
shows `(tr)uSDX not responding` and keeps WSJT-X connected with the last known frequency and mode. It gives the radio
quiet time to boot, then restarts streaming and shows `(tr)uSDX responding again`. If it crashes 3 times within a
minute (typically because it was left in CW), the driver pauses all traffic to it for 60 s and says so: switch the
radio back to USB (power-cycle it if it's frozen) and it carries on.

When the driver stops or restarts while transmitting (Ctrl+C, a radio reconnect), it un-keys the radio first. Closing
the window may end it too abruptly for that, so stop transmitting in WSJT-X before closing the driver.

**Transmit lockout.** If a transmission is cut short for safety (longer than `--max-tx-seconds`, default 150 s; the
CAT client disconnecting; the radio leaving TX audio mode; an optional duty-cycle or clipping limit; or a reconnect
while the radio may have been transmitting), the driver un-keys the radio and refuses to transmit again until it is
restarted. WSJT-X then reports a PTT error. Check the radio is receiving (switch it off if in doubt), find the cause,
then stop the driver with Ctrl+C and start it again.

---

## 8. Setting the receive level

The (tr)uSDX sends receive audio **after its volume control**, as 8-bit samples, and WSJT-X has no input-level slider
for a virtual audio cable. So **the radio's volume knob is the receive level control.**

- **Too low** (volume around 8–9 on a quiet band): the band noise is smaller than the smallest 8-bit step and rounds
  to digital silence. The WSJT-X input meter drops to zero or flickers, it looks like the audio keeps dropping out, and
  weak signals are lost.
- **Right:** on band noise with the antenna connected, the WSJT-X input meter shows about **30–75 dB** and doesn't go
  red. With a typical antenna that's volume **10–12**. On a full-size antenna and a busy band, 70 dB is fine: tested at
  volume 10, the audio averaged −16 dBFS with no clipping.
- **Too high:** strong signals clip and the WSJT-X meter goes red. Turn it down a step.

Set it once on a quiet part of the band; it doesn't need changing between bands unless the noise level is very different.

---

## 9. Other digital-mode programs

Any program that uses Hamlib or a Kenwood TS-480 CAT profile and a sound card should work with the same settings:
**JS8Call**, **fldigi**, **FreeDV**, **VarAC**, **Winlink/VARA** and others. Use the same serial port, rig model, audio
devices and PTT method as for WSJT-X. Only WSJT-X has been tested so far.

Only **one** program can use the CAT port at a time.

---

## 10. Command-line options

Add options after the launcher (macOS/Linux: `./trusdx.sh -v`; Windows: edit the Start-menu shortcut's *Target*, or
run the `.exe` from a command prompt).

| Option | Meaning |
|---|---|
| `-v`, `--verbose` | Log every CAT command and reply, and receive-audio statistics every 5 s. Use it when reporting problems. |
| `--cat-tcp PORT` | CAT over a local network port `127.0.0.1:PORT` instead of a virtual serial port (section 11). `0` = off. |
| `--unmute` | Keep the radio's speaker on while the driver runs. |
| `--direct` | Use the system's default audio devices instead of BlackHole / VB-CABLE / TRUSDX. |
| `--rx-audio NAME` | Audio device the driver **plays receive audio to** (the app records from it). Any part of the device name; `-v` lists the devices. |
| `--tx-audio NAME` | Audio device the driver **records transmit audio from** (the app plays into it). |
| `--alsa` | (Linux launcher `trusdx.sh` only) Use the ALSA loopback even when PulseAudio/PipeWire runs. |
| `--no-rtsdtr` | (Windows) Ignore RTS/DTR on COM8 as PTT. **Recommended when every program uses CAT PTT**: otherwise a program that opens COM8 with DTR/RTS high keys the radio. |
| `--firmware 2.00x\|ng` | Radio firmware family (default **2.00x**). `ng` selects the nG transmit format (section 3.1) and the 4808 S/s / 8N1 defaults. |
| `--tx-rate N` | Transmit audio sample rate sent to the radio (default **10473** on 2.00x, what the link carries with 2 stop bits; **4808** on nG). |
| `--stop-bits 1\|2` | Serial stop bits to the radio (default **2** on 2.00x: the link spaces the transmit audio evenly; **1** on nG). `1` is the factory setting, for comparison only: with 1 stop bit, 11520 S/s fills the link and can leave the radio stuck keyed or rebooting, and lower rates sound garbled. |
| `--rts-low` | Compatibility option, no longer needed: the driver and the network bridge now always open the radio's USB port with **DTR high and RTS low**, as DL2MAN's CAT spec describes (RTS high may key the radio). |
| `--serial-url URL` | Use a radio plugged into another computer that runs the network bridge, for example `socket://pi-ticulum.local:4532` (section 11.1). Stop bits and RTS are then set on the bridge. |
| `--net-buffer MS` | With `--serial-url`: transmit audio queued ahead, so network delays never leave a gap (default **200** ms; it delays your transmit audio by the same amount). |
| `--tx-gain X` | Scale the transmit audio before it goes to the radio (default **1**; `2` = +6 dB). Only helps when the app's audio arrives too quiet and TX Drive is below 8; louder audio clips at full scale and distorts. With `-v`, the driver logs each transmission's level, e.g. `TX audio peak 95% of full scale, 0 of 144001 samples clipped`: raise the gain only until the peak is just under 100%. Tested 2026-11-10 (TX Drive 7, WSJT-X peak 63%): gain 1.5 gave a 95% peak and +1.5 dB median on 38 PSK Reporter receivers; gain 2 clipped 38% of samples and was 2 dB *worse*. For low power, check TX Drive (menu 3.3) and the app's Pwr slider first. |
| `--reset-after-tx` | After every transmission, switch the radio's audio streaming off and on (`;UA0;`, 200 ms, `;UA2;`, 50 ms, `;RX;`). Try it if receive audio stays broken after a transmission. Without it the driver does this only when no receive audio is back 3 s after un-key. Tested 2026-11-10 on 2.00x (network radio, 40 m FT8): 14 of 14 transmissions reset cleanly, receive and decoding resumed each time. |
| `--forward-if` | Send WSJT-X's `IF;` polls to the radio instead of answering them from its `FA;`/`MD;` replies (the default since beta 2026-11-08; section 16). |
| `-B N`, `--block-size N` | Receive audio block size (default 512). |
| `-T N`, `--tx-block-size N` | Serial read block size (default 48). |
| `--rawlog FILE` | Debugging: record the raw data from the radio to a file. |
| `-h`, `--help` | Show all options. |

---

## 11. Network CAT (`--cat-tcp`)

Instead of a virtual serial port, the driver can accept CAT on a local network port. WSJT-X's Hamlib accepts
`host:port` as its serial port.

- **Start the driver with** `--cat-tcp 4542` (the Windows ARM64 shortcut already does).
- **In WSJT-X set** Serial Port **`127.0.0.1:4542`** and PTT Method **CAT**.
- Works on all platforms, so it's also an alternative to VSPE on Windows x64.
- The port only listens on `127.0.0.1` (this computer), so other computers can't connect to it.
- One program at a time. A reconnect (for example, clicking Test CAT again) is handled.
- RTS/DTR PTT isn't available in this mode.

### 11.1 Radio on another computer (network radio)

Plug the radio into a small Linux computer, for example a Raspberry Pi, and operate from a laptop anywhere in the
house. The radio's audio already travels inside its USB serial link, so the Pi only forwards that link over the
network. WSJT-X, VARA and other programs run on the laptop exactly as with a radio plugged into it.

**On the Pi** (once):
1. Copy the release folder to the Pi and run `linux/install.sh` (Python, pyserial, serial port access).
2. Run `linux/install-netbridge.sh`. It installs the bridge as a service that starts at boot and listens on TCP
   port **4532**. Check it with `journalctl -u trusdx-netbridge -f`.
3. Don't run `linux/trusdx.sh` on the Pi as well: only one program can use the radio's port.

**On the laptop:** install the driver as usual, then start it with the Pi's name or address:
- macOS: `macOS/trusdx.sh --serial-url socket://pi-ticulum.local:4532`
- Linux: `linux/trusdx.sh --serial-url socket://pi-ticulum.local:4532`
- Windows: add `--serial-url socket://192.168.x.x:4532` to the shortcut's command line.

Everything else is the same as with a local radio: WSJT-X uses `/tmp/trusdx` (or COM8, or `127.0.0.1:4542`) and the
virtual audio device. If the connection drops, the driver reconnects by itself.

**Wi-Fi quality matters.** The radio's audio flows constantly, so a link that drops packets stalls it for a second
or more. Check from the Pi with `ping -c 300 -i 0.2 LAPTOP-ADDRESS`: under 2% loss is fine; 10–15% (seen on one Windows
PC) causes "not responding" warnings and gaps in your transmit audio. Fix it with the laptop's Wi-Fi power saving off
(Windows: Device Manager → Wi-Fi adapter → Power Management and Advanced), 5 GHz, or Ethernet. As a stopgap,
`--net-buffer 600` covers longer stalls (at 0.6 s extra transmit delay).

**Delay:** the network adds about 10 ms on a home network (more on busy Wi-Fi). The driver queues 200 ms of transmit
audio ahead (`--net-buffer`), so Wi-Fi hiccups don't leave gaps in your signal. FT8 decodes signals that are off by up
to about ±2 s, so this doesn't matter.

**Key/un-key timing** is applied by the bridge, next to the radio: it waits until the queued transmit audio has really
left the port, then 200 ms of quiet, `;RX;`, 100 ms, `;UA2;`. So the driver answers PTT commands at once
(about 0.36 s through rigctld), well inside xara's 1 s PTT limit.

**VARA (xara), Pat and WSJT-X through rigctld.** Let rigctld be the only program on the driver's CAT port and point
every program at it. Start in this order:
1. The driver (above).
2. `rigctld -m 2055 -r /tmp/trusdx -s 115200 -t 4532 -T 127.0.0.1`
3. One program at a time:
   - **WSJT-X:** Rig *Hamlib NET rigctl*, Network Server `127.0.0.1:4532`, PTT Method *CAT*.
   - **xara:** `--radio --ptt rigctld:127.0.0.1:4532` (use `--ui-port 8081` if Pat already uses 8080).
   - **Pat (Winlink):** rig address `127.0.0.1:4532`, VARA HF at `localhost:8300` (xara).

Don't run WSJT-X and xara at the same time: WSJT-X's polling can delay xara's PTT past its 1 s limit, and xara then
exits. The CAT port `/tmp/trusdx` stays the same when the driver reconnects, so rigctld doesn't need restarting after
a Wi-Fi drop or a radio reboot.

**Safety:** the bridge on the Pi un-keys the radio by itself if, while it transmits:
- the laptop disconnects, goes to sleep or the driver stops (no transmit audio for 1.5 s, `--stall`), or
- the bridge itself is stopped or restarted.

It then ignores the rest of that transmission until the laptop un-keys too.

**Bridge options** (add them to `install-netbridge.sh`, which passes them on): `--port N`, `--stop-bits 1|2`,
`--rts-low`, `--stall SECONDS`, `--device /dev/ttyUSB0`. Remove the service with `install-netbridge.sh --remove`.

The bridge has no password: anyone on your home network can reach the radio. Don't forward port 4532 on your router.

Tested 2026-11-08: Raspberry Pi 4 (Ubuntu 24.04 arm64), MacBook on Wi-Fi, FT8 on 40 m (41 PSK Reporter spots in 2
minutes, up to −2 dB). Safety un-key and reconnecting after a bridge restart also tested. VARA (xara 0.1.3 through
rigctld): 5 connect calls keyed and un-keyed cleanly, xara stayed up. A full VARA connection to another station is
not tested yet.

---

## 12. Troubleshooting

| Symptom | Cause and fix |
|---|---|
| **Radio stays in transmit** | Switch the radio off. Check Semi-QSK and VOX are **OFF** and the firmware is 2.00u or newer. Make sure no second driver copy is running. Report it with a `-v` log (section 13). |
| `truSDX device not found` (repeating) | The radio is off, unplugged, or the cable is charge-only. **Windows:** Device Manager → Ports must show *USB-SERIAL CH340*; if not, reinstall the CH340 driver. **macOS:** `ls /dev/cu.usbserial*`. **Linux:** `ls /dev/ttyUSB*`; if it appears and then vanishes, remove brltty (section 4.4). |
| `could not be opened … is another program using it?` / port busy | Another program has the radio's port: the factory driver, a second copy of this driver, or a terminal program. Close it. |
| **Linux:** `Permission denied` on `/dev/ttyUSB0` | You aren't in the `dialout` (Arch: `uucp`) group yet. Run `install.sh`, then log out and back in. |
| WSJT-X **Test CAT** red, "Communication timed out" | Wrong serial port, or WSJT-X was started before the driver. Check the port (Windows `COM8` / ARM `127.0.0.1:4542` / Mac and Linux `/tmp/trusdx`), wait for `driver OK!`, then Test CAT again. |
| WSJT-X **"Hamlib error: Protocol error"** | An older driver or two copies are running. Close all copies and start this one again. |
| **Conflict on COM port COM8/COM9** (Windows) | The radio's USB port got COM8 or COM9. Change it in Device Manager → CH340 → Port Settings → Advanced. |
| Radio **transmits by itself** when WSJT-X or VARA opens COM8, or band changes "lock" (Windows) | The program raised DTR/RTS on COM8, which the driver takes as PTT (the window shows "KEYED by RTS/DTR"). Start the driver with `--no-rtsdtr`, or set Force Control Lines DTR/RTS to Low (section 5). |
| `Audio device could not be opened` | **Windows:** reinstall VB-CABLE (run the installer again). **macOS:** install BlackHole 2ch and restart. **Linux:** run `./trusdx.sh` (it creates TRUSDX), or check `pactl info` works. |
| WSJT-X input meter **at zero, flickering, or "dropping out"** | Receive level too low: turn the radio's volume up (section 8). |
| **No decodes**, but the input meter and waterfall look normal | Usually **noise, not the driver**: the waterfall is speckled with no FT8 traces, and the noise is louder than usual at the same volume. The most common source is the **laptop's power charger** (also USB hubs, LED lights, monitors). Unplug the charger and run on battery, or move it away from the antenna and the radio's USB cable. Also check the antenna connection, the radio's filter (3 kHz or full, not narrower), and the band (20 m fades after sunset; try 40 m). |
| WSJT-X input meter **stuck at 100% / red** | Should no longer happen with this version. If it does, restart the driver and report it with a `-v` log. |
| **No waterfall** but CAT works | WSJT-X Audio → Input must be CABLE Output / BlackHole 2ch / Monitor of TRUSDX. On Linux, check routing in pavucontrol. |
| Transmit shows on the radio but **no output power** | Check the WSJT-X Pwr slider, the radio's TX Drive, and that WSJT-X Audio → Output is CABLE Input / BlackHole 2ch / TRUSDX. **macOS:** System Settings → Privacy & Security → **Microphone** must allow Terminal, or macOS gives the driver silence instead of WSJT-X's audio. |
| Transmit audio sounds **rough, warbly or clicky** on another receiver | You're running beta 2026-11-08-2 or older, or `--stop-bits 1`. Update; this version sends the audio evenly paced. |
| **Receive audio broken after a transmission**, until the radio is rebooted | Check VOX OFF, Semi-QSK OFF and CQ Interval 0 (section 3). Then start the driver with `--reset-after-tx`. If it still happens, report it with a `-v` log (section 13): the `RX stats` lines show whether the radio still streams. |
| Radio **beeps or keys up by itself** a few seconds after a transmission | Its **CQ Interval** (menu 4.1) is set: the radio sends its own CW CQ message. Set it to 0. A crash can change this setting. |
| WSJT-X doesn't answer stations that **reply to your CQ** | Set the drop-down below **Auto Seq** to **CQ: First** (section 5). |
| Hamlib error at **Test CAT / Test PTT** on macOS/Linux | Settings → Radio → **Force Control Lines**: set DTR and RTS to blank. |
| `WARNING: (tr)uSDX left TX audio mode` | The radio left audio mode during a transmission; the driver pauses transmit audio so the un-key gets through. Please report it with a `-v` log. |
| macOS: "cannot be opened because it is from an unidentified developer" | Right-click the `.command` file → Open → Open. |
| Windows: SmartScreen blocks the installer | More info → Run anyway. The installer is unsigned. |
| **Radio reboots** (display restarts) when you press a button or turn a knob | Firmware 2.00x crashes when its controls are used while CAT audio streams and WSJT-X polls (section 17). The driver recovers by itself. Set filter/volume/TX Drive before starting WSJT-X and leave the controls alone while it's connected. |
| `(tr)uSDX not responding` … `responding again` | The radio crashed and rebooted; the driver kept WSJT-X connected and restarted streaming. No action needed. |
| `crashed 3 times in a minute. Pausing all CAT traffic` | The radio keeps crashing, usually because it's in **CW** mode. Switch it back to **USB** (power-cycle it if it's frozen); the driver retries after 60 s. |
| After a crash or reboot: **TX Drive, Semi QSK or other settings changed** | The crash can reset saved settings. Before transmitting, check TX Drive, Semi QSK (OFF), PA Bias, Ref freq and LPF Config (section 17). |
| Radio **frozen** (display stuck, no reboot) | Power-cycle it. Nothing over USB can wake a hung radio. |
| Windows: driver won't start, "VB-CABLE denied" / audio device errors | Windows made VB-CABLE its **default** sound device. Control Panel → Sound: set the computer's own speakers (Playback) and microphone (Recording) as default, then restart the driver. Select CABLE only inside WSJT-X. |
| CAT drops out, or noise, only when the **12 V supply** is connected | Supply noise or a ground loop. A clip-on ferrite on the USB and power cables helps, as does a cleaner supply. |
| `||PaMacCore (AUHAL)|| Error … -10863` at macOS start | Harmless message from the audio library; ignore it. |

---

## 13. Logs and reporting a problem

Start the driver with **`-v`** to log every CAT command with a timestamp, plus receive-audio statistics:

- **macOS:** `./trusdx.sh -v 2>&1 | tee ~/Desktop/trusdx-log.txt`
- **Linux:** `./trusdx.sh -v 2>&1 | tee ~/trusdx-log.txt`
- **Windows:** open a command prompt and run
  `"C:\Program Files\W5PL Driver for DL2MAN (tr)uSDX\W5PL truSDX Driver.exe" -v > %USERPROFILE%\Desktop\trusdx-log.txt 2>&1`
  (ARM64: add `--cat-tcp 4542` before `-v`).

Reproduce the problem, stop the driver, and attach the log to an issue on the GitHub page. Please include your
operating system, radio firmware version, WSJT-X version and rig model, and what you did just before the problem.

The statistics line every 5 s looks like:
```
RX stats 5.0s: from trx 7864 B/s, audio 7798 S/s, played 7812 S/s (nominal 7812), underruns 0, buffered 6 chunks, streaming=1
```
`underruns` should stay at 0, and `audio`/`played` should be close to 7812.

For un-key problems, `tools/unkey_test.py` measures the radio's un-key timing directly, without the driver or WSJT-X
(**at 0 W only**; stop the driver and WSJT-X first): `python3 tools/unkey_test.py <serial port> --cycles 5 --seconds 13`.

---

## 14. Updating and uninstalling

### Updating
- **Windows:** run the new installer over the old one. It closes a running driver first.
- **macOS / Linux:** replace the release folder with the new one and run `install.sh` again.

### Uninstalling
- **Windows:** Settings → Apps → **W5PL Driver for DL2MAN (tr)uSDX** → Uninstall. This removes the driver and the VSPE
  COM8/COM9 pair. VB-CABLE and the CH340 driver stay installed (other programs may use them). To remove VB-CABLE too,
  run its setup again and click **Remove Driver**.
- **macOS:** run `macOS/uninstall.sh`. It stops the driver and removes its Python environment and `/tmp/trusdx`, then asks
  whether to also remove BlackHole 2ch and PortAudio (default: keep). Then delete the folder.
- **Linux:** run `linux/uninstall.sh`. It stops the driver and removes the TRUSDX audio device, `/tmp/trusdx`, the
  ModemManager udev rule, the ALSA loopback entries in `~/.asoundrc` and its `snd-aloop` boot settings, and any private
  Python environment. It keeps the distribution packages and your group membership, and prints the commands to
  remove those. Then delete the folder.

---

## 15. Building from source

The driver is a single Python file, **`trusdx-txrx.py`**, the same on all platforms.

- **Run it directly:** Python 3 with `pyaudio` and `pyserial`. macOS/Linux: the `install.sh` scripts set this up.
  Windows: `windows\run-from-python.bat` (needs x64 Python on ARM, since PyAudio has no ARM64 package).
- **Windows installers:** on a Windows 10/11 PC, double-click **`windows\installer-build\build.bat`**. It installs what's
  missing (x64 Python 3.11 and NSIS via winget; nuitka, pyaudio, pyserial via pip), builds `W5PL truSDX Driver.exe` with
  Nuitka, then builds `Setup_W5PL_truSDX_Driver_beta_x64.exe`. For the ARM64 installer, first put the ARM64 drivers in
  `windows\installer-build\arm64-drivers\` (see the `README.txt` there). The build runs in a local folder, so it also works
  from a Parallels/VMware shared folder.
- **Tests:** `python3 -m unittest discover -s tests -v` runs the driver against a simulated radio (no radio, sound
  card or virtual cable needed; only `pyserial`). They cover TX audio encoding, the un-key timing, the streaming reset,
  band changes and polls during TX, and receive-stream parsing. GitHub runs them on every push (Actions tab).
- **Patch for the original driver:** `tools/beta-fixes.patch` is a unified diff from the original `trusdx-txrx.py`.

---

## 16. How it works

For the technically curious. The radio's CAT streaming protocol (DL2MAN):

- `UA2;` turns on audio streaming with the speaker off (`UA1;` with it on). The radio then sends `US` followed by a
  continuous stream of 8-bit audio bytes. Any `;` in the stream ends a segment; CAT replies arrive between segments.
- `TX0;` followed by `US` keys the radio and starts transmit audio, which the driver streams as 8-bit samples.
- `RX;` un-keys it.

CAT commands the (tr)uSDX answers on 2.00x (from DL2MAN's documentation and tested on the radio):

| Command | Meaning |
|---|---|
| `FA;` / `FAnnnnnnnnnnn;` | read / set frequency (Hz) |
| `MD;` / `MDn;` | read / set mode: 1 LSB, 2 USB, 3 CW, 4 FM, 5 AM |
| `IF;` | status: frequency and mode |
| `TX0;` / `TX2;` / `RX;` | transmit / tune (CW mode) / receive |
| `ID;` | 020 (TS-480) |
| `UA0;` `UA1;` `UA2;` / `US…` | audio streaming off / on with speaker / on, speaker muted; audio data |
| `PS;` `AI;` `FW;` `FL;` `AG0;` | fixed compatibility answers (`FW;` always says 4000) |
| `PC` `SH` `SL` `AG` `SM` `VX` `NB` … | not supported (`?;`): **power and filter width can't be set over CAT** |

What the driver does to make that reliable:

- **Transmit audio pacing:** the radio plays each transmit byte the moment it arrives (DL2MAN: 11520 Hz, "or lower if
  samples are sent continuously at equal intervals"). The factory 11520 samples/s used 100% of the 115200-baud link:
  the radio missed bytes (rough audio) and, on long transmissions, the `RX;` (stuck keyed, sometimes a reboot). Beta
  2026-11-08-2 sent 8000 samples/s in 20 ms bursts, which the radio played too fast with gaps (garbled on air). Now the
  port uses **2 stop bits**, so the link itself spaces the bytes evenly at 115200/11 = **10473 samples/s**, leaving the
  radio about 9% spare time per byte; 40 ms of silence after `US` absorbs audio-input jitter. Tested on air
  2026-11-08: clean by ear and on a second receiver, hundreds of PSK Reporter spots, completed QSOs, un-key in 0.1 s.
- **Un-key sequence:** stop the audio, 200 ms quiet, `;RX;`, 100 ms, `;UA2;` (the radio stops streaming after a
  transmission, so streaming is re-enabled). A second un-key follows after 1.5 s only if receive audio hasn't returned.
- **CAT during transmit:** polls such as `IF;` `FA;` `MD;` would interrupt the audio stream, so they're answered from the
  last known reply (with the transmit flag set) instead of being sent to the radio.
- **Hamlib's `TX;`** is rewritten to `TX0;` + `US`, so the radio keys in audio mode.
- **Parser:** separates audio from CAT replies, including segments that arrive whole and audio that resumes after
  transmit without a `US` header; drops the radio's echoes and error replies that would confuse Hamlib.
- **Receive audio:** played as signed 8-bit, so gaps are silence rather than full-scale; an elastic buffer absorbs the
  ~0.15% rate difference caused by CAT polls.
- **Reconnects:** each connection has its own generation of threads, so threads from before a reconnect stop.
- **Watchdog:** if no receive audio arrives for 1.5 s, streaming is switched on again, backing off (1, 2, 4, 8 s) and,
  after the first try, only once the radio has been quiet for 5 s, so a rebooting radio isn't hit during startup.
- **Crash recovery:** while the radio isn't streaming, WSJT-X's polls are answered from the last replies and nothing is
  sent to the radio; 3 crashes within a minute pause all traffic for 60 s (boot-loop breaker).
- **`IF;` polls** are answered by the driver from the radio's own `FA;` and `MD;` replies (the result is byte-identical),
  so the radio never sends its long `IF` reply; every observed crash happened during that reply.

---

## 17. Known limitations

- **Firmware 2.00x crashes when its front panel is used while CAT audio streams and a program polls it.** Tested
  2026-11-07: a mode tap, filter double-tap or volume-knob turn with WSJT-X connected made the radio reboot (and it
  reboots again while left in CW). The same presses with streaming but no CAT polls, or with nothing connected, were
  fine, and mode changes made over CAT (including CW, 90 s with 525 polls) were fine too. So: set the radio up first,
  change mode from WSJT-X, and don't touch the radio's controls while WSJT-X is connected. The driver recovers from a
  crash by itself. DL2MAN's menu list shows **2.1 CW Decoder ON/OFF**; if your radio has it, turning it off is worth a
  try, though the tests point to the front-panel input rather than the decoder.
- **After a crash, check the radio's settings before transmitting.** A crash while the radio saves a mode or filter
  change can reset settings: in testing, TX Drive changed from 0 to 8 (so a "0 W" test would no longer be 0 W) and
  the mode came back as CW, and the stored CQ/CW messages were garbled, i.e. the radio's saved settings were
  corrupted. Check **TX Drive**, **Semi QSK (OFF)**, **PA Bias**, **Ref freq**, **LPF Config** and the CQ messages
  against your notes. If anything is garbled, use the radio's **Reset settings..** menu item and re-enter your values
  (don't transmit with power until PA Bias is right). Write down your calibration values (Ref freq, PA Bias, LPF
  Config, TX Drive) now, while they're right.
- **Linux** hasn't been tested with this release yet.
- Receive audio is **8-bit at 7812 samples/s** (a limit of the radio's USB streaming): audio above about 3.9 kHz doesn't
  exist, and the dynamic range depends on the volume setting (section 8). FT8/FT4/JS8 work well within that.
- Windows ARM64: CAT over the network only (no virtual COM port, no RTS/DTR PTT).
- Network CAT: one program at a time.
- The Windows installers and the macOS `.command` launcher aren't code-signed, so the OS warns the first time.
- Only one driver (and one CAT program) can use the radio at a time.

---

## 18. Credits and license

- **trusdx-audio** — the original driver, by **SQ3SWF** and **PE1NNZ**: https://github.com/threeme3/trusdx-audio
- **(tr)uSDX** — the radio and its CAT streaming protocol, by **DL2MAN** and **PE1NNZ**: https://dl2man.de
- **W5PL** — this release: fixes, macOS / Windows ARM64 / Linux packaging, network CAT, documentation.
- Bundled third-party software (Windows installers): **VB-Audio CABLE** (vb-audio.com, donationware), **VSPE** (Eterlogic),
  **CH340/CH341 driver** (WCH). Each is under its own license.
- macOS uses **BlackHole** (Existential Audio, GPL-3.0) and **PortAudio**; all platforms use **PyAudio** and **pySerial**.

**License:** W5PL's changes are under the **GNU GPL v3.0** ([LICENSE](LICENSE)), with **no warranty**. The original
trusdx-audio code doesn't state a license and stays its authors'. Details, and the third-party components' licenses:
[NOTICE.md](NOTICE.md).
