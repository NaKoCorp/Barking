---
title: Messages
description: Send and receive messages, follow their delivery, sync with relays and read the transparency log from the command line.
---

A message is sealed into packets as soon as you write it. Those packets then travel by whichever way you choose: as files that you carry, or through relays with `barking sync`. This page covers both, and how to follow a message until its receipt comes back.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. A relay that holds a conversation's mailbox can link the address that deposits a packet to the address that fetches it. See [Limits](../start/limits.md).

## Send a message

```sh
barking send bob "Hello Bob, this is Alice." --out outgoing
```

```text
outgoing/4adda6a1f31d200f384fdafcc422711e.pkt
```

`send` encrypts the text for each of the contact's devices, and for your own other devices so that they see what you sent. It writes one `.pkt` file per packet to `--out`, which is required. The same packets wait in the send queue for `barking sync`.

- **Size.** A text is at most 4,000 bytes of UTF-8. Beyond that, the command stops with `Text too long`. Packets come in three fixed sizes (245 bytes, 1 KiB, 16 KiB): a relay learns which one, not the length of the text.
- **Before they accept.** If the contact has not accepted your invitation yet, the message is held on their side with the request and shown when they accept. At most 4 packets are held per request: wait for the answer before writing more.
- **Lifetime.** A packet expires 7 days after it is sealed. Relays drop it then.

## Receive packets from files

```sh
barking receive incoming/*.pkt --out receipts
```

`receive` processes each file and prints one line per packet. A message is printed with its sender, and its receipt is written to `--out`:

```text
[bob] Hi Alice, got it.
  receipt: receipts/13ae6a8db90fb759c1c3346966e21b3d.pkt
```

Without `--out`, the line says `receipt not written (no --out)`. The receipt still waits in the send queue, so `barking sync` or `barking outbox` sends it later. Lines of a multi-line message after the first start with `  │ `, so that a message cannot imitate another sender's line. Control characters are replaced, so a message cannot drive your terminal.

Other lines start with the file name:

| Line | Meaning |
|---|---|
| `delivered ✓` | A receipt for one of your messages. |
| `Contact request from <fingerprint> (<name>)` | An invitation from someone who is not a contact. See [Contacts](contacts.md#answer-contact-requests). |
| `duplicate` | Already received: the copy is ignored. Several copies of a packet can travel; this is normal. |
| `not for you` | A packet this device cannot open or that is not addressed to it, for instance a receipt meant for another device. |
| `expired` | Past its lifetime. |
| `quarantined: <reason>` | Set aside. For instance `pending contact request`: the message is held with a request until you answer it. |
| `synced from one of your devices (<kind>)` | An update from your own devices: sent message, contact, device list, and so on. |
| `<contact> updated their device list` | A contact linked or removed a device. |
| `nothing to show` | Processed, with nothing to display (for instance the answer to your invitation). |
| `partial frame` | Part of a larger content; the rest comes in other packets. |
| `this device was removed from your account` | Another device of yours removed this one. |

If a file cannot be read, `receive` reports it, goes on with the others, then exits with code 1 (`Some files could not be read`).

## Read a conversation

```sh
barking messages bob
```

```text
2026-12-04 00:09:49  →  delivered  Hello Bob, this is Alice.
2026-12-04 00:09:58  ←  received  Hi Alice, got it.
```

One line per message: the date (UTC), the direction (`→` sent, `←` received), the status and the text on one line. The statuses of a sent message are:

| Status | Meaning |
|---|---|
| `pending` | In the send queue: no relay has accepted it yet (or it left as files only). |
| `sent` | At least one relay accepted it, no receipt yet. |
| `delivered` | A receipt came back from at least one of the contact's devices. |
| `rescued` | No receipt, and a rescue copy of it has been prepared for the contact (after 48 hours without a receipt). |
| `failed` | Expired without a receipt: no relay ever accepted it, or the relays that held it confirmed it expired unacknowledged. When those relays cannot all be checked within a day of the expiry, the message stays `sent`. |

## Sync with relays

```sh
barking sync
```

<!-- figure: sync-cycle -->

One sync fetches the packets waiting in your conversation mailboxes, deposits the send queue on the relays responsible for each mailbox (receipts first), fetches your introduction mailboxes (where first messages arrive), then deposits the receipts of what has arrived in the meantime. Received packets are processed on the way. Fetches resume where they stopped, and progress is saved after each answer: a cut connection does not start over. A sync stops after 3 minutes at most.

A sync also maintains this device's keys, as the iPhone app does in the foreground: every 7 days it renews the signed prekey and the ML-KEM key that contacts use to open a session, destroys those retired for more than 30 days, and queues the new keys for your contacts and your other devices, each after a random delay of up to 72 hours. Sync regularly: new contacts refuse a card whose keys are more than 37 days old. A failure here prints `Key maintenance failed: <reason>` and does not stop the sync.

To fetch, the client asks for every mailbox where something may still wait for you: each daily mailbox of each conversation from 8 days back to the next day (10 days), your introduction mailboxes, and the mailboxes where a receipt for your messages may arrive. Relays responsible for those mailboxes see these requests come from your IP address.

Depositing a message costs a small proof of work, which keeps relays from being flooded; receipts need none. When the budget of a sync runs out, the remaining messages wait for the next one.

A sync between two test identities, on the receiving side:

```text
[bob] Got it, thanks.
  receipt queued for sending
network: not for you
network: not for you
network: not for you
network: delivered ✓
Poll recorded
polled 31 mailboxes, received 5 items, deposited 1 (first copies 0, extra 0), avoided 0 nodes, view 1 nodes
```

What the lines mean:

- **Received packets.** The same lines as `receive`, labelled `network`. A received message's receipt is `queued for sending`.
- **`Poll recorded`.** Every mailbox was fetched in full. Otherwise: `Poll not recorded: some mailboxes were not fetched in full`, and the next sync fetches them again.
- **The summary.** Mailboxes fetched in full, items received, packets deposited (in brackets, the first copies of messages and the extra copies and resends; the rest are receipts), relays avoided, and the size of the view (the relays the client knows).
- **`Node <id> avoided: it lost messages or kept failing`.** The client stops using a relay that lost packets or keeps failing, and tries others.
- **`introductions: partial poll, the rest at the next sync`**, **`proof-of-work budget exhausted: remaining messages at the next sync`**, **`<n> item(s) not processed: fetched again at the next sync`**. Work left for later; nothing is lost.
- **`admission: …`.** When the bulletin lists an admission gate, what the token request of this sync came to: `tokens issued for day <n>`; `the gate refused (<reason>): no request before tomorrow (UTC)`, with `Excluded`, `Quota` or `Busy` among the reasons; `the gate was not reached, tried again at the next sync`; `the gate's answer did not verify`; or `no node relayed the request`. No line when no request was due. See [Admission](../server/admission.md).
- **`relay lists: …`.** No relay answered, and the client tried those of the [signed relay list](../security/index.md#the-signed-relay-list): `<n> relay(s) answered, syncing again`, or why none did. This version trusts no signer yet and never prints this line.
- **`network unreachable, nothing is lost`.** No relay answered (your connection is down, for instance). Everything stays queued until it expires; the command exits with code 0.

`sync` fails with exit code 1 when it knows no relay at all (`no known node: add a contact or a node`), or when the sync itself fails (`Sync failed: <reason>`). To give the client relays, see [Relay nodes](nodes.md).

## Rewrite the pending packets

```sh
barking outbox --out resend
```

```text
resend/50f7cb0160052f68d401dbbed5150fcd.pkt
resend/c77f43e5280cb86a2dea8d6d5611c777.pkt
resend/401614eca6f195b7d66c3c80edece045.pkt
resend/13ae6a8db90fb759c1c3346966e21b3d.pkt
4 packets pending
```

`outbox` writes every packet still waiting for its receipt (or still to send, like a receipt) to `--out`. A packet stays in the queue until its receipt comes back or it expires. Use it to send again by hand what may not have arrived, or to write the packets that `accept`, `refuse`, `block` or `link accept` left in the queue. See [Packets by hand](by-hand.md).

## The transparency log

```sh
barking log --limit 20
```

The log records, for each packet sent or received, what intermediaries could see of it. For instance, for a first message:

```text
[2026-12-04 00:09:49] Encrypted packet of 16384 bytes (large tier), expires on 2026-12-11 00:00 UTC. First message of a session: the introduction mailbox is computed from the public keys (signing and key agreement) of the recipient device and the day. Relays see: the size, the type (message or acknowledgement), the hop count, a packet identifier, the mailbox, the expiry. They see neither who you are nor the content. But anyone who has the recipient's contact card can tell that this is a first message for that person.
```

`--limit` sets how many entries are shown, the most recent last (50 by default). The log stays on this device: it is never sent.

## Next

- [Packets by hand](by-hand.md), for files as your transport.
- [Relay nodes](nodes.md), for the relays `sync` uses.
- [Reference](reference.md#barking-sync) for every option.
