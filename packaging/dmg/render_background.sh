#!/bin/sh
# Render background.html into the DMG background PNGs (1x and 2x) with headless Chrome.
set -eu
here="$(cd "$(dirname "$0")" && pwd)"
chrome="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
for scale in 1 2; do
  suffix=""
  [ "$scale" = 2 ] && suffix="@2x"
  "$chrome" --headless --disable-gpu --hide-scrollbars --allow-file-access-from-files \
    --force-device-scale-factor="$scale" --window-size=640,400 \
    --screenshot="$here/background$suffix.png" "file://$here/background.html" 2>/dev/null
done
sips -g pixelWidth -g pixelHeight "$here/background.png" "$here/background@2x.png"
