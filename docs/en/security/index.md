---
title: Security
description: The Barking threat model, or what each party can see or do, from your device to relays, the push relay, Apple and the release pipeline.
---

This page describes who handles what in Barking, and what each party can learn or do. It is the reference behind the shorter [Limits](../start/limits.md) page.

> [!WARNING]
> Barking is a prototype. It has not been externally audited. Relays can see the IP addresses of the clients that connect to them. Do not rely on it for sensitive communications.

<!-- figure: trust-boundaries -->

Four boundaries matter: your devices, which hold the keys; the relays, which hold sealed packets; the push path through Apple, which only wakes iPhones; and the release pipeline, which builds the binaries you run.

## Cryptography

- **Session setup.** PQXDH: X25519 key agreements combined with an ML-KEM-768 encapsulation, so that recording traffic today and breaking X25519 later is not enough to read it.
- **Messages.** A Double Ratchet with encrypted headers: each message has its own key, and keys move forward as the conversation goes on.
- **First message.** The PQXDH message is itself sealed to the recipient's key with a hybrid X25519 and ML-KEM-768 seal, so relays do not see the sender's identity key, even if they break X25519 later.
- **Key rotation.** Each device renews its signed prekey and its ML-KEM key every 7 days (the app while in the foreground, the command-line client at each `barking sync`), keeps the retired ones for 30 days, then destroys them. Contacts learn the new keys on their own. A card more than 37 days old is no longer used to open a session.
- **Identity.** Ed25519 keys. The root key is derived from the 24-word recovery phrase and signs the certificate of each device and the list of devices.
- **Relay connections.** QUIC, with TLS 1.3 for the handshake and only the hybrid group `X25519MLKEM768`, with no fallback to X25519 alone. A client accepts a relay only if its key matches the node identifier it expects; no certificate authority is involved.
- **Not post-quantum.** Signatures (Ed25519), the Double Ratchet once a session runs, the Secure Enclave key that wraps the iPhone's database key (P-256), and the connections to Apple and Klipy, which Barking does not control. Rescue keys, derived from the recovery phrase, do not rotate.
- **No older versions.** This version does not talk to apps, relays or local databases of releases before these changes: an earlier database is treated as absent, and cards and invitations made before are refused.

## Your devices

Your devices are the only place where messages exist in the clear, and where the keys live.

- **Storage.** An encrypted SQLCipher database. The command-line client derives its key from your passphrase with Argon2id (64 MiB, 3 passes). The iPhone app keeps its database key in the keychain, available after the first unlock and on this device only, wrapped by a Secure Enclave key when the phone has one.
- **The root key on iPhone.** The seed of the root key is sealed, with a hybrid X25519 and ML-KEM-768 seal, to a key that needs Face ID or the passcode, so neither a stolen database nor the notification extension can open it.
- **The recovery phrase.** Whoever holds it holds your identity. Keep it offline.
- **A compromised device** (malware, an unlocked phone in someone else's hands) is out of scope: it sees what you see.

## Contacts

A contact card is signed by its owner's root key. That does not prove the card comes from the person you think. The **safety code**, 12 groups of 5 digits computed from both fingerprints, does: compare it in person or over a channel you trust. Until you do, someone who handed you a forged card could read what you send to it.

## Relays

A relay stores sealed packets and hands them over. It can neither read them nor forge their content, but it sees:

- the IP address of each client, while it is connected;
- the cleartext header of each packet: kind (message or acknowledgement), size tier, hop count, packet identifier, mailbox, expiry;
- which mailboxes a client asks for, and when;
- the IP address that deposits a packet into a mailbox and the IP address that fetches it: a relay responsible for a conversation's mailbox can link the two, and so tell that two addresses are in contact (a client keeps asking for each daily mailbox for 10 days);
- that an acknowledgement answers a given message;
- that a first message waits for a given person, if it also holds that person's contact card.

A relay can also refuse packets, drop them or go offline. Packets are copied between the nodes responsible for a mailbox, and a client keeps a reliability score for each node and tries others.

The relay software (`barking-node`) never writes an IP address to its logs. Someone else's relay may run modified software: what it keeps is out of your control.

## The push path (iPhone)

- The app seals its push token to the hybrid X25519 and ML-KEM-768 key of a push relay (`barking-push`) and leaves it on the relay that holds its mailbox. That relay cannot open the token.
- When a packet arrives, the relay forwards the sealed token to the push relay, at most once a minute per subscription. The push relay, which accepts tokens only from relays, opens it and asks Apple's push service (APNs) to wake the phone.
- The push relay sees your device's push token, when it is woken, and whether it is for a message or a receipt. It stores nothing and logs no address, mailbox or token.
- Apple sees that your phone is woken, and when, under at most two labels per device and day (messages and receipts), which name no mailbox. The notification carries no message content: the phone fetches and decrypts the packet itself.

## The signed relay list

When none of the relays a client knows answers, it needs others to try. It takes them from a signed list: 1 to 32 relays, each with its identifier and its address, signed with Ed25519 by a signer whose key is built into Barking. A list is valid for 90 days at most.

> [!NOTE]
> The table of signers is still empty in this version (`SIGNERS` in `crates/barking-proto/src/relay_list.rs`): clients and relays ask for no list and contact no site for one. What follows starts with the version that carries a signer.

- **Relays carry the list.** They download it, check it and serve it. After a sync, a client asks three relays at most, at random, for a newer one, about once a day. It checks the signature, the dates and the number itself: a relay cannot alter or make up a list. It can only withhold it, or serve an old one that is still valid.
- **The site is contacted only when no relay answers.** The client first tries the relays of the list it holds. If they are silent too, it downloads the list from `www.nakocorp.com`: at most every 6 hours after a valid list, and every 15 minutes after a failure. The iPhone app does so only while it is open, and stops when you leave it; the command-line client only during `barking sync`.
- **Who sees your IP address.** GitHub, which hosts the site, sees it and can tell that you use Barking. The request says only `Barking`, without identifier, version or cookie, and follows no redirect. Your network and your DNS resolver can see that the device looks for `www.nakocorp.com`. The relays of the list that the client tries see your IP address, as any relay does.
- **The switch.** **Backup relay list**, in the app's Network tab, is on by default. Off, the site is never contacted, and the list comes from relays only. Turned off during a search, it stops that search. It applies to this iPhone alone. `barking sync --no-web-list` does the same for one run.
- **Transparency** counts these contacts, day by day, and keeps the count for 90 days. A download counts once the phone has opened a connection, whoever answered. One cut off before an answer counts too, because it may have left the phone: the site stayed silent, time ran out, or a relay answered meanwhile. What does not count: a download with no network, a name not resolved, a connection refused, or one that the other end closed while encryption was being set up.

What the list does not do:

- **One signer for now: the maintainer.** Nothing balances that signer's choice: it can favour its own relays, or name only those. A listed relay still has to prove its identifier when the client connects, and can read no more than any other relay.
- **The signers change only with a new version.** Adding, replacing or removing a key takes an update of the app, the command-line client and the relays.
- **A network that blocks all UDP blocks the list's relays too.** Clients reach relays over UDP only: the list may arrive, its relays stay out of reach.
- **The site can be down or blocked** like the relays. A client that holds no valid list and reaches neither has only the relays it is given by hand or by a contact's card.

## GIFs, stickers, clips and memes (iPhone, off by default)

The app can show GIFs, stickers, clips and memes from Klipy, a US company. They stay off until you accept a warning in **Settings › Media**, and work only in builds that carry a Klipy key. Once on, the phone connects to Klipy directly: Klipy receives your IP address, which reveals your approximate location, your searches, and which items you send and show, and when. By matching these requests, Klipy can work out who you exchange them with. Your messages and contacts stay encrypted and are never sent to Klipy: a message with a GIF carries only the item's Klipy identifier and size, sealed like any other message. Barking does not control what Klipy does with this data.

- **The setting is shared.** Turning it on or off applies to all your linked devices.
- **Off means no contact.** While it is off, Barking never contacts Klipy, and a GIF you receive shows as a placeholder.
- **Loading.** With **Load automatically** off (the default), each item in a conversation is requested only when you tap it.
- **Transparency** counts, day by day, how many times this phone contacted Klipy, without what was searched or shown. A request counts once the phone has opened a connection to Klipy, whatever the answer; one that never reached Klipy (no network, Klipy's name not resolved, connection refused) does not.

## Reports, exclusions and the identity stamp

- **The frank.** When a device seals a message, it commits to its content with a fresh salt and signs the commitment with its device key; the commitment travels inside the encrypted message. The recipient checks it on receipt and keeps it. A report can then prove to NakoCorp that the contact's device sent the reported text, at the date it says. **Cost: deniability.** Anyone who receives a message holds a proof, transferable to anyone, of who wrote it. An attachment's key and plaintext hash are kept out of the report, so a report cannot confirm a guessed file.
- **The report file.** Built on the device, never written to disk, and attached to an e-mail the person sends themselves. It is encoded with postcard and sealed with the hybrid X25519 and ML-KEM-768 seal to NakoCorp's moderation key. It holds the reported contact's card (with the names of its devices), the reporter's fingerprint, and up to 100 chosen messages. NakoCorp verifies each one with `barking report open`. Mail providers see the e-mail's clear body (the contact's code, the reason, the description), not the file.
- **The moderation bulletin.** A JSON list of excluded identities, one hash per identity and a date, signed with Ed25519 and published on nakocorp.com. Relays fetch it and serve it in protocol 8; clients ask up to three relays when theirs is more than an hour old, and keep the newest valid one. The keys that sign it are built into the app; a retired key is refused for ever. **Costs:** a central power (NakoCorp can cut an identity off from the official app; the bulletin and its history are public, and an exclusion can be contested), an online key (it signs in the site's CI: compromising that repository lets someone exclude anyone until the key is retired; an offline reserve key replaces it), and published identifiers (whoever knows a fingerprint can tell whether it is excluded).
- **Enforcement.** The same check answers for blocks and exclusions: packets from an excluded identity are dropped without acknowledgement, and a device refuses to send to an excluded contact, or anything at all when its own identity is excluded. Only what the user sends is refused: the protocol's own traffic (receipts, updates of the device's own contact card) still goes to an excluded contact. It carries nothing the user wrote. The transparency log records each bulletin applied and each packet dropped for an exclusion, without the fingerprint. A modified client can ignore the bulletin.
- **The appeal.** An excluded identity contests by e-mail with a dated statement signed by one of its devices, with its certificate, which proves it controls the identity. NakoCorp answers within 7 days. The appeal carries the identity's signed device list. A device removed since still signs a valid appeal with a list from before its removal. That device was the identity's once, so it is still the excluded identity that appeals. `barking appeal verify` gives the bulletin entry the appeal is about; NakoCorp matches it against the exclusion's source by hand.
- **The identity stamp.** Argon2id over the root public key and a nonce, with 8 MiB of memory, one pass, one lane, until enough leading bits are zero: about a minute on the oldest supported iPhone, sometimes four. It is in the card and verifies on its own. **Cost: an entry cost**, about a minute before the first contact request. It prices mass-produced identities; it does not make an identity rare.
- **The introduction secret.** A 16-byte secret in the card, shared by all your devices, enters the derivation of your introduction mailbox. Renewing your card draws a new one: whoever saw an old card can no longer find where to leave you a first message.

### The moderation keys

Three keys were created at the key ceremony (`scripts/moderation-key-ceremony.sh`). Their private halves are held by NakoCorp; the public halves are below. A key id is the first 8 bytes of the SHA-256 of the public key, in hex.

| Key | Role | Key id |
|---|---|---|
| Moderation | Report files are sealed to it (X25519 + ML-KEM-768, 1216 bytes) | `69f70909cf6ecbdc` |
| Bulletin | Signs every moderation bulletin, in the site's deployment (Ed25519) | `43d9b95e045eff10` |
| Reserve | Kept offline; signs only a bulletin that retires the bulletin key (Ed25519) | `91f6be137a901075` |

Bulletin key:

```text
a7fdf7d1be6d66c08417120d8da081f06f6281d4cf9a08a32c48bb7a48aa6cfe
```

Reserve key:

```text
7fefc93e248d3d38fa459915a18f0da92eae2afaaf6bf8c556e7c42a04c6d897
```

Moderation key:

```text
c24b4b7c0579ebfd3df94094832af635730b25a07a28f7cefcfd5705ea45a34598163e8b824053d16c8299859feaa7f9945de590c91be3668530935fe51a000d3844fa7b2772baf06cb87de50494b3b33dca72ccc617e726419b505b59503a143aa421dc293f3a42cac095923594c6f5121f712312b7960bf195771307932a955ca2b17f7946b81abfb0158ac44a5de8902eddc8c133164c45535675fc7c9e31496fb17aa9576233d02be408512229368d83a069a30d1f7a7e2bfc2f36b07e385524e56aa3774a2012a81f90000928aa7fdd249cb5600a064a1cfdc46c3572a78a85c0bfaabff81605f64ab7985a635ec1852b6605d98638dc58b0ad2516125066f23ab02db96699691cefb98d7ef26a38141eb52121ab123656cc36f9f680b9405465a079af9940f31ca85453c8c1ec93d91a7d4f35a5f7eb625b67a77272aabcf905a013443a797ce599b4283b3fab316cad25cf43ac0b1cb4473c0bc786ccb7c91474ce610ca4f074654640296440e2b819f920105d7857d47ccf95330d0c2744a3911c5a6abd84e41456810df42a4e63187bc7eb2e6c9926d22a2223365c4b0070fd3264b3a2c24d0824a40cb1458b12a090532b235c762988ad402f9eca30fd9c5d245c0c5e2917fe0651d8fb25031b79f9e4217b58b8b64b43736ba48226553436ae00e86bef491ebb433b997945d6499fd32934da588c5fd380d3b0058ca44932b1161ab56620b650248007bccc11197b7ecfc6a8822ca60ef74e2ea249b5723ae0252422f70f0e7097983c684eda5dd8409e7f069ed5164678d752951b6a7b617106f8b792249fec8ab8dffa06a9db1517281144c02d70c7069d507a44e1c613d48ea778386e273378f02e7e21cbd2fa27c067b8cb83cdae92c37e91c36df4272be22f98307a968b721312933703cf54f9ce436acec8a7283bd624384110a383a8cf5305f41abd14804a4634430d1312fb1351409138af8bc1483a2ca22934d64618a7b5a34f4a1e4736b7f2d5ab74770f28250c556a6ffc32391c232bd44b8b9980af82585ca2456807281d957951110b31cc02ba12dc6842149de7e70165e13d9da11f81ca6799021e2f7c2a994bbb9d808a7025bf0a1436ca4a63dbd9a96794ae9013bf512b53a85a969fd5647d113a2aaa9db4a83e0167782152c89404871236b055f8b74ba63cef9319b25110415c60c26c5378a88b76cc942ffc3fb2b9a8b94709571b721f344707c69d4ad3ac1977a87cd659155abc121c9e01ba83e37583ba020025cb756fca9e4935491f7c8dfb1a2151c8b707f1093dbc1eb76a92bcd1aa1a87ad68d260ef8298ea928792a9b07b0c719d839882dc3f41d122966668e2780bd30aacada2943a89b8da0c776d98ce7777c0ed242c92760870ebae2279a7460425f7bc6104a41cfbe061cb1c60b0dccee458ae1e5487d2e1702ea274a6676cf9f41e7c88c992e5272d00390962ca8686b5d22c078f9bc75348706161c677e824ebe92f2f29594641a5fc994e6838b88bccaf479228ca9600dc12a056d17899769dbf818ed59926f7782deae058e7a30d46c821314085b2f86904a97c08e814ff050a9d5b89c54626865643f616ae7c9204c0bcc8a19b4323e0752e55afae62343ae499a0e833ecbb03749b42e9d99228f736a3c0c24c88a564efe001def7794c885fede98c436bee0859125c45340f88c28fb60d7139a2cd
```

The bulletin and reserve keys are built into the app, the relays and the CLI (`PINNED_KEYS` in `crates/barking-packet/src/bulletin.rs`); the moderation key is in the iPhone app's `Info.plist` (`BarkingModerationPublic`). To check a key id yourself:

```sh
printf '%s' <public key in hex> | xxd -r -p | shasum -a 256 | cut -c1-16
```

## The release pipeline

No maintainer key signs a release. Binaries and images are built by the release workflow on GitHub, which attests them. GitHub is therefore the root of trust of the checksums and attestations, and the reproducible build is the counter-check: anyone can rebuild a release from its tag and must get the same bytes. See [Verify a release](verify.md).

An app installed from the App Store cannot be checked against the source code: Apple encrypts and re-signs each binary.

## Not covered yet

- An external security audit.
- Hiding client IP addresses from relays (Tor or a mixnet). That is what would stop a relay from linking the address that deposits a packet to the address that fetches it.
- Automatic, authenticated updates.

To report a vulnerability, see [Report a vulnerability](report.md).
