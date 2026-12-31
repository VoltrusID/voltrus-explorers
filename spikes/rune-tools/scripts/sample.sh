#!/bin/bash
# sample.sh <pid> <seconds>: CPU % of one core over the window, and memory at its end.
pid=$1 secs=$2
tick=$(getconf CLK_TCK)
read -r u0 s0 < <(awk '{print $14, $15}' /proc/$pid/stat)
l0=$(cut -d' ' -f1 /proc/loadavg)
sleep "$secs"
read -r u1 s1 < <(awk '{print $14, $15}' /proc/$pid/stat)
l1=$(cut -d' ' -f1 /proc/loadavg)
rss=$(awk '/^VmRSS/{print $2}' /proc/$pid/status)
pss=$(awk '/^Pss:/{print $2}' /proc/$pid/smaps_rollup)
thr=$(awk '/^Threads/{print $2}' /proc/$pid/status)
cpu=$(awk "BEGIN{printf \"%.1f\", ($u1 + $s1 - $u0 - $s0) * 100 / $tick / $secs}")
echo "cpu_pct=$cpu rss_mb=$((rss / 1024)) pss_mb=$((pss / 1024)) threads=$thr load=$l0..$l1"
