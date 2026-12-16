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
    add_ssh="$1" add_provider="$2" add_roles="$3" add_version=""
    shift 3
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --version) [ "$#" -ge 2 ] || usage_error "--version expects a value"; add_version="$2"; shift 2 ;;
        *) usage_error "add: unknown option $1" ;;
      esac
    done
    ssh_dest "$add_ssh" || usage_error "invalid ssh destination $add_ssh"
    case "$add_provider" in ovh | netcup) ;; *) usage_error "unknown provider $add_provider (ovh or netcup)" ;; esac
    fleet_valid_roles "$add_roles" || usage_error "invalid roles $add_roles (node, relay, gate, comma-separated)"
    case "$add_version" in *[!0-9A-Za-z.-]*) usage_error "--version: invalid version $add_version" ;; esac
    ;;
  remove)
    [ "$#" -ge 1 ] || usage_error "remove expects SSH"
    rm_ssh="$1" rm_yes=0 rm_last_gate=0 rm_last_relay=0
    shift
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --yes) rm_yes=1 ;;
        --last-gate) rm_last_gate=1 ;;
        --last-relay) rm_last_relay=1 ;;
        *) usage_error "remove: unknown option $1" ;;
      esac
      shift
    done
    if [ "$rm_yes" -eq 1 ] && [ $((rm_last_gate + rm_last_relay)) -gt 0 ]; then
      usage_error "--yes cannot go with --last-gate or --last-relay: the last copy's keys would be lost for good; remove it without --yes, then delete its volumes by hand once you are sure"
    fi
    ;;
  set-roles)
    [ "$#" -eq 2 ] || usage_error "set-roles expects SSH ROLES"
    fleet_valid_roles "$2" || usage_error "invalid roles $2 (node, relay, gate, comma-separated)"
    ;;
  deploy)
    [ "$#" -ge 1 ] || usage_error "deploy expects VERSION"
    dep_version="$1" dep_canary=""
    shift
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --canary) [ "$#" -ge 2 ] || usage_error "--canary expects SSH"; dep_canary="$2"; shift 2 ;;
        *) usage_error "deploy: unknown option $1" ;;
      esac
    done
    case "$dep_version" in "" | *[!0-9A-Za-z.-]*) usage_error "invalid version $dep_version" ;; esac
    ;;
  rotate-gate-seed)
    rot_start="" rot_now=0
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --start)
          [ "$#" -ge 2 ] || usage_error "--start expects DAY"
          case "$2" in "" | *[!0-9]*) usage_error "--start: DAY is a number of days since 1970-01-01 (UTC)" ;; esac
          rot_start="$2"; shift 2 ;;
        --now) rot_now=1; shift ;;
        *) usage_error "rotate-gate-seed: unknown option $1" ;;
      esac
    done
    ;;
  os-upgrade)
    os_reboot=0 os_hosts=()
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --reboot) os_reboot=1 ;;
        -*) usage_error "os-upgrade: unknown option $1" ;;
        *) os_hosts+=("$1") ;;
      esac
      shift
    done
    ;;
  *) usage_error "unknown command $cmd" ;;
esac

# A dry run discovers into a scratch copy of fleet.state, never the real one.
if [ "$FLEET_DRY_RUN" -eq 1 ]; then
  FLEET_STATE_OVERRIDE="$(mktemp "${TMPDIR:-/tmp}/fleet-state.XXXXXX")"
  real_state="$(dirname "$FLEET_FILE")/fleet.state"
  [ ! -e "$real_state" ] || cp "$real_state" "$FLEET_STATE_OVERRIDE"
  trap 'rm -f "$FLEET_STATE_OVERRIDE"' EXIT
fi
fleet_load "$FLEET_FILE"
case "$cmd" in
  apply) fleet_apply ;;
  # In a || list, so that a failing remote read never ends the check early.
  check) fleet_check || exit 1 ;;
  remove) fleet_remove "$rm_ssh" "$rm_yes" "$rm_last_gate" "$rm_last_relay" ;;
  set-roles) fleet_set_roles "$1" "$2" ;;
  deploy) fleet_deploy "$dep_version" "$dep_canary" ;;
  rotate-gate-seed) fleet_rotate_gate_seed "$rot_start" "$rot_now" ;;
  os-upgrade) fleet_os_upgrade "$os_reboot" ${os_hosts[@]+"${os_hosts[@]}"} ;;
  add) fleet_add "$add_ssh" "$add_provider" "$add_roles" "$add_version" ;;
  *) fleet_err "$cmd: not implemented yet"; exit 1 ;;
esac
