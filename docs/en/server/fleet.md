---
title: NakoCorp fleet
description: How NakoCorp runs its own nodes, push relays and admission gates from one inventory with scripts/fleet.sh.
---

This page is for NakoCorp's maintainers. It describes `scripts/fleet.sh`, the tool that runs NakoCorp's own servers: as many nodes, push relays and admission gates as the inventory lists, with no limit on the number of copies. You do not need it to run your own node: see [Docker Compose](compose.md).

Every relay is a copy of one relay identity behind `push.barking.nakocorp.com`, and every gate is a copy of one gate identity behind `gate.barking.nakocorp.com`. Each copy keeps its own quota. The gates compute the same day keys from a shared seed (see [Admission](admission.md)), so no gate is a master and no copy depends on the maintainer's machine.

## Before you start

On the machine that runs the tool (macOS or Linux, bash 3.2 or later):

- a clone of this repository, and `jq`, `curl` and the `barking` command in `PATH`;
- ssh access to every server by key, without a prompt (the tool runs `ssh -o BatchMode=yes`);
- `gh`, signed in with the right to set the secrets and variables of `NaKoCorp/Website`;
- IPv6 connectivity, to check and publish the servers' IPv6 addresses: without it, they do not answer from here and stay out of the DNS (the command says so and exits with 1);
- the Cloudflare token of the `nakocorp.com` zone (DNS edit), in `CLOUDFLARE_API_TOKEN` or in the macOS keychain:

  ```sh
  security add-generic-password -s barking-fleet-cloudflare -a "$USER" -w
  ```

  The tool reads it when it needs it, and never prints or writes it.

On every server:

- Debian with Docker and the Compose plugin;
- UDP ports 4433 (node), 4434 (push relay) and 4435 (gate) open in the server's firewall, and in the provider's network firewall (on OVH, an Edge Network Firewall rule `4433-4435`). Open all three on every server, whatever its roles: a role can then move to any server. The tool checks each service from outside with a QUIC handshake pinned on the service's identifier, and never publishes in the DNS a service that does not answer, or that answers with another identity;
- sudo without a password for the ssh user, for the OS update steps. A server that asks for a password is reported and skipped for those steps only.

## The inventory

The inventory lives outside this repository, in `fleet.conf` of the private `Scripts` repository cloned next to this one, or in the file that `BARKING_FLEET` names. One line per server: the ssh destination, the provider and the roles, comma-separated. A `#` starts a comment.

```text
# ssh destination          provider  roles
debian@192.0.2.10          ovh       node,relay
debian@192.0.2.11          ovh       node,gate
admin@203.0.113.20         netcup    node,relay,gate
```

The roles are `node`, `relay` and `gate`. The tool finds each server's addresses and node identifier itself, and caches them in `fleet.state` next to the inventory.

## Commands

| Command | What it does |
|---|---|
| `fleet.sh check` | Read only. For every server: the containers its roles need and how many times each restarted, the version, the OS (pending updates, reboot required, days up, Debian version, `unattended-upgrades` installed and configured). The relay keys, the gate identity and the gate seeds are the same everywhere (sums compared); every gate serves the same day keys; the age of the current seed (a gate migrated from a release before seeds has none until its first one starts: today's key in `days/` is then enough); the DNS names hold exactly the right addresses; the `bootstrap` lists match the inventory; the online bulletin announces `gate.barking.nakocorp.com:4435`. Exits with 1 and the full list when anything differs. |
| `fleet.sh add SSH PROVIDER ROLES [--version V]` | Deploys the roles on a new server (the release from `dist/`; the version the fleet runs by default), verifies the release first, copies the relay keys or the gate identity and seeds from a running copy, container to container, compares their sums, adds the line to the inventory, then runs `apply`. The very first gate is created with `barking-gate init`, and its bulletin entry is printed. |
| `fleet.sh remove SSH [--yes]` | Takes the server out of the DNS, waits for the TTL (60 s), stops its services, deletes its volumes with `--yes` only (otherwise it prints the command), removes the line, then runs `apply`. Refuses to take away the last relay or the last gate without `--last-relay` or `--last-gate`, and never deletes the last copy's volumes (`--yes` is refused with those flags). |
| `fleet.sh set-roles SSH ROLES` | Changes a server's roles: removed roles leave the DNS first, then stop (their volumes are kept); added roles are deployed as with `add`. Then `apply`. |
| `fleet.sh apply` | Aligns the fleet on the inventory: `bootstrap` lists, DNS records, the `BARKING_SEEDS` secret and the `BARKING_RELAY_ID` variable of the website, the automatic OS update settings. Idempotent. Prints the `BARKING_BOOTSTRAP_NODES` value for the app, then runs `check`. |
| `fleet.sh deploy VERSION [--canary SSH]` | Verifies the release in `dist/` (`scripts/verify-release.sh --from-dir dist`), deploys it on a canary (the first server with a relay by default) and checks it, then on the other servers one by one. Each relay and gate leaves the DNS before its update and comes back once it answers; the only copy of a relay or of the gate stays in, since an empty name would be cached far longer than the update. Stops at the first server that fails, which stays out of the DNS. Ends with `apply`. |
| `fleet.sh rotate-gate-seed [--start DAY] [--now]` | Draws a new gate seed on one gate (`barking-gate seed-new`), copies it to every other gate and compares the sums. By default the seed starts on today + 15, so no key in use changes. A nearer start is an emergency change: it needs `--now`, and the tool says what it cuts. |
| `fleet.sh os-upgrade [SSH...] [--reboot]` | Upgrades the OS now: for each server, out of the DNS, `apt-get full-upgrade` (Docker included), a reboot if one is required (always with `--reboot`), then it waits for the new boot, ssh and the containers, checks each service from outside, and puts the server back in the DNS. Without a server, all of them, the same canary as `deploy` first. Stops at the first server that does not come back. |

Run `fleet.sh` from the checkout of the version you deploy (`git checkout vX.Y.Z`): the release check of a newer checkout refuses the releases published without the machine agent.

Every command accepts `--dry-run`, which prints what would change and changes nothing, not even the `fleet.state` cache. Exit codes: 0 success, 2 invalid usage or inventory, 1 any other error.

## Bootstrap lists

Each node gets up to 8 bootstrap entries: the nodes that follow it in the inventory's order of node identifiers, wrapping around. The lists stay stable when a server is added: most nodes keep theirs. `apply` rewrites a list only when it differs, and restarts only that node.

## Automatic OS updates

`apply` installs `unattended-upgrades` where it is missing and writes `/etc/apt/apt.conf.d/52barking-fleet` on every server: daily package lists and `unattended-upgrades` for the Debian and Debian-Security repositories and Docker's repository (Docker Engine, containerd), with an automatic reboot when one is required. Each server reboots at its own time: 02:00 UTC plus 20 minutes per rank in the inventory, modulo 4 hours. No two servers share a time while there are 12 or fewer; beyond that, the tool never gives the same time to the only two copies of a relay or of the gate.

An automatic reboot does not take the server out of the DNS: for those few minutes, nodes use the next copy. The Docker repository is left out of the automatic updates, since a Docker Engine update restarts every container: use `os-upgrade` for it.

## Secrets

The relay keys, the APNs key, the gate identity and the gate seeds are never written on the maintainer's machine: the tool streams them from one server's volume to the other's through its ssh connections (they cross its memory only) and compares their SHA-256 sums. A copy whose sums differ is removed, and its service is not started.
