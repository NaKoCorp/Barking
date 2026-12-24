---
title: Messages
description: Write, reply, react, send GIFs and disappearing messages in the iPhone app, read delivery states, retry, and delete a message.
---

A message you send is sealed on your iPhone, deposited on relays, and fetched by your contact's devices, each of which sends back a receipt. The app shows where each message is on that path.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

## Write a message

Open a conversation from Chats, or tap **New message** and pick a contact. Type in the **Message** field and tap **Send**. A message holds up to 4,000 bytes of text; a counter shows up as you get close.

What you write is end-to-end encrypted: only your contact's devices and your own can read it. While the app is open, it syncs every 15 seconds with a conversation open, and every 60 seconds otherwise.

Touch and hold a message for its actions:

- **Reply** quotes it above your next message. On a reply, **Show original** jumps to the quoted message.
- **React** adds an emoji; you can add up to 20 on one message.
- **Copy** copies the text.
- **Details** opens the delivery of the message (see below).
- **Delete** removes it (see below).

## Send a GIF, sticker, clip or meme

The smiling face in the field (VoiceOver reads **GIFs and stickers**) opens the media sheet: tabs for **GIFs**, **Stickers**, **Clips** and **Memes**, and one search field. Tap an item to see it larger with its title and tags, then tap **Send**. While media are off, the tab shows Klipy's warning instead, with **Not now** and **Use Klipy**. A build without a Klipy key says **GIFs are unavailable in this version**.

The message carries only Klipy's identifier for the item, encrypted like text. Your contact's phone loads the item from Klipy if they turned media on; otherwise it shows **GIF · from Klipy, off**, and a tap opens the warning. Klipy sees your IP address and what you send and show: see [Security](../security/index.md#gifs-stickers-clips-and-memes-iphone-off-by-default) and [Settings](settings.md#media).

## Disappearing messages

The hourglass next to the field sets a delay for the next messages: **No delay**, 5 minutes, 1 hour, 1 day, 1 week, or **Custom…** (from 1 minute to 7 days). A disappearing message is erased from your devices that long after it is sent, and from your contact's devices that long after they read it. The field says so before you send.

Your contact can still take a screenshot. A notification never shows the text of a disappearing message.

## Delivery states

Each message you send shows one state:

| State | What it means |
|---|---|
| **Pending** | Sealed and saved on your iPhone, waiting for a relay. |
| **On the network** | Deposited on relays. It waits there until your contact's devices fetch it. |
| **Awaiting acceptance** | On the network, but your contact has not accepted your invitation yet. |
| **Received** | Your contact's device confirmed it (two checkmarks). |
| **Not delivered** | No confirmation came back before the message expired, about 7 days after it was sealed. |
| **Rescue prepared** | None of your contact's devices confirmed it. A rescue copy, which they can read even on a new phone, is waiting for a relay or has left. It expires about 7 days after it was prepared. If it had left and no confirmation came back, the app asks the relays that held it: once they confirm that it is gone, the message leaves this state, usually for **Not delivered**, which offers **Retry**. If they cannot all be checked within a day of the expiry, it stays in this state. |

**Details** shows each step with its time: sealed on this iPhone, deposited on which relay, received on which of your contact's devices. Under a relay, **Could see** says what that relay could learn: a sealed packet for a mailbox that changes every day, its size, and the IP address of whoever deposited it. Not the sender, not the text.

Above the steps, a small drawing shows the path: your iPhone, the relays that took the message, three at most, and your contact. It shows only what your iPhone recorded. Once a receipt has arrived, a line says that your iPhone does not know which relay it was picked up from. At the largest text sizes, the drawing gives way to the steps.

![The details of a message that was not delivered: the drawing of its path, the delivery steps, the reason, Retry and the contact's devices](../../assets/screens/en/message-not-delivered-light.png)

A message that was not delivered offers **Retry**, in its actions and in its details. To see everything waiting to leave, open the Network tab: see [Network](network.md#pending).

## Delete a message

**Delete** asks first, and says what will happen, depending on where the message is:

- **Pending**: it has not left this iPhone; your contact will not receive it. The button is **Delete and cancel**.
- **On the network**: your contact will still receive it.
- **Received**: your contact keeps their copy.

The deletion applies to all your linked devices. It never erases the copy on your contact's devices.

To delete a whole conversation, swipe it in Chats. The messages are erased on all your devices, and the person stays in your contacts.

## Next

- [Notifications](notifications.md): be told when a message arrives.
- [Network](network.md): relays and pending packets.
