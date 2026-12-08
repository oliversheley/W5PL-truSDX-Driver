#!/usr/bin/env python3
"""CI-only demo feed: sends WSJT-X UDP messages (id "DEMO") to 127.0.0.1:2237 so the app's screenshots
show decode, map and logbook panels populated. Example callsigns only; not real traffic. Standard library only."""
import random, socket, struct, sys, time

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 2237
SECONDS = float(sys.argv[2]) if len(sys.argv) > 2 else 180
ID = "DEMO"
MY, MYGRID = "W5XYZ", "EM13"
STATIONS = [("K1ABC", "FN42"), ("W9XYZ", "EN50"), ("VE3XYZ", "FN03"), ("WA9ABC", "EN50"), ("K7ABC", "DN70"), ("DL1ABC", "JO62"),
            ("JA1XYZ", "PM95"), ("VK2ABC", "QF56"), ("G4ABC", "IO91"), ("PY2XYZ", "GG66"), ("EA8ABC", "IL18"), ("KH6ABC", "BL11"),
            ("N4XYZ", "EM73"), ("XE1ABC", "EK09"), ("ZS6ABC", "KG33"), ("OH2ABC", "KP20")]

def s(t): b = t.encode(); return struct.pack(">I", len(b)) + b
def head(kind): return struct.pack(">III", 0xADBCCBDA, 2, kind) + s(ID)
def dt_(ts):
    days, sec = divmod(ts, 86400)
    return struct.pack(">qIB", int(days) + 2440588, int(sec * 1000), 1)

sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
def send(b): sock.sendto(b, ("127.0.0.1", PORT))
rng = random.Random(7)
start = time.time(); last_cycle = None; logged = 0
dfs = {c: rng.randrange(300, 2800, 10) for c, _ in STATIONS}
while time.time() - start < SECONDS:
    now = time.time()
    send(head(0) + struct.pack(">I", 3) + s("2.7.0") + s("demo"))
    send(head(1) + struct.pack(">Q", 14074000) + s("FT8") + s("K1ABC") + s("-10") + s("FT8") + bytes([0, 0, 1])
         + struct.pack(">II", 1500, 1200) + s(MY) + s(MYGRID) + s("FN42") + bytes([0]) + s("") + bytes([0, 0])
         + struct.pack(">II", 10, 15) + s("Default") + s(f"K1ABC {MY} {MYGRID}"))
    cycle = int(now // 15)
    if cycle != last_cycle and now % 15 > 13.0:
        last_cycle = cycle
        ms = int((cycle * 15 % 86400) * 1000)
        for call, grid in rng.sample(STATIONS, rng.randint(9, 14)):
            r = rng.random()
            msg = f"CQ {call} {grid}" if r < 0.4 else (f"{rng.choice(STATIONS)[0]} {call} {grid}" if r < 0.8 else f"{rng.choice(STATIONS)[0]} {call} -{rng.randint(1, 20):02d}")
            if call == "WA9ABC": msg = f"{MY} WA9ABC R-12"
            send(head(2) + bytes([1]) + struct.pack(">Iid", ms, rng.randint(-21, 4), round(rng.gauss(0.18, 0.12), 1))
                 + struct.pack(">I", dfs[call] + rng.randint(-3, 3)) + s("~") + s(msg) + bytes([0, 0]))
        if logged < 3:
            call, grid = STATIONS[logged * 3]
            body = dt_(now) + s(call) + s(grid) + struct.pack(">Q", 14074000 + 1200) + s("FT8") + s("-10") + s("-14") + s("5") + s("") + s("")
            body += dt_(now - 90) + s("") + s(MY) + s(MYGRID)
            send(head(5) + body); logged += 1
    time.sleep(1)
