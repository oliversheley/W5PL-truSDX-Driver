#!/usr/bin/env bash
# Checks the engine's Hamlib (rigctld) server with Hamlib's own rigctl client (model 2, NET rigctl), against the
# simulated radio. Needs rigctl (Debian/Ubuntu: libhamlib-utils; macOS: brew install hamlib).
# rigctl's exit status and error wording differ between Hamlib versions, so each check looks at the outcome and
# prints what rigctl said when it fails.
set -u
cd "$(dirname "$0")/.."
ENGINE=${ENGINE:-target/release/bierwave-engine}
PORT=${PORT:-14532}
command -v rigctl >/dev/null || { echo "rigctl not installed; skipping"; exit 0; }
rigctl --version | head -1
t0=$(date +%s); rigctl -m 1 f >/dev/null 2>&1; echo "baseline: one call to Hamlib's own dummy rig took $(( $(date +%s) - t0 )) s"
if command -v rigctld >/dev/null; then
  rigctld -m 1 -t $((PORT+1)) >/dev/null 2>&1 & rd=$!; sleep 1
  t0=$(date +%s); rigctl -m 2 -r 127.0.0.1:$((PORT+1)) f >/dev/null 2>&1; echo "baseline: one call through Hamlib's own rigctld took $(( $(date +%s) - t0 )) s"
  rigctl -m 2 -r 127.0.0.1:$((PORT+1)) -vvvvv f 2>&1 | grep -E "TX [0-9]+ bytes|RX [0-9]+ char|elapsed|timeout" | head -40 > /tmp/hamlib-real.trace
  t1=$(date +%s); rigctl -m 2 -r 127.0.0.1:$((PORT+1)) -vvvvv M PKTUSB 2400 > /tmp/hamlib-mode-real.trace 2>&1; echo "baseline: one traced mode change through Hamlib's rigctld took $(( $(date +%s) - t1 )) s"
  kill $rd 2>/dev/null
fi
"$ENGINE" --simulate --dial-hz 14074000 --listen 50199 --rigctld "$PORT" --tx --license extra --seconds 90 >/tmp/hamlib-engine.log 2>&1 &
pid=$!
trap 'kill $pid 2>/dev/null || true' EXIT
for _ in $(seq 50); do (exec 3<>/dev/tcp/127.0.0.1/$PORT) 2>/dev/null && break; sleep 0.1; done
failed=0
# Each call's duration goes to stderr, so slow calls show up in the log.
out() { local t=$(date +%s); rigctl -m 2 -r 127.0.0.1:$PORT "$@" 2>/dev/null; echo "     ($* took $(( $(date +%s) - t )) s)" >&2; true; }
all() { local t=$(date +%s); rigctl -m 2 -r 127.0.0.1:$PORT "$@" 2>&1; echo "     ($* took $(( $(date +%s) - t )) s)" >&2; true; }
check() { local what=$1 got=$2 want=$3; if [ "$got" = "$want" ]; then echo "ok   $what"; else echo "FAIL $what: got '$got', want '$want'"; failed=1; fi; }

start=$(date +%s)
t1=$(date +%s); rigctl -m 2 -r 127.0.0.1:$PORT -vvvvv f 2>&1 | grep -E "TX [0-9]+ bytes|RX [0-9]+ char|elapsed|timeout" | head -40 > /tmp/hamlib-ours.trace; echo "one traced call to BierWave took $(( $(date +%s) - t1 )) s"
# A mode change took ~20 s under Hamlib 4.7: trace one in full (commands and answers, not only sizes), on
# BierWave and on Hamlib's own rigctld, to see what netrigctl waits for.
t1=$(date +%s); rigctl -m 2 -r 127.0.0.1:$PORT -vvvvv M PKTUSB 2400 > /tmp/hamlib-mode-ours.trace 2>&1; echo "one traced mode change on BierWave took $(( $(date +%s) - t1 )) s"
if [ "${HAMLIB_TRACE:-0}" = 1 ]; then
  echo "--- trace: real rigctld"; cat /tmp/hamlib-real.trace 2>/dev/null; echo "--- trace: BierWave"; cat /tmp/hamlib-ours.trace
  echo "--- mode change trace: BierWave"; grep -vE "^\s*$" /tmp/hamlib-mode-ours.trace | grep -iE "netrigctl|write|read|TX|RX|set_mode|get_mode|vfo|timeout|retry|error|elapsed" | head -120
  echo "--- mode change trace: real rigctld"; grep -vE "^\s*$" /tmp/hamlib-mode-real.trace 2>/dev/null | grep -iE "netrigctl|write|read|TX|RX|set_mode|get_mode|vfo|timeout|retry|error|elapsed" | head -120
fi
check "get_freq" "$(out f)" 14074000
out F 7074000 >/dev/null; sleep 0.3
check "set_freq" "$(out f)" 7074000
check "get_mode" "$(out m | head -1)" USB
check "get_ptt" "$(out t)" 0
ptt=$(all T 1); if echo "$ptt" | grep -qiE "not available|error|-11"; then echo "ok   PTT refused"; else echo "FAIL PTT not refused: $ptt"; failed=1; fi
lsb=$(all M LSB 2400)
m=$(out m | head -1); check "LSB refused (mode stays USB)" "$m" USB; [ "$m" = USB ] || echo "  rigctl said: $lsb"
all M PKTUSB 2400 >/dev/null
check "mode is per client (a new client starts at USB)" "$(out m | head -1)" USB
kill -INT $pid 2>/dev/null; wait $pid 2>/dev/null
echo "checks took $(( $(date +%s) - start )) s"
last=$(grep "tx_count=" /tmp/hamlib-engine.log | tail -1)
case "$last" in *"tx_count=0 "*) echo "ok   never keyed";; *) echo "FAIL keyed or no status: $last"; failed=1;; esac
if [ $failed -ne 0 ]; then echo "--- engine log"; cat /tmp/hamlib-engine.log; exit 1; fi
echo "Hamlib rigctl: all checks passed"
