---
title: Push relay
description: What barking-push does, how nodes reach it, what it and Apple can see, and how to configure, run, rotate and replicate it.
---

`barking-push` wakes iPhones through Apple's push service (APNs) when a message waits for them. It is a separate program from the node, and a stateless one: it stores nothing and keeps only counters in memory. You need it only if you build the iPhone app yourself, because the app's push relay is fixed when the app is built.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Relays can see the IP addresses of the clients that connect to them, and the push relay sees the push token of each device it wakes. See [Security](../security/index.md#the-push-path-iphone).

## How a wake-up travels

<!-- figure: wake-path -->

1. **The app subscribes.** It seals its APNs device token to the push relay's public seal key, and leaves the sealed token on the node that holds its mailbox, with the push relay's identifier and address. The node cannot open the token.
2. **A message arrives.** When a packet lands in a subscribed mailbox, the node connects to the push relay named in the subscription and hands over the sealed token, at most once a minute per subscription.
3. **The push relay opens it.** With its seal key it reads the device token, the APNs environment (production or sandbox), an expiry day and the reason: a message, or a delivery receipt.
4. **Apple wakes the phone.** The push relay sends APNs an alert for a message (the text is a fixed string that the app localizes) or a silent background push for a receipt. APNs drops it if the phone stays offline for an hour.
5. **The phone fetches.** The app fetches and decrypts the packet from the relays itself. The notification carries no content.

The node always gets the same answer, `Ok`, whatever happens to the push: it learns nothing about the device.

## What each party sees

- **The node** sees a sealed token and the push relay to call. It learns no device token.
- **The push relay** sees the device token, the environment, the reason (message or receipt), when each wake-up happens, and the IP address of the node that sends it. It does not see the mailbox or any packet. It writes no address, token or mailbox to its logs, and stores nothing.
- **Apple** sees that a device of the app is woken, and when, and the push relay's address and credentials. It sees no content.

As with relays, you cannot check what someone else's push relay runs.

## How nodes reach the push relay

There is nothing to configure on a node for wake-ups: each subscription names its push relay, as `identifier@host:port`. The node:

- resolves a DNS name at each wake-up, so the relay's address can change behind a stable name;
- dials only public addresses, unless its `[dht] allow_private_addrs` is on;
- checks the relay's identity against the identifier, as clients do with nodes;
- tries the next address of the name when a relay refuses or does not answer.

A node operator can turn wake-ups off with `[wake] enabled = false`, and can list push relays in `[info] probe_relays` to report the state of their link. See [Configuration](configuration.md#wake).

## The app side

The push relay is fixed when the iPhone app is built, by five values in `apple/Local.xcconfig` (see [`apple/Local.xcconfig.example`](../../../apple/Local.xcconfig.example)):

```text
BARKING_RELAY_HOST = relay.example.org
BARKING_RELAY_PORT = 4434
BARKING_RELAY_ID = <52-character base32 node identifier>
BARKING_RELAY_SEAL_ID = 1
BARKING_RELAY_SEAL_PUBLIC = <64 hex characters>
```

Without them, push stays off in that build. `BARKING_RELAY_ID` is what `barking-push keygen-node` prints; `BARKING_RELAY_SEAL_ID` and `BARKING_RELAY_SEAL_PUBLIC` are what `barking-push keygen-seal` prints. Changing the host, the relay key or the seal key needs a new build of the app, so prefer a stable DNS name to an IP address.

## Run the relay with Docker Compose

`scripts/stack-init.sh --relay` creates the keys, writes the configuration and prints the `Local.xcconfig` lines. See [Docker Compose](compose.md#run-a-node-and-the-push-relay).

## Run the relay with systemd

You need the static `barking-push` binary of a verified release, the APNs authentication key (`.p8`) of the app with its key identifier, and the Apple team identifier. The unit is [`docs/deploy/barking-push.service`](../../deploy/barking-push.service); the configuration example is [`docs/deploy/barking-push.toml.example`](../../deploy/barking-push.toml.example).

1. **Create the user and install the binary.**

   ```sh
   useradd --system --home-dir /var/lib/barking-push --shell /usr/sbin/nologin barking-push
   install -m 0755 barking-push /usr/local/bin/barking-push
   install -d -m 0750 -o root -g barking-push /etc/barking-push
   ```

2. **Create the relay identity.** It prints the node identifier to put in `BARKING_RELAY_ID`:

   ```sh
   barking-push keygen-node --out /etc/barking-push/node.key
   ```

   ```text
   Searching for an identity (20-bit puzzle, a few seconds)...
   node id : 5KY5TGUMOMQSVLXFYOG547LQUH3LQZYSCGEZQMHKBYGKAL7NL73Q
   ```

3. **Create the seal key.** It prints the key's identifier and its public half, for `BARKING_RELAY_SEAL_ID` and `BARKING_RELAY_SEAL_PUBLIC`:

   ```sh
   barking-push keygen-seal --out /etc/barking-push/seal1.key --id 1
   ```

   ```text
   id         : 1
   public key : cc225f313207616a58574dead64a3455448324ea25051a07b6588b5f45013b63
   ```

4. **Install the APNs key and hand the secrets to the service user.**

   ```sh
   install -m 0600 AuthKey_XXXXXXXXXX.p8 /etc/barking-push/apns.p8
   chown barking-push /etc/barking-push/*.key /etc/barking-push/apns.p8
   ```

5. **Install the configuration.** Copy the example to `/etc/barking-push/barking-push.toml` and fill in `[apns]`. If a node runs on the same host, change `listen` to another port, such as 4434.

   ```sh
   install -m 0644 barking-push.toml /etc/barking-push/barking-push.toml
   ```

6. **Install and start the unit.**

   ```sh
   install -m 0644 barking-push.service /etc/systemd/system/
   systemctl daemon-reload && systemctl enable --now barking-push
   ```

The host needs a root certificate store (Debian and Ubuntu: `apt install ca-certificates`), or `SSL_CERT_FILE` or `SSL_CERT_DIR` set with `Environment=` in the unit: the relay verifies Apple's TLS certificate against it and refuses to start without one.

To check the installation: `systemd-analyze verify` prints nothing, `systemd-analyze security barking-push.service` reports an exposure well below 5.0, `journalctl -u barking-push -n 20` shows `relay <identifier> started` then the periodic counters, and `stat -c '%a %U' /etc/barking-push/*.key /etc/barking-push/apns.p8` shows `600` and `barking-push` for each file. The unit lets the relay write nowhere: it reads its keys from `/etc` and keeps nothing.

## Configuration

`barking-push run --config <file>` reads a TOML file. An unknown key stops the relay at startup. Every key file must be a regular file with mode `0600` (no access for the group or others), or the relay refuses to start.

## Top level

Keys before any table.

| Key | Default | What it sets |
|---|---|---|
| `listen` | `["[::]:4433"]` | UDP addresses for QUIC, as `ip:port` (no name resolution). `[::]` also accepts IPv4 on Linux when `net.ipv6.bindv6only=0`; otherwise list both families. Compose uses 4434. |
| `node_key_file` | required | The relay's Ed25519 identity, in the node key format, created by `barking-push keygen-node`. |
| `seal_keys` | required | The X25519 keys that clients seal tokens to: one, or two during a rotation (the new one and the previous one), as `{ id = <n>, file = "<path>" }`. Each file holds the raw 32-byte secret, created by `barking-push keygen-seal`. Identifiers must be distinct. |
| `max_connections` | `10000` | Simultaneous QUIC connections, all peers together. |
| `max_connections_per_ip` | `16` | Simultaneous connections per IPv4 address, or per IPv6 /64. |
| `log_interval_secs` | `60` | Seconds between two counter lines in the log. |

## [apns]

| Key | Default | What it sets |
|---|---|---|
| `team_id` | required | The Apple developer team identifier (the JWT `iss`). |
| `key_id` | required | The identifier of the APNs authentication key (the JWT `kid`). |
| `topic` | required | The app's bundle identifier (`apns-topic`). |
| `key_file` | required | The APNs authentication key downloaded from Apple (`.p8`, PKCS#8 PEM), mode `0600`. |
| `production_url` | `https://api.push.apple.com` | APNs production endpoint. HTTPS only; change it for tests only. |
| `sandbox_url` | `https://api.sandbox.push.apple.com` | APNs sandbox endpoint, used for development builds of the app. HTTPS only. |

## Limits and availability

- **Per device.** At most 6 pushes in a row, then 1 every 10 seconds, and 60 in any rolling hour. The relay keys this count on a hash of the device token, never the token itself, in memory only.
- **Per sending address.** The nodes behind one IPv4 address or IPv6 /64 may hand in 400 sealed tokens in a row, then 200 per second; beyond that, tokens are dropped unopened.
- **In flight.** At most 256 pushes to Apple at once; a push that takes more than 30 seconds counts as failed.
- **Stepping aside.** After 5 failures in a row that are the relay's own (no answer, credentials refused, an APNs server error), or such failures for a minute, the relay refuses new connections and logs `relay unavailable: APNs failing`. Nodes then try another address of the name. It checks APNs every 30 seconds and logs `relay available again` once Apple accepts its requests. Errors about a device token do not count.
- **Stopping.** On stop, the relay refuses new connections and lets the pushes in flight finish, for 10 seconds at most.

## Logs

The relay logs its counters every `log_interval_secs`. A relay that starts and stops with no traffic:

```text
 INFO barking_push: relay 5KY5TGUMOMQSVLXFYOG547LQUH3LQZYSCGEZQMHKBYGKAL7NL73Q started
 INFO barking_push::stats: relay stats available=true wakes_in=0 over_budget=0 invalid=0 expired=0 limited=0 shed=0 sent=0 unregistered=0 failed=0 refused_unavailable=0
 INFO barking_push::server: stopping: draining in-flight pushes
 INFO barking_push::stats: relay stats available=true wakes_in=0 over_budget=0 invalid=0 expired=0 limited=0 shed=0 sent=0 unregistered=0 failed=0 refused_unavailable=0
 INFO barking_push: relay stopped
```

| Counter | Meaning |
|---|---|
| `available` | `false` while the relay steps aside. |
| `wakes_in` | Sealed tokens received from nodes. |
| `over_budget` | Dropped unopened: the sending address exceeded its budget. |
| `invalid` | Did not open: garbage, or sealed to a key the relay does not hold. |
| `expired` | Opened, but past their expiry day. |
| `limited` | Dropped by the per-device limit. |
| `shed` | Dropped because 256 pushes were already in flight. |
| `sent` | Accepted by Apple. |
| `unregistered` | Apple says the device token is no longer valid. |
| `failed` | Other failures. |
| `refused_unavailable` | Refused unopened while the relay stepped aside. |

When pushes fail, extra lines count Apple's answers by HTTP status, such as `apns errors code=403 count=2`. No line holds an address, a token or a mailbox.

## Rotate the seal key

Not automated. With two keys listed, the relay opens tokens sealed to either.

1. **Create the new key.** `barking-push keygen-seal --out /etc/barking-push/seal2.key --id 2` (with Compose: `docker compose -f deploy/compose.yaml --profile relay run --rm --entrypoint /barking-push relay keygen-seal --out /var/lib/barking-push/seal2.key --id 2`).
2. **List both keys** in `seal_keys` and restart the relay.
3. **Ship an app build** with the new `BARKING_RELAY_SEAL_ID` and `BARKING_RELAY_SEAL_PUBLIC`.
4. **Remove the old key** once the builds that carry it have expired.

## Replicas

The push relay can run on several servers behind one DNS name. Every replica has the same relay identity and seal keys, so the app needs no change; each has its own node and its own APNs key. Nodes fail over from one address of the name to the next, and a replica that steps aside or stops refuses connections, so nodes move on.

### Add a replica

The new server needs Docker Engine, a user in the `docker` group that you reach with `ssh` without a password prompt, and neither a relay nor a node yet. Create a new APNs key for it in the Apple developer account. From your clone, with the verified release in `dist/`:

```sh
scripts/relay-replica.sh --from relay1 --to relay2 \
  --public-addr <public-ipv4>:4433 --public-addr '[<public-ipv6>]:4433' \
  --apns-key ~/.apple/AuthKey_KLMNO12345.p8 --team-id ABCDE12345 --key-id KLMNO12345 \
  --version <version>
```

`--from` and `--to` are ssh destinations (`user@host` or a `~/.ssh/config` alias); both servers hold the deployment in `~/barking`. `--key-id` is the identifier of this replica's APNs key. The script:

1. checks the release for the target's architecture, the source's relay keys, and that the target has neither `barking_relay-secrets` nor `barking_node-data`; it changes nothing if a check fails;
2. copies `deploy/compose.yaml`, `docker/` and the release to `~/barking` on the target, and writes `deploy/.env` and both configuration files there;
3. builds the images and creates a new node identity;
4. streams `node.key` and the `seal*.key` files from the source's volume to the target's, without touching your machine's disk, then checks that they have the same SHA-256 on both servers (only the sums travel);
5. installs the APNs key, starts the node and the relay, and waits for the target relay to log its identity.

The source is only read: its relay keeps running. If a step fails after the checks, the script removes what it created on the target; if that fails too, it prints the commands to run there by hand. It ends with the DNS records to add. Add them once the relay runs, keep them DNS only (not proxied) with a TTL of 60 seconds, and open UDP 4434 (relay) and 4433 (node) inbound on every replica.

### Update without downtime

Put the verified release in `~/barking/dist` on the server and set `BARKING_VERSION` in `~/barking/deploy/.env`. Then, one replica at a time:

1. **Take it out of the name.** Remove its A and AAAA records and wait for the TTL (60 seconds).
2. **Update it.** `docker compose -f ~/barking/deploy/compose.yaml --profile relay up -d --build`. The relay finishes its pushes in flight before it stops.
3. **Check the log.** `docker compose -f ~/barking/deploy/compose.yaml --profile relay logs relay` must show `relay … started` with the same identifier, then `relay stats` lines with `available=true`.
4. **Put the records back.**

Update your nodes first, then the relays, one replica after the other.

### Remove a replica

1. **Take it out of the name.** Remove its records and wait for the TTL.
2. **Stop the relay container only.** The server's node keeps running:

   ```sh
   docker compose -f ~/barking/deploy/compose.yaml --profile relay stop relay
   docker compose -f ~/barking/deploy/compose.yaml --profile relay rm -f relay
   ```

3. **Delete its relay keys.** `docker volume rm barking_relay-secrets`.
4. **Revoke its APNs key** in the Apple developer account.

### Rotate the seal key on replicas

Apply the [rotation](#rotate-the-seal-key) on every replica, with the same new key, before you ship the app build that carries it. Create the key on one replica, then stream it to the others from container to container through ssh, so that it never touches your disk:

```sh
k=seal2.key
ssh relay1 docker run --rm --network none -v barking_relay-secrets:/v:ro alpine tar -C /v -cf - "$k" \
  | ssh relay2 docker run --rm -i --network none -v barking_relay-secrets:/v alpine \
      sh -c "'tar -C /v --numeric-owner -xpf - && chown 65532:65532 /v/$k && chmod 600 /v/$k'"
```

Check that every replica holds the same keys; the lines must be identical everywhere:

```sh
for h in relay1 relay2; do
  echo "== $h"
  ssh "$h" docker run --rm --network none -v barking_relay-secrets:/v:ro alpine sh -c "'cd /v && sha256sum node.key seal*.key'"
done
```

Only then list the new key in `deploy/config/barking-push.toml` and restart the relay, one replica at a time.

### A compromised replica

All replicas share one identity: if one server is compromised, the identity is compromised everywhere.

1. **Revoke that replica's APNs key** at once.
2. **Create a new relay identity and seal key,** and put them on every replica.
3. **Ship a new app build** with the new values.

### Limits per replica

The per-device and per-address limits live in each replica's memory. With N replicas, a device or a node can get up to N times the limit in total. The limits protect each server, and N stays small.

## Next

- [Troubleshooting](troubleshooting.md#push-relay), for the relay's error messages.
- [Reference](reference.md#barking-push-run), for its commands.
