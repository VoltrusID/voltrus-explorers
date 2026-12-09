#!/usr/bin/env bash
# Checks the Linux AppImage of Voltrus Tools on a machine without a desktop (CI: ubuntu with Xvfb and Mesa's
# software Vulkan, lavapipe). Run it under an X server:
#
#   xvfb-run -a -s "-screen 0 1920x1080x24" apps/voltrus-tools/scripts/smoke-linux.sh build/voltrus-tools-linux/x86_64
#
# 1. `--version` says the version in the file name.
# 2. The app starts as a new user meets it (a fresh home: the licence-key build's first screen) and keeps running;
#    from the AppImage it writes its desktop entry with the link schemes.
# 3. "Try demo" in the app (`--demo try-demo`), and headless through the bundled command-line tool (`voltrus
#    demo`): all 9 watched points turn good.
#
# Exits non-zero on the first failed check. Screenshots and logs go to <dir>/smoke/.
set -euo pipefail

DIR="$(cd "${1:?usage: smoke-linux.sh <dir with the AppImage>}" && pwd)"
EVIDENCE="$DIR/smoke"
mkdir -p "$EVIDENCE"
fail() { echo "SMOKE FAILED: $*"; exit 1; }

shopt -s nullglob
images=( "$DIR"/Voltrus-Tools-*-linux-x86_64.AppImage )
[[ ${#images[@]} -eq 1 ]] || fail "expected one AppImage in $DIR, found ${#images[@]}"
IMAGE="${images[0]}"
[[ "$(basename "$IMAGE")" =~ ^Voltrus-Tools-([0-9]+\.[0-9]+\.[0-9]+)-linux- ]] || fail "no version in $IMAGE"
VERSION="${BASH_REMATCH[1]}"
chmod +x "$IMAGE"

# A home of its own: nothing from an earlier run, nothing written to the real one.
HOME_DIR="$(mktemp -d)"
RUNTIME_DIR="$(mktemp -d)"
chmod 700 "$RUNTIME_DIR"
export HOME="$HOME_DIR" XDG_DATA_HOME="$HOME_DIR/.local/share" XDG_CONFIG_HOME="$HOME_DIR/.config" \
  XDG_RUNTIME_DIR="$RUNTIME_DIR"
# No FUSE on CI runners: the AppImage runtime extracts itself instead.
export APPIMAGE_EXTRACT_AND_RUN=1
# Software rendering; no Wayland here.
unset WAYLAND_DISPLAY
[[ -n "${DISPLAY:-}" ]] || fail "no DISPLAY: run it under xvfb-run"

# GPUI on X11 only draws once a window manager has mapped its window: a bare X server shows black.
if command -v openbox >/dev/null; then
  openbox > "$EVIDENCE/openbox.log" 2>&1 &
  WM=$!
  trap 'kill "$WM" 2>/dev/null || true' EXIT
  sleep 1
fi

shot() { import -window root "$EVIDENCE/$1.png" && echo "screenshot $EVIDENCE/$1.png" || echo "no screenshot $1"; }

# 1. --version
said="$("$IMAGE" --version)"
echo "--version -> $said"
[[ "$said" == "Voltrus Tools $VERSION" ]] || fail "--version said '$said', expected 'Voltrus Tools $VERSION'"

# 2. The app, as a new user meets it.
run_app() { # name, args...: start, wait, check it runs, screenshot, stop
  local name="$1"; shift
  # Its own process group: the AppImage runtime starts the app as a child.
  setsid "$IMAGE" "$@" > "$EVIDENCE/$name.log" 2>&1 &
  local pid=$!
  for _ in $(seq 1 20); do
    sleep 1
    kill -0 "$pid" 2>/dev/null || { cat "$EVIDENCE/$name.log"; fail "$name exited early"; }
  done
  shot "$name"
  kill -0 "$pid" 2>/dev/null || { cat "$EVIDENCE/$name.log"; fail "$name exited"; }
  kill -- "-$pid" 2>/dev/null || kill "$pid"; wait "$pid" 2>/dev/null || true
  echo "$name: ran 20 s"
}
run_app app
entry="$XDG_DATA_HOME/applications/id.voltrus.tools.desktop"
[[ -f "$entry" ]] || fail "the AppImage wrote no desktop entry at $entry"
grep -q "^MimeType=x-scheme-handler/voltrus-voltrus-tools;x-scheme-handler/voltrus-tools;" "$entry" \
  || fail "the desktop entry registers no link schemes: $(cat "$entry")"
grep -qF "Exec=\"$IMAGE\" %u" "$entry" || fail "the desktop entry does not start this AppImage: $(grep ^Exec "$entry")"
echo "desktop entry: $(grep ^Exec "$entry")"

# 3. Try demo, in the app and headless.
run_app try-demo --demo try-demo

EXTRACT="$(mktemp -d)"
(cd "$EXTRACT" && "$IMAGE" --appimage-extract >/dev/null)
CLI="$EXTRACT/squashfs-root/usr/bin/voltrus"
[[ -x "$CLI" ]] || fail "the AppImage has no usr/bin/voltrus"
"$CLI" --version
"$CLI" demo --seconds 120 --until-live --refresh 500 -o ndjson > "$EVIDENCE/cli-demo.ndjson" 2> "$EVIDENCE/cli-demo.err" \
  || { cat "$EVIDENCE/cli-demo.err"; fail "voltrus demo failed"; }
python3 - "$EVIDENCE/cli-demo.ndjson" <<'PY' || fail "voltrus demo: not every watched point turned good"
import json, sys
lines = [l for l in open(sys.argv[1]) if l.startswith("{")]
rows = json.loads(lines[-1])["rows"] if lines else []
good = sum(1 for r in rows if r.get("quality") == "Good")
print(f"voltrus demo: {good} of {len(rows)} watched points good")
sys.exit(0 if len(rows) == 9 and good == 9 else 1)
PY
rm -rf "$EXTRACT" "$HOME_DIR" "$RUNTIME_DIR"
echo "SMOKE OK"
