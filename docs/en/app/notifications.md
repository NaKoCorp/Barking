---
title: Notifications
description: How a new message wakes your iPhone, what a notification shows, what the relay and Apple can see, and how messages arrive without notifications.
---

Barking has no account server that knows who you are. To wake your iPhone when a message arrives, the app leaves a sealed wake-up token on the relays that hold your mailboxes, and a push relay asks Apple to wake the phone. The phone then fetches and decrypts the message itself: the notification carries no content.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Relays can see the IP addresses of the clients that connect to them, and the push relay sees your device's push token. See [Limits](../start/limits.md#what-apple-sees-with-notifications).

## How a wake-up works

<!-- figure: wake-path -->

1. **The app subscribes.** It seals your iPhone's push token for the push relay and leaves it on the node that holds your mailbox, with the push relay's address. The node cannot open the token.
2. **A message arrives.** The node hands the sealed token to the push relay, at most once a minute.
3. **Apple wakes the phone.** The push relay opens the token and asks Apple's push service (APNs) to wake your iPhone.
4. **The phone fetches.** Barking fetches the packet from the relays, decrypts it on your iPhone and shows the notification.

The details, for people who run a push relay, are in [Push relay](../server/push.md).

## Settings › Notifications

![Settings › Notifications in a build without a push relay: Instant notifications greyed out, the Who sees what link, Notify invitations and the three preview choices](../../assets/screens/en/notifications-light.png)

- **Instant notifications**: on, a node asks the relay to wake this iPhone when a message arrives. Off, messages arrive when you open the app or during an iOS refresh.
- **Notify invitations**: off, an invitation still arrives in your list, without a notification.
- **Preview**: what a notification shows. **Name and text**, **Name only**, or **“New message”**. While the app lock is on, a notification always says “New message”. A disappearing message never shows its text.

Until you answer the iOS question, the screen offers **Allow notifications**. If notifications are off in the iPhone's Settings, it offers **Open iPhone Settings**.

## A build needs a push relay

The push relay is fixed when the app is built (see [The app side](../server/push.md#the-app-side)). A build without one shows **No wake-up relay in this build**, and instant notifications stay off. Messages still arrive, as below.

## Without instant notifications

The app fetches messages:

- when you open it, then every 15 seconds with a conversation open and every 60 seconds otherwise;
- when iOS grants it a background refresh. The app asks for one no sooner than an hour later; iOS decides when it runs. A refresh that finds something new shows one notification, with the same preview rules.

## Who sees what

**Who sees what ›**, under the switch, opens the map of the [Transparency](settings.md#transparency) page on Apple. For wake-ups:

- **The node**: a mailbox, an opaque sealed token and the push relay's address.
- **The push relay** (**Wake-up relay** in the app): that a node asks to wake a token, which node, when, and whether it is for a message or a receipt. It also sees your push token once it opens it.
- **Apple**: that your iPhone receives a Barking push, when, and whether it is for a message or a receipt.

None of them sees the sender or the content. Below the map, **Wake-ups** shows the state of wake-ups, the nodes holding a subscription (one that has not confirmed its withdrawal yet stays listed until the subscription expires; one you blocked is no longer listed, though it may still hold the subscription until then), and the time of the last wake handled.

> [!IMPORTANT]
> A node that cooperates with the push relay or with Apple can link a mailbox to your iPhone. Turning **Instant notifications** off prevents it once the nodes have dropped your subscription. The app withdraws it at its next syncs; a node it cannot reach may keep it up to 9 days.

## Next

- [Settings](settings.md): the app lock, which hides previews.
- [Limits](../start/limits.md): what relays can see.
