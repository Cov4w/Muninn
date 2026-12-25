#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

APP_DIR="dist/Gear Server Trace.app"
ZIP_PATH="dist/Gear-Server-Trace-macos-$(uname -m).zip"
VERSION="$(awk -F '"' '/^version = / {print $2; exit}' crates/gst-menubar-daemon/Cargo.toml)"

cargo build --release -p gst-menubar-daemon -p gst-menubar-popup
rm -rf "$APP_DIR" "$ZIP_PATH"
mkdir -p "$APP_DIR/Contents/MacOS"
install -m 755 "${CARGO_TARGET_DIR:-target}"/release/gst-menubar-{daemon,popup} "$APP_DIR/Contents/MacOS/"
cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Gear Server Trace</string>
    <key>CFBundleExecutable</key><string>gst-menubar-daemon</string>
    <key>CFBundleIdentifier</key><string>com.cov4.gear-server-trace</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>LSUIElement</key><true/>
    <key>NSHighResolutionCapable</key><true/>
    <key>LSMinimumSystemVersion</key><string>12.0</string>
</dict>
</plist>
EOF
plutil -lint "$APP_DIR/Contents/Info.plist"
codesign --force --deep --sign - "$APP_DIR"
codesign --verify --deep --strict "$APP_DIR"
ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ZIP_PATH"
printf 'Verified %s\nCreated %s\n' "$APP_DIR" "$ZIP_PATH"
