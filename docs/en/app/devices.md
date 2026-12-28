---
title: Devices
description: Use one identity on several iPhones, link a new device with two QR codes and a file, move the admin role, remove or disconnect a device.
---

One identity can have up to eight devices. Each device has its own keys, and your devices keep each other up to date: messages sent, contacts, blocks, verified marks, the device list. Your contacts write to all of them.

> [!WARNING]
> Barking is a prototype. It has not been externally audited, and relays can see the IP addresses of the clients that connect to them. See [Limits](../start/limits.md).

Settings › Linked devices lists your devices, with **this device**, **admin** and the date each one was added, and shows how many of the 8 you use.

![Linked devices: this iPhone, tagged this device and admin, 1 of 8 devices, Link a new device and Disconnect this device](../../assets/screens/en/linked-devices-light.png)

## The admin device

The device where you created or recovered your identity holds the root key: it is the **admin**. Only the admin can link a new device, remove one, or hand the role over. On the other devices, Linked devices says **Only your admin device can link new ones**.

## Link a new device

You need both devices in hand. The exchange goes offer, request, acceptance, then a file that finishes the link. On both phones, a line of three stops says where you are: **1st code**, **2nd code**, **file**. Each instruction says which phone it is for.

<!-- figure: link-device -->

1. **On the admin device, open Settings › Linked devices › Link a new device.** It shows a code, valid for 10 minutes and usable once.
2. **On the new iPhone, tap I already have an identity on the welcome screen, then I still have my other device.** Give the device a name, then scan the code on the admin device. The new iPhone then shows a code of its own.
3. **On the admin device, tap Scan the new device's code** and scan it.
4. **Confirm the link.** The admin device asks **Link** with the new device's name. Tick **Transfer encrypted history** to bring your messages along, then tap **Link**.
5. **Send the link file.** Tap **Send the link file** and hand the `.barkinglink` file to the new device over a channel you control: AirDrop between your own devices, for example. The file works once, within a day. On the new device, the file opens in Barking, or tap **Open the link file**.
6. **On the new iPhone, read what is ready.** The last page says what is on it: your identity, your contacts and, if you brought the history, messages from your other device. **Add a contact** or **Later** opens the app; the iPhone may then ask to allow notifications.

![Link a device: three stops, 1st code, 2nd code and file, then what to do on the new device, the link code and the time it has left, and what to do next on this one](../../assets/screens/en/link-device-light.png)

The link file holds your contacts and, with the history, your messages, encrypted with a secret from the first code. Do not send it through email or a cloud folder. Once the link is done, your contacts learn your new device list and write to the new device too.

If something goes wrong, the app says why and offers **Start again**: the code expired (**This offer has expired.**), was already used (**This offer was already used.**), or the two codes do not belong together (**These codes do not belong together.**).

## Move the admin role

On the admin device, **Make admin** next to another device hands the root key over to it. This device loses the admin key once the other one has received it; until then, the device shows **Transfer pending**. Your contacts backup goes with the role: an erase that is not finished goes on from the new admin device.

## Remove a device

On the admin device, **Remove** next to a device takes it out of your list. It no longer receives or sends your messages. A removed device can still read what it has, but no longer send: it shows **This device was removed from your account**, with **Reset this device**, which erases its chats and history. You can then link it again.

## Disconnect this device

**Disconnect this device** asks first, then depends on the device:

- **Not the admin**: your other devices remove this one, then everything on this iPhone is erased.
- **The admin, with other devices**: you choose the next admin (**Choose the next admin**). It receives the admin key and removes this device, then everything on this iPhone is erased. If the handover does not finish, nothing is erased and this device stays admin.
- **The admin, alone**: everything on this iPhone is erased. Your contacts are not told. You will need your 24 words to get your identity back.

## From the command line

The command-line client links devices with four files instead of codes: see [Devices](../cli/devices.md) in the command-line section.

## Next

- [Recover on a new iPhone](recover.md), when you have no other device.
- [Security](../security/index.md#your-devices): what each device holds.
