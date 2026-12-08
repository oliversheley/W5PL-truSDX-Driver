#!/usr/bin/env python3
"""Passive local WSJT-X WSPR UDP collector. No radio control or outbound packets."""
import argparse
import datetime as dt
import json
import math
import re
import socket
import sqlite3
import struct
from pathlib import Path

MAGIC = 0xADBCCBDA
GRID = re.compile(r"[A-R]{2}[0-9]{2}(?:[A-X]{2})?", re.I)

class Reader:
    def __init__(self, data):
        self.data, self.pos = memoryview(data), 0
    def take(self, size):
        if size < 0 or self.pos + size > len(self.data):
            raise ValueError("truncated datagram")
        chunk = self.data[self.pos:self.pos + size]
        self.pos += size
        return chunk
    def number(self, fmt):
        return struct.unpack(">" + fmt, self.take(struct.calcsize(">" + fmt)))[0]
    def string(self):
        n = self.number("I")
        if n == 0xFFFFFFFF: return ""
        if n > 4096: raise ValueError("oversized field")
        return self.take(n).tobytes().decode("utf-8")
    def flag(self):
        val = self.number("B")
        if val not in (0, 1): raise ValueError("invalid flag")
        return bool(val)

def grid_center(grid):
    if not GRID.fullmatch(grid): raise ValueError("expected 4 or 6 character Maidenhead grid")
    g = grid.upper()
    lon, lat = -180 + (ord(g[0])-65)*20 + int(g[2])*2, -90 + (ord(g[1])-65)*10 + int(g[3])
    if len(g) == 4: return lat + 0.5, lon + 1
    return lat + (ord(g[5])-65+0.5)/24, lon + (ord(g[4])-65+0.5)/12

def distance_km(a, b):
    lat1, lon1 = map(math.radians, grid_center(a))
    lat2, lon2 = map(math.radians, grid_center(b))
    h = math.sin((lat2-lat1)/2)**2 + math.cos(lat1)*math.cos(lat2)*math.sin((lon2-lon1)/2)**2
    return 2 * 6371.0088 * math.asin(math.sqrt(min(1, max(0, h))))

def decode_wspr(data, received=None):
    """WSJT-X NetworkMessage type 10, schema 2/3, big-endian Qt fields."""
    if len(data) > 8192: raise ValueError("oversized packet")
    r = Reader(data)
    if r.number("I") != MAGIC: raise ValueError("bad magic")
    if r.number("I") not in (2, 3): raise ValueError("unsupported schema")
    if r.number("I") != 10: return None
    station, new = r.string(), r.flag()
    millis, snr, delta = r.number("I"), r.number("i"), r.number("d")
    hz, drift, call, grid = r.number("Q"), r.number("i"), r.string(), r.string()
    dbm, off_air = r.number("i"), r.flag()
    if not new or off_air: return None
    if not (0 <= millis < 86400000 and 0 < hz < 100_000_000_000 and math.isfinite(delta)):
        raise ValueError("invalid decode")
    if not call or len(call) > 32 or not GRID.fullmatch(grid) or not -100 <= dbm <= 100:
        raise ValueError("unsupported call, grid or power")
    received = received or dt.datetime.now(dt.timezone.utc)
    if received.tzinfo is None: raise ValueError("received time must be UTC-aware")
    received = received.astimezone(dt.timezone.utc)
    midnight = received.replace(hour=0, minute=0, second=0, microsecond=0)
    candidates = [midnight + dt.timedelta(days=d, milliseconds=millis) for d in (-1,0,1)]
    timestamp = min(candidates, key=lambda x: abs(x-received))
    return dict(utc=timestamp.isoformat(), station=station, call=call.upper(), grid=grid.upper(),
                frequency_hz=hz, snr_db=snr, dt_seconds=delta, drift_hz=drift, power_dbm=dbm)

def connect_db(path):
    con = sqlite3.connect(path)
    con.execute("CREATE TABLE IF NOT EXISTS wspr (utc TEXT NOT NULL, station TEXT NOT NULL, call TEXT NOT NULL, grid TEXT NOT NULL, frequency_hz INTEGER NOT NULL, snr_db INTEGER NOT NULL, dt_seconds REAL NOT NULL, drift_hz INTEGER NOT NULL, power_dbm INTEGER NOT NULL, rx_grid TEXT NOT NULL, km REAL NOT NULL, PRIMARY KEY(utc,station,call,grid,frequency_hz,rx_grid))")
    return con

def store(con, row, rx_grid):
    row = dict(row, rx_grid=rx_grid.upper(), km=distance_km(rx_grid, row["grid"]))
    result = con.execute("INSERT OR IGNORE INTO wspr VALUES (:utc,:station,:call,:grid,:frequency_hz,:snr_db,:dt_seconds,:drift_hz,:power_dbm,:rx_grid,:km)", row)
    con.commit()
    return result.rowcount == 1

def summary(con):
    n, calls, distance, power = con.execute("SELECT count(*),count(distinct call),max(km),min(power_dbm) FROM wspr").fetchone()
    top = con.execute("SELECT call,grid,round(km,1),snr_db,power_dbm,frequency_hz,utc FROM wspr ORDER BY km DESC LIMIT 10").fetchall()
    return {"decodes":n, "unique_calls":calls,"max_km":distance,"min_reported_power_dbm":power,
            "min_reported_power_mw":10**(power/10) if power is not None else None,
            "longest":[dict(zip(("call","grid","km","snr_db","power_dbm","frequency_hz","utc"), row)) for row in top]}

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--db", type=Path, default=Path.home()/".trusdx-wspr.sqlite3")
    p.add_argument("--grid", help="receiving station Maidenhead grid (required to listen)")
    p.add_argument("--port", type=int, default=2237)
    p.add_argument("--summary", action="store_true")
    args = p.parse_args()
    if not args.summary and not GRID.fullmatch(args.grid or ""): p.error("provide a valid --grid")
    with connect_db(args.db) as con:
        if args.summary:
            print(json.dumps(summary(con), indent=2))
            return
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.bind(("127.0.0.1",args.port))
            print("Passive WSPR collector listening on localhost; Ctrl+C stops.", flush=True)
            try:
                while True:
                    data,_ = sock.recvfrom(65535)
                    try: row = decode_wspr(data)
                    except (ValueError, UnicodeError, struct.error): continue
                    if row and store(con,row,args.grid): print(json.dumps(row),flush=True)
            except KeyboardInterrupt: pass

if __name__ == "__main__": main()
