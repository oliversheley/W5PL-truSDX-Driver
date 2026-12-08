# Experimental TCI receive bridge

This prototype is **fixed-frequency, receive-only, local USB and localhost only**. It implements a subset of Expert Electronics TCI 2.0 text control and 48 kHz stereo float32 RX audio frames. It does not tune the radio, support split, provide IQ, implement TX, or claim full WSJT-X interoperability. The dial frequency is operator-supplied metadata and must match the manually configured radio. No external WebSocket clients or browser Origins are accepted. Do not expose ports or forward them.

## Test without BlackHole

Use a fresh Python 3.11+ environment; the ordinary driver path still needs PyAudio. For the experimental RX path:

    python3 -m venv .tci-venv
    source .tci-venv/bin/activate
    python -m pip install pyserial "websockets>=14,<16"

Set your radio to the desired receive dial and USB with front-panel VOX disabled before connecting. Example 40 m WSPR receive dial: 7038600 Hz. Start in separate terminals, activating the same venv:

    python tools/tci_rx.py --dial-hz 7038600
    python trusdx-txrx.py --receive-only --cat-tcp 4542 --rx-pcm-port 50002 --json-status

WSJT-X TCI Client RX1 and TCI audio at 127.0.0.1:50001 are intended for interoperability testing only. Leave TX disabled; the prototype refuses TX and tuning. Close the app before stopping the bridge. Some WSJT-X versions have reported TCI audio negotiation and frame-length issues. Do not use this for transmission or claim decode accuracy until tested with your actual hardware/software.

The PCM sender uses the existing RX parser; the TCI bridge uses linear interpolation from nominal 7812 Hz to 48 kHz and a bounded 0.5 s queue with silence on underrun. This is a transport prototype, not a calibrated low-latency DSP implementation. Clock drift, anti-imaging filtering, true tuning feedback, stream sequencing and packet loss metrics need work. The legacy BlackHole/PortAudio path is unchanged.

References: Expert Electronics TCI protocol https://github.com/ExpertSDR3/TCI ; WSJT-X client https://github.com/WSJTX/wsjtx/blob/master/Transceiver/TCITransceiver.cpp ; interoperability observations https://james.ahlstrom.name/tci.html and https://github.com/WSJTX/wsjtx/issues/63 .

For firmware investigations, --source-rate HZ selects the resampler's nominal input rate. Match the driver's --rx-rate; the legacy default is 7812. Measure the actual sample arrival rate before changing it. See ../FIRMWARE-AUDIT.md.
