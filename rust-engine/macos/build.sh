#!/bin/bash
# Builds "BierWave.app": the SwiftUI front end plus the bundled Rust engine. Requires macOS 13+ and Xcode command line tools.
set -euo pipefail
cd "$(dirname "$0")/.."
# A fresh rustup install only updates PATH for new shells.
if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi
command -v cargo >/dev/null || { echo "Rust is not installed: see https://rustup.rs"; exit 1; }
cargo build --locked --release
# Built inside a ".noindex" folder so Spotlight lists only the installed copy in /Applications.
APP="build/app.noindex/BierWave.app"
rm -rf "$APP" build/BierWave.app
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
    macos/App.swift macos/Model.swift macos/Services.swift macos/Views.swift macos/WorldLand.swift macos/Tuner.swift macos/Station.swift macos/CW.swift macos/CWViews.swift -o "$APP/Contents/MacOS/BierWave"
cp target/release/bierwave-engine "$APP/Contents/MacOS/bierwave-engine"
# App icon: the asset catalog's PNGs already use iconutil's names.
ICONSET="$(mktemp -d)/AppIcon.iconset"; mkdir -p "$ICONSET" "$APP/Contents/Resources"
cp macos/Assets.xcassets/AppIcon.appiconset/icon_*.png "$ICONSET/"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns" || echo "iconutil failed; building without an icon"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>BierWave</string>
<key>CFBundleIdentifier</key><string>io.github.oliversheley.bierwave</string>
<key>CFBundleName</key><string>BierWave</string>
<key>CFBundleDisplayName</key><string>BierWave</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundleVersion</key><string>7</string>
<key>CFBundleShortVersionString</key><string>0.8.0</string>
<key>NSSpeechRecognitionUsageDescription</key><string>BierWave can transcribe received voice signals on this Mac, with Apple's on-device speech recogniser, when you switch on Transcribe in the Logbook tab.</string>
<key>NSMicrophoneUsageDescription</key><string>BierWave sends your voice to the radio when you hold Push to talk in the Tuner tab.</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
# Signed in a temporary folder: a checkout in an iCloud folder is given Finder tags that codesign refuses.
SIGN="$(mktemp -d)"; ditto --norsrc --noextattr "$APP" "$SIGN/BierWave.app"
codesign --force --sign - "$SIGN/BierWave.app/Contents/MacOS/bierwave-engine"
codesign --force --sign - "$SIGN/BierWave.app"
codesign --verify --deep --strict "$SIGN/BierWave.app"
rm -rf "$APP"; ditto "$SIGN/BierWave.app" "$APP"; rm -rf "$SIGN"
echo "Built $(uname -m) app: $APP"
