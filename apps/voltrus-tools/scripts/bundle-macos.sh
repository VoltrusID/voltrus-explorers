#!/usr/bin/env bash
# Wrap the release binary in an app bundle and zip it.
# Usage: scripts/bundle-macos.sh <binary> <output dir> [<voltrus binary>]
#
# The optional third binary is the `voltrus` command-line tool (crate vt-cli),
# shipped as Contents/MacOS/voltrus in the direct download and CI bundles
# (Voltrus Tools ▸ Install Command-Line Tool… links it into /usr/local/bin).
# The Mac App Store bundle leaves it out: a sandboxed app can't install it.
set -euo pipefail

binary="$1"
out="$2"
cli="${3:-}"
here="$(cd "$(dirname "$0")/.." && pwd)"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml" | head -1)"
app="$out/Voltrus Tools.app"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/voltrus-tools"
if [ -n "$cli" ]; then
  cp "$cli" "$app/Contents/MacOS/voltrus"
fi

iconset="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$iconset"
# 16 and 32 pt (Finder lists, sidebars) use the small variant: bigger plate, no V-cut detail.
for size in 16 32 128 256 512; do
  src="$here/packaging/AppIcon.png"
  [ "$size" -le 32 ] && src="$here/packaging/AppIcon-small-macos.png"
  sips -z "$size" "$size" "$src" --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$src" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"

sed "s/@VERSION@/$version/g" "$here/packaging/Info.plist" > "$app/Contents/Info.plist"

# Licence texts travel with every copy: the app's own GPL, the notices, and
# each bundled third-party work's licence (fonts, icons, themes, frameworks).
licenses="$app/Contents/Resources/Licenses"
mkdir -p "$licenses"
cp "$here/../../LICENSE" "$licenses/LICENSE"
cp "$here/NOTICE.md" "$licenses/NOTICE.md"
cp "$here/crates/vt-ui/assets/fonts/OFL-JetBrainsMono.txt" "$licenses/"
cp "$here/crates/vt-ui/assets/icons/LICENSE-lucide.txt" "$licenses/"
cp "$here"/packaging/licenses/*.txt "$licenses/"

# Ad-hoc signature: required to launch on Apple silicon. Release builds get a
# Developer ID signature and notarization instead.
codesign --force --deep --sign - "$app"

(cd "$out" && ditto -c -k --keepParent "Voltrus Tools.app" "Voltrus-Tools-macos-arm64.zip")
echo "Bundled $app ($version)"
