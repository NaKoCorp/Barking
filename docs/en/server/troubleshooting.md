---
title: Troubleshooting
description: The error messages of barking-node and barking-push, what causes them and how to fix them.
---

`barking-node` and `barking-push` print one line starting with `error:` and exit with code 1 when they cannot start or a command fails. Messages never echo an address from the configuration. This page lists them by symptom.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. A relay sees the IP addresses of the clients that connect to it. See [Security](../security/index.md).

## The node does not start

| Message | Cause and fix |
|---|---|
| `` error: invalid configuration: <dir> is not initialized (`barking-node init`) `` | No `node.key` in the data directory. Run `barking-node init` with the same `--config` or `--data-dir`, as the service user. |
| `error: invalid configuration: <dir>/node.key must have mode 0600 (readable by other users)` | The key can be read by the group or others. `chmod 600` it. |
| `error: invalid configuration: <dir>/node.key must be a regular file (neither a symbolic link nor another type)` | The key is a symbolic link or not a file. Put the file itself in the data directory. |
| `error: invalid configuration: node key unreadable`, `node key has the wrong size` | `node.key` is damaged or is not a node key. Restore it from your backup. |
| `error: invalid configuration: cannot read <file>: No such file or directory (os error 2)` | The `--config` path is wrong. |
| `` error: invalid configuration: cannot listen on a `listen` address: Address already in use (os error 98) `` | Another program, or another node, uses that UDP port. The text after the colon comes from the system and varies with it. |
| `error: incompatible database (schema_version <n>)` | `status` or `peers` on a database of the previous schema (6, releases 0.13): start the node once, `run` migrates it. Any other number (5 for release 0.12): the database is from a release this one cannot migrate; keep `node.key`, move `node.db` aside and let the node create a new one. |
| `error: invalid configuration: <dir> is already initialized` | `init` on a data directory that already holds `node.key` or `node.db`. Nothing was changed. |

When the data directory can be read by the group or others, the node still starts but prints `` warning: directory <dir> is accessible to the group or others (mode <mode>); `chmod 700` is recommended. ``

## Configuration errors

A wrong value stops the node with `error: invalid configuration:` followed by the problem. When the problem is in the TOML itself, or in a `[dht]` or `[info]` value, the message quotes the line:

```text
error: invalid configuration: TOML parse error at line 3, column 1
  |
3 | [dht]
  | ^^^^^
dht.public_addr: non-routable address (allow_private_addrs = false)
```

| Message | Cause and fix |
|---|---|
| `` unknown field `<key>`, expected one of … `` | A misspelled key, or a key in the wrong table. The message lists the valid ones. |
| `pow_bits = <n> outside 1..=24` | `pow_bits` must be between 1 and 24. |
| `listen: at least one address`, `listen: invalid address "<value>" (expected ip:port)` | `listen` is empty, or holds a name or a value without a port. |
| `max_connections and max_connections_per_*: at least 1`, `storage_max_bytes: at least 1`, `max_db_jobs, min_send_rate and log_interval_secs: at least 1`, `max_db_jobs_per_prefix: at least 1` | A limit set to 0. |
| `max_response_bytes_per_ip: at least 1 MiB (one page)`, `max_response_bytes_in_flight: at least 1 MiB` | A response cap below one page. |
| `dht.public_addr: invalid address (expected ip:port)` | A DNS name, or no port. The record needs an IP address. |
| `dht.public_addr: non-routable address (allow_private_addrs = false)` | A private, loopback or reserved address. Use the public one, or set `allow_private_addrs = true` for a test. |
| `dht.public_addr: at most one address per family` | Two IPv4 or two IPv6 addresses. |
| `dht.public_addr: IPv4 written as IPv6, publish it as IPv4` | An address such as `[::ffff:203.0.113.7]`. Write `203.0.113.7`. |
| `dht.public_addr: IPv4 published without an IPv4 or [::] listen address` | Add an IPv4 or `[::]` address to `listen`. |
| `dht.public_addr: IPv6 published without an IPv6 listen address` | Add an IPv6 address, such as `[::]:4433`, to `listen`. |
| `dht.replication_bytes_per_hour: at least 1` | The replication cap is 0. |
| `dht.bootstrap: bootstrap entry without '@' (expected: identifier@ip:port)`, `invalid node identifier in the bootstrap entry`, `invalid address in the bootstrap entry (expected: ip:port)` | A malformed `bootstrap` entry. |
| `info.probe_relays: entry <i> invalid (expected identifier@host:port)` | Entry number `<i>`, counted from 0, is malformed. |
| `info.probe_relays: entry <i> listed twice`, `at most 32 entries`, `at most 4 hosts per relay identifier` | Too many or duplicate entries. |
| `info.probe_relays: entry <i> has an invalid or non-routable host (dht.allow_private_addrs = false)` | A private IP address, or a host that is not a valid name. |

## The node runs but nobody reaches it

- **`[dht] without public_addr: table disabled, plain relay` in the log.** The node is outside the hash table, and release builds of the clients will not use it. Set `[dht] public_addr`: see [Network](network.md#join-the-hash-table).
- **`table: 0 peers reached at startup`.** The node reached no other node: neither its saved peers, nor the built-in list, nor its `bootstrap` entries. Check that outgoing UDP is allowed. With `allow_private_addrs`, the built-in list is skipped: add a `bootstrap` entry.
- **Clients cannot connect.** Check that UDP (not TCP) reaches the port from outside: the router's forwarding, the host's firewall, the provider's panel, and IPv6 rules too. See [Ports and firewall](network.md#ports-and-firewall).
- **`barking node add` fails with `could not prove its identity at this address`.** The address or the identifier given to the client does not match this node, or the port is closed.
- **Many `RateLimited` or `NodeFull` refusals in the log line.** A limit is reached. See [Resources](operate.md#resources).

## Origin lookup

| Log line | Cause |
|---|---|
| `origin: lookup failed, retrying in <n> min` | Team Cymru did not answer, or the resolver failed, 3 times in a row, and the IP database built into the node does not know the operator of the address. The node retries after 1, 5, then 15 minutes, then hourly, and keeps the last origin it knew. One line right after startup is common: a resolver often fails the first query of a name. |
| `origin: Team Cymru did not answer in full, origin from the IP base or without a name, retrying in <n> min` | Cymru's first query failed and the origin comes from the IP database built into the node, or its operator name is missing. The report carries the operator number and the country, without a name. The node retries on the same schedule and fills the name in once Cymru answers. |
| `origin: system DNS configuration unreadable, no lookup` | The node could not read the system resolver configuration (`/etc/resolv.conf`). In a container on an empty base, check that Docker provides one. |

To stop the lookup, set `[info] origin_lookup = false`.

## Wake-ups

- **`wake-ups: … failed` grows in the node's log line.** The node cannot reach the push relay named by the subscriptions. If you host the node and the relay behind the same router, see [hairpin NAT](compose.md#check-that-the-node-reaches-its-relay).
- **`wake-ups: … dropped`.** The node's wake-up queue was full; it holds 10,000 wake-ups.

## Push relay

| Message | Cause and fix |
|---|---|
| `error: configuration: <file>: No such file or directory (os error 2)` | The `--config` path is wrong. |
| `error: configuration: seal_keys must hold 1 or 2 keys` | List one seal key, or two during a rotation. |
| `error: configuration: duplicate seal key id` | Two seal keys share an identifier. |
| `error: configuration: apns_environments is empty`, `error: configuration: duplicate apns_environments entry` | List `"Production"`, `"Sandbox"` or both, each once, or remove the key for the default. |
| `error: configuration: listen is empty`, `error: configuration: connection limits must be positive`, `error: configuration: log_interval_secs must be positive` | A required value is empty or 0. |
| `error: <file>: No such file or directory (os error 2)` | A key file named in the configuration is missing. |
| `error: <file> must have mode 0600 (readable by other users)` | `chmod 600` the key file, and make the service user its owner. |
| `error: APNs key unreadable` | `key_file` is not a PKCS#8 PEM `.p8` file. Download the key again from Apple. |
| `error: seal key v2 refused: generate a new v3 key` | The seal key is a raw 32-byte X25519 key from an earlier release. Create a new one with `seal-keygen`, under an identifier other than 1 or 2, ship an app build with its public key, then destroy the old file. |
| `error: node key unreadable`, `error: <file>: seal key must be BKPS3 followed by 32 bytes` | A key file is damaged or is not the right kind. Recreate it with `keygen-node` or `seal-keygen`. |
| `error: configuration: the host trust store has no root certificates, APNs TLS cannot be verified (install ca-certificates, or set SSL_CERT_FILE / SSL_CERT_DIR)` | Install the CA certificates of the system, or point the variables at a bundle. The image already holds one. |
| `error: configuration: APNs URLs must use https` | `production_url` or `sandbox_url` starts with `http://`. |
| `error: invalid listen address` | A `listen` entry is not `ip:port`. |
| `error: <file> already exists`, `error: File exists (os error 17)` | `keygen-node` or `seal-keygen` refuses to overwrite a key. Choose another `--out`. |

While running:

- **`relay unavailable: APNs failing`.** The relay's own pushes to Apple keep failing: credentials refused (a revoked `.p8`, a wrong `key_id` or `team_id`), no route to Apple, or Apple's servers failing. The `apns errors code=<n>` lines say which. The relay refuses connections until it logs `relay available again`.
- **`invalid` grows.** Tokens sealed to a key the relay no longer holds (an app build that still uses a removed seal key), or for an APNs environment missing from `apns_environments` (a development build on a production relay).
- **`unregistered` grows.** Apple says the device tokens are no longer valid, for example after the app was removed.
- **`drain timed out: in-flight pushes abandoned`.** On stop, some pushes did not finish within 10 seconds.

## Next

- [Operate](operate.md), for the log format.
- [Report a vulnerability](../security/report.md), if what you found is a security problem.
