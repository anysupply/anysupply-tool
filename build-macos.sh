#!/bin/sh
# Builds dist/ANYSUPPLY Tool.app
set -e
cd "$(dirname "$0")"
TARGET="${CARGO_TARGET_DIR:-target}"
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --locked --target-dir "$TARGET"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP="dist/ANYSUPPLY Tool.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp assets/icon.icns "$APP/Contents/Resources/"
cp "$TARGET/release/anysupply-tool" "$APP/Contents/MacOS/"
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>ANYSUPPLY Tool</string>
<key>CFBundleIdentifier</key><string>com.anysupply.tool</string>
<key>CFBundleExecutable</key><string>anysupply-tool</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$VERSION</string>
<key>CFBundleVersion</key><string>$VERSION</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSLocalNetworkUsageDescription</key><string>Connects to Modbus, BACnet, OPC UA and SNMP devices on your network.</string>
</dict></plist>
EOF
codesign --force --sign - "$APP"
echo "Built $APP"
