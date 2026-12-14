#!/bin/bash
# Build dist/LanView.app from a locked release build.
#
#   tools/make_app.sh                       ad-hoc signed (runs locally only)
#   SIGN_IDENTITY="Developer ID Application: Name (TEAMID)" tools/make_app.sh
#   ... then, to notarize (needs a notarytool keychain profile):
#   NOTARY_PROFILE=name SIGN_IDENTITY=... tools/make_app.sh
#
# BUNDLE_ID overrides the bundle identifier (default below).
set -euo pipefail
cd "$(dirname "$0")/.."

BUNDLE_ID="${BUNDLE_ID:-de.osnadigit.lanview}"
SIGN_IDENTITY="${SIGN_IDENTITY:--}"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP=dist/LanView.app

cargo build --release --locked
python3 -I tools/gen_notices.py >/dev/null   # keep the notices in step with Cargo.lock

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/lanview "$APP/Contents/MacOS/LanView"
cp assets/AppIcon.icns "$APP/Contents/Resources/"
cp THIRD-PARTY-NOTICES.txt LICENSE "$APP/Contents/Resources/"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>LanView</string>
  <key>CFBundleDisplayName</key><string>LanView</string>
  <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
  <key>CFBundleExecutable</key><string>LanView</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>See THIRD-PARTY-NOTICES.txt for bundled open-source licenses.</string>
  <key>NSScreenCaptureUsageDescription</key><string>LanView streams this Mac's screen to the viewer you pair with.</string>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist"

# Hardened runtime is required for notarization; no entitlements are needed
# (no JIT, no sandbox, screen/input access is governed by TCC prompts).
if [ "$SIGN_IDENTITY" = "-" ]; then
  codesign --force --options runtime --sign - "$APP"
else
  codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP"
fi
codesign --verify --strict --verbose=2 "$APP"
echo "built $APP (signed as: $SIGN_IDENTITY)"

if [ -n "${NOTARY_PROFILE:-}" ]; then
  [ "$SIGN_IDENTITY" != "-" ] || { echo "notarization needs a Developer ID identity" >&2; exit 1; }
  ZIP=dist/LanView-$VERSION.zip
  rm -f "$ZIP"
  ditto -c -k --keepParent "$APP" "$ZIP"
  xcrun notarytool submit "$ZIP" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$APP"
  rm -f "$ZIP"; ditto -c -k --keepParent "$APP" "$ZIP"
  spctl --assess --type execute --verbose=2 "$APP"
  echo "notarized: $ZIP"
fi
