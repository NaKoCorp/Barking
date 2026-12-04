---
title: systemd
description: Install the barking-node binary as a hardened systemd service, with its own user, data directory and configuration, and check the result.
---

This page installs the static `barking-node` binary of a release as a systemd service on Linux, without Docker. The unit is [`docs/deploy/barking-node.service`](../../deploy/barking-node.service), and the configuration it uses is [`docs/deploy/barking-node.toml`](../../deploy/barking-node.toml).

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Your relay will see the IP addresses of the clients that connect to it. See [Security](../security/index.md).

## Before you start

- **A verified binary.** Download `barking-node-<version>-x86_64-unknown-linux-musl` (or `aarch64-…`) and `SHA256SUMS` from the [releases page](https://github.com/NaKoCorp/Barking/releases), and verify them as described in [Verify a release](../security/verify.md). The binary is static: it needs no library from the host.
- **The two files of `docs/deploy`.** [`barking-node.service`](../../deploy/barking-node.service) and [`barking-node.toml`](../../deploy/barking-node.toml).

## Install

1. **Create the service user.** A system account with no shell, whose home is the data directory:

   ```sh
   useradd --system --home-dir /var/lib/barking-node --shell /usr/sbin/nologin barking-node
   ```

2. **Install the binary.**

   ```sh
   install -m 0755 barking-node /usr/local/bin/barking-node
   ```

3. **Create the data directory.** Only the service user can enter it:

   ```sh
   install -d -m 0700 -o barking-node -g barking-node /var/lib/barking-node
   ```

4. **Install the configuration.** Edit it first: at least `[dht] public_addr`, to join the hash table (see [Network](network.md)).

   ```sh
   install -m 0644 barking-node.toml /etc/barking-node.toml
   ```

5. **Create the identity.** As the service user, so that the key and the database belong to it:

   ```sh
   sudo -u barking-node barking-node init --data-dir /var/lib/barking-node
   ```

   `init` prints the node identifier and the local listen address. Publish the identifier with the server's public IP and the listen port.

6. **Install and start the unit.**

   ```sh
   install -m 0644 barking-node.service /etc/systemd/system/
   systemctl daemon-reload && systemctl enable --now barking-node
   ```

## Check the installation

On the first deployment on a host, before you announce the node:

```sh
systemd-analyze verify /etc/systemd/system/barking-node.service
```

No output: no unknown directive, and `ExecStart` was found.

```sh
systemd-analyze security barking-node.service
```

The overall exposure should be well below 5.0 (MEDIUM). Review any directive reported as weaker than in the provided unit.

```sh
systemctl start barking-node && journalctl -u barking-node -n 20
```

The log shows `node <identifier> started`, then the periodic counters, and no restart loop.

```sh
stat -c '%a %U' /var/lib/barking-node /var/lib/barking-node/node.key /var/lib/barking-node/node.db
```

Expected: `700`, `600` and `600`, all owned by `barking-node`.

## What the unit does

The service runs `barking-node run --config /etc/barking-node.toml` as `barking-node`, restarts it 5 seconds after a failure, and confines it:

- **Writable paths.** Only `/var/lib/barking-node` (`StateDirectory`, mode `0700`). The rest of the system is read-only (`ProtectSystem=strict`), home directories are hidden, `/tmp` is private.
- **No privileges.** No capability at all (`CapabilityBoundingSet=` is empty) and `NoNewPrivileges`. Port 4433 is above 1024, so none is needed.
- **Network families.** `AF_INET`, `AF_INET6`, and `AF_UNIX`, which the async runtime's signal handling needs at startup.
- **Kernel and process isolation.** Kernel tunables, modules, logs and the clock are protected, other processes are invisible, namespaces and realtime scheduling are refused, and writable memory cannot be made executable.
- **Files.** `UMask=0077`, so everything the node creates is private; `LimitNOFILE=4096`.

Two lines are commented out:

- `SystemCallFilter=@system-service`: test it on a real machine before you enable it, since a missing system call kills the process.
- `MemoryMax=512M`: a memory cap for small devices such as a Raspberry Pi. See [Operate](operate.md#resources).

## The push relay

[`barking-push.service`](../../deploy/barking-push.service) installs the push relay the same way: a `barking-push` user, keys in `/etc/barking-push`, and a unit that writes nothing at all. The steps are in [Push relay](push.md#run-the-relay-with-systemd).

If the node and the push relay run on the same host, give them different ports: both examples listen on 4433. Compose uses 4434 for the relay.

## Next

- [Configuration](configuration.md), for every key of `/etc/barking-node.toml`.
- [Operate](operate.md), for status, logs and upgrades.
