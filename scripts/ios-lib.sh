#!/usr/bin/env bash
# Checks of an exported iOS app, sourced by scripts/ios-archive.sh and its
# tests (scripts/tests/ci-scripts.sh). Compatible with bash 3.2 (macOS).

# app_has_media_key <Info.plist>: whether the app carries a Klipy key
# (`BarkingKlipyKey`, from the build setting BARKING_KLIPY_KEY). Without one
# the app ships with GIFs, stickers, clips and memes unavailable. Blank, or the
# unexpanded `$(BARKING_KLIPY_KEY)`, counts as none. Reads binary and XML
# plists. Never prints the key.
app_has_media_key() {
  [ -f "$1" ] || return 1
  python3 -I - "$1" <<'PY'
import plistlib, sys
try:
    with open(sys.argv[1], "rb") as f:
        key = plistlib.load(f).get("BarkingKlipyKey", "")
except Exception:
    sys.exit(1)
key = key.strip() if isinstance(key, str) else ""
sys.exit(0 if key and not key.startswith("$(") else 1)
PY
}
