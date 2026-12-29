---
title: Develop
description: Set up a Barking checkout, run the checks and the tests, install the git hooks, build the iPhone app and open a pull request.
---

This page takes you from a fresh clone to a pull request: the tools to install, the checks to run, and the conventions the CI enforces.

## Set up

1. **Install Rust with rustup.** The toolchain is pinned in [`rust-toolchain.toml`](../../../rust-toolchain.toml), with `rustfmt`, `clippy` and the release targets: rustup installs it the first time you run `cargo` in the repository.
2. **Install cargo-nextest (recommended).** `scripts/check.sh` uses it to run the test binaries in parallel, and falls back to `cargo test` without it.
3. **Install the security tools.** The git hooks and `scripts/security-check.sh` need them; on macOS:

   ```sh
   brew install gitleaks trivy cargo-deny zizmor actionlint shellcheck
   ```

4. **Install the git hooks.**

   ```sh
   scripts/install-hooks.sh
   ```

## Run the checks

```sh
scripts/check.sh
```

In this order, it runs:

- the documentation checks: `scripts/check-docs.sh` on `docs/` and its own tests (see [Write the documentation](docs.md#what-the-ci-checks));
- `cargo fmt --check`;
- `cargo clippy --all-targets --locked -- -D warnings`: a warning fails the check;
- the tests: with cargo-nextest, the `default` profile, then the doc tests; without it, `cargo test --workspace --locked`;
- the deployment script tests (`scripts/tests/stack-init.sh`, `scripts/tests/relay-replica.sh`), which use fake `docker` and `ssh` commands and need no daemon;
- if `docker compose` is installed, `scripts/tests/compose-config.sh`, which resolves [`deploy/compose.yaml`](../../../deploy/compose.yaml) for both profiles.

The `default` nextest profile is the fast loop: it leaves out the test binaries that start real nodes over QUIC or take more than two seconds. The CI runs them all on every pull request; to run them yourself:

```sh
scripts/check.sh --full
```

`--full` uses the `slow` profile, which runs every test binary. The network tests open local UDP sockets on `127.0.0.1`. The profiles are defined in [`.config/nextest.toml`](../../../.config/nextest.toml).

While you work on one crate, test that crate alone:

```sh
cargo nextest run -p barking-core
```

## Git hooks

`scripts/install-hooks.sh` links the versioned hooks of `.githooks/` into your clone's hooks directory. It refuses to replace an existing hook that is not a symbolic link, and leaves the other hooks alone.

- **pre-commit**: `scripts/security-check.sh --staged` on the staged changes: no credential file, no secret.
- **pre-push**: `scripts/security-check.sh --push` on the commits being pushed: the same two checks.

Each takes a second. The hooks keep only what cannot be undone once the commits are public: a secret in the history. Formatting, clippy, the tests and the other security checks run in the CI, which requires them before a merge. Do not skip the hooks with `--no-verify`: a secret the CI finds is already published.

## Security checks

`scripts/security-check.sh` runs the checks of a public repository. The hooks and the CI job `security` call the same script.

| Mode | When | What it covers |
|---|---|---|
| `--staged` | pre-commit | the changes about to be committed, files and gitleaks only |
| `--push <revs...>` | pre-push | those commits, files and gitleaks only |
| `--range <a>..<b>` | pull requests | those commits |
| `--all` | by hand | the whole history and tree |

| Check | What it rejects | Modes |
|---|---|---|
| files | credential files (APNs keys, certificates, provisioning profiles, `.env`, SSH keys, `apple/Local.xcconfig`), encrypted ones included (`*.age`, `*.sops.*`), whatever their content; in every commit, except with `--all`, which looks at the current tree | all |
| gitleaks | secrets in the commits or the staged diff, encrypted ones included ([`.gitleaks.toml`](../../../.gitleaks.toml)) | all |
| shellcheck | warnings in the shell scripts that changed | `--range`, `--all` |
| trivy | vulnerable dependencies, secrets and misconfigurations rated HIGH or CRITICAL ([`trivy.yaml`](../../../trivy.yaml)) | `--range`, `--all` |
| cargo-deny | RustSec advisories, licenses not compatible with the AGPL, sources other than crates.io ([`deny.toml`](../../../deny.toml)) | `--range`, `--all` |
| zizmor, actionlint | problems in the GitHub Actions workflows | `--range`, `--all` |

A missing tool fails the check and says how to install it.

## The iOS app

You need a Mac with Xcode (the version in `.xcode-version` is the one the CI uses), rustup, and [XcodeGen](https://github.com/yonaskolb/XcodeGen). The app targets iOS 26.0 and iPhone only.

1. **Set your Apple team.** Copy the template and set `DEVELOPMENT_TEAM`:

   ```sh
   cp apple/Local.xcconfig.example apple/Local.xcconfig
   ```

   `apple/Local.xcconfig` is ignored by git, and `scripts/security-check.sh` refuses to commit it. It can also name a push relay (`BARKING_RELAY_*`) and the nodes a new install starts with (`BARKING_BOOTSTRAP_NODES`); without a push relay, notifications stay off.

2. **Build the Rust library.** This compiles `barking-ffi` for the iPhone and the simulator, and generates the Swift bindings in `target/apple/`:

   ```sh
   scripts/build-xcframework.sh
   ```

   Add `--release` for the Release configuration: it refuses a library built with the development profile. For the simulator, the library contains the arm64 architecture only (Apple silicon Macs).

3. **Generate the Xcode project.**

   ```sh
   cd apple && xcodegen generate
   ```

4. **Open `apple/Barking.xcodeproj` and run.** Pick the `Barking` scheme and your iPhone.

To build and test without opening Xcode, `scripts/test-ios.sh` regenerates the project and the library when they are stale, then builds once and runs each test plan without rebuilding:

```sh
scripts/test-ios.sh build
scripts/test-ios.sh unit
scripts/test-ios.sh ui
scripts/test-ios.sh all
```

`unit` and `ui` take test class names to run only those. `tour en`, `tour fr` and `tour ax3` run the screenshot tour in English, in French, or with a large accessibility text size. The script creates a simulator named `Barking iPhone` if none exists. `scripts/test-ios.sh --help` lists every option.

## Pull requests

Pull requests are squash-merged: the title becomes the commit message, and release-please reads it to choose the next version and write the changelog. Titles therefore follow [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/):

```text
<type>(<scope>)!: <description>
```

- `type` is one of `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `ci`, `build`, `chore`, `revert`.
- The scope and the `!` (a breaking change) are optional. A scope uses lowercase letters, digits, `.`, `_`, `/` and `-`.
- One line, with no trailing space.

Examples: `feat: …`, `fix(node): …`. The `PR title` check runs `scripts/check-pr-title.sh` on every pull request.

## Contributor License Agreement

Before your first pull request can be merged, you sign the [Contributor License Agreement](../../../CLA.md), once. When the bot asks, post this comment on the pull request:

```text
I have read the CLA Document and I hereby sign the CLA
```

You keep the copyright on what you contribute, and you allow the maintainer to distribute it under other licenses as well, including commercial ones. In return, everything merged stays available under the AGPL-3.0 or another OSI-approved license. Signatures are public: they are recorded on the `cla-signatures` branch. [CONTRIBUTING.md](../../../CONTRIBUTING.md) has the summary, CLA.md the full terms.

## Next

- [Contribute](index.md): the map of the crates.
- [Write the documentation](docs.md), if your change affects what a user sees.
