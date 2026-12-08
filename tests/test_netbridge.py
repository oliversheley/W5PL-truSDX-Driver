"""Smoke tests for linux/trusdx-netbridge.py: the real script, run as a process, with a pseudo-terminal in place of
the radio's USB serial port (POSIX only). They check the safety un-key path end to end; they do not show CH340
modem-line behaviour (a PTY has no RTS/DTR) or real radio timing."""
import os, socket, subprocess, sys, time, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
BRIDGE = os.path.join(HERE, "..", "linux", "trusdx-netbridge.py")


@unittest.skipIf(sys.platform == "win32", "needs a POSIX pseudo-terminal")
class NetBridge(unittest.TestCase):
    def setUp(self):
        self.master, slave = os.openpty()
        self.addCleanup(os.close, self.master)
        self.addCleanup(os.close, slave)
        probe = socket.socket(); probe.bind(("127.0.0.1", 0)); self.port = probe.getsockname()[1]; probe.close()
        self.proc = subprocess.Popen([sys.executable, "-u", BRIDGE, "--device", os.ttyname(slave), "--port",
                                      str(self.port), "--stall", "0.5", "-v"],
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.addCleanup(self._stop)
        deadline = time.monotonic() + 10
        while True:
            try:
                self.client = socket.create_connection(("127.0.0.1", self.port), timeout=1)
                break
            except OSError:
                if time.monotonic() > deadline: self.fail("bridge did not listen")
                time.sleep(0.1)
        self.addCleanup(self.client.close)
        time.sleep(0.3)

    def _stop(self):
        if self.proc.poll() is None:
            self.proc.terminate()
            try: self.proc.wait(5)
            except subprocess.TimeoutExpired: self.proc.kill(); self.proc.wait(5)
        self.proc.stdout.close()

    def radio_reads(self, seconds):
        """Everything the bridge wrote to the 'radio' within the given time."""
        import select
        out = bytearray(); end = time.monotonic() + seconds
        while time.monotonic() < end:
            r, _, _ = select.select([self.master], [], [], 0.05)
            if r: out += os.read(self.master, 65536)
        return bytes(out)

    def test_stalled_transmit_audio_is_unkeyed_once_and_cleanly(self):
        self.client.sendall(b"TX0;US" + bytes([0x80]) * 400)
        data = self.radio_reads(2.0)            # no more audio: the 0.5 s stall watchdog must un-key
        self.assertTrue(data.startswith(b"TX0;US"))
        tail = data.split(bytes([0x80]) * 400, 1)[1]
        self.assertTrue(tail.startswith(b";RX;"), tail)   # not interleaved with other bytes
        self.assertIn(b";UA2;", tail)
        # the rest of that transmission is ignored until the driver's own RX;
        self.client.sendall(bytes([0x80]) * 200)
        self.assertNotIn(bytes([0x80]) * 200, self.radio_reads(0.5))
        self.client.sendall(b";RX;")
        self.client.sendall(b"FA;")
        self.assertIn(b"FA;", self.radio_reads(1.0))

    def test_listens_on_loopback_only_by_default(self):
        r = subprocess.run([sys.executable, BRIDGE, "--bind", "0.0.0.0"], capture_output=True, text=True, timeout=30)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("--allow-network", r.stderr)


if __name__ == "__main__":
    unittest.main()
