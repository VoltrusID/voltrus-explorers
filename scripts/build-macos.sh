#!/bin/bash
# Universal macOS build of one app, signed for either the Mac App Store or direct download.
#
#   scripts/build-macos.sh <app> appstore [--upload]   # .pkg for App Store Connect (validated, or uploaded)
#   scripts/build-macos.sh <app> dmg [--notarize]      # Developer ID .dmg (optionally notarized + stapled)
#   scripts/build-macos.sh <app> unsigned              # compile + bundle only (CI on pull requests)
#
# <app> is a directory under apps/ (e.g. modbus-poll). Output goes to build/<app>/<mode>/.
#
# Signing identities come from the keychain search list (CI imports them into a temporary keychain).
#   appstore: "Apple Distribution" + "3rd Party Mac Developer Installer", and MAS_PROFILE = path to a
#             MAC_APP_STORE provisioning profile for the app's bundle id (scripts/asc-profile.py).
#   dmg:      "Developer ID Application". Apps with a `license` feature (Serial Monitor, BLE Inspector) are built with it.
#             Apps with src-tauri/tauri.updater.conf.json and an `updater` feature (CAN Explorer) update themselves:
#             built with `--features updater` and that config merged in, signed with src-tauri/entitlements.dmg.plist
#             when it exists (no App Sandbox: a sandboxed app cannot replace its own bundle), and, after notarization,
#             the stapled app is packed as <Name>-<version>-universal.app.tar.gz and signed for the Tauri updater
#             (minisign key in TAURI_SIGNING_PRIVATE_KEY [+ _PASSWORD]; required with --notarize). See docs/updates.md.
# --upload, --notarize and the App Store validation (when ASC_KEY_ID is set) use the App Store Connect API key:
# ASC_KEY_ID, ASC_ISSUER_ID, ASC_KEY_PATH.
# BUILD_NUMBER (CFBundleVersion) defaults to the Unix time, the scheme the existing App Store builds use.
set -euo pipefail

APP="${1:?usage: $0 <app> appstore|dmg|unsigned [--upload|--notarize]}"
MODE="${2:?usage: $0 <app> appstore|dmg|unsigned [--upload|--notarize]}"
FLAG="${3:-}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="$ROOT/apps/$APP"
CONF="$APP_DIR/src-tauri/tauri.conf.json"
[[ -f "$CONF" ]] || { echo "no such app: $APP" >&2; exit 1; }
case "$MODE/$FLAG" in
  appstore/|appstore/--upload|dmg/|dmg/--notarize|unsigned/) ;;
  *) echo "invalid mode/flag: $MODE $FLAG" >&2; exit 1 ;;
esac

conf() { python3 -c "import json,sys; print(json.load(open(sys.argv[1]))$1)" "$CONF"; }
PRODUCT="$(conf "['productName']")"
BUNDLE_ID="$(conf "['identifier']")"
# An App Store build with its own bundle id (S7 Explorer, whose first App Store record was removed): the identifier
# comes from src-tauri/tauri.appstore.conf.json, merged into the appstore build only.
APPSTORE_CONF="$APP_DIR/src-tauri/tauri.appstore.conf.json"
if [[ "$MODE" == appstore && -f "$APPSTORE_CONF" ]]; then
  BUNDLE_ID="$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['identifier'])" "$APPSTORE_CONF")"
fi
VERSION="$(conf "['version']")"
BUILD_NUMBER="${BUILD_NUMBER:-$(date +%s)}"
OUT="$ROOT/build/$APP/$MODE"
NAME="${PRODUCT// /}-$VERSION"

identity() { # SHA-1 of the first valid identity whose name contains $1 ($2: optional -p policy)
  security find-identity -v ${2:+-p "$2"} | awk -v n="$1" 'index($0, n) { print $2; exit }'
}
identity_name() { # full name of that identity (productbuild wants a name, not a hash)
  security find-identity -v | awk -F'"' -v n="$1" 'index($0, n) { print $2; exit }'
}

echo "==> $PRODUCT $VERSION ($BUILD_NUMBER), $MODE"
rm -rf "$OUT" && mkdir -p "$OUT"
# Pro is sold by the App Store build (StoreKit, `store`) and by the direct-download DMG of an app that declares the
# `license` feature (licence key bought in the Voltrus console, see docs/release.md). Source, CI and the DMG of every
# other app have everything unlocked.
FEATURES=()
DMG_FEATURES=""
UPDATER=0
ENTITLEMENTS="$APP_DIR/src-tauri/entitlements.plist"
if [[ "$MODE" == appstore ]]; then
  # Never the updater: the App Store forbids apps that update themselves.
  FEATURES=(--features store)
  if [[ -f "$APPSTORE_CONF" ]]; then FEATURES+=(--config src-tauri/tauri.appstore.conf.json); fi
elif [[ "$MODE" == dmg ]]; then
  if grep -q '^license = ' "$APP_DIR/src-tauri/Cargo.toml"; then DMG_FEATURES="license"; fi
  if [[ -f "$APP_DIR/src-tauri/tauri.updater.conf.json" ]] && grep -q '^updater = ' "$APP_DIR/src-tauri/Cargo.toml"; then
    UPDATER=1
    DMG_FEATURES="${DMG_FEATURES:+$DMG_FEATURES,}updater"
    FEATURES=(--config src-tauri/tauri.updater.conf.json)
    if [[ -f "$APP_DIR/src-tauri/entitlements.dmg.plist" ]]; then ENTITLEMENTS="$APP_DIR/src-tauri/entitlements.dmg.plist"; fi
    if [[ "$FLAG" == --notarize && -z "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
      echo "TAURI_SIGNING_PRIVATE_KEY is not set: the update package of $PRODUCT cannot be signed" >&2; exit 1
    fi
  fi
  if [[ -n "$DMG_FEATURES" ]]; then FEATURES+=(--features "$DMG_FEATURES"); fi
fi
# ${a[@]+...}: macOS /bin/bash 3.2 treats an empty array as unbound under `set -u`.
( cd "$APP_DIR" && bun run tauri build --target universal-apple-darwin --bundles app --ci ${FEATURES[@]+"${FEATURES[@]}"} )
cp -R "$ROOT/target/universal-apple-darwin/release/bundle/macos/$PRODUCT.app" "$OUT/"
BUNDLE="$OUT/$PRODUCT.app"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD_NUMBER" "$BUNDLE/Contents/Info.plist"
ARCHS="$(lipo -archs "$BUNDLE/Contents/MacOS/"*)"
[[ "$ARCHS" == *x86_64* && "$ARCHS" == *arm64* ]] || { echo "not a universal binary: $ARCHS" >&2; exit 1; }

case "$MODE" in
unsigned)
  echo "==> $BUNDLE"
  ;;

appstore)
  : "${MAS_PROFILE:?MAS_PROFILE must point to a MAC_APP_STORE provisioning profile}"
  APP_ID="$(identity "Apple Distribution" codesigning)"
  PKG_ID="$(identity_name "3rd Party Mac Developer Installer")"
  [[ -n "$APP_ID" && -n "$PKG_ID" ]] || { echo "Apple Distribution / Mac Installer identity missing" >&2; exit 1; }

  # macOS codesign does not take entitlements from the profile: application-identifier and team-identifier
  # must be declared and match the profile exactly, or App Store Connect rejects the build (error 90886).
  PROFILE_PLIST="$OUT/profile.plist"
  security cms -D -i "$MAS_PROFILE" > "$PROFILE_PLIST"
  AID="$(/usr/libexec/PlistBuddy -c "Print :Entitlements:com.apple.application-identifier" "$PROFILE_PLIST")"
  TEAM="$(/usr/libexec/PlistBuddy -c "Print :Entitlements:com.apple.developer.team-identifier" "$PROFILE_PLIST")"
  [[ "$AID" == "$TEAM.$BUNDLE_ID" ]] || { echo "profile is for $AID, expected $TEAM.$BUNDLE_ID" >&2; exit 1; }
  ENT="$OUT/entitlements-appstore.plist"
  cp "$APP_DIR/src-tauri/entitlements.plist" "$ENT"
  /usr/libexec/PlistBuddy -c "Add :com.apple.application-identifier string $AID" "$ENT"
  /usr/libexec/PlistBuddy -c "Add :com.apple.developer.team-identifier string $TEAM" "$ENT"

  cp "$MAS_PROFILE" "$BUNDLE/Contents/embedded.provisionprofile"
  xattr -cr "$BUNDLE"
  codesign --force --options runtime --timestamp --entitlements "$ENT" --sign "$APP_ID" "$BUNDLE"
  codesign --verify --strict --verbose=2 "$BUNDLE"
  PKG="$OUT/$NAME.pkg"
  productbuild --component "$BUNDLE" /Applications --sign "$PKG_ID" "$PKG"
  echo "==> $PKG"
  # altool reads the key from ~/.appstoreconnect/private_keys/AuthKey_<id>.p8
  if [[ "$FLAG" == --upload ]]; then
    xcrun altool --upload-app --type macos --file "$PKG" --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
  elif [[ -n "${ASC_KEY_ID:-}" ]]; then
    xcrun altool --validate-app --type macos --file "$PKG" --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
  fi
  ;;

dmg)
  APP_ID="$(identity "Developer ID Application" codesigning)"
  [[ -n "$APP_ID" ]] || { echo "Developer ID Application identity missing" >&2; exit 1; }
  xattr -cr "$BUNDLE"
  codesign --force --options runtime --timestamp --entitlements "$ENTITLEMENTS" --sign "$APP_ID" "$BUNDLE"
  codesign --verify --strict --verbose=2 "$BUNDLE"
  DMG="$OUT/$NAME-universal.dmg"
  STAGING="$(mktemp -d)"
  cp -R "$BUNDLE" "$STAGING/"
  ln -s /Applications "$STAGING/Applications"
  # hdiutil sizes the image from -srcfolder and sometimes guesses too small for a large binary ("No space left on
  # device" inside the new volume): give it the folder size plus 20% and 20 MB.
  dmg_mb=$(( $(du -sm "$STAGING" | cut -f1) * 12 / 10 + 20 ))
  hdiutil create -volname "$PRODUCT" -srcfolder "$STAGING" -size "${dmg_mb}m" -ov -format UDZO "$DMG"
  rm -rf "$STAGING"
  codesign --force --timestamp --sign "$APP_ID" "$DMG"
  if [[ "$FLAG" == --notarize ]]; then
    xcrun notarytool submit "$DMG" --key "$ASC_KEY_PATH" --key-id "$ASC_KEY_ID" --issuer "$ASC_ISSUER_ID" --wait
    xcrun stapler staple "$DMG"
    spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
  fi
  echo "==> $DMG"
  if (( UPDATER )); then
    # The DMG's notarization covers the app inside it; staple the ticket to the bundle too, so an update installed
    # offline opens without asking Apple. The bundle is otherwise byte for byte the one in the DMG.
    if [[ "$FLAG" == --notarize ]]; then
      xcrun stapler staple "$BUNDLE"
      spctl --assess --type execute --verbose=2 "$BUNDLE"
    fi
    UPD="$OUT/$NAME-universal.app.tar.gz"
    # The Tauri updater drops the first path component and expects the .app at the top. No AppleDouble files.
    COPYFILE_DISABLE=1 tar -czf "$UPD" -C "$OUT" "$PRODUCT.app"
    if [[ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]]; then
      ( cd "$APP_DIR" && bun run tauri signer sign "$UPD" ) >/dev/null
      [[ -s "$UPD.sig" ]] || { echo "signing $UPD failed" >&2; exit 1; }
      echo "==> $UPD (+ .sig)"
    else
      echo "==> $UPD (unsigned: TAURI_SIGNING_PRIVATE_KEY is not set, the updater would refuse it)"
    fi
  fi
  ;;
esac
