---
title: Install
description: Get the Barking binaries from a release and check them, build them with cargo, run a relay with Docker, or build the iPhone app.
---

Barking ships three programs: `barking` (the command-line client), `barking-node` (the relay node) and `barking-push` (the wake-up relay for iPhones). Pick the way that suits you: a published binary, a build from source, or a container image for a relay.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](limits.md).

## Release binaries

Each release on the [releases page](https://github.com/NaKoCorp/Barking/releases) carries, for each target, `barking-cli-<version>-<target>`, `barking-node-<version>-<target>`, `barking-push-<version>-<target>`, `barking-gate-<version>-<target>` and `barking-agent-<version>-<target>`, plus a `SHA256SUMS` file and the install script of a [hosted machine](../server/machine.md).

| Target | System |
|---|---|
| `x86_64-unknown-linux-musl` | Linux on x86-64 (static binary) |
| `aarch64-unknown-linux-musl` | Linux on ARM64, such as a Raspberry Pi with a 64-bit system (static binary) |
| `aarch64-apple-darwin` | macOS on Apple silicon (not notarized) |

1. **Download the binaries and `SHA256SUMS`.** Take them from the release page, or with the GitHub CLI:

   ```sh
   gh release download v<version> -R NaKoCorp/Barking
   ```

2. **Check them before you run them.** From a clone of the repository, `scripts/verify-release.sh` checks the checksums and the GitHub provenance attestations, and can rebuild the binaries to compare them:

   ```sh
   scripts/verify-release.sh <version> --from-dir <download-dir>
   ```

   Every step, and what each one proves, is in [Verify a release](../security/verify.md).

3. **Install the client.** Rename the binary and put it on your `PATH`:

   ```sh
   install -m 0755 barking-cli-<version>-<target> ~/.local/bin/barking
   ```

The client keeps its data in `~/.barking`. Use `--home <dir>` to keep several identities apart.

## Build with cargo

Install Rust with [rustup](https://rustup.rs). The toolchain is pinned in [`rust-toolchain.toml`](../../../rust-toolchain.toml): rustup installs that exact version the first time you build.

```sh
git clone https://github.com/NaKoCorp/Barking.git
cd Barking
cargo build --release -p barking-cli -p barking-node -p barking-push
```

The binaries are in `target/release/`: `barking`, `barking-node` and `barking-push`.

> [!NOTE]
> A local `cargo build` does not give the same bytes as a release. Published binaries come from a pinned build environment; to reproduce one, use `scripts/repro-build.sh` as described in [Verify a release](../security/verify.md#full-verification-rebuilding).

## Docker images for a relay

Each release also publishes `ghcr.io/nakocorp/barking-node` and `ghcr.io/nakocorp/barking-push`, for `linux/amd64` and `linux/arm64`, with the tags `X.Y.Z`, `X.Y` and `latest`. An image holds the static binary of the release alone, on an empty base, and runs as an unprivileged user.

```sh
docker run --rm -v barking-node:/var/lib/barking-node ghcr.io/nakocorp/barking-node:<version> init
docker run -d --name barking-node -v barking-node:/var/lib/barking-node -p 4433:4433/udp ghcr.io/nakocorp/barking-node:<version>
```

To go further:

- [Run a relay with Docker](../server/docker.md): volumes, configuration, updates;
- [Docker Compose on a Mac](../server/compose.md): a node, or a node and the push relay;
- [systemd](../server/systemd.md): the binary as a service, without Docker;
- [Verify an image](../security/verify.md#container-images): check where an image comes from, and run it by digest.

## iPhone app

The app runs on iPhone only, with iOS 26.0 or later. It has not shipped on the App Store yet. Until it does, you can build it from source on a Mac with Xcode: the steps are in [Develop: the iOS app](../contribute/develop.md#the-ios-app).

How to use the app once it is installed: [The iPhone app](../app/index.md).

## Next

- [Concepts](concepts.md), if you have not read it yet.
- [Your first conversation](../cli/first-conversation.md) with the command-line client.
- [Run a relay](../server/index.md).
