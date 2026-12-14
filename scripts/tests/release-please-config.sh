#!/usr/bin/env bash
# Test: release-please bumps the version of every workspace crate in Cargo.lock.
# A crate of crates/ missing from the extra-files keeps the old version in
# Cargo.lock, and every `cargo --locked` of the release PR then fails.
# The same holds for the workspace crates listed in the fuzz Cargo.lock.
set -euo pipefail

racine="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
config="$racine/release-please-config.json"

bumped() { # $1 = lock file path relative to the root: the crate names release-please bumps there
  jq -r --arg p "$1" '.packages["."]["extra-files"][]
    | select(.path == $p) | .jsonpath
    | capture("name\\.value==.(?<n>[a-z0-9-]+).").n' "$config" | sort -u
}
workspace_in_lock() { # $1 = lock file path: the crates of crates/ it lists
  for d in "$racine"/crates/*/Cargo.toml; do
    n="$(basename "$(dirname "$d")")"
    if grep -qx "name = \"$n\"" "$racine/$1"; then echo "$n"; fi
  done | sort -u
}

echecs=0
for lock in Cargo.lock crates/barking-core/fuzz/Cargo.lock; do
  manquants="$(comm -23 <(workspace_in_lock "$lock") <(bumped "$lock"))"
  if [ -n "$manquants" ]; then
    echo "FAIL $lock: release-please-config.json does not bump: $(echo "$manquants" | tr '\n' ' ')" >&2
    echecs=$((echecs + 1))
  else
    echo "PASS $lock"
  fi
done
[ "$echecs" -eq 0 ] || exit 1
echo "OK: release-please bumps every workspace crate"
