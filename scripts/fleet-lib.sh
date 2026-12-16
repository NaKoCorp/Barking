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
