#!/usr/bin/env bash
# Test: scripts/build-installer.sh and the part of the installer that can run
# without a machine (scripts/tests/machine-vm.sh runs all of it in a VM).
# Needs shellcheck. Compatible with bash 3.2 (macOS).
set -euo pipefail

racine="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=scripts/release-lib.sh
. "$racine/scripts/release-lib.sh"
command -v shellcheck >/dev/null 2>&1 || erreur "shellcheck is required for this test"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/barking-installer-test.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

echecs=0
ok() { echo "ok   $1"; }
ko() { echo "FAIL $1" >&2; echecs=$((echecs + 1)); }
expect() { # $1 = name, $2 = got, $3 = expected
  if [ "$2" = "$3" ]; then ok "$1"; else ko "$1 (got '$2', expected '$3')"; fi
}

# A fake release: one tiny file per program and target.
version=1.2.3
release="$tmp/release"
mkdir -p "$release"
for p in barking-cli barking-node barking-gate barking-agent; do
  for t in x86_64 aarch64; do
    f="$p-$version-$t-unknown-linux-musl"
    echo "$p $t" > "$release/$f"
    printf '%s  %s\n' "$(sha256_de "$release/$f")" "$f" >> "$release/SHA256SUMS"
  done
done

build() { # builds from the sums $1 into $2, other arguments added; sets $rc and $out
  local sums="$1" to="$2"
  shift 2
  rc=0
  out="$("$racine/scripts/build-installer.sh" --version "$version" --sums "$sums" --out "$to" "$@" 2>&1)" || rc=$?
}

one="$tmp/one.sh"
build "$release/SHA256SUMS" "$one"
expect "builds" "$rc" 0
[ -s "$one" ] || { printf '%s\n' "$out" >&2; exit 1; }
build "$release/SHA256SUMS" "$tmp/two.sh"
if cmp -s "$one" "$tmp/two.sh"; then ok "two builds are identical"; else ko "two builds are identical"; fi

expect "the three placeholders, once each, and no other" \
  "$(grep -oE '@[A-Z_]+@' "$one" | sort | tr '\n' ' ')" "@API_URL@ @ENROL_TOKEN@ @WATCHER_URL@ "
expect "nothing of the template is left" "$(grep -c '%%' "$one" || true)" 0
size="$(wc -c < "$one" | tr -d ' ')"
if [ "$size" -le 16384 ]; then ok "at most 16 KiB ($size bytes)"; else ko "at most 16 KiB ($size bytes)"; fi
if bash -n "$one"; then ok "bash -n"; else ko "bash -n"; fi
if shellcheck "$one"; then ok "shellcheck"; else ko "shellcheck"; fi

for p in barking-node barking-gate barking-agent; do
  for t in x86_64 aarch64; do
    expect "the digest of $p for $t" \
      "$(grep -c "$(sha256_de "$release/$p-$version-$t-unknown-linux-musl")" "$one")" 1
  done
done
for f in "$racine"/deploy/machine/*; do
  name="$(basename "$f")"
  [ "$name" != install.sh.in ] || continue
  # Its lines follow one another in the installer.
  if python3 -c 'import sys; a, b = (open(p).read() for p in sys.argv[1:]); sys.exit(a not in b)' "$f" "$one"; then
    ok "holds $name"
  else
    ko "holds $name"
  fi
done

has() { grep -qF -- "$1" "$one"; }
url="https://github.com/NaKoCorp/Barking/releases/download/v$version"
if has "$url"; then ok "downloads from the release"; else ko "downloads from the release"; fi
build "$release/SHA256SUMS" "$tmp/url.sh" --base-url http://203.0.113.1:8000
if grep -qF http://203.0.113.1:8000 "$tmp/url.sh" && ! grep -qF "$url" "$tmp/url.sh"; then
  ok "--base-url"
else
  ko "--base-url"
fi

# Sums that must stop the build, leaving no installer.
refused() { # $1 = name, $2 = expected words, $3 = sums
  rm -f "$tmp/refused.sh"
  build "$3" "$tmp/refused.sh"
  if [ "$rc" -ne 0 ] && [ ! -e "$tmp/refused.sh" ] && [[ $out == *"$2"* ]]; then
    ok "refuses $1"
  else
    ko "refuses $1 (exit $rc: $out)"
  fi
}
gate="barking-gate-$version-aarch64-unknown-linux-musl"
bad="$release/BAD"
zeros="$(printf '0%.0s' $(seq 64))"
sed "s/^[0-9a-f]*  $gate\$/$zeros  $gate/" "$release/SHA256SUMS" > "$bad"
refused "a sum that is not the program's" "$gate" "$bad"
sed "s/^[0-9a-f]*  $gate\$/abc  $gate/" "$release/SHA256SUMS" > "$bad"
refused "a sum that is not a SHA-256" "$gate" "$bad"
grep -v "  $gate\$" "$release/SHA256SUMS" > "$bad"
refused "a missing sum" "$gate" "$bad"
cat "$release/SHA256SUMS" "$release/SHA256SUMS" > "$bad"
refused "a sum given twice" "twice" "$bad"
mkdir "$tmp/alone"
cp "$release/SHA256SUMS" "$tmp/alone/"
refused "sums without their programs" "missing" "$tmp/alone/SHA256SUMS"

# Any failure turns the machine off. What the installer runs before its
# main() is taken as it is, followed by one failure; systemctl is a fake.
mkdir "$tmp/bin"
cat > "$tmp/bin/systemctl" <<'FAKE'
#!/bin/sh
echo "$*" >> "$FAKE_LOG"
FAKE
printf '#!/bin/sh\n' > "$tmp/bin/sleep"
printf '#!/bin/sh\n' > "$tmp/bin/sync"
chmod +x "$tmp/bin"/*
export FAKE_LOG="$tmp/systemctl.log"
sed '/^main() {$/,$d' "$one" > "$tmp/start.sh"
turned_off() { # $1 = name, $2 = expected systemctl calls, $3 = script
  : > "$FAKE_LOG"
  PATH="$tmp/bin:$PATH" bash "$3" >"$tmp/off.out" 2>&1 || true
  expect "$1" "$(cat "$FAKE_LOG")" "$2"
}
off="poweroff --force"
after() { # $1 = name, $2 = what follows the start, $3 = expected calls
  { cat "$tmp/start.sh"; printf '%s\n' "$2"; } > "$tmp/case.sh"
  turned_off "$1" "$3" "$tmp/case.sh"
}
# shellcheck disable=SC2016 # run by the installer's bash
{
  after "off after a failed command" 'false; done=1' "$off"
  after "off after a failure inside a function" 'f() { false; true; }; f; done=1' "$off"
  after "off after a failure in a pipe" 'false | cat; done=1' "$off"
  after "off after a failed command substitution" 'x="$(false)"; done=1' "$off"
  after "off after an unset variable" 'echo "$nothing"; done=1' "$off"
  after "off after an early exit 0" 'exit 0' "$off"
  after "off after a signal" 'kill -TERM $$; done=1' "$off"
  after "left on when all is done" 'done=1' ""
}
head -c $((size / 2)) "$one" > "$tmp/cut.sh"
turned_off "off when half of the script is missing" "$off" "$tmp/cut.sh"

[ "$echecs" -eq 0 ] || { echo "$echecs failure(s)" >&2; exit 1; }
echo "OK: machine installer"
