---
title: Help
description: Answers to common questions and error messages in the Barking iPhone app, and how to reach us or report a problem.
---

**Need help?** Write to [support@nakocorp.com](mailto:support@nakocorp.com). Say which iPhone and which iOS version you use, and what the app shows.

> [!IMPORTANT]
> Never send anyone your recovery phrase, not even us. We will never ask for it: whoever has your 24 words can become you.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. Do not rely on it for sensitive communications yet. See [Limits](../start/limits.md).

## Getting the app

### Is Barking on the App Store?

Not yet. Until it is, the app is built from source on a Mac with Xcode: see [Install](../start/install.md#iphone-app). It needs an iPhone with iOS 26.0 or later.

## Sending and receiving

### Chats says “No relay reachable.”

No relay answered at the last sync. Your messages wait on your iPhone and leave when a relay answers. One that no relay accepts within about 7 days expires: see [Not delivered](#my-message-says-not-delivered). Check your connection, then open the Network tab and tap **Sync now**. The tab may say whether your connection or the relays are at fault: see [When no relay answers](network.md#when-no-relay-answers).

### Chats says “Could not sync just now.”

Something on this iPhone stopped the last sync: the relays are not at fault. Your messages wait on your iPhone, and Barking tries again on its own while the app is open. If the banner stays, close the app and open it again. See [Network](network.md).

### The Network tab says “No relay”

The app knows no relay. A build can come with relays already listed; this one did not. Add one by hand with **Add a relay**, or open a relay link someone shared with you. See [Add a relay](network.md#add-a-relay).

### My message stays Pending

It is sealed and saved on your iPhone, but no relay has accepted it yet. Same answer as above: check the network and tap **Sync now**.

### My message says Not delivered

None of your contact's devices confirmed it before it expired, about 7 days after you sent it. Their phone may have stayed offline, or they may have stopped using Barking. If its details say it never left this iPhone, no relay accepted it in time: check the Network tab. Tap **Retry** in the message's actions to send it again.

### My message says Awaiting acceptance

Your contact has not accepted your invitation yet. Your messages reach them once they do. If they did not receive it, the conversation offers **Resend**, once a day.

### I do not get notifications

Open Settings › Notifications.

- **No wake-up relay in this build**: the build of the app has no push relay, so instant notifications are not available. Messages arrive when you open the app.
- **Notifications are off in the iPhone's Settings**: tap **Open iPhone Settings** and allow them.
- Otherwise, check that **Instant notifications** is on.

See [Notifications](notifications.md).

## Contacts

### “This is not a Barking card”

The QR code or the link you opened does not hold a Barking contact card. Ask your contact to show **My code** again, or to send **Share my link**.

### “This card is too old. Ask for a new one.”

The card comes from an earlier version of Barking, or its keys are more than 37 days old: the keys in a card change every week, so a card is valid for about a month. Ask your contact to show **My code** again, or to send **Share my link** again.

### “This is your own card”

You scanned your own code. Scan your contact's code instead.

### “You blocked this person”

You blocked this person before. Unblock them in Settings › Blocked contacts, then add them again.

### “The camera is not available”

Barking has no access to the camera. Allow it in the iPhone's Settings, or ask your contact for their link.

### “Your card is too large for an invitation”

Your card could not travel as an invitation. Add each other in person: tap **Show my code** and let your contact scan it.

### “This message needs a newer version of Barking”

Your contact uses a newer version of the app. Install a newer build of Barking to read this message.

## Devices and recovery

### After an update, Barking starts again from the beginning

This version is not compatible with the data of earlier versions: the app erases it and starts as on a new iPhone. Recover your identity with your 24 words (see [Recover on a new iPhone](recover.md)), then ask your contacts for a new card. Relays and contacts on earlier versions cannot reach you, and you cannot reach them.

### I lost my iPhone

If you have another linked device, remove the lost iPhone from it (Settings › Linked devices › **Remove**), then link the new iPhone. Otherwise, recover with your 24 words: your identity comes back, your message history does not. See [Recover on a new iPhone](recover.md).

### I lost my recovery phrase

Nobody can give it back to you: Barking does not keep it, and neither do we. As long as you still have a device with your identity, keep using it, and keep at least two devices linked. Without the phrase and without a device, the identity is lost.

### “These 24 words do not match an identity”

One word is wrong or out of order. Check each word against your copy. A word that is not in the word list is marked.

### Linking says “This offer has expired” or “This offer was already used”

A link code is valid for 10 minutes and works once. Tap **Start again** on both devices.

### Linked devices says “Only your admin device can link new ones”

Only the admin device can link a new one. Start from the device tagged **admin** in Settings › Linked devices.

### “This device was removed from your account”

Another of your devices removed this one. It can still read, but no longer send. Tap **Reset this device**, then link it again from your admin device.

## Security and data

### “Set a passcode on the iPhone first”

The app lock relies on the iPhone's passcode. Set one in the iPhone's Settings, then turn on **Lock Barking**.

### “Barking could not open your data”

If the screen says **Unlock the phone and try again**, your data is safe: unlock the iPhone and tap **Try again**. If it says the iPhone can no longer read your data, for example after restoring a backup from another iPhone, see [When the old data cannot be read](recover.md#when-the-old-data-cannot-be-read).

### Security says “Locked: its key is gone”

The key that locked your identity on this iPhone is gone, for example after its passcode was removed. Tap **Lock again with your 24 words**.

### What can others see?

Your contacts see your name, your card and your messages. Relays see sealed packets, their size class, and the IP addresses of the clients that connect to them: a relay that holds a conversation's mailbox can link the address that deposits a packet to the one that fetches it. A client keeps asking for each daily mailbox for 10 days. If instant notifications are on, the push relay sees your iPhone's push token and when it is woken. Apple sees when your iPhone is woken. If you turned on media in Settings › Media, Klipy sees your IP address, your searches, and which GIFs, stickers, clips and memes you send and show (see [Security](../security/index.md#gifs-stickers-clips-and-memes-iphone-off-by-default)). See [Limits](../start/limits.md), and Settings › Transparency in the app.

## Report a problem

- **A bug or a question**: [support@nakocorp.com](mailto:support@nakocorp.com), or an issue on [GitHub](https://github.com/NaKoCorp/Barking/issues). Say which iPhone and iOS version you use, and never include your recovery phrase.
- **A security vulnerability**: report it privately, as described in [Report a vulnerability](../security/report.md).

See also the [privacy policy](https://www.nakocorp.com/en/privacy/).
