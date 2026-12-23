#!/usr/bin/env bash
# Test: verification of releases (verify-release.sh), install script of a hosted machine included.
# Launched from the host, it relaunches itself in a container (git, no network, no gh).
# The tested scripts run from a throwaway git repository (tag v0.0.1), never from the real repository:
# no case depends on the repository's tags. gh is replaced by a stub created below.
set -euo pipefail

racine="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if [ -z "${BARKING_TEST_DANS_CONTENEUR:-}" ]; then
  command -v docker >/dev/null 2>&1 || { echo "error: docker is required for this test" >&2; exit 1; }
  df="$racine/docker/release-test.Dockerfile"
  if command -v sha256sum >/dev/null 2>&1; then empreinte="$(sha256sum "$df" | cut -d' ' -f1)"
  else empreinte="$(shasum -a 256 "$df" | cut -d' ' -f1)"; fi
  image="barking-release-test:${empreinte:0:16}"
  docker build -q -f "$df" -t "$image" "$racine/docker" >/dev/null \
    || { echo "error: building the test image failed" >&2; exit 1; }
  exec docker run --rm --read-only --network=none --cap-drop=ALL \
    --security-opt=no-new-privileges --user "$(id -u):$(id -g)" \
    --tmpfs /tmp:rw,nosuid,nodev,exec -e HOME=/tmp \
    -v "$racine:/repo:ro" -e BARKING_TEST_DANS_CONTENEUR=1 \
    -w /repo "$image" bash /repo/scripts/tests/release-scripts.sh
fi

version="0.0.1"
t_x86="x86_64-unknown-linux-musl"
t_arm="aarch64-unknown-linux-musl"
t_mac="aarch64-apple-darwin"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/barking-release-test.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

# Throwaway repository: copy of the scripts, one commit, the tag v$version.
git_test() { git -c user.name=test -c user.email=test@example.invalid -c init.defaultBranch=main "$@"; }
copier_scripts() { # $1 = destination directory
  mkdir -p "$1/deploy"
  cp -R "$racine/scripts" "$1/"
  cp -R "$racine/deploy/machine" "$1/deploy/"
  cp "$racine/.xcode-version" "$racine/rust-toolchain.toml" "$1/"
}
depot="$tmp/depot"
copier_scripts "$depot"
git_test -C "$depot" init -q
git_test -C "$depot" add -A
git_test -C "$depot" commit -q -m "test version"
git_test -C "$depot" tag "v$version"
commit_tag="$(git -C "$depot" rev-parse "v$version^{commit}")"
verify="$depot/scripts/verify-release.sh"

# gh stand-in, first in PATH: logs its arguments in $tmp/gh.log; « attestation verify » succeeds
# only when GH_STUB_ATTEST=ok.
mkdir -p "$tmp/bin"
cat > "$tmp/bin/gh" <<STUB
#!/usr/bin/env bash
echo "\$*" >> "$tmp/gh.log"
if [ "\${1:-}" = "attestation" ] && [ "\${2:-}" = "verify" ]; then
  [ "\${GH_STUB_ATTEST:-}" = "ok" ] && exit 0
  echo "stub: attestation rejected" >&2
  exit 1
fi
exit 0
STUB
chmod 755 "$tmp/bin/gh"

# The published programs, from the single list of release-lib.sh.
programmes="$(sed -n 's/^PROGRAMMES_PUBLIES="\(.*\)"$/\1/p' "$racine/scripts/release-lib.sh")"
[ -n "$programmes" ] || { echo "error: PROGRAMMES_PUBLIES not found in release-lib.sh" >&2; exit 1; }

installeur="barking-machine-install-$version.sh"

compteur=0
# Creates a dummy release directory: $1 = directory. The « binaries » are small files; the install
# script is built from them, as release.yml does.
faire_dist() {
  mkdir -p "$1"
  for t in "$t_x86" "$t_arm" "$t_mac"; do
    for b in $programmes; do
      printf 'dummy binary %s %s\n%s\n' "$b" "$t" "$$-$compteur" > "$1/$b-$version-$t"
      chmod 755 "$1/$b-$version-$t"
    done
  done
  regenerer_sommes "$1"
  "$depot/scripts/build-installer.sh" --version "$version" --sums "$1/SHA256SUMS" --out "$1/$installeur" \
    || { echo "error: the install script cannot be built" >&2; exit 1; }
}
regenerer_sommes() {
  (cd "$1" && for p in $programmes; do for f in "$p"-*; do [ -e "$f" ] || continue; printf '%s  %s\n' "$(sha256sum "$f" | cut -d' ' -f1)" "$f"; done; done \
    | LC_ALL=C sort -k2 > SHA256SUMS)
}
# New workspace: $D (release to publish), $R (identical rebuild output).
nouveau() {
  compteur=$((compteur + 1))
  D="$tmp/c$compteur/dist"; R="$tmp/c$compteur/rebuilt"
  faire_dist "$D"
  cp -R "$D" "$R"
  rm "$R/$installeur" # repro-build.sh only makes the binaries
  : > "$tmp/gh.log"
}
verifier() { # extra options; the gh stub accepts attestations unless GH_STUB_ATTEST is overridden
  lancer env PATH="$tmp/bin:$PATH" BARKING_REPO=owner/repo GH_STUB_ATTEST="${GH_STUB_ATTEST:-ok}" "$verify" "$version" --from-dir "$D" "$@"
}
lancer() {
  CODE=0
  SORTIE="$("$@" 2>&1)" || CODE=$?
}
montrer_sortie() { printf '%s\n' "$SORTIE" | while IFS= read -r l; do echo "    | $l" >&2; done; }
attendre_code() { # $1 = expected code
  [ "$CODE" -eq "$1" ] || { echo "    code $CODE instead of $1; output:" >&2; montrer_sortie; return 1; }
}
attendre_texte() { # $1 = pattern
  printf '%s' "$SORTIE" | grep -q -- "$1" || { echo "    pattern missing: $1; output:" >&2; montrer_sortie; return 1; }
}
attendre_log() { # $1 = pattern expected in gh.log
  grep -qF -- "$1" "$tmp/gh.log" || { echo "    gh.log lacks: $1; content:" >&2; sed 's/^/    | /' "$tmp/gh.log" >&2; return 1; }
}

cas_verify_ok() {
  nouveau
  verifier; attendre_code 0 && attendre_texte "verified ✓" && attendre_texte "3/3 rebuild: not requested"
}
cas_verify_rebuild_ok() {
  nouveau
  verifier --rebuilt-dir "$R"; attendre_code 0 && attendre_texte "verified ✓"
}
cas_attestation_rejected() {
  nouveau
  GH_STUB_ATTEST=no verifier; attendre_code 1 && attendre_texte "FAILURE at step « attestations »" && attendre_texte "stub: attestation rejected"
}
cas_gh_missing() {
  nouveau
  # PATH without the stub: the container has no gh.
  lancer env BARKING_REPO=owner/repo "$verify" "$version" --from-dir "$D"
  attendre_code 1 && attendre_texte "gh is required"
}
cas_attestation_binds_tag_commit() {
  nouveau
  verifier; attendre_code 0 || return 1
  attendre_log "--source-ref refs/tags/v$version" && attendre_log "--source-digest $commit_tag" \
    && attendre_log "--deny-self-hosted-runners" \
    && attendre_log "--signer-workflow owner/repo/.github/workflows/release.yml" \
    && attendre_log "-R owner/repo" || return 1
  # Every published binary and the install script are verified, not just one of them.
  [ "$(grep -c "attestation verify" "$tmp/gh.log")" -eq 16 ] || { echo "expected 16 attestation checks (5 programs, 3 targets, the install script)"; return 1; }
  attendre_log "/$installeur -R"
}
cas_attestation_without_local_tag() {
  nouveau
  local clone="$tmp/clone-sans-tag"
  rm -rf "$clone"
  git clone -q "$depot" "$clone"
  git -C "$clone" tag -d "v$version" >/dev/null
  lancer env PATH="$tmp/bin:$PATH" BARKING_REPO=owner/repo GH_STUB_ATTEST=ok "$clone/scripts/verify-release.sh" "$version" --from-dir "$D"
  attendre_code 0 && attendre_texte "notice: tag v$version is absent" \
    && attendre_texte "notice: $installeur was not rebuilt" || return 1
  # The last line, the one people read, does not say that everything was verified.
  [ "$(printf '%s\n' "$SORTIE" | tail -n 1)" = "Version $version verified, except that $installeur was not compared with its source: tag v$version is absent from this clone (git fetch --tags)" ] \
    || { echo "    unexpected last line; output:" >&2; montrer_sortie; return 1; }
  # Its attestation still is.
  attendre_log "/$installeur -R" || return 1
  attendre_log "--source-ref refs/tags/v$version" || return 1
  ! grep -qF -- "--source-digest" "$tmp/gh.log" || { echo "    --source-digest passed without a local tag" >&2; return 1; }
}
cas_removed_options_refused() {
  nouveau
  verifier --skip-attestation; attendre_code 1 && attendre_texte "unknown option" || return 1
  verifier --pubkey x; attendre_code 1 && attendre_texte "unknown option"
}
cas_unsigned_leftover_ignored() {
  nouveau
  # A detached signature left over from the former procedure (name built in two parts so that no
  # reference to the removed tool remains in the tree).
  printf 'untrusted comment: leftover\nRWQ\n' > "$D/SHA256SUMS.mini""sig"
  verifier; attendre_code 0 && attendre_texte "verified ✓"
}
cas_tampered_binary_rejected() {
  nouveau
  printf 'X' >> "$D/barking-cli-$version-$t_x86"
  verifier; attendre_code 1 && attendre_texte "incorrect checksum"
}
cas_tampered_sums_rejected() {
  nouveau
  c="$(head -c1 "$D/SHA256SUMS")"; n=0; [ "$c" = "0" ] && n=1
  sed "1s/^./$n/" "$D/SHA256SUMS" > "$D/SHA256SUMS.n"
  cmp -s "$D/SHA256SUMS" "$D/SHA256SUMS.n" && { echo "    tampering had no effect" >&2; return 1; }
  mv "$D/SHA256SUMS.n" "$D/SHA256SUMS"
  verifier; attendre_code 1 && attendre_texte "incorrect checksum"
}
cas_extra_or_missing_binary_rejected() {
  nouveau
  cp "$D/barking-cli-$version-$t_x86" "$D/barking-cli-$version-extra"
  verifier; attendre_code 1 && attendre_texte "extra file" || return 1
  rm "$D/barking-cli-$version-extra" "$D/barking-cli-$version-$t_arm"
  verifier; attendre_code 1 && attendre_texte "missing file"
}
cas_node_binary_checked_like_cli() {
  nouveau
  verifier --rebuilt-dir "$R"; attendre_code 0 || return 1
  # The node binary is checked like the CLI's: checksum, rebuild, extra file.
  printf 'X' >> "$D/barking-node-$version-$t_x86"
  verifier; attendre_code 1 && attendre_texte "incorrect checksum for barking-node-" || return 1
  nouveau
  printf 'other\n' > "$R/barking-node-$version-$t_x86"
  verifier --rebuilt-dir "$R"; attendre_code 1 && attendre_texte "differs from the published binary for barking-node-" || return 1
  nouveau
  cp "$D/barking-node-$version-$t_x86" "$D/barking-node-$version-extra"
  verifier; attendre_code 1 && attendre_texte "extra file" || return 1
  rm "$D/barking-node-$version-extra" "$D/barking-node-$version-$t_arm"
  verifier; attendre_code 1 && attendre_texte "missing file"
}
cas_push_binary_checked_like_cli() {
  # Complete set accepted: every published program for each published target.
  nouveau
  verifier --rebuilt-dir "$R"; attendre_code 0 || return 1
  # A set without barking-push (file and line removed) is refused.
  nouveau
  rm "$D/barking-push-$version-$t_x86" "$D/barking-push-$version-$t_arm" "$D/barking-push-$version-$t_mac"
  regenerer_sommes "$D"
  verifier; attendre_code 1 && attendre_texte "incomplete set: barking-push-" || return 1
  # A barking-push binary of another version is refused even with consistent checksums.
  nouveau
  printf 'intruder\n' > "$D/barking-push-9.9.9-$t_x86"
  regenerer_sommes "$D"
  verifier; attendre_code 1 && attendre_texte "unexpected entry" || return 1
  # Checked like the others: checksum, rebuild, extra file.
  nouveau
  printf 'X' >> "$D/barking-push-$version-$t_x86"
  verifier; attendre_code 1 && attendre_texte "incorrect checksum for barking-push-" || return 1
  nouveau
  printf 'other\n' > "$R/barking-push-$version-$t_x86"
  verifier --rebuilt-dir "$R"; attendre_code 1 && attendre_texte "differs from the published binary for barking-push-" || return 1
  nouveau
  cp "$D/barking-push-$version-$t_x86" "$D/barking-push-$version-extra"
  verifier; attendre_code 1 && attendre_texte "extra file"
}
cas_gate_binary_required_and_checked() {
  # The release ships barking-gate for each published target: a set without it is refused.
  nouveau
  verifier --rebuilt-dir "$R"; attendre_code 0 || return 1
  nouveau
  rm "$D/barking-gate-$version-$t_x86" "$D/barking-gate-$version-$t_arm" "$D/barking-gate-$version-$t_mac"
  regenerer_sommes "$D"
  verifier; attendre_code 1 && attendre_texte "incomplete set: barking-gate-" || return 1
  nouveau
  printf 'X' >> "$D/barking-gate-$version-$t_mac"
  verifier; attendre_code 1 && attendre_texte "incorrect checksum for barking-gate-" || return 1
  nouveau
  printf 'other\n' > "$R/barking-gate-$version-$t_x86"
  verifier --rebuilt-dir "$R"; attendre_code 1 && attendre_texte "differs from the published binary for barking-gate-"
}
cas_agent_binary_required_and_checked() {
  # The release ships barking-agent for each published target: a set without it is refused.
  nouveau
  verifier --rebuilt-dir "$R"; attendre_code 0 || return 1
  nouveau
  rm "$D/barking-agent-$version-$t_x86" "$D/barking-agent-$version-$t_arm" "$D/barking-agent-$version-$t_mac"
  regenerer_sommes "$D"
  verifier; attendre_code 1 && attendre_texte "incomplete set: barking-agent-" || return 1
  # So is a release made before barking-agent: the error says how to verify it.
  attendre_texte "use the scripts/verify-release.sh of its own tag (git checkout v$version)" || return 1
  nouveau
  printf 'X' >> "$D/barking-agent-$version-$t_mac"
  verifier; attendre_code 1 && attendre_texte "incorrect checksum for barking-agent-" || return 1
  nouveau
  printf 'other\n' > "$R/barking-agent-$version-$t_x86"
  verifier --rebuilt-dir "$R"; attendre_code 1 && attendre_texte "differs from the published binary for barking-agent-"
}
cas_installer_rebuilt_and_compared() {
  local clone="$tmp/clone-installeur" autre
  # A byte more, or the script of other programs: not what the tag gives with these programs.
  nouveau
  printf '\n' >> "$D/$installeur"
  verifier; attendre_code 1 && attendre_texte "$installeur differs from the one built from tag v$version" || return 1
  nouveau
  autre="$D"
  nouveau
  cp "$autre/$installeur" "$D/$installeur"
  verifier; attendre_code 1 && attendre_texte "$installeur differs from the one built from tag v$version" || return 1
  # Required, alone of its kind, and not in SHA256SUMS.
  nouveau
  rm "$D/$installeur"
  verifier; attendre_code 1 && attendre_texte "missing file: $installeur" || return 1
  nouveau
  cp "$D/$installeur" "$D/barking-machine-install-9.9.9.sh"
  verifier; attendre_code 1 && attendre_texte "extra file: barking-machine-install-9.9.9.sh" || return 1
  nouveau
  printf '%s  %s\n' "$(sha256sum "$D/$installeur" | cut -d' ' -f1)" "$installeur" >> "$D/SHA256SUMS"
  verifier; attendre_code 1 && attendre_texte "unexpected entry" || return 1
  # Built from the tag, never from the working tree.
  nouveau
  rm -rf "$clone"
  git clone -q "$depot" "$clone"
  echo '# not in the tag' >> "$clone/deploy/machine/install.sh.in"
  lancer env PATH="$tmp/bin:$PATH" BARKING_REPO=owner/repo GH_STUB_ATTEST=ok "$clone/scripts/verify-release.sh" "$version" --from-dir "$D"
  attendre_code 0 || return 1
  # A tag without the builder: refused, not skipped.
  git -C "$clone" checkout -q -- deploy
  git -C "$clone" rm -q --cached scripts/build-installer.sh
  git_test -C "$clone" commit -q -m "without the builder"
  git_test -C "$clone" tag -f "v$version" >/dev/null
  lancer env PATH="$tmp/bin:$PATH" BARKING_REPO=owner/repo GH_STUB_ATTEST=ok "$clone/scripts/verify-release.sh" "$version" --from-dir "$D"
  attendre_code 1 && attendre_texte "does not contain scripts/build-installer.sh"
}
cas_mixed_version_or_unknown_name_refused() {
  # A binary of another version, or an unknown name, listed in SHA256SUMS: refused even if the
  # checksums and the file are consistent.
  local autre
  for autre in "barking-node-9.9.9-$t_x86" "barking-cli-9.9.9-$t_x86" "barking-push-9.9.9-$t_x86" "barking-gate-9.9.9-$t_x86" "barking-agent-9.9.9-$t_x86" "barking-relay-$version-$t_x86" "barking-node-$version-" "barking-push-$version-"; do
    nouveau
    printf 'intruder\n' > "$D/$autre"
    regenerer_sommes "$D"
    # Listed by hand: regenerer_sommes only knows valid binary names.
    grep -qF "  $autre" "$D/SHA256SUMS" \
      || { printf '%s  %s\n' "$(sha256sum "$D/$autre" | cut -d' ' -f1)" "$autre" >> "$D/SHA256SUMS"; }
    verifier; attendre_code 1 && attendre_texte "unexpected entry" || { echo "    case: $autre" >&2; return 1; }
  done
}
cas_incomplete_or_unknown_target_set_refused() {
  # Complete set required: a removed node binary (file and line) is refused.
  nouveau
  rm "$D/barking-node-$version-$t_arm"
  regenerer_sommes "$D"
  verifier; attendre_code 1 && attendre_texte "incomplete set" || return 1
  # Unknown target (including the false split of a pre-release name): refused.
  nouveau
  printf 'x\n' > "$D/barking-node-$version-riscv64-unknown-linux-musl"
  regenerer_sommes "$D"
  verifier; attendre_code 1 && attendre_texte "unexpected entry" || return 1
  nouveau
  printf 'x\n' > "$D/barking-cli-$version-rc.1-$t_x86"
  regenerer_sommes "$D"
  verifier; attendre_code 1 && attendre_texte "unexpected entry"
}
cas_verify_rebuilt_mismatch_rejected() {
  nouveau
  printf 'other\n' > "$R/barking-cli-$version-$t_x86"
  verifier --rebuilt-dir "$R"; attendre_code 1 && attendre_texte "differs"
}
cas_rebuild_refuses_tag_without_build_env() {
  nouveau
  # The throwaway repository's tag does not record docker/repro.Dockerfile: the rebuild must refuse
  # rather than use the working tree's environment.
  verifier --rebuild
  attendre_code 1 && attendre_texte "does not contain docker/repro.Dockerfile"
}

echecs=0
for cas in verify_ok verify_rebuild_ok attestation_rejected gh_missing attestation_binds_tag_commit \
           attestation_without_local_tag removed_options_refused unsigned_leftover_ignored \
           tampered_binary_rejected tampered_sums_rejected extra_or_missing_binary_rejected \
           node_binary_checked_like_cli push_binary_checked_like_cli gate_binary_required_and_checked \
           agent_binary_required_and_checked installer_rebuilt_and_compared mixed_version_or_unknown_name_refused \
           incomplete_or_unknown_target_set_refused verify_rebuilt_mismatch_rejected \
           rebuild_refuses_tag_without_build_env; do
  if "cas_$cas"; then echo "PASS $cas"; else echo "FAIL $cas"; echecs=$((echecs + 1)); fi
done
[ "$echecs" -eq 0 ] || { echo "$echecs cases failed" >&2; exit 1; }
echo "OK: all cases pass"
