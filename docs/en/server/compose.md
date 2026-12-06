---
title: Docker Compose
description: Set up a Barking node, or a node and the push relay, with Docker Compose and scripts/stack-init.sh, on a Linux server or a Mac.
---

[`deploy/compose.yaml`](../../../deploy/compose.yaml) runs a `barking-node` and, behind the `relay` profile, the `barking-push` relay that wakes iPhones through Apple's push service (APNs). [`scripts/stack-init.sh`](../../../scripts/stack-init.sh) prepares everything once: configuration, images, keys.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Your relay will see the IP addresses of the clients that connect to it. See [Security](../security/index.md).

- **Anyone can run a node.** Wake-ups need no setting on the node: the iPhone app tells each node which push relay to call.
- **The push relay is for whoever builds the iOS app.** Its identity and seal key are built into the app, so it only serves the builds that carry them. NaKoCorp runs the node and the relay for its own builds.

Both must be reachable from the internet: release builds of the app and of the command-line client refuse private addresses.

These steps work on a Mac with Docker Desktop (IPv4) and on a Linux server with Docker Engine (IPv4, IPv6 or both, see [IPv6 server](#ipv6-server)). For a host without Docker, see [systemd](systemd.md).

## Get a verified release

The images are built from the static binaries of a release, and each binary is checked against `SHA256SUMS` during the build.

1. **Download the release files.** `barking-node-…`, `barking-push-…` if you run the relay, and `SHA256SUMS`, into `dist/` at the root of your clone. Take the `aarch64` binaries on Apple silicon and the `x86_64` ones on Intel.
2. **Verify them** with `scripts/verify-release.sh`, as described in [Verify a release](../security/verify.md).

You can also build the binaries yourself with `scripts/repro-build.sh --target aarch64-unknown-linux-musl`.

## Run a node

```sh
scripts/stack-init.sh --version <version> --public-addr <public-ipv4>:4433
docker compose -f deploy/compose.yaml up -d
docker compose -f deploy/compose.yaml exec node /barking-node status
```

`stack-init.sh`:

1. writes `deploy/.env` and `deploy/config/barking-node.toml`;
2. builds the image;
3. creates the node key in the `barking_node-data` volume;
4. prints the identifier and the address to publish.

`--public-addr` is the public address of the server: `IPV4:PORT`, `[IPV6]:PORT`, or one of each (pass the option twice). The node publishes it in its signed record, so it cannot be a DNS name. The script refuses a private, local or reserved address, as the node does.

The script refuses to run twice. Without `--relay`, `--force` stops the node and deletes its volume, and with it the node's key and stored packets; a running relay is left alone. If a run fails, the script removes the configuration and the volumes it created, so you can run it again without `--force`.

The node container runs with a read-only root filesystem, no capabilities and `restart: unless-stopped`, and its logs are capped at 3 files of 10 MB.

## Run a node and the push relay

You need the APNs authentication key (`.p8`) of the app, its key identifier and the Apple team identifier. Keep the key outside the repository, for example in `~/.apple/`.

```sh
scripts/stack-init.sh --version <version> --public-addr <public-ipv4>:4433 \
  --relay --relay-host relay.example.org \
  --apns-key ~/.apple/AuthKey_FGHIJ67890.p8 --team-id ABCDE12345 --key-id FGHIJ67890
docker compose -f deploy/compose.yaml --profile relay up -d
```

`--topic` sets the app's bundle identifier if it is not the default `com.nakocorp.barking`. The relay's key, its seal key and a copy of the `.p8` live in the `barking_relay-secrets` volume, owned by the container user with mode `0600`. The relay listens on UDP 4434.

The script ends with five lines to put in `apple/Local.xcconfig`:

```text
BARKING_RELAY_HOST = relay.example.org
BARKING_RELAY_PORT = 4434
BARKING_RELAY_ID = …
BARKING_RELAY_SEAL_ID = 3
BARKING_RELAY_SEAL_PUBLIC = …
```

The seal key is a hybrid X25519 and ML-KEM-768 key, under identifier 3, and its public key is 2,432 hexadecimal characters long. These values are built into the app: changing the host, the relay key or the seal key requires a new build. Prefer a stable DNS name (dynamic DNS for a home connection) to an IP address. See [Push relay](push.md#the-app-side).

It also writes `[info] probe_relays` for this relay into the node configuration it creates, so the node reports the state of the link to it; when it keeps an existing node configuration, it prints the line to add instead. A node that is already running keeps its key when you add `--relay` later.

> [!WARNING]
> `--relay --force` stops the whole stack and deletes both volumes. The relay then gets a new identity and a new seal key, and every installed build stops receiving wake-ups until a new build carries the new `Local.xcconfig` values. Only use it to start over.

## Hosting on a Mac

- **Router.** Forward UDP 4433 (node) and, for the relay, UDP 4434 to the Mac. Give the Mac a fixed address on the local network (DHCP reservation).
- **Public address.** A fixed IP is best. With a dynamic one, give the relay a dynamic DNS name (`--relay-host`): nodes resolve it at each wake-up. The node's own `public_addr` is an IP: when it changes, edit it in `deploy/config/barking-node.toml` and run `docker compose -f deploy/compose.yaml up -d --force-recreate node`. A plain `restart` can keep the old file, since editors often replace it. Do not use `--force`, which deletes the keys.
- **Always on.** Prevent sleep (System Settings › Energy, or `sudo pmset -a sleep 0`), start Docker Desktop at login, and keep the services' `restart: unless-stopped`.
- **Docker Desktop hides client addresses.** Published ports go through Docker Desktop's proxy, so the containers likely see every peer coming from the same internal address. The node's per-address limits (`max_connections_per_ip`, 8 by default) then apply to all peers together, and the node does not learn the peers that connect to it. The relay's per-address limits behave the same way. This is fine for a test with a few devices; a node meant to serve the public network belongs on Linux with Docker Engine, where peer addresses are preserved. To check on your Mac: run `docker run --rm -p 5000:5000/udp alpine nc -ulv -p 5000`, send a datagram from an outside host, and look at the source address it prints.
- **Logs and state.** `docker compose -f deploy/compose.yaml logs -f relay`, `docker compose -f deploy/compose.yaml exec node /barking-node status`.

## IPv6 server

On a Linux server with a public IPv6 address, the node and the relay can be reached over IPv6, alone or next to IPv4:

```sh
scripts/stack-init.sh --version <version> --public-addr 203.0.113.7:4433 --public-addr '[2001:db8:1::7]:4433'
```

Replace the example addresses with yours: the script refuses documentation ranges. Given an IPv6 address, the script sets `BARKING_IPV6=true` in `deploy/.env`, so the Compose network gets IPv6, and makes both services listen on `[::]`, which also accepts IPv4. Docker Engine then publishes the ports on the host's IPv6 and keeps the peers' source addresses.

- **Docker Engine 27 or later.** It gives IPv6 networks an address range by itself and filters them with ip6tables. With an older engine, enable `"ipv6": true` and `"ip6tables": true` in `/etc/docker/daemon.json`, then restart Docker.
- **Firewall.** IPv6 has no port forwarding, but the provider's or the host's firewall usually blocks inbound traffic. Open UDP 4433 (node) and 4434 (relay) for IPv6, for example with `ufw allow 4433/udp` and `ufw allow 4434/udp`, and in the provider's panel.
- **Stable address.** Publish the server's fixed address, not a temporary (privacy) one. If the provider changes the prefix, update `public_addr` as in [Hosting on a Mac](#hosting-on-a-mac).
- **Relay host.** `--relay-host` accepts a DNS name, an IPv4 address or an IPv6 address in brackets. A DNS name with A and AAAA records is best: nodes on either family can reach the relay, and the address can change without a new app build.
- **On a Mac,** Docker Desktop's IPv6 publishing is not guaranteed. Prefer IPv4 there.

## Check that the node reaches its relay

A node only dials public relay addresses. On a machine that hosts both, the node reaches its own relay through the router's public address, which only works if the router supports hairpin NAT (also called NAT loopback).

1. **Start the stack** with the `relay` profile.
2. **Subscribe a phone.** On an iPhone running a build with your `Local.xcconfig` values, open the app once.
3. **Send a message from outside.** From a network outside your home (a phone hotspot), send a message to that account with the `barking` command-line client.
4. **Watch the relay.** `docker compose -f deploy/compose.yaml logs -f relay`: its periodic `relay stats` line must count the wake-up (`wakes_in`, `sent`), and the iPhone must show a notification with the app closed.

If the node counts failed wake-ups while the relay is reachable from outside, the router does not loop back. Enable NAT loopback in its settings if it has the option. No workaround is provided here.

## Update

1. **Get the new release.** Verify it and put it in `dist/`.
2. **Set the version.** Change `BARKING_VERSION` in `deploy/.env`.
3. **Rebuild and restart.**

   ```sh
   docker compose -f deploy/compose.yaml up -d --build
   ```

   Add `--profile relay` if you run the relay. The volumes, and therefore the keys, are kept.

> [!IMPORTANT]
> Releases with post-quantum transport do not talk to earlier ones: update every node, the relay and the app together. A relay set up by an earlier release has an X25519 seal key (`seal1.key`) that it now refuses at startup: create a new key with `seal-keygen` under identifier 3, list it in `deploy/config/barking-push.toml` in place of the old one, ship an app build with its public key, then destroy the old file. See [Rotate the seal key](push.md#rotate-the-seal-key).

## Next

- [Push relay](push.md): seal key rotation, replicas, what the relay and Apple see.
- [Operate](operate.md): status, logs, backups.
