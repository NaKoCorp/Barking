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
# Runs SCRIPT (fleet-lib.sh loaded, the other arguments as $1...) in a
# subshell with the fakes; sets $code and $out.
lib() {
  set +e
  out="$(PATH="$fakes:$PATH" TMPDIR="$w/tmpdir" BARKING_FLEET="$inv" FLEET_DNS_WAIT=0 \
    CLOUDFLARE_API_TOKEN="${TOKEN-tok-secret-123}" BARKING_ROOT="${ROOT:-$racine}" bash -c '
      set -euo pipefail
      . "$1/scripts/fleet-lib.sh"
      code="$2"
      shift 2
      eval "$code"' _ "$racine" "$@" 2>&1)"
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
lib 'fleet_load "$BARKING_FLEET"; fleet_with_role gate'
check inventory_loads_roles eval '[ "$code" -eq 0 ] && [ "$out" = "debian@192.0.2.11" ]'
lib 'fleet_load "$BARKING_FLEET"; fleet_has_role user@203.0.113.20 node && ! fleet_has_role user@203.0.113.20 relay'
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
lib 'fleet_add_line debian@192.0.2.12 ovh node,gate; fleet_set_roles_line debian@192.0.2.10 node; fleet_remove_line user@203.0.113.20; cat "$BARKING_FLEET"'
l2="$(awk 'NR==2 {print $1, $3}' "$inv")" l4="$(awk 'NR==4 {print $1, $2, $3}' "$inv")"
check inventory_edit_keeps_comments eval '[ "$code" -eq 0 ] \
  && [ "$(sed -n 1p "$inv")" = "# head comment" ] && [ "$(sed -n 3p "$inv")" = "# middle comment" ] \
  && [ "$l2" = "debian@192.0.2.10 node" ] && [ "$l4" = "debian@192.0.2.12 ovh node,gate" ] \
  && ! grep -q 203.0.113.20 "$inv" && [ "$(wc -l < "$inv" | tr -d " ")" -eq 4 ]'

fresh
printf 'debian@192.0.2.10 ovh node\n' > "$inv"
lib 'state_set debian@192.0.2.10 ipv4 192.0.2.10; state_set debian@192.0.2.10 node_id ABC; state_set debian@192.0.2.10 ipv4 192.0.2.99; echo "$(state_get debian@192.0.2.10 ipv4) $(state_get debian@192.0.2.10 ipv6) $(state_get debian@192.0.2.10 node_id)"'
check state_cache_round_trip eval '[ "$code" -eq 0 ] && [ "$out" = "192.0.2.99 - ABC" ] \
  && [ "$(grep -c debian@192.0.2.10 "$w/fleet.state")" -eq 1 ]'

fresh
for args in "" "frobnicate" "add" "add debian@192.0.2.10 ovh" "remove" "set-roles debian@192.0.2.10" "deploy"; do
  # shellcheck disable=SC2086 # one word per argument, on purpose
  fleet $args
  check "usage_errors_exit_2 '$args'" eval '[ "$code" -eq 2 ] && no_ssh'
done

# --- Task 2: bootstrap lists and census seeds --------------------------------

fresh
nodes3="$(printf '%s\n' AAA@192.0.2.1:4433 BBB@192.0.2.2:4433 CCC@192.0.2.3:4433)"
lib 'printf "%s\n" "$1" | bootstrap_for BBB' "$nodes3"
want="$(printf '%s\n' CCC@192.0.2.3:4433 AAA@192.0.2.1:4433)"
check bootstrap_skips_self_and_wraps eval '[ "$code" -eq 0 ] && [ "$out" = "$want" ]'

mk_nodes() { # N: N nodes N01..NNN, sorted
  local i=1
  while [ "$i" -le "$1" ]; do printf 'N%02d@192.0.2.%d:4433\n' "$i" "$i"; i=$((i + 1)); done
}
nodes12="$(mk_nodes 12)"
lib 'printf "%s\n" "$1" | bootstrap_for N05' "$nodes12"
check bootstrap_caps_at_eight eval '[ "$code" -eq 0 ] && [ "$(printf "%s\n" "$out" | wc -l | tr -d " ")" -eq 8 ] \
  && ! printf "%s\n" "$out" | grep -q "^N05@" && [ "$(printf "%s\n" "$out" | sort -u | wc -l | tr -d " ")" -eq 8 ]'

# Adding N13 (between N12 and N01 in id order): at most one entry changes
# per node, for at least 10 of the 12.
nodes13="$(printf '%s\n%s\n' "$nodes12" 'N065@192.0.2.65:4433' | sort)"
stable=0 i=1
while [ "$i" -le 12 ]; do
  id="$(printf 'N%02d' "$i")"
  lib 'printf "%s\n" "$1" | bootstrap_for "$2"' "$nodes12" "$id"; before="$out"
  lib 'printf "%s\n" "$1" | bootstrap_for "$2"' "$nodes13" "$id"; after="$out"
  gone="$(comm -23 <(printf '%s\n' "$before" | sort) <(printf '%s\n' "$after" | sort) | wc -l | tr -d ' ')"
  if [ -n "$before" ] && [ "$gone" -le 1 ]; then stable=$((stable + 1)); fi
  i=$((i + 1))
done
check bootstrap_is_stable_when_a_node_is_added [ "$stable" -ge 10 ]

fresh
printf '%s\n' 'debian@192.0.2.10 ovh node' 'debian@192.0.2.11 ovh relay' 'debian@192.0.2.12 ovh node,gate' 'debian@192.0.2.13 ovh node' > "$inv"
printf '%s\n' 'debian@192.0.2.10 192.0.2.10 - ZZZ' 'debian@192.0.2.11 192.0.2.11 - YYY' \
  'debian@192.0.2.12 192.0.2.12 2001:db8::12 AAA' 'debian@192.0.2.13 192.0.2.13 - MMM' > "$w/fleet.state"
lib 'fleet_load "$BARKING_FLEET"; seeds_value'
check seeds_value_lists_every_node eval '[ "$code" -eq 0 ] && [ "$out" = "AAA@192.0.2.12:4433 MMM@192.0.2.13:4433 ZZZ@192.0.2.10:4433" ]'

fresh
cat > "$w/node.toml" <<'TOML'
listen = ["0.0.0.0:4433"]
data_dir = "/var/lib/barking-node"
bootstrap = ["NOT@192.0.2.99:4433"]

[dht]
public_addr = ["192.0.2.10:4433"]
bootstrap = [
  "AAA@192.0.2.1:4433",
  "BBB@[2001:db8::2]:4433", # second
]
allow_private_addrs = false
TOML
lib 'node_toml_bootstrap "$1"' "$w/node.toml"
check toml_bootstrap_is_read eval '[ "$code" -eq 0 ] && [ "$out" = "$(printf "%s\n" "AAA@192.0.2.1:4433" "BBB@[2001:db8::2]:4433")" ]'
printf '[dht]\npublic_addr = ["192.0.2.10:4433"]\nbootstrap = ["AAA@192.0.2.1:4433"]\n' > "$w/one.toml"
lib 'node_toml_bootstrap "$1"' "$w/one.toml"
check toml_bootstrap_is_read_inline eval '[ "$code" -eq 0 ] && [ "$out" = "AAA@192.0.2.1:4433" ]'
printf '[dht]\npublic_addr = ["192.0.2.10:4433"]\n' > "$w/none.toml"
lib 'node_toml_bootstrap "$1"' "$w/none.toml"
check toml_bootstrap_is_read_absent eval '[ "$code" -eq 0 ] && [ -z "$out" ]'

[ "$echecs" -eq 0 ] || { echo "$echecs failure(s)" >&2; exit 1; }
echo "all fleet checks passed"
