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
# In a directory mounted noexec, the shell would pass over the fakes and find
# the real commands, which turn this computer off.
fakes_found() {
  : > "$FAKE_LOG"
  PATH="$tmp/bin:$PATH" systemctl --version >/dev/null 2>&1 || true
  grep -qx -- --version "$FAKE_LOG" || erreur "the fake commands in $tmp/bin cannot run (noexec?)"
}
fakes_found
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

# Before a machine is called installed, its units run, without a restart, and
# the agent finds nothing wrong, 10 times in a row. The fakes say all is well,
# except where a case changes it.
cat > "$tmp/bin/barking-agent" <<'FAKE'
#!/bin/sh
echo checked >> "$FAKE_LOG"
[ -z "${FAKE_ALERT-}" ]
FAKE
cat > "$tmp/bin/systemctl" <<'FAKE'
#!/bin/sh
echo "$*" >> "$FAKE_LOG"
case "$*" in
  # FAKE_STOPS: the agent stops after the first check.
  is-active*barking-agent*) [ -z "${FAKE_STOPS-}" ] || ! grep -q checked "$FAKE_LOG" ;;
  show*barking-agent*) echo "${FAKE_RESTARTS-0}" ;;
  show*) echo 0 ;;
esac
FAKE
chmod +x "$tmp/bin"/*
settles() { # $1 = name, $2 = expected exit code and number of checks, $3 = a fake's variable
  local code=0
  { cat "$tmp/start.sh"; printf 'trap - EXIT\nbin=%s\nsettled\n' "$tmp/bin"; } > "$tmp/case.sh"
  : > "$FAKE_LOG"
  env "$3" PATH="$tmp/bin:$PATH" bash "$tmp/case.sh" >"$tmp/off.out" 2>&1 || code=$?
  expect "$1" "$code $(grep -c checked "$FAKE_LOG" || true)" "$2"
}
settles "installed after 10 good checks in a row" "0 10" FAKE_NOTHING=1
settles "not installed when the agent stops after one good instant" "1 1" FAKE_STOPS=1
settles "not installed when a unit restarted" "1 0" FAKE_RESTARTS=1
settles "not installed on an alert" "1 45" FAKE_ALERT=1

# The addresses the agent accepts: https, or http to the machine itself.
address() { # $1 = expected exit code, then addresses
  local want="$1" code url
  shift
  for url in "$@"; do
    code=0
    { cat "$tmp/start.sh"; printf "trap - EXIT\naddress '%s'\n" "$url"; } > "$tmp/case.sh"
    PATH="$tmp/bin:$PATH" bash "$tmp/case.sh" >"$tmp/off.out" 2>&1 || code=$?
    expect "address $url" "$code" "$want"
  done
}
address 0 https://api.example https://api.example:8443/x 'https://[2001:db8::1]/x' \
  http://127.0.0.1:8080/api http://localhost 'http://[::1]:80/'
address 1 http://api.example http://127.0.0.1.example http://localhost.example https:// \
  ftp://api.example '@API_URL@' 'https://a"b'

# main() itself, with a fake root and fake commands. It is cut before it
# installs anything: what follows would act on this computer.
fake="$tmp/root"
sed -e '/^  step="installing the packages"$/,$d' -e '/^  export PATH=/d' \
  -e "s|/etc/|$fake/etc/|g" -e "s|/run/|$fake/run/|g" "$one" > "$tmp/main.in"
printf '}\nmain\n' >> "$tmp/main.in"
# Nor may it leave the fake commands for the real ones.
if grep -qE 'usermod|find /|useradd|export PATH=' "$tmp/main.in"; then
  erreur "main() is not cut where this test expects it"
fi
for command in systemd-run pkill dpkg nft; do printf '#!/bin/sh\n' > "$tmp/bin/$command"; done
printf '#!/bin/sh\necho 0\n' > "$tmp/bin/id"
printf '#!/bin/sh\necho x86_64\n' > "$tmp/bin/uname"
cat > "$tmp/bin/dpkg-query" <<'FAKE'
#!/bin/sh
printf 'installed\topenssh-server\t, ssh-server,\n'
FAKE
cat > "$tmp/bin/apt-mark" <<'FAKE'
#!/bin/sh
echo "apt-mark $*" >> "$FAKE_LOG"
[ "$1" != showhold ] || echo openssh-server
FAKE
cat > "$tmp/bin/apt-get" <<'FAKE'
#!/bin/sh
echo "apt-get $*" >> "$FAKE_LOG"
FAKE
chmod +x "$tmp/bin"/*
run_main() { # $1 = /etc/os-release, $2 = token; sets $guarded, leaves the calls in $FAKE_LOG
  rm -rf "$fake"
  mkdir -p "$fake/etc/systemd/system" "$fake/run"
  printf '%s\n' "$1" > "$fake/etc/os-release"
  sed -e "s|@ENROL_TOKEN@|$2|" -e 's|@API_URL@|https://api.example|' \
    -e 's|@WATCHER_URL@|https://watcher.example|' "$tmp/main.in" > "$tmp/main.sh"
  fakes_found
  : > "$FAKE_LOG"
  PATH="$tmp/bin:$PATH" bash "$tmp/main.sh" >"$tmp/off.out" 2>&1 || true
  guarded=no
  if [ -s "$fake/etc/systemd/system/barking-unfinished.service" ] \
    && grep -qx 'enable barking-unfinished.service' "$FAKE_LOG" \
    && grep -qx -- "$off" "$FAKE_LOG"; then
    guarded=yes
  fi
}
debian=$'ID=debian\nVERSION_ID="13"'
run_main $'ID=ubuntu\nVERSION_ID="26.04"' token
expect "another system turns off, now and at each start" "$guarded" yes
run_main "$debian" 'not a token'
expect "a wrong token turns off, now and at each start" "$guarded" yes
run_main "$debian" token
expect "held packages are released before the purge" \
  "$(grep -oE 'apt-mark unhold openssh-server|purge openssh-server' "$FAKE_LOG" | tr '\n' ';')" \
  "apt-mark unhold openssh-server;purge openssh-server;"

[ "$echecs" -eq 0 ] || { echo "$echecs failure(s)" >&2; exit 1; }
echo "OK: machine installer"
