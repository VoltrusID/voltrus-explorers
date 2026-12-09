#!/usr/bin/env bash
# The direct download of Voltrus Tools for Linux: an AppImage for x86_64.
#
#   apps/voltrus-tools/scripts/build-appimage.sh [out-dir]     # default build/voltrus-tools-linux/x86_64
#
# Writes Voltrus-Tools-<version>-linux-x86_64.AppImage. Built with the `license` feature, like the Mac DMG and
# the Windows installer (the 14-day trial, then Pro from the Voltrus account or a licence key). linuxdeploy bundles
# the libraries a desktop may lack (libxkbcommon and the like) and leaves out the ones every desktop has (glibc,
# X11, fontconfig, Vulkan's loader and drivers). Build it on the oldest Ubuntu we support (CI: ubuntu-22.04, glibc
# 2.35): an AppImage runs on systems as new or newer than the one it was built on.
#
# Needs the Rust toolchain of apps/voltrus-tools, the GPUI build libraries (see the README), ImageMagick and curl.
# At launch the AppImage adds itself to the desktop's application list and registers the app's link schemes for
# the Voltrus sign-in (crates/vt-app/src/linux_desktop.rs).
set -euo pipefail

APP="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$APP/../.." && pwd)"
OUT="${1:-$ROOT/build/voltrus-tools-linux/x86_64}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$APP/Cargo.toml" | head -1)"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "no workspace version in Cargo.toml" >&2; exit 1; }
NAME="Voltrus-Tools-$VERSION-linux-x86_64.AppImage"
[[ "$(uname -m)" == x86_64 ]] || { echo "build the x86_64 AppImage on an x86_64 machine" >&2; exit 1; }

# linuxdeploy, pinned (continuous builds move).
LINUXDEPLOY_URL="https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-x86_64.AppImage"
LINUXDEPLOY_SHA256="c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d"

(cd "$APP" && cargo build --locked --release -p vt-app -p vt-cli --features vt-app/license,vt-cli/license)
TARGET="${CARGO_TARGET_DIR:-$APP/target}/release"

rm -rf "$OUT"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
WORK="$OUT/work"
APPDIR="$WORK/AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/doc/voltrus-tools/licenses"
install -m 755 "$TARGET/voltrus-tools" "$APPDIR/usr/bin/voltrus-tools"
install -m 755 "$TARGET/voltrus" "$APPDIR/usr/bin/voltrus"
install -m 644 "$ROOT/LICENSE" "$APPDIR/usr/share/doc/voltrus-tools/LICENSE"
install -m 644 "$APP/NOTICE.md" "$APPDIR/usr/share/doc/voltrus-tools/NOTICE.md"
install -m 644 "$APP/packaging/licenses/"*.txt "$APPDIR/usr/share/doc/voltrus-tools/licenses/"

convert "$APP/packaging/AppIcon.png" -resize 256x256 "$WORK/id.voltrus.tools.png"
cp "$APP/packaging/linux/id.voltrus.tools.desktop" "$WORK/id.voltrus.tools.desktop"

TOOL="$WORK/linuxdeploy-x86_64.AppImage"
curl -fsSL -o "$TOOL" "$LINUXDEPLOY_URL"
echo "$LINUXDEPLOY_SHA256  $TOOL" | sha256sum -c - >/dev/null || {
  echo "linuxdeploy's checksum changed: $(sha256sum "$TOOL")" >&2; exit 1; }
chmod +x "$TOOL"

# No FUSE on CI runners and containers: the tool extracts itself instead.
(
  cd "$WORK"
  APPIMAGE_EXTRACT_AND_RUN=1 LINUXDEPLOY_OUTPUT_VERSION="$VERSION" NO_STRIP=1 "$TOOL" \
    --appdir "$APPDIR" \
    --executable "$APPDIR/usr/bin/voltrus-tools" \
    --desktop-file "$WORK/id.voltrus.tools.desktop" \
    --icon-file "$WORK/id.voltrus.tools.png" \
    --output appimage
)
for f in "$WORK"/*.AppImage; do
  [[ "$f" == "$TOOL" ]] && continue
  mv "$f" "$OUT/$NAME"
done
[[ -f "$OUT/$NAME" ]] || { echo "linuxdeploy wrote no AppImage" >&2; exit 1; }
chmod +x "$OUT/$NAME"
rm -rf "$WORK"
ls -l "$OUT"
