---
title: Network
description: Join the Barking hash table with a public address, how packets are copied between nodes, the network map and the ports to open.
---

A node with a public address joins the hash table that relays form together. Clients use the table to find the nodes responsible for a mailbox, and those nodes copy packets to one another. This page explains how to join, what the node does once it is in, and what to open in the firewall.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. A relay sees the IP addresses of the clients that connect to it, and a relay responsible for a conversation's mailbox can link the address that deposits a packet to the address that fetches it. A client keeps asking for each daily mailbox for 10 days (8 days back, the current day and the next), so a relay can make these links over that whole window. `barking-node` writes no IP address to its logs, but nobody can check what someone else's relay runs. See [Security](../security/index.md).

## Join the hash table

1. **Set the public address.** In the configuration, give the address at which the internet reaches the node, with the listen port:

   ```toml
   [dht]
   public_addr = ["203.0.113.7:4433"]
   ```

   One IPv4 address, one IPv6 address, or one of each. It must be an IP address (it goes into a signed record) and a routable one. Each family needs a listen address that serves it: `[::]` serves both on Linux. See [Configuration](configuration.md#dht).

2. **Give it a way in.** At startup, the node contacts the peers it saved. When fewer than 3 answer, it tries the list built into the binary (the public relays run by the maintainer), then the `bootstrap` entries of the configuration. A node on the public network needs nothing more. To join through other nodes as well, list them:

   ```toml
   [dht]
   public_addr = ["203.0.113.7:4433"]
   bootstrap = ["<identifier>@198.51.100.4:4433"]
   ```

   Ask the operator of a running node for its identifier and address.

3. **Restart the node and read the log.** It reports how many peers it reached, then the size of its table after looking itself up:

   ```text
    INFO barking_node::dht::maintain: table: <n> peers reached at startup
    INFO barking_node::dht::maintain: table: <n> peers after the self lookup
   ```

   Without `public_addr`, the log says `[dht] without public_addr: table disabled, plain relay` instead.

4. **Publish the node.** Give your contacts, or the people who will use the relay, its identifier and its public address. `barking-node init` printed the identifier; `barking-node status` prints it again. In the command-line client, they add it with `barking node add <ip:port> <identifier>`: see [Relay nodes](../cli/nodes.md#add-a-node).

## What the node does in the table

- **Its record.** The node publishes a record signed with its key, carrying its public addresses, and republishes it every 24 hours. Clients and other nodes check the signature and the identity puzzle before they dial the address.
- **Maintenance.** Every 10 minutes it pings the peers it has not heard from and saves its table to `node.db`; every hour it refreshes the parts of the table nobody looked up. A peer that fails 3 times in a row leaves the table. The table also limits how many nodes it keeps from the same address block.
- **`status` and `peers`** show the table without addresses: see [Operate](operate.md).

## How packets are copied

<!-- figure: dht-replication -->

For each mailbox, the 5 nodes whose identifiers are closest to the mailbox key are responsible for it. A client deposits each packet on 3 of them; the responsible nodes then copy to one another what the others are missing.

- **Cadence.** A full copy pass every hour. When a node enters among the 5 closest of a mailbox, that mailbox is copied first, a minute later at the earliest.
- **Budget.** `replication_bytes_per_hour` caps what the node sends, 512 MiB per hour by default; at most a fifth of it goes to the same node. When the cap is reached, the pass stops and resumes at the next one.
- **Same rules as a deposit.** A copy goes through the same checks as a client's packet (form, expiry, quotas, proof of work at the base difficulty). A refused copy is skipped, never retried in a loop.

`barking-node status` shows how many held mailboxes the node is responsible for, and how many bytes it sent in the last hour. The periodic log line counts the passes.

## The network map

Once `[dht] public_addr` is set, the relay shows up on the [network map](https://www.nakocorp.com/en/network/) within the hour. The map counts nodes by country and by network operator, never by address. It comes from [`barking census`](../cli/census.md), which walks the table from a few seed nodes and keeps the nodes that answered.

The node's origin (autonomous system and country) also appears in its `Info` report when `[info] origin_lookup` is on. That lookup sends the node's own address to the system resolver and to Team Cymru: see [Configuration](configuration.md#origin_lookup).

## The signed relay list

A node also passes on the signed list of relays that clients fall back on when none of the relays they know answers. It downloads the list over HTTPS every hour, checks its signature and serves it, unchanged. A client checks the list again: a node cannot alter it. The node itself does not use the list to join the network. Being a node does not put you on the list: its signer chooses the relays.

This version trusts no signer yet, so nothing is downloaded or served for now. To change the addresses or turn it off, see [Configuration](configuration.md#relay_lists).

## Ports and firewall

| Direction | Protocol and port | What for |
|---|---|---|
| Inbound | UDP 4433 (your `listen` port) | Clients and other nodes, over QUIC. |
| Inbound | UDP 4434 | The push relay, if you run one (Compose's port). |
| Outbound | UDP, to other nodes' ports | Lookups, maintenance and copies between nodes. |
| Outbound | UDP, to push relays' ports | Wake-ups, and the checks of `probe_relays`. |
| Outbound | DNS, through the system resolver | Push relay names, and the origin lookup. |
| Outbound | TCP 443, HTTPS | The [moderation bulletin](configuration.md#moderation), and the signed relay lists once the version trusts a signer. |
| Outbound (push relay) | TCP 443, HTTPS | Apple's push service. |

- **Home connection.** Forward the UDP port on the router to the machine, and give that machine a fixed local address.
- **IPv6.** There is no port forwarding, but the host's or the provider's firewall usually blocks inbound traffic: open the port for IPv6 too, for example with `ufw allow 4433/udp`, and in the provider's panel.
- **Docker Desktop on a Mac** hides the peers' addresses from the node. See [Docker Compose](compose.md#hosting-on-a-mac).
- **No capability is needed.** Both ports are above 1024.

## Test on a private network

A node on a private or loopback address works only with `[dht] allow_private_addrs = true`, and release builds of the clients refuse it. That setting is for tests on one machine or a closed network: see [Testing with a local relay](../cli/nodes.md#testing-with-a-local-relay).

## Next

- [Operate](operate.md), to watch the node once it runs.
- [Push relay](push.md), for iPhone wake-ups.
