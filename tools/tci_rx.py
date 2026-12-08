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
# Queue level the clock-drift control holds (80 ms at 48 kHz): enough to absorb USB/UDP/event-loop jitter, small
# enough for FT8/WSPR timing. The radio's sample clock and the nominal --source-rate never match exactly (7812 vs the
# documented 7825 Hz is 0.17%), so without control the queue either fills to its 0.5 s cap and drops audio, or drains
# and pads blocks with silence.
TARGET = 4 * FRAMES
MAX_CORRECTION = 4  # samples dropped/repeated per 960-sample block: at most 0.42% rate correction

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

def rx_frame(samples, count=0):
    if not 0 < len(samples) <= 4096: raise ValueError("invalid frame length")
    if any(not math.isfinite(x) or not -1 <= x <= 1 for x in samples):
        raise ValueError("invalid sample")
    stereo = [v for x in samples for v in (x,x)]
    # TCI 2.1 Stream header: receiver, sample_rate, format (3 = float32), codec, crc, length (number of float
    # samples in data), type (1 = RX audio), channels, count (packet counter), reserv[7]. WSJT-X/JTDX declare the
    # last nine words reserved and ignore them; channels was previously written to the count word.
    return HEADER.pack(0,RATE,3,0,0,len(stereo),1,2,count & 0xFFFFFFFF,0,0,0,0,0,0,0)+struct.pack("<%df"%len(stereo),*stereo)

class AudioInput(asyncio.DatagramProtocol):
    def __init__(self, source_rate=SOURCE_RATE):
        self.source_rate=source_rate
        self.resampler=Resampler(source_rate)
        self.samples=collections.deque(maxlen=RATE//2)
        self.last_packet=None
        self.overflows=0
        self.underruns=0
        self.primed=False
        self.corrections=0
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
        """One 960-sample block. Starts (and restarts after an underrun) only once TARGET samples are queued, then
        keeps the queue near TARGET by dropping or repeating a few samples per block (clock-drift control)."""
        if self.last_packet is None or time.monotonic()-self.last_packet>0.5:
            self.samples.clear()
            if self.primed: self.underruns+=1
            self.primed=False
        if not self.primed:
            if len(self.samples)<TARGET:
                return [0.0]*FRAMES
            self.primed=True
        error=len(self.samples)-TARGET
        k=max(-MAX_CORRECTION,min(MAX_CORRECTION,int(error/(FRAMES//2))))  # no correction within 10 ms of TARGET
        if k>0:  # radio faster than nominal: drop k input samples
            for _ in range(k): self.samples.popleft()
            self.corrections+=k
        if len(self.samples)<FRAMES-max(0,-k):
            self.underruns+=1
            self.primed=False
            out=list(self.samples); self.samples.clear()
            return out+[0.0]*(FRAMES-len(out))
        out=[self.samples.popleft() for _ in range(FRAMES+min(0,k))]
        for _ in range(-k):  # radio slower than nominal: repeat the last sample
            out.append(out[-1])
        self.corrections+=max(0,-k)
        return out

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
        """Answer every recognised read or set with the actual fixed state. TCI servers reply to an unsupported set
        with the current value (TCI 2.1); staying silent left clients waiting for a reply until their timeout. Sets
        never change the dial, mode, split or transmit state here."""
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
            elif name in self.FIXED and (args=="" or args.split(",")[0]=="0" or name.startswith("audio_")):
                replies.append(self.FIXED[name].format(hz=self.hz))
        return replies

    FIXED={"vfo":"vfo:0,0,{hz};","dds":"dds:0,{hz};","modulation":"modulation:0,usb;","trx":"trx:0,false;",
           "split_enable":"split_enable:0,false;","rx_enable":"rx_enable:0,true;","tx_enable":"tx_enable:0,false;",
           "audio_samplerate":"audio_samplerate:48000;","audio_stream_sample_type":"audio_stream_sample_type:float32;",
           "audio_stream_channels":"audio_stream_channels:2;"}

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
            count=0
            while True:
                if state.streaming:
                    await ws.send(rx_frame(audio.block(),count))
                    count+=1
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
                print(f"PCM samples dropped={audio.overflows}, underrun blocks={audio.underruns}, drift corrections={audio.corrections} samples",flush=True)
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
