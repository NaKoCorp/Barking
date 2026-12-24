#!/usr/bin/env bash
# Usage: scripts/check.sh [--full]
#   (no option)  fmt, clippy, fast nextest profile (default), doc tests.
#   --full       the same with the slow nextest profile (every binary,
#                including the network tests); the CI runs it.
set -euo pipefail
cd "$(dirname "$0")/.."
profile=default
case "${1-}" in
  "") ;;
  --full) profile=slow ;;
  *)
    echo "usage: scripts/check.sh [--full]" >&2
    exit 2
    ;;
esac
[ "$#" -le 1 ] || {
  echo "usage: scripts/check.sh [--full]" >&2
  exit 2
}
# Documentation tree (docs/en and docs/fr against docs/toc.yml); skipped while
# the pages are not written. Its own host test always runs.
if [ -d docs/en ]; then
  scripts/check-docs.sh
fi
scripts/tests/check-docs.sh
cargo fmt --check
# Only the app in the foreground rotates its key packets (spec PQ §5.2): the
# notification extension never calls the key maintenance. The directory must
# exist: a moved extension would make the grep pass on nothing.
[ -d apple/NotificationService ] || {
  echo "error: apple/NotificationService is missing (update this check)" >&2
  exit 1
}
if grep -rn maintainPrekeys apple/NotificationService; then
  echo "error: the notification extension calls maintainPrekeys" >&2
  exit 1
fi
# Only the app runs the attachment transfers and sweeps their directory
# (plan pièces jointes, "local files"): the extension opens the database
# without an attachment directory and never runs a transfer.
if grep -rn runAttachmentTransfers apple/NotificationService; then
  echo "error: the notification extension calls runAttachmentTransfers" >&2
  exit 1
fi
# The share extension only queues (spec partie G, ruling "opening the core in
# the extension"): the app prepares, uploads, sweeps and syncs. Same rule:
# the directory must exist.
[ -d apple/ShareExtension ] || { echo "error: apple/ShareExtension is missing (update this check)" >&2; exit 1; }
if grep -rnE 'maintainPrekeys|runAttachmentTransfers|refreshSync|sync\(reason:' apple/ShareExtension apple/BarkingKit/Share; then
  echo "error: the share extension only queues; the app prepares, uploads and syncs" >&2; exit 1
fi
# Only the app in the foreground starts a rescue entry: an extension has
# neither the time nor the user's eyes, and must never contact a list's site.
# The three directories must exist (the first two are checked above).
[ -d apple/BarkingKit/Share ] || { echo "error: apple/BarkingKit/Share is missing (update this check)" >&2; exit 1; }
if grep -rn rescueEntry apple/NotificationService apple/ShareExtension apple/BarkingKit/Share; then
  echo "error: an extension starts a rescue entry" >&2
  exit 1
fi
cargo clippy --all-targets --locked -- -D warnings
# cargo-nextest runs the test binaries in parallel (cargo test runs them one
# after the other); without it, fall back to the complete cargo test.
if cargo nextest --version >/dev/null 2>&1; then
  cargo nextest run --workspace --locked --profile "$profile"
  cargo test --workspace --locked --doc
else
  cargo test --workspace --locked
fi
# Deployment: set-up, relay replica and fleet scripts (fake docker and ssh, no
# daemon), and deploy/compose.yaml for both profiles (needs docker compose,
# no daemon).
scripts/tests/stack-init.sh
scripts/tests/relay-replica.sh
scripts/tests/fleet.sh
# Installer of a hosted machine (its VM test, machine-vm.sh, runs in the CI).
scripts/tests/machine-installer.sh
if docker compose version >/dev/null 2>&1; then
  scripts/tests/compose-config.sh
fi
