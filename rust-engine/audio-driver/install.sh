#!/bin/bash
# Run as root (BierWave asks for your password once): installs the driver and restarts the Mac's audio server,
# which interrupts sound for a second or two. Usage: install.sh /path/to/BierWaveAudio.driver   (or: install.sh --remove)
set -euo pipefail
DEST=/Library/Audio/Plug-Ins/HAL/BierWaveAudio.driver
if [ "${1:-}" = "--remove" ]; then rm -rf "$DEST"; else
  SRC="$1"; [ -f "$SRC/Contents/MacOS/BierWaveAudio" ] || { echo "not a BierWaveAudio.driver: $SRC"; exit 1; }
  mkdir -p /Library/Audio/Plug-Ins/HAL
  # The audio service runs as its own user: everything must be world-readable (and nothing else writable), with
  # no extended attributes (iCloud and quarantine tags) that would upset the signature check.
  rm -rf "$DEST"; ditto --norsrc --noextattr --noacl "$SRC" "$DEST"
  chown -R root:wheel "$DEST"; chmod -R u=rwX,go=rX "$DEST"
  codesign --verify --strict "$DEST" || { echo "signature check failed after install"; rm -rf "$DEST"; exit 1; }
fi
killall coreaudiod 2>/dev/null || launchctl kickstart -k system/com.apple.audio.coreaudiod
