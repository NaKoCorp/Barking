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
- **Rotation.** Each device renews its signed prekey and its ML-KEM key once a week, from the app in the foreground only (or at each `barking sync` for the command-line client), and keeps the retired ones for 30 days (5 at most) before destroying them. Contacts are told by a `BundleUpdate`, sent to each recipient after an independent random delay of up to 72 hours. A card older than 37 days is no longer used to write to someone: the app says the card is too old. An established session does not depend on these keys.
- **Cards.** An invitation or rescue copy is three tier-L packets: a small first packet that carries only the card's hash, the card, then padding, so the shape reveals nothing.

### Not hybrid

- **Signatures** (Ed25519): identity, cards, bundles, relay certificates. They are not exposed to "harvest now"; moving to ML-DSA is separate work.
- **Klipy** (GIF provider) connections, and **APNs**: Barking offers the hybrid group to Apple in best effort and cannot control what Apple accepts.
- **The database key envelope**: the Secure Enclave only does P-256. A copied disk image plus a quantum computer later gives the database key.
- **Rescue keys** are derived from the root seed and stay fixed: they do not rotate.
- **No post-quantum ratchet.** The Double Ratchet gives forward secrecy and post-compromise security against a classical adversary only.
- Symmetric primitives (ChaCha20-Poly1305, SQLCipher, HKDF-SHA256, BLAKE3) are unchanged.

### Known limits

- A relay can recognize `BundleUpdate` packets (they travel in the large tier) and delay some of them. Syncing between the recipient's devices and re-signed cards make up for it.
- Rotation only runs when the app is in the foreground (or the command-line client syncs); a device not opened for more than 37 days offers a card others will refuse.

## Network and app hardening

The fixes from a security scan of the earlier code, shipped with this version.

### Push relay

- **`Wake` from nodes only.** The relay accepts a `Wake` request only on a connection that presents a valid node client certificate (node identifier with its 20-bit puzzle). Anything else is refused.
- **Hierarchical budgets.** Intake is counted per address group (IPv4 address and /24; IPv6 /64, /56 and /48) and per node identifier, the strictest applying, under a global budget taken before any token is opened. A quarter of the global budget (1,000 of 4,000 items/s) is kept for light groups (a /48 or /24 below 100 items/s over 10 s). A relay that loses an item answers `NodeFull`, never `Ok`, and the node sends the batch to another replica. Known limit: someone holding about ten /48s can rotate between them to stay "light".
- **APNs health per environment.** The relay lists the APNs environments it serves; a token for another one is counted invalid before anything goes to Apple. Health is tracked and probed per environment, and the relay reports itself unavailable only when all of them are at fault.
- **Bounded transport and connections.** No QUIC datagrams, bounded flow-control windows (relay and nodes), connections closed after 10 minutes. Connections are capped per address group (16 per /64 or IPv4 address, 64 per /56 or /24, 256 per /48) and per node, with 20% of the slots kept for node connections. Handshakes still in progress have their own lower caps (4, 16 and 32 per group, and a tenth of all slots).
- **Collapse label.** The `apns-collapse-id` sent to Apple no longer names a mailbox: each device derives it from a local key, per reason (messages, receipts) and per day, so Apple sees at most two labels per device and day. Trade-off: a newer notification replaces the banner of an earlier one under the same label, across conversations, so fewer banners show (no message is lost).

### Nodes

- **IPv4 hidden in IPv6.** A node record whose address embeds an IPv4 address (mapped, compatible, NAT64, 6to4, Teredo) is refused whatever the policy, and the routability checks refuse a few more reserved ranges.
- **Fetch grading.** A fetch page with an item that is not a packet of the requested mailboxes, or a repeated id, is not taken and the node is graded `Paced`; reaching the item cap through the node's continuations is also `Paced`, never a client limit. An expired packet is skipped without stopping the fetch; pages mostly of them count against the node when the fetch stops at a cap.
- **Blinded introduction mailbox.** The introduction mailbox is derived from the device key blinded for the day (Tor v3 style). The proof of ownership a node may ask for carries only the blinded key and a signature: the node sees neither the long-term keys nor the mailbox of another day. Residual: a node can still link what one client fetches over one connection or from one IP address; transport-level linking is out of scope.

### Clients

- **Device identity.** A device is identified by its full `DeviceId` (signing and X25519 keys), never by its X25519 key alone: a card that lists someone else's X25519 key no longer blocks or impersonates their device.
- **Transparency log.** Proofs (key changes, linked and removed devices, admin transfers) form a class purged only by age, never by row count, so a contact cannot flood them out. Events a contact can trigger are throttled to one row per contact, type and hour. Every entry is dated by the local clock, never by a date from a card.
- **Blocked contacts get nothing.** No receipt, no card update, no key bundle update goes to a blocked contact; at unblock, the current card and bundle are sent.
- **Contact requests.** A full request list (50) gives the place of the oldest never-opened request to a new sender; if all were opened, the new one is ignored. Both are counted and shown. Invitations waiting for their card are capped (16): the oldest leaves for a new one, and one sender holds one place at most. An invitation or rescue copy for an existing request, sealed by a device its stored card does not list and carrying no newer card, is refused before anything is updated; held messages are kept only from devices of the contact's final card. Known limit: a rescue copy from a sender who is not a contact is dropped, uncounted, when the list is full.
- **Declared names.** A card's display name may not hold control, format or invisible characters or line breaks; names are compared after normalization (so a look-alike of a contact's name is flagged) and shown isolated between quotes.
- **iOS lock and sensitive actions.** Face ID (or the passcode) is asked before linking a device, making a device admin, and lengthening the lock delay. The lock delay is measured on the monotonic clock together with the boot session identifier, so changing the wall clock or rebooting cannot reopen the app; a significant time change locks it. Failure notices follow the lock and preview settings: while locked or with generic previews, they name no conversation.
