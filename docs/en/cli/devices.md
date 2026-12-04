---
title: Devices
description: Link a second device to your identity from the command line with four files, and optionally bring the message history along.
---

One identity can have up to eight devices. A new device joins by exchanging four files with the device that holds your root key: an offer, a request, a link bundle and, if you want it, the history. The devices then keep each other up to date: messages sent, contacts, the device list.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

<!-- figure: link-device -->

## Who does what

- **The admin device** holds the root key: it is the device where you ran `init` or `recover`. Only it can offer and accept a link. On another device, `link offer` stops with `This device does not hold the root key`.
- **The new device** has no identity yet. `link request` creates its data directory.

In the examples, the admin device uses the default data directory and the new device uses `--home ~/.barking-desktop`; in real use they are usually two machines.

## Link a device

1. **Write an offer on the admin device.**

   ```sh
   barking link offer --out offer.bin
   ```

   ```text
   Link offer written: offer.bin
   It is valid for 10 minutes and can be used only once.
   Hand this file to the new device over a channel you control.
   ```

   The offer holds a secret that protects the rest of the exchange; it is never printed. A new offer replaces the previous one.

2. **Write a request on the new device.** Give the device a name and a passphrase (asked twice):

   ```sh
   barking --home ~/.barking-desktop link request --offer offer.bin --name desktop --out request.bin
   ```

   ```text
   Link request written: request.bin
   Hand it to the admin device (`barking link accept`).
   Delete the offer file now: offer.bin
   ```

   Until the link is finished, the new device refuses the commands that need a linked device, with ``This device is waiting for its link to finish: run `barking link finish` ``.

3. **Accept on the admin device.** `--history` also writes your message history, encrypted; `--packets` writes the packets that tell your contacts and devices about the new device list:

   ```sh
   barking link accept --request request.bin --out bundle.bin --history history.bin --packets outgoing
   ```

   ```text
   Device linked: desktop
   Link bundle written: bundle.bin
   History written: history.bin
   outgoing/f7bcdd1303753b4a7b383d8dcafc4ebc.pkt
   ```

   Without `--packets`, those packets wait in the send queue: `barking sync` deposits them, or `barking outbox --out <dir>` writes them. Your contacts then see `<you> updated their device list`, and write to the new device too.

   The offer is consumed here. Accepting the same request again, or accepting after the 10 minutes, fails with `Link rejected: offer missing or already used`: write a new offer.

4. **Finish on the new device.**

   ```sh
   barking --home ~/.barking-desktop link finish --bundle bundle.bin --history history.bin
   ```

   ```text
   Link completed.
   Fingerprint: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
   Delete the link files now: the offer, the link bundle and the history. They are no longer needed, and the bundle and the history contain your contacts and your messages.
   ```

   The fingerprint is the one of your identity. The new device now has your contacts and, with `--history`, your messages. The finish is refused more than a day after the offer expired: start over with a new offer.

5. **Delete the files.** Remove `offer.bin`, `request.bin`, `bundle.bin` and `history.bin` on both machines.

## Carry the files safely

The bundle and the history are encrypted with a key derived from the secret in the offer, and signed by your root key. Someone who got hold of the offer and the bundle could read your contacts and, with the history file, your messages. They could not forge them: the signature would not match.

So move the files over a channel you control: a USB key, a direct cable, a local network share. Avoid email or a cloud folder. The files are written with permissions `0600`, readable by your user only.

## Limits

- **Eight devices** per identity. Linking a ninth device is refused (currently with the misleading message `Text too long`).
- **One admin device.** The command-line client has no command to remove a linked device or to move the root key to another device.
- **The history is a snapshot.** It holds the messages at the time of `link accept`. After the link, new messages reach every device.

To link an iPhone to your identity, or to manage devices from the app, see [Devices in the app](../app/devices.md).

## Next

- [Reference](reference.md#barking-link-offer) for every option of the four commands.
- [Messages](messages.md#sync-with-relays), to send the device list update through relays.
