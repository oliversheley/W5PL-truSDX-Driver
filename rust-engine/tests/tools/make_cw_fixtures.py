#!/usr/bin/env python3
"""Independent CW test audio. Shares no code or table with the Rust sources, so a mistake there can't hide here.
Writes the radio's raw format: unsigned 8-bit samples at 7812.5 Hz. Run: python3 make_cw_fixtures.py OUTDIR"""
import math, random, sys

RATE = 7812.5
# Dots and dashes by tree position (Wikipedia's dichotomic layout): level by level, dot first.
TREE = {1: "ET", 2: "IANM", 3: "SURWDKGO", 4: "HVF L PJBXCYZQ "}
CODE = {}
for depth, row in TREE.items():
    for i, ch in enumerate(row):
        if ch != " ":
            CODE[ch] = format(i, f"0{depth}b").replace("0", ".").replace("1", "-")
for d in range(10):     # digits: a run of dots against a run of dashes
    CODE[str(d)] = "".join("." if (k < d if d <= 5 else k >= d - 5) else "-" for k in range(5))
CODE.update({"?": "..--..", "/": "-..-.", "=": "-...-", "+": ".-.-.", "*": "...-.-"})   # + is AR, * is SK


def make(text, wpm, tone, snr_db, seed, hand=0.0, drift=0.0):
    rnd = random.Random(seed)
    noise = 0.05
    amp = noise * math.sqrt(2 * 10 ** (snr_db / 10) * 2500 / (RATE / 2))     # SNR in 2500 Hz
    dot = 1.2 / wpm
    wob = lambda: max(0.5, rnd.gauss(1, hand)) if hand else 1
    edges, t = [], 0.4
    for word in text.split():
        for ch in word:
            for e in CODE[ch]:
                n = dot * (3 if e == "-" else 1) * wob()
                edges.append((t, t + n)); t += n + dot * wob()
            t += 2 * dot * wob()
        t += 4 * dot * wob()
    out, k, phase, edge = bytearray(), 0, 0.0, 0.005
    for i in range(int((t + 1) * RATE)):
        now = i / RATE
        while k < len(edges) - 1 and now > edges[k][1] + edge: k += 1
        a, b = edges[k]
        env = max(0.0, min(1.0, (now - a) / edge + 0.5, (b - now) / edge + 0.5))
        phase += 2 * math.pi * (tone + drift * now / 60) / RATE
        v = amp * env * math.sin(phase) + rnd.gauss(0, noise)
        b8 = max(0, min(255, round(128 + 128 * v)))
        out.append(b8 if b8 != 0x3B else 0x3A)
    return bytes(out)


CASES = {
    "clean_22wpm_650hz": ("CQ CQ DE VE3QRS/7 VE3QRS/7 + K", 22, 650, 15, 1),
    "weak_15wpm_540hz": ("N0XYZ DE G4ABC UR 559 559 =", 15, 540, -3, 2),
    "hand_18wpm_drift": ("QTH BOISE ID? 73 * EE", 18, 820, 8, 3, 0.07, 25),
}
if __name__ == "__main__":
    for name, a in CASES.items():
        open(f"{sys.argv[1]}/cw_{name}.u8", "wb").write(make(*a))
