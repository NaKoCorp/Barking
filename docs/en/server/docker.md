---
title: Docker
description: Run a Barking relay node from the published container image, with a volume for its key and database and a configuration file.
---

Each release publishes a container image of `barking-node`. This page runs a node from it on a Linux server with Docker Engine. To run a node and the push relay together, or on a Mac, see [Docker Compose](compose.md).

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Your relay will see the IP addresses of the clients that connect to it. See [Security](../security/index.md).

## Run a node

1. **Create the identity.** `init` generates the node key and the database in a named volume, and prints the node identifier:

   ```sh
   docker run --rm -v barking-node:/var/lib/barking-node ghcr.io/nakocorp/barking-node:<version> init
   ```

   The identity must solve a small puzzle (20 bits), which takes a few seconds. Note the identifier: clients need it, with your public address, to add your node.

2. **Write a configuration file.** Without one, the node runs with the defaults: it listens on `[::]:4433` and stays a plain relay, outside the hash table. To join the table, give it your server's public address:

   ```toml
   listen = ["[::]:4433"]
   data_dir = "/var/lib/barking-node"

   [dht]
   public_addr = ["203.0.113.7:4433"]
   ```

   Replace the example address with yours. Every key is described in [Configuration](configuration.md); the full example is [`docs/deploy/barking-node.toml`](../../deploy/barking-node.toml).

3. **Start the node.** Mount the configuration read-only and pass it to `run`:

   ```sh
   docker run -d --name barking-node --restart unless-stopped \
     -v barking-node:/var/lib/barking-node \
     -v ./barking-node.toml:/etc/barking-node.toml:ro \
     -p 4433:4433/udp \
     ghcr.io/nakocorp/barking-node:<version> run --config /etc/barking-node.toml
   ```

4. **Check it.** The log starts with `node <identifier> started`, then one line of counters per minute:

   ```sh
   docker logs barking-node
   docker exec barking-node /barking-node status
   ```

   `status` reads the database without changing it; see [Operate](operate.md#status) for what it prints.

5. **Open the firewall.** Clients and other nodes reach the node on UDP 4433. See [Network](network.md#ports-and-firewall).

## The images

| Image | Content |
|---|---|
| `ghcr.io/nakocorp/barking-node` | The static `barking-node` binary of the release. |
| `ghcr.io/nakocorp/barking-push` | The static `barking-push` binary and a CA bundle, for the [push relay](push.md). |

Both are built for `linux/amd64` and `linux/arm64`, with the tags `X.Y.Z`, `X.Y` and `latest`; a pre-release (`X.Y.Z-rc.N`) only has its exact tag. An image holds the binary alone on an empty base (no shell, no libc, no package manager) and runs as the unprivileged user `65532`. The published versions are listed on the [releases page](https://github.com/NaKoCorp/Barking/releases).

To check that an image was built by the release workflow, and to run it by digest rather than by tag, see [Verify a release](../security/verify.md#container-images).

## Harden the container

The image needs no capability and writes only to its data volume. [`deploy/compose.yaml`](../../../deploy/compose.yaml) runs it with a read-only root filesystem, no capabilities, no privilege escalation and a `tmpfs` on `/tmp`. The same options for `docker run`:

```sh
docker run -d --name barking-node --restart unless-stopped \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
  -v barking-node:/var/lib/barking-node \
  -v ./barking-node.toml:/etc/barking-node.toml:ro \
  -p 4433:4433/udp \
  ghcr.io/nakocorp/barking-node:<version> run --config /etc/barking-node.toml
```

On a host that runs for months, cap the size of the container logs too (Compose uses 3 files of 10 MB).

## IPv6

`[::]` accepts IPv4 as well on Linux when `net.ipv6.bindv6only=0`, the usual setting. For Docker to publish the port on the host's IPv6 and keep the peers' source addresses, the container network needs IPv6. Plain `docker run` uses the default bridge, which has no IPv6 unless you enable `"ipv6": true` (and, before Engine 27, `"ip6tables": true`) in `/etc/docker/daemon.json`. Otherwise create a network with `docker network create --ipv6 barking` and add `--network barking` to the commands above. [Docker Compose](compose.md#ipv6-server) sets this up for you.

## Build the image yourself

[`docker/node.Dockerfile`](../../../docker/node.Dockerfile) takes a release directory (the binaries and their `SHA256SUMS`) as its build context, checks the binary of the target architecture against `SHA256SUMS`, and copies it onto an empty base:

```sh
docker build -f docker/node.Dockerfile --build-arg VERSION=<version> -t barking-node dist
```

Verify the release files first with `scripts/verify-release.sh`, as described in [Verify a release](../security/verify.md). For both architectures at once, the release directory holds both binaries:

```sh
docker buildx build --platform linux/amd64,linux/arm64 -f docker/node.Dockerfile \
  --build-arg VERSION=<version> dist
```

[`docker/push.Dockerfile`](../../../docker/push.Dockerfile) does the same for `barking-push`, with a pinned CA bundle taken from the `apk` named context:

```sh
docker build -f docker/push.Dockerfile --build-context apk=docker/apk \
  --build-arg VERSION=<version> -t barking-push dist
```

## Upgrade

The key and the database live in the volume, so a new container keeps the node's identity:

```sh
docker pull ghcr.io/nakocorp/barking-node:<new-version>
docker stop barking-node && docker rm barking-node
```

Then start it again as in step 3, with the new version. A database of the previous schema is migrated when the node starts. See [Operate](operate.md#upgrade).

## Next

- [Network](network.md), to join the hash table and appear on the map.
- [Operate](operate.md), for day-to-day checks.
