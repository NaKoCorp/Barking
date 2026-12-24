---
title: Configuration
description: Every key of barking-node.toml, with its default value, a value for small devices and what it changes.
---

`barking-node run --config <file>` reads a TOML file. Any key you leave out takes its default value; an unknown key, or a value out of range, stops the node at startup with an error that names the key. Without `--config`, the node runs with every default.

The annotated example is [`docs/deploy/barking-node.toml`](../../deploy/barking-node.toml). Its values are the defaults, except where it says otherwise; lines that start with `#` are not read.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. A relay sees the IP addresses of the clients that connect to it. See [Security](../security/index.md).

"Small device" values come from the example file, for a Raspberry Pi with 1 GiB of memory and an SD card. A key without one keeps its default there too.

## Top level

These keys come before any `[table]` in the file.

### `listen`

UDP addresses the node listens on, for QUIC, as `ip:port`. Default: `["[::]:4433"]`.

On Linux, `[::]` also accepts IPv4 when `net.ipv6.bindv6only=0`, the usual setting. Otherwise list both families: `listen = ["0.0.0.0:4433", "[::]:4433"]`. Each family published in `[dht] public_addr` needs a listen address that serves it. At least one address is required.

### `data_dir`

Directory of `node.key` (mode `0600`) and `node.db`, created by `barking-node init`, and of `chunks/`, the attachment chunks, created at startup. Default: `/var/lib/barking-node`.

`run` and `init --config` read it from here. `status` and `peers` do not read the configuration: give them `--data-dir` if you changed it.

### `storage_max_bytes`

Cap on stored bytes, packets and acknowledgements together. Default: `1073741824` (1 GiB). Small device: `268435456` (256 MiB).

When the node is full, it refuses new packets with `NodeFull`. As it fills up, the proof of work it asks of clients grows too. Must be at least 1.

### `attachments_max_bytes`

Cap on the bytes of attachment chunks held, apart from `storage_max_bytes`. Default: `21474836480` (20 GiB). Small device: `0`, or a few GiB on a disk rather than an SD card.

Chunks are encrypted pieces of 4 MiB at most of the files people send; the node keeps each one 7 days at most, in files under `chunks/` in `data_dir`. When the cap is reached, new chunks are refused with `NodeFull`, and the proof of work asked for a chunk grows as it fills up. `0` disables attachments: the node refuses chunks with `Unsupported` and its record does not announce them, so clients do not pick it.

### `attachments_bytes_per_ip_per_day`

Bytes of attachment chunks an IPv4 address, or an IPv6 /64 prefix, may deposit per day. Default: `2147483648` (2 GiB). Must be at least one chunk, `4194320`. An IPv4 /24 and an IPv6 /56 may deposit four times that, an IPv6 /48 eight times.

Beyond it, chunks from that address are refused with `RateLimited` until the allowance refills over the day. Only chunks the node ends up storing count: a transfer cut or refused gives its bytes back. Each address may also have 4 chunk transfers at once and move 8 MiB/s of chunks; the node, 64 transfers at once in all, of which uploads take 48 at most and downloads 48 at most. A transfer that falls behind 32 KiB/s, after 15 seconds of slack, is cut.

### `attachments_held_percent_per_ip`, `attachments_held_percent_per_prefix`, `attachments_held_percent_per_ipv6_48`

Share of `attachments_max_bytes`, in percent from 1 to 100, that the chunks deposited from one IPv4 address or IPv6 /64 prefix, from one IPv4 /24 or IPv6 /56, and from one IPv6 /48 may hold at once. Defaults: `5`, `10` and `20` (with the default cap, 1 GiB, 2 GiB and 4 GiB). Never less than one chunk.

Beyond it, chunks from that group are refused with `NodeFull`, and the client places them on another node; the share frees as its chunks expire or are deleted. The node records the group of each chunk it holds as a keyed hash of the group, never the address.

### `pow_bits`

Base difficulty of the proof of work that a client attaches to each packet, in bits, from 1 to 24. Default: `18`.

The node adds to this base according to the packet size, how many packets the mailbox already holds and how full the node is. Copies from other responsible nodes only need the base plus the size. A higher value makes each deposit cost clients more computing time.

### `max_connections`

Simultaneous connections, all peers together. Default: `1000`. Small device: `200`.

When the table is full, the longest-idle connection of the most represented /48 (IPv6) or /24 (IPv4) gives up its place.

### `max_connections_per_ip`

Simultaneous connections per IPv4 address, or per /64 prefix in IPv6. Default: `8`.

Behind Docker Desktop on a Mac, every peer may appear to come from the same address: this limit then applies to all of them together. See [Docker Compose](compose.md#hosting-on-a-mac).

### `max_connections_per_ipv6_56`

Simultaneous connections per IPv6 /56 prefix. Default: `32`.

### `max_connections_per_ipv6_48`

Simultaneous connections per IPv6 /48 prefix. Default: `64`.

### `max_connections_per_ipv4_24`

Simultaneous connections per IPv4 /24 block. Default: `32`.

### `max_response_bytes_in_flight`

Bytes of responses being sent, all peers together. Default: `67108864` (64 MiB). Small device: `16777216` (16 MiB).

The memory actually used is about double this value. At least 1 MiB.

### `max_response_bytes_per_ip`

Bytes of responses being sent to one address (one /64 in IPv6). Default: `4194304` (4 MiB). Small device: `2097152` (2 MiB).

At least 1 MiB, one page of a fetch.

### `max_db_jobs`

Database operations running or waiting, all peers together. Default: `64`. Small device: `16`.

Beyond that, requests are refused with `RateLimited`. One IPv4 address or IPv6 /64 gets at most a sixteenth of this queue.

### `max_db_jobs_per_prefix`

Share of the database queue for one IPv6 /48 or IPv4 /24. Default: `max_db_jobs / 8` (so `8` with the default queue). Must be at least 1 when set.

### `min_send_rate`

Minimum throughput expected from a reader, in bytes per second. Default: `32768` (32 KiB/s).

It sets how long the node waits for a slow reader: the write deadline of a response grows by its size divided by this rate, up to 60 seconds.

### `log_interval_secs`

Period of the aggregated log line, in seconds. Default: `60`. See [Operate](operate.md#logs).

## [dht]

The hash table between nodes (S/Kademlia). Without this table, or without `public_addr` in it, the table is disabled: the node stays a plain relay and answers `Unsupported` to table requests. When `[dht]` is present without `public_addr`, it also logs `[dht] without public_addr: table disabled, plain relay` at startup. Release builds of the client only use nodes that take part in the table. See [Network](network.md).

### `public_addr`

One or two public addresses of the node, as `ip:port` with the listen port: at most one IPv4 and one IPv6. Default: none (table disabled).

They are published in the node's signed record, so they must be IP addresses, not DNS names. A private or otherwise non-routable address is refused unless `allow_private_addrs = true`; an IPv4 address written as IPv6 is refused too.

```toml
[dht]
public_addr = ["203.0.113.7:4433", "[2001:db8::7]:4433"]
```

### `bootstrap`

Extra nodes to contact at startup, as `identifier@ip:port`. Default: none.

The node tries them when fewer than 3 of the peers it saved answer, after the list built into the binary (the public relays run by the maintainer). A node with `allow_private_addrs` skips the built-in list and needs at least one entry here.

### `allow_private_addrs`

Accepts non-routable addresses: in `public_addr`, in peers' records, and for push relays in wake-ups and `probe_relays`. Default: `false`.

For tests and closed local networks only. Release builds of the clients refuse such nodes anyway. Such a node never contacts the built-in bootstrap list: only the `bootstrap` entries.

### `replication_bytes_per_hour`

Cap on what the node sends per hour when it copies packets to the other nodes responsible for the same mailboxes. Default: `536870912` (512 MiB). Small device: `134217728` (128 MiB).

When the cap is reached, the copy pass stops and resumes at the next one. At most a fifth of it goes to the same node. Must be at least 1.

## [wake]

Wake-ups for iPhones. The node keeps wake subscriptions, at most 4 per mailbox, and when a message arrives in a subscribed mailbox it hands the sealed token to the push relay the subscription names, at most once a minute per subscription. The tokens are sealed for the push relay: the node learns no device. See [Push relay](push.md).

### `enabled`

Accepts subscriptions and sends wake-ups. Default: `true`.

With `false`, the node refuses subscriptions, sends no wake-up, makes no `probe_relays` checks and reports no push link in `Info`.

### `max_subscriptions`

Cap on stored subscriptions, all mailboxes together. Default: `1000000`. Small device: `100000`. Each subscription stores a sealed token of up to 1,344 bytes (hybrid X25519 and ML-KEM-768 seal): about 1.3 GB of database at the default cap, about 130 MB at `100000`.

Once reached, a new subscription is refused with `NodeFull` while its mailbox still has free slots. Only a full mailbox is reclaimed: there, a subscription that carries a proof of ownership of the mailbox (possible for an introduction mailbox) evicts the oldest unproved one, else the oldest proved one, so the total does not grow.

## [info]

The node's public self-report, the `Info` request. Anyone can send it; the app shows the answer in its node list. A report holds the software version, the protocol and the uptime; how full the node is, in coarse tiers (low, medium, high, full) for storage and for wake subscriptions, never exact counts; the state of the link to a push relay the asker names; and the node's origin, when known. The report is computed in advance: answering it reads no database, and the node logs nothing about who asked.

### `origin_lookup`

Looks up the origin of the node: the autonomous system and the country of its own public address. Default: `true`.

The lookup runs at startup, then 24 hours after a complete one. Each query is tried 3 times, 2 seconds apart, within 30 seconds; after a failed or partial lookup the next ones come 1, 5 and 15 minutes later, then every hour until one is complete. It goes through Team Cymru's DNS service (`origin.asn.cymru.com` for IPv4, `origin6.asn.cymru.com` for IPv6, then `AS<n>.asn.cymru.com` for the operator's name). The query names contain the node's address, so the system resolver and Team Cymru see it. It is the address the node already publishes in its record. The answers are plain DNS, not authenticated: a resolver on the path can forge them, and the app then shows a mismatch with its own IP database.

The country comes from the IP database built into the node, the same one the app and `barking census` check it against (DB-IP Lite, the app's `ipdb.bin`). It says where the address is. Team Cymru gives the country the address block is registered in, which is not always where the address is: an OVH server in London is in a block registered to OVH's French company, so Cymru says France. The node keeps Cymru's country only when its database does not know the address. The database is looked up once, at startup, and on the node itself: that lookup sends nothing anywhere. The operator and its number still come from Cymru.

When Team Cymru does not answer (its servers have been seen down for hours), the number of the operator and the country come from that same database, which also holds the operator of each range, and the report carries no operator name: the app then shows none. That origin is partial: the node keeps asking Cymru on the schedule above, fills the name in once it answers, and never replaces a complete origin with a partial one. A database that does not know the operator of the address gives no origin.

Without a public address in `[dht]`, nothing is looked up. With `false`, the report carries no origin.

### `probe_relays`

Push relays whose link the node checks and reports in `Info`, as `identifier@host:port`, an IPv6 address in brackets. Default: none, no check.

Every 5 minutes, the node connects to each listed relay, checks its identity and closes the connection, without sending any wake-up; 8 relays are checked at once and a round is cut after 250 seconds. A push relay refuses connections while its own sends to Apple fail, so `Ok` means that the relay answers and its link to APNs works. A relay reads `Failing` only after it has answered once since the node started; any relay not listed reads `Unknown`.

At most 32 entries and 4 hosts per identifier, tried in order. Hosts must be DNS names or routable addresses, unless `[dht] allow_private_addrs = true`. The identifier is the relay's node identifier (`barking-push keygen-node` prints it).

```toml
[info]
probe_relays = ["<relay identifier>@push.example.org:4434"]
```

The list never comes from the subscriptions. `Info` is public: a state derived from them would tell anyone which relays this node's users subscribe through, and when they come or go. The list itself is visible from outside, since anyone can ask about a relay and see `Ok`, so list only relays you are willing to be seen checking. Expect outgoing QUIC connections (UDP) to those relays every 5 minutes.

## [moderation]

The moderation bulletin: the list of identities NakoCorp excluded from Barking, signed with keys built into the node and the app. The node fetches it, checks it and serves it to the clients, which never contact NakoCorp's site for it.

### `bulletin_url`

Where the bulletin is fetched over HTTPS. Default: `https://www.nakocorp.com/moderation/bulletin.json`. Empty (`""`): no fetch, the node serves no bulletin.

The node fetches it at startup, then every 15 minutes, and keeps the last accepted one in memory; a restart fetches it again. A bulletin is accepted only if a built-in key signed it and it is not older than the one held. A fetch that fails (an empty file included, as a CDN edge can serve for a while after a deploy), or a bulletin that does not verify, keeps the previous one, logs one line with the reason, never the address, and is tried again sooner: after 1, 2, 4 and 8 minutes, then every 15 minutes. Clients ask for the bulletin on connections they already have open; the node answers from memory and logs nothing about who asked. The site's host sees the node's address, which a node with `[dht] public_addr` already publishes.

```toml
[moderation]
bulletin_url = "https://www.nakocorp.com/moderation/bulletin.json"
```

## [relay_lists]

The signed relay lists: relays that a client tries when none of those it knows answers. The node downloads the lists, checks them and serves them to the clients. It does not use them itself: its own entry points stay the built-in list and `[dht] bootstrap`. See [Security](../security/index.md#the-signed-relay-list).

> [!NOTE]
> This version trusts no signer yet, so the node downloads nothing and serves no list, whatever this section says. It starts with the version that carries the key of a signer.

### `urls`

Where the lists are downloaded, over HTTPS only. Default: absent, the addresses built in for each signer this version trusts.

- **Other addresses** replace the built-in ones, for example those of a copy you host. The signers stay the same: a list signed by any other key is refused.
- **An empty list** (`urls = []`) turns the feature off: no download, and no list served, not even one saved earlier.

```toml
[relay_lists]
urls = []
```

The node downloads each address at startup, then every hour. A download that fails, or a list that is refused (signature, dates, an older number), keeps the previous list, logs one line with the reason, never the address, and is tried again sooner: after 1, 2, 4, 8, 16 and 32 minutes, then every hour. The node keeps the last list of each signer in memory and in its data directory (`relay-list-<key id>.json`), so that a restart while the site is down still serves it. An expired list is no longer served. The node logs nothing about who asked for a list. The site's host sees the node's address, which a node with `[dht] public_addr` already publishes.

## Next

- [Network](network.md), to join the hash table.
- [Troubleshooting](troubleshooting.md#configuration-errors), for the messages a wrong value produces.
