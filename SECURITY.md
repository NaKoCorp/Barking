# Security policy

Barking is a **prototype**: it has not been externally audited (see the warning in the [README](README.md)). Reports are still very welcome, and they shape the audit that must come before any wider use.

## Reporting a vulnerability

Please **do not open a public issue**. Report privately through GitHub:

1. Go to the [Security tab](https://github.com/NaKoCorp/Barking/security) of the repository.
2. Click **Report a vulnerability** and describe the issue, how to reproduce it, and its impact.

You should get an answer within a week. Once a fix is ready, the report is published as a GitHub security advisory, crediting you unless you prefer otherwise.

## Scope

In scope: everything in this repository, in particular

- the protocol and its cryptography (`barking-core`, `barking-packet`, `barking-proto`): confidentiality, authentication, metadata leaks;
- the nodes and the push relay (`barking-node`, `barking-dht`, `barking-push`): remote crashes, resource exhaustion, ways to link a mailbox to a user;
- the clients (`barking-cli`, `barking-net`, `barking-ffi`, the iOS app in `apple/`): local storage, key handling;
- the release process: reproducible builds and GitHub provenance attestations (`scripts/`, `.github/workflows/`).

Out of scope: findings that need a compromised device, and denial of service by sheer volume against a single node.

## Supported versions

Only the `main` branch and the latest release are supported.

## Post-quantum hardening

The risk is "harvest now, decrypt later": someone records traffic or copies a database today and decrypts it once X25519 falls. This describes what is implemented in this version.

**This version is not compatible with older apps, relays or local data.** Network formats changed at once and no legacy decoder is kept. A database created before this version is treated as absent; cards and invitations shared before it are refused ("barking1:" cards say the card is too old).

### Hybrid (X25519 + ML-KEM-768)

- **QUIC transport.** Every QUIC connection of Barking (client to relay, relay to relay) negotiates the TLS group `X25519MLKEM768` (`0x11EC`) and only that group. A client or relay offering X25519 alone is refused.
- **First message.** The first message of a session (`Wire::Initial`) is sealed with a hybrid key: an observer who breaks X25519 later still cannot find who sent it. The session itself opens with PQXDH (X25519 + ML-KEM-768), then a Double Ratchet.
- **Wake-up tokens.** The APNs token sent to the push relay is sealed with a hybrid key (v3 key files, new for this version). Only the relay can open it.
- **Root seed.** The root seed stored on the device is sealed with a hybrid scheme whose ML-KEM part is derived from a fresh key, never from a secret whose X25519 public key is published.
- **Rotation.** Each device renews its signed prekey and its ML-KEM key once a week, from the app in the foreground only, and keeps the retired ones for 30 days (5 at most) before destroying them. Contacts are told by a `BundleUpdate`, sent to each recipient after an independent random delay of up to 72 hours. A card older than 37 days is no longer used to write to someone: the app says the card is too old. An established session does not depend on these keys.
- **Cards.** An invitation or rescue copy goes in a first packet that carries only the card's hash; the card follows in a second packet of the same session, so the shape reveals nothing.

### Not hybrid

- **Signatures** (Ed25519): identity, cards, bundles, relay certificates. They are not exposed to "harvest now"; moving to ML-DSA is separate work.
- **Klipy** (GIF provider) connections, and **APNs**: Barking offers the hybrid group to Apple in best effort and cannot control what Apple accepts.
- **The database key envelope**: the Secure Enclave only does P-256. A copied disk image plus a quantum computer later gives the database key.
- **Rescue keys** are derived from the root seed and stay fixed: they do not rotate.
- **No post-quantum ratchet.** The Double Ratchet gives forward secrecy and post-compromise security against a classical adversary only.
- Symmetric primitives (ChaCha20-Poly1305, SQLCipher, HKDF-SHA256, BLAKE3) are unchanged.

### Known limits

- A relay can recognize `BundleUpdate` packets (they travel in the large tier) and delay some of them. Syncing between the recipient's devices and re-signed cards make up for it.
- Rotation only runs when the app is in the foreground; a device not opened for more than 37 days offers a card others will refuse.

### Planned

TODO(tasks 14-25): describe part B once implemented: `Wake` reserved to node connections, the blinded introduction mailbox, device identity by full `DeviceId`, and the "proof" class of the transparency log.
