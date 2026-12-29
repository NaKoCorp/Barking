#!/usr/bin/env bash
# What scripts/security-check.sh lets through and refuses, in throwaway
# repositories. Needs git and gitleaks. Every value is made up, and put
# together at run time so that this file does not trip the check itself.
set -euo pipefail
# Set when a git hook runs this from a worktree: git would write there.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX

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
  mkdir scripts && cp "$root/scripts/security-check.sh" scripts/
  cp -R "$root/.githooks" "$root/.gitleaks.toml" .
  commit first
}

expect() { # pass|refuse, what, then the command
  local wanted="$1" what="$2" got=pass
  shift 2
  "$@" >out 2>&1 || got=refuse
  [ "$got" = "$wanted" ] && return
  echo "FAIL: $what ($*): expected $wanted, got $got" >&2; cat out >&2
  failures=$((failures + 1))
}

file() { # pass|refuse, path, content: staged, then pushed, then pushed after its removal
  fresh
  mkdir -p "$(dirname "$2")"; printf '%s\n' "$3" > "$2"
  git add -f "$2"; expect "$1" "$2" scripts/security-check.sh --staged
  rm -f out; commit add; expect "$1" "$2" scripts/security-check.sh --push HEAD~1..HEAD
  rm -f out "$2"; commit remove; expect "$1" "$2, then removed" scripts/security-check.sh --push HEAD~2..HEAD
}

file pass docs/page.md "the word secret, and nothing else"
for name in a.p8 a.pem a.sec a.age a.gpg a.kdbx .env config.sops.yaml mise.local.toml fnox.toml \
  fnox.prod.toml "clé.p8" A.P8 .mise.local.toml mise.prod.local.toml .config/mise/config.local.toml .fnox.toml .envrc prod.env; do
  file refuse "dir/$name" "nothing that looks like a secret"
done
file refuse a.yaml "token: ENC[AES256""_GCM,data:abcd,iv:abcd,tag:abcd,type:str]"
file refuse a.txt "-----BEGIN AGE ENCRYPTED"" FILE-----"
file refuse a.txt "-----BEGIN PGP"" MESSAGE-----"
file refuse a.txt '$ANSIBLE'"_VAULT;1.1;AES256"
file refuse a.txt "barking-moderation""-key:$hex"

# What only the merge commit adds: a file, or a line typed in a conflict.
merge() { # path, content
  fresh
  git checkout -q -b side; echo a > a; commit side
  git checkout -q main; echo b > b; commit main
  git -c user.name=t -c user.email=t@example.test merge -q --no-ff --no-commit side
  echo "$2" > "$1"; commit merge
}
sops="token: ENC[AES256""_GCM,data:abcd,iv:abcd,tag:abcd,type:str]"
merge c.txt nothing
expect pass "a merge" scripts/security-check.sh --push HEAD~1..HEAD
merge merged.p8 nothing
expect refuse "a file added by a merge" scripts/security-check.sh --push HEAD~1..HEAD
merge b "$sops"
expect refuse "a secret typed in a merge" scripts/security-check.sh --push HEAD~1..HEAD

# When git complains, gitleaks reports no leak: that is not a pass.
fresh
echo '!*.txt text' > .gitattributes; echo "$sops" > a.txt; commit attributes
expect refuse "a warning from git" scripts/security-check.sh --push HEAD~1..HEAD
expect refuse "a range that does not exist" scripts/security-check.sh --push nosuch..HEAD
# What the user's settings or attributes hide from a diff.
fresh
git config color.ui always
echo "$sops" > a.txt; git add a.txt
expect refuse "colours, staged" scripts/security-check.sh --staged
echo '*.txt -diff' > .gitattributes; commit binary
expect refuse "a file marked binary" scripts/security-check.sh --push HEAD~1..HEAD

# The hook itself, as git calls it: remote and URL, then the refs on stdin.
zero=0000000000000000000000000000000000000000
hook() { echo "refs/heads/x $(git rev-parse HEAD) refs/heads/x ${1:-$zero}" | .githooks/pre-push origin url; }
fresh
git update-ref refs/remotes/origin/main HEAD
echo a > a; commit ordinary
expect pass "a new branch" hook
expect pass "a branch rewritten elsewhere" hook 1111111111111111111111111111111111111111
git checkout -q --orphan alone; echo a > a.p8; commit alone
expect refuse "a branch with no common commit" hook
git update-ref refs/remotes/private/alone HEAD
expect refuse "a commit already on another remote" hook

[ "$failures" -eq 0 ] || exit 1
echo "The security check refuses what it must."
