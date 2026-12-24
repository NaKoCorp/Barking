---
title: Concepts
description: The ideas behind every Barking command and screen, from identity and contact card to mailbox, packet, relay, sync and devices.
---

Barking uses a handful of ideas everywhere: in the command-line client, in the iPhone app and on relays. This page defines each of them once.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](limits.md).

<!-- figure: concepts-map -->

In short: you hold an **identity**, and you share it as a **contact card**. A first message reaches a new contact as an **invitation**. After that, each message is sealed into a **packet** addressed to a **mailbox** that only the two of you can compute. Packets wait on **relay nodes** until a **sync** fetches them, and **delivery receipts** tell the sender they arrived.

## Identity

Your identity is an Ed25519 root key. It is derived from a **recovery phrase** of 24 English words (BIP39), shown once when you create the identity. Whoever holds the phrase holds the identity: keep it offline.

The **fingerprint** is a short, printable digest of the public root key: base32 in lowercase, in groups of four characters separated by dashes. It identifies you to your contacts. `barking whoami` prints it.

Each device has its own keys (an Ed25519 signing key and an X25519 key agreement key), and the root key signs a certificate for each one. Messages are encrypted from device to device.

> [!IMPORTANT]
> With the command-line client, recovering an identity from its phrase does not restore its contacts or its message history: you add your contacts again. The iPhone app can also keep an encrypted copy of your contact list on relays; see [Recover on a new iPhone](../app/recover.md).

## Contact card

The contact card is what you give someone so they can write to you. It is signed by your root key and holds your public keys, the list of your devices, the keys needed to open a first session with each device, and up to three relay hints. As text, it starts with `barking3:`. `barking card` prints yours.

The keys for a first session rotate every week, so a card is valid for about a month: past 37 days, it is no longer used to write to you, and the app says the card is too old. Contacts you already have learn your new keys on their own.

A card carries no private key. Sharing it lets someone write to you; it does not let them read your messages.

A card also carries an introduction secret, the same for all your devices. Without it, nobody finds where to leave you a first message. Renewing your card draws a new one: every card given out before stops working, including a printed code or a published link, and a request sent with an old card is lost. Contacts you already have and have not blocked receive the new card on their own.

A card carries an **identity stamp** too: proof that about a minute of computation (Argon2id with 8 MiB of memory) went into this identity. Your device computes it once, in the background, right after you create or recover the identity; until it is done, the app shows "Preparing your identity…" and invitations wait. A card or a contact request without a valid stamp is refused. The stamp makes mass-produced identities cost something; it does not make one rare.

## Invitation and contact requests

Adding someone from their card sends them an **invitation**: the first packets of a session, three per device (one that announces the card, the card, and padding). On their side, it shows up as a **contact request** until they decide.

- **Accept** adds you as a contact, shows the messages held with the request and answers you.
- **Refuse** closes the request. Nothing is sent back to you.
- **Block** closes the request and refuses what comes from that sender until you unblock them. Your other devices apply the block too.

An invitation can be sent again, at most once a day.

## Safety code

The safety code is computed from both fingerprints: 12 groups of 5 digits, identical on both sides. Compare it with your contact in person or over a channel you trust. If the codes match, no one sits between you. You can then mark the contact as verified (`barking safety <contact> --verified` in the command line).

## Mailbox

A mailbox is a 16-byte identifier under which packets wait on relays. It is not tied to a name or an account.

- The mailbox of a conversation changes every day. Only the two correspondents can compute it, from a secret of their session.
- A first message goes to an **introduction mailbox**, derived from the recipient's public keys and the day. Anyone who holds the recipient's card can compute it, so a relay that also holds that card can tell that a first message is waiting for that person.

## Packet

A packet is the unit that travels: one encrypted message or one acknowledgement, stored on disk as a `.pkt` file. It has a 40-byte header in the clear and comes in three fixed sizes: 245 bytes, 1 KiB or 16 KiB. The content is padded to the size, so a relay learns which of the three sizes was used, not the length of the text.

The cleartext header holds what a relay needs to store and route the packet: its kind (message or acknowledgement), a hop count, its size tier, a packet identifier, the expiry and the mailbox. A packet expires 7 days after it is sealed. The encrypted content carries no sender identity: the recipient learns who wrote from the session that decrypts it.

## Relay node

A relay node (`barking-node`) stores packets for their mailboxes until their recipient fetches them or they expire. Clients reach it over QUIC, and check its identity against the node identifier they expect: no certificate authority is involved.

Relays form a distributed hash table (S/Kademlia). For each mailbox, a few nodes are responsible, and they copy packets to one another. A relay never holds the keys that would open a packet.

## Sync

`barking sync` (or the app, on its own schedule) does three things in one pass: it deposits the packets waiting to be sent on the responsible relays, it fetches the packets waiting in your mailboxes, and it processes them, which includes sending delivery receipts. Fetches resume where they stopped, and sync progress is saved, so a poor connection does not start over.

Packets can also move by hand: `barking send --out <dir>` writes `.pkt` files, and `barking receive` reads them.

## Delivery receipts

When a device receives a message, it sends back an acknowledgement packet. The packet identifier of a message is derived from a secret that exists only inside the encrypted content. Publishing that secret proves receipt without revealing who acknowledged. A message is then shown as delivered.

A message stays in the outgoing queue until its receipt comes back or it expires, about 7 days after it was sealed. `barking outbox` rewrites the packets still waiting for a receipt as files, to send them again by hand.

## Linked devices

One identity can have up to eight devices. A new device joins through an exchange of files between it and a device that already holds the identity (offer, request, acceptance, finish), and can receive the encrypted history at the same time. Devices then keep each other up to date: messages sent, contacts added or removed, the list of devices. Removing a device from the signed list revokes it.

## Reports

You can report a contact or a contact request to NakoCorp, the publisher of the app. The app builds a **report file** and opens an e-mail to NakoCorp with it attached; nothing leaves before you send the e-mail. The file holds the contact's card, your fingerprint and the received messages you choose (none by default), in clear, and it is sealed so that only NakoCorp's moderation key opens it. Attachments are described, never attached.

Each message you receive carries a **frank**: a commitment signed by the sender's device, which lets NakoCorp check that the reported message is the one that contact sent. The price is deniability: anyone who receives a message holds a proof, transferable to anyone, that its sender wrote it. See [Limits](limits.md#what-the-anti-abuse-measures-cost).

## Moderation bulletin

NakoCorp publishes, on nakocorp.com, a **moderation bulletin**: a list signed with Ed25519 of the identities it excludes, one hash per identity. Relays serve it to the clients, which check its signature against keys built into the app and apply it: messages and requests from an excluded identity are dropped, and you can no longer write to it. A contact who was excluded shows a banner that says so and since when. An excluded identity can still read what it receives, but can no longer send, and can contest the exclusion by e-mail with a signed appeal. A stale bulletin keeps applying; the Network tab shows its age.

## Transparency log

Each device keeps a local log of what it did and of what intermediaries could see of it: which packets left, where they were deposited, and what a relay could read in their header. `barking log` shows it; the app has a Transparency screen. The log never leaves the device.

## Next

- [Install](install.md) to get the binaries.
- [Limits](limits.md) for what relays and Apple can see.
- [Your first conversation](../cli/first-conversation.md) to try all of this from the terminal.
