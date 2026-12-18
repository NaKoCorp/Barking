---
title: Your first conversation
description: Create two identities on one machine, exchange packets as files, then see what changes when a relay carries them.
---

This tutorial runs a whole conversation on one machine: two identities, Alice and Bob, in two data directories. Packets go from one to the other as files, so no relay is needed. The last part shows the same exchange through a relay with `barking sync`.

Every output below comes from a real run of `barking` 0.17.1 (for the relay part, a debug build talking to a relay on the same machine). Fingerprints, packet names and dates will differ on your machine. <!-- x-release-please-version -->

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

## Prepare a playground

1. **Get the binary.** Install `barking` from a release, or build it from a clone of the repository (see [Install](../start/install.md)):

   ```sh
   cargo build --release -p barking-cli
   ```

   The binary is `target/release/barking`. The commands below assume it is in your `PATH`.

2. **Work in a temporary directory.** Both identities live in subdirectories, `alice` and `bob`, given to every command with `--home`:

   ```sh
   PLAYGROUND="$(mktemp -d)"
   cd "$PLAYGROUND"
   ```

3. **Set a passphrase for the test.** Every command asks for the passphrase that encrypts the database. For a throwaway test, the `BARKING_PASSPHRASE` environment variable saves you from typing it each time:

   ```sh
   export BARKING_PASSPHRASE=test-pass
   ```

   Do not do this for a real identity: an environment variable can end up in your shell history and is visible to other processes of your user. Without it, `barking` asks for the passphrase without echoing it.

## Create the two identities

1. **Create Alice.** `--name` names this device; contacts do not see it as your name.

   ```sh
   barking --home alice init --name laptop
   ```

   ```text
   Identity created.
   Fingerprint: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q

   Recovery phrase (24 words):
   <24 words, shown only once>

   Write it down offline: it alone lets you recover your identity.
   ```

   The recovery phrase is shown only here. Write it down offline; it is not reproduced on this page.

2. **Create Bob.**

   ```sh
   barking --home bob init --name desktop
   ```

   ```text
   Identity created.
   Fingerprint: 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba
   ...
   ```

3. **Write each contact card to a file.** `--display-name` is the name your contacts see in your card and in your invitations. Run `card` once before adding contacts, so that your invitations carry it.

   ```sh
   barking --home alice card --display-name Alice > alice.card
   barking --home bob card --display-name Bob > bob.card
   ```

   A card is one line of text that starts with `barking3:`. It holds no private key.

## Alice writes to Bob

1. **Alice adds Bob from his card.** The invitation packets, three per device of Bob, are written to the `to-bob` directory.

   ```sh
   barking --home alice add "$(cat bob.card)" --alias bob --out to-bob
   ```

   ```text
   Contact added: 2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba
   to-bob/50f7cb0160052f68d401dbbed5150fcd.pkt
   to-bob/1c9e04b7d2a85f3361e0c4a9b7f20d58.pkt
   to-bob/93b1e6f0a47c2d85e9f3061b8a5d7c24.pkt
   ```

   The alias `bob` is a local name: Alice can now type `bob` wherever a command expects a contact.

2. **Alice writes a first message.** It can go out before Bob answers: Bob's client holds it with the invitation.

   ```sh
   barking --home alice send bob "Hello Bob, this is Alice." --out to-bob
   ```

   ```text
   to-bob/4adda6a1f31d200f384fdafcc422711e.pkt
   ```

## Bob accepts

1. **Bob reads the packets.** In real life, Alice would hand him the `to-bob` directory on a USB key or attach the files to an email.

   ```sh
   barking --home bob receive to-bob/*.pkt --out to-alice
   ```

   ```text
   to-bob/50f7cb0160052f68d401dbbed5150fcd.pkt: quarantined: contact request awaiting its card
   to-bob/4adda6a1f31d200f384fdafcc422711e.pkt: quarantined: unknown sender
   to-bob/93b1e6f0a47c2d85e9f3061b8a5d7c24.pkt: nothing to show
   to-bob/1c9e04b7d2a85f3361e0c4a9b7f20d58.pkt: Contact request from 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q (Alice)
   ```

   An invitation is three packets of the same size: the first announces Alice's card, the second carries it, the third is padding, so that their shape reveals nothing. The first is held until the card arrives. The message came before Bob knew Alice: it is set aside, not lost. Once the card is read, the request appears and the message is attached to it (when the message comes after the card, the line says `quarantined: pending contact request`).

2. **Bob looks at his requests.**

   ```sh
   barking --home bob requests
   ```

   ```text
   75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q  Alice  code 18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763  1 invitations  1 messages pending  last 2026-12-04 00:09:49
   ```

   The line shows the fingerprint, the name Alice chose for herself, the safety code, and what is waiting. The name is a claim: the safety code is what proves who sent the request (see the last step).

3. **Bob accepts the request.** The answer packets go to `to-alice`, and the held message is shown.

   ```sh
   barking --home bob accept 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q --alias alice --out to-alice
   ```

   ```text
   Contact added: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
   [alice] Hello Bob, this is Alice.
   replayed: nothing to show
   to-alice/3ca54ea3486a746ca8cd096ff1d24119.pkt
   Receipts of the replayed messages, if any, go out with `barking outbox`
   ```

   `replayed: nothing to show` is the invitation itself, played again with nothing to display. The receipt of Alice's message is not written here; it waits in Bob's send queue.

4. **Alice reads Bob's answer.**

   ```sh
   barking --home alice receive to-alice/*.pkt --out to-bob2
   barking --home alice contacts
   ```

   ```text
   to-alice/3ca54ea3486a746ca8cd096ff1d24119.pkt: nothing to show
   bob  2bhy-7tms-ghqz-fyjo-zshn-duub-umi5-ux72-psw7-vcso-hidk-g75d-sjba  unverified  accepted
   ```

   The answer carries no text, but it opens the session: Bob is now `accepted` in Alice's contacts.

## A message and its receipt

1. **Bob answers.**

   ```sh
   barking --home bob send alice "Hi Alice, got it." --out to-alice2
   ```

2. **Alice receives it and writes the receipt.**

   ```sh
   barking --home alice receive to-alice2/*.pkt --out to-bob2
   ```

   ```text
   [bob] Hi Alice, got it.
     receipt: to-bob2/13ae6a8db90fb759c1c3346966e21b3d.pkt
   ```

   A fresh directory for each batch keeps the output short: a packet read a second time is reported as `duplicate` and changes nothing.

3. **Bob reads the receipt.**

   ```sh
   barking --home bob receive to-bob2/*.pkt
   barking --home bob messages alice
   ```

   ```text
   to-bob2/13ae6a8db90fb759c1c3346966e21b3d.pkt: delivered ✓
   2026-12-04 00:09:50  ←  received  Hello Bob, this is Alice.
   2026-12-04 00:09:58  →  delivered  Hi Alice, got it.
   ```

## Compare the safety code

Each side computes the same code from both fingerprints:

```sh
barking --home alice safety bob
barking --home bob safety alice --verified
```

```text
18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763
18611 98994 39881 37634 66557 76924 72428 50732 99122 92965 77793 30763
Contact marked as verified.
```

With a real contact, compare the code in person or over a channel you trust before you mark them as verified. See [Contacts](contacts.md#safety-code).

## The same exchange through a relay

Files are one transport. The other is a relay node: `barking sync` deposits what is waiting in the send queue and fetches what waits in your mailboxes.

1. **Add a relay.** The binary has no built-in list of public relays yet, so the client knows a relay only from a contact's card or because you add one. Its operator publishes an address and an identifier:

   ```sh
   barking --home alice node add 203.0.113.7:4433 <identifier>
   ```

   The client connects, checks that the node proves this identifier, and answers `Node <first 8 characters> added`. See [Relay nodes](nodes.md).

2. **Sync on each side.** Alice syncs to deposit her packets, Bob syncs to fetch them:

   ```sh
   barking --home alice sync
   barking --home bob sync
   ```

   On Bob's side, after Alice invited him and wrote one message, the output looks like this (captured with a debug build and a test relay on the same machine, as described in [Relay nodes](nodes.md#testing-with-a-local-relay); with public relays the counts differ):

   ```text
   network: quarantined: contact request awaiting its card
   network: Contact request from ll6a-tzbe-6zev-xqvw-wnoj-g4hc-dhdk-rpmo-gkqb-g5fg-k2ad-xjml-ccnq (Alice)
   network: nothing to show
   network: quarantined: pending contact request
   Poll recorded
   polled 20 mailboxes, received 4 items, deposited 0 (first copies 0, extra 0), avoided 0 nodes, view 1 nodes
   ```

   Then Bob accepts as before (`accept` still needs `--out`, and the answer also stays in the send queue), and the next syncs carry the answer, the messages and the receipts. A message received during a sync shows its receipt as queued:

   ```text
   [bob] Got it, thanks.
     receipt queued for sending
   ```

   The receipt leaves with the next sync. What each line of the summary means is in [Messages](messages.md#sync-with-relays).

> [!NOTE]
> A release build of `barking` refuses relays on private or loopback addresses (`127.0.0.1`, `192.168.x.x` and so on): a relay for real use needs a public address. To run your own, see [A relay with Docker](../server/docker.md) or [systemd](../server/systemd.md). Testing with a relay on your own machine is covered in [Relay nodes](nodes.md#testing-with-a-local-relay).

## Clean up

The playground holds only test identities. Delete the temporary directory when you are done:

```sh
cd ~ && rm -rf "$PLAYGROUND"
```

## Next

- [Identity](identity.md), to set up your real identity and keep its recovery phrase safe.
- [Contacts](contacts.md) and [Messages](messages.md), for every option of the commands used here.
- [Packets by hand](by-hand.md), to use files as your everyday transport.
