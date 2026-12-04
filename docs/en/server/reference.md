---
title: Reference
description: Every command and option of barking-node and barking-push, their files and exit codes.
---

This page lists every command of `barking-node` and `barking-push` 0.10.0 with its synopsis and options. `<program> <command> --help` prints the same synopses; both programs also accept `--version` and `-V`.

## barking-node

### barking-node init

```text
barking-node init [--data-dir <DATA_DIR>] [--config <CONFIG>]
```

Generates the node identity (an Ed25519 key that solves a 20-bit puzzle, which takes a few seconds), writes it to `node.key` with mode `0600`, creates `node.db` with mode `0600`, and prints the identifier and the listen address. Creates the data directory with mode `0700` if it does not exist. Refuses if the directory already holds `node.key` or `node.db`. On failure, removes what it created, so it can be run again.

| Option | Description |
|---|---|
| `--data-dir <DATA_DIR>` | Data directory. Default: `data_dir` from the configuration, else `/var/lib/barking-node`. |
| `--config <CONFIG>` | Configuration file, read for `data_dir` and for the listen address it prints. |

```text
Searching for an identity (20-bit puzzle, a few seconds)…
identifier  : HJ2O4BA72MDYWEZJGM3S4HLF76NDYPWABDEEBNRBYUJ3B6PIPYQQ
address     : 127.0.0.1:47433

To publish: the identifier above and the public address (host or IP) of the server with the listen port (127.0.0.1:47433 is the configured local address).
```

### barking-node run

```text
barking-node run [--config <CONFIG>]
```

Runs the node until it receives `SIGTERM` or `SIGINT`. Reads the key and opens the database in `data_dir`; recreates an empty `node.db` (mode `0600`) if it is missing, and migrates a database of the previous schema. Logs to the error output. See [Configuration](configuration.md) and [Operate](operate.md#logs).

| Option | Description |
|---|---|
| `--config <CONFIG>` | Configuration file. Without it, every key takes its default value. |

### barking-node status

```text
barking-node status [--data-dir <DATA_DIR>]
```

Prints the identifier, the version, the packets, acknowledgements and bytes held, the size of the saved table, the number of held mailboxes the node is responsible for, and the bytes copied in the last hour. Opens the database read-only, so it can run next to `run`. See [Status](operate.md#status).

| Option | Description |
|---|---|
| `--data-dir <DATA_DIR>` | Data directory. Default: `/var/lib/barking-node`; the configuration is not read. |

### barking-node peers

```text
barking-node peers [--data-dir <DATA_DIR>]
```

Prints the active nodes of the saved table, most recently seen first: identifier, age and last contact, in hours. No address. See [Peers](operate.md#peers).

| Option | Description |
|---|---|
| `--data-dir <DATA_DIR>` | Data directory. Default: `/var/lib/barking-node`; the configuration is not read. |

## barking-push

### barking-push run

```text
barking-push run --config <CONFIG>
```

Runs the push relay until it receives `SIGTERM` or `SIGINT`, then lets the pushes in flight finish for 10 seconds at most. Checks at startup that the key files are private and that the host has root certificates. See [Push relay](push.md).

| Option | Description |
|---|---|
| `--config <CONFIG>` | Configuration file. Required. |

### barking-push keygen-seal

```text
barking-push keygen-seal --out <OUT> --id <ID>
```

Writes a new X25519 seal key (the raw 32-byte secret, mode `0600`) and prints its identifier and its public key in hexadecimal, for the app's `BARKING_RELAY_SEAL_ID` and `BARKING_RELAY_SEAL_PUBLIC`. Never overwrites a file.

| Option | Description |
|---|---|
| `--out <OUT>` | File to create. Required. |
| `--id <ID>` | Key identifier, 0 to 255, unique among the keys in `seal_keys`. Required. |

```text
id         : 1
public key : cc225f313207616a58574dead64a3455448324ea25051a07b6588b5f45013b63
```

### barking-push keygen-node

```text
barking-push keygen-node --out <OUT>
```

Writes a new relay identity (in the node key format, mode `0600`) and prints its node identifier, for the app's `BARKING_RELAY_ID` and for `[info] probe_relays` on nodes. Never overwrites a file.

| Option | Description |
|---|---|
| `--out <OUT>` | File to create. Required. |

```text
Searching for an identity (20-bit puzzle, a few seconds)...
node id : 5KY5TGUMOMQSVLXFYOG547LQUH3LQZYSCGEZQMHKBYGKAL7NL73Q
```

## Files

| Program | File | Content |
|---|---|---|
| `barking-node` | `<data_dir>/node.key` | Node secret key, base32 text, mode `0600`. |
| `barking-node` | `<data_dir>/node.db` | SQLite database, mode `0600`. |
| `barking-node` | `/etc/barking-node.toml` | Configuration, by convention ([example](../../deploy/barking-node.toml)). |
| `barking-push` | `node_key_file` | Relay identity, base32 text, mode `0600`. |
| `barking-push` | `seal_keys` files | Raw 32-byte X25519 secrets, mode `0600`. |
| `barking-push` | `[apns] key_file` | APNs authentication key, mode `0600`. |
| `barking-push` | `/etc/barking-push/barking-push.toml` | Configuration, by convention ([example](../../deploy/barking-push.toml.example)). |

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success, or a clean stop after a signal. |
| `1` | Error. One line starting with `error:` on the error output. |
| `2` | Invalid command line (unknown option, missing value). |
