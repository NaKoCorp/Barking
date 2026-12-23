---
title: Contacts
description: Add someone in the iPhone app in person or with a link, send an invitation, answer contact requests, and rename, block or delete a contact.
---

Barking has no directory and no phone numbers. You add people you know, from their code or a link you got through a channel you trust. Each contact is a contact card: their name, their public keys and their devices (see [Concepts](../start/concepts.md#contact-card)).

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

## Add someone in person

1. **Open Add a contact.** In the Contacts tab, tap **Add a contact**. In Chats, **New message** offers it too.
2. **One of you shows their code, the other scans it.** The sheet has two tabs: **Scan** opens the camera, **My code** shows your QR code. **Show larger** enlarges it.
3. **Check who you are adding.** The app shows the name and the fingerprint from the card. You can type an **Alias (optional)**: the name you see for this contact instead of the one they chose.
4. **Tap Add.** The app then opens the contact's safety code. Compare it now, or tap **Later**: see [Verify a contact](verify.md).

![Adding Sam: the name, the fingerprint, an alias field and the Send an invitation switch](../../assets/screens/en/add-contact-light.png)

## Add someone at a distance

In **My code**, **Share my link** shares a `barking://card#…` link that holds your card. Send it through a channel you trust. When your contact opens it on an iPhone with Barking, the add screen opens with your card, as if they had scanned your code.

A card is valid for about a month: its keys change every week, and past 37 days the app refuses it with **This card is too old. Ask for a new one.** Send a fresh link rather than an old one. A card carries no secret: it lets someone write to you, not read your messages. But a link from a channel you do not trust could carry someone else's card. That is why you compare the safety code afterwards.

## Invitations

**Send an invitation** is on by default at every add. Your card then goes, encrypted, to the other person's devices, and you show up in their Chats as a contact request. Without an invitation, they see your messages only once they have added you.

On the contact's page, the **Invitation** section says where it stands: **Invitation sent**, **No answer**, **Accepted** or **No invitation sent**. You can send it again once a day: before that, the button says **Possible in** and the hours left. The button reads **Send an invitation**, **Resend the invitation** or **Invite again**, depending on that state; if the person deleted you, a new invitation lets them add you back.

If your card is too large to travel as an invitation, or the invitation could not leave, the app says so and offers **Show my code**: add each other in person instead.

## Answer a contact request

A request shows in Chats with the tag **Invitation** and the name the person gave. That name is not verified: anyone can choose any name.

![A contact request from “Alice”: the declared name, a small drawing of an invitation arriving through a relay, the safety code and the history](../../assets/screens/en/request-light.png)

Open it to see the safety code and the history of the request, then choose:

- **Accept** adds the person to your contacts and opens the conversation. You can set an alias first. Compare the safety code with the person before you accept, aloud.
- **Hide** moves the request to **Invitations**, an entry at the top of Chats. **Show in the list** brings it back.
- **Decline** closes the request. Nothing is sent: they are not told. A new invitation from them brings it back.
- **Block** drops their invitations and messages from now on. They are not told. You can unblock them in Settings › Blocked contacts.

If the declared name is the same as one of your contacts', the request warns you with **Same name as one of your contacts**.

## Manage a contact

Tap a contact in the Contacts tab, or the name at the top of a conversation, to open their page.

- **Alias**: rename the contact for you only. Return saves it.
- **Avatar**: choose a photo or an emoji. Your linked devices get it, not the contact.
- **Block this contact**: their messages stop reaching you and the conversation leaves your chats, on all your devices. They are not told, but their messages stay marked as not delivered on their side. To undo it: Settings › Blocked contacts › **Unblock**.
- **Delete this contact**: they leave your contacts on all your devices. They are not told, and the conversation history is kept.

Deleting a conversation from Chats is different: the messages are erased on all your devices, and the person stays in your contacts.

## Next

- [Verify a contact](verify.md) with the safety code.
- [Messages](messages.md): write to them.
