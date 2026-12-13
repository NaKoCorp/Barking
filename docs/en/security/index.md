---
title: Security
description: The Barking threat model, or what each party can see or do, from your device to relays, the push relay, Apple and the release pipeline.
---

This page describes who handles what in Barking, and what each party can learn or do. It is the reference behind the shorter [Limits](../start/limits.md) page.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Relays can see the IP addresses of the clients that connect to them. Do not rely on it for sensitive communications.

<!-- figure: trust-boundaries -->

Four boundaries matter: your devices, which hold the keys; the relays, which hold sealed packets; the push path through Apple, which only wakes iPhones; and the release pipeline, which builds the binaries you run.

## Cryptography

- **Session setup.** PQXDH: X25519 key agreements combined with an ML-KEM-768 encapsulation, so that recording traffic today and breaking X25519 later is not enough to read it.
- **Messages.** A Double Ratchet with encrypted headers: each message has its own key, and keys move forward as the conversation goes on.
- **First message.** The PQXDH message is itself sealed to the recipient's key with a hybrid X25519 and ML-KEM-768 seal, so relays do not see the sender's identity key, even if they break X25519 later.
- **Key rotation.** Each device renews its signed prekey and its ML-KEM key every 7 days (the app while in the foreground, the command-line client at each `barking sync`), keeps the retired ones for 30 days, then destroys them. Contacts learn the new keys on their own. A card more than 37 days old is no longer used to open a session.
- **Identity.** Ed25519 keys. The root key is derived from the 24-word recovery phrase and signs the certificate of each device and the list of devices.
- **Relay connections.** QUIC, with TLS 1.3 for the handshake and only the hybrid group `X25519MLKEM768`, with no fallback to X25519 alone. A client accepts a relay only if its key matches the node identifier it expects; no certificate authority is involved.
- **Not post-quantum.** Signatures (Ed25519), the Double Ratchet once a session runs, the Secure Enclave key that wraps the iPhone's database key (P-256), and the connections to Apple and Klipy, which Barking does not control. Rescue keys, derived from the recovery phrase, do not rotate.
- **No older versions.** This version does not talk to apps, relays or local databases of releases before these changes: an earlier database is treated as absent, and cards and invitations made before are refused.

## Your devices

Your devices are the only place where messages exist in the clear, and where the keys live.

- **Storage.** An encrypted SQLCipher database. The command-line client derives its key from your passphrase with Argon2id (64 MiB, 3 passes). The iPhone app keeps its database key in the keychain, available after the first unlock and on this device only, wrapped by a Secure Enclave key when the phone has one.
- **The root key on iPhone.** The seed of the root key is sealed, with a hybrid X25519 and ML-KEM-768 seal, to a key that needs Face ID or the passcode, so neither a stolen database nor the notification extension can open it.
- **The recovery phrase.** Whoever holds it holds your identity. Keep it offline.
- **A compromised device** (malware, an unlocked phone in someone else's hands) is out of scope: it sees what you see.

## Contacts

A contact card is signed by its owner's root key. That does not prove the card comes from the person you think. The **safety code**, 12 groups of 5 digits computed from both fingerprints, does: compare it in person or over a channel you trust. Until you do, someone who handed you a forged card could read what you send to it.

## Relays

A relay stores sealed packets and hands them over. It can neither read them nor forge their content, but it sees:

- the IP address of each client, while it is connected;
- the cleartext header of each packet: kind (message or acknowledgement), size tier, hop count, packet identifier, mailbox, expiry;
- which mailboxes a client asks for, and when;
- the IP address that deposits a packet into a mailbox and the IP address that fetches it: a relay responsible for a conversation's mailbox can link the two, and so tell that two addresses are in contact (a client keeps asking for each daily mailbox for 10 days);
- that an acknowledgement answers a given message;
- that a first message waits for a given person, if it also holds that person's contact card.

A relay can also refuse packets, drop them or go offline. Packets are copied between the nodes responsible for a mailbox, and a client keeps a reliability score for each node and tries others.

The relay software (`barking-node`) never writes an IP address to its logs. Someone else's relay may run modified software: what it keeps is out of your control.

## The push path (iPhone)

- The app seals its push token to the hybrid X25519 and ML-KEM-768 key of a push relay (`barking-push`) and leaves it on the relay that holds its mailbox. That relay cannot open the token.
- When a packet arrives, the relay forwards the sealed token to the push relay, at most once a minute per subscription. The push relay, which accepts tokens only from relays, opens it and asks Apple's push service (APNs) to wake the phone.
- The push relay sees your device's push token and when it is woken. It stores nothing and logs no address, mailbox or token.
- Apple sees that your phone is woken, and when, under at most two labels per device and day (messages and receipts), which name no mailbox. The notification carries no message content: the phone fetches and decrypts the packet itself.

## GIFs, stickers, clips and memes (iPhone, off by default)

The app can show GIFs, stickers, clips and memes from Klipy, a US company. They stay off until you accept a warning in **Settings › Media**, and work only in builds that carry a Klipy key. Once on, the phone connects to Klipy directly: Klipy receives your IP address, which reveals your approximate location, your searches, and which items you send and show, and when. By matching these requests, Klipy can work out who you exchange them with. Your messages and contacts stay encrypted and are never sent to Klipy: a message with a GIF carries only the item's Klipy identifier and size, sealed like any other message. Barking does not control what Klipy does with this data.

- **The setting is shared.** Turning it on or off applies to all your linked devices.
- **Off means no contact.** While it is off, Barking never contacts Klipy, and a GIF you receive shows as a placeholder.
- **Loading.** With **Load automatically** off (the default), each item in a conversation is requested only when you tap it.
- **Transparency** counts, day by day, how many times this phone contacted Klipy, without what was searched or shown.

## Reports, exclusions and the identity stamp

- **The frank.** When a device seals a message, it commits to its content with a fresh salt and signs the commitment with its device key; the commitment travels inside the encrypted message. The recipient checks it on receipt and keeps it. A report can then prove to NakoCorp that the contact's device sent the reported text, at the date it says. **Cost: deniability.** Anyone who receives a message holds a proof, transferable to anyone, of who wrote it. An attachment's key and plaintext hash are kept out of the report, so a report cannot confirm a guessed file.
- **The report file.** Built on the device, never written to disk, and attached to an e-mail the person sends themselves. It is encoded with postcard and sealed with the hybrid X25519 and ML-KEM-768 seal to NakoCorp's moderation key. It holds the reported contact's card (with the names of its devices), the reporter's fingerprint, and up to 100 chosen messages. NakoCorp verifies each one with `barking report open`. Mail providers see the e-mail's clear body (the contact's code, the reason, the description), not the file.
- **The moderation bulletin.** A JSON list of excluded identities, one hash per identity and a date, signed with Ed25519 and published on nakocorp.com. Relays fetch it and serve it in protocol 8; clients ask up to three relays when theirs is more than an hour old, and keep the newest valid one. The keys that sign it are built into the app; a retired key is refused for ever. **Costs:** a central power (NakoCorp can cut an identity off from the official app; the bulletin and its history are public, and an exclusion can be contested), an online key (it signs in the site's CI: compromising that repository lets someone exclude anyone until the key is retired; an offline reserve key replaces it), and published identifiers (whoever knows a fingerprint can tell whether it is excluded).
- **Enforcement.** The same check answers for blocks and exclusions: packets from an excluded identity are dropped without acknowledgement, and a device refuses to send to an excluded contact, or anything at all when its own identity is excluded. The transparency log records each bulletin applied and each packet dropped for an exclusion, without the fingerprint. A modified client can ignore the bulletin.
- **The appeal.** An excluded identity contests by e-mail with a dated statement signed by one of its devices, with its certificate, which proves it controls the identity. NakoCorp answers within 7 days.
- **The identity stamp.** Argon2id over the root public key and a nonce, with 8 MiB of memory, one pass, one lane, until enough leading bits are zero: about a minute on the oldest supported iPhone, sometimes four. It is in the card and verifies on its own. **Cost: an entry cost**, about a minute before the first contact request. It prices mass-produced identities; it does not make an identity rare.
- **The introduction secret.** A 16-byte secret in the card, shared by all your devices, enters the derivation of your introduction mailbox. Renewing your card draws a new one: whoever saw an old card can no longer find where to leave you a first message.

## The release pipeline

No maintainer key signs a release. Binaries and images are built by the release workflow on GitHub, which attests them. GitHub is therefore the root of trust of the checksums and attestations, and the reproducible build is the counter-check: anyone can rebuild a release from its tag and must get the same bytes. See [Verify a release](verify.md).

An app installed from the App Store cannot be checked against the source code: Apple encrypts and re-signs each binary.

## Not covered yet

- An external security audit.
- Hiding client IP addresses from relays (Tor or a mixnet). That is what would stop a relay from linking the address that deposits a packet to the address that fetches it.
- Automatic, authenticated updates.

To report a vulnerability, see [Report a vulnerability](report.md).
