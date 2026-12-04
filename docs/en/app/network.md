---
title: Network
description: The Network tab of the iPhone app, from relay reachability and Sync now to pending packets, adding, sharing, removing and blocking relays.
---

The Network tab shows how your messages travel: whether a relay is reachable, what waits to leave this iPhone, and which relays the app uses. Relays keep your sealed messages until your contacts fetch them.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Relays can see the IP addresses of the clients that connect to them: a relay that holds a conversation's mailbox can link the address that deposits a packet to the address that fetches it. A client keeps asking for each daily mailbox for 10 days. See [Limits](../start/limits.md#what-a-relay-sees).

![The Network tab: Internet unreachable, 4 packets pending, Sync now, and no relay yet with + Add a relay](../../assets/screens/en/network-light.png)

## Status and Sync now

The **Internet** card says whether a relay answered at the last sync: **Reachable**, **Unreachable · nothing is lost**, **Not synced yet** or **Checking…**, with the time of the last sync.

**Sync now** runs a sync at once: it deposits what waits to leave, fetches what waits for you and sends the receipts. The app also syncs on its own while it is open. The lines under the button show what the sync did.

## Pending

The line above **Sync now** (**Nothing pending**, or a number of packets) opens **Pending**: everything still on this iPhone.

- **Your messages**: each message with its recipient, how long it has waited and when it expires. Swipe one, or tap **Select**, to delete it, or tap **Cancel all** for all of them. Deleting a message here cancels it: your contact will not receive it.
- **Sync**: receipts for your contacts, copies and updates for your other devices, your card for your contacts. Barking sends them on its own, and they cannot be deleted here.

## Internet relays

The list shows the relays in use. Tap one to see who hosts it and how it behaves with this iPhone:

- **Reliability** and **Latency**, measured by your iPhone alone and sent to no one. A relay that fails loses your iPhone's trust and wins it back over time. Your messages are always left with several relays at once.
- **Origin**: the host and country the relay declares, compared with the app's own list of addresses, without asking anyone.
- **What it does**: how much room it has left (**Fill**), how many phones it can still wake (**Subscriptions**), whether it reaches its **Push relay**, and its **Version**.
- **Addresses**: its IPv4 and IPv6 addresses.

Each **What does it mean?** link explains the value next to it.

### Add a relay

Tap **+ Add a relay**, then fill in the relay's **Identifier** (52 characters) and **Address** (`ip:port`), or tap **Scan a relay QR code** or **Paste a relay link**. Then tap **Add**. The identifier is what `barking-node status` prints on the relay (see [Operate a relay](../server/operate.md)).

Opening a `barking://node#…` link on the iPhone asks **Add this relay?** directly.

### Share a relay

Touch and hold a relay in the list for **Share this relay**, which shares its link, or **Show its QR code**. The relay's page has **Share this relay** too. Another phone can then add the same relay.

### Remove or block a relay

At the bottom of a relay's page:

- **Remove** takes it out of the list. A relay that came with the app no longer comes back at launch; **Restore the default nodes** brings it back.
- **Block this node** stops all contact with it at once. What it keeps for you is fetched through the other copies, and wake-ups set on it stop. Blocked relays are listed under **Blocked nodes**.

Both ask first, and warn you if few usable relays would be left. **Other known nodes** lists the relays found on the network that the app does not use at the moment.

## Next

- [Run a relay](../server/index.md).
- [Messages](messages.md#delivery-states): what the delivery states mean.
