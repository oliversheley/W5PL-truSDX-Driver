"""Tests for trusdx-txrx.py with a simulated (tr)uSDX. No radio, sound card or virtual cable needed.

Run from the repository folder:   python3 -m unittest discover -s tests -v
Needs pyserial (pip install pyserial). pyaudio is replaced by a stub if it isn't installed.

FakeRadio behaves like firmware 2.00x on the CAT link as measured with the real radio:
  - UA1;/UA2; starts the RX audio stream ("US" + 8-bit samples, ~7812 B/s); UA0; stops it
  - TX0; keys it (no RX audio while transmitting); RX; un-keys it
  - after TX it does not stream again until it gets UA after RX; (the driver sends ;RX; ;UA2;)
  - FA;/MD;/IF; queries are answered inside the stream: ...audio;FA00014074000;audio...
  - fault mode needs_ua0: after a TX it ignores UA1/UA2 until UA0; has been sent (the failure the streaming reset
    is for; reported once on 2.00x as "RX audio broken after one TX until the radio is rebooted")
"""
import importlib.util, os, re, sys, threading, time, types, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
DRIVER = os.path.join(HERE, "..", "trusdx-txrx.py")

if "pyaudio" not in sys.modules:
    try: import pyaudio  # noqa: F401
    except Exception: sys.modules["pyaudio"] = types.SimpleNamespace(paInt16=8, paInt8=16, PyAudio=None)


def load_driver(**options):
    """A fresh copy of the driver module (clean global state), configured like the command line would."""
    spec = importlib.util.spec_from_file_location("trusdx_driver_under_test", DRIVER)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    m.config = vars(m.build_parser().parse_args([]))
    m.config.update(options)
    m.resolve_profile(m.config)
    m.audio_tx_rate = m.config["tx_rate"]
    m.start_ts[0] = time.monotonic() - 10        # skip the start-up grace period
    return m


# TS-480 IF answer, 38 bytes: IF, P1 frequency (11), P2 (5 spaces), P3 RIT/XIT offset (5), P4 RIT, P5 XIT, P6, P7 memory
# channel (2), P8 TX/RX at index 28, P9 mode at index 29, P10 VFO, P11 scan, P12 split, P13 tone, P14 tone number (2),
# P15, ';'. The earlier fixture was 37 bytes: hamlib rejects that ("expected = 37, got 36") and the driver's IF
# synthesis (which requires 38) never ran in any test.
IF_REPLY = b"IF" + b"00014074000" + b" " * 5 + b"+0000" + b"000" + b"00" + b"0" + b"2" + b"0000" + b"00" + b"0;"
assert len(IF_REPLY) == 38 and IF_REPLY[28:30] == b"02"


class FakeRadio:
    """Serial-port stand-in for the radio (pyserial interface used by the driver)."""
    def __init__(self, needs_ua0=False, streaming=False):
        self.lock = threading.Lock()
        self.out = bytearray()              # radio -> driver
        self.log = []                       # (time, bytes) of everything the driver wrote
        self.pending = b""                  # driver bytes not yet parsed
        self.tx = False
        self.streaming = streaming
        self.need_ua_after_tx = False       # after TX: no stream until UA (and with needs_ua0: until UA0 first)
        self.needs_ua0 = needs_ua0
        self.ua0_seen = False
        self.started = False                # "US" sent since streaming (re)started
        self.alive = True
        threading.Thread(target=self._stream, daemon=True).start()

    # pyserial interface
    def write(self, data):
        with self.lock:
            self.log.append((time.perf_counter(), bytes(data)))
            self.pending += bytes(data)
            self._parse()
        return len(data)
    def flush(self): pass
    @property
    def in_waiting(self):
        with self.lock: return len(self.out)
    def read(self, n=1):
        with self.lock:
            d = bytes(self.out[:n]); del self.out[:n]; return d
    def close(self): self.alive = False

    # radio behaviour
    def _parse(self):
        # commands end in ';'; TX audio never contains ';' (the driver replaces it), so splitting on ';' is safe
        *cmds, self.pending = self.pending.split(b";")
        for c in cmds:
            m = re.search(rb"(UA[012]|TX0|RX|FA|MD|IF)(\d*)$", c)
            if not m: continue
            cmd, arg = m.group(1), m.group(2)
            if cmd == b"TX0": self.tx = True; self.streaming = False
            elif cmd == b"RX":
                if self.tx: self.need_ua_after_tx = True; self.ua0_seen = False
                self.tx = False
            elif cmd == b"UA0": self.streaming = False; self.ua0_seen = True
            elif cmd in (b"UA1", b"UA2") and not self.tx:
                if self.need_ua_after_tx and self.needs_ua0 and not self.ua0_seen: continue   # fault: ignored
                self.need_ua_after_tx = False
                if not self.streaming: self.streaming = True; self.started = False
            elif cmd in (b"FA", b"MD", b"IF") and not arg and self.streaming:
                reply = {b"FA": b"FA00014074000;", b"MD": b"MD2;", b"IF": IF_REPLY}[cmd]
                self.out += b";" + reply

    def _stream(self):
        while self.alive:
            time.sleep(0.01)
            with self.lock:
                if self.streaming and not self.tx:
                    if not self.started: self.out += b"US"; self.started = True
                    self.out += bytes([0x80]) * 78        # 10 ms of RX audio at 7812 S/s

    def written(self):
        with self.lock: return b"".join(d for _, d in self.log)
    def times_of(self, needle):
        with self.lock: return [t for t, d in self.log if needle in d]


class FakeCat:
    """The app's end of the CAT port (what WSJT-X/hamlib would write and read)."""
    def __init__(self):
        self.inbuf, self.outbuf, self.lock = bytearray(), bytearray(), threading.Lock()
        self.cts = self.dsr = False
    def send(self, cmd):                    # the app writes a command
        with self.lock: self.inbuf += cmd
    def inWaiting(self):
        with self.lock: return len(self.inbuf)
    def read_until(self, expected=b";"):
        with self.lock:
            i = self.inbuf.find(expected)
            n = i + 1 if i >= 0 else len(self.inbuf)
            d = bytes(self.inbuf[:n]); del self.inbuf[:n]; return d
    def write(self, d):
        with self.lock: self.outbuf += d
    def flush(self): pass
    def replies(self):
        with self.lock: return bytes(self.outbuf)


class FakeAudioIn:
    """TX audio from the app: 20 ms pieces of 16-bit samples, paced like a real input stream."""
    def __init__(self, value=0): self.value = value
    def get_read_available(self): return 10473 // 50
    def read(self, n, exception_on_overflow=False):
        time.sleep(n / 10473)
        return int(self.value).to_bytes(2, "little", signed=True) * n
    def stop_stream(self): pass
    def start_stream(self): pass


class Station:
    """Driver threads running against FakeRadio and FakeCat, like run() starts them."""
    def __init__(self, m, radio):
        self.m, self.radio, self.cat = m, radio, FakeCat()
        m.status[2] = True
        m.RUN_GEN[0] += 1
        gen = m.RUN_GEN[0]
        threading.Thread(target=m.receive_serial_audio, args=(radio, self.cat, None, gen), daemon=True).start()
        threading.Thread(target=m.transmit_audio_via_serial, args=(FakeAudioIn(), radio, self.cat, gen), daemon=True).start()
    def wait(self, cond, timeout):
        t0 = time.monotonic()
        while time.monotonic() - t0 < timeout:
            if cond(): return True
            time.sleep(0.02)
        return cond()
    def stop(self):
        self.m.status[2] = False; self.m.RUN_GEN[0] += 1; self.radio.close(); time.sleep(0.05)
    def streaming_back(self):
        return self.m.rx_seen_ts[0] > self.m.t_unkey[0] > 0


class EncodeTx(unittest.TestCase):
    def setUp(self): self.m = load_driver()

    def samples(self, *values):
        return b"".join(int(v).to_bytes(2, "little", signed=True) for v in values)

    def test_full_scale_and_silence(self):
        self.assertEqual(list(self.m.encode_tx(self.samples(0, 32767, -32768))), [128, 255, 0])

    def test_never_a_semicolon(self):
        out = self.m.encode_tx(self.samples(*range(-32768, 32768, 7)))
        self.assertNotIn(b";", out)

    def test_gain_scales_and_clips(self):
        self.assertEqual(list(self.m.encode_tx(self.samples(256 * 10), 2.0)), [128 + 20])
        self.assertEqual(list(self.m.encode_tx(self.samples(30000, -30000), 2.0)), [255, 0])

    def test_level_report_counts_clipping(self):
        self.m.encode_tx(self.samples(16384, -8192), 1.0)
        self.assertIn("peak 50%", self.m.tx_level_report())
        self.m.encode_tx(self.samples(20000, 1000), 2.0)
        r = self.m.tx_level_report()
        self.assertIn("1 of 2 samples clipped", r)
        self.assertIn("before clipping 122%", r)
        self.assertEqual(self.m.tx_level_report(), "")          # reset after each report

    def test_gain_option_rejects_zero(self):
        import contextlib, io
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            self.m.build_parser().parse_args(["--tx-gain", "0"])


class NetworkUrl(unittest.TestCase):
    def test_socket_handler_imported_by_the_driver(self):
        """Compiled builds only contain modules the driver imports; pyserial loads socket:// by name at run time."""
        src = open(DRIVER).read()
        self.assertIn("\nimport serial.urlhandler.protocol_socket", src)
        load_driver()
        self.assertIn("serial.urlhandler.protocol_socket", sys.modules)


class UnkeyTiming(unittest.TestCase):
    def test_usb_unkey_sequence(self):
        """Measured sequence for 2.00x over USB: audio, 200 ms quiet, ;RX;, 100 ms, ;UA2;"""
        m = load_driver(); radio = FakeRadio(streaming=True)
        m.rx_seen_ts[0] = time.monotonic()                      # streaming, so TX is allowed
        m.start_tx(radio, None, "test")
        self.assertTrue(radio.tx)
        t_audio = time.perf_counter(); radio.write(b"\x80" * 100)
        m.stop_tx(radio, None, "test")
        t_rx, t_ua = radio.times_of(b";RX;")[0], radio.times_of(b";UA2;")[0]
        self.assertGreaterEqual(t_rx - t_audio, 0.19)
        self.assertGreaterEqual(t_ua - t_rx, 0.09)
        self.assertFalse(radio.tx)
        self.assertNotIn(b"UA0;", radio.written())        # no streaming reset unless asked for or needed
        radio.close()

    def test_network_unkey_leaves_timing_to_the_bridge(self):
        m = load_driver(serial_url="socket://example:4532"); radio = FakeRadio(streaming=True)
        m.rx_seen_ts[0] = time.monotonic()
        m.start_tx(radio, None, "test")
        t0 = time.monotonic(); m.stop_tx(radio, None, "test")
        self.assertLess(time.monotonic() - t0, 0.1)            # xara/hamlib must not wait (xara: 1 s PTT limit)
        radio.close()

    def test_tx_refused_when_radio_not_streaming(self):
        m = load_driver(); radio = FakeRadio(streaming=False)
        radio.needs_ua0 = True; radio.need_ua_after_tx = True   # ignores UA: never streams
        m.start_tx(radio, None, "test")
        self.assertNotIn(b"TX0;", radio.written())
        self.assertFalse(m.status[0])
        radio.close()


class TransmitFailureSafety(unittest.TestCase):
    """Faults that can leave the hardware keyed while software believes it is in RX."""
    def setUp(self):
        self.m = load_driver()
        self.radio = FakeRadio(streaming=True)
        self.addCleanup(self.radio.close)
        self.m.rx_seen_ts[0] = time.monotonic()

    def test_failure_after_tx0_still_attempts_emergency_rx(self):
        original = self.radio.write
        def fail_us(data):
            if data == b"US":
                raise OSError("simulated write failure")
            return original(data)
        self.radio.write = fail_us
        with self.assertRaises(OSError):
            self.m.start_tx(self.radio, None, "test")
        self.assertTrue(self.radio.tx)
        self.assertFalse(self.m.status[0])
        self.assertTrue(self.m.tx_may_be_keyed[0])
        self.assertTrue(self.m.emergency_unkey(self.radio))
        self.assertFalse(self.radio.tx)
        self.assertFalse(self.m.tx_may_be_keyed[0])

    def test_failed_normal_rx_is_retried_on_teardown(self):
        self.m.start_tx(self.radio, None, "test")
        original = self.radio.write
        def fail_rx(data):
            if data == b";RX;":
                raise OSError("simulated write failure")
            return original(data)
        self.radio.write = fail_rx
        with self.assertRaises(OSError):
            self.m.stop_tx(self.radio, None, "test")
        self.assertFalse(self.m.status[0])
        self.assertTrue(self.m.tx_may_be_keyed[0])
        self.radio.write = original
        self.assertTrue(self.m.emergency_unkey(self.radio))
        self.assertFalse(self.radio.tx)

    def test_failed_emergency_rx_keeps_latch_and_warns(self):
        import contextlib, io
        self.m.start_tx(self.radio, None, "test")
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertFalse(self.m.emergency_unkey(None))
        self.assertIn("may still be transmitting", err.getvalue())
        self.assertTrue(self.m.tx_may_be_keyed[0])
        self.assertTrue(self.m.emergency_unkey(self.radio))
        self.assertFalse(self.radio.tx)

    def test_failed_flush_after_key_keeps_latch_for_recovery(self):
        original_flush = self.radio.flush
        def fail_flush():
            raise OSError("simulated flush failure")
        self.radio.flush = fail_flush
        with self.assertRaises(OSError):
            self.m.start_tx(self.radio, None, "test")
        self.assertTrue(self.radio.tx)
        self.assertTrue(self.m.tx_may_be_keyed[0])
        self.assertFalse(self.m.emergency_unkey(self.radio))
        self.assertTrue(self.m.tx_may_be_keyed[0])
        self.radio.flush = original_flush
        self.assertTrue(self.m.emergency_unkey(self.radio))
        self.assertFalse(self.radio.tx)

    def test_short_key_write_preserves_uncertain_state(self):
        original = self.radio.write
        def short_key(data):
            if data == b"TX0;":
                original(data)  # conservative simulation: hardware saw TX despite short return
                return len(data) - 1
            return original(data)
        self.radio.write = short_key
        with self.assertRaises(self.m.serial.SerialTimeoutException):
            self.m.start_tx(self.radio, None, "test")
        self.assertTrue(self.radio.tx)
        self.assertTrue(self.m.tx_may_be_keyed[0])
        self.assertTrue(self.m.emergency_unkey(self.radio))
        self.assertFalse(self.radio.tx)

    def test_short_rx_write_does_not_clear_uncertain_state(self):
        self.m.start_tx(self.radio, None, "test")
        original = self.radio.write
        self.radio.write = lambda data: 0 if data == b";RX;" else original(data)
        self.assertFalse(self.m.emergency_unkey(self.radio))
        self.assertTrue(self.m.tx_may_be_keyed[0])
        self.radio.write = original
        self.assertTrue(self.m.emergency_unkey(self.radio))
        self.assertFalse(self.radio.tx)

    def test_idle_cleanup_does_not_send_rx(self):
        self.assertTrue(self.m.emergency_unkey(self.radio))
        self.assertNotIn(b";RX;", self.radio.written())

    def test_normal_rx_clears_latch(self):
        self.m.start_tx(self.radio, None, "test")
        self.assertTrue(self.m.tx_may_be_keyed[0])
        self.m.stop_tx(self.radio, None, "test")
        self.assertFalse(self.m.tx_may_be_keyed[0])
        self.assertFalse(self.radio.tx)


class ReliabilityRegression(unittest.TestCase):
    def test_receive_only_blocks_cat_and_direct_ptt(self):
        m = load_driver(receive_only=True)
        radio = FakeRadio(streaming=True)
        self.addCleanup(radio.close)
        m.rx_seen_ts[0] = time.monotonic()
        cat = FakeCat()
        for cmd in (b"TX;", b"TX0;", b"KY TEST;"):
            cat.send(cmd)
            m.handle_cat(None, radio, cat)
        m.start_tx(radio, None, "test")
        self.assertFalse(radio.tx)
        self.assertNotIn(b"TX0;", radio.written())
        self.assertNotIn(b"KY", radio.written())

    def test_reset_connection_discards_stale_state_but_preserves_ptt_latch(self):
        m = load_driver()
        m.rx_seen_ts[0] = time.monotonic()
        m.reply_cache[b"FA"] = b"FA00014074000;"
        m.after_tx.append(b"MD2;")
        m.buf.append(b"stale")
        m.tx_may_be_keyed[0] = True
        m.reset_connection_state()
        self.assertEqual(m.rx_seen_ts[0], 0)
        self.assertFalse(m.reply_cache)
        self.assertFalse(m.after_tx)
        self.assertFalse(m.buf)
        self.assertTrue(m.tx_may_be_keyed[0])

    def test_rx_queue_is_bounded(self):
        m = load_driver()
        for i in range(1000):
            m.queue_rx_audio(bytes([i % 256]))
        self.assertLessEqual(len(m.buf), 80)
        self.assertEqual(m.buf[-1], bytes([999 % 256]))

    def test_audio_device_selection_requires_direction_and_unique_match(self):
        m = load_driver()
        devices = [
            dict(name="BlackHole 2ch", maxInputChannels=0, maxOutputChannels=2),
            dict(name="BlackHole 2ch", maxInputChannels=2, maxOutputChannels=0),
            dict(name="BlackHole 16ch", maxInputChannels=16, maxOutputChannels=16),
        ]
        pa = types.SimpleNamespace(get_device_count=lambda: len(devices),
                                   get_device_info_by_index=lambda i: devices[i])
        self.assertEqual(m.find_audio_device(pa, "BlackHole 2ch", "input"), 1)
        self.assertEqual(m.find_audio_device(pa, "BlackHole 2ch", "output"), 0)
        self.assertIsNone(m.find_audio_device(pa, "", "input"))
        for name in ("missing", "BlackHole"):
            with self.assertRaises(ValueError):
                m.find_audio_device(pa, name, "input")

    def test_radio_selection_refuses_ambiguous_usb_adapters(self):
        from unittest.mock import patch
        m = load_driver()
        ports = [types.SimpleNamespace(device="/dev/radio1", description="USB Serial", vid=0x1A86),
                 types.SimpleNamespace(device="/dev/radio2", description="Other", vid=0x1A86)]
        with patch.object(m.serial.tools.list_ports, "comports", return_value=ports):
            with self.assertRaises(ValueError):
                m.select_radio_port("USB Serial")
            self.assertEqual(m.select_radio_port("USB Serial", "/dev/radio2"), "/dev/radio2")
        with patch.object(m.serial.tools.list_ports, "comports", return_value=ports[:1]):
            self.assertEqual(m.select_radio_port("USB Serial"), "/dev/radio1")

    def test_reject_nonfinite_gain(self):
        import contextlib, io
        m = load_driver()
        for value in ("nan", "inf"):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                m.build_parser().parse_args(["--tx-gain", value])

    def test_shutdown_refuses_live_worker(self):
        m = load_driver()
        event = threading.Event()
        worker = threading.Thread(target=event.wait, daemon=True)
        worker.start()
        try:
            self.assertFalse(m.join_worker(worker, timeout=0.01))
        finally:
            event.set()
            worker.join(1)
        self.assertTrue(m.join_worker(worker))
        self.assertTrue(m.join_worker(threading.Thread(target=lambda: None)))

    def test_shutdown_prevents_rekey_and_reconnect(self):
        m = load_driver()
        radio = FakeRadio(streaming=True)
        self.addCleanup(radio.close)
        m.rx_seen_ts[0] = time.monotonic()
        m.request_shutdown()
        self.assertFalse(m.status[2])
        self.assertFalse(m.run())
        m.start_tx(radio, None, "test")
        self.assertNotIn(b"TX0;", radio.written())

    def test_incomplete_cat_not_forwarded(self):
        m = load_driver()
        radio = FakeRadio(streaming=True)
        self.addCleanup(radio.close)
        cat = FakeCat()
        cat.send(b"TX")
        m.handle_cat(None, radio, cat)
        self.assertNotIn(b"TX", radio.written())


class TxWatchdog(unittest.TestCase):
    def setUp(self):
        self.m = load_driver()
        self.radio = FakeRadio(streaming=True)
        self.addCleanup(self.radio.close)
        self.cat = FakeCat()
        self.m.rx_seen_ts[0] = time.monotonic()

    def test_ws_pr_length_does_not_trip_default_limit(self):
        self.m.start_tx(self.radio, None, "test")
        t0 = self.m.tx_started_at[0]
        for offset in (0, 12.64, 30, 60, 110.592, 149.99):
            self.assertFalse(self.m.check_tx_watchdog(self.radio, None, self.cat, t0 + offset))
            self.assertTrue(self.radio.tx)
        self.m.stop_tx(self.radio, None, "test")

    def test_timeout_trips_a_breaker_that_app_rx_does_not_reset(self):
        """A watchdog trip must outlast the app's routine end-of-transmission RX; (WSJT-X sends one after every
        transmission). Only a driver restart (fresh module state) clears it."""
        import contextlib, io
        self.m.start_tx(self.radio, None, "test")
        t0 = self.m.tx_started_at[0]
        with contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertTrue(self.m.check_tx_watchdog(self.radio, None, self.cat, t0 + 151))
        self.assertIn("restart the driver", err.getvalue())
        self.assertFalse(self.radio.tx)
        self.assertTrue(self.m.tx_lockout[0])
        for _ in range(3):   # the app un-keys, then tries again
            self.cat.send(b"RX;"); self.m.handle_cat(None, self.radio, self.cat)
            self.m.rx_seen_ts[0] = time.monotonic()
            with contextlib.redirect_stderr(io.StringIO()):
                self.cat.send(b"TX;"); self.m.handle_cat(None, self.radio, self.cat)
                self.m.start_tx(self.radio, None, "test")
            self.assertTrue(self.m.tx_lockout[0])
            self.assertFalse(self.radio.tx)
        self.assertEqual(self.radio.written().count(b"TX0;"), 1)
        fresh = load_driver()                # restart
        self.assertFalse(fresh.tx_lockout[0])

    def test_tcp_disconnect_and_replacement(self):
        for token in (None, 2):
            with self.subTest(token=token):
                self.m.tx_lockout[0] = False
                self.m.rx_seen_ts[0] = time.monotonic()
                self.m.start_tx(self.radio, None, "test", cat_session=1)
                cat = types.SimpleNamespace(session_token=lambda: token)
                self.assertTrue(self.m.check_tx_watchdog(self.radio, None, cat))
                self.assertFalse(self.radio.tx)
                self.assertTrue(self.m.tx_lockout[0])

    def test_radio_audio_error_unkeys(self):
        self.m.start_tx(self.radio, None, "test")
        self.m.tx_broken[0] = True
        self.assertTrue(self.m.check_tx_watchdog(self.radio, None, self.cat))
        self.assertFalse(self.radio.tx)

    def test_repeated_ptt_does_not_extend_deadline(self):
        self.m.start_tx(self.radio, None, "test")
        t0 = self.m.tx_started_at[0]
        self.m.start_tx(self.radio, None, "test")
        self.assertEqual(t0, self.m.tx_started_at[0])
        self.assertEqual(self.radio.written().count(b"TX0;"), 1)

    def test_custom_duration_live_worker(self):
        m = load_driver(max_tx_seconds=0.4)
        st = Station(m, FakeRadio(streaming=True))
        try:
            self.assertTrue(st.wait(lambda: m.rx_seen_ts[0] > 0, 2))
            st.cat.send(b"TX0;")
            self.assertTrue(st.wait(lambda: st.radio.tx, 2))
            self.assertTrue(st.wait(lambda: not st.radio.tx, 2))
            self.assertTrue(m.tx_lockout[0])
        finally: st.stop()

    def test_tcp_fragments_are_preserved(self):
        cat = self.m.TcpCat.__new__(self.m.TcpCat)
        cat.cv = threading.Condition()
        cat.buf = bytearray(b"T")
        cat.conn = object()
        cat.session = 1
        self.assertEqual(cat.inWaiting(), 0)
        self.assertEqual(cat.read_until(), b"")
        cat.buf.extend(b"X0;RX;")
        self.assertEqual(cat.read_until(), b"TX0;")
        self.assertEqual(cat.read_until(), b"RX;")
        self.assertEqual(cat.session_token(), 1)

    def test_tcp_session_changes_before_keying(self):
        self.m.start_tx(self.radio, None, "test", cat_session=1, session_check=lambda: 2)
        self.assertFalse(self.radio.tx)
        self.assertNotIn(b"TX0;", self.radio.written())

    def test_real_tcp_client_disconnect_unkeys(self):
        import socket
        cat = self.m.TcpCat(0)
        self.addCleanup(cat.shutdown)
        client = socket.create_connection(cat.srv.getsockname(), timeout=2)
        self.addCleanup(client.close)
        deadline = time.monotonic() + 2
        client.sendall(b"TX")
        client.sendall(b"0;")
        while not cat.inWaiting() and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(cat.inWaiting())
        self.m.handle_cat(None, self.radio, cat)
        self.assertTrue(self.radio.tx)
        client.shutdown(socket.SHUT_RDWR)
        client.close()
        deadline = time.monotonic() + 2
        while cat.session_token() is not None and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertIsNone(cat.session_token())
        self.assertTrue(self.m.check_tx_watchdog(self.radio, None, cat))
        self.assertFalse(self.radio.tx)

    def test_accelerated_ws_pr_duration_audio_blocks(self):
        # Exercise the sample encoder, checked serial writes and watchdog across a
        # full nominal WSPR transmission in simulated 20 ms increments, not real RF.
        class Sink:
            def __init__(self): self.keyed = False; self.audio_bytes = 0
            def write(self, data):
                if data == b"TX0;": self.keyed = True
                elif data == b";RX;": self.keyed = False
                elif self.keyed and data != b"US":
                    self.audio_bytes += len(data)
                    if b";" in data: raise AssertionError("CAT delimiter in audio")
                return len(data)
            def flush(self): pass
        sink = Sink()
        self.m.start_tx(sink, None, "test")
        start = self.m.tx_started_at[0]
        frames = self.m.audio_tx_rate // 50
        samples = b"\x00\x01" * frames
        blocks = 5530
        prefill = sink.audio_bytes
        for i in range(blocks):
            self.assertFalse(self.m.check_tx_watchdog(sink, None, self.cat, start + i * 0.02))
            self.m.write_radio(sink, self.m.encode_tx(samples))
        self.assertEqual(sink.audio_bytes - prefill, frames * blocks)
        self.assertTrue(sink.keyed)
        self.m.stop_tx(sink, None, "test")
        self.assertFalse(sink.keyed)

    def test_timeout_lockout_survives_reconnect(self):
        self.m.tx_lockout[0] = True
        self.m.reset_connection_state()
        self.assertTrue(self.m.tx_lockout[0])


class HeadlessAudio(unittest.TestCase):
    def test_pcm_sink_emits_local_bytes(self):
        import socket
        m = load_driver()
        with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as sock:
            sock.bind(("127.0.0.1",0))
            sock.settimeout(1)
            sink=m.LocalPCMSink(sock.getsockname()[1])
            try:
                sink.write(b"\x80\x00\x7f")
                self.assertEqual(sock.recv(64),b"\x80\x00\x7f")
            finally: sink.close()

    def test_headless_blocks_ptt_even_if_misconfigured(self):
        m=load_driver(rx_pcm_port=50002)
        radio=FakeRadio(streaming=True)
        self.addCleanup(radio.close)
        m.rx_seen_ts[0]=time.monotonic()
        m.start_tx(radio,None,"test")
        self.assertFalse(radio.tx)
        self.assertNotIn(b"TX0;",radio.written())

class StationProtection(unittest.TestCase):
    def setUp(self):
        self.m = load_driver(max_duty_percent=20.0, duty_window=600.0)
        self.radio = FakeRadio(streaming=True)
        self.addCleanup(self.radio.close)
        self.cat = FakeCat()
        self.m.rx_seen_ts[0] = time.monotonic()

    def test_rolling_budget_excludes_expired_intervals(self):
        self.m.tx_history.extend([(100, 200), (450, 480)])
        self.assertEqual(self.m.tx_used_seconds(750, 600), 80)
        self.assertEqual(self.m.tx_used_seconds(1100, 600), 0)

    def test_duty_trip_and_reconnect_persistence(self):
        now = time.monotonic()
        self.m.tx_history.append((now - 150, now - 40))
        self.m.start_tx(self.radio, None, "test")
        self.assertTrue(self.radio.tx)
        self.assertTrue(self.m.check_tx_watchdog(self.radio, None, self.cat, now + 11))
        self.assertFalse(self.radio.tx)
        self.m.reset_connection_state()
        self.assertTrue(self.m.tx_history)
        self.assertTrue(self.m.tx_lockout[0])

    def test_cooldown_and_budget_refuse_key(self):
        self.m.config["min_rx_seconds"] = 30
        self.m.last_tx_end[0] = time.monotonic()
        self.m.start_tx(self.radio, None, "test")
        self.assertFalse(self.radio.tx)
        self.m.config["min_rx_seconds"] = 0
        now = time.monotonic()
        self.m.tx_history.append((now - 150, now - 20))
        self.m.start_tx(self.radio, None, "test")
        self.assertFalse(self.radio.tx)

    def test_clipping_guard(self):
        self.m.config["max_clip_percent"] = 2
        self.m.start_tx(self.radio, None, "test")
        self.m.TX_LEVEL[:] = [40000, 300, 11000]
        self.assertTrue(self.m.check_tx_watchdog(self.radio, None, self.cat))
        self.assertFalse(self.radio.tx)

    def test_unknown_hardware_metrics_are_not_fabricated(self):
        self.m.reply_cache[b"FA"] = b"FA00007038600;"
        self.m.reply_cache[b"MD"] = b"MD2;"
        out = self.m.diagnostic_snapshot()
        self.assertEqual(out["frequency_hz_cached"], 7038600)
        self.assertEqual(out["mode_cached"], "2")
        self.assertEqual(out["state"], "RX_STREAMING")
        for field in ("swr", "voltage", "rf_power_w", "firmware"):
            self.assertIsNone(out[field])

    def test_uncertain_tx_interval_survives_reconnect(self):
        self.m.start_tx(self.radio, None, "test")
        started = self.m.tx_started_at[0]
        self.assertFalse(self.m.emergency_unkey(None))
        self.m.reset_connection_state()
        self.assertEqual(self.m.tx_started_at[0], started)
        self.assertTrue(self.m.emergency_unkey(self.radio))
        self.assertIsNone(self.m.tx_started_at[0])
        self.assertTrue(self.m.tx_history)

class StreamingRecovery(unittest.TestCase):
    def key_and_unkey(self, st, seconds=0.5):
        st.cat.send(b"TX0;")
        self.assertTrue(st.wait(lambda: st.radio.tx, 3), "radio was not keyed")
        time.sleep(seconds)
        st.cat.send(b"RX;")
        self.assertTrue(st.wait(lambda: not st.radio.tx, 2), "radio was not un-keyed")

    def test_normal_radio_streams_again_without_a_reset(self):
        m = load_driver(); st = Station(m, FakeRadio(streaming=True))
        try:
            self.assertTrue(st.wait(lambda: m.rx_seen_ts[0] > 0, 2))
            self.key_and_unkey(st)
            self.assertTrue(st.wait(st.streaming_back, 2), "RX audio did not come back")
            time.sleep(3.5)                                  # past the 2nd un-key and the reset check
            self.assertNotIn(b"UA0;", st.radio.written())
        finally: st.stop()

    def test_radio_that_needs_ua0_is_recovered(self):
        m = load_driver(); st = Station(m, FakeRadio(streaming=True, needs_ua0=True))
        try:
            self.assertTrue(st.wait(lambda: m.rx_seen_ts[0] > 0, 2))
            self.key_and_unkey(st)
            self.assertTrue(st.wait(st.streaming_back, 6), "RX audio did not come back after the streaming reset")
            self.assertTrue(st.wait(lambda: m.reset_seq[0] == 0, 1), "streaming reset did not finish")
            w = st.radio.written()
            self.assertEqual(w.count(b";UA0;"), 1)           # one reset, after the 2nd un-key had not helped
            self.assertGreater(w.find(b";UA0;"), w.rfind(b";RX;;UA2;"))
            self.assertRegex(w[w.find(b";UA0;"):], rb"^;UA0;;UA2;;RX;")   # off, on, RX - in that order
        finally: st.stop()

    def test_reset_after_tx_option(self):
        m = load_driver(reset_after_tx=True); st = Station(m, FakeRadio(streaming=True))
        try:
            self.assertTrue(st.wait(lambda: m.rx_seen_ts[0] > 0, 2))
            self.key_and_unkey(st)
            self.assertTrue(st.wait(lambda: b";UA0;" in st.radio.written(), 1), "no reset after TX")
            self.assertTrue(st.wait(st.streaming_back, 2))
        finally: st.stop()


class CatDuringTx(unittest.TestCase):
    def test_band_change_held_until_rx(self):
        m = load_driver(); st = Station(m, FakeRadio(streaming=True))
        try:
            self.assertTrue(st.wait(lambda: m.rx_seen_ts[0] > 0, 2))
            st.cat.send(b"TX0;")
            self.assertTrue(st.wait(lambda: st.radio.tx, 3))
            st.cat.send(b"FA00007074000;")
            time.sleep(0.3)
            self.assertNotIn(b"FA00007074000;", st.radio.written())   # not sent into the TX audio stream
            st.cat.send(b"RX;")
            self.assertTrue(st.wait(lambda: b"FA00007074000;" in st.radio.written(), 3), "band change was lost")
        finally: st.stop()

    def test_poll_during_tx_answered_from_cache(self):
        m = load_driver(); st = Station(m, FakeRadio(streaming=True))
        try:
            self.assertTrue(st.wait(lambda: m.rx_seen_ts[0] > 0, 2))
            st.cat.send(b"IF;")
            self.assertTrue(st.wait(lambda: b"IF0001407" in st.cat.replies(), 2), "no IF reply in RX")
            st.cat.send(b"TX0;")
            self.assertTrue(st.wait(lambda: st.radio.tx, 3))
            before = st.radio.written().count(b"IF;")
            st.cat.send(b"IF;")
            self.assertTrue(st.wait(lambda: st.cat.replies().count(b"IF0001407") >= 2, 2))
            self.assertEqual(st.cat.replies().rsplit(b"IF", 1)[1][26:27], b"1")   # P8: transmitting
            self.assertEqual(st.radio.written().count(b"IF;"), before)          # not sent to the radio
            st.cat.send(b"RX;")
        finally: st.stop()


class IfSynthesis(unittest.TestCase):
    """The driver answers IF; from the radio's last IF, FA and MD replies (2.00x crashed sending long IF replies
    while its controls were used during streaming). The reply must stay a valid 38-byte TS-480 IF answer."""
    def test_if_built_from_latest_fa_and_md(self):
        m = load_driver(); radio = FakeRadio(streaming=True); cat = FakeCat(); m.status[3] = True
        self.addCleanup(radio.close)
        for reply in (IF_REPLY, b"FA00007074000;", b"MD1;"):
            m.handle_rx_audio(None, cat, None, reply)
        before = radio.written()
        cat.send(b"IF;"); m.handle_cat(None, radio, cat)
        r = cat.replies().rsplit(b"MD1;", 1)[1]
        self.assertEqual(len(r), 38)
        self.assertEqual(r[2:13], b"00007074000")
        self.assertEqual(r[28:30], b"01")          # P8 receiving, P9 LSB
        self.assertEqual(radio.written(), before)   # answered locally, not sent to the radio

    def test_forward_if_option_sends_poll_to_radio(self):
        m = load_driver(forward_if=True); radio = FakeRadio(streaming=True); cat = FakeCat(); m.status[3] = True
        self.addCleanup(radio.close)
        for reply in (IF_REPLY, b"FA00007074000;", b"MD1;"):
            m.handle_rx_audio(None, cat, None, reply)
        m.rx_seen_ts[0] = time.monotonic()           # radio streaming: otherwise polls are answered from cache
        cat.send(b"IF;"); m.handle_cat(None, radio, cat)
        self.assertTrue(radio.written().endswith(b"IF;"))


class RxParsing(unittest.TestCase):
    def test_audio_and_cat_reply_separated(self):
        m = load_driver(); cat = FakeCat(); m.status[3] = True
        m.handle_rx_audio(None, cat, None, b"US" + b"\x80" * 10)
        m.handle_rx_audio(None, cat, None, b"\x81" * 5 + b";")
        m.handle_rx_audio(None, cat, None, b"FA00014074000;")
        self.assertEqual(b"".join(m.buf), b"\x80" * 10 + b"\x81" * 5)
        self.assertEqual(cat.replies(), b"FA00014074000;")

    def test_all_split_boundaries(self):
        wire = b"US\x80\x81;FA00014074000;US\x82\x83;MD2;"
        for i in range(len(wire)+1):
            with self.subTest(split=i):
                m=load_driver(strict_rx_framing=True); cat=FakeCat(); m.status[3]=True
                for part in (wire[:i],wire[i:]):
                    m.handle_rx_audio(None,cat,None,part)
                self.assertEqual(b"".join(m.buf),b"\x80\x81\x82\x83")
                self.assertEqual(cat.replies(),b"FA00014074000;MD2;")

    def test_one_byte_at_a_time_and_marker_only(self):
        m=load_driver(strict_rx_framing=True); cat=FakeCat(); m.status[3]=True
        for data in (b"U",b"S",b";",b";"):
            m.handle_rx_audio(None,cat,None,data)
        self.assertEqual(m.rx_seen_ts[0],0)
        self.assertFalse(m.buf)
        for byte in b"FA00014074000;US\x80\x81;":
            m.handle_rx_audio(None,cat,None,bytes([byte]))
        self.assertEqual(cat.replies(),b"FA00014074000;")
        self.assertEqual(b"".join(m.buf),b"\x80\x81")

    def test_partial_cat_not_forwarded_as_audio(self):
        m=load_driver(); cat=FakeCat(); m.status[3]=True
        m.handle_rx_audio(None,cat,None,b"FA00014")
        self.assertFalse(m.buf)
        self.assertEqual(cat.replies(),b"")
        m.handle_rx_audio(None,cat,None,b"074000;")
        self.assertEqual(cat.replies(),b"FA00014074000;")

    def test_legacy_unmarked_stream_and_tx_error(self):
        m=load_driver(); cat=FakeCat(); m.status[3]=True
        m.handle_rx_audio(None,cat,None,b"\x80\x81;")
        self.assertEqual(b"".join(m.buf),b"\x80\x81")
        m.status[0]=True
        m.handle_rx_audio(None,cat,None,b"E;")
        self.assertTrue(m.tx_broken[0])

    def test_overlong_ascii_candidate_is_bounded(self):
        m=load_driver(strict_rx_framing=True); cat=FakeCat()
        m.handle_rx_audio(None,cat,None,b"F"*10000)
        self.assertLessEqual(len(m.RX_PARSER.pending),128)
        m.handle_rx_audio(None,cat,None,b";US\x80;")
        self.assertEqual(b"".join(m.buf),b"\x80")

    def test_receive_only_rejects_undocumented_setters(self):
        m=load_driver(receive_only=True); radio=FakeRadio(); cat=FakeCat()
        self.addCleanup(radio.close)
        for cmd in (b"KY TEST;",b"TX2;",b"PS1;",b"MD3;",b"tx0;"):
            cat.send(cmd); m.handle_cat(None,radio,cat)
        self.assertFalse(radio.written())
        self.assertFalse(radio.tx)

    def test_deferred_frequency_does_not_poison_actual_cache(self):
        m=load_driver(); radio=FakeRadio(); cat=FakeCat()
        self.addCleanup(radio.close)
        m.status[0]=True
        m.reply_cache[b"FA"]=b"FA00014074000;"
        for i in range(200):
            cat.send(b"FA00007074000;"); m.handle_cat(None,radio,cat)
        self.assertEqual(m.reply_cache[b"FA"],b"FA00014074000;")
        self.assertEqual(m.after_tx,[b"FA00007074000;"])

    def test_tx_transition_does_not_swallow_error_as_audio(self):
        m=load_driver(); radio=FakeRadio(streaming=True); cat=FakeCat()
        self.addCleanup(radio.close)
        m.handle_rx_audio(None,cat,None,b"US\x80")
        self.assertTrue(m.status[1])
        m.start_tx(radio,None,"test")
        self.assertTrue(radio.tx)
        m.handle_rx_audio(None,cat,None,b"E")
        m.handle_rx_audio(None,cat,None,b";")
        self.assertTrue(m.tx_broken[0])
        self.assertFalse(m.buf)

    def test_new_rx_marker_after_tx_is_not_audio(self):
        m=load_driver(); radio=FakeRadio(streaming=True); cat=FakeCat()
        self.addCleanup(radio.close)
        m.handle_rx_audio(None,cat,None,b"US\x80")
        m.start_tx(radio,None,"test")
        m.stop_tx(radio,None,"test")
        m.handle_rx_audio(None,cat,None,b"U")
        m.handle_rx_audio(None,cat,None,b"S\x81;")
        self.assertEqual(b"".join(m.buf),b"\x81")

    def test_emergency_unkey_locks_out_until_restart(self):
        m=load_driver(); radio=FakeRadio(streaming=True); cat=FakeCat()
        self.addCleanup(radio.close)
        m.rx_seen_ts[0]=time.monotonic()
        m.start_tx(radio,None,"test")
        self.assertTrue(m.emergency_unkey(radio))
        self.assertTrue(m.tx_lockout[0])
        m.rx_seen_ts[0]=time.monotonic()
        import contextlib, io
        with contextlib.redirect_stderr(io.StringIO()):
            m.start_tx(radio,None,"test")
        self.assertFalse(radio.tx)
        cat.send(b"RX;")
        m.handle_cat(None,radio,cat)
        self.assertTrue(m.tx_lockout[0])
        self.assertIn(b";RX;", radio.written())   # the un-key itself is still always sent

    def test_tcp_discards_stale_commands(self):
        m=load_driver()
        cat=m.TcpCat.__new__(m.TcpCat)
        cat.cv=threading.Condition()
        cat.buf=bytearray(b"TX0;FA;")
        cat.discard_pending()
        self.assertEqual(cat.inWaiting(),0)

    def test_rx_rate_is_measured_only_over_continuous_audio(self):
        from unittest.mock import patch
        m=load_driver()
        with patch.object(m.time,"monotonic",return_value=100.0):
            m.queue_rx_audio(bytes(100))
        for i in range(1,61):
            with patch.object(m.time,"monotonic",return_value=100+i/10):
                m.queue_rx_audio(bytes(782))
        self.assertEqual(m.diagnostic_snapshot(106)["rx_rate_observed_hz"],7820)
        self.assertIsNone(m.diagnostic_snapshot(107)["rx_rate_observed_hz"])
        with patch.object(m.time,"monotonic",return_value=107):
            m.queue_rx_audio(bytes(782))
        self.assertIsNone(m.diagnostic_snapshot(107)["rx_rate_observed_hz"])

    def test_ua_echo_not_forwarded(self):
        m = load_driver(); cat = FakeCat(); m.status[3] = True
        m.handle_rx_audio(None, cat, None, b"UA2;")
        self.assertEqual(cat.replies(), b"")


class CommandLine(unittest.TestCase):
    """The checks __main__ runs before starting. None of the earlier tests went through them, so a check that
    rejected the default TX rate (10473 > 115200 // 11) stopped every documented command line from starting."""
    def check(self, *argv):
        import contextlib, io
        m = load_driver()
        parser = m.build_parser()
        with contextlib.redirect_stderr(io.StringIO()):
            return m.validate_args(parser, parser.parse_args(list(argv)))

    def test_defaults_and_documented_command_lines_start(self):
        for argv in ([], ["--receive-only", "-v"],
                     ["--receive-only", "--cat-tcp", "4542", "--json-status", "-v"],             # native app
                     ["--receive-only", "--cat-tcp", "4542", "--json-status", "-v", "--rawlog", "x"],
                     ["--receive-only", "--cat-tcp", "4542", "--rx-pcm-port", "50002", "--json-status"],  # TCI
                     ["--serial-url", "socket://127.0.0.1:14532", "--receive-only", "--cat-tcp", "4542"],
                     ["--stop-bits", "1", "--tx-rate", "11520"], ["--tx-gain", "2", "--reset-after-tx"]):
            with self.subTest(argv=argv):
                self.assertIsNotNone(self.check(*argv))

    def test_vox_ptt_was_removed(self):
        """Driver VOX keyed only on exact 64/191 block extremes and un-keyed CAT TX on every other block."""
        with self.assertRaises(SystemExit):
            self.check("--vox")
        self.assertFalse(hasattr(load_driver(), "handle_vox"))

    def test_default_tx_rate_matches_line_capacity(self):
        m = load_driver()
        self.assertEqual(self.check().tx_rate, m.max_tx_rate(2))
        self.assertEqual(m.max_tx_rate(1), 11520)

    def test_rates_beyond_line_capacity_are_rejected(self):
        for argv in (["--tx-rate", "10474"], ["--stop-bits", "1", "--tx-rate", "11521"], ["--tx-rate", "49"],
                     ["--rx-pcm-port", "50002"], ["--cat-tcp", "70000"]):
            with self.subTest(argv=argv), self.assertRaises(SystemExit):
                self.check(*argv)

    def test_entry_point_gets_past_validation_with_defaults(self):
        """Run the real script as __main__: with defaults and with the documented receive-only command it must
        pass validation and print its startup banner. The stub stops it at the banner, before main() opens any
        serial port, PTY or audio device."""
        import subprocess
        for args in ([], ["--receive-only", "--cat-tcp", "4542", "--json-status", "-v"]):
            stub = ("import builtins, runpy, sys, types\n"
                    "sys.modules.setdefault('pyaudio', types.SimpleNamespace(paInt16=8, paInt8=16, PyAudio=None))\n"
                    "real = builtins.print\n"
                    "def banner(*a, **k):\n"
                    "    real(*a, **k)\n"
                    "    if a and 'Software TX duration limit' in str(a[0]): raise SystemExit(0)\n"
                    "builtins.print = banner\n"
                    f"sys.argv = [{DRIVER!r}] + {args!r}\n"
                    f"runpy.run_path({DRIVER!r}, run_name='__main__')\n")
            with self.subTest(args=args):
                r = subprocess.run([sys.executable, "-c", stub], capture_output=True, text=True, timeout=60)
                self.assertNotIn("error:", r.stderr)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("Software TX duration limit", r.stdout)


class HamlibCompatibility(unittest.TestCase):
    """Commands hamlib's Kenwood backend sends while polling (observed with rigctl 4.5.5, TS-480 model, against
    this driver): receive-only mode must not reject the ones that do not transmit."""
    def test_receive_only_forwards_vfo_and_filter_queries(self):
        m = load_driver(receive_only=True); radio = FakeRadio(); cat = FakeCat()
        self.addCleanup(radio.close)
        for cmd in (b"FR0;", b"FT0;", b"FW;"):
            cat.send(cmd); m.handle_cat(None, radio, cat)
        self.assertEqual(radio.written(), b"FR0;FT0;FW;")
        self.assertEqual(cat.replies(), b"")
        for cmd in (b"FR1;", b"FT1;", b"FW0000;", b"TX;", b"TX1;"):
            cat.send(cmd); m.handle_cat(None, radio, cat)
        self.assertEqual(radio.written(), b"FR0;FT0;FW;")
        self.assertEqual(cat.replies(), b"?;" * 5)
        self.assertFalse(radio.tx)

    def test_refused_ptt_is_answered_not_left_to_time_out(self):
        for opts in (dict(rx_pcm_port=50002, receive_only=True), {}):
            with self.subTest(opts=opts):
                m = load_driver(**opts); radio = FakeRadio(streaming=True); cat = FakeCat()
                self.addCleanup(radio.close)
                m.tx_lockout[0] = True
                for cmd in (b"TX;", b"KY TEST;"):
                    cat.send(cmd); m.handle_cat(None, radio, cat)
                self.assertEqual(cat.replies(), b"?;?;")
                self.assertNotIn(b"TX", radio.written())
                self.assertFalse(radio.tx)

    def test_tcp_cat_port_cannot_be_bound_twice(self):
        """On Windows SO_REUSEADDR let a second process bind the same port and take over CAT/PTT connections."""
        import socket
        m = load_driver()
        probe = socket.socket(); probe.bind(("127.0.0.1", 0)); port = probe.getsockname()[1]; probe.close()
        cat = m.TcpCat(port)
        self.addCleanup(cat.shutdown)
        other = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.addCleanup(other.close)
        other.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        with self.assertRaises(OSError):
            other.bind(("127.0.0.1", port))


class BoundedDrain(unittest.TestCase):
    """ser.flush() (tcdrain) has no timeout on macOS/Linux; a wedged adapter must not hang the only writer."""
    class Port:
        def __init__(self, queued, rate):
            self.queued, self.rate, self.flushed = queued, rate, 0
        @property
        def out_waiting(self):
            self.queued = max(0, self.queued - self.rate); return self.queued
        def flush(self):
            if self.queued: raise AssertionError("tcdrain would block: queue not empty")
            self.flushed += 1

    def test_draining_port_completes_without_tcdrain(self):
        """tcdrain hangs on macOS (CPython #97001) and stalled for seconds on a CH340 (trusdx-mac-audio-bridge
        0.3.0): once out_waiting is 0 the driver must not call it."""
        m = load_driver(); port = self.Port(5000, 50)
        m.drain(port)
        self.assertEqual((port.queued, port.flushed), (0, 0))

    def test_stalled_port_raises_instead_of_hanging(self):
        m = load_driver(); port = self.Port(5000, 0)
        t0 = time.monotonic()
        with self.assertRaises(m.serial.SerialTimeoutException):
            m.drain(port, stall=0.2)
        self.assertLess(time.monotonic() - t0, 1.0)
        self.assertEqual(port.flushed, 0)

    def test_stalled_unkey_leaves_tx_uncertain_for_emergency_recovery(self):
        m = load_driver(); m.DRAIN_STALL_SECONDS = 0.2
        port = self.Port(5000, 0); port.write = lambda d: len(d)
        m.status[0] = True; m.tx_may_be_keyed[0] = True; m.tx_started_at[0] = time.monotonic()
        with self.assertRaises(m.serial.SerialTimeoutException):
            m.stop_tx(port, None, "test")
        self.assertTrue(m.tx_may_be_keyed[0])   # teardown's emergency_unkey will retry and lock out

    def test_ports_without_out_waiting_use_flush(self):
        m = load_driver(); radio = FakeRadio(); self.addCleanup(radio.close)
        m.drain(radio)                          # FakeRadio / socket:// have no out_waiting


class NgFirmwareProfile(unittest.TestCase):
    """DL2MAN nG operating guide, section 9: TX audio is consumed at 4807.69 B/s and anything faster is discarded
    ("pitch too high, waterfall stretched, no decode"); audio starts at the first byte >= 0x80 (no US); start with
    ~150 ms of 0x80 keeping the wire lead ~40 ms; end with ~60 ms of 0x80, then ';' 'RX;' 'UA2;'; 8N1."""
    def check(self, *argv):
        import contextlib, io
        m = load_driver(); parser = m.build_parser()
        with contextlib.redirect_stderr(io.StringIO()):
            return m.validate_args(parser, parser.parse_args(list(argv)))

    def test_profile_defaults_and_overrides(self):
        a = self.check("--firmware", "ng")
        self.assertEqual((a.tx_rate, a.stop_bits), (4808, 1))
        b = self.check()
        self.assertEqual((b.firmware, b.tx_rate, b.stop_bits), ("2.00x", 10473, 2))
        c = self.check("--firmware", "ng", "--stop-bits", "2")
        self.assertEqual((c.tx_rate, c.stop_bits), (4808, 2))
        with self.assertRaises(SystemExit):
            self.check("--firmware", "ng", "--tx-rate", "10473")
        self.assertEqual(self.check("--firmware", "ng", "--receive-only", "--tx-rate", "10473").tx_rate, 10473)

    def test_ng_key_has_no_us_marker_and_paced_lead_in(self):
        m = load_driver(firmware="ng"); radio = FakeRadio(streaming=True); self.addCleanup(radio.close)
        m.audio_tx_rate = m.config["tx_rate"]
        m.rx_seen_ts[0] = time.monotonic()
        m.start_tx(radio, None, "test")
        self.assertTrue(radio.tx)
        w = radio.written()
        after = w.split(b"TX0;", 1)[1]
        self.assertNotIn(b"US", after)
        self.assertEqual(set(after), {0x80})
        self.assertGreaterEqual(len(after) / 4808, 0.150)           # >= 150 ms of lead-in silence
        writes = [(t, d) for t, d in radio.log if d and set(d) == {0x80}]
        first = len(writes[0][1]) / 4808
        self.assertLessEqual(first, 0.065)                            # wire lead ~40-60 ms, not 150 ms at once
        self.assertGreaterEqual(writes[-1][0] - writes[0][0], 0.09)   # the rest is paced in real time
        m.stop_tx(radio, None, "test")

    def test_ng_unkey_tail_then_rx_without_quiet_gap(self):
        m = load_driver(firmware="ng"); radio = FakeRadio(streaming=True); self.addCleanup(radio.close)
        m.audio_tx_rate = m.config["tx_rate"]
        m.rx_seen_ts[0] = time.monotonic()
        m.start_tx(radio, None, "test")
        mark = len(radio.log)
        t0 = time.perf_counter()
        m.stop_tx(radio, None, "test")
        self.assertLess(time.perf_counter() - t0, 0.15)               # no 200 ms + 100 ms 2.00x waits
        tail = b"".join(d for _, d in radio.log[mark:])
        n = 4808 * 60 // 1000
        self.assertTrue(tail.startswith(bytes([0x80]) * n + b";RX;"), tail[:20])
        self.assertIn(b";UA2;", tail)
        self.assertFalse(radio.tx)

    def test_legacy_profile_unchanged(self):
        m = load_driver(); radio = FakeRadio(streaming=True); self.addCleanup(radio.close)
        m.rx_seen_ts[0] = time.monotonic()
        m.start_tx(radio, None, "test")
        self.assertIn(b"TX0;US", radio.written())


class MacSerialPorts(unittest.TestCase):
    def test_duplicate_ch340_driver_is_explained(self):
        from unittest.mock import patch
        m = load_driver()
        ports = [types.SimpleNamespace(device="/dev/cu.usbserial-1420", description="USB Serial", vid=0x1A86),
                 types.SimpleNamespace(device="/dev/cu.wchusbserial1420", description="USB2.0-Serial", vid=0x1A86)]
        with patch.object(m.serial.tools.list_ports, "comports", return_value=ports), patch.object(m, "platform", "darwin"):
            with self.assertRaises(ValueError) as e:
                m.select_radio_port("USB Serial")
        self.assertIn("WCH", str(e.exception))


class IdlePolling(unittest.TestCase):
    def test_writer_polls_slower_only_when_no_tx_is_possible(self):
        m = load_driver()
        radio = FakeRadio(streaming=True); self.addCleanup(radio.close)
        sleeps = []
        real_sleep = time.sleep
        def fake_sleep(s):
            sleeps.append(s)
            if len(sleeps) >= 3: m.status[2] = False
            real_sleep(0)
        m.status[2] = True; m.RUN_GEN[0] += 1
        from unittest.mock import patch
        with patch.object(m.time, "sleep", fake_sleep):
            m.transmit_audio_via_serial(None, radio, FakeCat(), m.RUN_GEN[0])
        self.assertEqual(set(sleeps), {m.IDLE_POLL_SECONDS})
        self.assertLessEqual(m.IDLE_POLL_SECONDS, 0.01)
        sleeps.clear(); m.status[2] = True; m.tx_may_be_keyed[0] = True; m.RUN_GEN[0] += 1
        with patch.object(m.time, "sleep", fake_sleep), patch.object(m, "check_tx_watchdog", lambda *a: False):
            m.transmit_audio_via_serial(None, radio, FakeCat(), m.RUN_GEN[0])
        self.assertEqual(set(sleeps), {0.001})


if __name__ == "__main__":
    unittest.main()
