---
title: Operate
description: Day-to-day running of a Barking node, from status, peers and logs to upgrades, backups and the resources it uses.
---

This page covers what you do once the node runs: check it, read its logs, upgrade it, back it up, and size it for the machine.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. A relay sees the IP addresses of the clients that connect to it. See [Security](../security/index.md).

In the commands below, the node runs as a systemd service. With Docker, prefix them with `docker exec barking-node /barking-node` instead of `barking-node`; with Compose, `docker compose -f deploy/compose.yaml exec node /barking-node`.

## Status

```sh
barking-node status --data-dir /var/lib/barking-node
```

On a node that has just started, outside the hash table:

<!-- x-release-please-start-version -->
```text
identifier  : HJ2O4BA72MDYWEZJGM3S4HLF76NDYPWABDEEBNRBYUJ3B6PIPYQQ
version     : 0.17.0 (protocol 6)
packets     : 0
acks        : 0
bytes       : 0
peers       : 0
buckets     : 0 non-empty
responsible : table empty or disabled
replicated  : 0 bytes in the last hour
```
<!-- x-release-please-end -->

| Line | Meaning |
|---|---|
| `identifier` | The node identifier, to publish with the public address. |
| `version` | Software version and protocol version. |
| `packets`, `acks`, `bytes` | Messages and acknowledgements held, and the bytes they take, counted against `storage_max_bytes`. |
| `peers`, `buckets` | Active nodes in the saved table, and how many parts of the table hold at least one. |
| `responsible` | How many of the held mailboxes this node is among the responsible nodes for, or `table empty or disabled`. |
| `replicated` | Bytes sent to other nodes by copy passes in the last hour. |

`status` opens the database read-only: it changes nothing, even while the node runs. It does not read the configuration: without `--data-dir`, it looks in `/var/lib/barking-node`. Run it as the user that owns the data directory, since `node.key` is readable by its owner only.

## Peers

```sh
barking-node peers --data-dir /var/lib/barking-node
```

One line per active node of the table, most recently seen first: its identifier, how long it has been known, and how long ago it was last seen, in whole hours.

```text
<identifier>  age <n> h  seen <n> h ago
```

No address is printed. The list comes from the last save of the table, which the node makes every 10 minutes and when it stops; a node outside the table prints nothing.

## Logs

The node writes its logs to the error output, without timestamps (journald and Docker add them). With systemd, `journalctl -u barking-node`; with Docker, `docker logs barking-node`.

A node that starts outside the hash table, then stops:

```text
 INFO barking_node: node HJ2O4BA72MDYWEZJGM3S4HLF76NDYPWABDEEBNRBYUJ3B6PIPYQQ started
 WARN barking_node: [dht] without public_addr: table disabled, plain relay
 INFO barking_node::server: deposits accepted: 0, fetches: 0, expired purged: 0, refusals: none, open connections: 0 (peak 0), database operations peak: 1, response bytes peak: 0
 INFO barking_node: node stopped
```

Every `log_interval_secs` (60 seconds by default), one line sums up the period:

- `deposits accepted`, `fetches`, `expired purged`: packets stored, fetch requests served, expired packets removed;
- `refusals`: refused requests by reason, such as `RateLimited=3` or `PowTooWeak=1`, or `none`;
- `open connections` and their peak, the peak of database operations and of response bytes in flight: compare them with your limits;
- `wake-ups: … sent, … failed, … dropped, rerouted: …`, when there were any: wake-ups handed to push relays, given up after a retry, dropped because the queue was full, and sent to another replica after a refusal;
- `replication: … passes, …`, when copy passes ran.

What the logs never contain: IP addresses, mailboxes, packet identifiers, tokens. The node's own log lines carry counters only, and the network libraries are filtered: their `warn` and `error` messages are kept, except those of the UDP layer, which can contain addresses and are turned off. A panic prints `internal error: panic (details omitted)`, without its details, since they could contain an address.

## Upgrade

1. **Get and verify the new release.** Read its notes on the [releases page](https://github.com/NaKoCorp/Barking/releases), then check the binary or the image as described in [Verify a release](../security/verify.md). Images carry the tags `X.Y.Z`, `X.Y` and `latest`: pin `X.Y.Z`, or better the digest, rather than `latest`.
2. **Replace the binary or the image.**
   - systemd: `install -m 0755 barking-node /usr/local/bin/barking-node`, then `systemctl restart barking-node`.
   - Docker: remove the container and start a new one from the new tag, with the same volume. See [Docker](docker.md#upgrade).
   - Compose: set `BARKING_VERSION` in `deploy/.env`, then `docker compose -f deploy/compose.yaml up -d --build`. See [Docker Compose](compose.md#update).
3. **Check the log.** `node <identifier> started` with the same identifier, then the periodic counters.

The key and the database are kept. A database of the previous schema (6, releases 0.13) is migrated when the node starts: the packets it holds gain empty admission columns. Until then, `status` and `peers` stop with `incompatible database (schema_version 6)`. A database of schema 5 or older (release 0.12 and earlier) is no longer migrated: the node stops with `incompatible database (schema_version 5)`. Keep `node.key`, move `node.db` aside and let the node create a new one. The node keeps its identifier; the packets in the old database are not carried over.

Releases with post-quantum transport connect only with the hybrid TLS group `X25519MLKEM768`: they neither reach nor accept nodes, relays and clients of earlier releases. When you move to such a release from an earlier one, update your nodes and push relays together, and expect clients of earlier releases to lose them.

## Back up

| File | Back it up? |
|---|---|
| `node.key` | Yes. It is the node's identity. Without it, the node gets a new identifier, and clients that know the old one (in their saved view, or through contact cards that carry it) no longer find it at this address. |
| `node.db` | Optional. Packets live 7 days at most and are also held by the other responsible nodes; the peer table rebuilds itself. |
| `bulletin.json`, `bulletin-retired` | Optional. The last moderation bulletin accepted and the key ids seen retired, loaded at startup so that a restart keeps the admission rule ([admission](admission.md)). The next fetch replaces them. |
| `relay-list-<key id>.json` | Optional. The last [signed relay list](configuration.md#relay_lists) of each signer, served again after a restart. The next fetch replaces it. |

Keep the copy of `node.key` private: mode `0600`, readable only by you. The node refuses to start if `node.key` can be read by the group or others, and warns if the data directory can. To copy `node.db`, stop the node first: a copy taken while SQLite writes may be inconsistent.

To restore, put both files back in the data directory, owned by the service user, with mode `0600`, and the directory with mode `0700`.

## Resources

The defaults suit a small server. For a Raspberry Pi with 1 GiB of memory and an SD card, the example configuration suggests:

| Key | Default | Small device |
|---|---|---|
| `storage_max_bytes` | 1 GiB | 256 MiB |
| `max_connections` | 1,000 | 200 |
| `max_response_bytes_in_flight` | 64 MiB | 16 MiB |
| `max_response_bytes_per_ip` | 4 MiB | 2 MiB |
| `max_db_jobs` | 64 | 16 |
| `[dht] replication_bytes_per_hour` | 512 MiB | 128 MiB |
| `[wake] max_subscriptions` | 1,000,000 | 100,000 |

The memory used for responses is about double `max_response_bytes_in_flight`. With systemd, `MemoryMax=512M` in the unit caps the whole service; with Docker, `--memory`. Watch the peaks in the log line before you lower a limit: refusals with `RateLimited` or `NodeFull` mean a limit is reached.

See [Configuration](configuration.md) for every key, and [Network](network.md#ports-and-firewall) for the firewall.

## Next

- [Troubleshooting](troubleshooting.md), when something goes wrong.
- [Reference](reference.md), for every command.
