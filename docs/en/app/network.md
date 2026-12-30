---
title: Network
description: The Network tab of the iPhone app, from relay reachability and Sync now to pending packets, relays that do not answer, the backup relay list, adding, sharing, removing and blocking relays.
---

The Network tab shows how your messages travel: whether the network answers, what waits to leave this iPhone, and which relays the app uses. Relays keep your sealed messages until your contacts fetch them.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Relays can see the IP addresses of the clients that connect to them: a relay that holds a conversation's mailbox can link the address that deposits a packet to the address that fetches it. A client keeps asking for each daily mailbox for 10 days. See [Limits](../start/limits.md#what-a-relay-sees).

![The Network tab: a drawing of the iPhone with what waits beside it and lit paths to four relays, The network answers with Sync now, one message waiting for Sam that expires in 5 hours, and the relays in use](../../assets/screens/en/network-light.png)

## Status and Sync now

A drawing opens the page: your iPhone, up to four of the relays it uses, and a block for each packet that waits, up to fifteen. The paths are lit when the network answered at the last sync, and dim otherwise. The shape of a relay says how reliable it has been, as in the list below. The drawing does not say which relay answered or holds a message: your iPhone does not show what it does not know.

Under it, a sentence says how the network is, with the time of the last sync:

- **The network answers**, **Not synced yet** or **Syncing…**.
- **No relay answers**: your messages wait on this iPhone, and Barking tries again on its own while the app is open. The app may say why: see [When no relay answers](#when-no-relay-answers).
- **Looking for other relays…**: no relay answered, and the app tries those of the [backup relay list](#backup-relay-list).
- **Could not sync just now**: something on this iPhone stopped the sync, for example its database was busy. This says nothing about the relays. Your messages wait on this iPhone, and Barking tries again on its own while the app is open.
- **No relay in use**: the app knows some relays, but uses none of them yet. A sync may find one it can use.
- **No relay**: add one, or restore those that came with the app. Until then, nothing can leave.
- **Relays unavailable**: the app could not read its list of relays. Try again.

**Sync now** runs a sync at once: it deposits what waits to leave, fetches what waits for you and sends the receipts. The app also syncs on its own while it is open. **Technical details**, at the bottom of the page, has the lines of the last sync run from this page, on opening it or with **Sync now**, and the date of the moderation list.

## When no relay answers

A message under **No relay answers** says where the problem seems to be. Your messages wait on this iPhone meanwhile.

| Message | What it means | What to do |
|---|---|---|
| **No internet connection** | The iPhone has no network. | Nothing: the app syncs again once the network is back. |
| **Check your connection** | Neither a relay nor the site of the [backup relay list](#backup-relay-list) answered. A Wi-Fi network whose sign-in page is still waiting reads this way too. | Check the connection, then tap **Try again**. |
| **Internet works, but no relay answers…** | The site answered, no relay did. This network may block the relays, or they are down. | Go to another network first, then tap **Sync now**. If that fails, tap **Scan a relay QR code**. |

The last two come from the download of the backup relay list, and stand for 15 minutes. When the iPhone changes network, **Internet works, but no relay answers…** goes away until the next download: the relays may answer there. **Scan a relay QR code** stays. This version never shows them: it downloads no list yet. Without a recent download (the list is turned off, or its site was asked too recently), the page only says **No relay answers**. The site can also be blocked while your connection works: **Check your connection** is a hint, not a proof.

### Scan a relay's QR code

The code comes from someone whose Barking still reaches a relay:

1. **On their iPhone**, they open the Network tab, touch and hold a relay in the list, then tap **Show its QR code**.
2. **On yours**, tap **Scan a relay QR code** and point the camera at it. If they sent you the link instead (**Share this relay**), copy it and tap **Paste a relay link**.
3. **Confirm.** The app asks **Add this relay?** and shows its address. Tap **Add**.

The app then asks that relay, syncs, and says what came of it: **This relay answers**, **This relay does not answer** (another one does), or **Relay added. No relay answers for now, check your connection.** The relay stays in the list in every case. Once it answers, the app finds other relays through it.

**Scan a relay QR code** shows here only when the relays seem to be at fault. **+ Add a relay** offers the same scan at any time.

## Pending

The card under **Sync now** says how many messages wait, and shows the three that expire first: for whom, since when, and the time left. It never shows their text. A line under them counts the packets of the sync. Tap its title to open **Pending**: everything still on this iPhone.

- **Your messages**: each message with its recipient, how long it has waited and when it expires. Swipe one, or tap **Select**, to delete it, or tap **Cancel all** for all of them. Deleting a message here cancels it: your contact will not receive it.
- **Sync**: receipts for your contacts, copies and updates for your other devices, your card for your contacts. Barking sends them on its own, and they cannot be deleted here.

![Pending: a drawing of the iPhone with what waits beside it, one message for Sam with the time it has left, the sync packets, and Cancel all](../../assets/screens/en/pending-light.png)

## Relays in use

The list shows the relays in use, with their reliability, country and latency. Tap one to see who hosts it and how it behaves with this iPhone:

- **Reliability** and **Latency**, measured by your iPhone alone and sent to no one. A relay that fails loses your iPhone's trust and wins it back over time. Your messages are always left with several relays at once.
- **Origin**: the host and country the relay declares, compared with the app's own list of addresses, without asking anyone.
- **What it does**: how much room it has left (**Fill**), how many phones it can still wake (**Subscriptions**), whether it reaches its **Push relay**, and its **Version**.
- **Addresses**: its IPv4 and IPv6 addresses.

Each **What does it mean?** link explains the value next to it.

### Add a relay

Tap **+ Add a relay** (**Add a relay** when there is none), then fill in the relay's **Identifier** (52 characters) and **Address** (`ip:port`), or tap **Scan a relay QR code** or **Paste a relay link**. Then tap **Add**. The identifier is what `barking-node status` prints on the relay (see [Operate a relay](../server/operate.md)).

Opening a `barking://node#…` link on the iPhone asks **Add this relay?** directly.

### Share a relay

Touch and hold a relay in the list for **Share this relay**, which shares its link, or **Show its QR code**. The relay's page has **Share this relay** too. Another phone can then add the same relay.

### Remove or block a relay

At the bottom of a relay's page:

- **Remove** takes it out of the list. A relay that came with the app no longer comes back at launch; **Restore the default nodes** brings it back.
- **Block this node** stops all contact with it at once. What it keeps for you is fetched through the other copies, and wake-ups set on it stop. Blocked relays are listed under **Blocked nodes**.

Both ask first, and warn you if few usable relays would be left. **Other known nodes** lists the relays found on the network that the app does not use at the moment.

## Backup relay list

When no relay answers, the app tries the relays of a signed list. It usually has one already: relays pass it on after a sync. If none of its relays answers, the app downloads the list from www.nakocorp.com, tries the relays it names, then syncs again if one answered.

> [!NOTE]
> This version trusts no signer yet, so it asks for no list and never contacts the site. All of this starts with the version that carries the key of a signer.

- **Only when no relay answers.** While one answers, the app does not contact the site. It does so only while it is open, and leaving the app stops the search. It downloads the list at most every 6 hours after a valid list, and every 15 minutes after a failure. **Sync now** and **Try again** follow the same delays.
- **Who sees it.** GitHub, which hosts the site, then sees your IP address and can tell that you use Barking.
- **The switch.** **Backup relay list**, under the relays, is on by default. Off, the app never contacts the site, and the list comes from relays only. Turning it off stops a search under way. It applies to this iPhone, not to your other devices.
- **The count.** [Transparency](settings.md#transparency) shows, for each day, how many times the site was contacted.

A relay you blocked, or a relay that came with the app and that you removed, is never contacted this way. The list helps only if a relay it names can be reached: it is of no use on a network that blocks all UDP. See [Security](../security/index.md#the-signed-relay-list).

## Next

- [Run a relay](../server/index.md).
- [Messages](messages.md#delivery-states): what the delivery states mean.
