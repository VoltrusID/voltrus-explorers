#!/usr/bin/env bash
# Runs mt-secsgem against independent open-source SECS/GEM stacks, both directions.
#
#   crates/mt-secsgem/interop/run.sh [secs4java8|python-secsgem|all]
#
# Needs cargo, git, a JDK 11+ (java/javac on PATH) for secs4java8, and python3 3.9+ for secsgem.
# The other stacks are fetched at pinned versions into $INTEROP_WORK (default target/secsgem-interop)
# and never vendored. Logs: $INTEROP_WORK/logs. Exit code 1 when any check failed.
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
work="${INTEROP_WORK:-$root/target/secsgem-interop}"
logs="$work/logs"
which="${1:-all}"

# Pinned peers. Update the versions here and in the crate README's matrix together.
S4J_REPO=https://github.com/kenta-shimizu/secs4java8
S4J_COMMIT=66aca24d09f24540413f07b671f2ff55f5f25502 # master, 2024-05-06 (no tagged releases)
SECSGEM_VERSION=0.3.0

mkdir -p "$logs"
cd "$root" || exit 1
cargo build -q -p mt-secsgem --example gem_sim --example interop_host || exit 1
target_dir="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
# Copied out of target/: the binaries must outlive whatever cleans build directories meanwhile.
mkdir -p "$work/bin"
cp "$target_dir/debug/examples/gem_sim" "$target_dir/debug/examples/interop_host" "$work/bin/" || exit 1
sim="$work/bin/gem_sim"
our_host="$work/bin/interop_host"

pids=()
cleanup() {
  for p in "${pids[@]}"; do kill -INT "$p" 2>/dev/null; done
  sleep 0.3
  for p in "${pids[@]}"; do kill -9 "$p" 2>/dev/null; done
}
trap cleanup EXIT

# Waits for the server's "listening" line. No test connection: secsgem's passive server closes its
# listening socket after a client that connects and leaves without selecting.
wait_listening() {
  for _ in $(seq 1 150); do
    grep -q "listening" "$1" 2>/dev/null && return 0
    sleep 0.2
  done
  echo "the server never said it was listening (see $1)" >&2
  return 1
}

failed=0
summary=()

# run_pair <name> <log> <server command...> -- <client command...>
run_pair() {
  local name="$1" log="$2"
  shift 2
  local server=()
  while [[ "$1" != "--" ]]; do server+=("$1"); shift; done
  shift
  "${server[@]}" >"$log.server" 2>&1 &
  local spid=$!
  disown "$spid"
  pids+=("$spid")
  wait_listening "$log.server" || { failed=1; summary+=("$name: server did not start"); return; }
  timeout 300 "$@" 2>&1 | tee "$log"
  local status=${PIPESTATUS[0]}
  kill -INT "$spid" 2>/dev/null
  sleep 0.3
  kill -9 "$spid" 2>/dev/null
  local result
  result="$(grep '^RESULT' "$log" | tail -1)"
  [[ $status -ne 0 ]] && failed=1
  summary+=("$name: ${result:-no result (exit $status)}")
}

if [[ "$which" == all || "$which" == secs4java8 ]]; then
  s4j="$work/secs4java8"
  if [[ ! -f "$s4j/lib.jar" || "$(cat "$s4j/variant" 2>/dev/null)" != "${S4J_UNPATCHED:+un}patched" ]]; then
    rm -rf "$s4j" && mkdir -p "$s4j"
    git clone -q "$S4J_REPO" "$s4j/src" && git -C "$s4j/src" checkout -q "$S4J_COMMIT" || exit 1
    # secs4java8 starts a connection's reader threads before the connection object is fully built;
    # when a thread wins that race the session stays "selected" with no reader and refuses every
    # later Select. The patch only moves the thread start to the end of the constructor
    # (see interop/README.md). S4J_UNPATCHED=1 runs the library exactly as published.
    if [[ -z "${S4J_UNPATCHED:-}" ]]; then
      git -C "$s4j/src" apply "$here/secs4java8/channel-facade-race.patch" || exit 1
    fi
    mkdir -p "$s4j/lib"
    javac -nowarn -d "$s4j/lib" --release 8 $(command find "$s4j/src/src/main/java" -name '*.java') || exit 1
    jar -c -f "$s4j/lib.jar" -C "$s4j/lib" . || exit 1
    echo "${S4J_UNPATCHED:+un}patched" >"$s4j/variant"
  fi
  rm -rf "$s4j/harness" && mkdir -p "$s4j/harness"
  javac -nowarn -cp "$s4j/lib.jar" -d "$s4j/harness" "$here/secs4java8/Equipment.java" "$here/secs4java8/Host.java" || exit 1
  cp="$s4j/lib.jar:$s4j/harness"
  echo "== secs4java8 equipment -> mt-secsgem host"
  run_pair "secs4java8 equipment -> mt-secsgem host" "$logs/secs4java8-equipment" \
    java -cp "$cp" Equipment 5010 -- "$our_host" 127.0.0.1:5010
  echo "== mt-secsgem equipment -> secs4java8 host"
  run_pair "mt-secsgem equipment -> secs4java8 host" "$logs/secs4java8-host" \
    "$sim" 5020 127.0.0.1 --alarm-cycle -- java -cp "$cp" Host 5020
fi

if [[ "$which" == all || "$which" == python-secsgem ]]; then
  venv="$work/secsgem-venv"
  if [[ ! -x "$venv/bin/python" ]]; then
    python3 -m venv "$venv" && "$venv/bin/pip" install -q "secsgem==$SECSGEM_VERSION" || exit 1
  fi
  echo "== secsgem equipment -> mt-secsgem host"
  run_pair "secsgem equipment -> mt-secsgem host" "$logs/secsgem-equipment" \
    "$venv/bin/python" -I "$here/python-secsgem/equipment.py" 5030 -- "$our_host" 127.0.0.1:5030
  echo "== mt-secsgem equipment -> secsgem host"
  run_pair "mt-secsgem equipment -> secsgem host" "$logs/secsgem-host" \
    "$sim" 5040 127.0.0.1 --alarm-cycle -- "$venv/bin/python" -I "$here/python-secsgem/host.py" 5040
fi

echo
echo "== Summary"
printf '%s\n' "${summary[@]}"
exit $failed
