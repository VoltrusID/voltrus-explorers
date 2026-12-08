#!/usr/bin/env bash
# mt-cfx against the official IPC-CFX SDK (C#, Apache-2.0, pinned below), both directions, and against RabbitMQ 4.
#
#   crates/mt-cfx/interop/run.sh [messages|p2p|broker|all]   (default all)
#
# messages  the SDK writes one message of every supported type: the committed fixtures must not change and
#           mt-cfx must read each as the same typed message (cargo test --test messages); mt-cfx writes the same
#           samples and a few minutes of its simulated line: the SDK must type every one and lose or change no
#           field; broken messages: the SDK must throw on exactly the ones mt-cfx calls errors it would throw on
# p2p       point-to-point requests, the SDK's ExecuteRequest against the mt-cfx endpoint (the simulator) and
#           mt-cfx's request against an SDK endpoint (GetEndpointInformation, AreYouThere, IdentifyUnits); the SDK
#           against the simulator over AMQPS (trusting its CA by fingerprint, another fingerprint refused, and
#           refused without a client certificate when the simulator requires one); mt-cfx against the simulator
#           with mutual TLS and SASL EXTERNAL
# broker    RabbitMQ 4 in Docker: cargo test --test broker (plain, TLS, wrong password, topic routing, mutual TLS
#           with SASL EXTERNAL from PEM, encrypted PKCS#8 and PKCS#12, an unknown CA, an unknown user and no
#           certificate refused), the SDK publishes (gzip) and mt-cfx subscribes, mt-cfx publishes and the SDK
#           subscribes
#
# Needs Docker (the broker, and the .NET SDK image when no `dotnet` 8 SDK is installed), openssl and cargo.
# Work files go to $CFX_INTEROP_DIR (default ~/.cache/voltrus-cfx-interop); the broker container is removed at
# the end.
set -euo pipefail

SDK_REPO=https://github.com/IPCConnectedFactoryExchange/CFX.git
SDK_COMMIT=880255d2f7380f340f56b243a51d99f2136bdae3   # 2026-04-17, CFX.CFXSDK 2.1.1, CFXVERSION 2.1
DOTNET_IMAGE=mcr.microsoft.com/dotnet/sdk:8.0

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
work="${CFX_INTEROP_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/voltrus-cfx-interop}"
what="${1:-all}"
mkdir -p "$work"
export TZ="${TZ:-Asia/Jakarta}"   # the SDK stamps fixtures with local time; a fixed zone keeps them stable

results=()
failed=0
pass() { results+=("PASS  $1"); echo "PASS  $1"; }
fail() { results+=("FAIL  $1"); echo "FAIL  $1" >&2; failed=1; }

# ---- the SDK harness ----
if [[ ! -d "$work/CFX/.git" ]]; then
  git clone --quiet "$SDK_REPO" "$work/CFX"
fi
git -C "$work/CFX" fetch --quiet --depth 1 origin "$SDK_COMMIT" 2>/dev/null || true
git -C "$work/CFX" checkout --quiet "$SDK_COMMIT"

local_dotnet=0
if command -v dotnet >/dev/null && dotnet --list-sdks 2>/dev/null | grep -q '^8\.'; then local_dotnet=1; fi

rm -rf "$work/proj" && cp -r "$here/sdk" "$work/proj"
if [[ $local_dotnet == 1 ]]; then
  dotnet build "$work/proj" -c Release -p:CfxSdkDir="$work/CFX" -o "$work/bin" --nologo -v quiet >/dev/null
else
  docker run --rm -e DOTNET_CLI_TELEMETRY_OPTOUT=1 -e DOTNET_NOLOGO=1 -e NUGET_PACKAGES=/interop/nuget \
    -v "$work:/interop" "$DOTNET_IMAGE" sh -c \
    "cd /interop/proj && dotnet build -c Release -p:CfxSdkDir=/interop/CFX -o /interop/bin -v quiet >/dev/null; s=\$?; chown -R $(id -u):$(id -g) /interop; exit \$s"
fi

# sdk <command> <args…>: run the harness; paths under $work are passed as /interop/… inside the container.
sdk() {
  if [[ $local_dotnet == 1 ]]; then
    dotnet "$work/bin/CfxInterop.dll" "${@//\/interop/$work}"
  else
    local name="voltrus-cfx-sdk-$$-$RANDOM"
    docker run --rm --name "$name" --network host -e TZ -e CFX_SDK_TRUST_SHA256 -v "$work:/interop" "$DOTNET_IMAGE" \
      dotnet /interop/bin/CfxInterop.dll "$@"
  fi
}

cleanup() {
  # Background harness runs start in subshells, so find this run's containers by name.
  docker ps -aq --filter "name=voltrus-cfx-sdk-$$-" | xargs -r docker rm -f >/dev/null 2>&1 || true
  "$here/broker/broker.sh" down || true
  jobs -p | xargs -r kill 2>/dev/null || true
}
trap cleanup EXIT

cd "$repo"
cargo build -q -p mt-cfx --features amqp --example cfx
cfx="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/debug/examples/cfx"

count_ok() { python3 -c "import json,sys; print(sum(1 for l in open(sys.argv[1]) if json.loads(l).get('$2') is True))" "$1"; }

# ---- messages ----
if [[ $what == all || $what == messages ]]; then
  rm -rf "$work/sdk-fixtures"
  sdk gen /interop/sdk-fixtures >/dev/null
  if diff -r "$work/sdk-fixtures" "crates/mt-cfx/tests/fixtures/sdk" >/dev/null; then
    pass "SDK fixtures unchanged (the SDK at $SDK_COMMIT writes what is committed)"
  else
    diff -r "$work/sdk-fixtures" "crates/mt-cfx/tests/fixtures/sdk" | head -40 >&2
    fail "SDK fixtures differ from the committed ones"
  fi
  if cargo test -q -p mt-cfx --test messages >/dev/null 2>&1; then
    pass "SDK-made messages read in mt-cfx (19 types, typed, no issue)"
  else
    fail "cargo test --test messages"
  fi
  rm -rf "$work/voltrus" "$work/negative"
  CFX_INTEROP_OUT="$work/voltrus" CFX_INTEROP_NEGATIVE_OUT="$work/negative" \
    cargo test -q -p mt-cfx --test sdk_interop >/dev/null 2>&1 || fail "cargo test --test sdk_interop"
  total=$(ls "$work/voltrus" | wc -l)
  sdk read /interop/voltrus > "$work/read.jsonl" || true
  ok=$(count_ok "$work/read.jsonl" ok)
  if [[ "$ok" == "$total" && "$total" -gt 0 ]]; then
    pass "mt-cfx-made messages read in the SDK ($ok of $total typed, no field lost or changed)"
  else
    python3 -c "import json,sys
for l in open(sys.argv[1]):
    d=json.loads(l)
    if not d.get('ok'): print(d.get('file'), d.get('error') or d.get('diffs'))" "$work/read.jsonl" >&2
    fail "mt-cfx-made messages read in the SDK ($ok of $total)"
  fi
  sdk read /interop/negative > "$work/negative.jsonl" || true
  if python3 - "$work/negative/expected.json" "$work/negative.jsonl" <<'EOF'
import json, sys
expected = {e["file"]: e for e in json.load(open(sys.argv[1]))}
seen = 0
bad = 0
for line in open(sys.argv[2]):
    d = json.loads(line)
    e = expected.get(d.get("file"))
    if not e:
        continue
    seen += 1
    sdk = "throws" if "error" in d else "reads"
    if sdk != e["sdk"]:
        bad += 1
        print(f"{d['file']}: expected the SDK to {e['sdk']}, it {sdk}", file=sys.stderr)
sys.exit(1 if bad or seen != len(expected) else 0)
EOF
  then
    pass "broken messages: the SDK throws on exactly the ones expected ($(python3 -c "import json,sys; print(len(json.load(open(sys.argv[1]))))" "$work/negative/expected.json") cases)"
  else
    fail "broken messages: the SDK and mt-cfx disagree"
  fi
fi

# ---- point to point ----
if [[ $what == all || $what == p2p ]]; then
  port_sim=${CFX_SIM_PORT:-35673}
  port_sdk=${CFX_SDK_PORT:-35674}
  "$cfx" serve "127.0.0.1:$port_sim" 90 > "$work/serve.jsonl" 2>&1 &
  sleep 1
  for kind in GetEndpointInformation AreYouThere IdentifyUnits Unsupported; do
    if sdk request "amqp://127.0.0.1:$port_sim" LINE1.SMT.AOI01 "$kind" > "$work/p2p-$kind.jsonl" \
      && [[ "$(count_ok "$work/p2p-$kind.jsonl" ok)" == 1 ]]; then
      pass "SDK ExecuteRequest $kind → mt-cfx endpoint: typed answer, RequestID kept"
    else
      cat "$work/p2p-$kind.jsonl" >&2
      fail "SDK ExecuteRequest $kind → mt-cfx endpoint"
    fi
  done
  sdk endpoint "amqp://127.0.0.1:$port_sdk" SDK.LINE.OVEN 60 > "$work/sdk-endpoint.jsonl" 2>&1 &
  for _ in $(seq 1 60); do grep -q listening "$work/sdk-endpoint.jsonl" 2>/dev/null && break; sleep 1; done
  for kind in GetEndpointInformation AreYouThere IdentifyUnits; do
    if "$cfx" request "amqp://127.0.0.1:$port_sdk" SDK.LINE.OVEN "$kind" > "$work/req-$kind.jsonl"; then
      pass "mt-cfx request $kind → SDK endpoint: $(python3 -c "import json,sys; print(json.loads(open(sys.argv[1]).readline())['messageName'])" "$work/req-$kind.jsonl")"
    else
      cat "$work/req-$kind.jsonl" >&2
      fail "mt-cfx request $kind → SDK endpoint"
    fi
  done
fi

# ---- point to point over TLS ----
if [[ $what == all || $what == p2p ]]; then
  port_tls=${CFX_SIM_TLS_PORT:-35675}
  port_mtls=${CFX_SIM_MTLS_PORT:-35676}
  rm -rf "$work/sim-tls" "$work/sim-mtls"
  CFX_SERVE_TLS="$work/sim-tls" "$cfx" serve "127.0.0.1:$port_tls" 60 > "$work/serve-tls.jsonl" 2>&1 &
  CFX_SERVE_TLS="$work/sim-mtls" CFX_SERVE_REQUIRE_CLIENT_CERT=1 "$cfx" serve "127.0.0.1:$port_mtls" 60 \
    > "$work/serve-mtls.jsonl" 2>&1 &
  for _ in $(seq 1 30); do [[ -f "$work/sim-tls/ca.sha256" && -f "$work/sim-mtls/ca.sha256" ]] && break; sleep 0.5; done
  sleep 1
  fingerprint=$(cat "$work/sim-tls/ca.sha256")
  if CFX_SDK_TRUST_SHA256="$fingerprint" sdk request "amqps://localhost:$port_tls" LINE1.SMT.AOI01 GetEndpointInformation \
      > "$work/p2p-tls.jsonl" && [[ "$(count_ok "$work/p2p-tls.jsonl" ok)" == 1 ]] \
      && grep -q '"trusted":true' "$work/p2p-tls.jsonl"; then
    pass "SDK ExecuteRequest over AMQPS → mt-cfx simulator: answered, its CA trusted by fingerprint"
  else
    cat "$work/p2p-tls.jsonl" >&2
    fail "SDK ExecuteRequest over AMQPS → mt-cfx simulator"
  fi
  wrong=$(cat "$work/sim-mtls/ca.sha256")
  if CFX_SDK_TRUST_SHA256="$wrong" sdk request "amqps://localhost:$port_tls" LINE1.SMT.AOI01 GetEndpointInformation \
      > "$work/p2p-tls-wrong.jsonl"; then
    cat "$work/p2p-tls-wrong.jsonl" >&2
    fail "SDK over AMQPS with another CA's fingerprint was not refused"
  else
    pass "SDK over AMQPS trusting another CA's fingerprint: refused"
  fi
  if sdk request "amqps://localhost:$port_mtls" LINE1.SMT.AOI01 GetEndpointInformation > "$work/p2p-mtls-sdk.jsonl"; then
    cat "$work/p2p-mtls-sdk.jsonl" >&2
    fail "SDK without a client certificate got into the simulator that requires one"
  elif grep -q '"event":"refused".*no certificate' "$work/serve-mtls.jsonl"; then
    pass "SDK without a client certificate → simulator requiring one: refused in the TLS handshake (the SDK's ExecuteRequest sends none)"
  else
    cat "$work/serve-mtls.jsonl" >&2
    fail "SDK without a client certificate: refused, but not for the missing certificate"
  fi
  if CFX_CA="$work/sim-mtls/ca.pem" CFX_CLIENT_CERT="$work/sim-mtls/client.pem" CFX_CLIENT_KEY="$work/sim-mtls/client.key" \
      "$cfx" request "amqps://localhost:$port_mtls" LINE1.SMT.AOI01 GetEndpointInformation > "$work/req-mtls.jsonl" \
      && grep '"event":"connected"' "$work/serve-mtls.jsonl" | grep -q '"certificate":"cfx-client"'; then
    pass "mt-cfx request over mutual TLS → simulator: SASL EXTERNAL as cfx-client, answered"
  else
    cat "$work/req-mtls.jsonl" "$work/serve-mtls.jsonl" >&2
    fail "mt-cfx request over mutual TLS → simulator"
  fi
fi

# ---- broker ----
if [[ $what == all || $what == broker ]]; then
  if env_lines=$("$here/broker/broker.sh" up "$work/broker"); then
    set -a; eval "$env_lines"; set +a
    if cargo test -q -p mt-cfx --features amqp --test broker > "$work/broker-tests.txt" 2>&1; then
      pass "RabbitMQ 4: plain and TLS publish/subscribe, wrong password, untrusted CA, topic routing, mutual TLS + SASL EXTERNAL (PEM, encrypted key, PKCS#12; unknown CA, unknown user, no certificate refused) ($(grep -o '[0-9]* passed' "$work/broker-tests.txt" | head -1))"
    else
      tail -40 "$work/broker-tests.txt" >&2
      fail "cargo test --test broker"
    fi
    url="amqp://cfx:cfx-interop@127.0.0.1:${CFX_PLAIN_PORT:-35672}"
    "$cfx" subscribe "$url" /queues/cfx.voltrus 40 > "$work/v-sub.jsonl" 2>&1 &
    sub=$!
    sleep 2
    sdk publish "$url" /exchanges/cfx 1 > "$work/sdk-pub.jsonl"
    sleep 3
    kill "$sub" 2>/dev/null || true
    if python3 - "$work/v-sub.jsonl" <<'EOF'
import json, sys
got = [json.loads(l) for l in open(sys.argv[1]) if l.startswith("{")]
sdk = [d for d in got if d.get("event") == "received" and d.get("source") == "SDK.LINE.PLACER"]
types = {d["messageName"] for d in sdk}
gzip = all(d.get("contentEncoding") == "gzip" for d in sdk)
invalid = [d for d in sdk if not d["valid"]]
print(f"{len(sdk)} messages, {len(types)} types, gzip={gzip}, invalid={len(invalid)}", file=sys.stderr)
sys.exit(0 if len(types) == 19 and gzip and not invalid else 1)
EOF
    then
      pass "SDK publishes (gzip) → RabbitMQ → mt-cfx subscribes: 19 types, all valid"
    else
      fail "SDK publishes → mt-cfx subscribes"
    fi
    sdk subscribe "$url" /queues/cfx.sdk 25 > "$work/sdk-sub.jsonl" 2>&1 &
    sdk_sub=$!
    for _ in $(seq 1 60); do grep -q subscribed "$work/sdk-sub.jsonl" 2>/dev/null && break; sleep 1; done
    "$cfx" publish "$url" /exchanges/cfx 4 > "$work/v-pub.jsonl"
    wait "$sdk_sub" || true
    published=$(python3 -c "import json,sys; print(json.loads(open(sys.argv[1]).readline())['count'])" "$work/v-pub.jsonl")
    if python3 - "$work/sdk-sub.jsonl" "$published" <<'EOF'
import json, sys
got = []
for line in open(sys.argv[1]):
    try:
        got.append(json.loads(line))
    except ValueError:
        pass
ours = [d for d in got if d.get("event") == "received" and str(d.get("source", "")).startswith("LINE1.SMT")]
untyped = [d for d in ours if not d["typed"]]
print(f"{len(ours)} of {sys.argv[2]} received, untyped={len(untyped)}", file=sys.stderr)
sys.exit(0 if len(ours) >= int(sys.argv[2]) and not untyped else 1)
EOF
    then
      pass "mt-cfx publishes → RabbitMQ → SDK subscribes: every message typed ($published)"
    else
      fail "mt-cfx publishes → SDK subscribes"
    fi
  else
    fail "the broker did not start"
  fi
fi

echo
printf '%s\n' "${results[@]}"
exit $failed
