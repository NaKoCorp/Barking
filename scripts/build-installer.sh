#!/usr/bin/env bash
# Builds the installer of a hosted machine from deploy/machine/: one script,
# to give to a new Debian server as its cloud-init user data.
# Usage: scripts/build-installer.sh --version V --sums SHA256SUMS --out FILE [--base-url URL]
#   --sums      SHA256SUMS of the release, in the directory of its programs:
#               the digests of the programs are computed again
#   --base-url  where the machine downloads the programs (for the VM test);
#               default: the GitHub release vV
# The result holds three placeholders, once each, for whoever makes the
# machine: the enrolment token, and the addresses of the API and the watcher.
# Compatible with bash 3.2 (macOS).
set -euo pipefail

racine="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/release-lib.sh
. "$racine/scripts/release-lib.sh"
source_dir="$racine/deploy/machine"
usage="usage: scripts/build-installer.sh --version V --sums SHA256SUMS --out FILE [--base-url URL]"
# Providers take 16 KiB of user data. 512 bytes of them are for what replaces
# the placeholders.
max_size=$((16384 - 512))

version="" sums="" out="" base_url=""
while [ $# -gt 0 ]; do
  [ $# -ge 2 ] || erreur "$usage"
  case "$1" in
    --version) version="$2" ;;
    --sums) sums="$2" ;;
    --out) out="$2" ;;
    --base-url) base_url="$2" ;;
    *) erreur "$usage" ;;
  esac
  shift 2
done
if [ -z "$version" ] || [ -z "$sums" ] || [ -z "$out" ]; then erreur "$usage"; fi
[[ $version =~ ^[0-9A-Za-z.+-]+$ ]] || erreur "not a version: $version"
[ -n "$base_url" ] || base_url="https://github.com/NaKoCorp/Barking/releases/download/v$version"
address='^https?://[][A-Za-z0-9._:/-]+$'
[[ $base_url =~ $address ]] || erreur "not an address: $base_url"
[ -f "$sums" ] || erreur "missing file: $sums"

# Prints the digest of a program: once in SHA256SUMS, and the program's own.
digest() { # $1 = program, $2 = architecture
  local name="$1-$version-$2-unknown-linux-musl" file sum
  file="$(dirname "$sums")/$name"
  sum="$(awk -v name="$name" '$2 == name { print $1 }' "$sums")"
  case "$sum" in
    "") erreur "no sum for $name in $sums" ;;
    *$'\n'*) erreur "$name is twice in $sums" ;;
  esac
  [[ $sum =~ ^[0-9a-f]{64}$ ]] || erreur "the sum of $name is not a SHA-256"
  [ -f "$file" ] || erreur "missing program: $file"
  [ "$(sha256_de "$file")" = "$sum" ] || erreur "the sum of $name is not the sum of the program"
  printf '%s\n' "$sum"
}

tmp="$(mktemp -d "${TMPDIR:-/tmp}/barking-installer.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    "%%FILE "*"%%")
      name="${line#"%%FILE "}"
      name="${name%"%%"}"
      [ -f "$source_dir/$name" ] || erreur "missing file: deploy/machine/$name"
      # EOF alone on a line would end the file too early.
      if grep -qx EOF "$source_dir/$name"; then erreur "$name holds a line EOF"; fi
      cat "$source_dir/$name"
      continue
      ;;
    *"%%VERSION%%"*) line="${line/"%%VERSION%%"/$version}" ;;
    *"%%BASE_URL%%"*) line="${line/"%%BASE_URL%%"/$base_url}" ;;
    *"%%"*"%%")
      name="${line#*"%%"}"
      name="${name%"%%"}"
      sum="$(digest "${name% *}" "${name#* }")"
      line="${line%%"%%"*}$sum"
      ;;
  esac
  printf '%s\n' "$line"
done <"$source_dir/install.sh.in" >"$tmp/install.sh"

for name in ENROL_TOKEN API_URL WATCHER_URL; do
  count="$(grep -o "@$name@" "$tmp/install.sh" | wc -l | tr -d ' ')" || count=0
  [ "$count" = 1 ] || erreur "@$name@ must be there once, not $count times"
done
if grep -q '%%' "$tmp/install.sh"; then erreur "something of the template is left"; fi
size="$(wc -c <"$tmp/install.sh" | tr -d ' ')"
[ "$size" -le "$max_size" ] || erreur "the installer is too long: $size bytes, $max_size at most"
cp "$tmp/install.sh" "$out"
