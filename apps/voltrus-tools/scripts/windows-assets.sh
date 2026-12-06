#!/usr/bin/env bash
# Render the MSIX logos and the exe's icon from packaging/AppIcon.svg (and
# AppIcon-small.svg for 32 px and below) into
# packaging/windows (committed; re-run after changing the icon).
# Needs rsvg-convert (librsvg) and ImageMagick 7 (`magick`).
# Usage: scripts/windows-assets.sh
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
src="$here/packaging/AppIcon.svg"
out="$here/packaging/windows"
assets="$out/Assets"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$assets"

# The macOS icon pads its tile by 100 of 1024 units; Windows icons fill
# their square, so crop to the tile with a thin margin.
sed 's|viewBox="0 0 1024 1024"|viewBox="84 84 856 856"|' "$src" >"$work/tile.svg"

tile() { # size file
  rsvg-convert -w "$1" -h "$1" "$work/tile.svg" -o "$2"
}

# 32 px and below: the small variant (bigger plate and code, no V-cut detail),
# which stays legible in the taskbar and title bar.
small="$here/packaging/AppIcon-small.svg"
icon() { # size file
  if [ "$1" -le 32 ] && [ -f "$small" ]; then
    rsvg-convert -w "$1" -h "$1" "$small" -o "$2"
  else
    tile "$1" "$2"
  fi
}

# A tile centred on a transparent canvas (`BackgroundColor="transparent"`).
centred() { # width height tile-size file
  tile "$3" "$work/centred.png"
  magick -size "$1x$2" xc:none "$work/centred.png" -gravity center -composite "$4"
}

# Scale qualifiers 100, 125, 150, 200 and 400 of each logo.
for scale in 100 125 150 200 400; do
  f=$((scale))
  px() { echo $((($1 * f + 50) / 100)); }
  tile "$(px 44)" "$assets/Square44x44Logo.scale-$scale.png"
  tile "$(px 50)" "$assets/StoreLogo.scale-$scale.png"
  # Tiles keep an inset like the Start menu's own icons.
  centred "$(px 150)" "$(px 150)" "$(px 96)" "$assets/Square150x150Logo.scale-$scale.png"
  centred "$(px 71)" "$(px 71)" "$(px 48)" "$assets/SmallTile.scale-$scale.png"
  centred "$(px 310)" "$(px 310)" "$(px 192)" "$assets/LargeTile.scale-$scale.png"
  centred "$(px 310)" "$(px 150)" "$(px 96)" "$assets/Wide310x150Logo.scale-$scale.png"
done

# Taskbar, Start list and title bar sizes, plated and unplated.
for size in 16 20 24 30 32 36 40 48 60 64 72 80 96 256; do
  icon "$size" "$assets/Square44x44Logo.targetsize-$size.png"
  cp "$assets/Square44x44Logo.targetsize-$size.png" \
    "$assets/Square44x44Logo.targetsize-${size}_altform-unplated.png"
  cp "$assets/Square44x44Logo.targetsize-$size.png" \
    "$assets/Square44x44Logo.targetsize-${size}_altform-lightunplated.png"
done

# Partner Center's store listing logo (300 × 300, uploaded by hand; not in
# the package).
mkdir -p "$out/store"
tile 300 "$out/store/StoreLogo-300x300.png"

# The exe's own icon (resource 1, which gpui loads for its windows).
for size in 16 20 24 32 40 48 64 256; do
  icon "$size" "$work/icon-$size.png"
done
magick "$work"/icon-{16,20,24,32,40,48,64,256}.png "$out/voltrus-tools.ico"

ls "$assets" | wc -l | xargs echo "logos:"
