---
title: Recover on a new iPhone
description: Get your Barking identity back on a new or reset iPhone with your 24 words, and what comes back with it.
---

Your identity lives in your recovery phrase. With the 24 words, a new iPhone becomes you again. Your message history does not come back: it exists only on your devices.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

> [!TIP]
> If you still have another linked device, link the new iPhone from it instead: you keep your contacts, and can bring your history along. See [Devices](devices.md#link-a-new-device).

## Recover with your 24 words

![Recover with 24 words: what comes back and what does not, then 24 numbered fields](../../assets/screens/en/recover-light.png)

1. **On the welcome screen, tap I already have an identity, then I only have my 24 words.**
2. **Enter your words.** Type them in the 24 fields, in order. A word that is not in the word list is marked. If the phrase is in the clipboard, **Paste the 24 words** fills the fields and clears the clipboard.
3. **Check the device name.** **This device's name** is what your other devices and contacts will see.
4. **Tap Recover.** The button counts the words that are in the word list, such as **Recover (24/24)**, and the small marks above it fill in with them. If the words do not match an identity, the app says so: check your copy.

## What comes back

The screen says it before you type: your identity comes back, your contacts too if you had turned on their backup, your message history does not.

The app then looks for a contacts backup on the nodes (see [Contacts backup](settings.md#contacts-backup)). If none answers, it tries the relays of the [backup relay list](network.md#backup-relay-list), and says **Looking for other relays…** meanwhile (this version trusts no signer yet, and skips this step). Then it says what it found:

- Contacts found: your contacts come back, and Barking sends them your new card. **Continue** opens the app.
- No backup: your contacts were not backed up. Those who write to you will appear in Invitations; add the others with their code. **Add a contact** or **Later**.
- The nodes did not answer, or the backup could not be opened: nothing is lost. **Try again**, or **Continue without** and retry later from Settings › Contacts backup.
- Your identity is still locked, because Face ID was cancelled for example: Barking needs it to look for the backup. **Try again** asks for it again; **Continue without** leaves the search for later, in Settings › Contacts backup.

Whatever the result, your message history does not come back. Without a backup, your contacts can still reach you: their messages arrive as rescue copies (see [Settings](settings.md#rescue-key-and-identity)).

## When the old data cannot be read

If this iPhone was restored from a backup of another iPhone, Barking cannot read the data it finds, and says **Barking could not open your data**. It offers **Link to an existing device** and **Recover with 24 words**. Either one first erases the unreadable data, once you confirm with **Erase and continue**.

## Next

- [Get started](get-started.md): keeping your phrase safe.
- [Help](help.md).
