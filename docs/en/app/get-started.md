---
title: Get started
description: Create your identity in the iPhone app, write down your recovery phrase, check it, lock your identity, and allow notifications.
---

The first time you open Barking, you choose how this iPhone gets an identity. Most people create a new one. If you already use Barking on another device, link this iPhone to it instead: see [Devices](devices.md). If you lost your phone, see [Recover on a new iPhone](recover.md).

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

![The welcome screen, with a message on its way to three relays, Create my identity and I already have an identity](../../assets/screens/en/welcome-light.png)

## Create your identity

Creation has four steps, drawn at the top of each screen: **your name**, **your phrase**, **check** and **lock**.

1. **Tap Create my identity.** If you have one already, tap **I already have an identity** instead. The app then asks what you still have: **I still have my other device** links this iPhone to it, **I only have my 24 words** recovers your identity from them.
2. **Type your name.** It travels in your contact card and is shown to your contacts and on your other devices. There is no phone number and no email. You can change it later in Settings › My identity.
3. **Check the device name.** **This device's name** is filled in with the iPhone's model. Your other devices show it in their list of linked devices, and your contacts see it on your contact page. **What your contacts will see** shows both names as you type them.
4. **Tap Create my identity.** The app creates your identity on this iPhone and shows your recovery phrase.

## Write down your recovery phrase

Your recovery phrase is 24 words. They alone let you get your identity back on a new phone, and whoever reads them can become you.

![The recovery phrase screen, with 24 numbered words, the I wrote the 24 words down checkbox and Continue. The words belong to a throwaway demo identity.](../../assets/screens/en/phrase-light.png)

The words belong to a throwaway demo identity.

1. **Write the 24 words on paper, in order.** Keep the paper offline, somewhere safe. Never in a screenshot or a notes app.
2. **Keep a second copy if you want one.** **Print** sends the page straight to a printer. **Encrypted PDF** makes a PDF protected by a password of at least 12 characters; **Suggest a strong password** proposes one. Both ask for Face ID or the passcode first. The PDF is only as safe as its password: keep the password apart from the file.
3. **Tick I wrote the 24 words down, then tap Continue.** Both stay at the bottom of the screen while the words scroll.

The phrase is shown only once: Barking does not keep the words. While the screen is recorded or the app is in the background, the words are hidden. If you take a screenshot, the app warns you to delete it.

## Check three words

The app then asks for three of your words, one per row, to make sure your copy is right.

![Check three words: three rows of words to pick from. The words belong to a throwaway demo identity.](../../assets/screens/en/phrase-check-light.png)

The words belong to a throwaway demo identity.

- **Confirm** checks your choice. If one word is wrong, the app says so: check your copy, or tap **See the 24 words again**.
- **Later** skips the check. The Chats tab then shows **Recovery phrase not confirmed** with **Check now**. The app keeps the words in memory for this check only until it quits: then the banner goes, and the check is no longer possible. **Hide this reminder** erases the words from memory at once, so they can never be shown again.

## Lock your identity

The last step locks your identity on this iPhone. Tap **Use Face ID**, **Use Touch ID** or **Use the passcode**, whichever your iPhone offers. Without a passcode on the iPhone, nothing can lock it: the app says so, and **Continue** goes on. See [Settings](settings.md) for what this lock covers.

**Your identity is ready** then sums up what was done: where the identity was created, whether you checked your phrase, and how the identity is protected. **Add a contact** opens the page for adding one, **Later** opens the app.

## Allow notifications

After this last page, iOS asks whether Barking may send notifications. If you allow them, a new message can wake your iPhone, when the build of the app has a push relay. You can change this later: see [Notifications](notifications.md).

## Next

- [Add your first contact](contacts.md).
- [Verify them](verify.md) before you send anything sensitive.
