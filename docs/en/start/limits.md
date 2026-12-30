---
title: Limits
description: Barking is a prototype. What it protects today, what relays and Apple can still see, and what is missing.
---

Barking is a prototype. Before you use it, know what it protects and what it does not.

> [!WARNING]
> Barking has not been externally audited. Relays can see the IP addresses of the clients that connect to them. Do not rely on it for sensitive communications.

## What is protected

- **The content of your messages.** Only the devices of the two correspondents can decrypt it. Sessions start with PQXDH (X25519 and ML-KEM-768), then run a Double Ratchet. Connections to relays use the hybrid TLS group `X25519MLKEM768`, and first messages and wake-up tokens are sealed with X25519 and ML-KEM-768 too. Signatures and the ratchet itself are not post-quantum.
- **Your identity, towards relays.** A packet carries no sender identity, and a conversation's mailbox changes every day and can only be computed by the two correspondents: a relay learns neither your name nor your fingerprint from it.
- **Your data at rest.** Each device stores its data in an encrypted SQLCipher database. The command-line client derives its key from your passphrase (Argon2id); the iPhone app keeps its key in the keychain, wrapped by the Secure Enclave when the phone has one.

## What a relay sees

A relay stores and serves packets. It cannot read them, but it sees:

- **your IP address**, for as long as you are connected to it;
- **the cleartext header of each packet**: its kind (message or acknowledgement), its size (one of three: 245 bytes, 1 KiB or 16 KiB), a hop count, a packet identifier, the mailbox and the expiry;
- **the mailboxes you ask it for**, and when you ask;
- **the IP address that deposits a packet into a mailbox, and the IP address that fetches it**: a relay responsible for a conversation's mailbox can link the two addresses, and so tell that they are in contact;
- **the link between a message and its acknowledgement**: the acknowledgement reuses the message's mailbox and reveals the secret behind its identifier;
- **a first message**: it goes to an introduction mailbox derived from the recipient's public keys. Anyone who holds the recipient's contact card can tell that a first message is waiting for that person.

From the IP address and the mailboxes fetched together, a relay can also guess that some mailboxes belong to the same person. A client keeps asking for each daily mailbox for 10 days (8 days back, the current day and the next), so these links can be made over that whole window, not over a single day.

The relay software (`barking-node`) never writes an IP address to its logs. Someone else's relay may run modified software: you cannot check what it keeps.

## What Apple sees with notifications

To wake an iPhone when a message arrives, the app leaves a sealed wake-up token on the relay that holds its mailbox. The relay cannot open it: only the push relay (`barking-push`) can. When a packet arrives, the push relay asks Apple's push service (APNs) to wake the phone.

- **Apple** sees that your device is being woken, when, and whether it is for a message or a receipt. The notification carries no content: the phone fetches and decrypts the message itself.
- **The push relay** sees your device's push token, when it is woken, and whether it is for a message or a receipt. It stores nothing.

The app works without notifications: it then fetches messages while it is open, and when iOS grants it a background refresh.

## What GitHub sees, when no relay answers

When no relay answers, a client can download a signed list of relays from www.nakocorp.com. GitHub, which hosts the site, then sees your IP address and can tell that you use Barking. You can turn this off. This version does not do it yet: it trusts no signer. See [Security](../security/index.md#the-signed-relay-list).

## What Klipy sees, if you turn media on

- **GIFs, stickers, clips and memes** (iPhone) come from Klipy and are off by default. Once you turn them on, Klipy sees your IP address, your searches, and which items you send and show. See [Security](../security/index.md#gifs-stickers-clips-and-memes-iphone-off-by-default).

## What the anti-abuse measures cost

Reports, exclusions, the identity stamp and admission to the relays let NakoCorp act against abuse without reading your conversations. They cost eight things:

- **Deniability.** Each message carries its sender's signed commitment (the frank). Whoever receives a message holds a proof, transferable to anyone, that you wrote it.
- **A central power.** NakoCorp can cut an identity off from every user of the official app. The bulletin is public, so is its history, and an exclusion can be contested.
- **An online key.** The bulletin is signed in NakoCorp's site pipeline. Someone who compromises that repository or its CI can exclude anyone until the key is retired; an offline reserve key and the public history limit the damage.
- **Published identifiers.** The bulletin publishes one hash per excluded identity: whoever knows a fingerprint can tell whether it is excluded.
- **An entry cost.** About a minute of computation on the phone before the first contact request leaves.
- **A central online service.** From protocol 9, the app asks NakoCorp's admission gate for tokens every day. The gate sees which identities are active each day, from which device, the name of that device and, in steps of 128 packets, how much they send. It sees no address and no contact. A batch costs the phone about 1 to 2 seconds and 67 KB of data, measured on an iPhone 13 Pro. See [Admission](../server/admission.md).
- **A point of failure.** If the gate is down for more than a day, sending stops until NakoCorp signs the bulletin's open switch, or for at most 14 days without it.
- **Size.** Each message is 80 bytes larger (the frank), and each packet a relay stores 354 bytes larger (the admission proof).

A modified client can ignore the bulletin. Relays on protocol 9 enforce the exclusion too, while the bulletin is closed: tokens obtained before an exclusion still work for a day or two, and relays may copy the messages they carried for up to 8 days.

## What is missing

- **An external security audit.**
- **Protection of client IP addresses** (Tor or a mixnet): on the roadmap, not in the code.
- **Group conversations.**
- **An Android app, and an iPhone app on the App Store.**
- **Automatic synchronization in the command-line client.** You run `barking sync` yourself.
- **Proof that an App Store build comes from the public code.** Apple re-encrypts and re-signs every app, so its checksum cannot be compared with a build from source. See [Verify a release](../security/verify.md#android-and-ios).

## Next

- [Security](../security/index.md): the full threat model, part by part.
- [Report a vulnerability](../security/report.md).
