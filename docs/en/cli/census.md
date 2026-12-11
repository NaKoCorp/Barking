---
title: Network census
description: List the relay nodes that answer on the network with barking census, as JSON that holds no address and needs no identity.
---

`barking census` walks the relay network from a few seed nodes and writes the public list of the nodes that answered, as JSON. It feeds the public map of the network. It needs no identity and opens no data directory.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

## Run a census

The seeds come from the `BARKING_SEEDS` environment variable: entries `<identifier>@<ip:port>`, separated by spaces, commas or newlines.

```sh
export BARKING_SEEDS="<identifier>@203.0.113.7:4433"
barking census --out census.json
```

The command asks each seed for the nodes it knows, then each of those, and so on, then asks every node found for its public report. On the error output, it ends with a count:

```text
Census: 1 nodes answered, 0 did not
```

| Option | Default | What it does |
|---|---|---|
| `--out <file>` | standard output | Where to write the JSON. |
| `--deadline <secs>` | `600` | Overall time limit, in seconds. |
| `--ipdb <file>` | none | An IP base (`ipdb.bin`, built by `scripts/build-ipdb.sh`) to place each node by the address it answered on. |

The walk keeps at most 512 node identifiers, and stops at the deadline. Either way, `truncated` tells you whether it stopped early.

## What the JSON holds

A census of a single test relay:

<!-- x-release-please-start-version -->
```json
{
  "schema": 1,
  "generated_at": 1796343146,
  "ipdb": null,
  "truncated": false,
  "unreachable": 0,
  "nodes": [
    {
      "id": "DY7GVYJ2",
      "in_table": false,
      "country": null,
      "ip_country": null,
      "asn": null,
      "as_name": null,
      "origin": "unverifiable",
      "software": "0.13.1",
      "protocol": 6,
      "uptime_secs": 0,
      "storage": "low",
      "wake": "low"
    }
  ]
}
```
<!-- x-release-please-end -->

| Field | Meaning |
|---|---|
| `schema` | Version of this layout (1). |
| `generated_at` | When the census ran, in Unix seconds. |
| `ipdb` | Month of the IP base used, or `null` without one. |
| `truncated` | The walk stopped early (node cap or deadline). |
| `unreachable` | Nodes found but not answering: counted, not listed. |
| `id` | The first 8 characters of the node identifier. |
| `in_table` | Another node of the table lists it. |
| `country` | The country the node declares, otherwise the one the IP base gives. |
| `ip_country`, `asn` | What the IP base says about the address the node answered on. `asn` falls back to what the node declares. |
| `as_name` | The network operator's name, when the node declares one that matches `asn`. |
| `origin` | `matches`, `mismatch` or `unverifiable`: whether the declared origin agrees with the IP base. |
| `software`, `protocol`, `uptime_secs` | Version, protocol version and uptime the node reports. |
| `storage`, `wake` | How full its message storage and its table of wake-up subscriptions are: `low`, `medium`, `high` or `full`. `wake` is `null` for a node that takes no subscriptions. |

## What it never writes

The output never holds an IP address, not even in an error message. Seeds stay private too: an unreadable entry is reported by its position (`BARKING_SEEDS: entry 2 is not <id>@<ip:port>`), never by its content. Addresses stay in memory, only to look them up in the IP base.

The census still connects to every node it finds, from your IP address, as any client would.

## Errors

| Message | Cause |
|---|---|
| `BARKING_SEEDS is empty: give at least one <id>@<ip:port>` | The variable is missing or empty. |
| `BARKING_SEEDS: entry <n> is not <id>@<ip:port>` | An entry does not parse. |
| `Unreadable IP base: <reason>` | The `--ipdb` file is not a valid base. |

Like the rest of the client, a release build skips nodes on private addresses. See [Relay nodes](nodes.md#testing-with-a-local-relay).

## Next

- [Reference](reference.md#barking-census) for the synopsis.
- [Relay nodes](nodes.md), to add one of these nodes to your client.
