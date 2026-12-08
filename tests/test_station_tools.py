import datetime as dt
import importlib.util
import math
from pathlib import Path
import struct
import unittest

def module(name):
    spec=importlib.util.spec_from_file_location(name,Path(__file__).resolve().parents[1]/"tools"/(name+".py"))
    m=importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m
p=module("propagation")
a=module("audio_calibrate")

def string(s):
    b=s.encode()
    return struct.pack(">I",len(b))+b

def packet(new=True,off_air=False):
    return struct.pack(">III",p.MAGIC,3,10)+string("WSJT-X")+struct.pack(">BIidQi",new,86340000,-22,0.1,7040047,0)+string("K1ABC")+string("FN31")+struct.pack(">iB",23,off_air)

class Propagation(unittest.TestCase):
    def test_packet_midnight_and_dedup(self):
        row=p.decode_wspr(packet(),dt.datetime(2026,12,8,0,1,tzinfo=dt.timezone.utc))
        self.assertEqual(row["utc"],"2026-12-07T23:59:00+00:00")
        self.assertEqual(row["power_dbm"],23)
        with p.connect_db(":memory:") as con:
            self.assertTrue(p.store(con,row,"EM28"))
            self.assertFalse(p.store(con,row,"EM28"))
            out=p.summary(con)
            self.assertEqual(out["decodes"],1)
            self.assertAlmostEqual(out["min_reported_power_mw"],199.526,places=2)
            self.assertGreater(out["max_km"],1000)
    def test_ignored_replays_and_recordings(self):
        self.assertIsNone(p.decode_wspr(packet(new=False)))
        self.assertIsNone(p.decode_wspr(packet(off_air=True)))
    def test_invalid_datagrams(self):
        data=packet()
        for i in range(len(data)):
            with self.assertRaises(ValueError):
                p.decode_wspr(data[:i])
    def test_grids(self):
        self.assertEqual(p.distance_km("EM28","EM28"),0)
        self.assertAlmostEqual(p.distance_km("EM28","FN31"),p.distance_km("FN31","EM28"))
        with self.assertRaises(ValueError): p.grid_center("ZZ99")
class Calibration(unittest.TestCase):
    def test_tone(self):
        samples=[round(10000*math.sin(2*math.pi*1000*i/48000)) for i in range(4800)]
        out=a.analyze(samples,48000,1000)
        self.assertAlmostEqual(out["measured_hz"],1000,places=3)
        self.assertEqual(out["clipped_percent"],0)
    def test_clipping_and_dc(self):
        out=a.analyze([-32768,32767,0,0],48000)
        self.assertEqual(out["clipped_percent"],50)
        self.assertEqual(out["dc_offset_counts"],-0.25)
    def test_silence(self):
        self.assertIsNone(a.analyze([0]*100,48000)["rms_dbfs"])
