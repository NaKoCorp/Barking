#!/usr/bin/env bash
# Security checks of a public repository: the same ones in the git hooks
# (.githooks/) and in the CI job `security`.
# Usage: scripts/security-check.sh --staged          (pre-commit: what is about to be committed, files and gitleaks only)
#        scripts/security-check.sh --push <revs...>  (pre-push: these commits, files and gitleaks only)
#        scripts/security-check.sh --range <a>..<b>  (pull request: these commits)
#        scripts/security-check.sh --all             (whole history and tree)
#
# Checks:
#   files      no credential file (APNs key, certificates, provisioning, .env…)
#   gitleaks   no secret in the commits (or the staged diff)
#   (only with --range and --all: the CI catches them before a merge, and the
#   hooks must stay fast)
#   scripts    shell scripts pass shellcheck
#   trivy      vulnerable dependencies, secrets, misconfigurations: HIGH and CRITICAL fail (trivy.yaml)
#   cargo-deny RustSec advisories, AGPL-compatible licenses, crates.io only (deny.toml)
#   zizmor, actionlint  GitHub Actions workflows
# A missing tool fails the check, with how to install it.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
# Names as they are (git quotes one with an accent, and the patterns below
# miss it), and no colours, which hide a secret from gitleaks. Added to what
# the caller sets the same way.
n="${GIT_CONFIG_COUNT:-0}"
export "GIT_CONFIG_KEY_$n=core.quotePath" "GIT_CONFIG_VALUE_$n=false"
export "GIT_CONFIG_KEY_$((n + 1))=color.ui" "GIT_CONFIG_VALUE_$((n + 1))=false"
export GIT_CONFIG_COUNT=$((n + 2))

usage() { sed -n 4,7p "$0" | sed 's/^# //'; }
fail() { echo "error: $*" >&2; exit 1; }

mode=""
range=""
revs=()
case "${1:-}" in
  --staged) mode=staged ;;
  --range) [ $# -eq 2 ] || { usage; exit 2; }; mode=range; range="$2"; revs=("$2") ;;
  --push) [ $# -ge 2 ] || { usage; exit 2; }; mode=push; shift; revs=("$@") ;;
  --all) mode=all ;;
  -h|--help) usage; exit 0 ;;
  *) usage; exit 2 ;;
esac

need() {
  command -v "$1" >/dev/null 2>&1 || fail "$1 is missing (macOS: brew install $2)"
}

status=0
step() { echo "── $*"; }
bad() { echo "✗ $*" >&2; status=1; }

# Files that hold credentials: never committed, whatever their content.
forbidden='\.(p8|p12|pfx|mobileprovision|keystore|jks|key|pem|sec|age|gpg|kdbx)$|\.sops\.[^/]+$|(^|/)\.?(mise(\.[^/]+)?\.local|fnox(\.[^/]+)?)\.toml$|(^|/)\.?mise/(config|mise)(\.[^/]+)?\.local\.toml$|(^|/)\.env($|\.)|\.env$|(^|/)\.envrc$|(^|/)id_(rsa|ed25519|ecdsa)($|\.)|(^|/)\.netrc$|^apple/Local\.xcconfig$'

case "$mode" in
  staged) files="$(git diff --cached --name-only --diff-filter=ACMR)" ;;
  range) files="$(git diff --name-only --diff-filter=ACMR "$range")" ;;
  push) files="" ;; # only the scripts of --range need them
  all) files="$(git ls-files)" ;;
esac
# Every commit counts, not only the last tree: a file added then removed is
# published too. -c: also what a merge commit itself adds.
seen="$files"
case "$mode" in
  range|push) seen="$(git log -c --format= --name-only --diff-filter=ACMR "${revs[@]}" | sort -u)" ;;
esac

step "files: no credential file"
if found="$(printf '%s\n' "$seen" | grep -iE "$forbidden")"; then
  bad "credential files: $(echo "$found" | tr '\n' ' ')(move them out of the repository)"
fi

step "gitleaks: no secret"
need gitleaks gitleaks
# When git fails or warns, gitleaks prints it, skips the commit and reports no
# leak: any output is a failure.
leaks() { # <- arguments of gitleaks git
  local out
  if out="$(gitleaks git "$@" --redact --no-banner --log-level warn . 2>&1)" && [ -z "$out" ]; then return 1; fi
  printf '%s\n' "$out" >&2
}
# Merges too, against their first parent: git log shows no diff for them.
diffs="--text --no-renames --diff-merges=first-parent"
case "$mode" in
  staged) if leaks --pre-commit --staged; then bad "gitleaks: a secret in the staged changes, or an error"; fi ;;
  range|push) if leaks --log-opts="$diffs ${revs[*]}"; then bad "gitleaks: a secret in ${revs[*]}, or an error"; fi ;;
  all) if leaks --log-opts="$diffs --full-history --all"; then bad "gitleaks: a secret in the history, or an error"; fi ;;
esac

if [ "$mode" = range ] || [ "$mode" = all ]; then
  step "shellcheck: shell scripts"
  need shellcheck shellcheck
  scripts="$(printf '%s\n' "$files" | grep -E '(\.sh$|^\.githooks/)' || true)"
  if [ -n "$scripts" ]; then
    # shellcheck disable=SC2086 # one path per word, none with spaces
    shellcheck --severity=warning $scripts || bad "shellcheck"
  fi

  step "trivy: HIGH and CRITICAL findings"
  need trivy trivy
  # Local directories git ignores are not part of the repository.
  skip="$(git ls-files --others --ignored --exclude-standard --directory | sed -n 's|/$||p' | paste -sd, -)"
  skip="target,dist${skip:+,$skip}"
  trivy fs --config trivy.yaml --skip-dirs "$skip" --quiet . >/dev/null || {
    trivy fs --config trivy.yaml --skip-dirs "$skip" --quiet --format table . >&2 || true
    bad "trivy"
  }

  step "cargo-deny: advisories, licenses, bans, sources"
  need cargo-deny cargo-deny
  if ! report="$(cargo deny --locked check --hide-inclusion-graph 2>&1)"; then
    echo "$report" >&2
    bad "cargo-deny"
  fi

  step "zizmor, actionlint: workflows"
  need zizmor zizmor
  need actionlint actionlint
  zizmor --quiet --format plain .github/workflows/ || bad "zizmor"
  # The runner labels of this repository are newer than actionlint's list.
  # actionlint does not know the self-repository syntax ($/path, supported by GitHub); remove the
  # second -ignore once it does.
  actionlint -ignore 'label ".*" is unknown' \
    -ignore '"\$/[^"]*" (at "uses" is not following the format|in invalid format because ref is missing)' \
    || bad "actionlint"
fi

if [ "$status" -ne 0 ]; then
  echo "security checks failed" >&2
  exit 1
fi
echo "security checks passed"
