#!/usr/bin/env bash
# Launch the app once per demo scenario and capture its window.
# Usage: scripts/screenshots-macos.sh <app bundle> <output dir>
set -euo pipefail

app="$1"
out="$2"
here="$(cd "$(dirname "$0")" && pwd)"
binary="$app/Contents/MacOS/voltrus-tools"
mkdir -p "$out"

helper="$(mktemp -d)/window-id"
swiftc -O -o "$helper" "$here/window-id.swift"

status=0
for scenario in welcome points live-check trend traffic simulator editor palette light \
  mqtt-points mqtt-trend mqtt-traffic mqtt-inspector mqtt-editor \
  bacnet-points bacnet-trend bacnet-traffic bacnet-discover bacnet-command \
  opcua-points opcua-trend opcua-method opcua-editor \
  dnp3-points dnp3-trend dnp3-traffic dnp3-control dnp3-station dnp3-editor \
  enip-points enip-trend enip-traffic enip-discover enip-message \
  serial-terminal serial-hex serial-trend serial-points serial-editor serial-simulator \
  s7-points s7-trend s7-traffic s7-plc s7-write s7-editor \
  nats-points nats-trend nats-traffic nats-inspector nats-jetstream nats-editor \
  ble-points ble-trend ble-scan ble-inspector \
  can-points can-trend can-traffic can-inspector can-editor \
  mtconnect-points mtconnect-editor fanuc-points fanuc-editor \
  secsgem-points secsgem-editor \
  sync-team sync-lapsed remote-sites remote-lapsed register-map register-map-lapsed \
  library library-preview library-applied library-community word-orders \
  historian-points historian-trend historian-compare historian-editor historian-upsell \
  new-simulator-small new-connection-ai settings about ai-community ai-pro palette-ai network-scan \
  drawings-points drawings-compare drawings-community \
  assistant-review-dbc assistant-review-eds assistant-review-csv assistant-pending \
  assistant-confirm assistant-panel assistant-community assistant-sample assistant-welcome \
  assistant-pdf assistant-pdf-consent assistant-pdf-review assistant-chat toast-long; do
  "$binary" --demo "$scenario" &
  pid=$!
  id=""
  for _ in $(seq 1 60); do
    if id="$("$helper" "$pid" 2>/dev/null)"; then break; fi
    sleep 0.5
  done
  if [ -z "$id" ]; then
    echo "::warning::$scenario: no window appeared"
    status=1
  else
    # Let sessions connect and data flow: the trend scenario shows a 30 s
    # window, so it waits until the lines span the whole chart; historian
    # compare shows 2 minutes, half of them with the live line.
    case "$scenario" in
      historian-compare) sleep 63 ;;
      *trend) sleep 33 ;;
      *) sleep 6 ;;
    esac
    screencapture -o -x -l "$id" "$out/$scenario.png"
    echo "captured $scenario ($(sips -g pixelWidth -g pixelHeight "$out/$scenario.png" | tail -2 | awk '{print $2}' | paste -sd x -))"
  fi
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
done

# The licence sheets, previewed in this source build (`--licence-preview`;
# sold builds ignore the flag): the trial offer, a running trial, the
# Community trial-ended screen (`expired`), the upsell in front of a Pro
# protocol (`upsell`), the old unlock, the demo plant when the trial ends
# (`gate`: the simulator's restart is refused), a subscriber and a lapsed
# subscriber's fallback. Prices are never built in: the previews show the
# console's live price list, fetched here (offline: the plans without a
# number).
prices="$(mktemp -d)/pricing.json"
if curl -fsS --max-time 20 https://console.voltrus.id/api/public/products -o "$prices"; then
  export VOLTRUS_TOOLS_PRICES="$prices"
else
  echo "::warning::the console's price list could not be fetched; previews show no prices"
fi
# The AI Plus sheet (App Review's screenshot of the in-app purchase) with the
# US App Store's display prices, as StoreKit shows them there.
export VOLTRUS_TOOLS_AI_PLUS_PRICES='$9.99|$99.99'
for preview in not-started trial expired upsell unlocked gate pro fallback ai-plus; do
  "$binary" --licence-preview "$preview" &
  pid=$!
  id=""
  for _ in $(seq 1 60); do
    if id="$("$helper" "$pid" 2>/dev/null)"; then break; fi
    sleep 0.5
  done
  if [ -z "$id" ]; then
    echo "::warning::licence-$preview: no window appeared"
    status=1
  else
    sleep 6
    screencapture -o -x -l "$id" "$out/licence-$preview.png"
    echo "captured licence-$preview"
  fi
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
done
exit "$status"
