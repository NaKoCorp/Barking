---
title: Settings
description: The Settings tab of the iPhone app, covering your name and code, media, contacts backup, app lock, erasing, blocked contacts, transparency and appearance.
---

The Settings tab gathers what concerns you and this iPhone rather than one conversation. [Linked devices](devices.md) and [Notifications](notifications.md) have their own pages; **Network and relays** opens the [Network](network.md) tab.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

## Appearance and language

**Appearance** switches between **System**, **Light** and **Dark**. **Language** shows the app's language (English or French) and opens the iPhone's Settings, where you change it.

## My identity

**My identity** shows your name, your fingerprint and your code.

- **Edit** changes your name. It travels in your contact card: your contacts see the new name once your card reaches them.
- **Fingerprint** identifies you: a contact sees the same one when they add you.
- **My code** is the QR code a contact scans to add you, with **Share my link**: see [Contacts](contacts.md).

## Media

**Media** turns on GIFs, stickers, clips and memes from Klipy. It is off by default, and the page says **Off, Barking never contacts Klipy**. Turning on **Use Klipy** first shows what Klipy receives: tap **Use Klipy** to turn it on, or **Not now** to leave it off. Turning it off takes effect at once. Read [what Klipy can learn](../security/index.md#gifs-stickers-clips-and-memes-iphone-off-by-default) before you turn it on.

Once it is on, **In chats** holds two switches, both off by default:

- **Load automatically**: each item in a conversation is requested from Klipy as soon as it shows. Off, you tap each one to load it.
- **Play clips with sound**: clips start with sound. The ring/silent switch still mutes them.

These settings apply to all your linked devices. **Who sees what ›** opens the [Transparency](#transparency) page on the media service.

## Contacts backup

Off by default. When you turn it on with **Turn on backup**, the app keeps an encrypted copy of your contact list on relay nodes, so that a phone recovered with your 24 words gets your contacts back (see [Recover on a new iPhone](recover.md)).

- **Backed up**: your contacts, their aliases, compared codes, blocks, and removed contacts, so they don't come back.
- **Never backed up**: messages, photos, invitations.
- **What nodes can see**: an encrypted block whose size is rounded (16 KB to 1 MB), the time of each write, that these writes come from the same person, and the IP address of whoever writes. Not your identity, not your contacts.

The copy is kept 90 days after the last write, and is written while the app is open on the iPhone that holds your phrase. A contact list over 1 MB cannot be backed up. Whoever has your phrase can read your contact list.

**Turn off and erase from the network** asks the nodes to erase it. Until they all have, your devices show **Being erased** and how many nodes are left. The app tries again by itself while it is open on the iPhone that holds your phrase, and **Retry erasing** tries at once. A node that never answers cannot confirm: it drops its copy by itself, 90 days after the last write at the latest. Turning the backup on again ends the erase and writes a new copy.

After a recovery, **Go on without your backup** erases nothing from the nodes: they may keep the old encrypted copy up to 90 days. **Who sees what ›** opens the [Transparency](#transparency) page on the relays.

## Security

![Security: the Lock Barking switch, Rescue key and identity, and Erase Barking](../../assets/screens/en/security-light.png)

### Lock Barking

With **Lock Barking** on, Face ID, Touch ID or the iPhone's passcode opens the app. **Lock after** sets when it locks once you leave it: **Immediately**, **1 min**, **5 min** or **1 h**. Messages keep arriving; while the app is locked, notifications only say “New message”. The lock needs a passcode on the iPhone: without one, the app asks you to set it first.

### Rescue key and identity

Your identity and the rescue key are locked behind Face ID (or the passcode) on this iPhone. The line says whether they are **Protected by Face ID**, **Not protected** (no passcode on the iPhone), or **Kept on your admin device**. If the key that locked them is gone, for example after the iPhone's passcode was removed, the line says **Locked: its key is gone**, and **Lock again with your 24 words** locks them again.

The rescue key lets your contacts reach you after you change phones without a backup: their messages then arrive as rescue copies. Whoever has your phrase can read these copies.

### Erase Barking

**Erase Barking** deletes everything on this iPhone. Press and hold it for 2 seconds, then confirm. Your contacts are not told, and you will need your 24 words to get your identity back. To leave your other devices in order first, use **Disconnect this device** in [Linked devices](devices.md#disconnect-this-device).

## Blocked contacts

**Blocked contacts** lists the people you blocked. A blocked contact's messages are dropped without being shown, and nothing is sent to them. They are not told, but their messages stay marked as not delivered on their side. **Unblock** undoes it.

## Transparency

**Transparency** shows what this phone did, and who could see it. It stays on this iPhone and is never sent.

![Transparency: the map Who sees what, its seven points with the media service, Apple and the wake-up relay off, and the card of the relays, with what they see, do not see and can work out](../../assets/screens/en/transparency-light.png)

- **Who sees what**: a map of seven points: you, the relays, your contact, the wake-up relay, Apple, the media service and NakoCorp's [admission desk](../server/admission.md#what-the-gate-sees). Touch one to read what it sees, does not see, can work out and keeps. A point you turned off is dim and marked **off**; if its setting could not be read, it is marked **unavailable**. The relays' card also says what GitHub sees when the app downloads the [backup relay list](network.md#backup-relay-list). At the largest text sizes, the seven cards replace the map.
- **Where my data is**: an encrypted database on this iPhone (SQLCipher), its key protected by the Secure Enclave or the keychain, nothing in clear on the nodes, and the journal kept 30 days.
- **Wake-ups**: see [Notifications](notifications.md#who-sees-what).
- **Journal**: each event, such as a packet sealed, deposited or fetched, with what a relay could see. **Keys and devices** filters key changes, devices added or removed, and unreadable messages: the events to watch first. A day on which the app contacted the site of the [backup relay list](network.md#backup-relay-list) also shows how many times.

## Licenses

**Licenses** lists the data and font the app ships with: the IP address base by DB-IP (CC BY 4.0) used to check where relays run, and the Fira Code font.

## Next

- [Recover on a new iPhone](recover.md).
- [Security](../security/index.md): how Barking protects your data.
