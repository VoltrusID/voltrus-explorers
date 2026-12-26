#!/bin/bash
# Publish the notarized Developer ID DMG of a direct-download app to its download worker: R2 bucket + D1 releases.
#
#   scripts/publish-direct.sh <app> <version> [--run <run-id> | <path-to.dmg> | <folder>] [--notes "text" | --notes-file f] [--dry-run] [--no-console]
#   scripts/publish-direct.sh voltrus-tools <version> --feed-only [--dry-run]
#
# <app> is modbus-poll, bacnet-explorer, dnp3-explorer, enip-explorer (DMG beside the Mac App Store build), serial-monitor, ble-inspector, cnc-explorer, secsgem-explorer, can-explorer, logic-analyzer, mc-fins-explorer, ethercat-explorer, mqtt-explorer, nats-explorer, opcua-explorer, s7-explorer or voltrus-tools: they are not on GitHub Releases or the App Store; the console
# (console.voltrus.id) and voltrus.id link https://dl-<app>.voltrus.id/latest, which this script feeds.
# The DMG is the `dmg` output of the Release workflow (scripts/build-macos.sh <app> dmg --notarize, built with
# `--features license`). It comes from, in order:
#   --run <id>      the workflow run's artifact (gh run download; needs `gh auth login`)
#   <path>          a local .dmg, or a folder holding it (and, for Voltrus Tools, the Windows and Linux files)
#   neither         build/<app>/dmg/*-<version>-universal.dmg from a local build
#
# Apps with a Windows build (Voltrus Tools, and the apps with src-tauri/tauri.windows.conf.json, release.yml `windows`)
# and Voltrus Tools' Linux build (`linux`) publish those files beside the DMG: run the Release workflow with `dmg` and
# `windows` together. With --run they come from the same run; with a folder, from anywhere under it (unzipped
# artifacts). Each file found is uploaded and recorded beside the DMG (<Product> is the product name with dashes, e.g.
# MQTT-Explorer): <Product>-<v>-windows-x64-setup.exe as windows-x86_64 (/latest?platform=windows), the -portable.zip
# as windows-x86_64-portable (?platform=windows-portable), the arm64 pair as windows-aarch64(-portable)
# (?platform=windows-arm64, windows-arm64-portable), Voltrus-Tools-<v>-linux-x86_64.AppImage as linux-x86_64
# (?platform=linux). Voltrus Tools' installers and AppImage also get notify-only update rows (windows-x86_64-update,
# windows-aarch64-update, linux-x86_64-update) for its update notice; the explorer apps' Windows builds have no update
# feed. --dry-run lists what was found.
#
# Beside each download goes its checksum, <file name>.sha256 (`shasum -a 256 -c` reads it), at
# https://dl-<app>.voltrus.id/releases/<file name>.sha256; the script prints the sums too.
#
# Runs locally with your own Cloudflare login (`npx wrangler login`, or CLOUDFLARE_API_TOKEN). Same R2 + D1 layout as
# the legacy MacTools release.sh: the DMG lands in the app's R2 bucket under its file name, `releases` gets the
# version row (appcast), and `release_files` gets darwin-aarch64 and darwin-x86_64 rows (the DMG is universal),
# which is what /latest and /downloads of the worker serve. Publishing a version again replaces its rows.
# Apps that update themselves (src-tauri/tauri.updater.conf.json, docs/updates.md) also get their signed update package
# (<Name>-<version>-universal.app.tar.gz + .sig, next to the DMG) uploaded and recorded as darwin-aarch64-update and
# darwin-x86_64-update rows with the signature, which the worker's /update/darwin/<arch>/<version> feed serves; the
# script refuses to publish such an app without it. The release notes are what the app shows as "What's new"; they default
# to changes/released/<app>/<version>.md (bun run release:prepare <app>, changes/README.md), which the script also records
# in the Voltrus console (app_releases: console.voltrus.id/app/whats-new and the Licenses page) once the worker serves the
# new file. --no-console skips that; --notes overrides the text the app shows, not the console's.
# Voltrus Tools has no update package: its darwin-*-update rows are "notify only" rows that name the DMG, without a
# signature. Its worker (notifyOnly, voltrus-dl-workers) answers /update/darwin/<arch>/<version> with the newer version
# and /latest, and the app shows a banner that links to the download (vt-store update_check). --feed-only writes just
# those rows for a version already published here (a backfill): nothing is uploaded and the console is not touched.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO="${REPO:-VoltrusID/voltrus-explorers}"
ACCOUNT_ID="b7e6f8457bd39fa37a7eea5249799754"
usage() { sed -n '2,38p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2; exit 1; }

APP="${1:-}"; VERSION="${2:-}"
[[ -n "$APP" && -n "$VERSION" ]] || usage
shift 2
RUN=""; SRC=""; NOTES=""; DRY=0; CONSOLE=1; FEED_ONLY=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --run)     RUN="${2:?--run needs a run id}"; shift 2 ;;
    --notes)   NOTES="${2:?--notes needs text}"; shift 2 ;;
    --notes-file) NOTES="$(cat "${2:?--notes-file needs a file}")"; shift 2 ;;
    --dry-run) DRY=1; shift ;;
    --no-console) CONSOLE=0; shift ;;
    --feed-only) FEED_ONLY=1; CONSOLE=0; shift ;;
    -*)        echo "unknown option: $1" >&2; usage ;;
    *)         [[ -z "$SRC" ]] || usage; SRC="$1"; shift ;;
  esac
done
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "version must look like 1.6.0: $VERSION" >&2; exit 1; }
[[ -z "$RUN" || -z "$SRC" ]] || { echo "give --run or a path, not both" >&2; exit 1; }
RELEASED="$ROOT/changes/released/$APP/$VERSION.md"
if (( CONSOLE )) && [[ ! -f "$RELEASED" ]]; then
  echo "changes/released/$APP/$VERSION.md is missing: run \`bun run release:prepare $APP\` (changes/README.md), or pass --no-console" >&2
  exit 1
fi
if [[ -z "$NOTES" ]]; then
  if [[ -f "$RELEASED" ]]; then NOTES="$(grep -v '^#' "$RELEASED" | sed '/^[[:space:]]*$/d')"; else NOTES="Bug fixes and improvements."; fi
fi

APP_STORE=0; FEED=""
case "$APP" in
  serial-monitor)
    PRODUCT="Serial Monitor"; BASE="https://dl-serial-monitor.voltrus.id"
    BUCKET="serial-monitor-releases"; DB="serial-monitor-releases-db"; DB_ID="5aa698d5-26a1-4aba-8a19-818b056bfa85"
    NAME_RE='serial' ;;
  ble-inspector)
    PRODUCT="BLE Inspector"; BASE="https://dl-ble-inspector.voltrus.id"
    BUCKET="ble-inspector-releases"; DB="ble-inspector-releases-db"; DB_ID="ab0187c9-a3bf-4e64-b484-f99268c644f4"
    NAME_RE='ble' ;;
  cnc-explorer)
    PRODUCT="CNC Explorer"; BASE="https://dl-cnc-explorer.voltrus.id"
    BUCKET="cnc-explorer-releases"; DB="cnc-explorer-releases-db"; DB_ID="a66d6422-38fd-428c-a135-165961cca479"
    NAME_RE='cnc' ;;
  secsgem-explorer)
    PRODUCT="SECS/GEM Explorer"; BASE="https://dl-secsgem-explorer.voltrus.id"
    BUCKET="secsgem-explorer-releases"; DB="secsgem-explorer-releases-db"
    DB_ID="2e0b346e-3f23-4be2-a766-376da02407cc"
    NAME_RE='secs' ;;
  can-explorer)
    PRODUCT="CAN Explorer"; BASE="https://dl-can-explorer.voltrus.id"
    BUCKET="can-explorer-releases"; DB="can-explorer-releases-db"
    DB_ID="10bb22f1-210e-4d20-b0ae-557ccb980cdc"
    NAME_RE='can[ _.-]*explorer' ;;
  logic-analyzer)
    PRODUCT="Voltrus Logic Analyzer"; BASE="https://dl-logic-analyzer.voltrus.id"
    BUCKET="logic-analyzer-releases"; DB="logic-analyzer-releases-db"
    DB_ID="1afeb2c1-525b-4834-b3f1-0bc441182717"
    NAME_RE='logic[ _.-]*analyzer' ;;
  mc-fins-explorer)
    PRODUCT="MC & FINS Explorer"; BASE="https://dl-mc-fins-explorer.voltrus.id"
    BUCKET="mc-fins-explorer-releases"; DB="mc-fins-explorer-releases-db"
    DB_ID="78d2979a-425d-4b0d-818d-85dabf506f69"
    NAME_RE='mc[ _.&-]*fins' ;;
  ethercat-explorer)
    PRODUCT="EtherCAT Explorer"; BASE="https://dl-ethercat-explorer.voltrus.id"
    BUCKET="ethercat-explorer-releases"; DB="ethercat-explorer-releases-db"
    DB_ID="6ca6c99d-b55c-4cf7-9173-ee66a7dfbe86"
    NAME_RE='ether[ _.-]*cat[ _.-]*explorer' ;;
  mqtt-explorer)
    PRODUCT="MQTT Explorer"; BASE="https://dl-mqtt-explorer.voltrus.id"
    BUCKET="mqtt-explorer-releases"; DB="mqtt-explorer-releases-db"; DB_ID="01f431c4-2c20-421c-b234-9007156e7d5e"
    NAME_RE='mqtt' ;;
  nats-explorer)
    PRODUCT="NATS Explorer"; BASE="https://dl-nats-explorer.voltrus.id"
    BUCKET="nats-explorer-releases"; DB="nats-explorer-releases-db"; DB_ID="d9bb2c7b-4a24-4e13-a9ea-944060a1566e"
    NAME_RE='nats' ;;
  opcua-explorer)
    PRODUCT="OPC UA Explorer"; BASE="https://dl-opcua-explorer.voltrus.id"
    BUCKET="opcua-explorer-releases"; DB="opcua-explorer-releases-db"; DB_ID="956adb28-ad88-461f-bcbb-31dd1769322b"
    NAME_RE='opc[ _.-]*ua' ;;
  s7-explorer)
    PRODUCT="S7 Explorer"; BASE="https://dl-s7-explorer.voltrus.id"
    BUCKET="s7-explorer-releases"; DB="s7-explorer-releases-db"; DB_ID="8780dfd5-2e43-468e-a1f5-bf7d29cfeb53"
    NAME_RE='s7' ;;
  # Sold on the Mac App Store too: dl-<app>/latest sends Macs to the store, ?channel=direct serves this DMG
  # (licence-key buyers), and the DMG updates itself from the worker's feed. The console's What's new row is the App
  # Store release (console.ts publish <app> <version> --source appstore), so it is not recorded here.
  modbus-poll)
    PRODUCT="Modbus Poll"; BASE="https://dl-modbus-poll.voltrus.id"; APP_STORE=1
    BUCKET="modbus-poll-releases"; DB="modbus-poll-releases-db"; DB_ID="7c75bde5-0044-4c8a-9995-396601f69438"
    NAME_RE='modbus' ;;
  bacnet-explorer)
    PRODUCT="BACnet Explorer"; BASE="https://dl-bacnet-explorer.voltrus.id"; APP_STORE=1
    BUCKET="bacnet-explorer-releases"; DB="bacnet-explorer-releases-db"; DB_ID="69b34b07-14e7-423a-80a5-5575bea8b6df"
    NAME_RE='bacnet' ;;
  dnp3-explorer)
    PRODUCT="DNP3 Explorer"; BASE="https://dl-dnp3-explorer.voltrus.id"; APP_STORE=1
    BUCKET="dnp3-explorer-releases"; DB="dnp3-explorer-releases-db"; DB_ID="46a65b03-1828-4bd9-bdce-47036ab94f79"
    NAME_RE='dnp3' ;;
  enip-explorer)
    PRODUCT="EtherNet/IP Explorer"; BASE="https://dl-enip-explorer.voltrus.id"; APP_STORE=1
    BUCKET="enip-explorer-releases"; DB="enip-explorer-releases-db"; DB_ID="73eb2a82-706f-462c-ab44-f14959686612"
    NAME_RE='ether[ _.-]*net|enip' ;;
  voltrus-tools)
    PRODUCT="Voltrus Tools"; BASE="https://dl-voltrus-tools.voltrus.id"
    BUCKET="voltrus-tools-releases"; DB="voltrus-tools-releases-db"; DB_ID="be9c6964-9314-4e42-8e7b-993ab39da7c0"
    NAME_RE='voltrus[ _.-]*tools'
    FEED=notify ;;
  *) echo "not a direct-download app: $APP (serial-monitor | ble-inspector | cnc-explorer | secsgem-explorer | can-explorer | logic-analyzer | mc-fins-explorer | ethercat-explorer | mqtt-explorer | nats-explorer | opcua-explorer | s7-explorer | voltrus-tools)" >&2; exit 1 ;;
esac
if (( APP_STORE && CONSOLE )); then
  echo "note: $PRODUCT is on the Mac App Store; its console release is recorded from the App Store release, not here" >&2
  CONSOLE=0
fi
if [ -z "$DB_ID" ]; then
  echo "$PRODUCT has no download worker yet (DB_ID is empty in this script); nothing was published." >&2
  exit 1
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
step() { echo "==> $*"; }
sha256_of() { if command -v sha256sum >/dev/null; then sha256sum < "$1"; else shasum -a 256 < "$1"; fi | cut -d' ' -f1; }
size_of() { stat -f%z "$1" 2>/dev/null || stat -c%s "$1"; }
check_key() {
  [[ "$KEY" == *"-$VERSION-"* || "$KEY" == *"_${VERSION}_"* ]] || { echo "file name $KEY does not carry version $VERSION" >&2; exit 1; }
  [[ "$KEY" =~ ^[A-Za-z0-9._-]+$ ]] || { echo "unexpected characters in file name $KEY" >&2; exit 1; }
  # The worker ignores files whose name does not match this (guards against another product's file in its bucket).
  echo "$KEY" | grep -qiE "$NAME_RE" || { echo "file name $KEY must contain '$NAME_RE' or the worker will not serve it" >&2; exit 1; }
}
if (( FEED_ONLY )); then
  [[ "$FEED" == notify ]] || { echo "--feed-only is for an app with a notify-only update feed (voltrus-tools)" >&2; exit 1; }
  [[ -z "$RUN" && -z "$SRC" ]] || { echo "--feed-only uploads nothing: give no --run or path" >&2; exit 1; }
fi

# ---- find the DMG (--feed-only: the published one, read from D1 below) -------------------------------------------
KEY=""; SIZE=0; FILES_DIR=""
if (( FEED_ONLY )); then
  :
elif [[ -n "$RUN" ]]; then
  step "downloading the artifacts of run $RUN"
  patterns=( --pattern "$APP-macos-*" )
  # Modbus Poll's Windows build has its own version and its own GitHub release (release.yml windows-release).
  [[ "$APP" != modbus-poll ]] && patterns+=( --pattern "$APP-windows-*" )
  [[ "$APP" == voltrus-tools ]] && patterns+=( --pattern "$APP-linux-*" )
  gh run download "$RUN" -R "$REPO" "${patterns[@]}" -D "$TMP/artifact"
  FILES_DIR="$TMP/artifact"
elif [[ -d "$SRC" ]]; then
  FILES_DIR="$SRC"
elif [[ -z "$SRC" ]]; then
  DMGS=( "$ROOT/build/$APP/dmg/"*"-$VERSION-universal.dmg" )
  [[ -f "${DMGS[0]}" ]] || { echo "no local build/$APP/dmg/*-$VERSION-universal.dmg; pass --run <id> or a path" >&2; exit 1; }
  SRC="${DMGS[0]}"
fi
if [[ -n "$FILES_DIR" ]]; then
  DMGS=(); while IFS= read -r f; do DMGS+=( "$f" ); done < <(find "$FILES_DIR" -name '*.dmg' -not -path '*/smoke/*')
  [[ ${#DMGS[@]} -eq 1 ]] || { echo "expected one .dmg in ${RUN:+run }${RUN:-$FILES_DIR}, found ${#DMGS[@]} (was the run started with dmg=true for $APP?)" >&2; exit 1; }
  SRC="${DMGS[0]}"
fi
if (( ! FEED_ONLY )); then
  [[ -f "$SRC" && "$SRC" == *.dmg ]] || { echo "not a .dmg file: $SRC" >&2; exit 1; }
  KEY="$(basename "$SRC")"; KEY="${KEY// /_}"
  check_key
  SIZE="$(size_of "$SRC")"
fi

# ---- Windows and Linux files ---------------------------------------------------------------------------------------
# Each entry: platform|file name|content type|notify-only update row (1) or not (0)|path
EXTRA=()
if [[ -n "$FILES_DIR" && "$APP" != modbus-poll ]]; then
  STEM="$(printf '%s' "$PRODUCT" | sed -E 's/[^A-Za-z0-9]+/-/g; s/^-+|-+$//g')"
  NOTIFY=0; [[ "$FEED" == notify ]] && NOTIFY=1
  specs=(
    "windows-x86_64|$STEM-$VERSION-windows-x64-setup.exe|application/vnd.microsoft.portable-executable|$NOTIFY"
    "windows-x86_64-portable|$STEM-$VERSION-windows-x64-portable.zip|application/zip|0"
    "windows-aarch64|$STEM-$VERSION-windows-arm64-setup.exe|application/vnd.microsoft.portable-executable|$NOTIFY"
    "windows-aarch64-portable|$STEM-$VERSION-windows-arm64-portable.zip|application/zip|0"
  )
  [[ "$APP" == voltrus-tools ]] && specs+=( "linux-x86_64|$STEM-$VERSION-linux-x86_64.AppImage|application/vnd.appimage|1" )
  for spec in "${specs[@]}"; do
    IFS='|' read -r _ name _ _ <<< "$spec"
    found=(); while IFS= read -r f; do found+=( "$f" ); done < <(find "$FILES_DIR" -name "$name" -not -path '*/smoke/*')
    [[ ${#found[@]} -le 1 ]] || { echo "more than one $name under $FILES_DIR" >&2; exit 1; }
    if [[ ${#found[@]} -eq 1 ]]; then EXTRA+=( "$spec|${found[0]}" ); fi
  done
  # Anything else that looks like a download is a naming mistake, not something to leave out quietly.
  while IFS= read -r f; do
    n="$(basename "$f")"
    printf '%s\n' ${EXTRA[@]+"${EXTRA[@]}"} | grep -qF "|$n|" || { echo "unexpected file $n under $FILES_DIR (see the names in this script's header)" >&2; exit 1; }
  done < <(find "$FILES_DIR" \( -name '*.exe' -o -name '*.zip' -o -name '*.AppImage' \) -not -path '*/smoke/*')
fi
for e in ${EXTRA[@]+"${EXTRA[@]}"}; do
  IFS='|' read -r platform name _ _ path <<< "$e"
  KEY="$name" check_key
  echo "    $platform: $name ($(size_of "$path") bytes)"
done

# ---- checksums ----------------------------------------------------------------------------------------------------
SUMS=()
add_sum() { # <published name> <path>
  local sum; sum="$(sha256_of "$2")"
  [[ "$sum" =~ ^[0-9a-f]{64}$ ]] || { echo "no SHA-256 for $2" >&2; exit 1; }
  printf '%s  %s\n' "$sum" "$1" > "$TMP/$1.sha256"
  SUMS+=( "$1.sha256" )
  echo "    sha256 $sum  $1"
}
(( FEED_ONLY )) || add_sum "$KEY" "$SRC"
for e in ${EXTRA[@]+"${EXTRA[@]}"}; do
  IFS='|' read -r _ name _ _ path <<< "$e"
  add_sum "$name" "$path"
done

# ---- update package (apps that update themselves) -------------------------------------------------------------
UPD=""; UKEY=""; USIG=""; USIZE=0
if [[ -f "$ROOT/apps/$APP/src-tauri/tauri.updater.conf.json" ]]; then
  UPD="${SRC%.dmg}.app.tar.gz"
  [[ -f "$UPD" && -s "$UPD.sig" ]] || { echo "$PRODUCT updates itself, but $(basename "$UPD") and its .sig are not next to the DMG (build with release.yml, which signs it)" >&2; exit 1; }
  UKEY="$(basename "$UPD")"; UKEY="${UKEY// /_}"
  [[ "$UKEY" =~ ^[A-Za-z0-9._-]+$ ]] || { echo "unexpected characters in file name $UKEY" >&2; exit 1; }
  USIG="$(tr -d '\n' < "$UPD.sig")"
  [[ "$USIG" =~ ^[A-Za-z0-9+/=]+$ ]] || { echo "$UPD.sig is not a base64 minisign signature" >&2; exit 1; }
  USIZE="$(size_of "$UPD")"
  if [[ "$(uname)" == Darwin ]]; then
    step "checking the app inside the update package"
    mkdir -p "$TMP/upd" && tar -xzf "$UPD" -C "$TMP/upd"
    xcrun stapler validate "$TMP/upd/"*.app
    spctl --assess --type execute --verbose=2 "$TMP/upd/"*.app
  fi
fi

if (( FEED_ONLY )); then
  :
elif [[ "$(uname)" == Darwin ]]; then
  step "checking notarization"
  xcrun stapler validate "$SRC"
  spctl --assess --type open --context context:primary-signature --verbose=2 "$SRC"
else
  echo "!! not on macOS: skipping the stapler/Gatekeeper check of the DMG" >&2
fi

# ---- wrangler -------------------------------------------------------------------------------------------------
CONF="$TMP/wrangler.toml"
cat > "$CONF" <<EOF
name = "publish-direct"
account_id = "$ACCOUNT_ID"
compatibility_date = "2024-01-01"

[[d1_databases]]
binding = "DB"
database_name = "$DB"
database_id = "$DB_ID"

[[r2_buckets]]
binding = "BUCKET"
bucket_name = "$BUCKET"
EOF
export CLOUDFLARE_ACCOUNT_ID="$ACCOUNT_ID"
read -r -a WRANGLER <<< "${WRANGLER:-npx --yes wrangler}"
wr() { "${WRANGLER[@]}" "$@" -c "$CONF"; }
d1_value() { # first column of the first row of a SELECT, empty when there is none
  wr d1 execute "$DB" --remote --json --command "$1" \
    | python3 -c 'import json,sys; r=json.load(sys.stdin)[0]["results"]; v=next(iter(r[0].values()), None) if r else None; print("" if v is None else v)'
}

# ---- build number: reuse the row of this version, else the next free one ---------------------------------------------
if (( FEED_ONLY )); then
  # The version must be published already: its build number and its DMG row.
  BUILD="$(d1_value "SELECT version FROM releases WHERE short_version_string = '$VERSION' LIMIT 1")"
  [[ -n "$BUILD" ]] || { echo "$PRODUCT $VERSION is not published in $DB; publish it first (without --feed-only)" >&2; exit 1; }
  KEY="$(d1_value "SELECT r2_key FROM release_files WHERE version = $BUILD AND platform = 'darwin-aarch64' LIMIT 1")"
  SIZE="$(d1_value "SELECT size FROM release_files WHERE version = $BUILD AND platform = 'darwin-aarch64' LIMIT 1")"
  [[ -n "$KEY" && "$SIZE" =~ ^[0-9]+$ ]] || { echo "$PRODUCT $VERSION (build $BUILD) has no darwin-aarch64 DMG row in $DB" >&2; exit 1; }
  check_key
elif (( DRY )); then
  BUILD="<next build number>"
else
  BUILD="$(d1_value "SELECT version FROM releases WHERE short_version_string = '$VERSION' LIMIT 1")"
  if [[ -z "$BUILD" ]]; then
    MAX="$(d1_value "SELECT MAX(v) FROM (SELECT version AS v FROM releases UNION ALL SELECT version AS v FROM release_files)")"
    BUILD="$(( ${MAX:-0} + 1 ))"
  fi
fi

# sed, not ${1//\'/...}: bash 5.2+ keeps the backslashes of that replacement inside double quotes.
esc() { printf '%s' "$1" | sed "s/'/''/g"; }
URL="$BASE/releases/$KEY"
PUB_DATE="$(date -u +%Y-%m-%dT%H:%M:%S.000Z)"
SQL="$TMP/publish.sql"
: > "$SQL"
(( FEED_ONLY )) || cat > "$SQL" <<EOF
INSERT INTO releases (version, short_version_string, title, description, enclosure_url, ed_signature, length, pub_date)
VALUES ($BUILD, '$VERSION', '$(esc "$PRODUCT $VERSION")', '$(esc "$NOTES")', '$(esc "$URL")', 'unsigned', $SIZE, '$PUB_DATE')
ON CONFLICT(version) DO UPDATE SET short_version_string = excluded.short_version_string, title = excluded.title,
  description = excluded.description, enclosure_url = excluded.enclosure_url, ed_signature = excluded.ed_signature,
  length = excluded.length, pub_date = excluded.pub_date;
DELETE FROM release_files WHERE version = $BUILD AND platform IN ('darwin-aarch64', 'darwin-x86_64');
INSERT INTO release_files (version, platform, filename, r2_key, size) VALUES ($BUILD, 'darwin-aarch64', '$(esc "$KEY")', '$(esc "$KEY")', $SIZE);
INSERT INTO release_files (version, platform, filename, r2_key, size) VALUES ($BUILD, 'darwin-x86_64', '$(esc "$KEY")', '$(esc "$KEY")', $SIZE);
EOF
if [[ -n "$UPD" ]]; then
  # One universal package for both architectures, like the DMG.
  cat >> "$SQL" <<EOF
DELETE FROM release_files WHERE version = $BUILD AND platform IN ('darwin-aarch64-update', 'darwin-x86_64-update');
INSERT INTO release_files (version, platform, filename, r2_key, size, signature) VALUES ($BUILD, 'darwin-aarch64-update', '$(esc "$UKEY")', '$(esc "$UKEY")', $USIZE, '$USIG');
INSERT INTO release_files (version, platform, filename, r2_key, size, signature) VALUES ($BUILD, 'darwin-x86_64-update', '$(esc "$UKEY")', '$(esc "$UKEY")', $USIZE, '$USIG');
EOF
fi
if [[ "$FEED" == notify ]]; then
  # Notify-only feed rows: the DMG, no signature (nothing can install it; the app links to /latest).
  cat >> "$SQL" <<EOF
DELETE FROM release_files WHERE version = $BUILD AND platform IN ('darwin-aarch64-update', 'darwin-x86_64-update');
INSERT INTO release_files (version, platform, filename, r2_key, size, signature) VALUES ($BUILD, 'darwin-aarch64-update', '$(esc "$KEY")', '$(esc "$KEY")', $SIZE, NULL);
INSERT INTO release_files (version, platform, filename, r2_key, size, signature) VALUES ($BUILD, 'darwin-x86_64-update', '$(esc "$KEY")', '$(esc "$KEY")', $SIZE, NULL);
EOF
fi

for e in ${EXTRA[@]+"${EXTRA[@]}"}; do
  IFS='|' read -r platform name _ notify path <<< "$e"
  esize="$(size_of "$path")"
  cat >> "$SQL" <<EOF
DELETE FROM release_files WHERE version = $BUILD AND platform = '$platform';
INSERT INTO release_files (version, platform, filename, r2_key, size) VALUES ($BUILD, '$platform', '$(esc "$name")', '$(esc "$name")', $esize);
EOF
  if [[ "$notify" == 1 ]]; then
    cat >> "$SQL" <<EOF
DELETE FROM release_files WHERE version = $BUILD AND platform = '$platform-update';
INSERT INTO release_files (version, platform, filename, r2_key, size, signature) VALUES ($BUILD, '$platform-update', '$(esc "$name")', '$(esc "$name")', $esize, NULL);
EOF
  fi
done

if (( DRY && FEED_ONLY )); then
  echo "dry run: $PRODUCT $VERSION feed rows only (build $BUILD, $KEY)"
  echo "+ wrangler d1 execute $DB --remote --file publish.sql:"
  cat "$SQL"
  exit 0
fi
if (( DRY )); then
  echo "dry run: $PRODUCT $VERSION, $SRC ($SIZE bytes)"
  echo "+ wrangler r2 object put $BUCKET/$KEY --file $SRC --content-type application/x-apple-diskimage --remote"
  [[ -z "$UPD" ]] || echo "+ wrangler r2 object put $BUCKET/$UKEY --file $UPD --content-type application/gzip --remote"
  for e in ${EXTRA[@]+"${EXTRA[@]}"}; do
    IFS='|' read -r _ name ctype _ path <<< "$e"
    echo "+ wrangler r2 object put $BUCKET/$name --file $path --content-type $ctype --remote"
  done
  for s in "${SUMS[@]}"; do
    echo "+ wrangler r2 object put $BUCKET/$s --file $TMP/$s --content-type text/plain --remote"
  done
  echo "+ wrangler d1 execute $DB --remote --file publish.sql:"
  cat "$SQL"
  if (( CONSOLE )); then bun "$ROOT/scripts/release/console.ts" publish "$APP" "$VERSION" --dry-run; fi
  exit 0
fi

if (( ! FEED_ONLY )); then
  step "uploading $KEY to R2 bucket $BUCKET"
  wr r2 object put "$BUCKET/$KEY" --file "$SRC" --content-type application/x-apple-diskimage --remote
fi
for e in ${EXTRA[@]+"${EXTRA[@]}"}; do
  IFS='|' read -r _ name ctype _ path <<< "$e"
  step "uploading $name to R2 bucket $BUCKET"
  wr r2 object put "$BUCKET/$name" --file "$path" --content-type "$ctype" --remote
done
for s in ${SUMS[@]+"${SUMS[@]}"}; do
  step "uploading $s to R2 bucket $BUCKET"
  wr r2 object put "$BUCKET/$s" --file "$TMP/$s" --content-type text/plain --remote
done
if [[ -n "$UPD" ]]; then
  step "uploading $UKEY to R2 bucket $BUCKET"
  wr r2 object put "$BUCKET/$UKEY" --file "$UPD" --content-type application/gzip --remote
fi

step "recording $PRODUCT $VERSION (build $BUILD) in D1 $DB"
wr d1 execute "$DB" --remote --file "$SQL"

# ---- check what the public sees ---------------------------------------------------------------------------------
if (( ! FEED_ONLY )); then
  step "checking $BASE/latest"
  LOCATION="$(curl -s -o /dev/null -w '%{redirect_url}' "$BASE/latest?channel=direct")"
  echo "    /latest -> ${LOCATION:-(no redirect)}"
  if [[ "$LOCATION" != "$URL" ]]; then
    echo "!! /latest does not point at the new file yet; compare with a newer semver already in the bucket, or the worker may be cached" >&2
    exit 1
  fi
fi
if [[ -n "$UPD" ]]; then
  step "checking the update feed"
  for arch in aarch64 x86_64; do
    FEED="$(curl -s "$BASE/update/darwin/$arch/0.0.0")"
    echo "$FEED" | python3 -c '
import json, sys
f = json.load(sys.stdin)
want_version, want_url, want_sig = sys.argv[1:4]
assert f.get("version") == want_version, ("feed offers", f.get("version"), "expected", want_version)
assert f.get("url") == want_url, ("feed url", f.get("url"), "expected", want_url)
assert f.get("signature") == want_sig, "feed signature differs from the .sig"
' "$VERSION" "$BASE/releases/$UKEY" "$USIG" || { echo "!! /update/darwin/$arch does not offer $UKEY yet" >&2; exit 1; }
    echo "    /update/darwin/$arch -> $VERSION ($UKEY)"
  done
fi
if [[ "$FEED" == notify ]]; then
  # A caller on 0.0.1 is offered the newest notify row: this version, or one already newer.
  step "checking the notify-only update feed"
  for arch in aarch64 x86_64; do
    FEED_JSON="$(curl -s "$BASE/update/darwin/$arch/0.0.1")"
    echo "    /update/darwin/$arch/0.0.1 -> ${FEED_JSON:-(204, nothing)}"
    echo "$FEED_JSON" | python3 -c '
import json, sys
f = json.load(sys.stdin)
version, latest = sys.argv[1:3]
parse = lambda v: tuple(map(int, v.split(".")))
assert parse(f.get("version", "0.0.0")) >= parse(version), ("feed offers", f.get("version"), "expected at least", version)
assert f.get("url") == latest, ("feed url", f.get("url"), "expected", latest)
assert "signature" not in f, "a notify-only answer has no signature"
' "$VERSION" "$BASE/latest" || { echo "!! /update/darwin/$arch does not announce $VERSION (is the worker deployed with notifyOnly?)" >&2; exit 1; }
  done
fi
for e in ${EXTRA[@]+"${EXTRA[@]}"}; do
  IFS='|' read -r platform name _ notify _ <<< "$e"
  LOCATION="$(curl -s -o /dev/null -w '%{redirect_url}' "$BASE/latest?platform=$platform")"
  echo "    /latest?platform=$platform -> ${LOCATION:-(no redirect)}"
  [[ "$LOCATION" == "$BASE/releases/$name" ]] || { echo "!! /latest?platform=$platform does not point at $name" >&2; exit 1; }
  if [[ "$notify" == 1 ]]; then
    target="${platform%%-*}"; arch="${platform#*-}"
    FEED_JSON="$(curl -s "$BASE/update/$target/$arch/0.0.1")"
    echo "    /update/$target/$arch/0.0.1 -> ${FEED_JSON:-(204, nothing)}"
    echo "$FEED_JSON" | python3 -c '
import json, sys
f = json.load(sys.stdin)
parse = lambda v: tuple(map(int, v.split(".")))
assert parse(f.get("version", "0.0.0")) >= parse(sys.argv[1]), ("feed offers", f.get("version"), "expected at least", sys.argv[1])
assert "signature" not in f, "a notify-only answer has no signature"
' "$VERSION" || { echo "!! /update/$target/$arch does not announce $VERSION (is the worker deployed with the Windows and Linux feeds?)" >&2; exit 1; }
  fi
done
if (( FEED_ONLY )); then
  echo "feed rows written: $PRODUCT $VERSION (build $BUILD, $KEY)"
  exit 0
fi
echo "published: $BASE/latest -> $KEY"
if (( CONSOLE )); then
  step "recording $PRODUCT $VERSION in the Voltrus console"
  bun "$ROOT/scripts/release/console.ts" publish "$APP" "$VERSION"
fi
