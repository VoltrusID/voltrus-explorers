#!/bin/bash
# ci-build.sh <name> <dir> <package> <target-dir>: clean release build, timed; binary copied to
# out/, sizes (and stripped size off Windows) appended to out/summary.md.
set -euo pipefail
name=$1 dir=$2 pkg=$3 tdir=$4
root=$(pwd)
mkdir -p out
[ -f out/summary.md ] || printf '| build | clean release | bytes | stripped |\n|---|---|---|---|\n' > out/summary.md
s=$(date +%s)
(cd "$dir" && CARGO_TARGET_DIR="$root/$tdir" cargo build --locked --release -p "$pkg")
took=$(( $(date +%s) - s ))
exe=$tdir/release/$pkg
[ -f "$exe.exe" ] && exe=$exe.exe
cp "$exe" out/
bin=out/$(basename "$exe")
stripped=""
if command -v strip >/dev/null && [ "${RUNNER_OS:-}" != "Windows" ]; then
  if [ "${RUNNER_OS:-}" = "macOS" ]; then strip -o "$bin.stripped" "$bin"; else strip -o "$bin.stripped" "$bin"; fi
  stripped=$(wc -c < "$bin.stripped" | tr -d ' ')
fi
echo "| $name | $took s | $(wc -c < "$bin" | tr -d ' ') | $stripped |" >> out/summary.md
