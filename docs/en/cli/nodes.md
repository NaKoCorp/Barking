---
title: Relay nodes
description: How the command-line client finds relay nodes, and how to add, list and remove them by hand, including a relay on your own machine for tests.
---

`barking sync` needs to know at least one relay node to reach the network. From there, it finds the others through the distributed hash table. This page explains where the client learns about relays and how to give it one by hand.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Every relay you connect to sees your IP address, the mailboxes you ask for and when. A relay responsible for a conversation's mailbox can link the address that deposits a packet to the address that fetches it. The `barking-node` software writes no IP address to its logs, but you cannot check what someone else's relay runs. See [Limits](../start/limits.md).

## How the client finds relays

At the start of a sync, when fewer than 3 known relays answer, the client looks for more, in this order, and stops as soon as 3 answer:

1. **The saved view.** The relays it met in earlier syncs.
2. **Your contacts' cards.** A card can carry up to three relays of its owner.
3. **The nodes you added by hand** with `barking node add`.
4. **The list built into the binary.** The public relays run by the maintainer.

Once one relay answers, lookups in the hash table bring the records of others. The client checks every record (signature, identity puzzle, a routable address) before it dials anything.

So even a fresh identity with no contacts finds relays. If none of them answers, `barking sync` stops with `no known node: add a contact or a node`. Adding a contact whose card carries relays, or adding a node by hand, solves it.

Before it stops there, `barking sync` also tries the relays of the [signed relay list](../security/index.md#the-signed-relay-list), once the version trusts a signer (this one does not yet).

Your own card carries up to three relays too, drawn at random among those that work well for you, and never among the relays responsible for your own mailboxes.

## Add a node

The operator of a relay publishes its address (IP and UDP port) and its identifier, 52 characters of base32. `barking-node init` prints the identifier and the local listen address; the operator publishes the server's public IP with that port.

```sh
barking node add 203.0.113.7:4433 DY7GVYJ2XIDHMQSIQW7C6655ISSLI4JTIGSXMOBJCLYLU4INNPOA
```

```text
Node DY7GVYJ2 added
```

Before adding it, the client connects to the address and checks that the node proves this identifier: the connection is pinned to the key behind the identifier, with no certificate authority involved. Nothing is added when:

| Message | Why |
|---|---|
| `Invalid address (expected: IP:port, for example 203.0.113.7:4433)` | Host names are not accepted: give an IP address. |
| `Invalid node identifier (52-character base32 expected)` | The identifier is mistyped. |
| `Node identifier rejected: it does not solve the identity puzzle (20 bits)` | Every node identifier must solve a small puzzle; this one does not. |
| `Node <id> could not prove its identity at this address (<reason>): nothing was added` | No answer, or another node answers at that address. |
| `Node <id> does not take part in the network table (no public address): nothing was added` | The relay runs without `[dht] public_addr` in its configuration. |
| `The node's record is invalid (<reason>): nothing was added` | For instance `non-routable address`: see below. |
| `This node is already added` | Same identifier and address. |
| `This node is blocked: nothing was added` | The client blocked this node. |

## List the known nodes

```sh
barking node list
```

```text
DY7GVYJ2  confirmed  score 0.50  manual 127.0.0.1:47433
```

(This output comes from the local test relay described [below](#testing-with-a-local-relay).) One line per relay the client knows: the first 8 characters of its identifier, `confirmed` (it answered) or `candidate` (heard of, not yet confirmed), its reliability score, `avoided` when the client stopped using it for a while, and the address only for nodes you added by hand. With no relay known, the command prints `No known node`.

The score goes up with each successful request and down after failures. A relay that loses packets or keeps failing is avoided, and the client tries others.

## Remove a node

```sh
barking node remove DY7GVYJ2XIDHMQSIQW7C6655ISSLI4JTIGSXMOBJCLYLU4INNPOA
```

Give the full identifier. `node remove` only removes what you added by hand:

- `Node <id> removed`: the client forgets it.
- `Node <id> is no longer added by hand (it stays known from the network)`: the client met it through the hash table too, and keeps it as any other relay.
- `This node was not added by hand`, or `Unknown node`: nothing to remove.

## Run your own relay

A relay is the `barking-node` program. To run one for yourself and your contacts:

- [A relay with Docker](../server/docker.md);
- [A relay with systemd](../server/systemd.md).

`barking-node init` prints the identifier and the local listen address; the operator publishes the server's public IP with that port. For the client to accept it, the relay needs a public, routable address, set in `[dht] public_addr`: see [Configuration](../server/configuration.md).

## Testing with a local relay

A release build of `barking` refuses relays on private, loopback or otherwise non-routable addresses (`127.0.0.1`, `10.x`, `192.168.x`): `node add` stops with `The node's record is invalid (non-routable address): nothing was added`. There is no option to change that in a release build.

To test on one machine, as for the outputs in [Your first conversation](first-conversation.md#the-same-exchange-through-a-relay):

1. **Build the client in debug mode.** Only a debug build reads the test switch:

   ```sh
   cargo build -p barking-cli
   ```

2. **Configure the relay for a private address.** In its configuration file, listen on the loopback address and allow private addresses in the hash table:

   ```toml
   listen = ["127.0.0.1:47433"]
   data_dir = "/tmp/barking-node-test"

   [dht]
   public_addr = ["127.0.0.1:47433"]
   allow_private_addrs = true
   ```

   Then `barking-node init --config <file>` and `barking-node run --config <file>`.

3. **Run the client with the test switch.**

   ```sh
   export BARKING_TEST_ALLOW_PRIVATE=1
   target/debug/barking node add 127.0.0.1:47433 <identifier>
   ```

Never use these settings for a real relay: a relay on a private address cannot be reached by your contacts.

## Next

- [Messages](messages.md#sync-with-relays), for what `barking sync` does.
- [Network census](census.md), to list the relays that answer.
- [Reference](reference.md#barking-node-add) for every option.
