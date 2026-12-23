#!/usr/bin/env bash
# Archive the iOS app (Release) and export it: Ad Hoc for a device test, or
# App Store for TestFlight. Run it from apple/ (`cd apple && ../scripts/ios-archive.sh …`):
# the App Store Compliance guard then scans the app, not the server crates
# (docs/RELEASING.md, "iOS archive").
# Usage: scripts/ios-archive.sh adhoc [--install <UDID>] | appstore | --help
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/ios-lib.sh
. "$root/scripts/ios-lib.sh"
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"

apple="$root/apple"
out="$apple/build/archive"
fail() { echo "error: $*" >&2; exit 1; }

# The team, from the untracked apple/Local.xcconfig (Local.xcconfig.example).
team="$(sed -nE 's/^[[:space:]]*DEVELOPMENT_TEAM[[:space:]]*=[[:space:]]*([A-Z0-9]+).*/\1/p' "$apple/Local.xcconfig" 2>/dev/null | head -1)"

usage() {
  cat <<'EOF'
Usage: scripts/ios-archive.sh adhoc [--install <UDID>] | appstore | --help

  adhoc     Release archive exported for the devices of the team's Ad Hoc profile
            (APNs production, as TestFlight); --install puts it on that iPhone
            (`xcrun devicectl list devices` gives the UDID)
  appstore  Release archive exported for App Store Connect (TestFlight)

Output: apple/build/archive/Barking.xcarchive and apple/build/archive/<method>/Barking.ipa
EOF
}

method=""
device=""
case "${1:-}" in
  adhoc) method="release-testing"; shift
    if [ "${1:-}" = "--install" ]; then device="${2:-}"; [ -n "$device" ] || fail "--install needs a UDID"; fi ;;
  appstore) method="app-store-connect" ;;
  -h|--help) usage; exit 0 ;;
  *) usage >&2; exit 2 ;;
esac
[ -n "$team" ] || fail "no DEVELOPMENT_TEAM in apple/Local.xcconfig"

"$root/scripts/build-xcframework.sh" --release

mkdir -p "$out"
xcodebuild -project "$apple/Barking.xcodeproj" -scheme Barking -configuration Release \
  -destination 'generic/platform=iOS' -allowProvisioningUpdates \
  -archivePath "$out/Barking.xcarchive" archive

plist="$out/$method.plist"
cat > "$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>method</key><string>$method</string>
<key>teamID</key><string>$team</string>
<key>signingStyle</key><string>automatic</string>
</dict></plist>
EOF
rm -rf "${out:?}/$method"
xcodebuild -exportArchive -archivePath "$out/Barking.xcarchive" -exportOptionsPlist "$plist" \
  -exportPath "$out/$method" -allowProvisioningUpdates

# The extension must carry the filtering entitlement (docs/RELEASING.md,
# Notification filtering), and the app the production APNs environment.
check="$(mktemp -d)"
trap 'rm -rf "$check"' EXIT
unzip -q "$out/$method/Barking.ipa" -d "$check"
entitlements() { # BUNDLE; codesign's messages are shown only if it fails
  codesign -d --entitlements :- "$check/$1" 2>"$check/codesign.log" \
    || { cat "$check/codesign.log" >&2; fail "cannot read the entitlements of $1"; }
}
signed="$(entitlements Payload/Barking.app)"
grep -q "<string>production</string>" <<<"$signed" \
  || fail "the app is not signed for the production APNs environment"
signed="$(entitlements Payload/Barking.app/PlugIns/NotificationService.appex)"
grep -q "usernotifications.filtering" <<<"$signed" || fail "NotificationService lacks the filtering entitlement"
# Without a Klipy key the app ships with GIFs, stickers, clips and memes
# unavailable: an App Store export must carry one (docs/RELEASING.md, Klipy key).
if ! app_has_media_key "$check/Payload/Barking.app/Info.plist"; then
  [ "$method" = "app-store-connect" ] && fail "no Klipy key in the app: set BARKING_KLIPY_KEY in apple/Local.xcconfig"
  echo "warning: no Klipy key in the app, media are unavailable in this build" >&2
fi
echo "Exported: $out/$method/Barking.ipa"

if [ -n "$device" ]; then
  xcrun devicectl device install app --device "$device" "$out/$method/Barking.ipa"
fi
