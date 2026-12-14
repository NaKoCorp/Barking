---
title: Admission
description: How a node checks that a message comes from an identity NakoCorp has not excluded, when it accepts messages without that check, and what the admission gate sees.
---

From protocol 9, a node can refuse messages from identities that NakoCorp excluded. It does so without learning who sent a message: each message carries an admission token, blind-signed by NakoCorp's admission gate. A node needs no setting for this: it reads everything from the moderation bulletin it already fetches (see [Configuration](configuration.md#moderation)).

## What a node checks

A deposited message carries an admission proof: the day, a one-time public key, the gate's blind signature over them, and a signature of the packet by that key. The node checks, in this order:

1. the form of the packet and its proof of work, as before;
2. the day: today, or one day off either way;
3. the token, against the gate's key for that day, read from the signed bulletin;
4. the packet signature.

A failure is answered `NotAdmitted`. The node keeps the proof with the packet, to copy it to the other responsible nodes, and never hands it to whoever fetches the mailbox. It refuses a second, different packet that carries a one-time key it already holds.

Receipts, fetches, wake subscriptions and backup slots need no token.

When it copies a packet to another responsible node, the proof goes along. A copy may carry a token up to 8 days older than the packet's expiry, so a packet deposited on its last valid day still travels.

## When a node accepts messages without a token

A node accepts every message, as before protocol 9, when:

- it has never held a valid bulletin;
- the bulletin it holds says `"open": true`: NakoCorp signs this switch while the gate is tried out or down;
- the bulletin it holds, even past its expiry, has no key for the current day.

A node whose bulletin fetch is blocked keeps its last bulletin and stays closed until that bulletin's keys run out, within 14 days. Blocking the fetch does not open it sooner, as long as the node keeps running: it holds the bulletin in memory only. A node restarted while the fetch fails holds none, so it accepts every message, and serves no bulletin, until a fetch succeeds. It tries again after 1, 2, 4 and 8 minutes, then every 15 minutes. Keeping the bulletin across restarts is [#165](https://github.com/NaKoCorp/Barking/issues/165).

## Relaying token requests

Once a day, the app asks the gate for 128 tokens through a node it already uses. The request is sealed for the gate: the node forwards it only to a gate the bulletin lists, behind the base proof of work, and returns the sealed answer. It cannot read either. If the gate does not answer, the node replies `GateUnreachable`; an unlisted gate gets `UnknownGate`. Nothing about the request is logged.

## What the gate sees

| Who | Learns |
|---|---|
| The gate | Which identity and device ask for tokens, the day, and the number of batches: activity in steps of 128 packets. No IP address, no contact, no mailbox, not what the tokens are used for. It logs totals only. |
| The node that relays a request | That an address asks for tokens. Not for which identity. |
| A node that receives a message | That it comes from an identity admitted that day. Nothing that links two messages. |

If the same operator ran the gate and the relaying node, it could link an identity to an address. The app picks the relaying node at random among those it uses, never a node listed as a gate, and shifts its daily request by a random delay. The tokens of one day share a key: the fewer people use Barking, the smaller the crowd each token hides in.

## Running the gate (NakoCorp)

The gate is `barking-gate`, run by NakoCorp only. It keeps its day keys on disk and its daily quota counters in memory: 32 batches per root identity and per day.

```sh
# Once: the seal key and the gate's identity, and the bulletin's `gates` entry.
barking-gate init --data /var/lib/barking-gate --host gate.example.org --port 7700
# Then:
barking-gate run --data /var/lib/barking-gate --listen 0.0.0.0:7700
```

With Docker Compose, the `gate` profile of `deploy/compose.yaml` runs it from a release directory. The site's build reads the day keys from the gate with `barking gate-keys <host:port> <id>` and signs them into the bulletin; the source file of the bulletin holds the `gates` entry and the `open` switch.

The gate creates a key for each of the next 14 days and deletes those more than 8 days old. Whoever takes the gate's disk can forge tokens for the days whose keys it holds.
