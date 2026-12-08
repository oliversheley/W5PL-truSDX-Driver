#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked --release
APP="build/truSDX Rust Receiver.app"
mkdir -p "$APP/Contents/MacOS"
xcrun swiftc -swift-version 5 -O macos/Receiver.swift -framework AppKit -o "$APP/Contents/MacOS/receiver"
cp target/release/trusdx-engine "$APP/Contents/MacOS/trusdx-engine"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>receiver</string>
<key>CFBundleIdentifier</key><string>org.trusdx.experimental.rustreceiver</string>
<key>CFBundleName</key><string>truSDX Rust Receiver</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
echo "Built $(uname -m) app: $APP"
