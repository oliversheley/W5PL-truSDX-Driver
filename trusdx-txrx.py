#!/usr/bin/env python3
# de SQ3SWF, PE1NNZ 2023
# W5PL Driver for DL2MAN (tr)uSDX: modified by W5PL, 2026. W5PL's changes: GPL-3.0-or-later, see LICENSE and NOTICE.md.
# The original trusdx-audio (above) states no license; its authors keep their rights to their code.

# Linux:
# sudo apt install portaudio19-dev
# stty -F /dev/ttyUSB0 raw -echo -echoe -echoctl -echoke -hupcl 115200;
# pactl load-module module-null-sink sink_name=TRUSDX sink_properties=device.description="TRUSDX"
# pavucontrol
###

# Windows 7:
# Install python3.6 (32 bits version)
# python -m pip install --upgrade pip
# python -m pip install pyaudio   # or download and install the matching version from: https://www.lfd.uci.edu/~gohlke/pythonlibs/#pyaudio
# python -m pip install pyaudio
# Install, extract VB-Audio Virtual Audio Cable from https://download.vb-audio.com/
# Install VB-Audio by clicking right on x64 executable and select Run as Administrator, click install driver
# Download and extract com0com from https://sourceforge.net/projects/com0com/
# setup.exe /S /D=C:\Program Files\com0com
# Install x64 executable. In case of driver-signing issues: every-time reboot Windows by holding F8 (Win7) or Shift (Win8/10), select "Disable Driver Signature Enforcement" in Advanced Boot options
# Select Start > com0com > Setup Command Prompt, and enter: uninstall > enter: install PortName=COM8 PortName=COM9
# or open Command Prompt > cd C:\Program Files (x86)\com0com > setupc install PortName=COM8 PortName=COM9
# Select CABLE audio devices and COM8 in WSJT-X or any other HAM radio program

# Build: sudo apt install patchelf && python -m pip install -U nuitka
# python -m nuitka --standalone trusdx-txrx.py

# Setup_com0com_v3.0.0.0_W7_x64_signed.exe  /S /D=C:\Program Files\com0com
# cd "c:\Program Files\com0com"
# setupc.exe install PortName=COM8 PortName=COM9
# (as admin) VBCABLE_Setup_x64.exe

###
# socat -d -d pty,link=/tmp/ttyS0,echo=0,ignoreeof,b115200,raw,perm=0777 pty,link=/tmp/ttyS1,echo=0,ignoreeof,b115200,raw,perm=0777 &
# sudo modprobe snd-aloop

try:
    import pyaudio
except ImportError:
    pyaudio = None  # only headless receive mode can run without PortAudio
import serial
import serial.tools.list_ports
# fix: pyserial loads its socket:// handler by name at run time, so the compiled Windows driver (Nuitka) left it out:
# --serial-url failed with "protocol 'socket' not known" (Windows ARM64 installer, 2026-11-10). Import it here so every
# build includes it.
import serial.urlhandler.protocol_socket  # noqa: F401
import threading
import time
import socket
import os
import datetime
import array
import argparse
import json
import re
import math
from collections import deque
import sys
from sys import platform

DRIVER_NAME = "W5PL Driver for DL2MAN (tr)uSDX"   # based on trusdx-audio by SQ3SWF / PE1NNZ
DRIVER_VERSION = "beta-2026-11-10 (network radio, streaming reset after TX, --tx-gain)"
audio_tx_rate_trusdx = 4800
audio_tx_rate = 10473  # fix: was 11520 (100% of the 115200 baud link: trx misses bytes -> rough audio, stuck/crashed TX).
# The trx plays each TX byte the moment it arrives (DL2MAN: "11520 Hz, or lower if samples are sent continuously at
# equal intervals rather than in blocks"), so a lower rate sent in blocks (beta 8000 S/s in 20 ms pieces) is played too
# fast with gaps = garbled on air (heard 2026-11-08). With 2 stop bits the link itself paces the bytes evenly at
# 115200/11 = 10473 B/s and the trx gets ~9% spare time per byte. Tested on air 2026-11-08: cleaner than 11520, un-key 0.1 s.
audio_rx_rate = 7812
buf = deque(maxlen=80)  # cap queued RX chunks even if playback stalls
buf_lock = threading.Lock()
# fix: RX audio was played as unsigned 8-bit (silence = 128). Whenever the stream ran dry (TX, an underrun, a
# reconnect or a disconnected radio) the audio layer filled the gap with zero bytes = FULL-SCALE NEGATIVE DC, so
# the WSJT-X input showed 100% / clicks. Played as signed 8-bit instead (silence = 0): flip the sign bit.
U8_TO_S8 = bytes((i ^ 0x80) for i in range(256))
urs = [0]   # underrun counter
STATS = {'raw': 0, 'audio': 0, 'played': 0, 'urs': 0, 'ts': 0.0}  # -v: RX audio statistics, logged every 5 s
unkey_ts = [0.0]  # time of last un-key safety repeat
ua_ts = [0.0]     # last time the streaming watchdog re-sent UA
ua_gap = [1.0]    # watchdog interval: doubles (to 8 s) while the trx stays silent, so a rebooting trx gets quiet time
trx_down_logged = [False]  # 'trx not responding' logged for the current outage
audio_streak_ts = [0.0]    # start of the current unbroken run of RX audio (a rebooting trx sends only short bursts)
rx_any_ts = [0.0]          # last time ANY byte came from the trx (audio, CAT reply or boot burst)
ua_tries = [0]             # watchdog UA attempts in the current outage
outage = [False]           # trx stopped streaming in RX and has not streamed steadily since
outage_times = []          # start times of recent outages (boot-loop detection)
after_tx = []              # frequency/mode changes received during TX, sent once the trx streams RX again
pause_until = [0.0]        # boot-loop breaker: no traffic to the trx until this time
t_unkey = [0.0]   # time the last un-key sequence finished
second_unkey_at = [0]  # when to send the 2nd RX+UA after an un-key (0 = none pending)
reset_check_at = [0]   # when to check whether the 2nd RX+UA brought RX audio back (0 = none pending)
reset_seq = [0, 0.0]   # streaming reset in progress: [step 1-3 (0 = none), time of the next step]
TX_LEVEL = [0, 0, 0]   # this transmission's TX audio: [peak after --tx-gain, clipped samples, samples]
start_ts = [time.monotonic()]  # driver start, the watchdog waits a few seconds after startup
RUN_GEN = [0]      # incremented on every run()/reconnect; threads from an older run exit
shutdown_requested = [False]  # process termination, distinct from a reconnect
tx_history = deque()  # completed driver-initiated TX intervals; survives reconnects
last_tx_end = [None]
tx_started_at = [None]  # monotonic timestamp before first TX write
tx_lockout = [False]  # safety breaker: once tripped, TX stays refused until the driver is restarted (see LOCKOUT_HELP)
LOCKOUT_HELP = ("TX is locked out until you restart the driver. Check the radio is receiving (switch it off if in doubt), "
                "find the cause, then stop the driver with Ctrl+C and start it again.")
tx_cat_session = [None]  # TCP session that initiated CAT PTT
tx_may_be_keyed = [False]  # conservative latch: set before writing TX0, clear only after sending RX
tx_broken = [False]  # set when the trx answers E; during TX (left audio mode): stop sending TX audio
reply_cache = {}  # last trx reply per CAT command (b'IF' -> b'IF...;'), answers hamlib polls during TX
RX_RATE = [None, None, 0]  # first/last receive chunk time, samples since first chunk
rx_seen_ts = [0.0]  # last time RX audio stream data arrived from the trx (it sends none while transmitting)
status = [False, False, True, False, False]	# tx_state, cat_streaming_state, running, cat_active, keyed_by_rts_dtr
RAWLOG = [None, 0]  # debug: --rawlog FILE (or TRUSDX_RAWLOG=FILE) records raw trx reads

def utcnow():
    """Naive UTC timestamp for log lines (same format as the deprecated datetime.utcnow())."""
    return datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)

def log(msg):
    if config['verbose']: print(f"{utcnow()} {msg}")

def show_audio_devices(pa):
    for i in range(pa.get_device_count()):
        print(pa.get_device_info_by_index(i))
    for i in range(pa.get_host_api_count()):
        print(pa.get_host_api_info_by_index(i))


def find_audio_device(pa, name, direction):
    """Resolve a named device with the required channel direction; never silently fall back."""
    if not name:
        return None  # PortAudio default, explicitly selected by --direct or Linux defaults
    channel_key = 'maxInputChannels' if direction == 'input' else 'maxOutputChannels'
    matches = []
    for i in range(pa.get_device_count()):
        info = pa.get_device_info_by_index(i)
        if name.casefold() in info['name'].casefold() and info[channel_key] > 0:
            matches.append((i, info['name']))
    exact = [i for i, label in matches if label.casefold() == name.casefold()]
    candidates = exact or [i for i, _ in matches]
    if len(candidates) != 1:
        raise ValueError(f"Audio {direction} device {name!r}: expected one match, found {len(candidates)}")
    return candidates[0]


def show_serial_devices():
    for port in serial.tools.list_ports.comports():
        print(port)

def find_serial_device(name, occurance = 0):
    ports = serial.tools.list_ports.comports()
    result = [port.device for port in ports if name and name in (port.description or '')]
    if not result and name in ("USB Serial", "CH340"):
        # fix: some CH340s describe themselves differently (Linux: "USB2.0-Serial"); match WCH's USB vendor ID instead
        result = [port.device for port in ports if port.vid == 0x1A86]
    return result[occurance] if 0 <= occurance < len(result) else ""

def select_radio_port(name, explicit_port=""):
    if explicit_port:
        return explicit_port
    ports = serial.tools.list_ports.comports()
    matches = sorted({p.device for p in ports
                      if name in (p.description or "") or p.vid == 0x1A86})
    if len(matches) == 2 and platform == "darwin" and any("wchusbserial" in m for m in matches) \
            and any("usbserial-" in m for m in matches):
        raise ValueError(f"Two serial ports for what is probably one radio: {matches}. An old WCH CH340 driver is "
                         "installed next to Apple's built-in one, and only one of the two ports works. Remove the WCH "
                         "driver (macOS has its own since 10.14) and restart, or pick a port with --serial-port.")
    if len(matches) != 1:
        raise ValueError(f"Expected one radio serial port, found {len(matches)}: {matches}. "
                         "Use --serial-port to select the correct device.")
    return matches[0]


def write_radio(ser, data):
    written = ser.write(data)
    if written != len(data):
        raise serial.SerialTimeoutException(f"Short radio write: {written}/{len(data)} bytes")


DRAIN_STALL_SECONDS = 1.0
ADAPTER_FIFO_SECONDS = 0.006   # ~64 bytes at 10473 B/s


def drain(ser, stall=None):
    """Wait until bytes queued for the radio have left the port, like ser.flush(), but fail instead of blocking
    forever. ser.flush() is tcdrain on macOS/Linux and has no timeout: a wedged USB adapter could hang the only
    writer thread, and with it the TX watchdog. Here the output queue must keep shrinking; if it makes no progress
    for `stall` seconds, raise SerialTimeoutException, which the callers already treat as an uncertain TX state
    (emergency RX, lockout). A full TX prefill at 10473 B/s drains continuously, so it never stalls this long.
    Once the queue is empty it does NOT call tcdrain: on macOS tcdrain is known to hang (CPython issue 97001) and a
    bridge author measured multi-second tcdrain stalls with this radio's CH340 (trusdx-mac-audio-bridge 0.3.0); a
    short wait covers the adapter's own few-byte FIFO instead. Ports without out_waiting (network socket://, test
    doubles) fall back to flush()."""
    stall = DRAIN_STALL_SECONDS if stall is None else stall
    try:
        waiting = ser.out_waiting
    except (AttributeError, NotImplementedError, OSError, serial.SerialException):
        ser.flush()
        return
    if not isinstance(waiting, int):
        ser.flush()
        return
    last, deadline = waiting, time.monotonic() + stall
    while waiting > 0:
        time.sleep(0.002)
        waiting = ser.out_waiting
        now = time.monotonic()
        if waiting < last:
            last, deadline = waiting, now + stall
        elif now >= deadline:
            raise serial.SerialTimeoutException(f"radio output stalled with {waiting} bytes queued for {stall:g} s")
    time.sleep(ADAPTER_FIFO_SECONDS)   # kernel queue empty; let the adapter's FIFO (a few dozen bytes) go out


def cat_write(cat, data):
    """Write to the CAT app's virtual port. If the app has closed its end (Windows VSPE: COM8 closed), a blocking
    write would time out and kill the driver; a reply nobody is waiting for can safely be dropped."""
    try:
        cat.write(data)
        cat.flush()
    except serial.SerialTimeoutException:
        log(f"CAT app not reading - dropped {data!r}")

def mark_audio():
    now = time.monotonic()
    if now - rx_seen_ts[0] > 0.3: audio_streak_ts[0] = now   # audio (re)started after a gap
    rx_seen_ts[0] = now

def queue_rx_audio(data):
    now = time.monotonic()
    with buf_lock:
        if RX_RATE[1] is None or now - RX_RATE[1] > 0.5:
            RX_RATE[:] = [now, now, 0]  # exclude the first burst from rate estimation
        else:
            RX_RATE[1] = now
            RX_RATE[2] += len(data)
        buf.append(data)
        STATS['audio'] += len(data)


def handle_cat_reply(cat, d):
    if d == b'E;' and (status[0] or tx_may_be_keyed[0] or time.monotonic() - unkey_ts[0] < 2.0):
        if (status[0] or tx_may_be_keyed[0]) and not tx_broken[0]:
            tx_broken[0] = True
            print("WARNING: radio left TX audio mode", flush=True)
        return
    if d.startswith(b'UA') and len(d) <= 4:
        return
    if d == b'?;' and (time.monotonic() - unkey_ts[0] < 2.0 or time.monotonic() - ua_ts[0] < 0.5):
        return
    if len(d) > 3 and re.fullmatch(rb'[A-Z]{2}[0-9A-Z +\-]*;', d) and not status[0] and not tx_may_be_keyed[0]:
        reply_cache[d[:2]] = d
    if status[3]:
        cat_write(cat, d)
        log(f"O: {d}")


rx_parser_epoch = [0]  # TX/RX transitions invalidate incomplete receive frames


class RxStreamParser:
    """Incremental CAT/U8 demultiplexer. USB reads are not protocol frames.

    Legacy 2.00x sometimes resumes without US; allow non-CAT bytes to
    start audio in compatibility mode. Unmarked ASCII-looking audio is
    inherently ambiguous; strict mode requires an explicit US marker.
    """
    MAX_CAT = 128
    def __init__(self):
        self.pending = bytearray()
        self.audio = False
        self.discard = False
        self.epoch = rx_parser_epoch[0]

    def emit(self, data):
        if data and not status[0] and not tx_may_be_keyed[0]:
            mark_audio()
            queue_rx_audio(bytes(data))

    def feed(self, cat, data):
        if self.epoch != rx_parser_epoch[0]:
            self.pending.clear()
            self.audio = self.discard = False
            self.epoch = rx_parser_epoch[0]
        self.pending.extend(data)
        while self.pending:
            if self.discard:
                i = self.pending.find(b';')
                if i < 0:
                    self.pending.clear()
                    break
                del self.pending[:i+1]
                self.discard = False
                continue
            if self.audio:
                i = self.pending.find(b';')
                if i < 0:
                    self.emit(self.pending)
                    self.pending.clear()
                    break
                self.emit(self.pending[:i])
                del self.pending[:i+1]
                self.audio = False
                continue
            if self.pending[0] == 59:
                del self.pending[0]
                continue
            if self.pending[0] == ord('U') and len(self.pending) == 1:
                break
            if self.pending.startswith(b'US'):
                del self.pending[:2]
                self.audio = True
                continue
            i = self.pending.find(b';')
            # A CAT candidate can span any number of USB reads. Do not emit
            # a partial ASCII response as audio or mark a marker as samples.
            candidate = self.pending if i < 0 else self.pending[:i]
            plausible = bool(candidate) and (65 <= candidate[0] <= 90 or candidate[0] == 63)
            plausible = plausible and all(32 <= c <= 126 for c in candidate)
            if plausible and i >= 0 and i <= self.MAX_CAT:
                d = bytes(self.pending[:i+1])
                del self.pending[:i+1]
                if re.fullmatch(rb'(?:[A-Z]{1,2}[0-9A-Z +\-]*|\?);', d):
                    handle_cat_reply(cat, d)
                else:
                    log("Discarded malformed CAT response")
                continue
            if plausible and i < 0 and len(candidate) <= self.MAX_CAT:
                break
            if config['strict_rx_framing'] or status[0] or tx_may_be_keyed[0]:
                if i >= 0:
                    del self.pending[:i+1]
                else:
                    self.pending.clear()
                    self.discard = True
                continue
            # Compatibility with observed old firmware that resumes U8
            # without US. Never enable this fallback while TX is possible.
            self.audio = True
        status[1] = self.audio


RX_PARSER = RxStreamParser()


def handle_rx_audio(ser, cat, pastream, d):
    RX_PARSER.feed(cat, d)


def receive_serial_audio(ser, cat, pastream, gen=None):
    try:
        log("receive_serial_audio")
        while alive(gen):
            waiting = ser.in_waiting
            if not waiting:
                time.sleep(0.001)
                continue
            raw = ser.read(min(waiting, 512))
            if not raw:
                continue
            rx_any_ts[0] = time.monotonic()
            STATS['raw'] += len(raw)
            if config['verbose'] and time.monotonic() - STATS['ts'] >= 5:
                dt = time.monotonic() - STATS['ts'] if STATS['ts'] else 0
                if dt: log(f"RX stats {dt:.1f}s: from trx {STATS['raw']/dt:.0f} B/s, audio {STATS['audio']/dt:.0f} S/s, played {STATS['played']/dt:.0f} S/s (nominal {audio_rx_rate}), underruns {urs[0]-STATS['urs']}, buffered {len(buf)} chunks, streaming={int(status[1])}")
                STATS.update(raw=0, audio=0, played=0, urs=urs[0], ts=time.monotonic())
            if RAWLOG[0] and RAWLOG[1] < 20000 and (b';' in raw or not status[1]):
                RAWLOG[1] += 1
                RAWLOG[0].write(f"{utcnow().strftime('%H:%M:%S.%f')} st={int(status[1])} raw={raw!r}\n")
                RAWLOG[0].flush()
            handle_rx_audio(ser, cat, pastream, raw)
    except Exception as e:
        log(e)
        if gen is None or gen == RUN_GEN[0]: status[2] = False
        if config['verbose'] and (gen is None or gen == RUN_GEN[0]): raise


def alive(gen):
    """True while the run() that started this thread is still the current one (see RUN_GEN)."""
    return not shutdown_requested[0] and status[2] and gen == RUN_GEN[0]

class LocalPCMSink:
    """Experimental receive-only signed PCM8 datagrams, no audio device required."""
    def __init__(self, port):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.setblocking(False)
        self.target = ('127.0.0.1', port)
        self.dropped = 0
    def write(self, data):
        try:
            self.sock.sendto(data, self.target)
        except OSError:
            self.dropped += len(data)
    def stop_stream(self): pass
    def start_stream(self): pass
    def close(self): self.sock.close()


def play_receive_audio(pastream, gen=None):
    try:
        log("play_receive_audio")
        while alive(gen):
            if len(buf) < 2:
                #log(f"UNDERRUN #{urs[0]} - refilling")
                urs[0] += 1
                # fix: this wait never checked for shutdown, so after a radio reconnect the OLD playback thread
                # survived and both old and new threads wrote RX audio to BlackHole (input pegged at 100%).
                while len(buf) < 10 and alive(gen):
                    time.sleep(0.001)
                continue
            # fix: after a network stall (--serial-url on weak Wi-Fi) RX audio arrives in a burst; the elastic buffer
            # below catches up only ~2%, leaving RX audio late for a minute (FT8 DT off). Drop the backlog instead.
            with buf_lock:
                if len(buf) >= 80:
                    while len(buf) > 20: buf.popleft()
                    log("I: RX audio backlog dropped (arrived late in a burst)")
                if not buf: continue
                d = buf.popleft()
            # fix: the trx's sample clock runs ~0.15% slower than the nominal 7812 S/s the audio device plays, so
            # the buffer slowly drained and a ~50 ms gap (underrun + refill) came every ~30 s. Elastic buffer:
            # repeat one sample when the buffer runs low, drop one when it grows (inaudible at this rate).
            n = len(buf)
            if not isinstance(pastream, LocalPCMSink):
                if n < 6 and len(d) > 1: d = d + d[-1:]
                elif n > 30 and len(d) > 2: d = d[:-1]
            if not status[0]: pastream.write(d.translate(U8_TO_S8))
            STATS['played'] += len(d)
    except Exception as e:
        log(e)
        if gen is None or gen == RUN_GEN[0]: status[2] = False   # a stale thread must not stop the next run
        if config['verbose'] and (gen is None or gen == RUN_GEN[0]): raise

def tx_cat_delay(ser):
    #ser.reset_output_buffer() # because trusdx TX buffers can be full, empty host buffers (but reset_output_buffer does not seem to work)
    drain(ser)  # because trusdx TX buffers can be full, wait until all buffers are empty
    #time.sleep(0.003 + config['block_size']/audio_tx_rate) # time.sleep(0.01) and wait a bit before interrupting TX stream for a CAT cmd
    #time.sleep(0.0005 + 32/audio_tx_rate_trusdx) # and wait until trusdx buffers are read
    time.sleep(0.010) # and wait a bit before interrupting TX stream for a CAT cmd

def ua_cmd():
    return b"UA2;" if not config['unmute'] else b"UA1;"

def encode_tx(samples, gain=1.0):
    """16-bit TX audio -> the trx's unsigned 8-bit samples. --tx-gain scales it first (clipped at full scale). Byte
    0x3B is ';', which would end the TX audio stream, so it becomes 0x3A."""
    arr = array.array('h', samples)
    if arr:   # -v: peak level and clipping per transmission, logged at un-key
        pk = max(max(arr), -min(arr)) * gain
        TX_LEVEL[0] = max(TX_LEVEL[0], pk)
        if pk > 32767: TX_LEVEL[1] += sum(1 for x in arr if abs(x * gain) > 32767)
        TX_LEVEL[2] += len(arr)
    if gain != 1.0: s8 = bytearray([128 + max(-32768, min(32767, int(x * gain))) // 256 for x in arr])
    else:           s8 = bytearray([128 + x // 256 for x in arr])
    return s8.replace(b'\x3b', b'\x3a')

def tx_level_report():
    """'TX audio peak 71% of full scale, 0 clipped' for the last transmission (-v), then reset."""
    peak, clipped, n = TX_LEVEL
    TX_LEVEL[:] = [0, 0, 0]
    if not n: return ""
    return f"TX audio peak {min(peak, 32768) / 327.68:.0f}% of full scale{f' (before clipping {peak / 327.68:.0f}%)' if peak > 32767 else ''}, {clipped} of {n} samples clipped ({100 * clipped / n:.1f}%)"

def start_stream_reset(why):
    """Reset the trx's CAT audio streaming: ;UA0; (off), 200 ms, ;UA2; (on), 50 ms, ;RX;. Runs step by step from
    the TX loop (step_stream_reset), so CAT replies to the app are never held up. Idea from jasiek's
    trusdx-mac-audio-bridge, which does this after every TX: 2.00x can stay silent after TX until streaming is
    switched off and on again (UA alone isn't always enough)."""
    reset_seq[0] = 1; reset_seq[1] = time.monotonic() + 0.05
    log(f"I: streaming reset scheduled ({why})")

def step_stream_reset(ser, now):
    step = reset_seq[0]
    if not step or now < reset_seq[1]: return
    if status[0]: reset_seq[0] = 0; log("I: streaming reset cancelled (transmitting)"); return
    if   step == 1: write_radio(ser, b";UA0;");         reset_seq[0] = 2; reset_seq[1] = now + 0.2
    elif step == 2: write_radio(ser, b";" + ua_cmd());  reset_seq[0] = 3; reset_seq[1] = now + 0.05
    else:           write_radio(ser, b";RX;");          reset_seq[0] = 0
    drain(ser)
    unkey_ts[0] = time.monotonic()   # filters stray ?;/UA replies and answers polls from cache while the trx settles
    if not reset_seq[0]: log("I: streaming reset done: ;UA0; ;UA; ;RX;")

def tx_used_seconds(now, window=None):
    """Conservative rolling duty-cycle accounting, including a currently keyed interval."""
    window = config['duty_window'] if window is None else window
    cutoff = now - window
    while tx_history and tx_history[0][1] <= cutoff:
        tx_history.popleft()
    used = sum(max(0.0, min(end, now) - max(begin, cutoff))
               for begin, end in tx_history)
    if tx_started_at[0] is not None:
        used += max(0.0, now - max(tx_started_at[0], cutoff))
    return used


def record_tx_end(now=None):
    now = time.monotonic() if now is None else now
    if tx_started_at[0] is not None:
        tx_history.append((tx_started_at[0], now))
        last_tx_end[0] = now
        tx_used_seconds(now)
    tx_started_at[0] = None


def protection_reason(now):
    if config['min_rx_seconds'] and last_tx_end[0] is not None:
        if now - last_tx_end[0] < config['min_rx_seconds']:
            return "minimum receive cooldown"
    if config['max_duty_percent'] < 100:
        if tx_used_seconds(now) >= config['duty_window'] * config['max_duty_percent'] / 100:
            return "rolling TX duty budget exhausted"
    return None


def start_tx(ser, pastream, why, cat_session=None, session_check=None):
    """Key the trx for CAT-streamed TX audio. Shared by CAT and RTS/DTR PTT."""
    wait = 3.0 if config['serial_url'] else 1.0      # over the network RX audio can pause for a second on Wi-Fi
    if shutdown_requested[0] or not status[2]: return
    if config['receive_only'] or config['rx_pcm_port'] or tx_lockout[0] or tx_may_be_keyed[0] or status[0]:
        if tx_lockout[0] and not (config['receive_only'] or config['rx_pcm_port']):
            print(f"{utcnow()} WARNING: TX refused ({why}). {LOCKOUT_HELP}", file=sys.stderr, flush=True)
        else:
            log(f"TX refused (receive-only, or uncertain/active TX; {why})")
        return
    if not rx_seen_ts[0] or rx_seen_ts[0] < t_unkey[0] or time.monotonic() - rx_seen_ts[0] > wait:
        # trx not streaming: TX0 would key it without TX audio mode (E; flood, stuck). Re-enable first.
        ua_ts[0] = t0 = time.monotonic()
        write_radio(ser, ua_cmd())
        drain(ser)
        while status[2] and time.monotonic() - t0 < wait and rx_seen_ts[0] < t0: time.sleep(0.02)
        log(f"I: UA before TX (trx was not streaming) -> streaming {'back' if rx_seen_ts[0] >= t0 else 'NOT back'}")
        if rx_seen_ts[0] < t0:
            # SAFETY: keying a trx that isn't in CAT streaming mode puts it in TX without audio mode; it then floods
            # E; and can stay keyed (seen 2026-11-08 after a settings reset). Don't key it at all.
            print(f"{utcnow()} WARNING: not keying the (tr)uSDX: it is not streaming audio (TX refused, {why})")
            return
    if shutdown_requested[0] or not status[2]: return
    if session_check is not None and cat_session != session_check():
        log('TX refused: CAT session changed during startup')
        return
    now = time.monotonic()
    reason = protection_reason(now)
    if reason:
        print(f'WARNING: TX refused ({reason})', file=sys.stderr, flush=True)
        return
    TX_LEVEL[:] = [0, 0, 0]
    tx_started_at[0] = now
    tx_cat_session[0] = cat_session
    tx_may_be_keyed[0] = True  # a partial write or failed flush can still key the physical radio
    rx_parser_epoch[0] += 1
    with buf_lock:
        buf.clear()
        RX_RATE[:] = [None, None, 0]
    rx_seen_ts[0] = 0
    write_radio(ser, b"TX0;")   # only TX0 takes TX audio over the CAT stream (plain TX; makes the trx flood "E;")
    drain(ser)
    # give the trx a moment to switch to TX, then announce the audio stream with "US" (per the (tr)uSDX
    # CAT docs audio follows US). Audio sent straight after TX0 was parsed as commands -> E;
    if not config['serial_url']: time.sleep(0.05)   # over the network the bridge waits the 50 ms next to the radio
    if is_ng():
        # nG (DL2MAN operating guide section 9): transmit audio starts at the first byte >= 0x80, with no US marker;
        # start with about 150 ms of 0x80 but keep the wire lead near 40 ms. So: the lead now, the rest paced in
        # 20 ms blocks, and only then start capturing the app's audio.
        silence = bytes([0x80]) * (audio_tx_rate * 20 // 1000)
        write_radio(ser, bytes([0x80]) * (audio_tx_rate * tx_prefill_ms() // 1000))
        if not config['serial_url']:
            for _ in range(NG_LEADIN_BLOCKS):
                time.sleep(0.02)
                write_radio(ser, silence)
    else:
        write_radio(ser, b"US")
        drain(ser)
        # fix: ~40 ms of silence first (no flush: it must stay queued), so jitter in the audio input never leaves a gap
        # on the link (the trx would hear one as a click). The link drains as fast as audio arrives, so the backlog
        # stays. Over the network the cushion is larger (--net-buffer, default 200 ms) so Wi-Fi delays never gap.
        write_radio(ser, bytes([0x80]) * (audio_tx_rate * tx_prefill_ms() // 1000))
    status[0] = True
    reset_seq[0] = 0; reset_check_at[0] = second_unkey_at[0] = 0   # nothing from the last un-key may run during TX
    tx_broken[0] = False
    log(f"I: TX0; + {'lead-in' if is_ng() else 'US'} ({why})")
    if pastream:
        pastream.stop_stream()
        pastream.start_stream()

def tx_prefill_ms():
    """Silence queued ahead of the TX audio: 40 ms on USB (60 ms on nG, so the wire lead stays 40-60 ms between
    20 ms blocks), --net-buffer (200 ms) over the network."""
    if config['serial_url']: return config['net_buffer']
    return 60 if is_ng() else 40


def is_ng():
    return config.get('firmware') == 'ng'


NG_TX_RATE = 4808        # nG consumes 4807.69 B/s (20 MHz / (64 x 65)) and throws the surplus away
NG_LEADIN_BLOCKS = 5     # 60 ms lead + 5 x 20 ms paced = 160 ms of 0x80 before the app's audio (guide: ~150 ms)
NG_TAIL_MS = 60          # guide: end with ~60 ms of 0x80, then ';' 'RX;' 'UA2;' directly after the audio

def stop_tx(ser, pastream, why):
    """Un-key. Measured on firmware 2.00x: stop the TX audio, 200 ms quiet, ;RX;, 100 ms, ;UA2;
    -> back in RX with streaming in ~0.1-0.3 s every time. Sending ;RX; right behind the audio stream
    was often ignored and left the trx stuck in TX. Shared by CAT and RTS/DTR PTT."""
    was_tx = status[0] or tx_may_be_keyed[0]
    tx_may_be_keyed[0] = True  # even an explicit RX may be trying to recover an unexpectedly keyed radio
    status[0] = False                    # no more TX audio from the loop
    ng = is_ng()
    if ng and was_tx:
        # nG: end with ~60 ms of 0x80, then ';' 'RX;' 'UA2;' straight behind the audio (no 2.00x quiet interval)
        write_radio(ser, bytes([0x80]) * (audio_tx_rate * NG_TAIL_MS // 1000))
    else:
        drain(ser)                      # wait until queued TX audio has left the port
    unkey_ts[0] = time.monotonic()            # drop stray ?;/E; and answer polls from cache meanwhile
    # over the network the bridge on the Pi applies this timing next to the radio (it can see when the queued audio
    # has left the port); waiting here too would only make hamlib/xara wait (xara exits if PTT takes over 1 s)
    net = bool(config['serial_url'])
    if was_tx and not net and not ng: time.sleep(0.2)
    write_radio(ser, b";RX;")
    drain(ser)
    tx_may_be_keyed[0] = False  # command sent, not proof of RF state; existing RX watchdog still applies
    record_tx_end()
    tx_cat_session[0] = None
    rx_parser_epoch[0] += 1
    if not net and not ng: time.sleep(0.1)
    write_radio(ser, b";" + ua_cmd())           # trx drops RX streaming after TX: re-enable it
    drain(ser)
    unkey_ts[0] = t_unkey[0] = time.monotonic()
    second_unkey_at[0] = time.monotonic() + 1.5   # fallback only, fires if no RX audio came back
    if was_tx and config['reset_after_tx']: start_stream_reset("--reset-after-tx")
    if was_tx and config['verbose']: log(f"I: {tx_level_report()}")
    log(f"I: {('timing by the bridge, ' if net else '60 ms tail, ' if ng else '200 ms quiet, ') if was_tx else ''};RX; + ;UA; ({why})")
    if pastream:
        pastream.stop_stream()
        pastream.start_stream()

def emergency_unkey(ser):
    """Best-effort RX on teardown, including failed TX startup or failed normal unkey."""
    if not (status[0] or tx_may_be_keyed[0]):
        return True
    tx_lockout[0] = True  # breaker: an interrupted or uncertain transmission needs an operator restart
    status[0] = False
    tx_may_be_keyed[0] = True
    try:
        # Preserve upstream's 2.00x quiet interval before RX; the bridge times it locally; nG takes RX; at once.
        if not config['serial_url'] and not is_ng():
            time.sleep(0.2)
        if ser is None:
            raise RuntimeError("radio serial port unavailable")
        write_radio(ser, b";RX;")
        drain(ser)
    except Exception as exc:
        print(f"WARNING: emergency RX failed ({exc}); radio may still be transmitting. "
              "Check the radio and switch it off if necessary.", file=sys.stderr, flush=True)
        return False
    tx_may_be_keyed[0] = False
    record_tx_end()
    tx_cat_session[0] = None
    rx_parser_epoch[0] += 1
    print("Driver stopping while radio may be transmitting: sent RX; (RF state not verified)")
    return True


def check_tx_watchdog(ser, pastream, cat, now=None):
    """Called by the sole serial writer. Cannot interrupt a blocked native/serial call."""
    if not (status[0] or tx_may_be_keyed[0]):
        return False
    now = time.monotonic() if now is None else now
    reason = None
    if tx_started_at[0] is not None and now - tx_started_at[0] >= config['max_tx_seconds']:
        reason = "maximum TX duration exceeded"
    elif tx_cat_session[0] is not None and tx_cat_session[0] != cat.session_token():
        reason = "TCP CAT client disconnected or replaced"
    elif tx_broken[0]:
        reason = "radio reported TX audio mode failure"
    elif config["max_duty_percent"] < 100 and tx_used_seconds(now) >= config["duty_window"] * config["max_duty_percent"] / 100:
        reason = "rolling TX duty budget exhausted"
    elif config["max_clip_percent"] < 100 and TX_LEVEL[2] >= audio_tx_rate and 100 * TX_LEVEL[1] / TX_LEVEL[2] >= config["max_clip_percent"]:
        reason = "TX audio clipping threshold exceeded"
    if reason is None:
        return False
    tx_lockout[0] = True
    after_tx.clear()
    print(f"WARNING: {reason}; sending RX. {LOCKOUT_HELP}", file=sys.stderr, flush=True)
    stop_tx(ser, pastream, reason)
    return True


# Driver VOX (--vox) was removed: it keyed only when a 20 ms block's extremes were exactly 64/191 (full scale before an
# old //512 -> //256 change), un-keyed CAT transmissions on any other block, and a working VOX would key the radio on any
# loud audio. Digital modes use CAT (or RTS/DTR) PTT.

def handle_rts_dtr(ser, cat, pastream=None):
    if not status[4] and (cat.cts or cat.dsr):
        status[4] = True    # keyed by RTS/DTR
        # fix: this keyed the radio silently. A program that opens COM8 with DTR/RTS high (WSJT-X with Force Control
        # Lines blank, seen 2026-11-09) transmits without anyone pressing TX. Say so, and how to turn it off.
        print(f"{utcnow()} KEYED by {'RTS' if cat.cts else 'DTR'} on COM8 (RTS/DTR PTT). If you didn't "
              "press TX: set DTR and RTS to Low in the program, or start the driver with --no-rtsdtr")
        start_tx(ser, pastream, "RTS/DTR")
    elif status[4] and not (cat.cts or cat.dsr):  #if keyed by RTS/DTR
        status[4] = False
        print(f"{utcnow()} un-keyed: RTS/DTR on COM8 dropped")
        stop_tx(ser, pastream, "RTS/DTR")

def silence_limit():
    """Seconds without RX audio before the trx counts as not responding. Over USB a gap means a crash/reboot; over
    the network (--serial-url) Wi-Fi stalls of 1-2 s are normal (measured: 15% loss, 0.6 s spikes), so wait longer."""
    return 4.0 if config['serial_url'] else 1.5

def trx_silent(now=None):
    """In RX the trx streams audio continuously; if none has arrived for 1.5 s it is not responding (rebooting
    after a crash, e.g. when its buttons/knobs are used while streaming, or busy). Not during TX or right after it."""
    now = time.monotonic() if now is None else now
    if status[0] or now - unkey_ts[0] <= 2.0 or now - start_ts[0] <= 5.0: return False
    if now - rx_seen_ts[0] > silence_limit(): return True
    return outage[0] and now - audio_streak_ts[0] < 1.0   # boot bursts don't count as 'back'

RECEIVE_ONLY_QUERIES = (b"ID;", b"FA;", b"FB;", b"MD;", b"IF;", b"RX;", b"PS;", b"AI;", b"AI0;", b"AG0;", b"FL0;",
                        b"VX;", b"FR;", b"FT;", b"FR0;", b"FT0;", b"FW;")


def handle_cat(pastream, ser, cat):
    if(cat.inWaiting()):
        if not status[3]:
            status[3] = True
            log("CAT interface active")
        session = cat.session_token() if isinstance(cat, TcpCat) else None
        d = cat.read_until(b";")
        if isinstance(cat, TcpCat) and (session is None or session != cat.session_token()):
            return
        if not re.fullmatch(rb'[A-Z]{2}[0-9A-Z +\-]{0,125};', d):
            log('Malformed or incomplete CAT command discarded')
            cat_write(cat, b'?;')
            return
        if config["rx_pcm_port"] and d not in (b"ID;", b"FA;", b"FB;", b"MD;", b"IF;", b"RX;"):
            print("WARNING: headless RX mode refuses CAT setters and PTT", file=sys.stderr)
            cat_write(cat, b'?;')  # answer at once: silence makes hamlib wait out its timeout and retries
            return
        # FR0;/FT0; (receive and transmit on VFO A, i.e. no split) and the FW; filter query are sent by hamlib's
        # Kenwood backend during ordinary frequency/mode polling (observed with rigctl); refusing them made
        # get_freq fail in receive-only mode although it works in normal mode. None of them keys the radio.
        if config["receive_only"] and not (d in RECEIVE_ONLY_QUERIES or re.fullmatch(rb'(?:F[AB][0-9]{11}|MD[12]);', d)):
            print("WARNING: receive-only refuses unapproved CAT command", file=sys.stderr)
            cat_write(cat, b'?;')
            return
        if d.startswith(b"KY") or (config["receive_only"] or config["rx_pcm_port"] or tx_lockout[0]) and d[:2] == b"TX":
            print("WARNING: transmit CAT command refused (receive-only or watchdog lockout)"
                  + (f". {LOCKOUT_HELP}" if tx_lockout[0] else ""), file=sys.stderr)
            cat_write(cat, b'?;')  # an explicit rejection instead of a hamlib timeout (3 retries x 500 ms)
            return
        if True and d.startswith(b'ID'):   # this is a workaround for unrealistic fast RTT expectations in hamlib for sequence RX;ID;
            cat_write(cat, b'ID020;')
            log(f"I: {d}")
            log(f"O: ID020; (emu)")
            return
        if d == b"RX;":
            # SAFETY: an un-key always goes to the trx, whatever the driver believes. A trx stuck in TX sends no RX
            # audio, so it looks exactly like a crashed one; beta 2026-11-08 then held RX; back (stuck keyed).
            log(f"I: {d}")
            stop_tx(ser, pastream, "CAT")
            # Does NOT clear tx_lockout: WSJT-X sends RX; at the end of every transmission, so clearing here made a
            # tripped watchdog last only until the app's own un-key. A trip is a breaker that needs a restart.
            return
        if (d == b'IF;' and not status[0] and not config['forward_if'] and b'IF' in reply_cache
                and b'FA' in reply_cache and b'MD' in reply_cache):
            # fix: the trx crashed (reset in the middle of sending its IF reply) when its mode/filter was changed on
            # the front panel while CAT audio was streaming and hamlib was polling (2.00x, 2026-11-07; streaming
            # alone, or polling with the buttons left alone, was fine). Hamlib polls IF, FA and MD every second; build
            # the IF reply here from the trx's last real IF, FA (frequency) and MD (mode) replies, so the trx never
            # has to send its long IF reply. Frequency and mode stay current through hamlib's own FA/MD polls.
            r = bytearray(reply_cache[b'IF'])
            fa = reply_cache[b'FA']; md = reply_cache[b'MD']
            if len(r) == 38 and len(fa) == 14 and len(md) == 4:
                r[2:13] = fa[2:13]; r[29:30] = md[2:3]; r[28:29] = b'0'   # frequency, mode, P8: 0 = receiving
                cat_write(cat, bytes(r))
                log(f"I: {d} answered by the driver from FA/MD: {bytes(r)}")
                return
        if time.monotonic() < pause_until[0] and not status[0]:
            # boot-loop breaker active: keep the line completely quiet; answer what we can from the last replies
            key = d[:-1]
            if len(d) == 3 and key in reply_cache:
                cat_write(cat, reply_cache[key]); log(f"I: {d} answered from cache (trx paused after repeated crashes)")
            elif d.startswith(b"TX"):
                print(f"{utcnow()} WARNING: not keying the (tr)uSDX: it is paused after repeated crashes")
            else:
                log(f"I: {d} not sent (trx paused after repeated crashes)")
            return
        if trx_silent() and len(d) == 3 and d[:-1] in reply_cache:
            # fix: when the trx crashed and is rebooting (seen when using its buttons/knobs while streaming), hamlib
            # kept polling and re-opening the rig, plus RX;/UA, and the trx crashed again during boot (boot loop until
            # WSJT-X gave up). While it is silent, answer polls from the last replies and keep the line quiet.
            if not trx_down_logged[0]:
                trx_down_logged[0] = True
                print(f"{utcnow()} WARNING: (tr)uSDX not responding (no RX audio) - answering CAT from cache until it is back")
            r = reply_cache[d[:-1]]
            if d[:-1] == b'IF' and len(r) >= 30: r = r[:28] + b'0' + r[29:]   # IF P8: 0 = receiving
            cat_write(cat, r)
            log(f"I: {d} answered from cache (trx not responding): {r}")
            return
        if not status[0] and time.monotonic() - unkey_ts[0] < 1.0 and len(d) == 3 and d[:-1] in reply_cache:
            # fix: right after RX the trx is busy for ~1-2 s and does not answer; hamlib's PTT check (IF;)
            # then timed out ("Communication timed out while getting PTT state"). Answer from cache instead.
            r = reply_cache[d[:-1]]
            if d[:-1] == b'IF' and len(r) >= 30: r = r[:28] + b'0' + r[29:]   # IF P8: 0 = receiving
            cat_write(cat, r)
            log(f"I: {d} answered from cache while trx settles after RX: {r}")
            return
        if status[0] and not d.startswith(b"RX"):
            # fix: per the (tr)uSDX CAT docs, a ';' interrupts the TX audio stream and audio only resumes
            # after ";US". The original code never sent US, so after hamlib's first poll during TX the
            # audio bytes were parsed as commands ("E;" flood) and the trx then ignored RX; (stuck keyed).
            if d.startswith(b"TX"):
                log(f"I: {d} ignored (already transmitting)")
                return
            key = d[:-1]
            if len(d) == 3 and key in reply_cache:
                # status query while transmitting: answer from the last reply, keep the TX stream intact
                r = reply_cache[key]
                if key == b'IF' and len(r) >= 30: r = r[:28] + b'1' + r[29:]   # IF P8: 1 = transmitting
                cat_write(cat, r)
                log(f"I: {d} answered from cache during TX: {r}")
                return
            if re.fullmatch(rb"(?:F[AB][0-9]{11}|MD[1-5]);", d):
                # fix: a band/frequency or mode change during TX (WSJT-X band change while transmitting) was sent
                # into the TX audio stream; the trx rejects it there (E;), stops TX audio, and stayed on the old band.
                # Hold it until the trx is back in RX and streaming; polls see the new value meanwhile.
                after_tx[:] = [cmd for cmd in after_tx if cmd[:2] != d[:2]]
                after_tx.append(d)  # bounded to latest FA, FB, MD; do not report as actual hardware state
                log(f"I: {d} held until after TX")
                return
            if len(d) == 3:
                # fix: hamlib re-opening the rig during TX sent KS; which broke the TX audio stream ("left TX audio
                # mode"). A query the driver can't answer gets ?; (what the trx answers to unknown queries anyway).
                cat_write(cat, b"?;")
                log(f"I: {d} answered ?; during TX (keeps the TX audio stream intact)")
                return
            cat_write(cat, b"?;")  # never interrupt keyed audio for arbitrary setters
            log(f"I: {d} refused during TX")
            return
        if d in (b"TX;", b"TX0;", b"TX1;"):
            # hamlib sends plain "TX;" (or TX1;); start_tx always uses TX0 (TX audio over CAT stream)
            log(f"I: {d}")
            start_tx(ser, pastream, "CAT" if d == b"TX0;" else f"CAT {d} -> TX0", cat_session=session,
                     session_check=cat.session_token if isinstance(cat, TcpCat) else None)
            return
        if d.startswith((b"TX", b"RX")):
            cat_write(cat, b"?;")  # unsupported PTT variants, including CW tune TX2
            return
        log(f"I: {d}")
        write_radio(ser, d)                # fwd data on CAT port to trx
        drain(ser)

def transmit_audio_via_serial(pastream, ser, cat, gen=None):
    try:
        log("transmit_audio_via_serial_cat")
        while alive(gen):
            if check_tx_watchdog(ser, pastream, cat): continue
            handle_cat(pastream, ser, cat)
            if check_tx_watchdog(ser, pastream, cat): continue
            if not alive(gen): break
            if(platform == "win32" and not config['receive_only'] and not config['no_rtsdtr'] and not config['cat_tcp']): handle_rts_dtr(ser, cat, pastream)
            # fix: streaming watchdog. The trx falls out of CAT streaming (after TX, or when a UA command is
            # ignored while it is busy). Without streaming it misses CAT commands and a TX0 does not enter TX
            # audio mode (E; flood, stuck keyed). In RX, if no RX audio arrived for 1.5 s, re-send UA.
            now = time.monotonic()
            if second_unkey_at[0] and now >= second_unkey_at[0]:
                # fix: after TX the trx stays unresponsive and silent (no RX stream) until it gets a 2nd
                # RX + UA once it has left TX; hamlib then timed out and re-opened the rig. Do it ourselves.
                second_unkey_at[0] = 0
                if not status[0] and rx_seen_ts[0] < t_unkey[0]:   # only if RX audio did not come back
                    write_radio(ser, b";RX;")
                    drain(ser)
                    time.sleep(0.1)
                    write_radio(ser, b";" + ua_cmd())
                    drain(ser)
                    unkey_ts[0] = time.monotonic()   # extends cache answers / stray-reply filter while it settles
                    reset_check_at[0] = time.monotonic() + 1.5
                    log("I: ;RX; + UA (2nd un-key sequence)")
            if reset_check_at[0] and now >= reset_check_at[0]:
                # new: still no RX audio after the 2nd RX + UA: switch streaming off and on (see start_stream_reset)
                reset_check_at[0] = 0
                if not status[0] and rx_seen_ts[0] < t_unkey[0] and not reset_seq[0]:
                    start_stream_reset("no RX audio 3 s after un-key")
            step_stream_reset(ser, now)
            if after_tx and not status[0] and rx_seen_ts[0] > t_unkey[0] and not reset_seq[0]:
                # the trx is back in RX and streaming: now apply the frequency/mode changes held during TX
                for c in after_tx: write_radio(ser, c)
                drain(ser)
                log(f"I: sent after TX: {b''.join(after_tx)}")
                after_tx.clear()
            # fix: a trx that crashed (front-panel input while streaming) reboots in ~4 s; a UA during its startup
            # crashed it again (boot loop every ~6 s, seen 2026-11-07). After the first try, only re-send UA once the
            # trx has been completely quiet for 5 s, i.e. has finished booting.
            if trx_silent(now) and not outage[0]:
                outage_times[:] = [t for t in outage_times if now - t < 60] + [now]
                if len(outage_times) >= 3 and now >= pause_until[0]:
                    # fix: 2.00x crashes when CAT commands arrive while it streams and its mode/filter is changed, and
                    # reliably in CW mode; saved in CW it crashed again on every boot. Stop all traffic so it can settle.
                    pause_until[0] = now + 60; outage_times.clear()
                    print(f"{utcnow()} WARNING: the (tr)uSDX crashed 3 times in a minute. Pausing all CAT traffic to it for 60 s.\n"
                          "    Firmware 2.00x can crash when its controls are used while CAT audio streams, and loops if left in CW.\n"
                          "    Switch the radio off and on, check it is in USB and its settings (TX Drive, CQ Interval 0); the driver retries in 60 s.")
            if now < pause_until[0]:
                ua_tries[0] = 0; ua_gap[0] = 1.0; outage[0] = True   # one fresh attempt when the pause ends
            elif trx_silent(now) and now - ua_ts[0] > ua_gap[0] and (ua_tries[0] == 0 or now - rx_any_ts[0] > 5.0):
                ua_tries[0] += 1; outage[0] = True
                ua_ts[0] = now
                write_radio(ser, ua_cmd())
                drain(ser)
                log(f"I: UA2; (streaming watchdog: no RX audio for {now - rx_seen_ts[0]:.1f} s, next try in {min(ua_gap[0] * 2, 8.0):.0f} s)")
                ua_gap[0] = min(ua_gap[0] * 2, 8.0)   # back off: a rebooting trx needs quiet time
            elif outage[0] and not trx_silent(now):
                if trx_down_logged[0]: print(f"{utcnow()} (tr)uSDX responding again")
                ua_gap[0] = 1.0; trx_down_logged[0] = False; ua_tries[0] = 0; outage[0] = False
            if pastream is not None and status[0] and pastream.get_read_available() >= audio_tx_rate // 50:    # read only a complete 20 ms block
                samples = pastream.read(audio_tx_rate // 50, exception_on_overflow = False)   # fix: 20 ms pieces, evenly spaced (was 512-sample bursts)
                samples8 = encode_tx(samples, config['tx_gain'])   # 16 -> 8 bits, --tx-gain, no ';' in the stream
                if alive(gen) and not check_tx_watchdog(ser, pastream, cat) and status[0] and not tx_broken[0]: write_radio(ser, samples8)
            else:
                # 1 ms while TX audio is (or may be) flowing; in plain RX a 5 ms poll still answers CAT far inside
                # hamlib's 500 ms timeout and cuts this thread's wake-ups from ~1000/s to ~200/s.
                time.sleep(0.001 if status[0] or tx_may_be_keyed[0] else IDLE_POLL_SECONDS)
    except Exception as e:
        log(e)
        if gen is None or gen == RUN_GEN[0]: status[2] = False   # a stale thread must not stop the next run
        if config['verbose'] and (gen is None or gen == RUN_GEN[0]): raise

IDLE_POLL_SECONDS = 0.005


class TcpCat:
    """CAT over a local TCP socket instead of a virtual serial port pair (--cat-tcp PORT).
    Hamlib (WSJT-X) connects when "Serial Port" is set to 127.0.0.1:PORT; no com0com/VSPE needed, which matters on
    Windows ARM64 (no free ARM64 virtual COM driver). Same interface as the pyserial object handle_cat() uses.
    Listens on 127.0.0.1 only; one client at a time - a new connection (e.g. Test CAT) replaces the old one."""
    def __init__(self, port):
        import socket
        self.socket = socket
        self.srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            # Windows: SO_REUSEADDR there lets another local process bind the same port and take over CAT
            # (including PTT) connections; exclusive use refuses that. Restart after a crash still works.
            self.srv.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        else:
            self.srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.srv.bind(("127.0.0.1", port))
        self.srv.listen(2)
        self.srv.settimeout(0.25)
        self.closed = threading.Event()
        self.conn, self.buf, self.cv = None, bytearray(), threading.Condition()
        self.session = 0
        self.cts = self.dsr = False          # no RTS/DTR PTT over TCP: use PTT = CAT
        self.accept_thread = threading.Thread(target=self._accept, daemon=True)
        self.accept_thread.start()
    def _accept(self):
        while not self.closed.is_set():
            try: c, a = self.srv.accept()
            except self.socket.timeout: continue
            except OSError: break
            if self.closed.is_set():
                c.close()
                break
            c.setsockopt(self.socket.IPPROTO_TCP, self.socket.TCP_NODELAY, 1)
            c.settimeout(0.25)
            with self.cv:
                old, self.conn = self.conn, c
                self.session += 1
                self.buf.clear()
                self.cv.notify_all()
            if old:
                try: old.shutdown(self.socket.SHUT_RDWR)
                except OSError: pass
                try: old.close()
                except OSError: pass
            print(f"{utcnow()} CAT client connected from {a[0]}:{a[1]}")
            threading.Thread(target=self._reader, args=(c,), daemon=True).start()
    def _reader(self, c):
        while True:
            try: d = c.recv(4096)
            except self.socket.timeout:
                with self.cv:
                    if self.conn is not c: break
                continue
            except OSError: d = b""
            if not d: break
            with self.cv:
                if self.conn is c:
                    if len(self.buf) + len(d) > 8192:
                        self.buf.clear()
                        break  # malformed/flooding CAT stream: drop this client
                    self.buf += d
                    self.cv.notify_all()
        with self.cv:
            if self.conn is c:
                self.conn = None
                self.buf.clear()
                self.cv.notify_all()
        try: c.close()
        except OSError: pass
        log("CAT client disconnected")
    def discard_pending(self):
        with self.cv:
            self.buf.clear()
            self.cv.notify_all()

    def session_token(self):
        with self.cv: return self.session if self.conn is not None else None
    def inWaiting(self):
        with self.cv: return len(self.buf) if b';' in self.buf else 0
    @property
    def in_waiting(self): return self.inWaiting()
    def read_until(self, expected=b";", size=None):
        with self.cv:
            i = self.buf.find(expected)
            if i < 0: return b''  # preserve fragments until a complete command arrives
            n = i + len(expected)
            d = bytes(self.buf[:n]); del self.buf[:n]
            return d
    def write(self, data):
        c = self.conn
        if c:
            try: c.sendall(data)
            except OSError:
                # Drop the failed session so an active CAT transmission is unkeyed by the writer.
                with self.cv:
                    if self.conn is c:
                        self.conn = None
                        self.buf.clear()
                        self.cv.notify_all()
                try: c.shutdown(self.socket.SHUT_RDWR)
                except OSError: pass
                try: c.close()
                except OSError: pass
        return len(data)
    def flush(self): pass
    def close(self): pass                 # the listening socket survives radio reconnects
    def shutdown(self):
        self.closed.set()
        with self.cv:
            c, self.conn = self.conn, None
            self.buf.clear()
            self.cv.notify_all()
        if c:
            try: c.shutdown(self.socket.SHUT_RDWR)
            except OSError: pass
            c.close()
        self.srv.close()
        self.accept_thread.join(1.0)

TCP_CAT = [None]
PTY = [None]       # (cat dev, loopback dev, fds): the CAT port pair, created once per driver start

def pty_echo(fd1, fd2):
    try:
        log("pty_echo")
        while True:   # lives as long as the driver: the CAT port pair is kept across reconnects
            c1 = fd1.read(1)
            fd2.write(c1)
            #print(f'{utcnow()} {threading.current_thread().ident} > ', c1)
    except Exception as e:
        log(e)
        status[2] = False
        if config['verbose']: raise

# https://stackoverflow.com/questions/7088672/pyaudio-working-but-spits-out-error-messages-each-time
def reset_connection_state():
    global RX_PARSER
    RX_PARSER = RxStreamParser()
    """Never carry stale radio observations or queued commands into a new connection."""
    with buf_lock:
        buf.clear()
        RX_RATE[:] = [None, None, 0]
    for slot in (unkey_ts, ua_ts, audio_streak_ts, rx_any_ts, t_unkey,
                 second_unkey_at, reset_check_at, rx_seen_ts, pause_until, ua_tries, urs):
        slot[0] = 0
    for slot in (trx_down_logged, outage, tx_broken):
        slot[0] = False
    ua_gap[0] = 1.0
    reset_seq[:] = [0, 0.0]
    TX_LEVEL[:] = [0, 0, 0]
    STATS.update(raw=0, audio=0, played=0, urs=0, ts=time.monotonic())
    after_tx.clear()
    outage_times.clear()
    reply_cache.clear()
    start_ts[0] = time.monotonic()
    # Keep the TX timestamp if emergency RX failed: recovery must account for the uncertain interval.
    if not tx_may_be_keyed[0]: tx_started_at[0] = None
    tx_cat_session[0] = None
    # tx_may_be_keyed, tx_lockout and duty history deliberately survive reconnects.


def join_worker(worker, timeout=3.0):
    if worker is None or worker.ident is None: return True
    worker.join(timeout)
    if worker.is_alive():
        print(f"WARNING: worker {worker.name} did not stop; refusing to reconnect. "
              "Check the radio is not transmitting and restart the driver.", file=sys.stderr, flush=True)
        return False
    return True


def diagnostic_snapshot(now=None):
    """Software observations, not hardware RF/SWR/temperature measurements."""
    now = time.monotonic() if now is None else now
    # Copy mutable data for a best-effort snapshot; don't alter the TX history here.
    cutoff = now - config['duty_window']
    history = tx_history.copy()
    started = tx_started_at[0]
    used = sum(max(0.0, min(end, now) - max(begin, cutoff)) for begin, end in history)
    if started is not None: used += max(0.0, now - max(started, cutoff))
    freq = reply_cache.get(b'FA', b'')
    mode = reply_cache.get(b'MD', b'')
    peak, clipped, samples = TX_LEVEL[:]
    with buf_lock:
        first, last, received = RX_RATE[:]
    observed = received / (last-first) if first is not None and last-first >= 5 and now-last < 0.5 else None
    return {
        "schema": 1, "connection_generation": RUN_GEN[0],
        "receive_only": config['receive_only'],
        "state": "TX_UNCERTAIN" if tx_may_be_keyed[0] and not status[0] else
                 "TX" if status[0] else "RX_STREAMING" if rx_seen_ts[0] and now - rx_seen_ts[0] <= silence_limit() else "NO_RX_AUDIO",
        "tx_locked": tx_lockout[0], "tx_seconds": max(0, now - started) if started is not None else 0,
        "duty_percent": min(100, 100 * used / config['duty_window']),
        "frequency_hz_cached": int(freq[2:-1]) if freq[2:-1].isdigit() else None,
        "mode_cached": mode[2:-1].decode('ascii', errors='replace') or None,
        "rx_queue_chunks": len(buf), "rx_underruns": urs[0],
        "rx_rate_configured_hz": audio_rx_rate, "rx_rate_observed_hz": round(observed, 2) if observed is not None else None,
        "rx_age_seconds": max(0, now - rx_seen_ts[0]) if rx_seen_ts[0] else None,
        "tx_peak_percent": min(100, peak / 327.68),
        "tx_clipped_percent": 100 * clipped / samples if samples else None,
        "swr": None, "voltage": None, "rf_power_w": None, "firmware": None,
    }


def run():
    if shutdown_requested[0]: return False
    reset_connection_state()
    log(f"run #{RUN_GEN[0]+1}: driver threads alive before start: {sorted(t.name for t in threading.enumerate() if t.name != 'MainThread')}")
    RUN_GEN[0] += 1             # threads of a previous run (before a reconnect) stop when they see this change
    in_stream = out_stream = pa = ser = ser2 = None
    rx_worker = tx_worker = play_worker = None
    stopping = False
    try:
        status[0] = False
        status[1] = False
        status[2] = True
        status[3] = False
        status[4] = False

        if platform == "linux" or platform == "linux2":
           virtual_audio_dev_out = ""#"TRUSDX"
           virtual_audio_dev_in  = ""#"TRUSDX"
           trusdx_serial_dev     = "USB Serial"
           loopback_serial_dev   = ""
           cat_serial_dev        = ""
           alt_cat_serial_dev    = "/tmp/trusdx"
        elif platform == "win32":
           virtual_audio_dev_out = "CABLE Output"
           virtual_audio_dev_in  = "CABLE Input"
           trusdx_serial_dev     = "CH340"
           loopback_serial_dev   = "COM9"
           cat_serial_dev        = "COM8"
        elif platform == "darwin":
           virtual_audio_dev_out = "BlackHole 2ch"
           virtual_audio_dev_in  = "BlackHole 2ch"
           trusdx_serial_dev     = "USB Serial"
           loopback_serial_dev   = ""
           cat_serial_dev        = ""

        if config['direct']:
           virtual_audio_dev_out = "" # default audio device
           virtual_audio_dev_in  = "" # default audio device
        # new: choose the devices by name on any platform. --rx-audio: where the driver PLAYS receive audio (the app
        # records it); --tx-audio: where the driver RECORDS transmit audio (the app plays into it).
        if config['rx_audio']: virtual_audio_dev_in = config['rx_audio']
        if config['tx_audio']: virtual_audio_dev_out = config['tx_audio']
        if config['verbose']:
            show_serial_devices()
            print("Serial device = ", find_serial_device(trusdx_serial_dev) )
            print("Serial loopback = ", find_serial_device(loopback_serial_dev) )
        
        tcp = config['cat_tcp'] > 0
        if platform == "win32" and not tcp:
            if find_serial_device(loopback_serial_dev):
                print(f"Conflict on COM port {loopback_serial_dev}: Go to Device Manager, select CH340 device and change in advanced settings COM port other than 8 or 9.")
                time.sleep(1)
            if find_serial_device(cat_serial_dev):
                print(f"Conflict on COM port {cat_serial_dev}: Go to Device Manager, select CH340 device and change in advanced settings COM port other than 8 or 9.")
                time.sleep(1)

        if tcp:
           if TCP_CAT[0] is None: TCP_CAT[0] = TcpCat(config['cat_tcp'])
           cat_serial_dev = f"127.0.0.1:{config['cat_tcp']}"
           print(f"CAT over TCP: set the WSJT-X Serial Port to {cat_serial_dev}")
        elif platform != "win32":  # skip for Windows as we have com0com there
           # fix: create the CAT port pair ONCE and keep it across reconnects (USB replug, radio reboot, network
           # drop). A new pair per run moved /tmp/trusdx, so rigctld/WSJT-X stayed on the old, dead port.
           if PTY[0] is None:
              _master1, slave1 = os.openpty()  # make a tty <-> tty device where one end is opened as serial device, other end by CAT app
              _master2, slave2 = os.openpty()
              master1 = os.fdopen(_master1, 'rb+', 0)
              master2 = os.fdopen(_master2, 'rb+', 0)
              threading.Thread(target=pty_echo, args=(master1,master2), daemon=True).start()
              threading.Thread(target=pty_echo, args=(master2,master1), daemon=True).start()
              PTY[0] = (os.ttyname(slave1), os.ttyname(slave2), slave1, slave2)
              if platform in ("darwin", "linux", "linux2"):  # stable CAT port name: the /dev/ttysNNN (/dev/pts/N) number differs every start
                 alt_cat_serial_dev = "/tmp/trusdx"
                 if os.path.lexists(alt_cat_serial_dev): os.remove(alt_cat_serial_dev)
                 os.symlink(PTY[0][0], alt_cat_serial_dev)
                 print(f"Stable CAT port: {alt_cat_serial_dev} -> {PTY[0][0]}  (use {alt_cat_serial_dev} in WSJT-X)")
           cat_serial_dev, loopback_serial_dev = PTY[0][0], PTY[0][1]
        try:
            # fix: write_timeout=0 means non-blocking writes that silently DROP bytes when the buffer is full
            ser2 = TCP_CAT[0] if tcp else serial.Serial(loopback_serial_dev, 115200, timeout=0.2, write_timeout=2)
        except Exception as e:
            if platform == "win32":
                print(f"VSPE virtual com port {loopback_serial_dev} not available ({e}): reinstall or enable VSPE (COM8/COM9 pair)")
            else:
                print(f"virtual CAT port {loopback_serial_dev} could not be opened ({e})")
            raise
        
        try:
           if config['rx_pcm_port']:
               if not config['receive_only'] or config['serial_url'] or not config['cat_tcp']:
                   raise ValueError("headless PCM requires local USB, --receive-only and --cat-tcp")
               out_stream = LocalPCMSink(config['rx_pcm_port'])
               virtual_audio_dev_in, virtual_audio_dev_out = "localhost PCM8", "disabled"
           else:
               if pyaudio is None: raise RuntimeError("PyAudio required for conventional audio mode")
               pa = pyaudio.PyAudio()
               if config['verbose']: show_audio_devices(pa)
               tx_index = find_audio_device(pa, virtual_audio_dev_out, 'input')
               rx_index = find_audio_device(pa, virtual_audio_dev_in, 'output')
               in_stream = pa.open(frames_per_buffer=config['block_size'], format=pyaudio.paInt16, channels=1, rate=audio_tx_rate, input=True, input_device_index=tx_index)
               out_stream = pa.open(frames_per_buffer=0, format=pyaudio.paInt8, channels=1, rate=audio_rx_rate, output=True, output_device_index=rx_index)
        except Exception as e:
            print(f"Audio device could not be opened ({e})")
            if platform == "win32": print("  VB-Audio CABLE not found: reinstall or enable it")
            elif platform == "darwin": print("  install BlackHole 2ch (brew install --cask blackhole-2ch) and restart the Mac")
            else:
                print("  run in terminal: pactl load-module module-null-sink sink_name=TRUSDX sink_properties=device.description=\"TRUSDX\" && pavucontrol  (hint: sudo modprobe snd-aloop)")
            raise
 
        if shutdown_requested[0]: raise KeyboardInterrupt
        try:
            # fix: was write_timeout=0 (non-blocking): during TX the link is full of audio, so pieces of the
            # audio, ';', 'US' and even 'RX;' were silently dropped -> E; floods and a trx stuck in TX.
            if config['serial_url']:
                # new: radio on another computer (linux/trusdx-netbridge.py), e.g. socket://pi.local:4532. Stop bits
                # and RTS are set by the bridge, which also un-keys the radio if this laptop drops off the network.
                ser = serial.serial_for_url(config['serial_url'], do_not_open = True, baudrate = 115200, timeout=0.2, write_timeout=2)
                ser.open()
                try: ser._socket.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)   # 20 ms audio pieces, no Nagle delay
                except Exception: pass
                print(f"Radio over the network: {config['serial_url']}")
            else:
                ser = serial.Serial(None, 115200, timeout=0.2, write_timeout=2,
                                    stopbits = serial.STOPBITS_TWO if config['stop_bits'] == 2 else serial.STOPBITS_ONE)
                ser.port = select_radio_port(trusdx_serial_dev, config['serial_port'])
                # DL2MAN CAT spec: DTR high, RTS low in RX. Never deliberately assert radio RTS at open.
                ser.dtr = True; ser.rts = False
                ser.open()
        except Exception as e:
            if config['serial_url']:
                print(f"Network radio {config['serial_url']} not reachable ({e}) - is the bridge running on the Pi?")
                time.sleep(3)
                raise
            dev = find_serial_device(trusdx_serial_dev)
            print(f"truSDX device not found ({e})" if not dev else f"truSDX on {dev} could not be opened ({e}) - is another program using it?")
            time.sleep(2)   # retry every few seconds instead of flooding the window
            raise
            
        #ser.dtr = True
        #ser.rts = False
        time.sleep(3) # wait for device to start after opening serial port
        if tx_may_be_keyed[0] and not emergency_unkey(ser):
            raise RuntimeError("Cannot recover possible TX state on reconnect")
        if shutdown_requested[0]: raise KeyboardInterrupt
        # Commands queued while the radio was disconnected must not be replayed on startup.
        if tcp: ser2.discard_pending()
        else: ser2.reset_input_buffer()
        write_radio(ser, b";MD2;UA2;" if not config['unmute'] else b";MD2;UA1;") # enable audio streaming, mute trusdx
        #status[1] = True

        gen = RUN_GEN[0]
        rx_worker = threading.Thread(target=receive_serial_audio, args=(ser,ser2,out_stream,gen), daemon=True, name=f"rx-{gen}")
        play_worker = threading.Thread(target=play_receive_audio, args=(out_stream,gen), daemon=True, name=f"play-{gen}")
        tx_worker = threading.Thread(target=transmit_audio_via_serial, args=(in_stream,ser,ser2,gen), daemon=True, name=f"tx-{gen}")
        for worker in (rx_worker, play_worker, tx_worker): worker.start()

        print(f"(tr)uSDX driver OK! Available devices = [{virtual_audio_dev_in}, {virtual_audio_dev_out}, {cat_serial_dev}]" )
        #ts = time.monotonic()
        while status[2] and not shutdown_requested[0]:    # wait and idle
            if config['json_status']:
                print('TRUSDX_STATUS ' + json.dumps(diagnostic_snapshot(), allow_nan=False), flush=True)
            # display some stats every 1 seconds
            #log(f"{int(time.monotonic()-ts)} buf: {len(buf)}")
            time.sleep(1)
    except Exception as e:
        print(f"Driver connection failed: {e}", file=sys.stderr, flush=True)
    except KeyboardInterrupt:
        print("Stopping")
        stopping = True
    status[2] = False
    # Do not interleave emergency RX with a still-running serial writer.
    if not join_worker(tx_worker): return False
    emergency_unkey(ser)
    if not join_worker(rx_worker) or not join_worker(play_worker): return False
    log("Closing")
    # A failure to close the CAT port must not prevent closing the physical radio.
    for port in (ser2, ser):
        try:
            if port is not None:
                port.close()
        except Exception as e:
            log(e)
    # fix: close this run's audio streams (they were left open, so after a reconnect old and new streams
    # both fed BlackHole)
    RUN_GEN[0] += 1   # make sure every thread of this run stops before the next run starts
    for st in (in_stream, out_stream):
        try:
            if st: st.stop_stream(); st.close()
        except Exception as e:
            log(e)
    try:
        if pa: pa.terminate()
        log("Closed")
    except Exception as e:
        log(e)
        pass
    if not stopping and not shutdown_requested[0]: time.sleep(1)
    return not stopping and not shutdown_requested[0]

def _force_reconnect(signum, frame):
    """Test hook (macOS/Linux): kill -USR1 <pid> ends the current run exactly like a USB disconnect does."""
    print(f"{utcnow()} SIGUSR1: forcing a reconnect (test)")
    status[2] = False

def request_shutdown(signum=None, frame=None):
    shutdown_requested[0] = True
    status[2] = False


def main():
    import signal
    signal.signal(signal.SIGINT, request_shutdown)
    signal.signal(signal.SIGTERM, request_shutdown)
    if hasattr(signal, 'SIGUSR1'):
        signal.signal(signal.SIGUSR1, _force_reconnect)
    try:
        while not shutdown_requested[0] and run():
            pass
    finally:
        if TCP_CAT[0] is not None: TCP_CAT[0].shutdown()

def build_parser():
    """Command-line options (also used by tests/, which call build_parser().parse_args([]) for the defaults)."""
    parser = argparse.ArgumentParser(description=f"{DRIVER_NAME} (audio + CAT over USB, based on trusdx-audio)", formatter_class=argparse.ArgumentDefaultsHelpFormatter)
    parser.add_argument("-v", "--verbose", action="store_true", default=False, help="increase verbosity")
    parser.add_argument("--max-duty-percent", type=percent, default=100.0, help="optional rolling TX duty budget; 100 disables this extra guard")
    parser.add_argument("--duty-window", type=positive_float, default=600.0, help="rolling duty measurement window in seconds")
    parser.add_argument("--min-rx-seconds", type=nonnegative_float, default=0.0, help="optional minimum cooldown after TX")
    parser.add_argument("--max-clip-percent", type=percent, default=100.0, help="optional TX clipping trip after one second of samples; 100 disables")
    parser.add_argument("--rx-pcm-port", type=int, default=0, help="experimental local PCM8 RX sink; requires --receive-only, local USB and --cat-tcp")
    parser.add_argument("--strict-rx-framing", action="store_true", help="require explicit US markers; diagnostic option for firmware testing")
    parser.add_argument("--json-status", action="store_true", help="emit local JSON diagnostic snapshots on stdout each second")
    parser.add_argument("--max-tx-seconds", type=positive_float, default=150.0, metavar="SECONDS", help="software TX duration limit (allows normal ~111 s WSPR; not a hardware interlock)")
    parser.add_argument("--receive-only", action="store_true", help="refuse driver-initiated TX and TX/KY CAT commands (not a hardware transmit interlock)")
    parser.add_argument("--unmute", action="store_true", default=False, help="Enable (tr)usdx audio")
    parser.add_argument("--rx-audio", default="", metavar="NAME", help="audio device the driver plays receive audio to (name or part of it); default: BlackHole 2ch / CABLE Input / Linux default")
    parser.add_argument("--tx-audio", default="", metavar="NAME", help="audio device the driver records transmit audio from (name or part of it); default: BlackHole 2ch / CABLE Output / Linux default")
    parser.add_argument("--direct", action="store_true", default=False, help="Use system audio devices (no loopback)")
    parser.add_argument("--no-rtsdtr", action="store_true", default=False, help="Disable RTS/DTR-triggered PTT")
    parser.add_argument("--cat-tcp", type=int, default=0, metavar="PORT", help="CAT over TCP on 127.0.0.1:PORT instead of a virtual serial port (WSJT-X Serial Port: 127.0.0.1:PORT, PTT: CAT). Needed on Windows ARM64; 0 = off")
    #parser.add_argument("-B", "--block-size", type=int, default=512 if platform == "win32" else 32, help="RX Block size")
    parser.add_argument("-B", "--block-size", type=int, default=512, help="RX Block size")
    parser.add_argument("-T", "--tx-block-size", type=int, default=48, help="TX Block size")
    parser.add_argument("--rx-rate", type=int, choices=range(7000,9001), metavar="HZ", default=7812, help="nominal RX sample rate; default 7812 (nG guide: 7812.5; bench on 2.x: 7812.3; the old 7825 figure disagrees with both)")
    parser.add_argument("--firmware", choices=["2.00x", "ng"], default="2.00x", help="radio firmware family: 2.00x (legacy, on-air tested) or ng (DL2MAN nG: TX audio at 4808 S/s, 8N1, lead-in/tail silence; untested on air). Sets the --tx-rate and --stop-bits defaults")
    parser.add_argument("--tx-rate", type=int, default=None, help="TX audio sample rate sent to the trx (default: 10473 on 2.00x = what 2 stop bits carry, 11520 overflows it; 4808 on nG, which discards anything faster)")
    parser.add_argument("--stop-bits", type=int, choices=[1, 2], default=None, help="serial stop bits to the trx (default: 2 on 2.00x for even byte pacing; 1 on nG, whose guide specifies 8N1)")
    parser.add_argument("--rts-low", action="store_true", default=False, help="compatibility option; radio RTS is now always initialized low")
    parser.add_argument("--serial-port", default="", metavar="DEVICE", help="explicit local radio serial device; use when multiple USB serial devices are present")
    parser.add_argument("--serial-url", default="", metavar="URL", help="radio on another computer running linux/trusdx-netbridge.py, e.g. socket://pi.local:4532 (stop bits/RTS are set on the bridge)")
    parser.add_argument("--net-buffer", type=int, default=200, metavar="MS", help="with --serial-url: TX audio cushion against network delays (adds this much TX delay)")
    parser.add_argument("--forward-if", action="store_true", default=False, help="send IF; polls to the trx instead of answering them from its FA/MD replies")
    parser.add_argument("--rawlog", default=os.environ.get('TRUSDX_RAWLOG', ''), help="debug: file to record raw data from the trx")
    parser.add_argument("--tx-gain", type=positive_float, default=1.0, metavar="X", help="scale TX audio before it goes to the trx (2 = +6 dB; louder audio clips at full scale)")
    parser.add_argument("--reset-after-tx", action="store_true", default=False, help="after every TX switch the trx's audio streaming off and on (;UA0; ;UA2; ;RX;); try this if RX audio stays broken after a transmission")
    return parser

def nonnegative_float(s):
    v = float(s)
    if not math.isfinite(v) or v < 0:
        raise argparse.ArgumentTypeError("must be finite and nonnegative")
    return v


def percent(s):
    v = positive_float(s)
    if v > 100: raise argparse.ArgumentTypeError("must be at most 100")
    return v


def positive_float(s):
    v = float(s)
    if not math.isfinite(v) or not v > 0: raise argparse.ArgumentTypeError(f"must be greater than 0, not {s}")
    return v

def max_tx_rate(stop_bits):
    """Bytes per second an 8-bit serial frame (1 start, 8 data, stop bits) carries at 115200 baud, rounded to the
    nearest integer. 2 stop bits: 115200/11 = 10472.7 -> 10473, the upstream default measured on air; flooring this
    (10472) rejected the default and stopped the driver from starting at all."""
    return round(115200 / (9 + stop_bits))


def resolve_profile(cfg):
    """Fill firmware-dependent defaults the user did not set. cfg: dict (config) or argparse namespace."""
    d = cfg if isinstance(cfg, dict) else vars(cfg)
    ng = d.get('firmware') == 'ng'
    if d.get('tx_rate') is None: d['tx_rate'] = NG_TX_RATE if ng else 10473
    if d.get('stop_bits') is None: d['stop_bits'] = 1 if ng else 2
    return cfg


def validate_args(parser, args):
    """Command-line checks that need more than one option. Calls parser.error (SystemExit) on invalid input."""
    resolve_profile(args)
    if not (50 <= args.tx_rate <= max_tx_rate(args.stop_bits) and 1 <= args.block_size <= 8192 and 1 <= args.tx_block_size <= 512 and 0 <= args.net_buffer <= 1000 and 0 <= args.cat_tcp <= 65535):
        parser.error('invalid audio block/rate, CAT port or network buffer; TX rate must fit serial line capacity')
    if args.rx_pcm_port and (not 1 <= args.rx_pcm_port <= 65535 or not args.receive_only or args.serial_url or not args.cat_tcp):
        parser.error('--rx-pcm-port requires valid port, --receive-only, local USB and --cat-tcp')
    if args.firmware == 'ng' and args.tx_rate > NG_TX_RATE and not args.receive_only:
        parser.error(f'--firmware ng plays at most {NG_TX_RATE} S/s and discards anything faster ("pitch too high, no decode")')
    return args


if __name__ == '__main__':
    parser = build_parser()
    args = validate_args(parser, parser.parse_args())
    config = vars(args)
    audio_tx_rate = config['tx_rate']
    audio_rx_rate = config['rx_rate']
    if config['rawlog']: RAWLOG[0] = open(config['rawlog'], 'w')
    print(f"{DRIVER_NAME} {DRIVER_VERSION} - TX audio {audio_tx_rate} S/s, {config['stop_bits']} stop bits  (based on trusdx-audio by SQ3SWF / PE1NNZ)")
    if config['tx_gain'] != 1.0: print(f"TX gain {config['tx_gain']:g}x")
    if config['reset_after_tx']: print("Streaming reset after every TX (--reset-after-tx)")
    if platform == "win32":
        try: __import__("ctypes").windll.kernel32.SetConsoleTitleW(f"{DRIVER_NAME} {DRIVER_VERSION}")
        except Exception: pass
    elif sys.stdout.isatty():
        print(f"\033]0;{DRIVER_NAME}\007", end="", flush=True)   # terminal window/tab title
    print(f"Software TX duration limit: {config['max_tx_seconds']:g} s")
    if is_ng():
        print("Firmware profile nG: TX audio 4808 S/s (keep WSJT-X TX audio below ~2300 Hz), 8N1. Not yet tested on air.")
        if config['serial_url'] and not config['receive_only']:
            print("WARNING: nG over the network bridge is untested; the --net-buffer TX cushion may exceed nG's transmit buffer.")
    if config['receive_only']:
        print('Receive-only mode: driver PTT disabled; this is not a hardware interlock.')
    if config['verbose']: print(config)

    #try:
    main()
    #except Exception as e:
    #    print(f"Error: {e}")
    #    time.sleep(3)
