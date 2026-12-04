#!/usr/bin/env bash
# Host tests of scripts/check-docs.sh on the fixture trees scripts/tests/check-docs/{ok,broken}.
# Compatible with bash 3.2 (macOS).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
check="$root/scripts/check-docs.sh"
fix="$root/scripts/tests/check-docs"

fail() { echo "FAIL: $*" >&2; exit 1; }

[ -x "$check" ] || fail "scripts/check-docs.sh is missing or not executable"

# A clean tree: exit 0 and no output.
status=0
out="$("$check" "$fix/ok" 2>&1)" || status=$?
[ "$status" -eq 0 ] || fail "ok/ exited $status: $out"
[ -z "$out" ] || fail "ok/ printed: $out"

# A tree with one of each fault: exit 1 and one line per fault.
status=0
out="$("$check" "$fix/broken" 2>&1)" || status=$?
[ "$status" -eq 1 ] || fail "broken/ exited $status, expected 1: $out"
for line in \
  "missing fr/cli/sync.md" \
  "not in toc.yml: en/cli/extra.md" \
  "broken link in en/cli/index.md: ../cli/nope.md" \
  "no description: fr/app/help.md" \
  "bad frontmatter: fr/app/index.md"; do
  printf '%s\n' "$out" | grep -qxF "$line" || fail "broken/ lacks the line '$line' in: $out"
done
[ "$(printf '%s\n' "$out" | wc -l | tr -d ' ')" -eq 5 ] || fail "broken/ should print exactly 5 lines: $out"

echo "check-docs: ok"
