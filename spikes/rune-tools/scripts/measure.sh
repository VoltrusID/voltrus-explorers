#!/bin/bash
# measure.sh <rounds> <endpoint>: cold start, idle and busy numbers for both apps, alternating.
# Needs SPIKE_WS (a workspace on your own headless output) and the opcua-sim at <endpoint>
# (10k tags, 100 ms, 100 % change). Kills only the PIDs it started.
here=$(cd "$(dirname "$0")" && pwd)
rounds=${1:-3} url=${2:-opc.tcp://127.0.0.1:48610}
bin=${SPIKE_BIN:-$HOME/.cache/rune-spike/bin}
run=${SPIKE_RUN:-$HOME/.cache/rune-spike/run}
out=$run/results.txt
node='ns=2;s=Bench'
stop() { kill "$1" 2>/dev/null; for _ in $(seq 30); do kill -0 "$1" 2>/dev/null || return; sleep 0.1; done; kill -9 "$1" 2>/dev/null; }
echo "# $(date -Is) rounds=$rounds load=$(cat /proc/loadavg)" >> "$out"
for round in $(seq "$rounds"); do
  for app in rune gpui; do
    for i in 1 2 3 4 5; do
      pid=$("$here/start.sh" $app "$bin/spike-$app")
      sleep 3
      echo "$app cold round=$round $(grep -o 'first_frame_ms=[0-9.]*' "$run/$app.log")" >> "$out"
      stop "$pid"; sleep 1
    done
    pid=$("$here/start.sh" $app "$bin/spike-$app")
    sleep 10
    echo "$app idle round=$round $("$here/sample.sh" "$pid" 20)" >> "$out"
    stop "$pid"; sleep 1
    pid=$("$here/start.sh" $app "$bin/spike-$app" --connect "$url" --expand "$node" --monitor "$node")
    sleep 15
    lines=$(wc -l < "$run/$app.log")
    echo "$app busy round=$round $("$here/sample.sh" "$pid" 30)" >> "$out"
    tail -n +"$((lines + 1))" "$run/$app.log" | grep '^SPIKE builds' | sed "s/^/$app builds round=$round /" >> "$out"
    stop "$pid"; sleep 2
  done
done
