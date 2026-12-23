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
# FLEET_STATE_OVERRIDE (a scratch copy, set by fleet.sh for --dry-run) wins.
fleet_state_file() { echo "${FLEET_STATE_OVERRIDE:-$(dirname "$FLEET_FILE")/fleet.state}"; }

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
    echo "  security add-generic-password -s barking-fleet-cloudflare -a \"\$USER\" -w" >&2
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
# True if $1 is a dotted IPv4 address (format only: documentation ranges pass).
ipv4_ok() {
  printf '%s\n' "$1" | awk -F. 'NF == 4 { for (i = 1; i <= 4; i++) if ($i !~ /^[0-9]+$/ || length($i) > 3 || $i + 0 > 255) exit 1; ok = 1 }
    END { exit !ok }'
}

# Prints $1 as canonical IPv6 (RFC 5952: lower case, no leading zeros, the
# first longest run of two or more zero groups as ::), or fails.
ipv6_canon() {
  printf '%s\n' "$1" | awk '{
    s = tolower($0)
    if (s !~ /^[0-9a-f:]+$/) exit 1
    n = split(s, part, "::")
    if (n > 2) exit 1
    nl = (part[1] == "") ? 0 : split(part[1], L, ":")
    nr = (n == 2 && part[2] != "") ? split(part[2], R, ":") : 0
    if (n == 1 && nl != 8) exit 1
    if (n == 2 && nl + nr > 7) exit 1
    k = 0
    for (i = 1; i <= nl; i++) G[k++] = L[i]
    if (n == 2) for (i = 0; i < 8 - nl - nr; i++) G[k++] = "0"
    for (i = 1; i <= nr; i++) G[k++] = R[i]
    for (i = 0; i < 8; i++) { g = G[i]; if (g == "" || length(g) > 4) exit 1; sub(/^0+/, "", g); G[i] = (g == "") ? "0" : g }
    best = -1; bl = 0; i = 0
    while (i < 8) {
      if (G[i] == "0") { j = i; while (j < 8 && G[j] == "0") j++; if (j - i > bl) { bl = j - i; best = i }; i = j } else i++
    }
    out = ""
    if (bl < 2) { for (i = 0; i < 8; i++) out = out (i ? ":" : "") G[i] }
    else {
      for (i = 0; i < best; i++) out = out (i ? ":" : "") G[i]
      out = out "::"
      for (i = best + bl; i < 8; i++) out = out (i > best + bl ? ":" : "") G[i]
    }
    print out; ok = 1
  } END { exit !ok }'
}

# A version string safe to reuse in file names and commands.
fleet_version_ok() { case "$1" in "" | [!0-9]* | *[!0-9A-Za-z.-]*) return 1 ;; *) return 0 ;; esac; }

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
  # Addresses go into DNS records, the node configuration and fleet.state:
  # anything but an IP literal is reported and left out.
  if [ -n "$v4" ] && ! ipv4_ok "$v4"; then fleet_err "$s: public_addr $v4 is not an IPv4 address; ignored"; v4=""; fi
  if [ -n "$v6" ]; then a="$(ipv6_canon "$v6")" || { fleet_err "$s: public_addr $v6 is not an IPv6 address; ignored"; a=""; }; v6="$a"; fi
  if [ -z "$v4$v6" ]; then
    { [ -n "$cv4" ] && ipv4_ok "$cv4"; } && v4="$cv4"
    if [ -n "$cv6" ]; then v6="$(ipv6_canon "$cv6")" || v6=""; fi
  fi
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
# probe ADDR:PORT ID [STRICT]: 0 when the copy answers. 1 when it does not
# (or the probe cannot run). With STRICT=1 (ID is the service's own
# identifier), 4 when the copy answers with another identity: the pinned
# handshake fails, which the command line reports as "cannot connect".
probe() {
  local out strict="${3:-0}"
  case "${2:-}" in "" | -) fleet_err "cannot probe $1: no identifier known yet"; return 1 ;; esac
  command -v barking >/dev/null 2>&1 || { fleet_err "the barking command line is not in PATH: cannot probe $1"; return 1; }
  out="$(barking gate-keys "$1" "$2" 2>&1)" && return 0
  case "$out" in
    *"does not respond in time"*) return 1 ;;
    # A local refusal (bad identifier, bad address) proves nothing about the copy.
    *"cannot connect to the node"*) [ "$strict" -eq 1 ] && return 4; return 0 ;;
    *Invalid* | *invalid* | *"usage:"* | *Usage:*) fleet_err "barking gate-keys $1: $(printf '%s' "$out" | tail -n 1)"; return 1 ;;
    *) return 0 ;;
  esac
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
apply_dns() { # NAME ROLE PORT PROBE_ID [STRICT]
  local name="$1" role="$2" port="$3" pid="$4" strict="${5:-0}" s a wanted="" keep_all=0 current rc=0 r
  cf_zone || return 1
  current="$(cf_records "$name")" || return 1
  for s in $(fleet_with_role "$role"); do
    if fleet_is_down "$s"; then keep_all=1; continue; fi
    for a in $(fleet_addrs "$s"); do
      r=0; probe "$(fleet_hostport "$a" "$port")" "$pid" "$strict" || r=$?
      if [ "$r" -eq 0 ]; then
        wanted="$wanted $a"
      else
        if [ "$r" -eq 4 ]; then fleet_err "$s: $role on $(fleet_hostport "$a" "$port") answers with another identity; not published"
        else fleet_err "$s: $role on $(fleet_hostport "$a" "$port") does not answer from here (firewall: UDP 4433-4435 open, OVH Edge rule?); not published"; fi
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
  for s in ${FLEET_SSH[@]+"${FLEET_SSH[@]}"}; do
    fleet_is_down "$s" && continue
    apply_apt_conf "$s" || rc=1
  done
  gid="$(bulletin_gate | jq -r '.id // empty' 2>/dev/null || true)"
  local rid
  rid="$(state_global_get relay_id)"
  apply_dns "$FLEET_PUSH_NAME" relay "$FLEET_RELAY_PORT" "$(fleet_probe_id "$rid")" "$([ -n "$rid" ] && echo 1 || echo 0)" || rc=1
  gid="${gid:-$(state_global_get gate_id)}"
  apply_dns "$FLEET_GATE_NAME" gate "$FLEET_GATE_PORT" "$(fleet_probe_id "$gid")" "$([ -n "$gid" ] && echo 1 || echo 0)" || rc=1
  apply_website || rc=1
  echo "BARKING_BOOTSTRAP_NODES = $(seeds_value)"
  if fleet_dry; then return "$rc"; fi
  fleet_check || rc=1
  return "$rc"
}

# --- deploying roles on a host (fleet add) ------------------------------------

# shellcheck source=scripts/replica-lib.sh
. "$fleet_lib_dir/replica-lib.sh"
FLEET_ROOT="${FLEET_ROOT:-${BARKING_ROOT:-$(cd "$fleet_lib_dir/.." && pwd)}}"
FLEET_NODE_VOLUME=barking_node-data
FLEET_RELAY_VOLUME=barking_relay-secrets
FLEET_GATE_VOLUME=barking_gate-data
# A path on the remote host, expanded there.
# shellcheck disable=SC2088
FLEET_PUSH_TOML="~/barking/deploy/config/barking-push.toml"

# The version the other servers run (deploy/.env of the first that answers).
fleet_version_running() {
  local s v
  for s in ${FLEET_SSH[@]+"${FLEET_SSH[@]}"}; do
    [ "$s" != "$1" ] || continue
    v="$(on "$s" 'sed -n "s/^BARKING_VERSION=//p" ~/barking/deploy/.env 2>/dev/null')" || continue
    [ -n "$v" ] || continue
    fleet_version_ok "$v" || { fleet_err "$s: odd BARKING_VERSION in deploy/.env ignored"; continue; }
    echo "$v"; return 0
  done
  return 1
}

# Copies deploy/compose.yaml, docker/ and the release binaries ROLES need for
# SSH's architecture to SSH:~/barking, then writes deploy/.env (VERSION) and,
# if it has none, the node configuration (the addresses discovered).
deploy_files() { # SSH ROLES VERSION
  local s="$1" roles="$2" version="$3" arch bins="" b name sums="$FLEET_ROOT/dist/SHA256SUMS" ipv6=false listen="0.0.0.0" pub="" a
  [ -f "$sums" ] || { fleet_err "no release in $FLEET_ROOT/dist (SHA256SUMS missing); see docs/en/server/compose.md"; return 1; }
  arch="$(on "$s" 'uname -m')" || { fleet_err "$s: cannot run commands over ssh"; return 1; }
  case "$arch" in x86_64 | amd64) arch=x86_64 ;; aarch64 | arm64) arch=aarch64 ;; *) fleet_err "$s: unsupported architecture $arch"; return 1 ;; esac
  local wanted="node"
  case ",$roles," in *,relay,*) wanted="$wanted push" ;; esac
  case ",$roles," in *,gate,*) wanted="$wanted gate" ;; esac
  for b in $wanted; do
    name="barking-$b-$version-$arch-unknown-linux-musl"
    grep -q "  $name\$" "$sums" && [ -f "$FLEET_ROOT/dist/$name" ] \
      || { fleet_err "$name is missing from $FLEET_ROOT/dist (or from its SHA256SUMS)"; return 1; }
    bins="$bins dist/$name"
  done
  echo "==> $s: copying the deployment and the release $version" >&2
  # shellcheck disable=SC2086 # one file per word
  COPYFILE_DISABLE=1 tar -C "$FLEET_ROOT" -cf - deploy/compose.yaml docker dist/SHA256SUMS $bins \
    | on_in "$s" 'mkdir -p ~/barking && tar -C ~/barking -xf -' || { fleet_err "$s: cannot copy the deployment"; return 1; }
  [ "$(state_get "$s" ipv6)" = - ] || { ipv6=true; listen="[::]"; }
  printf 'BARKING_VERSION=%s\nBARKING_IPV6=%s\n' "$version" "$ipv6" \
    | on_in "$s" 'mkdir -p ~/barking/deploy/config && cat > ~/barking/deploy/.env' || return 1
  if ! on "$s" "test -f $FLEET_NODE_TOML"; then
    for a in $(fleet_addrs "$s"); do pub="$pub${pub:+, }\"$(fleet_hostport "$a" "$FLEET_NODE_PORT")\""; done
    [ -n "$pub" ] || { fleet_err "$s: no public address found (behind NAT?)"; return 1; }
    printf '# Written by scripts/fleet.sh; see docs/deploy/barking-node.toml for every key.\nlisten = ["%s:%s"]\ndata_dir = "/var/lib/barking-node"\n\n[dht]\n# Published in the node'"'"'s signed record; reachable on UDP %s.\npublic_addr = [%s]\nbootstrap = []\n' \
      "$listen" "$FLEET_NODE_PORT" "$FLEET_NODE_PORT" "$pub" | on_in "$s" "cat > $FLEET_NODE_TOML" || return 1
  fi
}

# Builds and starts the node on SSH; creates its identity only if its volume
# does not exist (an identity is never replaced).
deploy_node() { # SSH
  local s="$1" out id
  on "$s" 'cd ~/barking/deploy && docker compose build node' >&2 || { fleet_err "$s: node image build failed"; return 1; }
  if ! on "$s" "docker volume inspect $FLEET_NODE_VOLUME >/dev/null 2>&1"; then
    echo "==> $s: creating the node identity" >&2
    out="$(on "$s" 'cd ~/barking/deploy && docker compose run --rm node init --config /etc/barking-node.toml')" \
      || { fleet_err "$s: barking-node init failed"; return 1; }
    id="$(printf '%s\n' "$out" | sed -n 's/^identifier *: *\([A-Za-z0-9]*\)$/\1/p' | head -n 1)"
    [ -z "$id" ] || state_set "$s" node_id "$id"
  fi
  on "$s" 'cd ~/barking/deploy && docker compose up -d node' >&2 || { fleet_err "$s: cannot start the node"; return 1; }
}

# The first host other than SSH with ROLE that answers, or fails.
fleet_source_for() { # ROLE SSH
  local h
  for h in $(fleet_with_role "$1"); do
    [ "$h" != "$2" ] || continue
    fleet_is_down "$h" && continue
    on "$h" 'docker info >/dev/null 2>&1' && { echo "$h"; return 0; }
  done
  return 1
}

# Removes VOLUME on SSH after a failed copy, so that add can run again.
fleet_drop_volume() { on "$1" "docker volume rm -f $2" >/dev/null 2>&1 || fleet_err "$1: remove the volume $2 by hand (docker volume rm $2)"; }

# Lists the top-level names in VOLUME on SSH.
volume_list() { on "$1" "docker run --rm --network none -v $2:/v:ro $REPLICA_ALPINE sh -c 'cd /v && ls'"; }

# Copies FILE... from VOLUME on FROM to SSH and compares their sums; on a
# mismatch removes the target's volume and fails.
copy_checked() { # FROM SSH VOLUME FILE...
  local from="$1" s="$2" v="$3" f hashed=""
  shift 3
  echo "==> $s: copying $* from $from (container to container)" >&2
  stream_files "$from" "$v" "$s" "$v" "$@" || { fleet_drop_volume "$s" "$v"; fleet_err "$s: copy from $from failed"; return 1; }
  for f in "$@"; do case "$f" in seeds | days) hashed="$hashed $f/" ;; *) hashed="$hashed $f" ;; esac; done
  # shellcheck disable=SC2086 # one file per word
  same_hashes "$from" "$v" "$s" "$v" $hashed || {
    fleet_drop_volume "$s" "$v"
    fleet_err "$s: key hash mismatch after the copy from $from; nothing started, the copy removed"
    return 1
  }
}

# Deploys the relay on SSH: the relay keys and APNs key of an existing copy,
# its configuration (listen adapted), then starts it.
deploy_relay() { # SSH FROM
  local s="$1" from="$2" files="" conf listen="0.0.0.0"
  # Only the exact names a relay uses: a file name is reused in remote commands.
  files="$(relay_files "$from")"
  case "$files" in *node.key*) ;; *) fleet_err "$from: no relay keys in $FLEET_RELAY_VOLUME"; return 1 ;; esac
  # shellcheck disable=SC2086 # one file per word
  copy_checked "$from" "$s" "$FLEET_RELAY_VOLUME" $files || return 1
  conf="$(on "$from" "cat $FLEET_PUSH_TOML")" || { fleet_err "$from: cannot read $FLEET_PUSH_TOML"; return 1; }
  [ "$(state_get "$s" ipv6)" = - ] || listen="[::]"
  printf '%s\n' "$conf" | sed "s/^listen = .*/listen = [\"$listen:$FLEET_RELAY_PORT\"]/" \
    | on_in "$s" "cat > $FLEET_PUSH_TOML" || return 1
  on "$s" 'cd ~/barking/deploy && docker compose --profile relay up -d --build relay' >&2 \
    || { fleet_err "$s: cannot start the relay"; return 1; }
}

# Deploys the gate on SSH: the identity and key seeds of an existing gate
# (and days/ while the source still has it), or, for the very first gate,
# `barking-gate init`, whose bulletin entry is printed.
deploy_gate() { # SSH FROM|-
  local s="$1" from="$2" files="gate.key node.key seeds" entry list
  if [ "$from" = - ]; then
    echo "==> $s: first gate: barking-gate init" >&2
    on "$s" 'cd ~/barking/deploy && docker compose --profile gate build gate' >&2 || { fleet_err "$s: gate image build failed"; return 1; }
    entry="$(on "$s" "cd ~/barking/deploy && docker compose --profile gate run --rm gate init --data /var/lib/barking-gate --host $FLEET_GATE_NAME --port $FLEET_GATE_PORT")" \
      || { fleet_err "$s: barking-gate init failed"; return 1; }
    # barking-gate prints the entry as pretty JSON, after its log lines.
    entry="$(printf '%s\n' "$entry" | sed -n '/^{/,$p' | jq -c . 2>/dev/null)" \
      || { fleet_err "$s: barking-gate init printed no JSON entry"; return 1; }
    state_global_set gate_id "$(printf '%s' "$entry" | jq -r '.id // empty' 2>/dev/null || true)"
    echo "Publish this gate entry in the moderation bulletin (Website moderation/exclusions.json, admission.gates):"
    echo "$entry"
  else
    list="$(volume_list "$from" "$FLEET_GATE_VOLUME")" || { fleet_err "$from: cannot list $FLEET_GATE_VOLUME"; return 1; }
    grep -qx days <<<"$list" && files="$files days"
    # shellcheck disable=SC2086 # one file per word
    copy_checked "$from" "$s" "$FLEET_GATE_VOLUME" $files || return 1
  fi
  on "$s" 'cd ~/barking/deploy && docker compose --profile gate up -d --build gate' >&2 \
    || { fleet_err "$s: cannot start the gate"; return 1; }
}

# fleet add: deploys ROLES on SSH, adds its inventory line, then apply.
fleet_add() { # SSH PROVIDER ROLES VERSION|''
  local s="$1" provider="$2" roles="$3" version="$4" rfrom="" gfrom=""
  fleet_index "$s" >/dev/null && { fleet_err "$s is already in the inventory (use set-roles)"; exit 2; }
  discover "$s" || { fleet_err "$s: unreachable over ssh"; return 1; }
  [ -n "$version" ] || version="$(fleet_version_running "$s")" || { fleet_err "no running server tells the version: pass --version"; return 1; }
  fleet_verify_release "$version" || return 1
  case ",$roles," in *,relay,*)
    rfrom="$(fleet_source_for relay "$s")" || { fleet_err "no relay copy answers to copy the relay keys from"; return 1; } ;;
  esac
  case ",$roles," in *,gate,*)
    if [ -z "$(fleet_with_role gate)" ]; then gfrom=-
    else gfrom="$(fleet_source_for gate "$s")" || { fleet_err "no gate answers to copy the gate identity from"; return 1; }; fi ;;
  esac
  if fleet_dry; then
    echo "would deploy $roles $version on $s${rfrom:+, relay keys from $rfrom}${gfrom:+, gate from $gfrom}, add it to the inventory, then apply"
    return 0
  fi
  deploy_files "$s" "$roles" "$version" || return 1
  case ",$roles," in *,node,*) deploy_node "$s" || return 1 ;; esac
  [ -z "$rfrom" ] || deploy_relay "$s" "$rfrom" || return 1
  [ -z "$gfrom" ] || deploy_gate "$s" "$gfrom" || return 1
  fleet_add_line "$s" "$provider" "$roles"
  fleet_load "$FLEET_FILE"
  fleet_apply
}

# --- removing roles (fleet remove, fleet set-roles) ---------------------------

: "${FLEET_DNS_WAIT:=60}"

# Takes SSH's addresses out of NAME, whatever the probes say. Unless ALLOW_EMPTY
# is 1 (removing the last copy), a host holding every record of NAME stays in:
# an empty name is cached by resolvers for the zone's negative TTL, far longer
# than an update. Returns 3 when it kept the host in.
dns_take_out() { # NAME SSH [ALLOW_EMPTY]
  local name="$1" s="$2" allow="${3:-0}" current wanted="" a c keep
  cf_zone || return 1
  current="$(cf_records "$name")" || return 1
  for c in $(printf '%s' "$current" | jq -r '.[].content'); do
    keep=1
    for a in $(fleet_addrs "$s"); do [ "$a" != "$c" ] || keep=0; done
    [ "$keep" -eq 0 ] || wanted="$wanted $c"
  done
  if [ -z "${wanted// /}" ] && [ "$allow" -ne 1 ] && [ "$(printf '%s' "$current" | jq 'length')" -gt 0 ]; then
    echo "$s is the only copy behind $name: kept in the DNS (its clients wait during the update)" >&2
    return 3
  fi
  dns_apply "$name" "$wanted"
}

# Takes ROLES (relay, gate) of SSH out of the DNS, then waits for the TTL.
# ALLOW_EMPTY=1 (remove) lets the last copy leave a name empty.
dns_out_and_wait() { # SSH ROLES [ALLOW_EMPTY]
  local s="$1" roles="$2" allow="${3:-0}" any=0 r
  case ",$roles," in *,relay,*)
    r=0; dns_take_out "$FLEET_PUSH_NAME" "$s" "$allow" || r=$?
    case "$r" in 0) any=1 ;; 3) ;; *) return 1 ;; esac ;;
  esac
  case ",$roles," in *,gate,*)
    r=0; dns_take_out "$FLEET_GATE_NAME" "$s" "$allow" || r=$?
    case "$r" in 0) any=1 ;; 3) ;; *) return 1 ;; esac ;;
  esac
  [ "$any" -eq 1 ] && ! fleet_dry || return 0
  echo "==> waiting ${FLEET_DNS_WAIT}s (DNS TTL) before stopping" >&2
  sleep "$FLEET_DNS_WAIT"
}

# Refuses to take away the last host with ROLE unless FLAG was given.
fleet_guard_last() { # ROLE SSH FLAG_GIVEN(0|1) FLAG
  [ "$3" -eq 0 ] || return 0
  [ "$(fleet_with_role "$1")" = "$2" ] || return 0
  fleet_err "$2 runs the last $1; pass $4 to take it away anyway"
  return 1
}

# The compose service of a role.
fleet_service() { case "$1" in relay) echo relay ;; gate) echo gate ;; node) echo node ;; esac; }
fleet_volume() { case "$1" in relay) echo "$FLEET_RELAY_VOLUME" ;; gate) echo "$FLEET_GATE_VOLUME" ;; node) echo "$FLEET_NODE_VOLUME" ;; esac; }

# Stops and removes the containers of ROLES on SSH (volumes kept).
fleet_stop_roles() { # SSH ROLES
  local s="$1" r svc="" prof=""
  for r in $(printf '%s' "$2" | tr ',' ' '); do
    svc="$svc $(fleet_service "$r")"
    case "$r" in relay | gate) prof="$prof --profile $r" ;; esac
  done
  [ -n "$svc" ] || return 0
  if fleet_dry; then echo "would stop$svc on $s"; return 0; fi
  echo "==> $s: stopping$svc" >&2
  on "$s" "cd ~/barking/deploy && docker compose$prof stop$svc && docker compose$prof rm -f$svc" >&2 \
    || { fleet_err "$s: cannot stop$svc"; return 1; }
}

# Deletes the volumes of ROLES on SSH (--yes), or says how to.
fleet_volumes_of() { # SSH ROLES YES(0|1)
  local s="$1" r vols=""
  for r in $(printf '%s' "$2" | tr ',' ' '); do vols="$vols $(fleet_volume "$r")"; done
  [ -n "$vols" ] || return 0
  if [ "$3" -eq 1 ] && ! fleet_dry; then
    on "$s" "docker volume rm$vols" >&2 || { fleet_err "$s: cannot delete$vols"; return 1; }
  else
    echo "Volumes kept on $s (keys and identities). To delete them: ssh $s 'docker volume rm$vols'"
  fi
}

# fleet remove: DNS out, wait, stop, volumes (--yes), inventory line, apply.
fleet_remove() { # SSH YES LAST_GATE LAST_RELAY
  local s="$1" yes="$2" i roles
  i="$(fleet_index "$s")" || { fleet_err "$s is not in the inventory"; exit 2; }
  roles="${FLEET_ROLES[$i]}"
  case ",$roles," in *,relay,*) fleet_guard_last relay "$s" "$4" --last-relay || return 1 ;; esac
  case ",$roles," in *,gate,*) fleet_guard_last gate "$s" "$3" --last-gate || return 1 ;; esac
  discover "$s" || fleet_err "$s: unreachable; taking its known addresses out of the DNS"
  dns_out_and_wait "$s" "$roles" 1 || return 1
  if fleet_is_down "$s"; then
    fleet_err "$s: unreachable; its services are not stopped"
  else
    fleet_stop_roles "$s" "$roles" || return 1
    fleet_volumes_of "$s" "$roles" "$yes" || return 1
  fi
  if fleet_dry; then echo "would remove $s from the inventory, then apply"; return 0; fi
  fleet_remove_line "$s"
  fleet_load "$FLEET_FILE"
  fleet_apply
}

# fleet set-roles: removed roles first (DNS out, wait, stop), then the added
# ones are deployed, the inventory line changed, and apply.
fleet_set_roles() { # SSH ROLES
  local s="$1" new="$2" i old r gone="" added="" version rfrom="" gfrom=""
  i="$(fleet_index "$s")" || { fleet_err "$s is not in the inventory"; exit 2; }
  old="${FLEET_ROLES[$i]}"
  for r in node relay gate; do
    case ",$old,:,$new," in *,$r,*:*,$r,*) ;; *,$r,*:*) gone="$gone${gone:+,}$r" ;; *:*,$r,*) added="$added${added:+,}$r" ;; esac
  done
  case ",$gone," in *,relay,*) fleet_guard_last relay "$s" 0 "fleet remove --last-relay" || return 1 ;; esac
  case ",$gone," in *,gate,*) fleet_guard_last gate "$s" 0 "fleet remove --last-gate" || return 1 ;; esac
  discover "$s" || { fleet_err "$s: unreachable over ssh"; return 1; }
  case ",$added," in *,relay,*)
    rfrom="$(fleet_source_for relay "$s")" || { fleet_err "no relay copy answers to copy the relay keys from"; return 1; } ;;
  esac
  case ",$added," in *,gate,*)
    if [ -z "$(fleet_with_role gate)" ]; then gfrom=-
    else gfrom="$(fleet_source_for gate "$s")" || { fleet_err "no gate answers to copy the gate identity from"; return 1; }; fi ;;
  esac
  if [ -n "$gone" ]; then
    dns_out_and_wait "$s" "$gone" || return 1
    fleet_stop_roles "$s" "$gone" || return 1
    fleet_volumes_of "$s" "$gone" 0
  fi
  if [ -n "$added" ]; then
    version="$(on "$s" 'sed -n "s/^BARKING_VERSION=//p" ~/barking/deploy/.env 2>/dev/null')" || version=""
    fleet_version_ok "$version" || version=""
    [ -n "$version" ] || version="$(fleet_version_running "$s")" || { fleet_err "no running server tells the version"; return 1; }
    fleet_verify_release "$version" || return 1
    if fleet_dry; then
      echo "would deploy $added $version on $s${rfrom:+, relay keys from $rfrom}${gfrom:+, gate from $gfrom}"
    else
      deploy_files "$s" "$new" "$version" || return 1
      case ",$added," in *,node,*) deploy_node "$s" || return 1 ;; esac
      [ -z "$rfrom" ] || deploy_relay "$s" "$rfrom" || return 1
      [ -z "$gfrom" ] || deploy_gate "$s" "$gfrom" || return 1
    fi
  fi
  if fleet_dry; then echo "would set the roles of $s to $new, then apply"; return 0; fi
  [ "$old" = "$new" ] || { fleet_set_roles_line "$s" "$new"; fleet_load "$FLEET_FILE"; }
  fleet_apply
}

# --- check (read only) ----------------------------------------------------------

FLEET_GAPS=0
fleet_gap() { echo "gap: $*"; FLEET_GAPS=$((FLEET_GAPS + 1)); }

# The relay files of VOLUME on SSH that are compared (node.key, seal*.key, apns.p8).
relay_files() { volume_list "$1" "$FLEET_RELAY_VOLUME" | grep -E '^(node\.key|apns\.p8|seal[1-9][0-9]*\.key)$' | tr '\n' ' '; }

# Names the files whose sums differ between two volume_hashes outputs.
hash_diff_files() { # HASHES_A HASHES_B
  { printf '%s\n' "$1"; printf '%s\n' "$2"; } | sort | uniq -u | awk '{print $2}' | sort -u | tr '\n' ' ' | sed 's/ $//'
}

# Compares the FILES of VOLUME on every host with ROLE to the first one.
check_same_volume() { # ROLE VOLUME LABEL FILE...
  local role="$1" v="$2" label="$3" ref="" refh="" h hh
  shift 3
  for h in $(fleet_with_role "$role"); do
    fleet_is_down "$h" && continue
    # shellcheck disable=SC2068 # one file per word
    hh="$(volume_hashes "$h" "$v" $@ 2>/dev/null)" || { fleet_gap "$h: cannot read $label in $v"; continue; }
    if [ -z "$ref" ]; then ref="$h" refh="$hh"; continue; fi
    [ "$hh" = "$refh" ] || fleet_gap "$h: $label differ from $ref ($(hash_diff_files "$refh" "$hh"))"
  done
}

# Days since the current seed of a gate started (its newest seed not in the
# future). A gate migrated from a release before seeds has none yet: its
# first seed starts the day after its last key in days/, which serves today
# until then. That is not a gap; having neither is.
check_seed_age() {
  local g today cur="" next="" st list
  g="$(fleet_with_role gate | head -n 1)"
  [ -n "$g" ] && ! fleet_is_down "$g" || return 0
  today=$(( $(date +%s) / 86400 ))
  list="$(on "$g" "docker run --rm --network none -v $FLEET_GATE_VOLUME:/v:ro $REPLICA_ALPINE sh -c 'cd /v && ls seeds; ls days 2>/dev/null'" 2>/dev/null)"
  for st in $(printf '%s\n' "$list" | sed -n 's/^\([0-9][0-9]*\)\.key$/\1/p'); do
    if [ "$st" -le "$today" ]; then
      [ -n "$cur" ] && [ "$cur" -ge "$st" ] || cur="$st"
    else
      [ -n "$next" ] && [ "$next" -le "$st" ] || next="$st"
    fi
  done
  if [ -n "$cur" ]; then
    echo "gate seed: the current seed started $((today - cur)) days ago (day $cur)"
  elif grep -qx "$today.der" <<<"$list"; then
    echo "gate seed: none started yet; today's key from days/, first seed on day ${next:-none}"
  else
    fleet_gap "$g: no current gate seed in $FLEET_GATE_VOLUME/seeds, and no key for today in days/"
  fi
}

# DNS NAME against the addresses of the hosts with ROLE.
check_dns() { # NAME ROLE
  local name="$1" role="$2" current want="" have s a
  current="$(cf_records "$name")" || { fleet_gap "$name: cannot read the DNS"; return 0; }
  for s in $(fleet_with_role "$role"); do want="$want $(fleet_addrs "$s")"; done
  have="$(printf '%s' "$current" | jq -r '.[].content' | sort -u)"
  # shellcheck disable=SC2086 # one address per word
  want="$(printf '%s\n' $want | grep . | sort -u)" || true
  for a in $want; do grep -qxF "$a" <<<"$have" || fleet_gap "$name: missing $a"; done
  for a in $have; do grep -qxF "$a" <<<"$want" || fleet_gap "$name: $a is not a $role of the inventory"; done
}

fleet_check() {
  local s i roles c names v ref_v="" ref_s="" want got gid entry rfiles a k ref_k="" ref_a="" rid r n
  FLEET_GAPS=0
  for s in ${FLEET_SSH[@]+"${FLEET_SSH[@]}"}; do
    fleet_is_down "$s" || discover "$s" || true
  done
  for i in "${!FLEET_SSH[@]}"; do
    s="${FLEET_SSH[$i]}" roles="${FLEET_ROLES[$i]}"
    if fleet_is_down "$s"; then fleet_gap "$s: unreachable over ssh"; continue; fi
    names="$(on "$s" 'docker ps --format "{{.Names}}"' 2>/dev/null | awk '{print $1}')" || names=""
    for c in $(printf '%s' "$roles" | tr ',' ' '); do
      if grep -qx "barking-$c-1" <<<"$names"; then
        n="$(on "$s" "docker inspect -f '{{.RestartCount}}' barking-$c-1" 2>/dev/null)" || n=""
        case "$n" in "" | 0 | *[!0-9]*) ;; *) echo "containers: $s: barking-$c-1 restarted $n times" ;; esac
      else
        fleet_gap "$s: barking-$c-1 not running"
      fi
    done
    check_os "$s" || true
    v="$(on "$s" 'sed -n "s/^BARKING_VERSION=//p" ~/barking/deploy/.env 2>/dev/null')" || v=""
    if [ -z "$ref_v" ]; then ref_v="${v:--}" ref_s="$s"
    elif [ "${v:--}" != "$ref_v" ]; then fleet_gap "$s: version ${v:-none}, $ref_s runs $ref_v"; fi
    case ",$roles," in *,node,*)
      want="$(fleet_node_entries | bootstrap_for "$(state_get "$s" node_id)" | sed '/^$/d' | sort)"
      got="$(on "$s" "cat $FLEET_NODE_TOML" 2>/dev/null | node_toml_bootstrap /dev/stdin | sort)" || got=""
      [ "$(state_get "$s" node_id)" != - ] || fleet_gap "$s: node identifier unknown (is the node running?)"
      [ "$want" = "$got" ] || fleet_gap "$s: bootstrap list differs from the inventory (fleet apply rewrites it)"
      ;;
    esac
  done
  rfiles="$(for s in $(fleet_with_role relay); do fleet_is_down "$s" || { relay_files "$s"; break; }; done)"
  # shellcheck disable=SC2086 # one file per word
  [ -z "$rfiles" ] || check_same_volume relay "$FLEET_RELAY_VOLUME" "relay keys" $rfiles
  check_same_volume gate "$FLEET_GATE_VOLUME" "gate identity or seeds" gate.key node.key seeds/
  check_seed_age
  entry="$(bulletin_gate)"
  gid="$(printf '%s' "$entry" | jq -r '.id // empty' 2>/dev/null || true)"
  if [ -z "$entry" ]; then
    fleet_gap "the online bulletin has no gate entry ($FLEET_BULLETIN_URL)"
  else
    a="$(printf '%s' "$entry" | jq -r '"\(.host):\(.port)"')"
    [ "$a" = "$FLEET_GATE_NAME:$FLEET_GATE_PORT" ] || fleet_gap "bulletin announces $a, not $FLEET_GATE_NAME:$FLEET_GATE_PORT"
  fi
  barking bulletin verify "$FLEET_BULLETIN_URL" >/dev/null 2>&1 || fleet_gap "barking bulletin verify $FLEET_BULLETIN_URL fails"
  for s in $(fleet_with_role relay); do
    fleet_is_down "$s" && continue
    for a in $(fleet_addrs "$s"); do
      rid="$(state_global_get relay_id)"
      r=0; probe "$(fleet_hostport "$a" "$FLEET_RELAY_PORT")" "$(fleet_probe_id "$rid")" "$([ -n "$rid" ] && echo 1 || echo 0)" || r=$?
      case "$r" in
        0) ;;
        4) fleet_gap "$s: relay on $(fleet_hostport "$a" "$FLEET_RELAY_PORT") answers with another identity" ;;
        *) fleet_gap "$s: relay on $(fleet_hostport "$a" "$FLEET_RELAY_PORT") does not answer from here" ;;
      esac
    done
  done
  for s in $(fleet_with_role gate); do
    fleet_is_down "$s" && continue
    for a in $(fleet_addrs "$s"); do
      a="$(fleet_hostport "$a" "$FLEET_GATE_PORT")"
      if ! k="$(barking gate-keys "$a" "${gid:--}" 2>&1)"; then
        case "$k" in *"does not respond in time"*) fleet_gap "$s: gate on $a does not answer from here" ;;
          *) fleet_gap "$s: gate on $a refuses gate-keys: $(printf '%s' "$k" | tail -n 1)" ;; esac
        continue
      fi
      if [ -z "$ref_a" ]; then ref_a="$a" ref_k="$k"
      elif [ "$k" != "$ref_k" ]; then fleet_gap "day keys of $a differ from $ref_a"; fi
    done
  done
  check_dns "$FLEET_PUSH_NAME" relay
  check_dns "$FLEET_GATE_NAME" gate
  if [ "$FLEET_GAPS" -eq 0 ]; then echo "check: no gap"; return 0; fi
  echo "check: $FLEET_GAPS gap(s)"
  return 1
}

# --- deploy (rolling, with a canary) ----------------------------------------------

: "${FLEET_PROBE_TRIES:=10}"
: "${FLEET_PROBE_WAIT:=3}"

# Puts SSH's addresses back in NAME.
dns_put_back() { # NAME SSH
  local name="$1" s="$2" current
  cf_zone || return 1
  current="$(cf_records "$name")" || return 1
  dns_apply "$name" "$(printf '%s' "$current" | jq -r '.[].content' | tr '\n' ' ') $(fleet_addrs "$s")"
}

# Probes ADDR:PORT with ID until it answers (FLEET_PROBE_TRIES tries).
probe_until() { # HOSTPORT ID [STRICT]
  local n=1 r
  while :; do
    r=0; probe "$1" "$2" "${3:-0}" || r=$?
    [ "$r" -ne 0 ] || return 0
    [ "$r" -ne 4 ] || return 4
    [ "$n" -lt "$FLEET_PROBE_TRIES" ] || return 1
    n=$((n + 1))
    sleep "$FLEET_PROBE_WAIT"
  done
}

# Checks every service of ROLES on SSH answers on each of its addresses.
control_host() { # SSH ROLES
  local s="$1" roles="$2" r port own id a ok=0 rc
  for r in $(printf '%s' "$roles" | tr ',' ' '); do
    case "$r" in
      node) port="$FLEET_NODE_PORT" own="$(state_get "$s" node_id)" ;;
      relay) port="$FLEET_RELAY_PORT" own="$(state_global_get relay_id)" ;;
      gate) port="$FLEET_GATE_PORT" own="$(bulletin_gate | jq -r '.id // empty' 2>/dev/null || true)" ;;
    esac
    [ "$own" != - ] || own=""
    id="$(fleet_probe_id "$own")"
    for a in $(fleet_addrs "$s"); do
      rc=0; probe_until "$(fleet_hostport "$a" "$port")" "$id" "$([ -n "$own" ] && echo 1 || echo 0)" || rc=$?
      case "$rc" in
        0) ;;
        4) fleet_err "$s: $r on $(fleet_hostport "$a" "$port") answers with another identity after the update"; ok=1 ;;
        *) fleet_err "$s: $r on $(fleet_hostport "$a" "$port") does not answer after the update"; ok=1 ;;
      esac
    done
  done
  return "$ok"
}

# Updates SSH to VERSION: its relay and gate out of the DNS, wait, copy and
# start the release, control, then back in the DNS.
deploy_host() { # SSH VERSION
  local s="$1" version="$2" i roles r svc="" prof=""
  i="$(fleet_index "$s")"
  roles="${FLEET_ROLES[$i]}"
  for r in $(printf '%s' "$roles" | tr ',' ' '); do
    svc="$svc $(fleet_service "$r")"
    case "$r" in relay | gate) prof="$prof --profile $r" ;; esac
  done
  echo "==> $s: deploying $version ($roles)" >&2
  dns_out_and_wait "$s" "$roles" || return 1
  deploy_files "$s" "$roles" "$version" || return 1
  on "$s" "cd ~/barking/deploy && docker compose$prof up -d --build$svc" >&2 \
    || { fleet_err "$s: cannot start$svc $version"; return 1; }
  control_host "$s" "$roles" || { fleet_err "$s: left out of the DNS; deploy stopped"; return 1; }
  case ",$roles," in *,relay,*) dns_put_back "$FLEET_PUSH_NAME" "$s" || return 1 ;; esac
  case ",$roles," in *,gate,*) dns_put_back "$FLEET_GATE_NAME" "$s" || return 1 ;; esac
}

# Checks the release VERSION in dist/ (signatures and sums) before any copy.
fleet_verify_release() { # VERSION
  echo "==> verifying the release $1 in $FLEET_ROOT/dist" >&2
  "$FLEET_ROOT/scripts/verify-release.sh" "$1" --from-dir "$FLEET_ROOT/dist" >&2 \
    || { fleet_err "release $1 does not verify in $FLEET_ROOT/dist; nothing deployed"; return 1; }
}

# The canary of deploy and os-upgrade: the first host with a relay, else the first host.
fleet_canary() {
  local i
  for i in "${!FLEET_SSH[@]}"; do
    case ",${FLEET_ROLES[$i]}," in *,relay,*) echo "${FLEET_SSH[$i]}"; return ;; esac
  done
  echo "${FLEET_SSH[0]}"
}

fleet_deploy() { # VERSION CANARY|''
  local version="$1" canary="$2" s i rc=0
  if [ -n "$canary" ]; then
    fleet_index "$canary" >/dev/null || { fleet_err "--canary $canary is not in the inventory"; exit 2; }
  fi
  [ "${#FLEET_SSH[@]}" -gt 0 ] || { fleet_err "the inventory is empty: nothing to deploy"; return 1; }
  fleet_verify_release "$version" || return 1
  [ -n "$canary" ] || canary="$(fleet_canary)"
  for s in ${FLEET_SSH[@]+"${FLEET_SSH[@]}"}; do
    discover "$s" || fleet_err "$s: unreachable over ssh"
  done
  fleet_is_down "$canary" && { fleet_err "canary $canary is unreachable; nothing deployed"; return 1; }
  if fleet_dry; then
    echo "would deploy $version on $canary (canary), then on the others one by one, then apply"
    return 0
  fi
  deploy_host "$canary" "$version" || { fleet_err "canary $canary failed; no other server touched"; return 1; }
  echo "canary $canary runs $version and answers"
  for s in ${FLEET_SSH[@]+"${FLEET_SSH[@]}"}; do
    [ "$s" != "$canary" ] || continue
    if fleet_is_down "$s"; then fleet_err "$s: unreachable, not updated"; rc=1; continue; fi
    deploy_host "$s" "$version" || return 1
  done
  fleet_apply || rc=1
  return "$rc"
}

# --- rotate-gate-seed ---------------------------------------------------------------

fleet_rotate_gate_seed() { # START|'' NOW(0|1)
  local start="$1" now="$2" today src out drawn g ok=0 refh hh
  today=$(( $(date -u +%s) / 86400 ))
  if [ -n "$start" ] && [ "$start" -le $((today + 14)) ]; then
    if [ "$now" -eq 0 ]; then
      fleet_err "a seed starting on day $start changes day keys in use (today is $today; the default start is $((today + 15))); pass --now for an emergency"
      exit 2
    fi
    echo "warning: this cuts every token already issued for day $([ "$start" -gt "$today" ] && echo "$start" || echo "$today") and later: apps must fetch new ones; sign and ship a bulletin afterwards"
  fi
  for g in $(fleet_with_role gate); do discover "$g" || fleet_err "$g: unreachable over ssh"; done
  src="$(fleet_source_for gate -)" || { fleet_err "no gate answers"; return 1; }
  for g in $(fleet_with_role gate); do
    fleet_is_down "$g" && { fleet_err "$g: unreachable; copy the seed to it by hand (fleet check will report it)"; ok=1; }
  done
  if fleet_dry; then echo "would draw a seed on $src${start:+ starting on day $start} and copy it to every gate"; return 0; fi
  out="$(on "$src" "cd ~/barking/deploy && docker compose --profile gate run --rm gate seed-new --data /var/lib/barking-gate${start:+ --start $start}$([ "$now" -eq 1 ] && echo ' --now')")" \
    || { fleet_err "$src: barking-gate seed-new refused; nothing copied"; return 1; }
  drawn="$(printf '%s\n' "$out" | grep -E '^[0-9]+$' | tail -n 1)"
  [ -n "$drawn" ] || { fleet_err "$src: seed-new printed no start day"; return 1; }
  echo "==> $src: new gate seed, starting on day $drawn" >&2
  refh="$(volume_hashes "$src" "$FLEET_GATE_VOLUME" seeds/)" || return 1
  for g in $(fleet_with_role gate); do
    if [ "$g" = "$src" ] || fleet_is_down "$g"; then continue; fi
    stream_files "$src" "$FLEET_GATE_VOLUME" "$g" "$FLEET_GATE_VOLUME" "seeds/$drawn.key" \
      || { fleet_err "$g: copy of seeds/$drawn.key failed"; ok=1; continue; }
    hh="$(volume_hashes "$g" "$FLEET_GATE_VOLUME" seeds/)" || { ok=1; continue; }
    [ "$hh" = "$refh" ] || { fleet_err "$g: seeds differ from $src after the copy ($(hash_diff_files "$refh" "$hh"))"; ok=1; }
  done
  [ "$ok" -ne 0 ] || echo "gate seed $drawn on every gate (same sums); the gates read it at their next refresh (15 minutes)"
  return "$ok"
}

# --- OS updates (unattended-upgrades, os-upgrade) -------------------------------------

: "${FLEET_REBOOT_WAIT:=600}"
: "${FLEET_REBOOT_POLL:=10}"
FLEET_APT_CONF=/etc/apt/apt.conf.d/52barking-fleet

# HH:MM of rank INDEX: 02:00 UTC + 20 minutes per rank, modulo 4 hours.
reboot_slot_time() { local m=$((120 + 20 * $1)); printf '%02d:%02d\n' $((m / 60)) $((m % 60)); }
reboot_time() { reboot_slot_time $(($1 % 12)); }

# The reboot time of SSH. When the only two copies of a relay or of the gate
# would share a slot (more than 12 servers), the second one moves one slot on.
fleet_reboot_time() { # SSH
  local s="$1" i slot r hosts other oi
  i="$(fleet_index "$s")"
  slot=$((i % 12))
  for r in relay gate; do
    hosts="$(fleet_with_role "$r")"
    [ "$(printf '%s\n' "$hosts" | grep -c .)" -eq 2 ] || continue
    [ "$(printf '%s\n' "$hosts" | sed -n 2p)" = "$s" ] || continue
    other="$(printf '%s\n' "$hosts" | sed -n 1p)"
    oi="$(fleet_index "$other")"
    [ $((oi % 12)) -ne "$slot" ] || slot=$(((slot + 1) % 12))
  done
  reboot_slot_time "$slot"
}

# The exact content of /etc/apt/apt.conf.d/52barking-fleet on SSH. Besides
# Debian and Debian-Security (50unattended-upgrades), Docker's own repository
# is upgraded too: its Release file has no Codename, so the match is on the
# archive (Suite). An upgrade restarts dockerd, and the containers come back
# by their restart policy, without leaving the DNS: a few seconds per host.
apt_conf() { # SSH
  # shellcheck disable=SC2016 # ${distro_codename} is expanded by unattended-upgrades
  printf '%s\n' 'APT::Periodic::Update-Package-Lists "1";' 'APT::Periodic::Unattended-Upgrade "1";' \
    'Unattended-Upgrade::Origins-Pattern:: "origin=Docker,label=Docker CE,archive=${distro_codename}";' \
    'Unattended-Upgrade::Automatic-Reboot "true";' 'Unattended-Upgrade::Automatic-Reboot-WithUsers "true";' \
    "Unattended-Upgrade::Automatic-Reboot-Time \"$(fleet_reboot_time "$1")\";"
}

# Fails, naming SSH, when sudo asks it for a password.
fleet_sudo_ok() { # SSH
  on "$1" 'sudo -n true' >/dev/null 2>&1 && return 0
  fleet_err "$1: sudo asks for a password; add a NOPASSWD rule for this user (OS steps skipped)"
  return 1
}

# Writes 52barking-fleet on SSH when it is missing or differs.
apply_apt_conf() { # SSH
  local s="$1" want cur
  if ! on "$s" 'dpkg -s unattended-upgrades >/dev/null 2>&1'; then
    if fleet_dry; then echo "would install unattended-upgrades on $s"
    else
      fleet_sudo_ok "$s" || return 1
      echo "==> $s: installing unattended-upgrades" >&2
      on "$s" 'sudo -n env DEBIAN_FRONTEND=noninteractive apt-get install -y unattended-upgrades' >&2 \
        || { fleet_err "$s: cannot install unattended-upgrades"; return 1; }
    fi
  fi
  want="$(apt_conf "$s")"
  cur="$(on "$s" "cat $FLEET_APT_CONF 2>/dev/null")" || cur=""
  [ "$cur" != "$want" ] || return 0
  if fleet_dry; then echo "would write $FLEET_APT_CONF on $s (reboot at $(fleet_reboot_time "$s") UTC)"; return 0; fi
  fleet_sudo_ok "$s" || return 1
  printf '%s\n' "$want" | on_in "$s" "sudo -n tee $FLEET_APT_CONF >/dev/null" \
    || { fleet_err "$s: cannot write $FLEET_APT_CONF"; return 1; }
  echo "$s: $FLEET_APT_CONF written (automatic reboot at $(fleet_reboot_time "$s") UTC)" >&2
}

# One line about the OS of SSH, and a gap when 52barking-fleet differs.
check_os() { # SSH
  local s="$1" out p r u v conf
  # shellcheck disable=SC2016 # remote script
  out="$(on "$s" 'p=$(apt-get -s -o Debug::NoLocking=1 upgrade 2>/dev/null | grep -c "^Inst" || true)
[ -e /var/run/reboot-required ] && r=yes || r=no
u=$(cut -d. -f1 /proc/uptime 2>/dev/null || true)
v=$( (. /etc/os-release 2>/dev/null && echo "$VERSION_ID") || true)
echo "p=$p r=$r u=$u v=$v"' 2>/dev/null)" || return 0
  p="$(printf '%s' "$out" | sed -n 's/.*p=\([0-9]*\).*/\1/p')"
  r="$(printf '%s' "$out" | sed -n 's/.* r=\([a-z]*\).*/\1/p')"
  u="$(printf '%s' "$out" | sed -n 's/.* u=\([0-9]*\).*/\1/p')"
  v="$(printf '%s' "$out" | sed -n 's/.* v=\([0-9.]*\).*/\1/p')"
  echo "os: $s: Debian ${v:-?}, up $([ -n "$u" ] && echo $((u / 86400)) || echo ?) days, ${p:-?} pending update(s)$([ "$r" = yes ] && echo ', reboot required')"
  on "$s" 'dpkg -s unattended-upgrades >/dev/null 2>&1' \
    || fleet_gap "$s: unattended-upgrades is not installed: no automatic updates (fleet apply installs it)"
  conf="$(on "$s" "cat $FLEET_APT_CONF 2>/dev/null")" || conf=""
  [ "$conf" = "$(apt_conf "$s")" ] || fleet_gap "$s: $FLEET_APT_CONF missing or different (fleet apply writes it)"
}

# The boot identifier of SSH (changes at each boot), or nothing.
boot_id() { on "$1" 'cat /proc/sys/kernel/random/boot_id' 2>/dev/null || true; }

# Waits until SSH has booted again (a boot identifier other than OLD_BOOT),
# answers over ssh and runs the containers of ROLES.
wait_back() { # SSH ROLES OLD_BOOT
  local s="$1" roles="$2" old="$3" n tries c names ok b
  tries=$((FLEET_REBOOT_WAIT / FLEET_REBOOT_POLL)); [ "$tries" -ge 1 ] || tries=1
  for n in $(seq 1 "$tries"); do
    sleep "$FLEET_REBOOT_POLL"
    b="$(boot_id "$s")"
    [ -n "$b" ] && [ "$b" != "$old" ] || continue
    names="$(on "$s" 'docker ps --format "{{.Names}}"' 2>/dev/null)" || continue
    ok=1
    for c in $(printf '%s' "$roles" | tr ',' ' '); do
      grep -qx "barking-$c-1" <<<"$(awk '{print $1}' <<<"$names")" || ok=0
    done
    [ "$ok" -eq 0 ] || return 0
  done
  return 1
}

os_upgrade_host() { # SSH REBOOT(0|1)
  local s="$1" force="$2" i roles old_boot
  i="$(fleet_index "$s")"
  roles="${FLEET_ROLES[$i]}"
  echo "==> $s: OS upgrade" >&2
  if fleet_dry; then echo "would upgrade the OS of $s ($roles), reboot $([ "$force" -eq 1 ] && echo always || echo 'if required'), control, DNS back"; return 0; fi
  fleet_sudo_ok "$s" || return 2
  dns_out_and_wait "$s" "$roles" || return 1
  on "$s" 'sudo -n apt-get update && sudo -n env DEBIAN_FRONTEND=noninteractive apt-get -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold full-upgrade' >&2 \
    || { fleet_err "$s: apt-get full-upgrade failed; left out of the DNS; os-upgrade stopped"; return 1; }
  if [ "$force" -eq 1 ] || on "$s" 'test -e /var/run/reboot-required'; then
    echo "==> $s: rebooting" >&2
    old_boot="$(boot_id "$s")"
    on "$s" 'nohup sudo -n systemctl reboot >/dev/null 2>&1 </dev/null &' || true
    wait_back "$s" "$roles" "$old_boot" \
      || { fleet_err "$s did not come back within ${FLEET_REBOOT_WAIT}s (ssh and containers); left out of the DNS; os-upgrade stopped"; return 1; }
  fi
  control_host "$s" "$roles" || { fleet_err "$s: left out of the DNS; os-upgrade stopped"; return 1; }
  case ",$roles," in *,relay,*) dns_put_back "$FLEET_PUSH_NAME" "$s" || return 1 ;; esac
  case ",$roles," in *,gate,*) dns_put_back "$FLEET_GATE_NAME" "$s" || return 1 ;; esac
}

fleet_os_upgrade() { # REBOOT(0|1) [SSH...]
  local force="$1" s i list="" canary="" rc=0 r
  shift
  for s in "$@"; do fleet_index "$s" >/dev/null || { fleet_err "$s is not in the inventory"; exit 2; }; done
  [ "${#FLEET_SSH[@]}" -gt 0 ] || { fleet_err "the inventory is empty: nothing to upgrade"; return 1; }
  if [ "$#" -gt 0 ]; then list="$*"
  else
    canary="$(fleet_canary)"
    list="$canary"
    for s in "${FLEET_SSH[@]}"; do [ "$s" = "$canary" ] || list="$list $s"; done
  fi
  for s in $list; do
    discover "$s" || { fleet_err "$s: unreachable over ssh; skipped"; rc=1; continue; }
    r=0; os_upgrade_host "$s" "$force" || r=$?
    case "$r" in 0) ;; 2) rc=1 ;; *) return 1 ;; esac
  done
  return "$rc"
}
