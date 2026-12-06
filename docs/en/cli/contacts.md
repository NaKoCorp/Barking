---
title: Contacts
description: Add a contact from their card, answer contact requests, compare safety codes and manage aliases from the command line.
---

A contact is someone whose card you hold and with whom you have, or are opening, a session. This page covers adding people, answering the people who add you, and checking that a contact is who they claim to be.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

Commands that take a `<contact>` accept the contact's alias or their fingerprint, with or without dashes.

## Add a contact

```sh
barking add "<card>" --alias bob --out outgoing
```

`add` checks the card's signature, adds the contact and writes the invitation packets to `outgoing`, three `.pkt` files per device of the contact:

```text
Contact added: 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba
outgoing/50f7cb0160052f68d401dbbed5150fcd.pkt
outgoing/1c9e04b7d2a85f3361e0c4a9b7f20d58.pkt
outgoing/93b1e6f0a47c2d85e9f3061b8a5d7c24.pkt
```

The invitation carries your contact card, encrypted for each of their devices, and the display name you gave `barking card`. For each device it is three packets of the same size: one that announces the card, the card, and padding, so that their shape reveals nothing. The packets are also kept in the send queue, so `barking sync` deposits them too. Carry the files or sync, whichever reaches your contact.

- **`--alias`** gives the contact a local name. Aliases are at most 64 bytes, and two contacts cannot share one.
- **`--no-invite`** adds the contact without inviting them (then `--out` is not needed). Use it when they invited you already, or to invite later with `barking invite`.

A malformed or wrongly signed card stops the command with `Invalid contact card: <reason>`, and nothing is added. A card of an earlier release (`barking1:`) gives `Invalid contact card: malformed data: old card format`, and a display name with control, invisible or line-break characters gives `malformed data: display name`: ask for a new card. A card whose keys are more than 37 days old is added, but no invitation leaves (`Error: contact card too old`): ask your contact for a fresh card. If the output directory cannot be written, nothing is added either.

You can write to a contact right after adding them: their client holds up to 4 of your first packets with the invitation until they accept.

## Invite again

```sh
barking invite bob --out outgoing
```

An invitation can be sent again once a day at most. Before that, the command stops with `Invitation not sent: possible after <date>` (UTC). When every device of the contact has answered already, it says `Invitation: no packet to send (every device already answered)`.

## Answer contact requests

When someone adds you, their invitation shows up as a contact request, not as a contact. Nothing is sent back until you decide.

```sh
barking requests
```

```text
75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q  Alice  code 18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763  1 invitations  1 messages pending  last 2026-12-04 00:09:49
```

Each line gives the sender's fingerprint, the name they chose for themselves (`-` if none), the safety code, the number of invitations and of messages held, and when the last packet arrived. The name is only a claim: anyone can call themselves Alice. The safety code is what you compare with the real Alice.

A client keeps at most 50 pending requests; packets from a new sender beyond that are dropped. A request that gets no new packet for 30 days is removed.

Then, for each request, one of three answers. Each takes the fingerprint as shown, with or without dashes, in any case.

1. **Accept.** Adds the sender as a contact, shows the messages held with the request and writes the answer packets to `--out` (required):

   ```sh
   barking accept 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q --alias alice --out outgoing
   ```

   ```text
   Contact added: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
   [alice] Hello Bob, this is Alice.
   replayed: nothing to show
   outgoing/3ca54ea3486a746ca8cd096ff1d24119.pkt
   Receipts of the replayed messages, if any, go out with `barking outbox`
   ```

   The receipts of the held messages are not written to `--out`: they stay in the send queue, and leave with `barking sync` or `barking outbox`. A receipt for a message held a long time is not sent at all, because its timing would reveal when you accepted.

2. **Refuse.** Closes the request. Nothing is sent to the sender.

   ```sh
   barking refuse <fingerprint>
   ```

   ```text
   Request refused: rmzq-v5u6-5fw2-qlb5-wdli-gvkp-y4vz-vezy-yw2p-fkvt-33pu-u6b4-up6q (nothing is sent to them)
   ```

3. **Block.** Closes the request and silently drops what this sender sends later.

   ```sh
   barking block <fingerprint>
   ```

   ```text
   Blocked: teki-xyu2-afgz-ybgx-7qyh-m3my-qaim-7rmp-gbop-wnne-53mb-npnm-cxeq
   ```

   The command-line client has no command to unblock.

If you have linked devices, `refuse` and `block` produce packets that tell them. With `--out <dir>` they are written there; without it, the command says how many wait in the send queue, for `barking sync` or `barking outbox --out <dir>`.

## List your contacts

```sh
barking contacts
```

```text
bob  2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba  unverified  accepted
```

The columns are the alias (`-` if none), the fingerprint, `verified` or `unverified`, and the state of the invitation you sent:

| State | Meaning |
|---|---|
| `-` | You sent no invitation (you accepted theirs, or added them with `--no-invite`). |
| `invited` | Sent, no answer yet. |
| `unanswered` | The last invitation's packets have expired (7 days) without an answer. |
| `accepted` | They answered. |

## Safety code

The safety code proves that the card you hold is the real one. It is computed from both fingerprints, so both sides see the same 12 groups of 5 digits.

```sh
barking safety bob
```

```text
18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763
```

Compare it with your contact in person, or over a channel where you recognise them (a call, for instance). If it matches, mark the contact as verified:

```sh
barking safety bob --verified
```

```text
18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763
Contact marked as verified.
```

If it does not match, someone may have handed you a forged card: do not send anything sensitive, and get the card again from the person. The verified mark is shared with your other devices.

## Rename a contact

```sh
barking alias <contact> "Bob M."
```

```text
Alias of 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba: Bob M.
```

An empty alias (`""`) removes it. An alias longer than 64 bytes is refused with `Alias too long`. The change is shared with your other devices.

## Remove a contact

```sh
barking remove bob
```

```text
Contact removed: 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba (the history is kept)
```

`remove` deletes the contact, their sessions, their card and your packets for them that wait in the send queue. The messages stay in the database: if you add the contact again, `barking messages` shows them again. Removing is the way out after adding a forged card that claimed a real contact's keys. The removal is shared with your other devices.

## Next

- [Messages](messages.md), to write to your contacts.
- [Reference](reference.md#barking-add) for every option.
