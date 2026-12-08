#!/bin/bash
# Builds "Airwave.app": the SwiftUI front end plus the bundled Rust engine. Requires macOS 13+ and Xcode command line tools.
set -euo pipefail
cd "$(dirname "$0")/.."
# A fresh rustup install only updates PATH for new shells.
if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi
command -v cargo >/dev/null || { echo "Rust is not installed: see https://rustup.rs"; exit 1; }
cargo build --locked --release
APP="build/Airwave.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
# Newer SDKs implement parts of SwiftUI (e.g. @State) as compiler plugins that ship inside the SDK. Xcode passes
# their location automatically; a plain swiftc run from the Command Line Tools must be told.
SDK="$(xcrun --sdk macosx --show-sdk-path)"
TOOLCHAIN="$(cd "$(dirname "$(xcrun -f swiftc)")/.." && pwd)"
PLUGINS=()
for dir in "$SDK/usr/lib/swift/host/plugins" "$SDK/usr/local/lib/swift/host/plugins"; do
    if [ -d "$dir" ]; then
        if [ -x "$TOOLCHAIN/bin/swift-plugin-server" ]; then PLUGINS+=(-external-plugin-path "$dir#$TOOLCHAIN/bin/swift-plugin-server"); else PLUGINS+=(-plugin-path "$dir"); fi
    fi
done
echo "swiftc: $(xcrun swiftc --version 2>&1 | head -1)"
echo "SDK: $SDK; plugin options: ${PLUGINS[*]:-none}"
xcrun swiftc -swift-version 5 -O -parse-as-library -target "$(uname -m)-apple-macos14.0" -sdk "$SDK" ${PLUGINS[@]+"${PLUGINS[@]}"} \
    macos/App.swift macos/Model.swift macos/Services.swift macos/Views.swift macos/WorldLand.swift -o "$APP/Contents/MacOS/Airwave"
cp target/release/airwave-engine "$APP/Contents/MacOS/airwave-engine"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Airwave</string>
<key>CFBundleIdentifier</key><string>io.github.oliversheley.airwave</string>
<key>CFBundleName</key><string>Airwave</string>
<key>CFBundleDisplayName</key><string>Airwave</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>4</string>
<key>CFBundleShortVersionString</key><string>0.4.0</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$APP/Contents/MacOS/airwave-engine" "$APP" 2>/dev/null || true
echo "Built $(uname -m) app: $APP"
