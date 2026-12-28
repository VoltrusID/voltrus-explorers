#!/usr/bin/env bash
# Put the captures of capture.sh in the listing's frame: 2880 x 1800 RGB PNGs.
# The captures are placed pixel for pixel, never resized.
# Usage: compose.sh <captures dir> <output dir>
# Needs a Chromium browser (CHROME, default Google Chrome) and ffmpeg.
set -euo pipefail
captures="$(cd "$1" && pwd)"; mkdir -p "$2"; out="$(cd "$2" && pwd)"
here="$(cd "$(dirname "$0")" && pwd)"
chrome="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
work="$(mktemp -d)"
# Inter (SIL OFL 1.1), pinned.
curl -fsSL -o "$work/Inter.ttf" 'https://raw.githubusercontent.com/google/fonts/dbfdcd6cf817c18d0ea706577a40d9c490f2d821/ofl/inter/Inter%5Bopsz,wght%5D.ttf'
echo "29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031  $work/Inter.ttf" | shasum -a 256 -c - > /dev/null
while IFS=$'\t' read -r name scene title line; do
  cp "$captures/$scene.png" "$work/"
  width=$(( $(sips -g pixelWidth "$work/$scene.png" | awk 'END { print $2 }') / 2 ))
  sed -e "s|@TITLE@|$title|; s|@LINE@|$line|; s|@IMAGE@|$scene.png|; s|@WIDTH@|$width|; s|@LEFT@|$(( (1440 - width) / 2 ))|" \
    "$here/frame.html" > "$work/$name.html"
  "$chrome" --headless --allow-file-access-from-files --hide-scrollbars --force-device-scale-factor=2 --window-size=1440,900 \
    --user-data-dir="$work/profile" --virtual-time-budget=5000 --screenshot="$work/$name-frame.png" "file://$work/$name.html" < /dev/null 2> /dev/null
  ffmpeg -nostdin -v error -y -i "$work/$name-frame.png" -pix_fmt rgb24 "$out/$name.png"
  size="$(sips -g pixelWidth -g pixelHeight "$out/$name.png" | awk 'NR > 1 { print $2 }' | paste -sd x -)"
  [ "$size" = 2880x1800 ] || { echo "$name is $size" >&2; exit 1; }
  echo "$name $size"
done < "$here/shots.tsv"
ffmpeg -nostdin -v error -y -pattern_type glob -i "$out/0*.png" -vf "scale=1440:900:flags=lanczos,tile=2x4:padding=16:margin=16:color=0x303030" \
  -frames:v 1 "$out/contact-sheet.png"
