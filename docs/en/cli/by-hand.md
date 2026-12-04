---
title: Packets by hand
description: Carry Barking packets as files on a USB key, by email or any other way, without a relay, and get the delivery receipts back.
---

A packet does not need a relay. Each one is a self-contained file: the command line writes it, you carry it any way you like, and the recipient's client reads it. This works with no network at all, or alongside relays.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

<!-- figure: by-hand -->

## What a packet file is

- **One packet, one file.** The name is the packet identifier in hexadecimal, followed by `.pkt`, for example `7d14b0e7649779f42ecfd85dc9e30ff7.pkt`.
- **Fixed sizes.** A file is 245 bytes, 1 KiB or 16 KiB. The size says which tier was used, not the length of the text.
- **What it shows.** A 40-byte header in the clear: kind (message or acknowledgement), size tier, hop count, packet identifier, expiry and mailbox. The rest is encrypted. The sender's identity is not in the file.
- **A lifetime.** A packet expires 7 days after it is sealed. Carry it before then.

Anyone who handles the files (a courier, an email provider, whoever finds the USB key) sees what a relay would see in the header. How the files travel can say more than the files: the sender and recipient of an email, for instance, are visible to the email providers.

## A round trip

1. **Write the packets.** Commands that produce packets take `--out <dir>`:

   ```sh
   barking send bob "Meeting moved to Thursday." --out usb/to-bob
   ```

   The same goes for `add`, `invite`, `accept` and `link accept --packets`.

2. **Carry the directory.** A USB key, an email attachment, a file share: anything that delivers the files unchanged.

3. **The recipient reads them and writes the receipts.**

   ```sh
   barking receive usb/to-bob/*.pkt --out usb/to-alice
   ```

   Each message is printed with a line `receipt: <file>`. Reading the same file twice is harmless: the second time, the line says `duplicate`.

4. **Carry the receipts back, and read them.**

   ```sh
   barking receive usb/to-alice/*.pkt
   ```

   Each receipt prints `delivered ✓`, and `barking messages` shows the message as `delivered`.

## Send again what did not arrive

Packets stay in the send queue until their receipt comes back or they expire. To write all of them again:

```sh
barking outbox --out usb/resend
```

```text
usb/resend/50f7cb0160052f68d401dbbed5150fcd.pkt
...
4 packets pending
```

The queue also holds packets that have no receipt of their own, such as the receipts you owe your contacts, and the packets that `accept`, `refuse`, `block` or `link accept` left there. `outbox` writes them all. Sending a packet twice does no harm: the recipient ignores the copy.

## Mixing files and relays

Every packet you write with `--out` is also in the send queue. If you run `barking sync` while it waits there, the client deposits it on relays as well. That is useful to try both ways, but if a packet must never touch a relay, do not sync until its receipt has come back by hand. Once the receipt is read, the packet leaves the queue.

The other way round works too: packets fetched by `sync` and packets read from files go through the same processing. A conversation can use both.

## Next

- [Messages](messages.md), for `send`, `receive` and `outbox` in full.
- [Your first conversation](first-conversation.md), for a complete exchange by files.
