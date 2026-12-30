---
title: Hosted machine
description: What runs on a hosted Barking machine, how it is locked, every field its reports hold, what they never hold, and what stays possible.
---

A hosted machine is a server that runs a node and an admission gate, and that nobody can log into, its operator included. A script published with each release installs it, locks it and restarts it. After that, the machine only reports its state, once a minute. A machine that breaks is replaced, not repaired.

This page says what such a machine runs and sends, and what the lock does not prevent. To run a node on a server you keep access to, see [Ways to run a node](index.md#ways-to-run-a-node).

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. The lock closes the ways in listed below. It does not protect the machine from the company that hosts it: see [What stays possible](#what-stays-possible).

## What runs on it

The system is Debian 13. Three Barking programs run on it as systemd services, without Docker:

| Program | What it does | Listens on |
|---|---|---|
| `barking-node` | Holds sealed packets until their recipients fetch them, as any [node](index.md). It has no public address in its configuration, so it is a plain relay. | UDP 4433 |
| `barking-gate` | Issues [admission](admission.md) tokens. | UDP 4435 |
| `barking-agent` | Measures the machine, checks its lock and sends the reports. | Nothing |

Each program runs as its own user, and none runs as root. The node and the gate have no privilege. The agent has one, reading any file, because it checks that every account is locked; the node's data directory is hidden from it. It cannot start a service, nor stop or restart the node. It can write to its own directory and to `/etc/barking`, where it can replace its own settings and add files, but not change the others: the node's settings, the public identifiers and the list of digests. What someone who takes it over could do is [below](#what-stays-possible).

**The agent obeys nothing.** The only answer it reads is the identifier it receives once, when the machine enrols. Of every other answer, it only looks at whether the request was accepted: there is no command, version or setting it could receive. A machine therefore keeps the Barking version it was installed with, and moving to another version means another machine.

Debian's own services run next to these programs, for updates and for the clock.

## How it is locked

The script is given to a new server as its cloud-init user data, and runs once, at the first start. It:

- stops the SSH server, and removes every package that provides one;
- removes the known programs that let a provider run commands inside a server, from a list of names (`qemu-guest-agent`, `amazon-ssm-agent` and others);
- closes the firewall to everything that comes in, except UDP 4433 and 4435, ICMP, DHCP answers and the answers to what the machine itself asked;
- locks every account, gives each one a shell that refuses to open, and deletes the `authorized_keys` files and the rules in `/etc/sudoers.d`;
- turns off the login prompts, on the screen and on the serial port, the rescue and emergency shells of the running system, and the services that an account could start for itself;
- replaces the package sources with Debian's own, and installs Debian's updates, security updates included, every day. The machine restarts at 03:00 UTC when an update needs it;
- downloads the three programs from the release and refuses one whose SHA-256 digest is not the one written in the script;
- disables cloud-init, which could otherwise take new instructions from the provider at a later start.

If a step fails, or if the services are not healthy at the end, the machine turns itself off instead of staying half locked. During the first start, the provider's SSH server and accounts still work until the script stops the first, then locks the second.

The firewall does not filter what goes out. A hosted machine contacts the address it reports to, Debian's package servers, time servers, DNS resolvers, and nakocorp.com for the [moderation bulletin](configuration.md#moderation) and, once the version trusts a signer, the [signed relay list](configuration.md#relay_lists). During the installation, it also downloads the three programs from GitHub. As any node does, its node also contacts the [push relays](push.md) and the gates that apps ask it to reach.

## What a report holds

Every 60 seconds, the agent sends a report to one server of the machine's operator, called the API. If that server is down, the reports of that time are lost: the agent keeps none to send later. The report goes over HTTPS, signed with a key made on the machine. A figure that cannot be read stops the whole report: a missing report is noticed, a wrong figure would not be.

These are all the fields. A test compares this table with the code, and the format refuses a field it does not know.

| Field | What it holds |
|---|---|
| `version` | Version of the report's format. |
| `sent_at` | When the report was made, by the machine's clock (Unix seconds). |
| `cpu_percent` | Processor load since the previous report. |
| `memory_percent` | Memory in use. |
| `disk_percent` | How full the main disk is, rounded up. |
| `received_bytes`, `sent_bytes` | Bytes in and out of the network interfaces since the previous report, all uses together. An interface that has just appeared, or whose counters started again, counts from the next report on. |
| `uptime_secs` | Seconds since the machine started. |
| `system.debian` | Debian's version, such as `13.6`. |
| `system.security_updates` | How many Debian security updates wait to be installed, counted every hour. |
| `system.security_updates_since` | Since when some wait (Unix seconds). Once they are installed, the date stays until others wait or the agent restarts. `null` when the agent has no date. |
| `system.restart_needed` | Whether an update asks for a restart. |
| `services.barking` | The Barking release the machine was installed with. |
| `services.agent` | The agent's version. |
| `services.node.running`, `services.gate.running` | Whether the service runs. |
| `services.node.restarts`, `services.gate.restarts` | How many times systemd restarted it on its own. |
| `services.node.recent_restarts`, `services.gate.recent_restarts` | The same, over the last 10 minutes. |
| `checks.no_ssh_server` | `ok` if neither OpenSSH's nor Dropbear's server is installed, and no program listens on TCP except for the machine itself. |
| `checks.no_open_account` | `ok` if every account's password is locked and no `authorized_keys` file is in `/root` or `/home`. |
| `checks.ports_as_expected` | `ok` if UDP 4433 and 4435 are open, and no other UDP port below 32768 except DHCP's. From 32768 on, the system gives ports to programs that make requests: they are not checked. |
| `checks.files_unchanged` | `ok` if the files the script installed (programs, services, firewall, update settings) still have the digests noted at the installation. |
| `checks.gate_seed_days` | Age in days of the secret the gate computes its keys from, read from a file name. `null` when unknown. |

The other value of a check is `alert`, which is also the answer when the check could not be made.

## What the inventory holds

Once a day, and within the hour when it changes, the agent sends the list of installed Debian packages to the API. Its operator can then compare it with the public lists of known flaws. A package whose installation, update or removal did not finish is listed too, with the version `dpkg` gives. A removed package that left only its configuration files is not.

| Field | What it holds |
|---|---|
| `version` | Version of the inventory's format. |
| `sent_at` | When the inventory was made (Unix seconds). |
| `running_kernel` | The version of the kernel that runs. |
| `packages[].name`, `packages[].version` | A package and its version. |
| `packages[].source`, `packages[].source_version` | The Debian source package it was built from, and its version. |

## What the machine sends once

During its installation, the machine enrols: it sends this to the API, and never again once it is accepted.

| Field | What it holds |
|---|---|
| `token` | The one-use token its operator put in the script. |
| `public_key` | The public half of the key that signs the reports. |
| `node_id`, `gate_id` | The public identifiers of the node and the gate. |
| `addresses` | The machine's public IP addresses, one IPv4 and one IPv6 at most. |
| `barking`, `agent` | The versions of the release and of the agent. |

## What a report never holds

- **No log line.** The agent reads no log. Each program's log stays on the machine.
- **No IP address**, neither a client's nor the machine's own. The machine's addresses are sent once, at the enrolment. As with any connection, the server that receives a report sees the address it comes from.
- **Nothing about the people who use the node**: no member, mailbox, message or packet identifier.
- **No count of messages or connections.** The bytes in and out do show how busy the machine is.
- **No file name and no file content.** To make its checks, the agent reads the file that holds the accounts and their password hashes, the names of the gate's secret files, and the files the script installed. Only the results in the table above leave the machine.
- **No key or password**, and no host name.

The inventory names Debian packages, and nothing else that is on the disk.

## What stays possible

The lock closes the ways in from the network and at the login prompt. It cannot do more than that.

- **The provider's account still reaches the machine.** Whoever holds the account at the hosting provider, or works there, can open the machine's screen, change how it starts, start it in rescue mode, copy its disk, read the memory of a running virtual machine, or delete it. The script does not encrypt the disk and does not lock the boot menu. A restart shows in the reports. A copy of the disk made while the machine runs does not, nor does reading its memory. The disk holds the keys of the node and of the agent, the gate's secrets and the packets that wait: the packets stay sealed for their recipients, but whoever holds the gate's secrets can issue tokens in its name (see [Admission](admission.md#day-keys-and-seeds)).
- **Whoever creates the machine chooses what it runs.** They can change the script before they give it to the server. The script deletes its copy from the machine, and nobody can look inside afterwards to compare. The checks below cover the published script, not what a given machine received.
- **Whoever publishes the releases can put anything in them.** The code and its history are public and the builds are reproducible, so a misuse leaves traces. It is not impossible.
- **Debian's updates install themselves.** The machine trusts Debian's packages, as any Debian server that updates itself does.
- **A flaw can still let someone in**, through the node, the gate, the agent or the system. Someone who takes over the agent alone can read every file except the node's data, and send what they read elsewhere. That includes the gate's secrets, which let them issue tokens in its name, and the file of password hashes, whose accounts are locked. They can also send false reports, with every check on `ok`, as can someone who controls the whole machine: a report helps to see a problem, it does not prove that a machine is healthy.
- **What starts and ends between two reports is not seen.** The checks look at the machine once a minute. They do not cover everything the script did: a login prompt turned back on would not be reported, for example.
- **The node and the gate are in the same place.** Someone who controls the machine sees the addresses that connect to the node and the identities that ask the gate for tokens. They could link the two when a request goes through that node to that gate (see [Admission](admission.md#what-the-gate-sees)).
- **The network sees the traffic.** The provider sees which IP addresses the machine talks to, as it does for any server.

## Check the script

Each release carries the script as `barking-machine-install-<version>.sh`. It is made of the files in [`deploy/machine/`](../../../deploy/machine) and the digests of the release's own programs, so anyone can build it again and must get the same bytes. `SHA256SUMS` lists the programs only: the script is not in it.

From a clone of the repository that has the release's tag, this checks the programs, builds the script again from the tag, compares the two, and checks the provenance of each file:

```sh
git fetch --tags
scripts/verify-release.sh <version>
```

Add `--rebuild` to also rebuild the programs whose digests the script holds. [Verify a release](../security/verify.md) says what each step proves. Without the tag in your clone, the script is not built again, and the last line of the command says so.

To check the provenance of the script alone:

```sh
gh attestation verify barking-machine-install-<version>.sh -R NaKoCorp/Barking \
  --signer-workflow NaKoCorp/Barking/.github/workflows/release.yml \
  --source-ref refs/tags/v<version> --deny-self-hosted-runners
```

The published script holds two placeholders, `@ENROL_TOKEN@` and `@API_URL@`, both on one line. The operator replaces them for each machine. A script ready for use must therefore differ from the published one by that line only:

```sh
diff barking-machine-install-<version>.sh <script-given-to-the-server>
```

> [!IMPORTANT]
> Do not run the script on a server you want to keep. It closes every access, and turns the server off if anything fails, at each later start too.
