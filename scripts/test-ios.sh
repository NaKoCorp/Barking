#!/usr/bin/env bash
# Build the iOS app once, then run each test plan without rebuilding.
# Usage: scripts/test-ios.sh build|unit [Class...]|ui [Class...]|tour [en|fr|ax3]|all|cleanup|--help
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"

apple="$root/apple"
derived="$apple/build/DerivedData"
xcfw="$root/target/apple/BarkingFFI.xcframework"
sim_name="${BARKING_SIM:-Barking iPhone}"

fail() { echo "error: $*" >&2; exit 1; }

usage() {
  cat <<'EOF'
Usage: scripts/test-ios.sh build|unit [Classe...]|ui [Classe...]|tour [en|fr|ax3]|all|cleanup|--help

  build   xcodegen and XCFramework if stale, then build-for-testing
  unit    plan Unit (BarkingTests), optionally restricted to the given classes
  ui      plan UI (BarkingUITests); full run on BARKING_UI_WORKERS clones (default 3),
          restricted to the given classes on the booted simulator alone (as with
          BARKING_UI_WORKERS=1); result in apple/build/ui.xcresult
  tour    TourUITests with BARKING_TOUR=1 (en, fr or ax3), result in apple/build/tour-<lang>.xcresult
  all     build, unit, ui, tour en
  cleanup shut down and delete the BARKING_SIM simulator (and those whose
          iOS runtime is gone)

  The simulator (BARKING_SIM, default "Barking iPhone") always runs the newest
  installed iOS: one on an older runtime is deleted and recreated. A simulator
  booted by the script is shut down when it ends; BARKING_SIM_KEEP=1 keeps it.

  BARKING_TEST_RETRIES=n reruns a failed test up to n more times (unit, ui
  and tour; CI sets 1). BARKING_UI_RETRIES, its former name, still works.

Règle pour les agents.
Pendant un lot :
- Rust : cargo nextest run -p <crate> sur la crate touchée, profil par défaut ;
- iOS : scripts/test-ios.sh build, puis scripts/test-ios.sh unit <Classes touchées> et scripts/test-ios.sh ui <Classes touchées> ;
- en fin de lot, une seule fois : scripts/check.sh --full et scripts/test-ios.sh all ;
- tâche finie : BARKING_SIM=<le tien> scripts/test-ios.sh cleanup.
EOF
}

# Run a named step and print its duration.
step() {
  local name="$1"; shift
  local start=$SECONDS
  "$@"
  echo "==> $name ($((SECONDS - start)) s)"
}

sim_udid=""
sim_booted_here=0
# ensure_sim finds or creates $sim_name on the newest installed iOS runtime and
# boots it. A simulator with that name on an older runtime is deleted first, so
# tests always run on the latest iOS.
ensure_sim() {
  [ -n "$sim_udid" ] && return 0
  local out
  out="$(xcrun simctl list -j | python3 -c '
import json, re, sys
name = sys.argv[1]
j = json.load(sys.stdin)
rts = [r for r in j["runtimes"] if r.get("isAvailable") and r["identifier"].startswith("com.apple.CoreSimulator.SimRuntime.iOS-")]
if not rts:
    sys.exit("no iOS simulator runtime installed (Xcode > Settings > Components)")
def ver(r): return tuple(int(x) for x in r["version"].split("."))
# Newest version; among equals prefer the plain runtime (shortest identifier).
rt = sorted(rts, key=lambda r: (tuple(-v for v in ver(r)), len(r["identifier"])))[0]["identifier"]
types = [t for t in j["devicetypes"] if t["identifier"].startswith("com.apple.CoreSimulator.SimDeviceType.iPhone-")]
def gen(t):
    m = re.search(r"iPhone-(\d+)", t["identifier"])
    return int(m.group(1)) if m else -1
# Highest generation wins; simctl lists newest first, so ties keep list order.
best = sorted(types, key=lambda t: -gen(t))[0]["identifier"]
found = None
for key, devs in j["devices"].items():
    for d in devs:
        if d["name"] != name:
            continue
        if key == rt and d.get("isAvailable") and found is None:
            found = d
        else:
            print("old", d["udid"])
if found:
    print("use", found["udid"], found["state"])
else:
    print("new", best, rt)
' "$sim_name")"
  local kind a b
  while read -r kind a b; do
    case "$kind" in
      old)
        echo "==> delete $sim_name ($a): not on the newest iOS runtime"
        xcrun simctl shutdown "$a" >/dev/null 2>&1 || true
        xcrun simctl delete "$a" ;;
      use)
        sim_udid="$a"
        [ "$b" = Booted ] || sim_booted_here=1 ;;
      new)
        echo "==> create $sim_name ($a, $b)"
        sim_udid="$(xcrun simctl create "$sim_name" "$a" "$b")"
        sim_booted_here=1 ;;
    esac
  done <<<"$out"
  [ -n "$sim_udid" ] || fail "no simulator for $sim_name"
  xcrun simctl bootstatus "$sim_udid" -b >/dev/null
}

# A simulator this run booted is shut down on exit: each one holds a whole iOS
# in memory, and agents running in parallel otherwise leave a dozen booted.
# BARKING_SIM_KEEP=1 leaves it running (e.g. for a hand check right after).
# One that was already booted (Simulator.app, device tools) is left alone.
shutdown_sim() {
  if [ "$sim_booted_here" = 1 ] && [ -n "$sim_udid" ] && [ "${BARKING_SIM_KEEP:-0}" != 1 ]; then
    xcrun simctl shutdown "$sim_udid" >/dev/null 2>&1 || true
  fi
}
trap shutdown_sim EXIT

# do_cleanup shuts down and deletes $BARKING_SIM, plus simulators whose runtime
# is gone. An agent runs it once its task is over.
do_cleanup() {
  local u
  for u in $(xcrun simctl list devices -j | python3 -c '
import json, sys
for devs in json.load(sys.stdin)["devices"].values():
    for d in devs:
        if d["name"] == sys.argv[1]: print(d["udid"])
' "$sim_name"); do
    echo "==> delete $sim_name ($u)"
    xcrun simctl shutdown "$u" >/dev/null 2>&1 || true
    xcrun simctl delete "$u"
  done
  xcrun simctl delete unavailable
}

freshness() {
  local proj="$apple/Barking.xcodeproj/project.pbxproj"
  # XcodeGen lists sources from folders: an added, edited-newer or removed file
  # must regenerate. One find; the sorted list also catches deletions.
  local list="$apple/build/xcodegen-files.txt" now
  now="$(cd "$apple" && find Barking BarkingKit NotificationService ShareExtension BarkingTests BarkingUITests TestPlans ../design/sky -type f 2>/dev/null | LC_ALL=C sort)"
  if [ ! -f "$proj" ] || [ "$apple/project.yml" -nt "$proj" ] \
     || [ "$(cd "$apple" && find Barking BarkingKit NotificationService ShareExtension BarkingTests BarkingUITests TestPlans ../design/sky -type f -newer "$proj" -print -quit 2>/dev/null)" ] \
     || [ ! -f "$list" ] || [ "$now" != "$(cat "$list")" ]; then
    step "xcodegen" bash -c "cd '$apple' && xcodegen generate >/dev/null"
    mkdir -p "$apple/build" && printf '%s\n' "$now" | sed '/^$/d' > "$list"
  fi
  if [ ! -d "$xcfw" ] || [ -n "$(find "$root/crates" "$root/Cargo.lock" -type f -not -path '*/target/*' -newer "$xcfw" -print -quit)" ]; then
    step "build-xcframework" "$root/scripts/build-xcframework.sh" --sim-only
  fi
}

xb() { xcodebuild -project "$apple/Barking.xcodeproj" -scheme Barking -derivedDataPath "$derived" -destination "platform=iOS Simulator,id=$sim_udid" "$@"; }

do_build() {
  freshness
  ensure_sim
  step "build" xb build-for-testing
}

# retry_args fills the global "retry" array: BARKING_TEST_RETRIES=n reruns a
# failed test up to n more times (CI); the result bundle keeps every attempt.
retry=()
retry_args() {
  local n="${BARKING_TEST_RETRIES:-${BARKING_UI_RETRIES:-0}}"
  retry=()
  [ "$n" -gt 0 ] && retry=(-retry-tests-on-failure -test-iterations "$((n + 1))")
  return 0
}

# only_args <Target> <Class...> fills the global "only" array.
only=()
only_args() {
  local target="$1"; shift
  only=()
  for c in "$@"; do only+=(-only-testing:"$target/$c"); done
}

do_unit() {
  ensure_sim
  only_args BarkingTests "$@"
  retry_args
  step "unit" xb test-without-building -testPlan Unit -parallel-testing-enabled NO \
    ${retry[@]+"${retry[@]}"} ${only[@]+"${only[@]}"}
}

do_ui() {
  ensure_sim
  only_args BarkingUITests "$@"
  # A few classes run on the booted simulator: each clone boots a whole iOS,
  # and three of them saturate the machine for little gain on a short run.
  # BARKING_UI_WORKERS=1 keeps the full run there too (CI: a 3-core runner
  # cannot carry three clones).
  local workers="${BARKING_UI_WORKERS:-3}"
  local par=(-parallel-testing-enabled YES -parallel-testing-worker-count "$workers")
  { [ $# -gt 0 ] || [ "$workers" = 1 ]; } && par=(-parallel-testing-enabled NO)
  retry_args
  local bundle="$apple/build/ui.xcresult"
  rm -rf "$bundle"
  step "ui" xb test-without-building -testPlan UI "${par[@]}" ${retry[@]+"${retry[@]}"} \
    -resultBundlePath "$bundle" ${only[@]+"${only[@]}"}
}

do_tour() {
  local lang="${1:-en}"
  case "$lang" in en|fr|ax3) ;; *) fail "tour language must be en, fr or ax3" ;; esac
  ensure_sim
  export TEST_RUNNER_BARKING_TOUR=1
  [ "$lang" = fr ] && export TEST_RUNNER_BARKING_TOUR_LANG=fr
  [ "$lang" = ax3 ] && export TEST_RUNNER_BARKING_TOUR_SIZE=UICTContentSizeCategoryAccessibilityL
  local bundle="$apple/build/tour-$lang.xcresult"
  rm -rf "$bundle"
  retry_args
  step "tour $lang" xb test-without-building -testPlan UI -parallel-testing-enabled NO \
    ${retry[@]+"${retry[@]}"} -only-testing:BarkingUITests/TourUITests -resultBundlePath "$bundle"
}

cmd="${1:-}"; [ $# -gt 0 ] && shift
case "$cmd" in
  build) do_build ;;
  unit) do_unit "$@" ;;
  ui) do_ui "$@" ;;
  tour) do_tour "$@" ;;
  all) do_build; do_unit; do_ui; do_tour en ;;
  cleanup) do_cleanup ;;
  -h|--help|help) usage ;;
  *) usage >&2; exit 2 ;;
esac
