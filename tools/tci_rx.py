#!/usr/bin/env python3
"""Experimental fixed-frequency RX-only TCI bridge. No radio control or TX path."""
import argparse
import asyncio
import collections
import contextlib
import math
import struct
import time

RATE = 48000
SOURCE_RATE = 7812
FRAMES = 960
HEADER = struct.Struct("<16I")

class Resampler:
    """Stateful linear interpolation, integer phase, no reset at packet boundaries."""
    def __init__(self, source=SOURCE_RATE, target=RATE):
        if not 0 < source <= target: raise ValueError("invalid rates")
        self.source, self.target = source,target
        self.phase = 0
        self.previous = None
    def push(self, data):
        out = []
        for raw in data:
            sample = (raw if raw < 128 else raw-256)/128
            if self.previous is None:
                self.previous = sample
                continue
            while self.phase < self.target:
                out.append(self.previous + (sample-self.previous)*self.phase/self.target)
                self.phase += self.source
            self.phase -= self.target
            self.previous = sample
        return out

def rx_frame(samples):
    if not 0 < len(samples) <= 4096: raise ValueError("invalid frame length")
    if any(not math.isfinite(x) or not -1 <= x <= 1 for x in samples):
        raise ValueError("invalid sample")
    stereo = [v for x in samples for v in (x,x)]
    # TCI float32 type 3, RX stream type 1, length is total float count.
    return HEADER.pack(0,RATE,3,0,0,len(stereo),1,0,2,0,0,0,0,0,0,0)+struct.pack("<%df"%len(stereo),*stereo)

class AudioInput(asyncio.DatagramProtocol):
    def __init__(self, source_rate=SOURCE_RATE):
        self.source_rate=source_rate
        self.resampler=Resampler(source_rate)
        self.samples=collections.deque(maxlen=RATE//2)
        self.last_packet=None
        self.overflows=0
        self.underruns=0
    def datagram_received(self,data,addr):
        if addr[0]!="127.0.0.1" or not 0<len(data)<=2048: return
        now=time.monotonic()
        if self.last_packet is not None and now-self.last_packet>0.5:
            self.samples.clear()
            self.resampler=Resampler(self.source_rate)
        self.last_packet=now
        new=self.resampler.push(data)
        self.overflows+=max(0,len(self.samples)+len(new)-self.samples.maxlen)
        self.samples.extend(new)
    def block(self):
        if self.last_packet is None or time.monotonic()-self.last_packet>0.5:
            self.samples.clear()
        if len(self.samples)<FRAMES:
            self.underruns+=1
        return [self.samples.popleft() if self.samples else 0.0 for _ in range(FRAMES)]

class Session:
    def __init__(self,hz):
        self.hz=hz
        self.streaming=False
    def initial(self):
        return ["protocol:truSDX-RX-Lab,2.0;","device:truSDX fixed-frequency RX lab;",
                "receive_only:true;","trx_count:1;","channels_count:1;",
                f"vfo_limits:{self.hz},{self.hz};","if_limits:-3000,3000;",
                "modulations_list:usb;","modulation:0,usb;",f"dds:0,{self.hz};",
                f"vfo:0,0,{self.hz};","if:0,0,0;","split_enable:0,false;",
                "trx:0,false;","rx_enable:0,true;","tx_enable:0,false;",
                "audio_samplerate:48000;","audio_stream_sample_type:float32;",
                "audio_stream_channels:2;","start;","ready;"]
    def commands(self,message):
        if not isinstance(message,str) or len(message)>4096: return []
        replies=[]
        for command in message.lower().split(";")[:-1]:
            name,_,args=command.strip().partition(":")
            if name=="audio_start" and args=="0":
                self.streaming=True
                replies.append("audio_start:0;")
            elif name=="audio_stop" and args=="0":
                self.streaming=False
                replies.append("audio_stop:0;")
            elif name=="vfo" and args in ("0,0",f"0,0,{self.hz}"):
                replies.append(f"vfo:0,0,{self.hz};")
            elif name=="modulation" and args in ("0","0,usb"):
                replies.append("modulation:0,usb;")
            elif name=="trx" and args.startswith("0"):
                replies.append("trx:0,false;")
            elif name=="split_enable" and args in ("0","0,false"):
                replies.append("split_enable:0,false;")
            elif name=="audio_samplerate" and args in ("","48000"):
                replies.append("audio_samplerate:48000;")
            elif name=="audio_stream_sample_type" and args in ("","float32"):
                replies.append("audio_stream_sample_type:float32;")
            elif name=="audio_stream_channels" and args in ("","2"):
                replies.append("audio_stream_channels:2;")
            elif name=="rx_enable" and args in ("0","0,true"):
                replies.append("rx_enable:0,true;")
            elif name=="tx_enable" and args.startswith("0"):
                replies.append("tx_enable:0,false;")
        return replies

async def serve(hz,port,pcm_port,ready=None,source_rate=SOURCE_RATE):
    from websockets.asyncio.server import serve as ws_serve
    audio=AudioInput(source_rate)
    loop=asyncio.get_running_loop()
    transport,_=await loop.create_datagram_endpoint(lambda:audio,local_addr=("127.0.0.1",pcm_port))
    active=False
    async def handler(ws):
        nonlocal active
        if active:
            await ws.close(code=1013,reason="One receiver client only")
            return
        active=True
        state=Session(hz)
        async def receive():
            async for message in ws:
                for reply in state.commands(message):
                    await ws.send(reply)
        async def stream():
            deadline=loop.time()
            while True:
                if state.streaming:
                    await ws.send(rx_frame(audio.block()))
                else:
                    audio.samples.clear()
                deadline+=FRAMES/RATE
                if deadline<loop.time()-0.1: deadline=loop.time()
                await asyncio.sleep(max(0,deadline-loop.time()))
        tasks=[]
        try:
            for item in state.initial(): await ws.send(item)
            tasks=[asyncio.create_task(receive()),asyncio.create_task(stream())]
            await asyncio.wait(tasks,return_when=asyncio.FIRST_COMPLETED)
        finally:
            for task in tasks: task.cancel()
            await asyncio.gather(*tasks,return_exceptions=True)
            active=False
    try:
        async with ws_serve(handler,"127.0.0.1",port,origins=[None],max_size=4096,max_queue=4,write_limit=32768) as server:
            if ready is not None:
                ready.set_result((server.sockets[0].getsockname()[1], transport.get_extra_info("sockname")[1]))
            print(f"Experimental TCI RX-only at ws://127.0.0.1:{port}; fixed dial {hz} Hz",flush=True)
            print(f"PCM input UDP 127.0.0.1:{pcm_port}; set actual radio dial manually.",flush=True)
            while True:
                await asyncio.sleep(30)
                print(f"PCM samples dropped={audio.overflows}, underrun blocks={audio.underruns}",flush=True)
    finally:
        transport.close()

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--dial-hz",type=int,required=True,help="actual manually selected radio dial; metadata only")
    p.add_argument("--port",type=int,default=50001)
    p.add_argument("--pcm-port",type=int,default=50002)
    p.add_argument("--source-rate",type=int,default=SOURCE_RATE,metavar="HZ",help="match the measured radio RX rate (default 7812)")
    args=p.parse_args()
    if not 7000<=args.source_rate<=9000 or not 100000<=args.dial_hz<=60000000 or not all(1<=x<=65535 for x in (args.port,args.pcm_port)):
        p.error("invalid frequency or port")
    with contextlib.suppress(KeyboardInterrupt):
        asyncio.run(serve(args.dial_hz,args.port,args.pcm_port,source_rate=args.source_rate))

if __name__=="__main__": main()
