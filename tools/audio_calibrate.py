#!/usr/bin/env python3
"""Analyze a mono 16-bit PCM WAV recording offline. Never accesses radio or PTT."""
import argparse
import array
import json
import math
import sys
import wave

def analyze(samples, rate, reference_hz=None):
    if not samples or rate <= 0: raise ValueError("empty recording or invalid rate")
    n = len(samples)
    mean = sum(samples)/n
    rms = math.sqrt(sum((x-mean)**2 for x in samples)/n)
    peak = max(abs(x) for x in samples)
    dbfs = lambda v: 20*math.log10(v/32768) if v else None
    result = {"sample_rate_hz":rate,"samples":n,"seconds":n/rate,
              "dc_offset_counts":mean,"rms_dbfs":dbfs(rms),"peak_dbfs":dbfs(peak),
              "clipped_percent":100*sum(x in (-32768,32767) for x in samples)/n}
    if reference_hz is not None:
        if not math.isfinite(reference_hz) or not 0 < reference_hz < rate/2:
            raise ValueError("invalid reference")
        # Zero-crossing estimate for an isolated, clean single calibration tone only.
        first = last = None
        count = 0
        for i in range(1,n):
            if samples[i-1] < mean <= samples[i]:
                pos=i-1+(mean-samples[i-1])/(samples[i]-samples[i-1])
                if first is None: first=pos
                last=pos
                count+=1
        measured = (count-1)*rate/(last-first) if count > 1 else None
        result.update(reference_hz=reference_hz,measured_hz=measured,
                      offset_hz=measured-reference_hz if measured is not None else None)
    return result

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("wav")
    p.add_argument("--reference-hz",type=float,help="optional known clean single-tone reference; not automatic tuning")
    args = p.parse_args()
    with wave.open(args.wav,"rb") as w:
        if w.getnchannels()!=1 or w.getsampwidth()!=2 or w.getcomptype()!="NONE":
            p.error("expected mono uncompressed 16-bit PCM WAV")
        if w.getnframes()>min(w.getframerate()*600,30_000_000): p.error("recording exceeds analysis limit")
        rate=w.getframerate()
        samples=array.array("h",w.readframes(w.getnframes()))
        if sys.byteorder!="little": samples.byteswap()
    print(json.dumps(analyze(samples,rate,args.reference_hz),indent=2,allow_nan=False))

if __name__=="__main__": main()
