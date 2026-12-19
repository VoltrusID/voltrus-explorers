#!/bin/bash
# start.sh <name> <binary> [args...]: launch an app on the spike's own headless Hyprland workspace
# ($SPIKE_WS, silent: nothing moves to the user's screen or takes focus). Prints its PID.
here=$(cd "$(dirname "$0")" && pwd)
run=${SPIKE_RUN:-$HOME/.cache/rune-spike/run}
mkdir -p "$run" && cd "$run" || exit 1
name=$1; shift
rm -f "$name.pid"
args=""
for a in "$@"; do args="$args \"$a\""; done
hyprctl eval "hl.exec_cmd('$here/launch.sh $run/$name.pid $run/$name.log $args', {workspace='${SPIKE_WS:?set SPIKE_WS} silent'})" >/dev/null
for _ in $(seq 50); do [ -s "$name.pid" ] && break; sleep 0.1; done
cat "$name.pid"
