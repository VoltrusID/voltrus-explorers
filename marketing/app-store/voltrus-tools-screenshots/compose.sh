#!/usr/bin/env bash
# Put the captures of capture.sh in the listing's frame: 2880 x 1800 RGB PNGs.
# The captures are placed pixel for pixel, never resized.
# Usage: compose.sh <captures dir> <output dir>
# Needs a Chromium browser (CHROME, default Google Chrome).
set -euo pipefail
captures="$(cd "$1" && pwd)"; mkdir -p "$2"; out="$(cd "$2" && pwd)"
here="$(cd "$(dirname "$0")" && pwd)"
chrome="${CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
work="$(mktemp -d)"
shoot() { # html, png, width, height, scale
  "$chrome" --headless --allow-file-access-from-files --hide-scrollbars --force-device-scale-factor="$5" --window-size="$3,$4" \
    --user-data-dir="$work/profile" --virtual-time-budget=5000 --screenshot="$2" "file://$1" < /dev/null 2> /dev/null
}
# Inter (SIL OFL 1.1), pinned.
curl -fsSL -o "$work/Inter.ttf" 'https://raw.githubusercontent.com/google/fonts/dbfdcd6cf817c18d0ea706577a40d9c490f2d821/ofl/inter/Inter%5Bopsz,wght%5D.ttf'
echo "29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031  $work/Inter.ttf" | shasum -a 256 -c - > /dev/null
while IFS=$'\t' read -r name scene title line; do
  cp "$captures/$scene.png" "$work/"
  width=$(( $(sips -g pixelWidth "$work/$scene.png" | awk 'END { print $2 }') / 2 ))
  sed -e "s|@TITLE@|$title|; s|@LINE@|$line|; s|@IMAGE@|$scene.png|; s|@WIDTH@|$width|; s|@LEFT@|$(( (1440 - width) / 2 ))|" \
    "$here/frame.html" > "$work/$name.html"
  shoot "$work/$name.html" "$out/$name.png" 1440 900 2
  size="$(sips -g pixelWidth -g pixelHeight "$out/$name.png" | awk 'NR > 1 { print $2 }' | paste -sd x -)"
  [ "$(sips -g hasAlpha "$out/$name.png" | awk 'END { print $2 }')" = no ] || { echo "$name has an alpha channel" >&2; exit 1; }
  [ "$size" = 2880x1800 ] || { echo "$name is $size" >&2; exit 1; }
  echo "$name $size"
done < "$here/shots.tsv"
{
  echo '<style>body { margin: 8px; background: #303030; display: grid; grid-template-columns: 1fr 1fr; gap: 16px } img { width: 100% }</style>'
  for image in "$out"/0*.png; do echo "<img src=\"file://$image\">"; done
} > "$work/sheet.html"
shoot "$work/sheet.html" "$out/contact-sheet.png" 1440 1828 2
