---
title: Identity
description: Create an identity, recover it from its 24-word phrase, show your fingerprint and your contact card from the command line.
---

An identity is what your contacts know you by: a root key, derived from a 24-word recovery phrase, and its fingerprint. This page covers the four commands that create and show it. For what each term means, see [Concepts](../start/concepts.md#identity).

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

## Create an identity

```sh
barking init --name laptop
```

`--name` names this device (`laptop`, `desktop`, `server`). It goes into the certificate your root key signs for the device, and so into the device list your contacts receive. It is not your display name.

`init` asks for a passphrase twice. The passphrase encrypts the local database: the key is derived from it with Argon2id (64 MiB, 3 passes) and a 16-byte random salt. There is no way to recover a forgotten passphrase; the recovery phrase restores the identity, not the database.

Then `init` computes your identity's stamp and prints `Preparing your identity (about a minute)...` meanwhile. The stamp is a proof of work, memory-hard, that your card carries: a card without one is refused, which makes each new identity cost a minute of computing. `recover` computes it again too.

```text
Identity created.
Fingerprint: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q

Recovery phrase (24 words):
<24 words>

Write it down offline: it alone lets you recover your identity.
```

> [!IMPORTANT]
> The recovery phrase is printed once and never again. Whoever holds it holds your identity. Write it on paper, not in a file or a password manager synced to a cloud you do not trust.

`init` refuses to overwrite an existing identity: `An identity already exists in <dir>: nothing was modified`. To keep several identities, give each its own directory with `--home`.

When `init` creates the data directory, it sets its permissions to `0700`. If the directory already exists and other users can read it, `init` warns you to restrict it (`chmod 700`). See [Data directory](reference.md#data-directory).

## Recover an identity

`recover` rebuilds the identity from its phrase, read from standard input, into a new data directory:

```sh
barking --home ~/.barking recover --name new-laptop
```

Type or paste the 24 words, then end the input (Ctrl-D). The command then asks for a new passphrase, twice.

```text
Identity recovered.
Fingerprint: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
Contacts are not restored: add them again.
```

The fingerprint is the same as before: your contacts still recognise you. What the phrase does not bring back:

- **Contacts.** Add them again from their cards ([Contacts](contacts.md)).
- **Messages.** The history stays on the devices that had it.

If a word is wrong or misspelt, the command stops with `Invalid recovery phrase`. Only the salt file is left in the directory, and you can run `recover` again.

> [!TIP]
> If one of your devices still works, linking a new device to it keeps contacts and, if you ask, the history. See [Devices](devices.md).

## Show your fingerprint

```sh
barking whoami
```

```text
75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
```

The fingerprint is a digest of your public root key, in base32 by groups of four. It is what contacts see in their requests and lists.

## Show your contact card

```sh
barking card --display-name Alice
```

The card is one line of text starting with `barking3:`. Give it to the people who should be able to write to you: by message, email, a QR code you generate yourself, or on paper. It holds no private key.

`--display-name` is the name you present to contacts. It is required, it is stored, and it is written into the invitations you send afterwards. Run `card` once with your name before you add your first contact; otherwise your invitations carry an empty name.

The card also lists your devices and, after a few syncs, up to three relays your contacts can use to reach the network. Print it again after you link a device or when your relays change. A contact who already has you gets your device list updates on their own; the card matters for new contacts.

The keys a card carries to open a first session rotate every 7 days, at `barking sync`, and a card more than 37 days old is refused for a first contact. Print a fresh card for each new contact rather than reusing an old one. Cards from releases before `barking3:` are refused.

## Next

- [Contacts](contacts.md), to add someone from their card.
- [Reference](reference.md#barking-init) for every option.
