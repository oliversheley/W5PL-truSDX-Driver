#!/bin/bash
# Builds BierWaveAudio.driver (the BierWave RX / BierWave TX virtual sound devices) in audio-driver/target/.
# The Rust code is built as a static library and linked as a Mach-O bundle, the form audio drivers ship in.
set -euo pipefail
cd "$(dirname "$0")"
if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi
cargo build --locked --release
B=target/BierWaveAudio.driver
rm -rf "$B"; mkdir -p "$B/Contents/MacOS"
xcrun clang -bundle -arch arm64 -mmacosx-version-min=13.0 -o "$B/Contents/MacOS/BierWaveAudio" \
    -Wl,-u,_BierWave_Create -Wl,-exported_symbol,_BierWave_Create target/release/libbierwave_audio.a \
    -framework CoreFoundation -liconv -lSystem -lc -lm
cp Info.plist "$B/Contents/Info.plist"
codesign --force --sign - "$B"
echo "Built $B"
