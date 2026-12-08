#!/usr/bin/env python3
"""CI-only TCI client: connects to the engine like WSJT-X's receive side and streams RX audio, reconnecting
when the engine restarts. Receive only; it never requests transmit."""
import sys, time
from websockets.sync.client import connect
url = sys.argv[1] if len(sys.argv) > 1 else "ws://127.0.0.1:50071"
end = time.time() + (float(sys.argv[2]) if len(sys.argv) > 2 else 180)
while time.time() < end:
    try:
        with connect(url, open_timeout=2, max_size=None) as ws:
            while time.time() < end:
                m = ws.recv(timeout=5)
                if isinstance(m, str) and "ready;" in m: ws.send("audio_start:0;")
    except Exception:
        time.sleep(0.5)
