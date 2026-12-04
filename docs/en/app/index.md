---
title: iPhone app
description: What the Barking iPhone app does, what it needs, how to install it, and where each task is explained.
---

The Barking app is an end-to-end encrypted messenger for iPhone, with no phone number and no central server. It holds your identity, your contacts and your conversations, and moves sealed packets through relay nodes, like the [command-line client](../cli/index.md) does.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. Do not rely on it for sensitive communications yet. See [Limits](../start/limits.md).

![The Chats tab: the Invitations entry and two contact requests, under a No relay reachable banner](../../assets/screens/en/chats-light.png)

## What you need

- **An iPhone with iOS 26.0 or later.** The app runs on iPhone only.
- **A build of the app.** It has not shipped on the App Store yet. Until it does, you build it from source on a Mac with Xcode: see [Install](../start/install.md#iphone-app) and [Develop: the iOS app](../contribute/develop.md#the-ios-app).
- **At least one relay.** A build can come with relays already listed. Otherwise, add one in the Network tab: see [Network](network.md).

## How the app is organized

The app has four tabs:

- **Chats**: your conversations, the contact requests you received, and **New message**.
- **Contacts**: the people you added, and **Add a contact**.
- **Network**: whether a relay is reachable, what is waiting to leave, **Sync now**, and the relays the app uses.
- **Settings**: linked devices, your identity, notifications, contacts backup, security, blocked contacts, transparency and the app's appearance.

The words used here (identity, contact card, mailbox, packet, relay, safety code) are defined once in [Concepts](../start/concepts.md).

## Pages in this section

| Page | What it covers |
|---|---|
| [Get started](get-started.md) | Creating your identity and keeping your recovery phrase. |
| [Contacts](contacts.md) | Adding someone in person or by link, invitations and requests. |
| [Verify a contact](verify.md) | Comparing the safety code. |
| [Messages](messages.md) | Writing, replying, reacting, disappearing messages, delivery states. |
| [Devices](devices.md) | Linking another iPhone, the admin device, removing a device. |
| [Notifications](notifications.md) | Instant wake-ups, previews, and who sees what. |
| [Network](network.md) | The Network tab, relays, pending packets. |
| [Settings](settings.md) | Your identity, contacts backup, lock, erase, transparency. |
| [Recover on a new iPhone](recover.md) | Getting your identity back with your 24 words. |
| [Help](help.md) | Common questions, error messages, and how to reach us. |
