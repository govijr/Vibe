
#!/bin/zsh
# Build gx.app and install it to ~/Applications.
# usage: packaging/bundle.sh
set -euo pipefail
cd "${0:A:h}/.."

cargo build --release --config 'profile.release.lto="fat"'

APP=target/gx.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/gx "$APP/Contents/MacOS/gx"
xcrun strip -x "$APP/Contents/MacOS/gx"

# Icon: render once, then build every size macOS wants.
[ -f packaging/icon-1024.png ] || swift packaging/make_icon.swift packaging/logo.webp packaging/icon-1024.png
ICONSET=target/gx.iconset
rm -rf "$ICONSET" && mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s packaging/icon-1024.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) packaging/icon-1024.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
ICON="$APP/Contents/Resources/gx.icns"
if ! iconutil -c icns "$ICONSET" -o "$ICON"; then
  # Keep packaging if iconutil rejects the iconset on this machine.
  sips -s format icns -z 1024 1024 "$ICONSET/icon_512x512@2x.png" --out "$ICON" >/dev/null
fi

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>gx</string>
  <key>CFBundleDisplayName</key><string>gx</string>
  <key>CFBundleIdentifier</key><string>dev.gx.app</string>
  <key>CFBundleExecutable</key><string>gx</string>
  <key>CFBundleIconFile</key><string>gx</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP" >/dev/null 2>&1

DEST="$HOME/Applications"
mkdir -p "$DEST"
rm -rf "$DEST/gx.app"
cp -R "$APP" "$DEST/gx.app"
# Refresh Launch Services so the new icon shows up.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST/gx.app" >/dev/null 2>&1 || true
echo "installed $DEST/gx.app"
