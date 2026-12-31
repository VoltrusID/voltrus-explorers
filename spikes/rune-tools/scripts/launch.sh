#!/bin/bash
# launch.sh <pidfile> <logfile> <binary> [args...]
# Started by Hyprland's exec on the spike's own headless output. Records the launcher's clock
# (SPIKE_T0_MS) and its PID (the app keeps it through exec), then becomes the app.
pidfile=$1 log=$2
shift 2
echo $$ > "$pidfile"
export SPIKE_T0_MS=$(date +%s%3N) SPIKE_METRICS=1 SPIKE_PKI=${SPIKE_PKI:-$HOME/.cache/rune-spike/pki}
exec "$@" 2> "$log"
