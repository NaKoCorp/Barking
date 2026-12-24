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
  out="$(PATH="$fakes:$PATH" TMPDIR="$w/tmpdir" BARKING_FLEET="$inv" FLEET_DNS_WAIT=0 FLEET_PROBE_WAIT=0 \
    FLEET_REBOOT_WAIT=5 FLEET_REBOOT_POLL=1 CLOUDFLARE_API_TOKEN="${TOKEN-tok-secret-123}" BARKING_ROOT="${ROOT:-$racine}" \
    bash "$racine/scripts/fleet.sh" "$@" 2>&1 </dev/null)"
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
      eval "$code"' _ "$racine" "$@" 2>&1 </dev/null)"
  code=$?
  set -e
}
no_ssh() { ! grep -q '^ssh ' "$w/all.log"; }
says() { grep -qF -- "$1" <<<"$out"; }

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
  && ! grep -q "^N05@" <<<"$out" && [ "$(printf "%s\n" "$out" | sort -u | wc -l | tr -d " ")" -eq 8 ]'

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

# --- Task 3: DNS plan and Cloudflare client ----------------------------------

zone() { # writes the fake Cloudflare zone
  cat > "$w/cf/records.json" <<'ZONE'
[
  {"id":"r1","type":"A","name":"push.barking.nakocorp.com","content":"192.0.2.1"},
  {"id":"r2","type":"A","name":"push.barking.nakocorp.com","content":"192.0.2.2"},
  {"id":"r3","type":"A","name":"www.nakocorp.com","content":"192.0.2.1"},
  {"id":"r4","type":"TXT","name":"_dmarc.nakocorp.com","content":"v=DMARC1"},
  {"id":"r5","type":"CNAME","name":"push.example.nakocorp.com","content":"push.barking.nakocorp.com"},
  {"id":"r6","type":"TXT","name":"push.barking.nakocorp.com","content":"note"}
]
ZONE
}
fresh
cur='[{"id":"r1","type":"A","content":"192.0.2.1"},{"id":"r2","type":"A","content":"192.0.2.2"}]'
lib 'dns_plan push.barking.nakocorp.com "$1" "$2"' "192.0.2.2 192.0.2.3" "$cur"
check dns_plan_adds_and_removes eval '[ "$code" -eq 0 ] && [ "$out" = "$(printf "%s\n" "create A 192.0.2.3" "delete r1")" ]'
lib 'dns_plan gate.barking.nakocorp.com "$1" "[]"' "192.0.2.2 2001:db8::1"
check dns_plan_handles_ipv6 eval '[ "$code" -eq 0 ] && says "create AAAA 2001:db8::1" && says "create A 192.0.2.2"'
lib 'dns_plan push.barking.nakocorp.com "$1" "$2"' "192.0.2.1 192.0.2.2" "$cur"
check dns_plan_unchanged_is_empty eval '[ "$code" -eq 0 ] && [ -z "$out" ]'

fresh
zone
lib 'cf_records push.barking.nakocorp.com'
recs="$out"
lib 'dns_plan push.barking.nakocorp.com "192.0.2.9" "$1"' "$recs"
check dns_plan_ignores_other_names eval '[ "$code" -eq 0 ] \
  && [ "$(printf "%s" "$recs" | jq -c "map(.id)")" = "[\"r1\",\"r2\"]" ] \
  && [ "$out" = "$(printf "%s\n" "create A 192.0.2.9" "delete r1" "delete r2")" ]'
cp "$w/cf/records.json" "$w/before.json"
lib 'dns_apply push.barking.nakocorp.com "192.0.2.2 192.0.2.9"'
check dns_apply_creates_then_deletes eval '[ "$code" -eq 0 ] \
  && [ "$(jq -c "[.[] | select(.name == \"push.barking.nakocorp.com\" and .type == \"A\") | .content] | sort" "$w/cf/records.json")" = "[\"192.0.2.2\",\"192.0.2.9\"]" ] \
  && [ "$(jq -c "[.[] | select(.id == \"r3\" or .id == \"r4\" or .id == \"r5\" or .id == \"r6\")] | length" "$w/cf/records.json")" -eq 4 ] \
  && grep -q "^curl POST .*\"ttl\":60" "$w/curl.log" && grep -q "\"proxied\":false" "$w/curl.log" \
  && [ "$(grep -n "^curl POST" "$w/curl.log" | head -n1 | cut -d: -f1)" -lt "$(grep -n "^curl DELETE" "$w/curl.log" | head -n1 | cut -d: -f1)" ] \
  && ! grep -q tok-secret-123 "$w/curl.log" "$w/all.log"'

fresh
zone
lib 'FLEET_DRY_RUN=1; dns_apply push.barking.nakocorp.com "192.0.2.9"'
check dns_apply_dry_run_writes_nothing eval '[ "$code" -eq 0 ] && says "create A 192.0.2.9" \
  && ! grep -qE "^curl (POST|DELETE)" "$w/curl.log"'

fresh
zone
TOKEN="" lib 'cf_records push.barking.nakocorp.com'
check missing_token_fails_cleanly eval '[ "$code" -eq 1 ] && says "Cloudflare token" && ! says tok-secret && [ ! -e "$w/curl.log" ]'
echo "kc-token-456" > "$w/keychain"
TOKEN="" lib 'cf_records push.barking.nakocorp.com'
check token_from_keychain eval '[ "$code" -eq 0 ] && ! says kc-token-456 && ! grep -q kc-token-456 "$w/curl.log"'

# --- Task 4: fleet apply ------------------------------------------------------

# mkhost DEST NODE_ID IPV4 IPV6|- BOOTSTRAP...: a host running a node whose
# configuration publishes IPV4 (and IPV6) and lists BOOTSTRAP.
mkhost() {
  local d="$1" id="$2" v4="$3" v6="$4" pub list="" e
  shift 4
  host "$d"
  pub="\"$v4:4433\""
  [ "$v6" = - ] || pub="$pub, \"[$v6]:4433\""
  for e in "$@"; do list="$list${list:+, }\"$e\""; done
  mkdir -p "$w/hosts/$d/home/barking/deploy/config"
  printf 'BARKING_VERSION=0.15.0\nBARKING_IPV6=false\n' > "$w/hosts/$d/home/barking/deploy/.env"
  printf 'listen = ["0.0.0.0:4433"]\ndata_dir = "/var/lib/barking-node"\n\n[dht]\npublic_addr = [%s]\nbootstrap = [%s]\n' \
    "$pub" "$list" > "$w/hosts/$d/home/barking/deploy/config/barking-node.toml"
  printf 'INFO barking_node: node %s started\n' "$id" > "$w/hosts/$d/node.log"
}
bulletin() { # bulletin GATE_HOST PORT: the online bulletin, gate id GATEID
  local p
  p="$(printf '{"schema":1,"admission":{"open":true,"gates":[{"id":"GATEID","host":"%s","port":%s,"seal":"S"}],"keys":[]}}' "$1" "$2" \
    | base64 | tr '+/' '-_' | tr -d '=\n')"
  printf '{"payload":"%s","signatures":[]}\n' "$p" > "$w/bulletin.json"
}
A=debian@192.0.2.10 B=debian@192.0.2.11 C=user@203.0.113.20
toml() { printf '%s' "$w/hosts/$1/home/barking/deploy/config/barking-node.toml"; }
# Three hosts: A node,relay (IPv4 and IPv6), B node,gate, C node; every
# bootstrap list right unless the arguments say otherwise.
# Writes the containers each inventory host runs for its roles.
running() {
  local h p roles r
  while read -r h p roles; do
    : > "$w/hosts/$h/containers"
    for r in $(printf '%s' "$roles" | tr ',' ' '); do echo "barking-$r-1 barking-$r:0.15.0" >> "$w/hosts/$h/containers"; done
  done < "$inv"
}
world3() {
  fresh
  printf '%s\n' "$A ovh node,relay" "$B ovh node,gate" "$C netcup node" > "$inv"
  mkhost "$A" AAA 192.0.2.10 2001:db8::10 BBB@192.0.2.11:4433 CCC@203.0.113.20:4433
  mkhost "$B" BBB 192.0.2.11 - CCC@203.0.113.20:4433 AAA@192.0.2.10:4433
  mkhost "$C" CCC 203.0.113.20 - AAA@192.0.2.10:4433 BBB@192.0.2.11:4433
  printf 'INFO barking_push: relay RELAYID started\n' > "$w/hosts/$A/relay.log"
  mkdir -p "$w/hosts/$A/vol/barking_relay-secrets" "$w/hosts/$B/vol/barking_gate-data/seeds"
  echo RELAY-NODE-KEY > "$w/hosts/$A/vol/barking_relay-secrets/node.key"
  echo GATE-KEY > "$w/hosts/$B/vol/barking_gate-data/gate.key"; echo GATE-NODE > "$w/hosts/$B/vol/barking_gate-data/node.key"
  echo SEED100 > "$w/hosts/$B/vol/barking_gate-data/seeds/100.key"
  running
  bulletin gate.barking.nakocorp.com 4435
}
writes() { grep -cE "^curl (POST|DELETE)" "$w/curl.log" 2>/dev/null || true; }
ups() { grep -c "compose.* up " "$w/all.log" || true; }

world3
mkhost "$C" CCC 203.0.113.20 - AAA@192.0.2.10:4433 OLD@198.51.100.1:4433
fleet apply
acode=$code aout="$out"
lib 'node_toml_bootstrap "$1"' "$(toml "$C")"
bootc="$out" code=$acode out="$aout"
check apply_writes_bootstrap_and_restarts_only_changed_nodes eval '[ "$code" -eq 0 ] \
  && [ "$bootc" = "$(printf "%s\n" AAA@192.0.2.10:4433 BBB@192.0.2.11:4433)" ] \
  && grep -q "public_addr = \[\"203.0.113.20:4433\"\]" "$(toml "$C")" \
  && grep -q "compose.*up.*node" "$w/hosts/$C/docker.log" \
  && ! grep -q "compose" "$w/hosts/$A/docker.log" && ! grep -q "compose" "$w/hosts/$B/docker.log" \
  && says "OLD@198.51.100.1:4433"'

world3
fleet apply
check apply_sets_dns_and_seeds eval '[ "$code" -eq 0 ] \
  && [ "$(jq -c "[.[] | select(.name == \"push.barking.nakocorp.com\") | .type + \" \" + .content] | sort" "$w/cf/records.json")" = "[\"A 192.0.2.10\",\"AAAA 2001:db8::10\"]" ] \
  && [ "$(jq -c "[.[] | select(.name == \"gate.barking.nakocorp.com\") | .content]" "$w/cf/records.json")" = "[\"192.0.2.11\"]" ] \
  && grep -qxF "gh secret set BARKING_SEEDS -R NaKoCorp/Website | AAA@192.0.2.10:4433 BBB@192.0.2.11:4433 CCC@203.0.113.20:4433" "$w/gh.log"'
check apply_prints_the_app_bootstrap_value says "BARKING_BOOTSTRAP_NODES = AAA@192.0.2.10:4433 BBB@192.0.2.11:4433 CCC@203.0.113.20:4433"
check apply_sets_the_relay_id_variable eval '[ "$(grep -c "variable set BARKING_RELAY_ID -R NaKoCorp/Website --body RELAYID" "$w/gh.log")" -eq 1 ]'
: > "$w/curl.log"; : > "$w/gh.log"; : > "$w/all.log"
fleet apply
check apply_twice_changes_nothing eval '[ "$code" -eq 0 ] && [ "$(writes)" -eq 0 ] && [ "$(ups)" -eq 0 ] && [ ! -s "$w/gh.log" ]'

world3
fleet apply --dry-run
check apply_dry_run_changes_nothing eval '[ "$code" -eq 0 ] && [ "$(writes)" -eq 0 ] && [ "$(ups)" -eq 0 ] && [ ! -s "$w/gh.log" ] \
  && says "would gate.barking.nakocorp.com: create A 192.0.2.11" && says "would set BARKING_SEEDS"'

world3
mkhost "$C" CCC 203.0.113.20 - AAA@192.0.2.10:4433 OLD@198.51.100.1:4433
printf '[{"id":"g1","type":"A","name":"gate.barking.nakocorp.com","content":"192.0.2.11"},{"id":"g2","type":"A","name":"gate.barking.nakocorp.com","content":"198.51.100.7"}]' > "$w/cf/records.json"
echo forever > "$w/hosts/$B/down"
fleet apply
check apply_reports_an_unreachable_host_and_goes_on eval '[ "$code" -eq 1 ] && says "$B" \
  && [ "$(jq -c "[.[] | select(.name == \"gate.barking.nakocorp.com\") | .id] | sort" "$w/cf/records.json")" = "[\"g1\",\"g2\"]" ] \
  && grep -q "compose.*up.*node" "$w/hosts/$C/docker.log" \
  && jq -e "any(.[]; .name == \"push.barking.nakocorp.com\")" "$w/cf/records.json" >/dev/null'

world3
echo timeout > "$w/probe/192.0.2.11:4435"
fleet apply
check apply_does_not_publish_a_silent_service eval '[ "$code" -eq 1 ] && says "192.0.2.11:4435" && says "4433-4435" \
  && ! jq -e "any(.[]; .name == \"gate.barking.nakocorp.com\")" "$w/cf/records.json" >/dev/null'

# --- Task 5: container-to-container copy (replica-lib.sh) ---------------------

# rlib SCRIPT ARGS...: like lib, with scripts/replica-lib.sh loaded.
rlib() { lib '. "$FLEET_ROOT_DIR/scripts/replica-lib.sh"; c="$1"; shift; eval "$c"' "$@"; }
export FLEET_ROOT_DIR="$racine"
S=debian@192.0.2.10 D=debian@192.0.2.11
fresh
host "$S"; host "$D"
mkdir -p "$w/hosts/$S/vol/barking_gate-data/seeds"
echo "SECRET-SEED-100-xyz" > "$w/hosts/$S/vol/barking_gate-data/seeds/100.key"
echo "SECRET-SEED-110-xyz" > "$w/hosts/$S/vol/barking_gate-data/seeds/110.key"
echo "SECRET-GATE-xyz" > "$w/hosts/$S/vol/barking_gate-data/gate.key"
rlib 'stream_files "$1" barking_gate-data "$2" barking_gate-data gate.key seeds' "$S" "$D"
leak="$(grep -rlF "SECRET-" "$w" 2>/dev/null | grep -v "/vol/" || true)"
check stream_files_never_touches_local_disk eval '[ "$code" -eq 0 ] && [ -z "$leak" ] \
  && [ -z "$(ls -A "$w/tmpdir")" ] && ! says SECRET- \
  && grep -q "tar -cf - gate.key seeds" "$w/hosts/$S/ssh.log" \
  && grep -q -- "-xpf -" "$w/hosts/$D/ssh.log"'
rlib 'same_hashes "$1" barking_gate-data "$2" barking_gate-data gate.key seeds/ && volume_hashes "$2" barking_gate-data seeds/' "$S" "$D"
check stream_files_copies_a_directory eval '[ "$code" -eq 0 ] \
  && cmp -s "$w/hosts/$S/vol/barking_gate-data/seeds/110.key" "$w/hosts/$D/vol/barking_gate-data/seeds/110.key" \
  && [ "$(printf "%s\n" "$out" | grep -cE "^[0-9a-f]{64}  seeds/1[01]0.key$")" -eq 2 ]'
echo "other" > "$w/hosts/$D/vol/barking_gate-data/seeds/100.key"
rlib 'same_hashes "$1" barking_gate-data "$2" barking_gate-data gate.key seeds/' "$S" "$D"
check same_hashes_detects_a_mismatch [ "$code" -eq 1 ]
rlib 'volume_hashes "$1" barking_gate-data nothing.key' "$S"
check volume_hashes_fails_on_a_missing_file [ "$code" -ne 0 ]

# --- Task 6: fleet add --------------------------------------------------------

# A repository copy with a verified-release stand-in for 0.15.0 in dist/.
mkroot() {
  ROOT="$w/repo"
  mkdir -p "$ROOT/dist"
  cp -R "$racine/deploy" "$racine/docker" "$ROOT/"
  rm -rf "$ROOT/deploy/config" "$ROOT/deploy/.env"
  local b a
  local v
  for v in 0.15.0 0.16.0; do
    for a in x86_64 aarch64; do
      for b in node push gate; do echo "$b-$a-$v" > "$ROOT/dist/barking-$b-$v-$a-unknown-linux-musl"; done
    done
  done
  mkdir -p "$ROOT/scripts"
  printf '#!/bin/sh
echo "verify-release $*" >> "$FAKE_HOSTS/all.log"
exit "$(cat "$FAKE_HOSTS/verify-code" 2>/dev/null || echo 0)"
' \
    > "$ROOT/scripts/verify-release.sh"
  chmod +x "$ROOT/scripts/verify-release.sh"
  (cd "$ROOT/dist" && for b in barking-*; do printf '%s  %s\n' "$(cksum < "$b" | cut -d' ' -f1)" "$b"; done) > "$ROOT/dist/SHA256SUMS"
}
# A fresh server for add: no deployment, addresses on eth0.
newhost() { host "$1"; echo "$2" > "$w/hosts/$1/addr4"; }
# R: an existing relay copy (node,relay); G: an existing gate (node,gate).
R=debian@192.0.2.10 G=debian@192.0.2.11 T=debian@192.0.2.30
world_add() {
  fresh
  mkroot
  printf '%s\n' "$R ovh node,relay" "$G ovh node,gate" > "$inv"
  mkhost "$R" AAA 192.0.2.10 - BBB@192.0.2.11:4433
  mkhost "$G" BBB 192.0.2.11 - AAA@192.0.2.10:4433
  printf 'INFO barking_push: relay RELAYID started\n' > "$w/hosts/$R/relay.log"
  local rv="$w/hosts/$R/vol/barking_relay-secrets" gv="$w/hosts/$G/vol/barking_gate-data"
  mkdir -p "$rv" "$gv/seeds" "$w/hosts/$R/vol/barking_node-data" "$w/hosts/$G/vol/barking_node-data"
  echo RELAY-NODE-KEY > "$rv/node.key"; echo SEAL1 > "$rv/seal1.key"; echo APNS > "$rv/apns.p8"
  printf 'listen = ["0.0.0.0:4434"]\nnode_key_file = "/var/lib/barking-push/node.key"\nseal_keys = [\n  { id = 1, file = "/var/lib/barking-push/seal1.key" },\n]\n\n[apns]\nteam_id = "ABCDE12345"\nkey_id = "KLMNO12345"\ntopic = "com.nakocorp.barking"\nkey_file = "/var/lib/barking-push/apns.p8"\n' \
    > "$w/hosts/$R/home/barking/deploy/config/barking-push.toml"
  echo GATE-KEY > "$gv/gate.key"; echo GATE-NODE > "$gv/node.key"; echo SEED100 > "$gv/seeds/100.key"
  bulletin gate.barking.nakocorp.com 4435
  newhost "$T" 192.0.2.30
  echo CCC > "$w/hosts/$T/node-id"
  running
}
tlog() { cat "$w/hosts/$T/docker.log" 2>/dev/null; }

world_add
mkdir -p "$w/hosts/$T/vol/barking_node-data"; echo OLD-ID > "$w/hosts/$T/vol/barking_node-data/node.key"
printf 'INFO barking_node: node CCC started\n' > "$w/hosts/$T/node.log"
fleet add "$T" ovh node --version 0.15.0
check add_node_copies_release_and_keeps_existing_identity eval '[ "$code" -eq 0 ] \
  && [ "$(cat "$w/hosts/$T/vol/barking_node-data/node.key")" = OLD-ID ] && ! grep -q "node	init" <<<"$(tlog)" \
  && grep -qx "BARKING_VERSION=0.15.0" "$w/hosts/$T/home/barking/deploy/.env" \
  && [ -f "$w/hosts/$T/home/barking/dist/barking-node-0.15.0-x86_64-unknown-linux-musl" ] \
  && [ -f "$w/hosts/$T/home/barking/deploy/compose.yaml" ] \
  && grep -q "public_addr = \[\"192.0.2.30:4433\"\]" "$(toml "$T")" \
  && grep -q "^$T  *ovh  *node$" "$inv" && grep -q "compose	up	-d" <<<"$(tlog)"'

world_add
fleet add "$T" ovh node
check add_node_defaults_to_the_fleet_version_and_creates_an_identity eval '[ "$code" -eq 0 ] \
  && grep -qx "BARKING_VERSION=0.15.0" "$w/hosts/$T/home/barking/deploy/.env" && grep -q "node	init" <<<"$(tlog)"'

world_add
mkdir -p "$w/hosts/$T/vol/barking_node-data"
printf 'INFO barking_node: node CCC started\n' > "$w/hosts/$T/node.log"
fleet add "$T" ovh node,relay --version 0.15.0
check add_relay_on_a_host_with_a_node eval '[ "$code" -eq 0 ] \
  && cmp -s "$w/hosts/$R/vol/barking_relay-secrets/seal1.key" "$w/hosts/$T/vol/barking_relay-secrets/seal1.key" \
  && cmp -s "$w/hosts/$R/vol/barking_relay-secrets/apns.p8" "$w/hosts/$T/vol/barking_relay-secrets/apns.p8" \
  && grep -q "key_id = \"KLMNO12345\"" "$w/hosts/$T/home/barking/deploy/config/barking-push.toml" \
  && grep -q "compose	--profile	relay	up	-d" <<<"$(tlog)" \
  && jq -e "any(.[]; .name == \"push.barking.nakocorp.com\" and .content == \"192.0.2.30\")" "$w/cf/records.json" >/dev/null \
  && ! says APNS && ! says SEAL1'

world_add
fleet add "$T" ovh gate --version 0.15.0
check add_gate_copies_identity_and_seeds eval '[ "$code" -eq 0 ] \
  && cmp -s "$w/hosts/$G/vol/barking_gate-data/gate.key" "$w/hosts/$T/vol/barking_gate-data/gate.key" \
  && cmp -s "$w/hosts/$G/vol/barking_gate-data/seeds/100.key" "$w/hosts/$T/vol/barking_gate-data/seeds/100.key" \
  && [ ! -e "$w/hosts/$T/vol/barking_gate-data/days" ] \
  && grep -q "compose	--profile	gate	up	-d" <<<"$(tlog)" && ! grep -q "gate	init" <<<"$(tlog)" \
  && jq -e "any(.[]; .name == \"gate.barking.nakocorp.com\" and .content == \"192.0.2.30\")" "$w/cf/records.json" >/dev/null'
world_add
mkdir -p "$w/hosts/$G/vol/barking_gate-data/days"; echo DAY > "$w/hosts/$G/vol/barking_gate-data/days/99.der"
fleet add "$T" ovh gate --version 0.15.0
check add_gate_copies_days_while_the_source_has_them eval '[ "$code" -eq 0 ] \
  && cmp -s "$w/hosts/$G/vol/barking_gate-data/days/99.der" "$w/hosts/$T/vol/barking_gate-data/days/99.der"'

world_add
echo ls > "$w/hosts/$G/fail"
fleet add "$T" ovh gate --version 0.15.0
check add_gate_stops_when_the_source_cannot_be_listed eval '[ "$code" -eq 1 ] && says "$G: cannot list" \
  && [ ! -e "$w/hosts/$T/vol/barking_gate-data" ]'

world_add
printf '%s\n' "$R ovh node,relay" > "$inv"
fleet add "$T" ovh node,gate --version 0.15.0
check first_gate_runs_init eval '[ "$code" -eq 0 ] \
  && grep -q "gate	init	--data	/var/lib/barking-gate	--host	gate.barking.nakocorp.com	--port	4435" <<<"$(tlog)" \
  && says "\"host\":\"gate.barking.nakocorp.com\"" && says bulletin \
  && grep -qx "{\"id\":\"GATEID\",\"host\":\"gate.barking.nakocorp.com\",\"port\":4435,\"seal\":\"SEAL\"}" <<<"$out" \
  && grep -qx "@gate_id GATEID" "$(dirname "$inv")/fleet.state"'

world_add
echo timeout > "$w/probe/192.0.2.30:4435"
fleet add "$T" ovh gate --version 0.15.0
check add_does_not_publish_an_unreachable_service eval '[ "$code" -eq 1 ] && says "4433-4435" \
  && ! jq -e "any(.[]; .content == \"192.0.2.30\")" "$w/cf/records.json" >/dev/null'

world_add
touch "$w/hosts/$T/hashes-wrong"
fleet add "$T" ovh gate --version 0.15.0
check add_refuses_a_mismatched_key_hash eval '[ "$code" -eq 1 ] && says mismatch \
  && ! grep -q "profile	gate	up" <<<"$(tlog)" && [ ! -e "$w/hosts/$T/vol/barking_gate-data" ] \
  && ! grep -q "^$T " "$inv"'

world_add
fleet add "$T" ovh node,gate --version 0.15.0 --dry-run
check add_dry_run_changes_nothing eval '[ "$code" -eq 0 ] && [ ! -e "$w/hosts/$T/home/barking" ] && ! grep -q "^$T " "$inv" \
  && ! grep -qE "compose|run|volume" <<<"$(tlog)" && says "would"'

world_add
fleet add "$R" ovh node
check add_refuses_a_listed_host eval '[ "$code" -eq 2 ] && says "already"'

# --- Task 7: remove and set-roles ---------------------------------------------

# world_add, plus T running node, relay and gate (deployed by add).
world_full() {
  world_add
  fleet add "$T" ovh node,relay,gate --version 0.15.0
  [ "$code" -eq 0 ] || { echo "world_full: add failed: $out" >&2; exit 1; }
  : > "$w/all.log"
}
# Line of the first all.log line matching an extended regexp (999999 if none).
first() { grep -nE "$1" "$w/all.log" | head -n 1 | cut -d: -f1 | grep . || echo 999999; }
has_record() { jq -e --arg n "$1" --arg a "$2" 'any(.[]; .name == $n and .content == $a)' "$w/cf/records.json" >/dev/null; }

world_full
fleet remove "$T"
check remove_takes_dns_out_before_stopping eval '[ "$code" -eq 0 ] \
  && [ "$(first "^curl DELETE")" -lt "$(first "^docker $T compose.* stop")" ] \
  && [ "$(first "^docker $T compose.* stop")" -lt 999999 ] \
  && ! has_record push.barking.nakocorp.com 192.0.2.30 && ! has_record gate.barking.nakocorp.com 192.0.2.30 \
  && has_record push.barking.nakocorp.com 192.0.2.10 && has_record gate.barking.nakocorp.com 192.0.2.11 \
  && ! grep -q "^$T " "$inv"'
check remove_keeps_volumes_without_yes eval '[ -d "$w/hosts/$T/vol/barking_relay-secrets" ] \
  && [ -d "$w/hosts/$T/vol/barking_gate-data" ] && [ -d "$w/hosts/$T/vol/barking_node-data" ] \
  && says "docker volume rm"'

world_full
fleet remove "$T" --yes
check remove_yes_deletes_volumes eval '[ "$code" -eq 0 ] && [ ! -e "$w/hosts/$T/vol/barking_relay-secrets" ] \
  && [ ! -e "$w/hosts/$T/vol/barking_gate-data" ] && [ ! -e "$w/hosts/$T/vol/barking_node-data" ]'

world_add
before="$(cat "$inv")"
fleet remove "$R"
rc_relay=$code out_relay="$out"
fleet remove "$G"
check remove_refuses_the_last_relay_and_gate eval '[ "$rc_relay" -eq 1 ] && [ "$code" -eq 1 ] \
  && grep -q -- --last-relay <<<"$out_relay" && says --last-gate \
  && [ "$(cat "$inv")" = "$before" ] && ! grep -qs "^curl DELETE" "$w/curl.log" \
  && ! grep -q "stop" "$w/hosts/$R/docker.log" 2>/dev/null'
fleet remove "$G" --last-gate
check remove_last_gate_with_the_flag eval '[ "$code" -eq 0 ] && ! grep -q "^$G " "$inv"'

world_add
fleet remove debian@192.0.2.99
check remove_unknown_host_is_a_usage_error eval '[ "$code" -eq 2 ]'

world_add
fleet add "$T" ovh node,relay --version 0.15.0
: > "$w/all.log"
fleet set-roles "$T" node,gate
check set_roles_adds_and_removes eval '[ "$code" -eq 0 ] \
  && ! has_record push.barking.nakocorp.com 192.0.2.30 && has_record gate.barking.nakocorp.com 192.0.2.30 \
  && [ "$(first "^curl DELETE")" -lt "$(first "^docker $T compose.* stop.* relay")" ] \
  && [ "$(first "^docker $T compose.* stop.* relay")" -lt 999999 ] \
  && cmp -s "$w/hosts/$G/vol/barking_gate-data/gate.key" "$w/hosts/$T/vol/barking_gate-data/gate.key" \
  && grep -q "compose	--profile	gate	up	-d" "$w/hosts/$T/docker.log" \
  && grep -qE "^$T +ovh +node,gate$" "$inv"'
: > "$w/all.log"
fleet set-roles "$T" node,gate
check set_roles_unchanged_only_applies eval '[ "$code" -eq 0 ] && ! grep -qE "^curl DELETE|compose.* (stop|run|build)" "$w/all.log"'

# --- Task 8: check -------------------------------------------------------------

# world_full with the containers of R and G running, logs emptied.
world_check() {
  world_full
  printf 'barking-node-1 barking-node:0.15.0\nbarking-relay-1 barking-push:0.15.0\n' > "$w/hosts/$R/containers"
  printf 'barking-node-1 barking-node:0.15.0\nbarking-gate-1 barking-gate:0.15.0\n' > "$w/hosts/$G/containers"
  local h
  for h in "$R" "$G" "$T"; do : > "$w/hosts/$h/docker.log"; done
  : > "$w/curl.log"; : > "$w/gh.log"; : > "$w/all.log"
}
gap() { [ "$code" -eq 1 ] && grep -qF -- "$1" <<<"$(grep "^gap: " <<<"$out")"; }

world_check
fleet check
check check_clean_fleet_passes eval '[ "$code" -eq 0 ] && ! says "gap: " \
  && ! grep -qE "^curl (POST|DELETE|PUT|PATCH)" "$w/curl.log" && [ ! -s "$w/gh.log" ] \
  && ! grep -qE "(^|	)(up|stop|rm|down|create)(	|$)" <<<"$(cat "$w/hosts/$R/docker.log" "$w/hosts/$G/docker.log" "$w/hosts/$T/docker.log")" \
  && grep -qE "seed .*[0-9]+ days" <<<"$out"'

world_check
sed -i.bak "/barking-relay-1/d" "$w/hosts/$R/containers"
fleet check
check check_container_missing gap "$R: barking-relay-1 not running"

world_check
sed -i.bak "s/0.15.0/0.14.2/" "$w/hosts/$T/home/barking/deploy/.env"
fleet check
check check_version_differs gap "$T: version 0.14.2"

world_check
echo X >> "$w/hosts/$T/vol/barking_relay-secrets/seal1.key"
fleet check
check check_relay_key_hash_differs gap "$T: relay keys differ from $R (seal1.key)"

world_check
echo X >> "$w/hosts/$T/vol/barking_gate-data/seeds/100.key"
fleet check
check check_gate_seed_hash_differs gap "$T: gate identity or seeds differ from $G (seeds/100.key)"

# A gate migrated from a release before seeds: its first seed starts after
# the last key in days/, which serves today until then. Not a gap.
world_check
gv="$w/hosts/$G/vol/barking_gate-data"; tv="$w/hosts/$T/vol/barking_gate-data"
today=$(( $(date +%s) / 86400 ))
for v in "$gv" "$tv"; do
  rm -f "$v/seeds/"*.key; echo SEEDNEXT > "$v/seeds/$((today + 14)).key"
  mkdir -p "$v/days"; echo DAYKEY > "$v/days/$today.der"
done
fleet check
check check_migrated_gate_not_a_gap eval '[ "$code" -eq 0 ] && ! says "gap: " \
  && says "gate seed: none started yet; today'"'"'s key from days/, first seed on day $((today + 14))"'

# Neither a started seed nor a key for today in days/: a gap.
world_check
gv="$w/hosts/$G/vol/barking_gate-data"; tv="$w/hosts/$T/vol/barking_gate-data"
for v in "$gv" "$tv"; do
  rm -f "$v/seeds/"*.key; echo SEEDNEXT > "$v/seeds/$((today + 14)).key"
  mkdir -p "$v/days"; echo DAYKEY > "$v/days/$((today - 1)).der"
done
fleet check
check check_no_key_for_today_is_a_gap gap "$G: no current gate seed in barking_gate-data/seeds, and no key for today in days/"

world_check
mkdir -p "$w/keys"; echo '[{"day":1,"n":"OTHER"}]' > "$w/keys/192.0.2.30:4435"
fleet check
check check_gate_day_keys_differ gap "day keys of 192.0.2.30:4435 differ from 192.0.2.11:4435"

world_check
jq 'map(select(.name != "gate.barking.nakocorp.com" or .content != "192.0.2.30"))' "$w/cf/records.json" > "$w/r.tmp" && mv "$w/r.tmp" "$w/cf/records.json"
fleet check
check check_dns_differs gap "gate.barking.nakocorp.com: missing 192.0.2.30"

world_check
sed -i.bak "s/^bootstrap = .*/bootstrap = [\"OLD@198.51.100.1:4433\"]/" "$(toml "$R")"
fleet check
check check_bootstrap_differs gap "$R: bootstrap list differs"

world_check
bulletin gate.barking.nakocorp.com 4434
fleet check
check check_bulletin_gate_entry gap "bulletin announces gate.barking.nakocorp.com:4434"

world_check
echo timeout > "$w/probe/192.0.2.30:4434"
fleet check
check check_unreachable_service gap "$T: relay on 192.0.2.30:4434 does not answer"

# --- Task 9: deploy and rotate-gate-seed ------------------------------------------

# Finds each extended regexp in all.log after the line where the previous one matched.
in_order() {
  awk -v n="$#" 'BEGIN { for (i = 1; i <= n; i++) re[i] = ARGV[i]; ARGC = 1; k = 1 }
    k <= n && $0 ~ re[k] { k++ } END { exit !(k > n) }' "$@" < "$w/all.log"
}

world_check
echo 1 > "$w/verify-code"
fleet deploy 0.16.0
check deploy_verifies_the_release_first eval '[ "$code" -eq 1 ] \
  && grep -q "^verify-release 0.16.0 --from-dir $ROOT/dist" <<<"$(head -n 1 "$w/all.log")" \
  && [ "$(grep -cv "^verify-release" "$w/all.log")" -eq 0 ]'

world_check
fleet deploy 0.16.0
check deploy_canary_then_the_rest eval '[ "$code" -eq 0 ] \
  && in_order "^verify-release" "^docker $R compose.* up -d --build" "^barking gate-keys 192.0.2.10:4434" "^docker ($G|$T) compose.* up" \
  && ! in_order "^docker ($G|$T) compose.* up" "^docker $R compose.* up -d --build" \
  && grep -q "^BARKING_VERSION=0.16.0$" "$w/hosts/$R/home/barking/deploy/.env" \
  && grep -q "^BARKING_VERSION=0.16.0$" "$w/hosts/$G/home/barking/deploy/.env" \
  && grep -q "^BARKING_VERSION=0.16.0$" "$w/hosts/$T/home/barking/deploy/.env"'
check deploy_takes_each_relay_and_gate_out_of_dns_around_its_update in_order \
  "^curl DELETE" "^docker $R compose.* up -d --build" "^barking gate-keys 192.0.2.10:4434" "^curl POST" \
  "^curl DELETE" "^docker $G compose.* up -d --build" "^barking gate-keys 192.0.2.11:4435" "^curl POST" \
  "^curl DELETE" "^docker $T compose.* up -d --build" "^barking gate-keys 192.0.2.30:443[45]" "^curl POST"

world_check
echo timeout > "$w/probe/192.0.2.10:4434"
fleet deploy 0.16.0
check deploy_stops_after_a_failed_canary eval '[ "$code" -eq 1 ] && says "$R" \
  && ! grep -qE "^docker ($G|$T) compose" "$w/all.log" \
  && grep -q "^BARKING_VERSION=0.15.0$" "$w/hosts/$G/home/barking/deploy/.env"'

world_check
fleet deploy 0.16.0 --canary debian@192.0.2.99
check deploy_unknown_canary_is_a_usage_error eval '[ "$code" -eq 2 ]'

world_check
fleet rotate-gate-seed --start 30000
check rotate_draws_once_and_copies_everywhere eval '[ "$code" -eq 0 ] \
  && [ "$(cat "$w/hosts/$G/docker.log" "$w/hosts/$T/docker.log" | grep -c "seed-new")" -eq 1 ] \
  && grep -q -- "--start	30000" <<<"$(grep -h "seed-new" "$w/hosts/$G/docker.log" "$w/hosts/$T/docker.log")" \
  && [ -s "$w/hosts/$G/vol/barking_gate-data/seeds/30000.key" ] \
  && cmp -s "$w/hosts/$G/vol/barking_gate-data/seeds/30000.key" "$w/hosts/$T/vol/barking_gate-data/seeds/30000.key"'

world_check
fleet rotate-gate-seed --start $(( $(date +%s) / 86400 + 3 ))
check rotate_refuses_a_near_start_without_now eval '[ "$code" -eq 2 ] && says "--now" \
  && ! grep -q "seed-new" "$w/all.log"'

world_check
today=$(( $(date +%s) / 86400 ))
fleet rotate-gate-seed --start "$today" --now
check rotate_now_allows_a_near_start eval '[ "$code" -eq 0 ] && says "cuts" \
  && grep -q -- "--now" <<<"$(grep -h "seed-new" "$w/hosts/$G/docker.log" "$w/hosts/$T/docker.log")" \
  && cmp -s "$w/hosts/$G/vol/barking_gate-data/seeds/$today.key" "$w/hosts/$T/vol/barking_gate-data/seeds/$today.key"'

world_check
fleet rotate-gate-seed
check rotate_default_start_is_the_gates eval '[ "$code" -eq 0 ] \
  && ! grep -q -- "--start" <<<"$(grep -h "seed-new" "$w/hosts/$G/docker.log" "$w/hosts/$T/docker.log")" \
  && cmp -s "$w/hosts/$G/vol/barking_gate-data/seeds/20015.key" "$w/hosts/$T/vol/barking_gate-data/seeds/20015.key"'

# --- Task 10: OS updates ------------------------------------------------------------

lib 'for i in 0 1 11 12; do reboot_time "$i"; done'
check reboot_times_are_spread eval '[ "$out" = "$(printf "02:00\n02:20\n05:40\n02:00")" ]'

fresh
for i in 0 1 2 3 4 5 6 7 8 9 10 11 12; do
  r=node; [ "$i" -eq 0 ] || [ "$i" -eq 12 ] && r=node,gate
  printf 'debian@192.0.2.%s ovh %s\n' "$((i + 100))" "$r" >> "$inv"
done
lib 'fleet_load "$BARKING_FLEET"; fleet_reboot_time debian@192.0.2.100; fleet_reboot_time debian@192.0.2.112; fleet_reboot_time debian@192.0.2.101'
check reboot_time_never_shared_by_the_only_two_copies eval '[ "$code" -eq 0 ] \
  && [ "$(printf "%s\n" "$out" | sed -n 1p)" != "$(printf "%s\n" "$out" | sed -n 2p)" ] \
  && [ "$(printf "%s\n" "$out" | sed -n 1p)" = 02:00 ] && [ "$(printf "%s\n" "$out" | sed -n 3p)" = 02:20 ]'

lib 'fleet_load "$BARKING_FLEET"; apt_conf debian@192.0.2.101'
check apt_conf_has_the_six_lines eval '[ "$out" = "$(printf "%s\n" "APT::Periodic::Update-Package-Lists \"1\";" "APT::Periodic::Unattended-Upgrade \"1\";" "Unattended-Upgrade::Origins-Pattern:: \"origin=Docker,label=Docker CE,archive=\${distro_codename}\";" "Unattended-Upgrade::Automatic-Reboot \"true\";" "Unattended-Upgrade::Automatic-Reboot-WithUsers \"true\";" "Unattended-Upgrade::Automatic-Reboot-Time \"02:20\";")" ]'

conf() { printf '%s' "$w/hosts/$1/root/etc/apt/apt.conf.d/52barking-fleet"; }
world3
fleet apply
first_tees="$(grep -c "^sudo .* tee " "$w/all.log" || true)"
fleet apply
check apply_writes_the_apt_conf_once eval '[ "$code" -eq 0 ] && [ "$first_tees" -eq 3 ] \
  && [ "$(grep -c "^sudo .* tee " "$w/all.log")" -eq 3 ] \
  && grep -qx "Unattended-Upgrade::Automatic-Reboot-Time \"02:20\";" "$(conf "$B")"'

world3
touch "$w/hosts/$C/no-sudo"
fleet apply
check apply_skips_os_steps_without_passwordless_sudo eval '[ "$code" -eq 1 ] \
  && grep -q NOPASSWD <<<"$(grep "$C" <<<"$out")" \
  && [ ! -e "$(conf "$C")" ] && [ -e "$(conf "$A")" ] && says "BARKING_BOOTSTRAP_NODES"'

world_check
mkdir -p "$w/hosts/$R/root/var/run"; touch "$w/hosts/$R/root/var/run/reboot-required"
fleet os-upgrade "$R"
check os_upgrade_order_per_host eval '[ "$code" -eq 0 ] && in_order "^curl DELETE" "^apt-get $R update" \
  "^apt-get $R .*full-upgrade" "^systemctl $R reboot" "^ssh $R " "^barking gate-keys 192.0.2.10:4434" "^curl POST" \
  && grep -q "\"192.0.2.10\"" "$w/cf/records.json" && ! grep -qE "^apt-get ($G|$T)" "$w/all.log"'

world_check
fleet os-upgrade "$G" --reboot
check os_upgrade_reboot_forced eval '[ "$code" -eq 0 ] && grep -q "^systemctl $G reboot" "$w/all.log"'

world_check
fleet os-upgrade "$G"
check os_upgrade_no_reboot_when_not_needed eval '[ "$code" -eq 0 ] && grep -q "^apt-get $G .*full-upgrade" "$w/all.log" \
  && ! grep -q "^systemctl .* reboot" "$w/all.log"'

world_check
echo forever > "$w/hosts/$R/reboot-down"
fleet os-upgrade --reboot
check os_upgrade_stops_on_a_host_that_does_not_come_back eval '[ "$code" -eq 1 ] && says "$R" \
  && ! jq -e "any(.[]; .name == \"push.barking.nakocorp.com\" and .content == \"192.0.2.10\")" "$w/cf/records.json" >/dev/null \
  && ! grep -qE "^apt-get ($G|$T)" "$w/all.log"'

world_check
touch "$w/hosts/$G/no-sudo"
fleet os-upgrade "$G"
check os_upgrade_skips_a_host_without_sudo eval '[ "$code" -eq 1 ] && says NOPASSWD && ! grep -q "^curl DELETE" "$w/all.log"'

world_check
printf '%s\n' libc6 openssl tzdata curl > "$w/hosts/$T/pending"
mkdir -p "$w/hosts/$T/root/var/run" "$w/hosts/$T/root/etc" "$w/hosts/$T/root/proc"
touch "$w/hosts/$T/root/var/run/reboot-required"
echo 'VERSION_ID="13"' > "$w/hosts/$T/root/etc/os-release"; echo "864000.5 1.0" > "$w/hosts/$T/root/proc/uptime"
fleet check
check check_reports_pending_updates_and_reboot eval '[ "$code" -eq 0 ] \
  && [ -n "$(printf "%s\n" "$out" | grep "$T" | grep "Debian 13" | grep "up 10 days" | grep "4 pending" | grep "reboot required")" ]'

world_check
rm -f "$(conf "$R")"
fleet check
check check_reports_a_missing_apt_conf gap "$R: /etc/apt/apt.conf.d/52barking-fleet"

# --- Final review fixes ----------------------------------------------------------------

world_check
rm "$w/hosts/$T/home/barking/deploy/.env"
fleet check
check check_survives_a_broken_host eval 'gap "$T: version none" && says "check: " && says "gate seed"'

world_add
fleet apply
: > "$w/all.log"
fleet deploy 0.16.0
check deploy_keeps_the_only_copy_in_dns eval '[ "$code" -eq 0 ] && ! grep -q "^curl DELETE" "$w/all.log" \
  && says "only copy" && has_record push.barking.nakocorp.com 192.0.2.10 && has_record gate.barking.nakocorp.com 192.0.2.11'

world_check
touch "$w/hosts/$R/reboot-late"
fleet os-upgrade "$R" --reboot
check os_upgrade_waits_for_a_new_boot eval '[ "$code" -eq 1 ] && says "did not come back" \
  && ! has_record push.barking.nakocorp.com 192.0.2.10'

fresh
lib 'probe 192.0.2.1:4434 -'
c1=$code
lib 'probe 192.0.2.1:4434 BAD'
check probe_fails_without_a_usable_identifier eval '[ "$c1" -ne 0 ] && [ "$code" -ne 0 ] && says "Invalid"'

world_check
touch "$w/hosts/$T/no-unattended"
fleet check
check check_reports_missing_unattended_upgrades gap "$T: unattended-upgrades is not installed"

world_check
touch "$w/hosts/$T/no-unattended"
fleet apply
check apply_installs_unattended_upgrades eval '[ "$code" -eq 0 ] && [ ! -e "$w/hosts/$T/no-unattended" ] \
  && grep -q "^apt-get $T .*install.* unattended-upgrades" "$w/all.log"'

# --- Deferred minors -------------------------------------------------------------------

# M1, M4: discovered addresses are checked, IPv6 written canonically.
lib 'ipv6_canon 2001:0DB8:0:0:0:0:0:10; ipv6_canon 2001:db8:0:1:0:0:0:1; ipv6_canon ::1; ipv6_canon FE80:0:0:0:1:0:0:0'
c1="$out"
lib 'ipv6_canon 2001:db8::1::2'
check ipv6_canon_follows_rfc5952 eval '[ "$c1" = "$(printf "%s\n" 2001:db8::10 2001:db8:0:1::1 ::1 fe80::1:0:0:0)" ] && [ "$code" -ne 0 ]'

world3
sed -i.bak "s/^public_addr = .*/public_addr = [\"192.0.2.10:4433\", \"[2001:0DB8:0:0:0:0:0:0010]:4433\"]/" "$(toml "$A")"
sed -i.bak "s/^public_addr = .*/public_addr = [\"node.example.org:4433\"]/" "$(toml "$C")"
echo 203.0.113.20 > "$w/hosts/$C/addr4"
lib 'fleet_load "$BARKING_FLEET"; discover "$1"; discover "$2"; state_get "$1" ipv6; state_get "$2" ipv4' "$A" "$C"
check discover_checks_and_canonicalizes_addresses eval '[ "$(printf "%s\n" "$out" | tail -n 2)" = "$(printf "%s\n" 2001:db8::10 203.0.113.20)" ] \
  && grep -q "node.example.org" <<<"$(grep "$C" <<<"$out")"'

# M2: odd remote file names and versions are not reused.
world_add
echo X > "$w/hosts/$R/vol/barking_relay-secrets/seal2 x.key"
sed -i.bak "s/^BARKING_VERSION=.*/BARKING_VERSION=0.15.0;touch \/tmp\/pwned/" "$w/hosts/$R/home/barking/deploy/.env"
fleet add "$T" ovh node,relay
check add_ignores_odd_remote_names_and_versions eval 'says "odd BARKING_VERSION" \
  && [ ! -e "$w/hosts/$T/vol/barking_relay-secrets/seal2 x.key" ] && [ -e "$w/hosts/$T/vol/barking_relay-secrets/seal1.key" ] \
  && grep -qx "BARKING_VERSION=0.15.0" "$w/hosts/$T/home/barking/deploy/.env"'

# M3: --yes never destroys the last copy's keys.
world_add
fleet remove "$R" --last-relay --yes
check remove_refuses_yes_with_the_last_copy eval '[ "$code" -eq 2 ] && says "--yes" && grep -q "^$R " "$inv"'

# M5: an empty inventory.
fresh
: > "$inv"
fleet deploy 0.15.0
c1=$code o1="$out"
fleet os-upgrade
check empty_inventory_is_a_clean_error eval '[ "$c1" -eq 1 ] && [ "$code" -eq 1 ] && says "inventory is empty" \
  && grep -q "inventory is empty" <<<"$o1" && ! says "unbound"'

# M6: deploy and os-upgrade take the same canary, the first host with a relay.
world_check
printf '%s\n' "$G ovh node,gate" "$T ovh relay,gate" "$R ovh node,relay" > "$inv"
fleet deploy 0.16.0 --dry-run
check deploy_canary_is_the_first_relay eval '[ "$code" -eq 0 ] && says "on $T (canary)"'

# M7: container restarts reported; a relay copy with another identity is a gap.
world_check
mkdir -p "$w/hosts/$T/restarts"; echo 3 > "$w/hosts/$T/restarts/barking-relay-1"
fleet check
check check_reports_container_restarts eval '[ "$code" -eq 0 ] && grep -q "barking-relay-1 restarted 3 times" <<<"$(grep "$T" <<<"$out")"'
world_check
echo wrongid > "$w/probe/192.0.2.30:4434"
fleet check
check check_finds_a_relay_with_another_identity gap "$T: relay on 192.0.2.30:4434 answers with another identity"

# M8: add verifies the release first.
world_add
echo 1 > "$w/verify-code"
fleet add "$T" ovh node --version 0.15.0
check add_verifies_the_release_first eval '[ "$code" -eq 1 ] && [ ! -e "$w/hosts/$T/home/barking" ] && ! grep -q "^$T " "$inv" \
  && grep -q "^verify-release 0.15.0 --from-dir" "$w/all.log"'

# M9: --dry-run leaves fleet.state alone.
world3
fleet apply --dry-run
check dry_run_writes_no_state eval '[ "$code" -eq 0 ] && [ ! -e "$(dirname "$inv")/fleet.state" ]'

[ "$echecs" -eq 0 ] || { echo "$echecs failure(s)" >&2; exit 1; }
echo "all fleet checks passed"
