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

A node whose bulletin fetch is blocked keeps its last bulletin and stays closed until that bulletin's keys run out, within 14 days. Blocking the fetch does not open it sooner, and neither does a restart: the node saves each bulletin it accepts in its data directory (`bulletin.json`, with the key ids seen retired in `bulletin-retired`), and loads it at startup, before the first fetch. It checks the saved bulletin as it checks a fetched one: signature by a pinned key, no retired key. A restarted node therefore keeps the rule of its last bulletin and keeps serving it. A node that never accepted a bulletin, or whose saved one is refused (missing, damaged, or signed by a key that is no longer pinned or is retired), holds none: it accepts every message, and serves no bulletin, until a fetch succeeds. The node tries again after 1, 2, 4 and 8 minutes, then every 15 minutes.

## Relaying token requests

Once a day, the app asks the gate for 128 tokens through a node it already uses. The request is sealed for the gate: the node forwards it only to a gate the bulletin lists, behind the base proof of work, and returns the sealed answer. It cannot read either. If the gate does not answer, the node replies `GateUnreachable`; an unlisted gate gets `UnknownGate`. Nothing about the request is logged.

## What the gate sees

| Who | Learns |
|---|---|
| The gate | Which identity and device ask for tokens, the device's name, the day, and the number of batches: activity in steps of 128 packets. No IP address, no contact, no mailbox, not what the tokens are used for. It logs totals only. |
| The node that relays a request | That an address asks for tokens. Not for which identity. |
| A node that receives a message | That it comes from an identity admitted that day. Nothing that links two messages. |

If the same operator ran the gate and the relaying node, it could link an identity to an address. The app picks the relaying node at random among those it uses, never a node listed as a gate, and shifts its daily request by a random delay. The tokens of one day share a key: the fewer people use Barking, the smaller the crowd each token hides in.

## Running the gate (NakoCorp)

The gate is `barking-gate`, run by NakoCorp only. It computes its day keys from a secret kept on disk and keeps its daily quota counters in memory: 32 batches per root identity and per day. It listens on UDP 4435 (the node on 4433, the push relay on 4434).

```sh
# Once: the seal key, the gate's identity, the first secret, and the bulletin's `gates` entry.
barking-gate init --data /var/lib/barking-gate --host gate.example.org --port 4435
# Then:
barking-gate run --data /var/lib/barking-gate --listen "[::]:4435"
```

With Docker Compose, the `gate` profile of `deploy/compose.yaml` runs it from a release directory. The site's build reads the day keys from the gate with `barking gate-keys <host:port> <id>` and signs them into the bulletin; the source file of the bulletin holds the `gates` entry and the `open` switch.

### Day keys and seeds

The day key of a day is an RSA-2048 key pair computed from a 32-byte secret, the seed: HKDF-SHA256 of the seed and the day gives the random stream (ChaCha20) that generates the pair. The gate writes no day key to disk. A seed is the file `seeds/<start day>.key` (64 lowercase hexadecimal digits, mode 0600). It serves every day from its start day up to the day before the start of the next seed. The gate refuses to start if a day from today to today + 13 has neither a seed nor a key in `days/`, and it deletes keys more than 8 days old. A key already in `days/` (from an earlier release) wins over the computed one, so a migrated gate keeps the keys it already published. The gate reads `days/` only when it starts.

A running gate re-reads `seeds/` at every refresh, every 15 minutes: it recomputes every day whose seed is new, changed or deleted, so a copy serves the keys its files give, without a restart. If at a refresh a day from today to today + 13 has neither a key nor a seed, the gate keeps serving and logs the error `day keys not derived: no key seed for day <day>`. Copy a seed that covers that day to the copy before the day comes, that is within `<day> - today` days: on that day, the copy would refuse every token request.

### Copies behind one name

Several copies of the gate can run behind one DNS name. They share `gate.key`, `node.key` and the `seeds/` directory, and `days/` until its last file is more than 8 days old, and nothing else: given the same seeds, each computes the same keys, so the copies never talk to each other. Daily quotas are counted per copy: with N copies, an identity can get up to N × 32 batches per day.

To add a copy, copy `gate.key`, `node.key` and `seeds/` (and `days/` while it is in use) from a running copy into an empty volume, then start the new copy. Never run `init` on a copy that will receive these files: it would draw a seed of its own, which would stay next to the copied ones and give that copy other keys.

### Rotating the seed

```sh
barking-gate seed-new --data /var/lib/barking-gate [--start DAY] [--now]
```

`seed-new` adds a seed and prints its start day. A running copy picks up a new or changed seed at its next refresh (every 15 minutes); no restart is needed. Still copy the file to every copy well before its start day: a copy holds the next 14 days, so from the start day - 13 on, the days of the window the seed covers get their keys from it, and copies that do not have it yet serve different keys for those days. With the default start, that means by the end of the UTC day after `seed-new`. The default start is today + 15 when a seed already exists, so no key of the 14-day window changes. On a gate migrated from an earlier release, which has no seed yet, it is the day after the last key in `days/` (today if `days/` is empty). The command exits with 1 if a seed already starts on that day, and with 2 if the new seed would replace keys of the window: a day from its start day (or today) to today + 13 that has a key in `days/`, or that an earlier seed covers. A day that a later seed covers keeps its key, and a day without any key gets one. `--now` overrides the second refusal.

Rotate on a schedule: whoever takes the disk of one copy holds the seeds, and can forge tokens for every day up to the next rotation.

The gate deletes a seed itself once no day it keeps uses it. Never delete a seed by hand, except, during an emergency, the seeds that start today or later, and a seed file the gate reports as malformed: a running copy recomputes the past days that a deleted seed covered from an older seed, or drops them, so it no longer serves the keys of tokens already issued for those days. A crash while writing on a filesystem without hard links can leave an empty or truncated `<start>.key`. The gate then refuses to start, logs an ERROR at each refresh, and `seed-new` exits with 1 naming the file. Delete that file, then copy the good seed again from another copy (or create it again with `seed-new` if no copy has it).

### Emergency: a copy's disk is lost

Days are counted in days since the Unix epoch (UTC): today is `$(( $(date -u +%s) / 86400 ))`.

1. On every copy, delete every `seeds/<start>.key` file whose start day is today or later: the lost disk held them too, and each would bring compromised keys back from its start day. `seed-new` refuses an emergency seed while such a seed is left. It reports one refusal at a time: first exit code 1 if a seed starts today, then, once that one is deleted and `seed-new` is run again, exit code 2 naming those that start after today.
2. On a trusted copy, run `barking-gate seed-new --data /var/lib/barking-gate --start <today> --now`. The new seed starts today.
3. Copy the new seed file to every other copy. A copy recomputes the days of a seed file whose content changed, even under the same start day: replacing a deleted `seeds/<today>.key` with the new one is enough, with or without a refresh in between.
4. On every copy, delete the `days/<day>.der` files of today and later, if any: a key in `days/` wins over a computed one, and the compromised disk holds them.
5. Restart every copy that had such `days/` files, since it read them at startup; the others compute the new keys at their next refresh (within 15 minutes), or at a restart. Stop or rebuild the compromised copy with a fresh `gate.key` and `node.key`.
6. Sign and ship a bulletin with the new day keys.

This cuts every token already issued for today and the following days: apps must ask the gate for new ones, and messages carrying old tokens are refused until they do. Past days keep their keys, so the thief can still forge tokens for them: deposits dated yesterday are accepted until UTC midnight (a deposit may be dated one day off), and copies replicated between nodes are accepted with dates up to 8 days back.
