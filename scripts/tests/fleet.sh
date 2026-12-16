#!/usr/bin/env bash
# Conditions and lib calls are single-quoted strings, evaluated by check/lib.
# shellcheck disable=SC2016,SC2034
# Test: scripts/fleet.sh and scripts/fleet-lib.sh (the NakoCorp fleet tool).
# Fakes of ssh, docker, curl, gh, barking, security, sudo, apt-get and
# systemctl come first in PATH (scripts/tests/fleet-fakes, see its README):
# no daemon, no network. Documentation addresses only.
set -euo pipefail

racine="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fakes="$racine/scripts/tests/fleet-fakes"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/barking-fleet-test.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
tmp="$(cd "$tmp" && pwd)"

echecs=0
out="" code=0
ok() { echo "ok   $1"; }
ko() { echo "FAIL $1" >&2; [ -z "${out:-}" ] || printf '%s\n' "$out" | sed 's/^/     | /' >&2; echecs=$((echecs + 1)); }
check() { # check NAME CONDITION...: runs the condition, reports
  local t="$1"; shift
  if "$@"; then ok "$t"; else ko "$t (code $code)"; fi
}

n=0
# A new world: $w with hosts/, an inventory $inv and a private TMPDIR.
fresh() {
  n=$((n + 1))
  w="$tmp/w$n"
  mkdir -p "$w/hosts" "$w/cf" "$w/probe" "$w/keys" "$w/tmpdir"
  export FAKE_HOSTS="$w"
  inv="$w/fleet.conf"
  : > "$inv"
  : > "$w/all.log"
}
# A fake host reachable over ssh.
host() { mkdir -p "$w/hosts/$1/home" "$w/hosts/$1/root/etc/apt/apt.conf.d" "$w/hosts/$1/root/var/run" "$w/hosts/$1/vol"; }
# Runs fleet.sh with the fakes; sets $code and $out.
fleet() {
  set +e
  out="$(PATH="$fakes:$PATH" TMPDIR="$w/tmpdir" BARKING_FLEET="$inv" FLEET_DNS_WAIT=0 \
    FLEET_REBOOT_WAIT=3 CLOUDFLARE_API_TOKEN="${TOKEN-tok-secret-123}" BARKING_ROOT="${ROOT:-$racine}" \
    bash "$racine/scripts/fleet.sh" "$@" 2>&1)"
  code=$?
  set -e
}
# Runs a fleet-lib.sh function in a subshell with the fakes; sets $code and $out.
lib() {
  set +e
  out="$(PATH="$fakes:$PATH" TMPDIR="$w/tmpdir" BARKING_FLEET="$inv" FLEET_DNS_WAIT=0 \
    CLOUDFLARE_API_TOKEN="${TOKEN-tok-secret-123}" BARKING_ROOT="${ROOT:-$racine}" bash -c '
      set -euo pipefail
      . "$1/scripts/fleet-lib.sh"
      shift
      "$@"' _ "$racine" "$@" 2>&1)"
  code=$?
  set -e
}
no_ssh() { ! grep -q '^ssh ' "$w/all.log"; }
says() { printf '%s\n' "$out" | grep -qF -- "$1"; }

# --- Task 1: inventory, state cache, command skeleton ----------------------

fresh
cat > "$inv" <<'INV'
# ssh                provider roles
debian@192.0.2.10    ovh      node,relay
debian@192.0.2.11    ovh      node,relay,gate
user@203.0.113.20    netcup   node
INV
lib eval 'fleet_load "$BARKING_FLEET"; fleet_with_role gate'
check inventory_loads_roles eval '[ "$code" -eq 0 ] && [ "$out" = "debian@192.0.2.11" ]'
lib eval 'fleet_load "$BARKING_FLEET"; fleet_has_role user@203.0.113.20 node && ! fleet_has_role user@203.0.113.20 relay'
check inventory_has_role [ "$code" -eq 0 ]

for bad in "dup|debian@192.0.2.10 ovh node
debian@192.0.2.10 ovh relay|line 2" "proxy|# c
debian@192.0.2.10 ovh node,proxy|line 2" "two|debian@192.0.2.10 ovh|line 1" "aws|debian@192.0.2.10 aws node|line 1" \
  "empty-role|debian@192.0.2.10 ovh node,,relay|line 1" "bad-ssh|-oProxyCommand=x ovh node|line 1"; do
  fresh
  name="${bad%%|*}"; rest="${bad#*|}"; line="${rest##*|}"; body="${rest%|*}"
  printf '%s\n' "$body" > "$inv"
  fleet check
  check "inventory_errors_name_the_line $name" eval '[ "$code" -eq 2 ] && says "$line" && no_ssh'
done

fresh
cat > "$inv" <<'INV'
# head comment
debian@192.0.2.10    ovh      node,relay
# middle comment
user@203.0.113.20    netcup   node
INV
lib eval 'fleet_add_line debian@192.0.2.12 ovh node,gate; fleet_set_roles_line debian@192.0.2.10 node; fleet_remove_line user@203.0.113.20; cat "$BARKING_FLEET"'
l2="$(awk 'NR==2 {print $1, $3}' "$inv")" l4="$(awk 'NR==4 {print $1, $2, $3}' "$inv")"
check inventory_edit_keeps_comments eval '[ "$code" -eq 0 ] \
  && [ "$(sed -n 1p "$inv")" = "# head comment" ] && [ "$(sed -n 3p "$inv")" = "# middle comment" ] \
  && [ "$l2" = "debian@192.0.2.10 node" ] && [ "$l4" = "debian@192.0.2.12 ovh node,gate" ] \
  && ! grep -q 203.0.113.20 "$inv" && [ "$(wc -l < "$inv" | tr -d " ")" -eq 4 ]'

fresh
printf 'debian@192.0.2.10 ovh node\n' > "$inv"
lib eval 'state_set debian@192.0.2.10 ipv4 192.0.2.10; state_set debian@192.0.2.10 node_id ABC; state_set debian@192.0.2.10 ipv4 192.0.2.99; echo "$(state_get debian@192.0.2.10 ipv4) $(state_get debian@192.0.2.10 ipv6) $(state_get debian@192.0.2.10 node_id)"'
check state_cache_round_trip eval '[ "$code" -eq 0 ] && [ "$out" = "192.0.2.99 - ABC" ] \
  && [ "$(grep -c debian@192.0.2.10 "$w/fleet.state")" -eq 1 ]'

fresh
for args in "" "frobnicate" "add" "add debian@192.0.2.10 ovh" "remove" "set-roles debian@192.0.2.10" "deploy"; do
  # shellcheck disable=SC2086 # one word per argument, on purpose
  fleet $args
  check "usage_errors_exit_2 '$args'" eval '[ "$code" -eq 2 ] && no_ssh'
done

[ "$echecs" -eq 0 ] || { echo "$echecs failure(s)" >&2; exit 1; }
echo "all fleet checks passed"
