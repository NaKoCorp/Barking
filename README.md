<div align="center">

# 🐕 Barking

**Open-source, end-to-end encrypted messaging that does not depend on a central server.**

Post-quantum key agreement · Double Ratchet · self-hosted relays · built for unreliable networks

[![CI](https://github.com/NaKoCorp/Barking/actions/workflows/ci.yml/badge.svg)](https://github.com/NaKoCorp/Barking/actions/workflows/ci.yml)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-pinned%20toolchain-orange?logo=rust)
![Status](https://img.shields.io/badge/status-prototype-yellow)

[Quick start](#-quick-start) ·
[Features](#-features) ·
[Documentation](#-documentation) ·
[Run a relay](#-run-a-relay) ·
[Verify a binary](#-verify-a-binary) ·
[Roadmap](#-roadmap) ·
[Sponsor](#-sponsor-barking)

[![Sponsor NaKoCorp](https://img.shields.io/github/sponsors/NaKoCorp?label=Sponsor&logo=GitHub&color=ea4aaa)](https://github.com/sponsors/NaKoCorp)

</div>

---

> [!WARNING]
> **This version is not compatible with older apps, relays or local data.** The network formats and the local database changed at once for post-quantum hardening: update every relay and app together, and expect an existing database to be treated as absent. Contact cards and invitations shared before the update no longer work; ask for a new one.
>
> Barking is a **prototype**. It has not been externally audited, relays can observe client IP addresses, and the public relay network is in beta: its first nodes are up (see the [live network map](https://www.nakocorp.com/en/network/)). Do not rely on it for sensitive communications.

## 📖 Documentation

The full documentation is at [nakocorp.com/en/docs](https://www.nakocorp.com/en/docs/) (French: [nakocorp.com/fr/docs](https://www.nakocorp.com/fr/docs/)). The same pages live in this repository.

| Section | Site | Repository |
|---|---|---|
| Start | [nakocorp.com/en/docs/start](https://www.nakocorp.com/en/docs/start/) | [docs/en/start](docs/en/start/index.md) |
| Command line | [nakocorp.com/en/docs/cli](https://www.nakocorp.com/en/docs/cli/) | [docs/en/cli](docs/en/cli/index.md) |
| Server | [nakocorp.com/en/docs/server](https://www.nakocorp.com/en/docs/server/) | [docs/en/server](docs/en/server/index.md) |
| iPhone app | [nakocorp.com/en/docs/app](https://www.nakocorp.com/en/docs/app/) | [docs/en/app](docs/en/app/index.md) |
| Security | [nakocorp.com/en/docs/security](https://www.nakocorp.com/en/docs/security/) | [docs/en/security](docs/en/security/index.md) |
| Contribute | [nakocorp.com/en/docs/contribute](https://www.nakocorp.com/en/docs/contribute/) | [docs/en/contribute](docs/en/contribute/index.md) |

## ✨ Features

The current prototype ships a command-line client and decentralized internet relay nodes.

| | |
|---|---|
| 🔐 **Encrypted 1:1 messaging** | Identities with 24-word recovery phrases, contact cards, safety codes, delivery receipts, message history and persistent outgoing queues. Messages up to 4,000 UTF-8 bytes. |
| 🛡️ **Post-quantum session setup** | PQXDH (X25519 + ML-KEM) followed by a Double Ratchet. The first message is sealed with a hybrid X25519 + ML-KEM-768 key too, so the sender stays hidden even from someone who breaks X25519 later. |
| 🔁 **Weekly key rotation** | Each device renews its signed prekey and ML-KEM key every 7 days (the iOS app while it is in the foreground, the CLI at each `barking sync`) and keeps the old ones for 30 days. A shared contact card is valid for about a month; contacts learn the new keys on their own. |
| 🧬 **Post-quantum QUIC** | Every QUIC connection (client to relay, relay to relay) negotiates the hybrid `X25519MLKEM768` group, and nothing else: no fallback to X25519 alone. |
| 💾 **Encrypted local storage** | SQLCipher database, keyed from a passphrase in the CLI. |
| 📱 **Multiple devices** | Link up to eight devices to one identity through a file exchange, optionally transfer encrypted history, and synchronize contacts and messages. |
| 📦 **Two transports** | Move `.pkt` files by hand (USB key, email, anything), or run `barking sync` to send and receive through internet relays. |
| 🖧 **Self-hosted relays** | `barking-node` stores encrypted packets over QUIC until recipients fetch them. Config examples and systemd units in [`docs/deploy`](docs/deploy). |
| 🕸️ **Distributed routing** | S/Kademlia node discovery, replication between responsible nodes, client-side reliability scores and retries. |
| 📶 **Built for bad connections** | Resumable fetches, adaptive page sizes and saved synchronization progress. |
| 🔔 **iOS wake-ups (server side)** | Nodes accept wake subscriptions and notify `barking-push`, a stateless relay that forwards sealed tokens to APNs. |

## 🚀 Quick start

Install Rust with [rustup](https://rustup.rs); the toolchain is pinned in [`rust-toolchain.toml`](rust-toolchain.toml).

```sh
cargo build --release -p barking-cli -p barking-node -p barking-push
```

**1. Create an identity and export your contact card**

```sh
./target/release/barking init --name laptop
./target/release/barking card --display-name Alice
```

The CLI asks for a passphrase and stores its data in `~/.barking` (use `--home <dir>` for separate identities).

> [!IMPORTANT]
> Keep the recovery phrase offline. Recovering an identity does **not** restore its contacts or message history.

**2. Add a contact and a relay, then talk**

```sh
./target/release/barking add '<contact-card>' --alias bob --out ./packets
./target/release/barking node add <IP:port> <node-id>
./target/release/barking send bob 'Hello!' --out ./packets
./target/release/barking sync
./target/release/barking messages bob
```

`send` writes packet files **and** queues the message for network delivery. Each participant runs `sync` to push pending packets, receive messages and exchange delivery receipts. Synchronization is manual for now.

> [!NOTE]
> The client finds its first relays in the built-in [bootstrap list](crates/barking-dht/bootstrap.toml): the public relays run by the maintainer. You can also add a relay with `barking node add`, or get one from a contact card that carries valid node records.
>
> Once a version trusts a signer (this one does not yet), a client that no relay answers also tries the relays of a [signed list](docs/en/security/index.md#the-signed-relay-list), which it gets from relays, or from www.nakocorp.com as a last resort.

## 🖧 Run a relay

Each release publishes the images `ghcr.io/nakocorp/barking-node` and `ghcr.io/nakocorp/barking-push` for `linux/amd64` and `linux/arm64`. Docker, Docker Compose and systemd setups, configuration, push relay and the [network map](https://www.nakocorp.com/en/network/) (`barking census`) are covered in the guide.

Full guide: [nakocorp.com/en/docs/server](https://www.nakocorp.com/en/docs/server/) · [in this repo](docs/en/server/index.md)

Example files: [docs/deploy](docs/deploy).

## 🧱 Repository layout

| Crate | Role |
|---|---|
| [`barking-cli`](crates/barking-cli) | `barking` command-line client |
| [`barking-core`](crates/barking-core) | Messenger core: identities, PQXDH, Double Ratchet, storage (no network) |
| [`barking-packet`](crates/barking-packet) | Universal packet format |
| [`barking-proto`](crates/barking-proto) | Client-to-node protocol and QUIC client |
| [`barking-net`](crates/barking-net) | Client-side network view: node selection, reliability scores, sync state |
| [`barking-dht`](crates/barking-dht) | S/Kademlia discovery and replication |
| [`barking-node`](crates/barking-node) | Relay node |
| [`barking-push`](crates/barking-push) | Stateless APNs wake-up relay |
| [`barking-machine`](crates/barking-machine) | Signed formats of a hosted machine's reports (no network) |
| [`barking-agent`](crates/barking-agent) | The agent of a hosted machine: signed reports every minute, obeys nothing |
| [`barking-ffi`](crates/barking-ffi) | UniFFI bindings of the core for the mobile apps |
| [`apple/`](apple) | iOS app and its notification extension (XcodeGen project) |

## 🛠️ Development

```sh
scripts/check.sh
```

Runs formatting checks, Clippy and the workspace tests. Network integration tests open local UDP sockets.

```sh
scripts/install-hooks.sh
```

Installs the git hooks: before a commit, no credential file and no secret (gitleaks); before a push, the same two checks on the commits being pushed, nothing slower. The CI runs `scripts/security-check.sh` with shellcheck, trivy (no HIGH or CRITICAL finding), cargo-deny (advisories, AGPL-compatible licenses) and the workflow linters, and the formatting, clippy and full tests. The hooks need `brew install gitleaks`; running every check by hand also needs `trivy cargo-deny zizmor actionlint shellcheck`. Report vulnerabilities privately: see [SECURITY.md](SECURITY.md).

Linux release builds run in a pinned Rust/Alpine Docker image and produce static musl binaries; Apple binaries are built natively on macOS.

Pull request titles follow [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) (`feat: …`, `fix(node): …`): pull requests are squash-merged, and the title decides the next version and the changelog entry. The `PR title` check enforces the format (`scripts/check-pr-title.sh`).

## ✅ Verify a binary

Releases are built twice per target, compared byte by byte, attested and published with their `SHA256SUMS`. No maintainer key signs a release: GitHub's attestations are the only root of trust, and the reproducible build is the counter-check.

```sh
scripts/verify-release.sh <version>             # checksums and GitHub provenance attestations
scripts/verify-release.sh <version> --rebuild   # and rebuild the binaries locally, then compare
```

Full guide: [nakocorp.com/en/docs/security/verify](https://www.nakocorp.com/en/docs/security/verify/) · [in this repo](docs/en/security/verify.md). Maintainers: [docs/RELEASING.md](docs/RELEASING.md).

## 🗺️ Roadmap

The order is set, the dates are not. Each line links to its epic, where the detailed tasks live. This section is updated when a [milestone](https://github.com/NaKoCorp/Barking/milestones) closes (last update: December 2026). To suggest something, [open a feature request](https://github.com/NaKoCorp/Barking/issues/new?template=feature.yml).

**Done**
- Encrypted one-to-one messaging (CLI), multi-device identities
- Self-hosted QUIC relays with DHT routing and replication
- iPhone app with background wake-ups through push relays
- Attachments on iPhone: photos, videos, voice messages, files

**Now**: [v1 App Store](https://github.com/NaKoCorp/Barking/milestone/1)
- [iPhone app on TestFlight, then the App Store](https://github.com/NaKoCorp/Barking/issues/64)
- [Media: last checks on real devices](https://github.com/NaKoCorp/Barking/issues/18)

**Next**: [Organisation-ready](https://github.com/NaKoCorp/Barking/milestone/2)
- [Organisation networks](https://github.com/NaKoCorp/Barking/issues/193): private networks, separate personal and organisation spaces, revocation, shared directory, SSO enrolment
- [Groups](https://github.com/NaKoCorp/Barking/issues/17)
- [Android app](https://github.com/NaKoCorp/Barking/issues/13), at parity with the iPhone app
- [Prekey rotation](https://github.com/NaKoCorp/Barking/issues/87)
- [Updates for self-hosted relays](https://github.com/NaKoCorp/Barking/issues/20)

**Later**: [Later](https://github.com/NaKoCorp/Barking/milestone/3)
- [Mesh transports: Bluetooth LE, Wi-Fi Aware, LoRa](https://github.com/NaKoCorp/Barking/issues/14)
- [External security audit](https://github.com/NaKoCorp/Barking/issues/19)
- Tor / mixnet integration to hide client IPs from relays
- Optional direct peer-to-peer delivery of messages and attachments, falling back to relays

## 💙 Sponsor Barking

Barking is built in the open and paid for out of pocket. Sponsorships fund what a messenger needs before anyone should rely on it.

**What it costs today.** The public relay network runs on 6 OVHcloud VPS (2 vCores, 4 GB RAM each), 2 per region so one location can go down without taking the network with it:

| Region | Relays | Monthly cost |
|---|---|---|
| 🇫🇷 France | 2 | ~$12 |
| 🇬🇧 United Kingdom | 2 | ~$12 |
| 🇨🇦 Canada | 2 | ~$12 |
| **Total** | **6** | **~$40 (~€390 a year)** |

**What comes next.** An independent audit of the cryptography (PQXDH, Double Ratchet), the iOS and Android apps, and time to maintain the project.

- **$6 a month keeps one relay online.** $40 a month covers the whole network.
- **$100 a month and up** goes to the security audit fund.
- Sponsors don't buy features or a say in the cryptography: Barking stays open and independent.

**[Become a sponsor on GitHub](https://github.com/sponsors/NaKoCorp)** · [Our backers](BACKERS.md)

## 🤝 Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). A first pull request asks you to sign the [Contributor License Agreement](CLA.md).

## 📄 License

[AGPL-3.0-only](LICENSE)
