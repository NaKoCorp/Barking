#!/usr/bin/env bash
# The NakoCorp fleet: nodes, push relays and admission gates, as many of each
# as the inventory lists, from one inventory (NaKoCorp).
#
# Usage:
#   scripts/fleet.sh check
#   scripts/fleet.sh add SSH PROVIDER ROLES [--version V] [--dry-run]
#   scripts/fleet.sh remove SSH [--yes] [--last-gate] [--last-relay] [--dry-run]
#   scripts/fleet.sh set-roles SSH ROLES [--dry-run]
#   scripts/fleet.sh apply [--dry-run]
#   scripts/fleet.sh deploy VERSION [--canary SSH] [--dry-run]
#   scripts/fleet.sh rotate-gate-seed [--start DAY] [--now] [--dry-run]
#   scripts/fleet.sh os-upgrade [SSH...] [--reboot] [--dry-run]
#
# The inventory is BARKING_FLEET (default: fleet.conf of the private Scripts
# repository cloned next to this one),
# one `ssh provider roles` line per server; see docs/en/server/fleet.md.
# Runs on the operator's machine, from a repository clone (the verified
# release in dist/ for add and deploy). Exit codes: 0 success, 2 invalid
# usage or inventory, 1 any other error. Runs on the macOS bash (3.2).
set -euo pipefail

# shellcheck disable=SC2034 # used by fleet-lib.sh
FLEET_ROOT="${BARKING_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
# shellcheck source=scripts/fleet-lib.sh
. "$(dirname "$0")/fleet-lib.sh"

usage() { sed -n '5,13p' "$0" | sed 's/^# \{0,1\}//' >&2; }
usage_error() { echo "error: $*" >&2; usage; exit 2; }

FLEET_DRY_RUN=0
args=()
for a in "$@"; do
  case "$a" in
    --dry-run) FLEET_DRY_RUN=1 ;;
    -h | --help) usage; exit 0 ;;
    *) args+=("$a") ;;
  esac
done
set -- ${args[@]+"${args[@]}"}
[ "$#" -ge 1 ] || usage_error "a command is required"
cmd="$1"
shift

case "$cmd" in
  check | apply)
    [ "$#" -eq 0 ] || usage_error "$cmd takes no argument"
    ;;
  add)
    [ "$#" -ge 3 ] || usage_error "add expects SSH PROVIDER ROLES"
    ;;
  remove)
    [ "$#" -ge 1 ] || usage_error "remove expects SSH"
    ;;
  set-roles)
    [ "$#" -eq 2 ] || usage_error "set-roles expects SSH ROLES"
    ;;
  deploy)
    [ "$#" -ge 1 ] || usage_error "deploy expects VERSION"
    ;;
  rotate-gate-seed | os-upgrade) ;;
  *) usage_error "unknown command $cmd" ;;
esac

fleet_load "$FLEET_FILE"
case "$cmd" in
  apply) fleet_apply ;;
  *) fleet_err "$cmd: not implemented yet"; exit 1 ;;
esac
