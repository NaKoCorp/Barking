---
title: Start
description: What Barking is, what it is not yet, and where to begin depending on what you want to do.
---

Barking is an open-source messenger with end-to-end encryption that does not depend on a central server. Messages travel as sealed packets: through relay nodes that anyone can run, or by hand, as files on a USB key or in an email.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. Do not rely on it for sensitive communications.

## What Barking is

- **One-to-one encrypted conversations.** Each session starts with a post-quantum key agreement (PQXDH, X25519 and ML-KEM-768), then runs a Double Ratchet. Text messages are limited to 4,000 bytes of UTF-8.
- **An identity you hold.** It is a key pair derived from a 24-word recovery phrase. No phone number, no email address, no account on a server.
- **Relays that cannot read what they carry.** A relay node (`barking-node`) keeps encrypted packets until their recipient fetches them or they expire. Relays find each other through a distributed hash table and copy packets to one another.
- **Several devices per identity.** Up to eight devices share one identity, and keep contacts and messages in step.
- **Two ways to move packets.** `barking sync` sends and receives through relays. Without a network, `.pkt` files can be carried any way you like.

## What it is not, yet

- **Not audited.** No external security audit has taken place. The code is public and reviewable.
- **Not anonymous towards relays.** A relay sees the IP address you connect from and the mailboxes you ask it for. Hiding client addresses (Tor or a mixnet) is on the roadmap, not in the code. See [Limits](limits.md).
- **No group conversations and no attachments.** Barking handles conversations between two people.
- **No Android app.** The iPhone app has not shipped on the App Store yet: you can build it from source. See [Install](install.md#iphone-app).

## What it is made of

| Part | What it does |
|---|---|
| `barking` | The command-line client: identity, contacts, messages, devices, relays. |
| `barking-node` | The relay node: stores sealed packets and answers clients over QUIC. |
| `barking-push` | A stateless relay that turns sealed wake-up tokens into Apple push notifications, so that an iPhone can wake up when a message arrives. |
| The iPhone app | The same core as the command-line client, with an interface for iOS. |

## Where to begin

- To understand the words used everywhere in this documentation (identity, card, mailbox, packet, relay), read [Concepts](concepts.md).
- To get the binaries, check them or build them, go to [Install](install.md).
- What Barking protects, and what it does not, is in [Limits](limits.md), then in [Security](../security/index.md).
- To exchange a first message from the terminal, follow [Your first conversation](../cli/first-conversation.md).
- To run a relay, start with [the server section](../server/index.md).
- To use the iPhone app, see [The iPhone app](../app/index.md).
