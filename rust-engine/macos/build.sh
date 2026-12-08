#!/bin/bash
# Builds "truSDX.app": the SwiftUI front end plus the bundled Rust engine. Requires macOS 13+ and Xcode command line tools.
set -euo pipefail
cd "$(dirname "$0")/.."
# A fresh rustup install only updates PATH for new shells.
if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi
command -v cargo >/dev/null || { echo "Rust is not installed: see https://rustup.rs"; exit 1; }
cargo build --locked --release
APP="build/truSDX.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
xcrun swiftc -swift-version 5 -O -parse-as-library -target "$(uname -m)-apple-macos14.0" \
    macos/App.swift macos/Model.swift macos/Services.swift macos/Views.swift -o "$APP/Contents/MacOS/truSDX"
cp target/release/trusdx-engine "$APP/Contents/MacOS/trusdx-engine"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>truSDX</string>
<key>CFBundleIdentifier</key><string>org.trusdx.experimental.rustreceiver</string>
<key>CFBundleName</key><string>truSDX</string>
<key>CFBundleDisplayName</key><string>truSDX</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>4</string>
<key>CFBundleShortVersionString</key><string>0.4.0</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$APP/Contents/MacOS/trusdx-engine" "$APP" 2>/dev/null || true
echo "Built $(uname -m) app: $APP"
