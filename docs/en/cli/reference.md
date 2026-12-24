---
title: Reference
description: Every barking command and option, the environment variables, the data directory layout and the exit codes.
---

This page lists every command of `barking` with its synopsis and options. The guide pages explain when and why to use them. `barking <command> --help` prints the same synopses.

In synopses, `<CONTACT>` is a contact's alias or fingerprint (with or without dashes), and `<FINGERPRINT>` is the fingerprint of a contact request, with or without dashes, in any case.

## Global options

### barking

```text
barking [--home <DIR>] <COMMAND>
```

| Option | Description |
|---|---|
| `--home <DIR>` | Data directory. Default: `~/.barking`. Accepted before or after the command name. |
| `-h`, `--help` | Prints help, for `barking` or for a command. |

The binary has no `--version` option.

## Identity

### barking init

```text
barking init --name <DEVICE>
```

Creates a new identity in the data directory and prints its fingerprint and its 24-word recovery phrase. Asks for the passphrase twice. Refuses if the directory already holds an identity. See [Identity](identity.md#create-an-identity).

| Option | Description |
|---|---|
| `--name <DEVICE>` | Name of this device, in its certificate. Required. |

### barking recover

```text
barking recover --name <DEVICE>
```

Recovers an identity from its recovery phrase, read from standard input, into a data directory that holds no identity. Asks for a new passphrase twice. Contacts and messages are not restored. See [Identity](identity.md#recover-an-identity).

| Option | Description |
|---|---|
| `--name <DEVICE>` | Name of this device. Required. |

### barking whoami

```text
barking whoami
```

Prints the fingerprint of the identity.

### barking card

```text
barking card --display-name <NAME>
```

Prints your contact card (`barking3:…`) and stores the display name, which your next invitations carry. See [Identity](identity.md#show-your-contact-card).

| Option | Description |
|---|---|
| `--display-name <NAME>` | The name contacts see. Required. |

## Contacts

### barking add

```text
barking add <CARD> [--alias <ALIAS>] (--out <DIR> | --no-invite)
```

Adds a contact from their card and writes the invitation packets. See [Contacts](contacts.md#add-a-contact).

| Option | Description |
|---|---|
| `<CARD>` | The contact card, as text. |
| `--alias <ALIAS>` | Local name for the contact, at most 64 bytes. |
| `--out <DIR>` | Directory for the invitation packets (created if missing). Required unless `--no-invite`. |
| `--no-invite` | Adds the contact without sending an invitation. |

### barking invite

```text
barking invite <CONTACT> --out <DIR>
```

Sends the invitation again, at most once a day. See [Contacts](contacts.md#invite-again).

| Option | Description |
|---|---|
| `--out <DIR>` | Directory for the invitation packets. Required. |

### barking requests

```text
barking requests
```

Lists the pending contact requests: fingerprint, declared name, safety code, invitations and messages held, last packet. See [Contacts](contacts.md#answer-contact-requests).

### barking accept

```text
barking accept <FINGERPRINT> --out <DIR> [--alias <ALIAS>]
```

Accepts a contact request: adds the contact, shows the held messages and writes the answer packets.

| Option | Description |
|---|---|
| `--out <DIR>` | Directory for the answer packets. Required. |
| `--alias <ALIAS>` | Local name for the new contact. |

### barking refuse

```text
barking refuse <FINGERPRINT> [--out <DIR>]
```

Refuses a contact request. Nothing is sent to the requester.

| Option | Description |
|---|---|
| `--out <DIR>` | Directory for the packets that tell your other devices. Without it, they wait in the send queue. |

### barking block

```text
barking block <FINGERPRINT> [--out <DIR>]
```

Blocks the sender of a contact request: later invitations from them are dropped.

| Option | Description |
|---|---|
| `--out <DIR>` | Directory for the packets that tell your other devices. Without it, they wait in the send queue. |

### barking remove

```text
barking remove <CONTACT>
```

Removes a contact, their sessions and their queued packets. The message history is kept.

### barking contacts

```text
barking contacts
```

Lists the contacts: alias, fingerprint, `verified` or `unverified`, state of your invitation (`-`, `invited`, `unanswered`, `accepted`). See [Contacts](contacts.md#list-your-contacts).

### barking alias

```text
barking alias <CONTACT> <ALIAS>
```

Changes a contact's alias. An empty alias removes it; more than 64 bytes is refused.

### barking safety

```text
barking safety <CONTACT> [--verified]
```

Prints the safety code shared with a contact: 12 groups of 5 digits. See [Contacts](contacts.md#safety-code).

| Option | Description |
|---|---|
| `--verified` | Marks the contact as verified. |

## Messages

### barking send

```text
barking send <CONTACT> <TEXT> --out <DIR>
```

Encrypts a text (at most 4,000 bytes of UTF-8) and writes one `.pkt` file per packet. The packets also wait in the send queue. See [Messages](messages.md#send-a-message).

| Option | Description |
|---|---|
| `--out <DIR>` | Directory for the packets (created if missing). Required. |

### barking receive

```text
barking receive <FILES>... [--out <DIR>]
```

Processes packet files and prints one line per packet. See [Messages](messages.md#receive-packets-from-files).

| Option | Description |
|---|---|
| `<FILES>...` | One or more `.pkt` files. |
| `--out <DIR>` | Directory for the receipts of the received messages. Without it, receipts are not written (they still wait in the send queue). |

### barking messages

```text
barking messages <CONTACT>
```

Shows the messages exchanged with a contact, one line each: date (UTC), direction, status, text. See [Messages](messages.md#read-a-conversation).

### barking outbox

```text
barking outbox --out <DIR>
```

Writes every packet still in the send queue (waiting for its receipt or to be sent), then the count. See [Messages](messages.md#rewrite-the-pending-packets).

| Option | Description |
|---|---|
| `--out <DIR>` | Directory for the packets (created if missing). Required. |

### barking sync

```text
barking sync [--no-web-list]
```

Renews this device's keys when due (every 7 days) and destroys retired ones, then deposits the pending packets on relays, fetches your mailboxes and processes what was received, and queues the key updates due for your contacts and devices. At most 3 minutes. If no relay answers, tries the relays of the signed relay lists for up to 20 seconds, then syncs once more if one answered. See [Messages](messages.md#sync-with-relays).

| Option | Description |
|---|---|
| `--no-web-list` | For this run, does not download the signed list from its website when no relay answers. A list already received is still used. |

The host of the site, GitHub, sees your IP address when the list is downloaded: only when no relay answers, at most every 6 hours after a valid list and every 15 minutes after a failure. This version trusts no signer yet: it skips this step and contacts no site. See [Security](../security/index.md#the-signed-relay-list).

### barking log

```text
barking log [--limit <N>]
```

Shows the transparency log of this device, oldest of the selected entries first.

| Option | Description |
|---|---|
| `--limit <N>` | Number of most recent entries to show. Default: `50`. |

## Devices

The four steps of a link are described in [Devices](devices.md#link-a-device).

### barking link offer

```text
barking link offer --out <FILE>
```

On the admin device: writes a link offer, valid for 10 minutes and usable once.

| Option | Description |
|---|---|
| `--out <FILE>` | File for the offer (written with permissions `0600`). Required. |

### barking link request

```text
barking link request --offer <FILE> --name <DEVICE> --out <FILE>
```

On the new device: creates the data directory and writes the link request. Asks for a new passphrase twice.

| Option | Description |
|---|---|
| `--offer <FILE>` | The offer written by `link offer`. Required. |
| `--name <DEVICE>` | Name of the new device. Required. |
| `--out <FILE>` | File for the request. Required. |

### barking link accept

```text
barking link accept --request <FILE> --out <FILE> [--history <FILE>] [--packets <DIR>]
```

On the admin device: accepts the request, signs the new device list and writes the link bundle.

| Option | Description |
|---|---|
| `--request <FILE>` | The request written by `link request`. Required. |
| `--out <FILE>` | File for the link bundle. Required. |
| `--history <FILE>` | Also writes the encrypted message history to this file (must differ from `--out`). |
| `--packets <DIR>` | Directory for the packets to your contacts and devices. Without it, they wait in the send queue (`barking outbox`). |

### barking link finish

```text
barking link finish --bundle <FILE> [--history <FILE>]
```

On the new device: completes the link with the bundle, and imports the history if given.

| Option | Description |
|---|---|
| `--bundle <FILE>` | The link bundle written by `link accept`. Required. |
| `--history <FILE>` | The history written by `link accept --history`. |

## Relay nodes

See [Relay nodes](nodes.md) for how the client finds relays.

### barking node add

```text
barking node add <ADDRESS> <ID>
```

Adds a node by hand. `<ADDRESS>` is `IP:port`; `<ID>` is the 52-character base32 identifier published by its operator. The node must answer and prove its identity before it is added.

### barking node list

```text
barking node list
```

Lists the known nodes: short identifier, `confirmed` or `candidate`, score, `avoided`, and the address of nodes added by hand.

### barking node remove

```text
barking node remove <ID>
```

Removes a node added by hand. A node also known from the network stays known.

## Network census

### barking census

```text
barking census [--out <FILE>] [--deadline <SECS>] [--ipdb <FILE>]
```

Walks the network from the seeds of `BARKING_SEEDS` and writes the nodes that answered as JSON, without addresses. Needs no identity. See [Network census](census.md).

| Option | Description |
|---|---|
| `--out <FILE>` | Output file. Default: standard output. |
| `--deadline <SECS>` | Overall time limit, in seconds. Default: `600`. |
| `--ipdb <FILE>` | IP base (`ipdb.bin`) to place each node by the address it answered on. |

## Moderation keys

These commands create the keys NakoCorp uses for moderation. They need no identity, and a user never runs them.

### barking keys new

```text
barking keys new <moderation|bulletin|reserve|relay-list> --out <FILE>
```

Creates a key pair, writes its private half to `<FILE>` (one line, permissions `0600`) and prints its public half. An existing file is never overwritten: `<FILE> already exists`.

| Kind | Key | Public half |
|---|---|---|
| `moderation` | Hybrid X25519 + ML-KEM-768 key that report files are sealed to. | 1,216 bytes |
| `bulletin` | Ed25519 key that signs the moderation bulletin at each deployment of the site. | 32 bytes |
| `reserve` | Ed25519 key kept offline. It only signs a bulletin that retires the bulletin key. | 32 bytes |
| `relay-list` | Ed25519 key kept offline that signs the list of relays. | 32 bytes |

The public half is printed as two lines:

```text
keyid=<16 hexadecimal characters: the first 8 bytes of SHA-256 of the public key>
public=<the public key in hexadecimal>
```

### barking keys public

```text
barking keys public <FILE>
```

Prints the two lines of `keys new` again from a private key file. Any other file: `Not a moderation, bulletin, reserve or relay list key file`.

### barking bulletin verify

```text
barking bulletin verify <FILE|URL> [--key <HEX>]... [--after <SECS>]
```

Checks a moderation bulletin, from a file or an `https://` address, and prints its date (`issued_at`), its expiry (`expires_at`), its number of exclusions, the keys it retires and whether it is stale. A refused bulletin prints the reason: `Bulletin refused: …`.

| Option | Effect |
|---|---|
| `--key <HEX>` | A trusted public key (64 hexadecimal characters, the `public=` line of `keys public`), instead of the keys built into Barking. Repeatable. |
| `--after <SECS>` | The date of the last accepted bulletin: an older one is refused. |

### barking bulletin sign-reserve

```text
barking bulletin sign-reserve --key <FILE> --payload <FILE> --out <FILE>
```

Signs a bulletin by hand with the reserve key, after the bulletin key was compromised. `<FILE>` after `--payload` holds the JSON to sign; its `retired_keys` must name at least one key, otherwise the reserve key does not sign: `The reserve key only signs a bulletin that retires a key`. An existing output file is never overwritten.

### barking relay-list sign

```text
barking relay-list sign --key <FILE> --relays <TXT> --seq <N> --out <FILE> [--days <DAYS>] [--skip-check]
```

Signs the list of relays with the relay list key and writes the list file. `<TXT>` holds one `id@ip:port` per line; `#` starts a comment. Each relay is asked to prove its identity first: one that does not answer is named by its line (`line 2`), never by its address, and nothing is written. An existing output file is never overwritten.

| Option | Effect |
|---|---|
| `--seq <N>` | The number of the list. Clients refuse a list numbered below the last one they accepted. |
| `--days <DAYS>` | Validity, from 1 to 90 (default 90). |
| `--skip-check` | Signs without asking the relays to answer. |

### barking relay-list verify

```text
barking relay-list verify <FILE|URL> [--key <HEX>]... [--expires-within <DAYS>]
barking relay-list verify --pinned [--expires-within <DAYS>]
```

Checks a relay list, from a file or an `https://` address, and prints its signer (`signer=`), its number (`seq=`), its expiry (`expires_at=`) and its number of relays (`relays=`). A refused list prints the reason: `Relay list refused: …`.

| Option | Effect |
|---|---|
| `--key <HEX>` | A trusted public key (64 hexadecimal characters), instead of the signers built into Barking. Repeatable. |
| `--pinned` | Checks the list at every address of every signer built into Barking, each against that signer's own key. Prints the number of signers (`signers=`), then each address (`url=`), and fails if one check fails. Without a built-in signer, as in this version, it prints `signers=0` and succeeds. |
| `--expires-within <DAYS>` | Fails when the list expires within this many days. |

### barking gate-keys

```text
barking gate-keys <HOST:PORT> <ID>
```

Asks an admission gate for its public day keys and prints them as JSON, one entry per day (`day`, `n`): what the site's build writes into the bulletin's `admission.keys`. `<ID>` is the gate's identifier, from its entry in the bulletin. Every key is checked before it is printed. Needs no identity. A gate that does not answer prints `Gate not reached: …`.

### barking appeal new

```text
barking appeal new --out <FILE>
```

Writes my appeal against an exclusion of my identity: one line, dated now and signed by this device with my identity's device list. It proves that its author controls the excluded identity. Paste it into the mail to `support@nakocorp.com`. An existing output file is never overwritten.

### barking appeal verify

```text
barking appeal verify <FILE>
```

Checks an appeal and prints the identity it proves (`identity=`), its exclusion entry (`entry=`, as in the bulletin), its date (`at=`) and the name of the device that signed it (`device=`). Needs no identity. A refused appeal prints the reason: `Appeal refused: …`.

## Reports

A report file carries messages a contact sent, with the proof that they sent them. It is sealed to NakoCorp's moderation key: only NakoCorp opens it. The app builds one when you report a contact; these commands do the same from the command line, and let NakoCorp check one.

### barking report new

```text
barking report new <CONTACT> --key <FILE> [--category <CATEGORY>] [--request] --out <FILE>
```

Writes a report file on `<CONTACT>` (alias or fingerprint) with every message of theirs that can be reported, the latest 100 at most. Only messages received from the contact, with their proof, can be. An attachment is described (type, size), never joined.

| Option | Effect |
|---|---|
| `--key <FILE>` | The moderation key's public lines, as `barking keys public` prints them. |
| `--category <CATEGORY>` | `illegal`, `harassment`, `intimate-images`, `spam` or `other` (default). |
| `--request` | Reports a contact request instead of a contact: `<CONTACT>` is the requester's fingerprint. The file carries the requester's card and the proof of their invitation, not the held messages. |
| `--out <FILE>` | The file to write. An existing file is never overwritten: `<FILE> already exists`. |

### barking report open

```text
barking report open <FILE> --key <FILE>
```

Opens a report file with the moderation key's private file (`barking keys new moderation`). Needs no identity. Prints the reporter, the reported identity and its devices, then each message with its date, its device and its verdict: `verified`, or `NOT VERIFIED` with the reason (unknown device, device of another identity, certificate, or a frank that does not match the content, date, device or recipient). It ends with the exclusion entry of the reported identity, ready for the moderation bulletin:

```text
Exclusion entry: { "id": "<64 hexadecimal characters>", "since": "<today>" }
```

Another key, or an altered file: `The report does not open with this key (wrong key or altered file)`. A file over 512 KiB: `Report file too large`.

## Environment variables

| Variable | Used by | Effect |
|---|---|---|
| `BARKING_PASSPHRASE` | every command that opens or creates the database | Used as the passphrase instead of prompting (also for the confirmation). Empty is refused. It can leak through shell history and the process environment: keep it for tests and scripts. |
| `BARKING_SEEDS` | `census` | Seed nodes, `<identifier>@<ip:port>`, separated by spaces, commas or newlines. |
| `HOME` | every command without `--home` | Locates the default data directory, `$HOME/.barking`. Without it: `Home directory not found: use --home`. |
| `BARKING_TEST_ALLOW_PRIVATE` | `sync`, `node`, `census` in debug builds only | Set to `1`, accepts relays on non-routable addresses. A release build never reads it. See [Relay nodes](nodes.md#testing-with-a-local-relay). |

## Data directory

`~/.barking` by default, or the directory given with `--home`. One directory holds one identity.

| File | Content |
|---|---|
| `barking.db` | The SQLCipher database, encrypted with a key derived from your passphrase: keys, device list, contacts, sessions, messages, send queue, network state (known relays, nodes added by hand, fetch progress), transparency log. |
| `salt` | 16 random bytes, created by `init`, `recover` or `link request`, used with the passphrase to derive the database key (Argon2id, 64 MiB, 3 passes). |

When `barking` creates the directory, it sets its permissions to `0700`. If it already exists and is open to other users, `init`, `recover` and `link request` print `Warning: the data directory is accessible to other users: restrict it (chmod 700)`. Link files (`link offer`, `link request`, `link accept`) are written with permissions `0600`. Packet files are written with your default permissions.

A database written by an earlier release is not migrated: commands stop with `Error: database written by an earlier version`. Create a new identity in another directory, or recover yours from its phrase there.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success. Also `sync` when no relay could be reached (`network unreachable, nothing is lost`). |
| `1` | An error, printed as one line on the error output. For instance `Incorrect passphrase`, `Unknown contact: <name>`, ``No identity in <dir>: run `barking init` ``, `Text too long`, `no known node: add a contact or a node`. |
| `2` | Invalid command line: unknown command or option, missing argument. The error comes with the usage line. |

Common error messages:

| Message | Meaning |
|---|---|
| `Incorrect passphrase` | The passphrase does not open the database. |
| ``No identity in <dir>: run `barking init` `` | The data directory holds no identity (or no salt file). |
| `An identity already exists in <dir>: nothing was modified` | `init`, `recover` or `link request` on a directory that has one. |
| `Unknown contact: <name>` | No contact with this alias or fingerprint. |
| `No contact request from: <fingerprint>` | No pending request with this fingerprint. |
| `This device does not hold the root key` | A link command on a device other than the admin device. |
| ``This device is waiting for its link to finish: run `barking link finish` `` | The device is between `link request` and `link finish`. |
| `Link rejected: <reason>` | For instance `offer expired`, `offer missing or already used`, `invalid MAC`. |
| `<dir>: packets directory unusable (<reason>); nothing was modified` | The `--out` directory cannot be created or written. |
| `I/O error: <reason>` | A file could not be read or written. |
