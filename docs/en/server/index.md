---
title: Server
description: What a Barking relay node does, what it keeps on disk, what it never writes, and the ways to run one.
---

A relay node is the `barking-node` program. It holds sealed packets for their mailboxes until the recipient fetches them or they expire, and it takes part in the hash table that lets clients find the nodes responsible for a mailbox. Anyone can run one. This section covers installing, configuring and operating a node, and the optional push relay (`barking-push`) that wakes iPhones.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. A relay sees the IP addresses of the clients that connect to it, and a relay responsible for a conversation's mailbox can link the address that deposits a packet to the address that fetches it. A client keeps asking for each daily mailbox for 10 days (8 days back, the current day and the next), so a relay can make these links over that whole window. Running a relay puts you in that position for the people who use it. See [Security](../security/index.md).

<!-- figure: relay-in-the-network -->

## What a node does

- **Stores packets.** A client deposits a sealed packet into a mailbox; the node checks its form, its expiry and its proof of work, and keeps it. A client that asks for that mailbox gets the packets waiting there. The node cannot open them.
- **Keeps acknowledgements.** When a recipient acknowledges a message, the acknowledgement replaces the message on the node.
- **Joins the hash table.** With a public address set in `[dht] public_addr`, the node publishes a signed record, answers lookups, and copies the packets of the mailboxes it is responsible for to the other responsible nodes (5 per mailbox). Without a public address, it stays a plain relay. See [Network](network.md).
- **Sends wake-ups.** An iPhone can leave a sealed wake-up token on the node that holds its mailbox. When a message arrives there, the node hands the token to the push relay that the app named. The node cannot open the token. See [Push relay](push.md).
- **Checks admission.** From protocol 9, a deposited message carries a token from NakoCorp's admission gate, which the node checks against the bulletin's day keys; the node also relays sealed token requests to the gate. See [Admission](admission.md).
- **Answers `Info`.** A public self-report (version, how full the node is in coarse tiers, its origin) that the app shows in its node list. See [Configuration](configuration.md#info).

Clients reach the node over QUIC, on UDP port 4433 by default, and check its identity against its node identifier: no certificate authority is involved.

## What a node keeps

Everything lives in the data directory, `/var/lib/barking-node` by default:

| File | What it holds |
|---|---|
| `node.key` | The node's Ed25519 secret key, mode `0600`. The node identifier is derived from it. Losing it means a new identity. |
| `node.db` | A SQLite database, mode `0600`: packets and acknowledgements, the signed records of other nodes (their public addresses), wake subscriptions (sealed tokens and the relay to call), and the encrypted backup slots that the iPhone app can keep on relays. It also records times: when each packet arrived (`received_at`), when each subscription last sent a wake-up (`last_wake`), and when each peer was first and last seen. |

Retention:

- A packet expires 7 days after it is sealed. A node refuses a packet whose expiry lies more than 7 days and 1 hour ahead, and purges expired packets on its own.
- An acknowledgement is kept until the later of its own expiry and the expiry of the message it replaced, so the message cannot come back.
- A backup slot is kept 90 days after its last write.
- Storage is capped by `storage_max_bytes` (1 GiB by default).

## What a node never writes

- **No IP address in its logs.** The logs hold aggregated counters only, once a minute by default. See [Operate](operate.md#logs).
- **No client address in its database.** The only addresses in `node.db` are those other nodes publish in their own records.
- **No readable content.** Packets, wake tokens and backup slots are sealed by the clients.

A node does keep per-address connection counters in memory, to enforce its limits, and the operating system and any firewall in front of it see the traffic. Someone else's relay may run modified software: what it keeps is out of your control.

## Ways to run a node

<!-- figure: deploy-topologies -->

| Page | When to use it |
|---|---|
| [Docker](docker.md) | A Linux server with Docker: the published image, one container. |
| [Docker Compose](compose.md) | A node, or a node and the push relay, set up by a script; includes hosting on a Mac. |
| [systemd](systemd.md) | The static binary as a hardened system service, without Docker. |

Then:

- [Configuration](configuration.md): every key of `barking-node.toml`, with its default and a value for small devices.
- [Network](network.md): join the hash table, appear on the network map, open the firewall.
- [Operate](operate.md): status, peers, logs, upgrades, backups, resources.
- [Push relay](push.md): `barking-push` and Apple's push service.
- [Admission](admission.md): admission tokens, open mode, and what the gate sees.
- [NakoCorp fleet](fleet.md): how NakoCorp runs its own nodes, relays and gates with `scripts/fleet.sh`.
- [Hosted machine](machine.md): a server nobody can log into, what its reports hold, and what stays possible.
- [Troubleshooting](troubleshooting.md): error messages and what they mean.
- [Reference](reference.md): every command and option of `barking-node` and `barking-push`.
