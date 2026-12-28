#!/usr/bin/env bash
# Capture the listing's demo scenes at 2x, on a virtual Retina display (it
# becomes the main display meanwhile: run this on a CI runner, not on a Mac in use).
# Usage: capture.sh <Voltrus Tools.app> <output dir>
# The app window fills the display's width; WIDTH and HEIGHT are in points.
set -euo pipefail
app="$1"; out="$2"
here="$(cd "$(dirname "$0")" && pwd)"
binary="$app/Contents/MacOS/voltrus-tools"
tools="$(mktemp -d)"
mkdir -p "$out"
swiftc -O -o "$tools/window-id" "$here/../../../apps/voltrus-tools/scripts/window-id.swift"
clang -fobjc-arc -framework Foundation -framework CoreGraphics -o "$tools/virtual-display" "$here/virtual-display.m"

"$tools/virtual-display" "${WIDTH:-1200}" "${HEIGHT:-768}" > "$tools/display.log" 2> "$tools/display.err" &
display=$!
trap 'kill $display 2>/dev/null || true' EXIT
for _ in $(seq 60); do grep -q ready "$tools/display.log" && break; sleep 0.5; done
grep -q ready "$tools/display.log" || { cat "$tools/display.err" >&2; exit 1; }
sleep 3

"$binary" --version | tee "$out/version.txt"
while IFS=$'\t' read -r _ scene _; do
  "$binary" --demo "$scene" < /dev/null &
  pid=$!
  id=""
  for _ in $(seq 60); do id="$("$tools/window-id" "$pid" 2>/dev/null)" && break; sleep 0.5; done
  [ -n "$id" ] || { echo "$scene: no window appeared" >&2; exit 1; }
  # The trend scene shows 30 s of data.
  case "$scene" in trend) sleep 34 ;; *) sleep 8 ;; esac
  screencapture -o -x -l "$id" "$out/$scene.png"
  kill "$pid"; wait "$pid" 2>/dev/null || true
  size="$(sips -g pixelWidth -g pixelHeight "$out/$scene.png" | awk 'NR > 1 { print $2 }' | paste -sd x -)"
  echo "$scene $size"
  [ "${size%x*}" -ge 2000 ] || { echo "$scene is not a 2x capture" >&2; exit 1; }
done < "$here/shots.tsv"
