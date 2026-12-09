#!/usr/bin/env bash
# Checks the engine's Hamlib (rigctld) server with Hamlib's own rigctl client (model 2, NET rigctl), against the
# simulated radio. Needs rigctl (Debian/Ubuntu: libhamlib-utils; macOS: brew install hamlib).
set -euo pipefail
cd "$(dirname "$0")/.."
ENGINE=${ENGINE:-target/release/bierwave-engine}
PORT=${PORT:-14532}
command -v rigctl >/dev/null || { echo "rigctl not installed; skipping"; exit 0; }
"$ENGINE" --simulate --dial-hz 14074000 --listen 50199 --rigctld "$PORT" --tx --license extra --seconds 12 >/tmp/hamlib-engine.log 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null || true' EXIT
for _ in $(seq 50); do (exec 3<>/dev/tcp/127.0.0.1/$PORT) 2>/dev/null && break; sleep 0.1; done
r() { rigctl -m 2 -r 127.0.0.1:$PORT "$@" 2>/dev/null; }
fail() { echo "FAIL: $*"; cat /tmp/hamlib-engine.log; exit 1; }
[ "$(r f)" = 14074000 ] || fail "get_freq"
rigctl -m 2 -r 127.0.0.1:$PORT F 7074000 2>&1 | grep -qi error && fail "set_freq"
sleep 0.3
[ "$(r f)" = 7074000 ] || fail "frequency after set"
[ "$(r m | tr '\n' ' ')" = "USB 2400 " ] || fail "get_mode"
[ "$(r t)" = 0 ] || fail "get_ptt"
# rigctl exits 0 on rig errors; the error text is what tells.
rigctl -m 2 -r 127.0.0.1:$PORT T 1 2>&1 | grep -q "Feature not available" || fail "PTT must be refused"
# Refusal wording differs between Hamlib versions; the outcome is what counts: the mode stays USB.
rigctl -m 2 -r 127.0.0.1:$PORT M LSB 2400 >/dev/null 2>&1 || true
m=$(r m | head -1); [ "$m" = "USB" ] || { rigctl -m 2 -r 127.0.0.1:$PORT -vvvv m 2>&1 | tail -20; fail "only USB is offered (mode now: '$m')"; }
rigctl -m 2 -r 127.0.0.1:$PORT M PKTUSB 2400 2>&1 | grep -qi error && fail "PKTUSB"
[ "$(r m | head -1)" = "USB" ] || fail "mode is per client: a new client starts at USB"
# Wait for the engine to finish and check its last status: no transmission was ever made.
wait $pid || true
grep "tx_count=" /tmp/hamlib-engine.log | tail -1 | grep -q "tx_count=0 " || fail "the radio was keyed"
echo "Hamlib rigctl: all checks passed"
