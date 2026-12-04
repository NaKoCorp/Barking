---
title: Command line
description: The barking command-line client, what it does, how it stores your identity and where to start.
---

`barking` is the command-line client. It holds an identity, its contacts and its conversations, and moves packets in two ways: as `.pkt` files that you carry yourself, or through relay nodes with `barking sync`. Each step (inviting, accepting, sending, syncing) is a command of its own, which makes the client handy to learn how Barking works and to script tests.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

## Before you start

- **Install the binary.** Take it from a release or build it with `cargo`: see [Install](../start/install.md). The binary is called `barking`.
- **Read the concepts.** Identity, contact card, mailbox, packet and relay are defined once in [Concepts](../start/concepts.md); these pages use the same words.

## How the client works

Each identity lives in a data directory, `~/.barking` by default. `--home <dir>` picks another one, which is how you keep two identities side by side on one machine. The directory holds an encrypted database and the salt used to derive its key from your passphrase. See [Data directory](reference.md#data-directory).

Every command that opens the database asks for the passphrase. When the `BARKING_PASSPHRASE` environment variable is set, it is used instead of the prompt.

Commands that produce packets write them as files into the directory given with `--out`, one `.pkt` file per packet. The same packets also stay in the client's send queue, so that `barking sync` can deposit them on relays. You choose the transport: carry the files, sync, or both.

A command that fails prints one line on the error output and exits with code 1. See [Exit codes](reference.md#exit-codes).

## Pages in this section

| Page | What it covers |
|---|---|
| [Your first conversation](first-conversation.md) | Two identities on one machine, from `init` to a delivered message. |
| [Identity](identity.md) | `init`, `recover`, `whoami`, `card`. |
| [Contacts](contacts.md) | Adding, inviting, requests, aliases, safety codes, removing. |
| [Messages](messages.md) | `send`, `receive`, `messages`, `outbox`, `sync`, `log`. |
| [Devices](devices.md) | Linking a second device to the same identity. |
| [Relay nodes](nodes.md) | `node add`, `node list`, `node remove`, and how the client finds relays. |
| [Packets by hand](by-hand.md) | Moving packets on a USB key or by email, without a relay. |
| [Network census](census.md) | `census`: the public list of the nodes that answer. |
| [Reference](reference.md) | Every command and option, environment variables, data directory, exit codes. |
