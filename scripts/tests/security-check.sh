#!/usr/bin/env bash
# What scripts/security-check.sh lets through and refuses, in throwaway
# repositories. Needs git and gitleaks. Every value is made up, and put
# together at run time so that this file does not trip the check itself.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/security-check.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
hex="$(printf '0123456789abcdef%.0s' 1 2 3 4)"
failures=0

commit() { git add -Af . && git -c user.name=t -c user.email=t@example.test -c commit.gpgsign=false commit -q -m "$1"; }

# A repository with the script and its configuration, and a first commit.
fresh() {
  cd "$(mktemp -d "$tmp/repo.XXXXXX")"
  git init -q -b main .
  mkdir scripts && cp "$root/scripts/security-check.sh" scripts/ && cp "$root/.gitleaks.toml" .
  commit first
}

expect() { # pass|refuse, what, then the script's arguments
  local wanted="$1" what="$2" got=pass
  shift 2
  scripts/security-check.sh "$@" >out 2>&1 || got=refuse
  [ "$got" = "$wanted" ] && return
  echo "FAIL: $what ($1): expected $wanted, got $got" >&2; cat out >&2
  failures=$((failures + 1))
}

file() { # pass|refuse, path, content: staged, then pushed, then pushed after its removal
  fresh
  mkdir -p "$(dirname "$2")"; printf '%s\n' "$3" > "$2"
  git add -f "$2"; expect "$1" "$2" --staged
  rm -f out; commit add; expect "$1" "$2" --push HEAD~1..HEAD
  rm -f out "$2"; commit remove; expect "$1" "$2, then removed" --push HEAD~2..HEAD
}

file pass docs/page.md "the word secret, and nothing else"
for name in a.p8 a.pem a.sec a.age a.gpg a.kdbx .env config.sops.yaml mise.local.toml fnox.toml fnox.prod.toml "clé.p8"; do
  file refuse "dir/$name" "nothing that looks like a secret"
done
file refuse a.yaml "token: ENC[AES256""_GCM,data:abcd,iv:abcd,tag:abcd,type:str]"
file refuse a.txt "-----BEGIN AGE ENCRYPTED"" FILE-----"
file refuse a.txt "-----BEGIN PGP"" MESSAGE-----"
file refuse a.txt '$ANSIBLE'"_VAULT;1.1;AES256"
file refuse a.txt "barking-moderation""-key:$hex"

# A file that only the merge commit adds.
fresh
git checkout -q -b side; echo a > a; commit side
git checkout -q main; echo b > b; commit main
git -c user.name=t -c user.email=t@example.test merge -q --no-ff --no-commit side
echo x > merged.p8; commit merge
expect refuse "a file added by a merge" --push HEAD~1..HEAD

[ "$failures" -eq 0 ] || exit 1
echo "The security check refuses what it must."
