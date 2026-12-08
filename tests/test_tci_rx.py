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
    def test_configurable_sample_rate_preserved_on_gap(self):
        a=m.AudioInput(7825)
        self.assertEqual(a.resampler.source,7825)
        a.last_packet=1
        with patch.object(m.time,"monotonic",return_value=2):
            a.datagram_received(bytes([32])*100,("127.0.0.1",9999))
        self.assertEqual(a.resampler.source,7825)

    def test_stale_audio_is_silenced(self):
        a=m.AudioInput()
        a.samples.extend([0.5]*1000)
        a.last_packet=1
        with patch.object(m.time,"monotonic",return_value=2):
            self.assertEqual(a.block(),[0.0]*m.FRAMES)
        self.assertEqual(a.underruns,1)

class LiveTCI(unittest.IsolatedAsyncioTestCase):
    async def test_websocket_loopback_rx_only(self):
        import socket
        from websockets.asyncio.client import connect
        ready=asyncio.get_running_loop().create_future()
        task=asyncio.create_task(m.serve(7038600,0,0,ready))
        try:
            port,pcm=await asyncio.wait_for(ready,5)
            async with connect(f"ws://127.0.0.1:{port}") as ws:
                initial=[]
                while True:
                    msg=await asyncio.wait_for(ws.recv(),3)
                    initial.append(msg)
                    if msg=="ready;": break
                self.assertIn("receive_only:true;",initial)
                await ws.send("trx:0,true,tci;")
                self.assertEqual(await asyncio.wait_for(ws.recv(),3),"trx:0,false;")
                with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as sock:
                    await ws.send("audio_start:0;")
                    self.assertEqual(await asyncio.wait_for(ws.recv(),3),"audio_start:0;")
                    sock.sendto(bytes([32])*512,("127.0.0.1",pcm))
                    heard=False
                    for _ in range(20):
                        frame=await asyncio.wait_for(ws.recv(),3)
                        self.assertIsInstance(frame,bytes)
                        fields=m.HEADER.unpack_from(frame)
                        self.assertEqual(fields[1],48000)
                        self.assertEqual(fields[5],m.FRAMES*2)
                        self.assertEqual(fields[6],1)
                        if any(x!=0 for x in struct.unpack("<%df"%(m.FRAMES*2),frame[64:])):
                            heard=True
                            break
                    self.assertTrue(heard)
        finally:
            task.cancel()
            await asyncio.gather(task,return_exceptions=True)
