import asyncio
import importlib.util
from pathlib import Path
import struct
import unittest
from unittest.mock import patch

spec=importlib.util.spec_from_file_location("tci_rx",Path(__file__).resolve().parents[1]/"tools"/"tci_rx.py")
m=importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

class TCI(unittest.TestCase):
    def test_frame_layout(self):
        data=m.rx_frame([0.5,-0.25])
        h=m.HEADER.unpack_from(data)
        self.assertEqual(h[:9],(0,48000,3,0,0,4,1,0,2))
        self.assertEqual(struct.unpack("<4f",data[64:]),(0.5,0.5,-0.25,-0.25))
    def test_chunk_invariant(self):
        raw=bytes(range(256))*31
        whole=m.Resampler().push(raw)
        r=m.Resampler()
        split=r.push(raw[:333])+r.push(raw[333:4000])+r.push(raw[4000:])
        self.assertEqual(whole,split)
        self.assertLessEqual(abs(len(whole)-(len(raw)-1)*48000/7812),1)
    def test_no_ptt_or_tuning(self):
        s=m.Session(7038600)
        self.assertIn("receive_only:true;",s.initial())
        self.assertEqual(s.commands("trx:0,true,tci;tx_enable:0,true;"),["trx:0,false;","tx_enable:0,false;"])
        self.assertEqual(s.commands("vfo:0,0,14074000;"),[])
        self.assertEqual(s.commands(b"TX0;"),[])
        self.assertEqual(s.commands("audio_start:0;"),["audio_start:0;"])
        self.assertTrue(s.streaming)
        self.assertEqual(s.commands("audio_stop:0;"),["audio_stop:0;"])
        self.assertFalse(s.streaming)
    def test_stale_audio_is_silenced(self):
        a=m.AudioInput()
        a.samples.extend([0.5]*1000)
        a.last_packet=1
        with patch.object(m.time,"monotonic",return_value=2):
            self.assertEqual(a.block(),[0.0]*m.FRAMES)
        self.assertEqual(a.underruns,1)
