#!/bin/zsh
set -e
HERE="${0:A:h}"
cd "$HERE"
APP="$HERE/build/truSDX Receiver.app"
mkdir -p "$APP/Contents/MacOS"
xcrun swiftc -swift-version 5 -O "$HERE/Receiver.swift" -framework AppKit -o "$APP/Contents/MacOS/trusdx-receiver"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>trusdx-receiver</string>
<key>CFBundleIdentifier</key><string>org.trusdx.development.receiver</string>
<key>CFBundleName</key><string>truSDX Receiver</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
echo "Built locally for $(uname -m): $APP"
echo "Run macOS/install.sh and install BlackHole first, then open the app."
