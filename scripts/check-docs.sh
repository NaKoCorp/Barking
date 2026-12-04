#!/usr/bin/env bash
# Usage: scripts/check-docs.sh [docs-dir]   (default: docs)
# Checks the documentation tree docs/{en,fr}/<section>/<page>.md against docs/toc.yml:
#   - every page of toc.yml exists in both languages        (missing fr/cli/sync.md)
#   - no page outside toc.yml                               (not in toc.yml: en/cli/extra.md)
#   - frontmatter with a title and a description            (no description: fr/app/help.md)
#   - no ": " in an unquoted title or description        (bad frontmatter: fr/app/index.md)
#   - relative links (.md or any file) resolve              (broken link in en/cli/index.md: ../x.md)
#     (links inside fenced code blocks and inline code spans are ignored)
# Only en/ and fr/ count; the rest of docs/ (deploy, assets, ...) is ignored.
# One line per problem; exit 0 when clean, 1 otherwise. Portable bash 3.2 / BSD and GNU tools.
set -euo pipefail

docs="${1:-docs}"
status=0
problem() {
  echo "$*"
  status=1
}

[ -f "$docs/toc.yml" ] || {
  echo "missing toc.yml in $docs" >&2
  exit 1
}

# toc.yml has a fixed shape: "- id: <section>" then "pages: [a, b, c]".
toc="$(awk '
  /^[[:space:]]*-[[:space:]]*id:/ { sub(/^[^:]*:[[:space:]]*/, ""); sec = $0; next }
  /^[[:space:]]*pages:/ {
    line = $0
    sub(/^[^[]*\[/, "", line); sub(/\].*$/, "", line)
    n = split(line, p, /[[:space:]]*,[[:space:]]*/)
    for (i = 1; i <= n; i++) { gsub(/^[[:space:]]+|[[:space:]]+$/, "", p[i]); if (p[i] != "") print sec "/" p[i] ".md" }
  }' "$docs/toc.yml")"

in_toc() { printf '%s\n' "$toc" | grep -qxF "$1"; }

# Missing twins and pages.
for lang in en fr; do
  while IFS= read -r page; do
    [ -n "$page" ] || continue
    [ -f "$docs/$lang/$page" ] || problem "missing $lang/$page"
  done <<EOF
$toc
EOF
done

# Pages on disk: outside toc.yml, frontmatter, links.
files=""
for lang in en fr; do
  [ -d "$docs/$lang" ] || continue
  files="$files
$(cd "$docs" && find "$lang" -type f -name '*.md' | LC_ALL=C sort)"
done

while IFS= read -r f; do
  [ -n "$f" ] || continue
  in_toc "${f#*/}" || problem "not in toc.yml: $f"

  # Frontmatter: between the first two "---" lines, keys title and description with a value.
  keys="$(awk '
    NR == 1 { if ($0 != "---") exit; inside = 1; next }
    inside && $0 == "---" { exit }
    inside { k = $0; sub(/:.*$/, "", k); v = $0; sub(/^[^:]*:[[:space:]]*/, "", v); if (v != "") print k }
  ' "$docs/$f")"
  # A title or description value with ": " breaks YAML unless the whole value is quoted.
  bad="$(awk '
    NR == 1 { if ($0 != "---") exit; inside = 1; next }
    inside && $0 == "---" { exit }
    inside && /^(title|description):/ { v = $0; sub(/^[^:]*:[[:space:]]*/, "", v)
      if (v ~ /: / && v !~ /^".*"$/ && v !~ /^\x27.*\x27$/) { print "bad"; exit } }
  ' "$docs/$f")"
  [ -z "$bad" ] || problem "bad frontmatter: $f"
  printf '%s\n' "$keys" | grep -qx title || problem "no title: $f"
  printf '%s\n' "$keys" | grep -qx description || problem "no description: $f"

  # Relative links outside fenced code blocks and inline code spans (`` `[x](y.md)` `` quotes link syntax).
  dir="$(dirname "$docs/$f")"
  links="$(awk '/^[[:space:]]*(```|~~~)/ { fence = !fence; next } !fence' "$docs/$f" |
    sed -E -e 's/``([^`]|`[^`])*``//g' -e 's/`[^`]*`//g' |
    grep -o ']([^)]*)' | sed -e 's/^](//' -e 's/)$//' || true)"
  while IFS= read -r link; do
    [ -n "$link" ] || continue
    target="${link%% *}" # drop an optional "title"
    case "$target" in
      http://* | https://* | mailto:* | '#'* | /*) continue ;;
    esac
    path="${target%%#*}"
    path="${path%%\?*}"
    [ -n "$path" ] || continue
    [ -e "$dir/$path" ] || problem "broken link in $f: $target"
  done <<EOF
$links
EOF
done <<EOF
$files
EOF

exit "$status"
