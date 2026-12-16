# shellcheck shell=bash
# The NakoCorp fleet tool's functions (scripts/fleet.sh): inventory, state
# cache, bootstrap lists, DNS plan, and the remote steps. Sourced, never run.
# Bash 3.2 (macOS). See docs/en/server/fleet.md.

fleet_lib_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# Address checks, ssh_dest.
# shellcheck source=scripts/deploy-lib.sh
. "$fleet_lib_dir/deploy-lib.sh"

# Default: the private Scripts repository cloned next to this one.
FLEET_FILE="${BARKING_FLEET:-$(cd "$fleet_lib_dir/../.." && pwd)/Scripts/fleet.conf}"
: "${FLEET_NODE_PORT:=4433}" "${FLEET_RELAY_PORT:=4434}" "${FLEET_GATE_PORT:=4435}"
: "${FLEET_PUSH_NAME:=push.barking.nakocorp.com}" "${FLEET_GATE_NAME:=gate.barking.nakocorp.com}"
# Set by scripts/fleet.sh: 1 prints what would change instead of changing it.
: "${FLEET_DRY_RUN:=0}"

fleet_err() { echo "error: $*" >&2; }
fleet_dry() { [ "$FLEET_DRY_RUN" -eq 1 ]; }

# --- inventory --------------------------------------------------------------

FLEET_SSH=() FLEET_PROVIDER=() FLEET_ROLES=()

# True if $1 is a comma-separated, non-empty set of node, relay, gate, each
# at most once.
fleet_valid_roles() {
  local IFS=, r seen=","
  case "$1" in '' | ,* | *, | *,,*) return 1 ;; esac
  for r in $1; do
    case "$r" in node | relay | gate) ;; *) return 1 ;; esac
    case "$seen" in *",$r,"*) return 1 ;; esac
    seen="$seen$r,"
  done
}

# Loads the inventory FILE into FLEET_SSH, FLEET_PROVIDER and FLEET_ROLES
# (aligned indexes). Exits with code 2, naming the line, on any error:
# nothing is changed and no host is contacted before the inventory is valid.
fleet_load() {
  local file="$1" line ln=0 a b c extra i
  FLEET_SSH=() FLEET_PROVIDER=() FLEET_ROLES=()
  [ -f "$file" ] || { fleet_err "no inventory at $file (BARKING_FLEET)"; exit 2; }
  while IFS= read -r line || [ -n "$line" ]; do
    ln=$((ln + 1))
    line="${line%%#*}"
    a="" b="" c="" extra=""
    read -r a b c extra <<EOF
$line
EOF
    [ -n "$a" ] || continue
    [ -n "$c" ] && [ -z "$extra" ] || { fleet_err "$file line $ln: expected 'ssh provider roles'"; exit 2; }
    ssh_dest "$a" || { fleet_err "$file line $ln: invalid ssh destination $a"; exit 2; }
    case "$b" in ovh | netcup) ;; *) fleet_err "$file line $ln: unknown provider $b (ovh or netcup)"; exit 2 ;; esac
    fleet_valid_roles "$c" || { fleet_err "$file line $ln: invalid roles $c (node, relay, gate, comma-separated)"; exit 2; }
    i=0
    while [ "$i" -lt "${#FLEET_SSH[@]}" ]; do
      [ "${FLEET_SSH[$i]}" != "$a" ] || { fleet_err "$file line $ln: $a is listed twice"; exit 2; }
      i=$((i + 1))
    done
    FLEET_SSH+=("$a") FLEET_PROVIDER+=("$b") FLEET_ROLES+=("$c")
  done < "$file"
}

# Index of SSH in the loaded inventory, or fails.
fleet_index() {
  local i=0
  while [ "$i" -lt "${#FLEET_SSH[@]}" ]; do
    [ "${FLEET_SSH[$i]}" != "$1" ] || { echo "$i"; return 0; }
    i=$((i + 1))
  done
  return 1
}

# True if SSH has ROLE in the loaded inventory.
fleet_has_role() {
  local i
  i="$(fleet_index "$1")" || return 1
  case ",${FLEET_ROLES[$i]}," in *",$2,"*) return 0 ;; *) return 1 ;; esac
}

# Prints the ssh destination of every host with ROLE, in inventory order.
fleet_with_role() {
  local i=0
  while [ "$i" -lt "${#FLEET_SSH[@]}" ]; do
    case ",${FLEET_ROLES[$i]}," in *",$1,"*) echo "${FLEET_SSH[$i]}" ;; esac
    i=$((i + 1))
  done
}

# Rewrites the inventory with awk, keeping comments and other lines.
fleet_rewrite() { # awk-program [awk options]...
  local prog="$1" tmpf
  shift
  tmpf="$(mktemp "$FLEET_FILE.XXXXXX")"
  awk "$@" "$prog" "$FLEET_FILE" > "$tmpf" && mv "$tmpf" "$FLEET_FILE"
}
fleet_add_line() { printf '%-26s %-9s %s\n' "$1" "$2" "$3" >> "$FLEET_FILE"; }
fleet_remove_line() {
  # shellcheck disable=SC2016 # awk program
  fleet_rewrite '{ l = $0; sub(/#.*/, "", l); split(l, f, " ") } f[1] != s { print }' -v s="$1"
}
fleet_set_roles_line() {
  # shellcheck disable=SC2016 # awk program
  fleet_rewrite '{ l = $0; sub(/#.*/, "", l); n = split(l, f, " ") }
    n >= 3 && f[1] == s { printf "%-26s %-9s %s\n", f[1], f[2], r; next } { print }' -v s="$1" -v r="$2"
}

# --- state cache ------------------------------------------------------------

# fleet.state, next to the inventory: `ssh ipv4 ipv6 node_id` per host ('-'
# when unknown), and `@key value` lines for the fleet-wide values.
fleet_state_file() { echo "$(dirname "$FLEET_FILE")/fleet.state"; }

state_get() { # SSH ipv4|ipv6|node_id
  local col v
  case "$2" in ipv4) col=2 ;; ipv6) col=3 ;; node_id) col=4 ;; *) return 2 ;; esac
  v="$(awk -v s="$1" -v c="$col" '$1 == s { print $c; exit }' "$(fleet_state_file)" 2>/dev/null)"
  echo "${v:--}"
}
state_set() { # SSH FIELD VALUE
  local f a4 a6 id tmpf
  f="$(fleet_state_file)"
  [ -e "$f" ] || : > "$f"
  a4="$(state_get "$1" ipv4)" a6="$(state_get "$1" ipv6)" id="$(state_get "$1" node_id)"
  case "$2" in ipv4) a4="${3:--}" ;; ipv6) a6="${3:--}" ;; node_id) id="${3:--}" ;; *) return 2 ;; esac
  tmpf="$(mktemp "$f.XXXXXX")"
  awk -v s="$1" '$1 != s' "$f" > "$tmpf"
  printf '%s %s %s %s\n' "$1" "$a4" "$a6" "$id" >> "$tmpf"
  mv "$tmpf" "$f"
}
state_global_get() { # KEY
  local f
  f="$(fleet_state_file)"
  [ -e "$f" ] || return 0
  awk -v k="@$1" '$1 == k { sub(/^[^ ]+ /, ""); print; exit }' "$f"
}
state_global_set() { # KEY VALUE
  local f tmpf
  f="$(fleet_state_file)"
  [ -e "$f" ] || : > "$f"
  tmpf="$(mktemp "$f.XXXXXX")"
  awk -v k="@$1" '$1 != k' "$f" > "$tmpf"
  printf '@%s %s\n' "$1" "$2" >> "$tmpf"
  mv "$tmpf" "$f"
}

# --- bootstrap lists and census seeds ----------------------------------------

# Reads `<id>@<addr>` lines (sorted by identifier) on stdin and prints at most
# 8 of them: those that follow ID in circular order, never ID itself. Stable:
# adding a node changes at most one entry of each list.
bootstrap_for() {
  awk -v me="$1" -v max=8 '
    { e = $0; id = e; sub(/@.*/, "", id); if (id == me) { pos = n; next } ids[n] = id; all[n++] = e
      if (pos == "" && id > me) pos = n - 1 }
    END {
      if (n == 0) exit
      if (pos == "") pos = n
      k = (n < max) ? n : max
      for (i = 0; i < k; i++) print all[(pos + i) % n]
    }'
}

# Prints `<id>@<ipv4>:4433` for every node of the loaded inventory whose
# identifier and IPv4 are cached, sorted, separated by spaces (the census
# seeds of the Website repository).
seeds_value() {
  local s id a4 out=""
  for s in $(fleet_with_role node); do
    id="$(state_get "$s" node_id)" a4="$(state_get "$s" ipv4)"
    [ "$id" != - ] && [ "$a4" != - ] || continue
    out="$out$id@$a4:$FLEET_NODE_PORT
"
  done
  printf '%s' "$out" | sort | tr '\n' ' ' | sed 's/ $//'
  echo
}

# Prints the entries of the `bootstrap` list of the [dht] table of the node
# configuration FILE, one per line (nothing without a list).
node_toml_bootstrap() {
  awk '
    /^[[:space:]]*\[/ { dht = ($0 ~ /^[[:space:]]*\[dht\][[:space:]]*(#.*)?$/); inlist = 0; next }
    dht && !inlist && /^[[:space:]]*bootstrap[[:space:]]*=/ { inlist = 1; sub(/^[^=]*=/, "") }
    inlist {
      line = $0; sub(/#.*/, "", line)
      while (match(line, /"[^"]*"/)) { print substr(line, RSTART + 1, RLENGTH - 2); line = substr(line, RSTART + RLENGTH) }
      if ($0 ~ /\]/) inlist = 0
    }' "$1"
}

# --- DNS (Cloudflare) ---------------------------------------------------------

: "${FLEET_CF_API:=https://api.cloudflare.com/client/v4}" "${FLEET_CF_ZONE_NAME:=nakocorp.com}"
FLEET_CF_ZONE=""

# Prints the Cloudflare API token: CLOUDFLARE_API_TOKEN, else the macOS
# keychain item barking-fleet-cloudflare. Never logged; fails (code 1)
# without one.
cf_token() {
  local t="${CLOUDFLARE_API_TOKEN:-}"
  [ -n "$t" ] || t="$(security find-generic-password -s barking-fleet-cloudflare -w 2>/dev/null)" || t=""
  [ -n "$t" ] || {
    fleet_err "no Cloudflare token: set CLOUDFLARE_API_TOKEN, or add it to the keychain:"
    echo "  security add-generic-password -s barking-fleet-cloudflare -a fleet -w" >&2
    exit 1
  }
  printf '%s\n' "$t"
}

# Calls the Cloudflare API: METHOD PATH [JSON]. The token goes to curl on
# its standard input (`--config -`), never on a command line.
cf_api() {
  local tok method="$1" path="$2"
  tok="$(cf_token)" || exit 1
  set -- -sS --fail-with-body --config - -X "$method" -H "Content-Type: application/json" ${3:+--data "$3"} "$FLEET_CF_API$path"
  printf 'header = "Authorization: Bearer %s"\n' "$tok" | curl "$@"
}

cf_zone() {
  [ -n "$FLEET_CF_ZONE" ] || FLEET_CF_ZONE="$(cf_api GET "/zones?name=$FLEET_CF_ZONE_NAME" | jq -r '.result[0].id // empty')"
  [ -n "$FLEET_CF_ZONE" ] || { fleet_err "Cloudflare: no zone $FLEET_CF_ZONE_NAME"; return 1; }
}

# Prints the A and AAAA records of exactly NAME as [{id,type,content}].
cf_records() {
  local json
  cf_zone || return 1
  json="$(cf_api GET "/zones/$FLEET_CF_ZONE/dns_records?name=$1&per_page=100")" || { fleet_err "Cloudflare: cannot list $1"; return 1; }
  printf '%s' "$json" | jq -c --arg n "$1" '[.result[] | select(.name == $n and (.type == "A" or .type == "AAAA")) | {id, type, content}]'
}

# Prints the changes that make NAME's A and AAAA records exactly the
# addresses WANTED (space-separated): `create A|AAAA ADDR` then `delete ID`.
# CURRENT is cf_records' JSON. No side effect.
dns_plan() {
  local name="$1" wanted="$2" current="$3" a t
  : "$name"
  for a in $wanted; do
    case "$a" in *:*) t=AAAA ;; *) t=A ;; esac
    printf '%s' "$current" | jq -e --arg t "$t" --arg a "$a" 'any(.[]; .type == $t and .content == $a)' >/dev/null \
      || echo "create $t $a"
  done
  printf '%s' "$current" | jq -r --arg w " $wanted " '.[] | .content as $c | select(($w | contains(" " + $c + " ")) | not) | "delete " + .id'
}

# Makes NAME's records exactly WANTED: creates first, then deletes (never an
# empty name in between). With --dry-run, only prints the plan.
dns_apply() {
  local name="$1" wanted="$2" current plan line t a
  cf_zone || return 1
  current="$(cf_records "$name")" || return 1
  plan="$(dns_plan "$name" "$wanted" "$current")"
  [ -n "$plan" ] || return 0
  if fleet_dry; then
    printf '%s\n' "$plan" | sed "s/^/would $name: /"
    return 0
  fi
  while IFS= read -r line; do
    case "$line" in
      create\ *)
        t="${line#create }"; a="${t#* }"; t="${t%% *}"
        echo "dns: $name $t $a" >&2
        cf_api POST "/zones/$FLEET_CF_ZONE/dns_records" \
          "{\"type\":\"$t\",\"name\":\"$name\",\"content\":\"$a\",\"ttl\":60,\"proxied\":false}" >/dev/null \
          || { fleet_err "Cloudflare: cannot add $t $a to $name"; return 1; }
        ;;
    esac
  done <<EOF2
$plan
EOF2
  while IFS= read -r line; do
    case "$line" in
      delete\ *)
        echo "dns: $name removes record ${line#delete }" >&2
        cf_api DELETE "/zones/$FLEET_CF_ZONE/dns_records/${line#delete }" >/dev/null \
          || { fleet_err "Cloudflare: cannot remove a record of $name"; return 1; }
        ;;
    esac
  done <<EOF2
$plan
EOF2
}

# --- remote hosts -------------------------------------------------------------

# Runs a command on a host over ssh, in batch mode (fails instead of asking
# for a password). `on` gives it no standard input; `on_in` passes ours.
on() { local h="$1"; shift; ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$h" "$@" </dev/null; }
on_in() { local h="$1"; shift; ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$h" "$@"; }

# A path on the remote host, expanded there.
# shellcheck disable=SC2088
FLEET_NODE_TOML="~/barking/deploy/config/barking-node.toml"
FLEET_DOWN=" "

# True if SSH did not answer during this run.
fleet_is_down() { case "$FLEET_DOWN" in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

# Reads on SSH its public IPv4 and IPv6 (the node configuration's
# public_addr, else the addresses of the default route's interface, as the
# preflight of Scripts/barking-lib.sh) and its node identifier (the last
# `node <id> started` of the node's log), and caches them in fleet.state.
# Fails, marking the host down, if it does not answer.
discover() {
  local s="$1" out line v4="" v6="" id="" a
  # shellcheck disable=SC2016 # remote script
  out="$(on "$s" 'f=~/barking/deploy/config/barking-node.toml
if [ -f "$f" ]; then
  sed -n "s/^[[:space:]]*public_addr[[:space:]]*=[[:space:]]*\[\(.*\)\].*/\1/p" "$f" | tr "," "\n" | tr -d " \"" | sed "s/^/addr=/"
fi
iface="$(ip -o -4 route show default 2>/dev/null | awk "{print \$5; exit}")"
if [ -n "$iface" ]; then
  echo "v4=$(ip -o -4 addr show dev "$iface" scope global | awk "{print \$4; exit}" | cut -d/ -f1)"
  echo "v6=$(ip -o -6 addr show dev "$iface" scope global -temporary -deprecated -tentative | awk "{print \$4; exit}" | cut -d/ -f1)"
fi
docker logs barking-node-1 2>&1 | sed -n "s/.*node \([A-Za-z0-9]*\) started.*/id=\1/p" | tail -n 1
echo ok=1')" || out=""
  case "$out" in
    *ok=1*) ;;
    *) FLEET_DOWN="$FLEET_DOWN$s "; return 1 ;;
  esac
  local cv4="" cv6=""
  while IFS= read -r line; do
    case "$line" in
      addr=\[*\]:*) a="${line#addr=[}"; v6="${a%]:*}" ;;
      addr=*.*:*) a="${line#addr=}"; v4="${a%:*}" ;;
      v4=?*) cv4="${line#v4=}" ;;
      v6=?*) cv6="${line#v6=}" ;;
      id=?*) id="${line#id=}" ;;
    esac
  done <<EOF2
$out
EOF2
  [ -n "$v4$v6" ] || { v4="$cv4" v6="$cv6"; }
  state_set "$s" ipv4 "$v4"
  state_set "$s" ipv6 "$v6"
  [ -z "$id" ] || state_set "$s" node_id "$id"
}

# The public addresses of SSH (cached), IPv4 then IPv6.
fleet_addrs() {
  local a
  a="$(state_get "$1" ipv4)"; [ "$a" = - ] || echo "$a"
  a="$(state_get "$1" ipv6)"; [ "$a" = - ] || echo "$a"
}
# ADDR:PORT for a bare address (IPv6 in brackets).
fleet_hostport() { case "$1" in *:*) echo "[$1]:$2" ;; *) echo "$1:$2" ;; esac; }

# True if the service at ADDR:PORT answers a QUIC handshake from here: only
# `does not respond in time` means it does not (a wrong identifier is a
# refused handshake, still an answer).
probe() {
  local out
  out="$(barking gate-keys "$1" "$2" 2>&1)" && return 0
  case "$out" in *"does not respond in time"*) return 1 ;; *) return 0 ;; esac
}

# The online moderation bulletin's first gate entry, as JSON (empty if none).
FLEET_BULLETIN_URL="${FLEET_BULLETIN_URL:-https://www.nakocorp.com/moderation/bulletin.json}"
bulletin_gate() {
  curl -sS --fail "$FLEET_BULLETIN_URL" 2>/dev/null | jq -c '.payload | gsub("-"; "+") | gsub("_"; "/")
    | (if length % 4 == 0 then . else . + ("=" * (4 - length % 4)) end) | @base64d | fromjson
    | .admission.gates[0] // empty' 2>/dev/null || true
}

# A node identifier to dial when probing (any valid one: a wrong identifier
# still proves the address answers).
fleet_probe_id() {
  local id="${1:-}" s
  [ -z "$id" ] || [ "$id" = - ] || { echo "$id"; return; }
  for s in ${FLEET_SSH[@]+"${FLEET_SSH[@]}"}; do
    id="$(state_get "$s" node_id)"
    [ "$id" = - ] || { echo "$id"; return; }
  done
  echo -
}

# --- node configuration -------------------------------------------------------

# Prints the node configuration read on stdin with ENTRIES as the [dht]
# bootstrap list (replacing any; adding a [dht] table if there is none).
toml_with_bootstrap() {
  local list="" e
  for e in "$@"; do list="$list${list:+, }\"$e\""; done
  awk -v line="bootstrap = [$list]" '
    /^[[:space:]]*\[/ {
      if (dht && !done) { print line; done = 1 }
      dht = ($0 ~ /^[[:space:]]*\[dht\][[:space:]]*(#.*)?$/); skip = 0; print; if (dht) seen = 1; next }
    dht && !skip && /^[[:space:]]*bootstrap[[:space:]]*=/ { skip = 1 }
    skip { if ($0 ~ /\]/) skip = 0; next }
    { print }
    END { if (!seen) { print ""; print "[dht]" } if (!done) print line }'
}

# Sets the bootstrap list of the node on SSH to its stable share of the fleet
# (bootstrap_for), and restarts the node only if the list changed.
apply_bootstrap() {
  local s="$1" id entries cur want new
  id="$(state_get "$s" node_id)"
  [ "$id" != - ] || { fleet_err "$s: node identifier unknown (is the node running?)"; return 1; }
  entries="$(fleet_node_entries)"
  want="$(printf '%s\n' "$entries" | bootstrap_for "$id")"
  cur="$(on "$s" "cat $FLEET_NODE_TOML")" || { fleet_err "$s: cannot read $FLEET_NODE_TOML"; return 1; }
  [ "$(printf '%s\n' "$cur" | node_toml_bootstrap /dev/stdin | sort)" != "$(printf '%s\n' "$want" | sed '/^$/d' | sort)" ] || return 0
  echo "$s: bootstrap list changes:" >&2
  diff <(printf '%s\n' "$cur" | node_toml_bootstrap /dev/stdin | sort) <(printf '%s\n' "$want" | sed '/^$/d' | sort) \
    | sed -n 's/^< /  - /p; s/^> /  + /p' >&2 || true
  if fleet_dry; then echo "would rewrite the bootstrap list of $s and restart its node"; return 0; fi
  # shellcheck disable=SC2086 # one entry per word
  new="$(printf '%s\n' "$cur" | toml_with_bootstrap $want)"
  printf '%s\n' "$new" | on_in "$s" "cat > $FLEET_NODE_TOML.new && mv $FLEET_NODE_TOML.new $FLEET_NODE_TOML" \
    || { fleet_err "$s: cannot write $FLEET_NODE_TOML"; return 1; }
  on "$s" 'cd ~/barking/deploy && docker compose up -d --force-recreate node' >&2 \
    || { fleet_err "$s: cannot restart the node"; return 1; }
}

# `<id>@<ipv4>:4433` of every node with a cached identifier and IPv4, sorted
# by identifier.
fleet_node_entries() {
  local s id a4
  for s in $(fleet_with_role node); do
    id="$(state_get "$s" node_id)" a4="$(state_get "$s" ipv4)"
    [ "$id" = - ] || [ "$a4" = - ] || echo "$id@$a4:$FLEET_NODE_PORT"
  done | sort
}

# Makes NAME hold the addresses of the hosts with ROLE whose service on PORT
# answers. An address that does not answer is not added (and kept if it is
# there: removing is for remove and set-roles); while a host with ROLE is
# down, nothing is removed from NAME.
apply_dns() {
  local name="$1" role="$2" port="$3" pid="$4" s a wanted="" keep_all=0 current rc=0
  cf_zone || return 1
  current="$(cf_records "$name")" || return 1
  for s in $(fleet_with_role "$role"); do
    if fleet_is_down "$s"; then keep_all=1; continue; fi
    for a in $(fleet_addrs "$s"); do
      if probe "$(fleet_hostport "$a" "$port")" "$pid"; then
        wanted="$wanted $a"
      else
        fleet_err "$s: $role on $(fleet_hostport "$a" "$port") does not answer from here (firewall: UDP 4433-4435 open, OVH Edge rule?); not published"
        rc=1
        if printf '%s' "$current" | jq -e --arg a "$a" 'any(.[]; .content == $a)' >/dev/null; then wanted="$wanted $a"; fi
      fi
    done
  done
  [ "$keep_all" -eq 0 ] || wanted="$wanted $(printf '%s' "$current" | jq -r '.[].content' | tr '\n' ' ')"
  # shellcheck disable=SC2086 # one address per word
  dns_apply "$name" "$(printf '%s\n' $wanted | sort -u | tr '\n' ' ')" || return 1
  return "$rc"
}

# Sets the Website repository's BARKING_SEEDS secret (every node) and its
# BARKING_RELAY_ID variable, when they differ from what was last set.
apply_website() {
  local v rid s
  v="$(seeds_value)"
  if [ -n "$v" ] && [ "$v" != "$(state_global_get seeds)" ]; then
    if fleet_dry; then echo "would set BARKING_SEEDS of NaKoCorp/Website to: $v"
    else
      printf '%s' "$v" | gh secret set BARKING_SEEDS -R NaKoCorp/Website || { fleet_err "cannot set BARKING_SEEDS (gh)"; return 1; }
      state_global_set seeds "$v"
    fi
  fi
  rid=""
  for s in $(fleet_with_role relay); do
    fleet_is_down "$s" && continue
    rid="$(on "$s" 'docker logs barking-relay-1 2>&1' | sed -n 's/.*relay \([A-Z2-7][A-Z2-7]*\) started.*/\1/p' | tail -n 1)" || rid=""
    [ -z "$rid" ] || break
  done
  if [ -n "$rid" ] && [ "$rid" != "$(state_global_get relay_id)" ]; then
    if fleet_dry; then echo "would set BARKING_RELAY_ID of NaKoCorp/Website to $rid"
    else
      gh variable set BARKING_RELAY_ID -R NaKoCorp/Website --body "$rid" || { fleet_err "cannot set BARKING_RELAY_ID (gh)"; return 1; }
      state_global_set relay_id "$rid"
    fi
  fi
}

# fleet apply: aligns the fleet on the inventory. Every host is handled even
# if one fails; fails (code 1) naming each problem.
fleet_apply() {
  local s rc=0 gid
  for s in ${FLEET_SSH[@]+"${FLEET_SSH[@]}"}; do
    discover "$s" || { fleet_err "$s: unreachable over ssh; skipped (its DNS records are kept)"; rc=1; }
  done
  for s in $(fleet_with_role node); do
    fleet_is_down "$s" && continue
    apply_bootstrap "$s" || rc=1
  done
  gid="$(bulletin_gate | jq -r '.id // empty' 2>/dev/null || true)"
  apply_dns "$FLEET_PUSH_NAME" relay "$FLEET_RELAY_PORT" "$(fleet_probe_id "$(state_global_get relay_id)")" || rc=1
  apply_dns "$FLEET_GATE_NAME" gate "$FLEET_GATE_PORT" "$(fleet_probe_id "${gid:-$(state_global_get gate_id)}")" || rc=1
  apply_website || rc=1
  echo "BARKING_BOOTSTRAP_NODES = $(seeds_value)"
  return "$rc"
}
