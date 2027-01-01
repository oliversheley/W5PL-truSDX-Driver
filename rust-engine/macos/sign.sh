#!/bin/bash
# Developer ID signing and notarisation for build/app.noindex/BierWave.app. Used by CI only when these are set:
#   MACOS_CERT_P12        base64 of the "Developer ID Application" certificate + key exported as .p12
#   MACOS_CERT_PASSWORD   password of that .p12
#   AC_API_KEY_P8         base64 of an App Store Connect API key (.p8) with Developer access
#   AC_API_KEY_ID, AC_API_ISSUER   that key's ID and issuer ID
set -euo pipefail
cd "$(dirname "$0")/.."
APP="build/app.noindex/BierWave.app"
KC="$RUNNER_TEMP/signing.keychain-db"; KCPASS="$(uuidgen)"
security create-keychain -p "$KCPASS" "$KC"
security set-keychain-settings -lut 3600 "$KC"
security unlock-keychain -p "$KCPASS" "$KC"
echo "$MACOS_CERT_P12" | base64 --decode > "$RUNNER_TEMP/cert.p12"
security import "$RUNNER_TEMP/cert.p12" -k "$KC" -P "$MACOS_CERT_PASSWORD" -T /usr/bin/codesign
security set-key-partition-list -S apple-tool:,apple: -s -k "$KCPASS" "$KC" >/dev/null
security list-keychains -d user -s "$KC" $(security list-keychains -d user | tr -d '"')
IDENTITY=$(security find-identity -v -p codesigning "$KC" | awk -F'"' '/Developer ID Application/ {print $2; exit}')
test -n "$IDENTITY"
# Inner binary first, then the bundle; hardened runtime and secure timestamps are required for notarisation.
codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP/Contents/MacOS/bierwave-engine"
codesign --force --options runtime --timestamp --sign "$IDENTITY" "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"
echo "$AC_API_KEY_P8" | base64 --decode > "$RUNNER_TEMP/key.p8"
ditto -c -k --keepParent "$APP" build/notarize.zip
xcrun notarytool submit build/notarize.zip --key "$RUNNER_TEMP/key.p8" --key-id "$AC_API_KEY_ID" --issuer "$AC_API_ISSUER" --wait
xcrun stapler staple "$APP"
spctl --assess --type execute --verbose "$APP"
rm -f build/notarize.zip "$RUNNER_TEMP/cert.p12" "$RUNNER_TEMP/key.p8"
security delete-keychain "$KC"
echo "Signed and notarised: $APP"
