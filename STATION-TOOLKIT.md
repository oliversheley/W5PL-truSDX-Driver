# Station toolkit — experimental development branch

All new capabilities are opt-in or isolated; the conventional CAT/BlackHole path remains available. No release or hardware certification is claimed.

## Protection and telemetry

The driver still defaults to a 150-second software TX watchdog. Optional settings:

- --max-duty-percent P --duty-window SECONDS: limit cumulative driver-initiated TX time in a rolling window. Default P=100 disables the additional guard; window defaults to 600 seconds.
- --min-rx-seconds SECONDS: minimum cooldown following an attempted TX interval. Default zero.
- --max-clip-percent P: stop TX if cumulative digital clipping reaches P% after at least one second of samples. Default 100 disables the additional guard.
- --json-status: one JSON diagnostic snapshot per second while the connection loop is running. Cached dial and mode are labeled cached, software TX state is not RF confirmation, unavailable hardware metrics are null.

Duty/cooldown limits are operator-configured, not calibrated thermal limits. The time accounting is process-local and survives radio reconnects, not process restart. None is a hardware interlock. Software cannot unkey a physically disconnected radio or necessarily interrupt a blocked native call.

The Swift receiver now consumes these status snapshots, labels stale telemetry and exposes a menu-bar indicator. It remains receive-only.

## TCI experiment (no BlackHole for RX)

See [tools/TCI-RX.md](tools/TCI-RX.md). The fixed-frequency, local RX-only prototype includes the WebSocket command subset, 48 kHz stereo float32 frames, a bounded receive queue, and direct headless serial-to-PCM transport. It cannot tune or transmit. The configured dial is metadata, not measured radio frequency. Linear interpolation is a starting point, not calibrated DSP. WSJT-X/JS8Call interoperability and weak-signal performance on real hardware are unverified.

## Passive WSPR propagation database

Set WSJT-X's UDP reporting destination to 127.0.0.1 port 2237 (or choose another matching port if an existing program uses it). Supply your **actual receiver** Maidenhead locator rather than guessing.

    python3 tools/propagation.py --grid YOUR_GRID
    python3 tools/propagation.py --summary

Data stays in ~/.trusdx-wspr.sqlite3 by default. The collector consumes new live WSPR decode messages only, does not send UDP messages, excludes replays and off-air recordings, deduplicates and computes approximate great-circle distance between grid centers. The power is the transmitting station's advertised power, not a measurement. This passive collector does not support FT8 messages, multicast/relaying, or country attribution yet. It cannot share the same unicast port with another logger; use a supported relay or separate destination. The time-of-day field is assigned the closest UTC date to receipt, so only live local reports should be used.

Protocol: https://github.com/WSJTX/wsjtx/blob/master/Network/NetworkMessage.hpp .

## Offline calibration

    python3 tools/audio_calibrate.py recording.wav
    python3 tools/audio_calibrate.py clean-tone.wav --reference-hz 1000

The recording must be mono 16-bit PCM. Reports duration, RMS level excluding DC, peak level, DC offset and clipped fraction; an optional isolated clean-tone reference estimates frequency offset by zero crossings. It does not adjust the radio or key TX. A tone frequency offset alone cannot distinguish RF oscillator error from audio sample-clock error.

## Remote operation

The upstream Linux raw-serial bridge now binds 127.0.0.1 by default. Prefer an authenticated SSH tunnel to the radio host (which can itself be reached over WireGuard). Example after verifying the actual radio serial port and disabling transmit:

    # radio host
    python3 linux/trusdx-netbridge.py --rts-low
    # Mac, replace the host with your configured SSH host
    ssh -N -L 14532:127.0.0.1:4532 user@radio-host
    # Mac, separate terminal
    python3 trusdx-txrx.py --serial-url socket://127.0.0.1:14532 --receive-only --cat-tcp 4542

Non-loopback bind now requires explicit --allow-network. The raw protocol is not encrypted or authenticated by itself; never expose it to the public internet. Existing service commands may need updating. The host-side 150-second duration guard adds defense in depth but the legacy forwarding parser and concurrent USB failure behavior are not fully qualified; do not rely on this for unattended RF transmission. The remote host must enforce local safety, and all RF privileges and hardware protections still apply.

## Build and packaging

    ./macOS/install.sh
    ./macOS/build-receiver.sh
    open "macOS/build/truSDX Receiver.app"

GitHub Actions now builds the arm64 app and packages its unsigned zip, source zip and SHA256 checksums on successful macOS jobs. The app requires the source repository and conventional driver environment. The downloadable workflow artifact is not a signed/notarized installer and not a production release.

## Remaining hardware and engineering gates

- Actual (tr)uSDX nG firmware identification and protocol compatibility; no unverified firmware probing or fabricated telemetry.
- Real SWR, voltage, temperature, RF power and hardware emergency TX cutoff if supported. License-class/frequency enforcement requires trustworthy current TX frequency, mode, split and regional policy; not implemented.
- Audio DSP resampler and clock drift measurement, live automatic calibration, receive waterfall, automatic band hopping, FT8 propagation analysis and regional authorization profiles remain incomplete.
- Real WSPR/FT8/JS8Call reception and legal, supervised dummy-load transmit endurance. TCI transmit transport and tuning negotiation remain unimplemented.
- Secure remote hardware qualification, long-duration CPU/memory measurements, signing/notarization and production packaging.

## Firmware audit

See [FIRMWARE-AUDIT.md](FIRMWARE-AUDIT.md) for the evidence, parser fixes and nG receive-only qualification plan. The JSON status includes configured and estimated received sample throughput. Match the TCI source rate if changing the driver RX rate.
