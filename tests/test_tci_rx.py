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
        """TCI 2.1 'Stream' header (ExpertSDR3/TCI, TCI Protocol 2.1.pdf): receiver, sample_rate, format, codec,
        crc, length, type, channels, count, reserv[7]; 64 bytes. WSJT-X's Data_Stream reads only the first seven
        words, so channels and count must sit in words 7 and 8, not elsewhere."""
        data=m.rx_frame([0.5,-0.25],count=7)
        h=m.HEADER.unpack_from(data)
        self.assertEqual(m.HEADER.size,64)
        receiver,rate,fmt,codec,crc,length,stype,channels,count=h[:9]
        self.assertEqual((receiver,rate,fmt,codec,crc,length,stype),(0,48000,3,0,0,4,1))
        self.assertEqual(channels,2)
        self.assertEqual(count,7)
        self.assertEqual(h[9:],(0,)*7)
        self.assertEqual(length,len(data[64:])//4)  # length counts float samples (both channels)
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
        # a tuning request is answered with the unchanged fixed dial (TCI: reply with the current value)
        self.assertEqual(s.commands("vfo:0,0,14074000;"),["vfo:0,0,7038600;"])
        self.assertEqual(s.hz,7038600)
        self.assertEqual(s.commands("modulation:0,lsb;"),["modulation:0,usb;"])
        self.assertEqual(s.commands("audio_samplerate:12000;"),["audio_samplerate:48000;"])
        self.assertEqual(s.commands("split_enable:0,true;"),["split_enable:0,false;"])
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
        a.primed=True
        a.last_packet=1
        with patch.object(m.time,"monotonic",return_value=2):
            self.assertEqual(a.block(),[0.0]*m.FRAMES)
        self.assertEqual(a.underruns,1)
        self.assertFalse(a.primed)

    def test_priming_and_bounded_underrun(self):
        a=m.AudioInput()
        with patch.object(m.time,"monotonic",return_value=10):
            a.last_packet=10
            a.samples.extend([0.25]*(m.TARGET-1))
            self.assertEqual(a.block(),[0.0]*m.FRAMES)   # not enough queued yet: silence, no samples consumed
            self.assertEqual(len(a.samples),m.TARGET-1)
            a.samples.append(0.25)
            self.assertEqual(a.block(),[0.25]*m.FRAMES)
            self.assertEqual(a.underruns,0)

    def _simulate(self,radio_rate,seconds=120,seed=3):
        """Virtual-clock model: the radio delivers samples at radio_rate in small, jittered UDP datagrams (as the
        driver's LocalPCMSink does); the WebSocket side takes a 960-sample block every 20 ms."""
        import random
        rnd=random.Random(seed); a=m.AudioInput(7812); clock=[0.0]
        t=last=acc=0.0; next_block=0.02; levels=[]
        with patch.object(m.time,"monotonic",lambda:clock[0]):
            while t<seconds:
                t+=0.001+rnd.uniform(0,0.004); clock[0]=t
                acc+=radio_rate*(t-last); last=t
                n=int(acc); acc-=n
                if n: a.datagram_received(bytes([16])*n,("127.0.0.1",1))
                while next_block<=t:
                    clock[0]=next_block; a.block(); levels.append(len(a.samples)); next_block+=m.FRAMES/m.RATE
        return a,levels

    def test_clock_drift_is_absorbed_without_gaps_or_growing_latency(self):
        # 7825 Hz is the documented rate, 7800 a slow radio; the bridge is configured for the legacy 7812 Hz.
        # Before drift control a 7825 Hz radio filled the 0.5 s queue and dropped audio, and a 7800 Hz radio
        # padded ~13% of blocks with silence.
        for rate in (7800,7812,7825):
            with self.subTest(rate=rate):
                a,levels=self._simulate(rate)
                self.assertEqual(a.underruns,0)
                self.assertEqual(a.overflows,0)
                tail=levels[len(levels)//2:]
                self.assertLess(max(tail),m.TARGET+2*m.FRAMES)   # latency stays bounded (< 120 ms)
                self.assertGreater(min(tail),m.FRAMES)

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
                    for _ in range(3):   # ~200 ms of audio: the bridge starts after TARGET (80 ms) is queued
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
