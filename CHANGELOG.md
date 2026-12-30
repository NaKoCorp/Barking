# Changelog

## [0.18.0](https://github.com/NaKoCorp/Barking/compare/v0.17.0...v0.18.0) (2026-12-30)


### Features

* a pending backup erase follows the admin role and finishes by itself ([#250](https://github.com/NaKoCorp/Barking/issues/250)) ([f2e6e34](https://github.com/NaKoCorp/Barking/commit/f2e6e343a1ccea0279a88a940bd32bc9645f966c))
* **agent:** a hosted machine reports to one address ([#238](https://github.com/NaKoCorp/Barking/issues/238)) ([0d6eda8](https://github.com/NaKoCorp/Barking/commit/0d6eda86027c55a5a5faf933d4816a0fac47f16b))
* **agent:** the agent of a hosted machine, which reports and obeys nothing ([#234](https://github.com/NaKoCorp/Barking/issues/234)) ([29ff3ee](https://github.com/NaKoCorp/Barking/commit/29ff3eeeb71c951d7a9748019bea7565a2402121))
* **deploy:** a hosted machine that installs and locks itself ([#235](https://github.com/NaKoCorp/Barking/issues/235)) ([865790b](https://github.com/NaKoCorp/Barking/commit/865790b7d34237768eafaf5c4f9e095e0a791f8b))
* **ios:** Blanche on empty, failed and locked screens ([#229](https://github.com/NaKoCorp/Barking/issues/229)) ([ad422d8](https://github.com/NaKoCorp/Barking/commit/ad422d8ea17d214a78696d8b5c01d8aaff6a79b6))
* **ios:** creating an identity, step by step ([#226](https://github.com/NaKoCorp/Barking/issues/226)) ([b0820b6](https://github.com/NaKoCorp/Barking/commit/b0820b6457462c2fe1fb9835b7730a50515738d5))
* **ios:** pixel icons ([#223](https://github.com/NaKoCorp/Barking/issues/223)) ([9e7e7d2](https://github.com/NaKoCorp/Barking/commit/9e7e7d2eb85849a0cea75bc4746427112f4fdd3f))
* **ios:** see what happens to your data ([#237](https://github.com/NaKoCorp/Barking/issues/237)) ([2085e6e](https://github.com/NaKoCorp/Barking/commit/2085e6e1cfab269ce3c7461ae1801455e6de9881))
* **ios:** the dot sky, Welcome ([#225](https://github.com/NaKoCorp/Barking/issues/225)) ([24511b4](https://github.com/NaKoCorp/Barking/commit/24511b4d434903c9d0c399278be35d62d807bcee))
* **ios:** the network, its relays and what waits, at a glance ([#242](https://github.com/NaKoCorp/Barking/issues/242)) ([76ffdd7](https://github.com/NaKoCorp/Barking/commit/76ffdd753cc62ea96e13cae2baab48929f4cfa49))
* **ios:** the path a message really took ([#231](https://github.com/NaKoCorp/Barking/issues/231)) ([91acb60](https://github.com/NaKoCorp/Barking/commit/91acb60ba95bb9448afcf91935614199feb5553e))
* **ios:** transfer and recovery, guided ([#228](https://github.com/NaKoCorp/Barking/issues/228)) ([87f349d](https://github.com/NaKoCorp/Barking/commit/87f349d21ccaad5f50e256755c482e52ff4b1fb5))
* **machine:** signed formats of a hosted machine's reports ([#233](https://github.com/NaKoCorp/Barking/issues/233)) ([2f85d0e](https://github.com/NaKoCorp/Barking/commit/2f85d0e46c2afeea7e60cf8f193a346c3cf550b1))
* **release:** publish the agent and the machine's install script ([#236](https://github.com/NaKoCorp/Barking/issues/236)) ([65895f4](https://github.com/NaKoCorp/Barking/commit/65895f49bcb32170d2f809670cab8890a63feafd))
* signed relay lists, and a Network page that says why no relay answers ([#257](https://github.com/NaKoCorp/Barking/issues/257)) ([4b08cc3](https://github.com/NaKoCorp/Barking/commit/4b08cc3e008aa21478881a1007921f81bd0884dd))


### Bug Fixes

* **agent:** packages left half installed stay in the inventory ([#244](https://github.com/NaKoCorp/Barking/issues/244)) ([2b6edee](https://github.com/NaKoCorp/Barking/commit/2b6edee4553aa969a3f4bbd35a46371d0d41ef22))
* **core:** linked devices learn every answer to a re-invite ([#215](https://github.com/NaKoCorp/Barking/issues/215)) ([0e4a4b4](https://github.com/NaKoCorp/Barking/commit/0e4a4b4ea795de61e45ee734a8201b25ef79ae7a))
* **core:** rescue copies and wake subscriptions are followed to their end ([#246](https://github.com/NaKoCorp/Barking/issues/246)) ([9f21820](https://github.com/NaKoCorp/Barking/commit/9f21820c93f9d9ef1e79299fc4770bda252fd970))
* **deps:** update rust crate rpassword to v8 ([#248](https://github.com/NaKoCorp/Barking/issues/248)) ([9c7e0d0](https://github.com/NaKoCorp/Barking/commit/9c7e0d068772abe87097a6580c29b67ed17a04f0))
* **ios:** a departure ends, and notifications are asked ([#232](https://github.com/NaKoCorp/Barking/issues/232)) ([1147558](https://github.com/NaKoCorp/Barking/commit/11475586d0442a7667a354f1c94a1c9ded93fa94))
* **ios:** a removed device is told so ([#230](https://github.com/NaKoCorp/Barking/issues/230)) ([f11f7a5](https://github.com/NaKoCorp/Barking/commit/f11f7a550dacc24d14bcccccc59a238e6402591c))
* **ios:** what the review of the redesign found ([#245](https://github.com/NaKoCorp/Barking/issues/245)) ([49bc1b1](https://github.com/NaKoCorp/Barking/commit/49bc1b1267a9261537e425fad968f8bd308d77d4))
* Klipy media checks and follow-ups before production ([#217](https://github.com/NaKoCorp/Barking/issues/217)) ([47ceb9b](https://github.com/NaKoCorp/Barking/commit/47ceb9bc20c828e08337551408e8cf0e80523e17)), refs [#111](https://github.com/NaKoCorp/Barking/issues/111)
* **node:** keep the moderation bulletin across restarts ([#209](https://github.com/NaKoCorp/Barking/issues/209)) ([dfcdd3c](https://github.com/NaKoCorp/Barking/commit/dfcdd3cd15e4dfcd1dd0d9dd52e79482ad98159a)), refs [#165](https://github.com/NaKoCorp/Barking/issues/165)

## [0.17.0](https://github.com/NaKoCorp/Barking/compare/v0.16.1...v0.17.0) (2026-12-18)


### Features

* **fleet:** unattended-upgrades also upgrades Docker; CLI test fetches no bulletin ([#192](https://github.com/NaKoCorp/Barking/issues/192)) ([6974006](https://github.com/NaKoCorp/Barking/commit/697400670554d7e5f80dfec4817c858cfead5c11))
* **ios:** universal links for cards and relays ([#204](https://github.com/NaKoCorp/Barking/issues/204)) ([7100a22](https://github.com/NaKoCorp/Barking/commit/7100a221ba2643732efdc611bb8bc8f022bcb548))


### Bug Fixes

* **core:** linked devices follow the invitation state after Invite again ([#202](https://github.com/NaKoCorp/Barking/issues/202)) ([e330258](https://github.com/NaKoCorp/Barking/commit/e330258799ace92b7e1015bbd9fe9eb03d63692f))
* **deps:** update rust crate rusqlite to 0.44.0 ([#157](https://github.com/NaKoCorp/Barking/issues/157)) ([113937e](https://github.com/NaKoCorp/Barking/commit/113937e60c63d3c8d2c3869b62718f8d89f2e591))
* **dht:** drop the netcup server from the built-in bootstrap list ([#207](https://github.com/NaKoCorp/Barking/issues/207)) ([1264e3e](https://github.com/NaKoCorp/Barking/commit/1264e3edf8a0723a1ff63a2195fd49a5b6fdda7d))
* **dht:** drop the netcup server from the built-in bootstrap list, it is now a dev server ([1264e3e](https://github.com/NaKoCorp/Barking/commit/1264e3edf8a0723a1ff63a2195fd49a5b6fdda7d))
* **ios:** subscribe to push right after permission, and show setup progress ([#64](https://github.com/NaKoCorp/Barking/issues/64)) ([#190](https://github.com/NaKoCorp/Barking/issues/190)) ([cbd9939](https://github.com/NaKoCorp/Barking/commit/cbd9939b197e27c5debcf470f705bc12a171abb8))
* **proto:** resume an interrupted proof-of-work search ([#205](https://github.com/NaKoCorp/Barking/issues/205)) ([f14efc9](https://github.com/NaKoCorp/Barking/commit/f14efc953afa0c5aa6bd77af6a1c5a74f62e8e3a))

## [0.16.1](https://github.com/NaKoCorp/Barking/compare/v0.16.0...v0.16.1) (2026-12-16)


### Bug Fixes

* **fleet:** check accepts a migrated gate whose first seed has not started ([#187](https://github.com/NaKoCorp/Barking/issues/187)) ([b16af51](https://github.com/NaKoCorp/Barking/commit/b16af5144c0147adb2c808bda28a187708083b91))

## [0.16.0](https://github.com/NaKoCorp/Barking/compare/v0.15.0...v0.16.0) (2026-12-16)


### Features

* **node:** origin from the IP base when Team Cymru does not answer ([#185](https://github.com/NaKoCorp/Barking/issues/185)) ([524315e](https://github.com/NaKoCorp/Barking/commit/524315e1d71105ed8bc6e155fd09fdf03ab84ec1))


### Bug Fixes

* **gate:** the image listens on [::]:4435, so the gate answers over IPv6 too ([#184](https://github.com/NaKoCorp/Barking/issues/184)) ([2b2f513](https://github.com/NaKoCorp/Barking/commit/2b2f513692e40dc57d14a5593ceffe4d10094e38))

## [0.15.0](https://github.com/NaKoCorp/Barking/compare/v0.14.2...v0.15.0) (2026-12-16)


### Features

* **gate:** copies serve the same day keys, derived from a shared seed, on UDP 4435 ([#181](https://github.com/NaKoCorp/Barking/issues/181)) ([b5e0fa3](https://github.com/NaKoCorp/Barking/commit/b5e0fa3d83762b99f568339ef3df3e6a18e25ca7))
* **scripts:** fleet, one inventory for NakoCorp nodes, relays and gates ([#182](https://github.com/NaKoCorp/Barking/issues/182)) ([68f4852](https://github.com/NaKoCorp/Barking/commit/68f48521f49010d20336ad224ea5c5ace0a59392))

## [0.14.2](https://github.com/NaKoCorp/Barking/compare/v0.14.1...v0.14.2) (2026-12-15)


### Bug Fixes

* **docker:** the release-test image pins libcurl 8.24.0 ([#170](https://github.com/NaKoCorp/Barking/issues/170)) ([c5d6636](https://github.com/NaKoCorp/Barking/commit/c5d6636920fba15c26b7c9ff5cd4bbb2fbba7306))
* **ios:** a video stays near its estimate on the iPhone's encoder, and ffmpeg metadata is counted ([#169](https://github.com/NaKoCorp/Barking/issues/169)) ([96a775b](https://github.com/NaKoCorp/Barking/commit/96a775bb83d67a65aa7d2e69950c3bcec82411a6))
* **node:** a node declares the country of the IP base, not Cymru's registry country ([#178](https://github.com/NaKoCorp/Barking/issues/178)) ([3f0a627](https://github.com/NaKoCorp/Barking/commit/3f0a62759ce2a2ee1935d57a8e95943b29633411))
* token batches for a client with no contact, and the batch measured on an iPhone ([#164](https://github.com/NaKoCorp/Barking/issues/164)) ([#179](https://github.com/NaKoCorp/Barking/issues/179)) ([6181194](https://github.com/NaKoCorp/Barking/commit/61811949fe3bcaade03d8f4e4d1cc353c70fbd45))

## [0.14.1](https://github.com/NaKoCorp/Barking/compare/v0.14.0...v0.14.1) (2026-12-15)


### Bug Fixes

* anti-abuse follow-ups of [#164](https://github.com/NaKoCorp/Barking/issues/164) — lot 2.5, the moderation key in every build, limits and schema docs ([#166](https://github.com/NaKoCorp/Barking/issues/166)) ([faca250](https://github.com/NaKoCorp/Barking/commit/faca25094c07b00fcbed3f8c322da0af5b84c66e))

## [0.14.0](https://github.com/NaKoCorp/Barking/compare/v0.13.1...v0.14.0) (2026-12-14)


### ⚠ BREAKING CHANGES

* envelopes without a frank are refused, texts no longer fit tier S (M instead), MAX_SYNC_SEEN drops to 13, and the store is v16 with no migration from older versions.

### Features

* anti-abuse — franks and reports, identity stamps, moderation bulletin, exclusions and appeal ([#156](https://github.com/NaKoCorp/Barking/issues/156)) ([f668a9e](https://github.com/NaKoCorp/Barking/commit/f668a9ea630fb95580b85e3b4ef2a76a174f2eae))


### Bug Fixes

* **release:** release-please bumps barking-gate in Cargo.lock ([#161](https://github.com/NaKoCorp/Barking/issues/161)) ([0773218](https://github.com/NaKoCorp/Barking/commit/0773218c9f81dfe12e6b30e653be845175778cf8))

## [0.13.1](https://github.com/NaKoCorp/Barking/compare/v0.13.0...v0.13.1) (2026-12-11)


### Bug Fixes

* **node:** origin lookup retries soon, built-in bootstrap lists the public relays ([#150](https://github.com/NaKoCorp/Barking/issues/150)) ([2fccb77](https://github.com/NaKoCorp/Barking/commit/2fccb77f8e641edecb14a297f79367c0b3e629c7))

## [0.13.0](https://github.com/NaKoCorp/Barking/compare/v0.12.0...v0.13.0) (2026-12-10)


### ⚠ BREAKING CHANGES

* **attachments:** chunk delete signatures, deposit proofs and attachment references change; nodes and apps must be updated together. The node schema v6 gains chunk groups in place.
* **core:** attachment groundwork — encrypted chunk store, transfers, re-upload ([#130](https://github.com/NaKoCorp/Barking/issues/130))
* **core:** automatic resend of messages and invitations ([#127](https://github.com/NaKoCorp/Barking/issues/127))

### Features

* **core:** attachment groundwork — encrypted chunk store, transfers, re-upload ([#130](https://github.com/NaKoCorp/Barking/issues/130)) ([e721de8](https://github.com/NaKoCorp/Barking/commit/e721de8120e3c7602c2ccef32cfe108d531e41bb))
* **core:** automatic resend of messages and invitations ([#127](https://github.com/NaKoCorp/Barking/issues/127)) ([5c83d83](https://github.com/NaKoCorp/Barking/commit/5c83d83e568c7820a52b6b7b05e1d24d66ee67df))
* **ios:** Face ID lock step in onboarding, GitHub star and sponsor rows, clip mute and My code fixes ([#123](https://github.com/NaKoCorp/Barking/issues/123)) ([6c3d2d0](https://github.com/NaKoCorp/Barking/commit/6c3d2d02df72d5f4f1e29569b9ea13584fafe602))
* **ios:** Face ID opens the identity only when it is needed ([#126](https://github.com/NaKoCorp/Barking/issues/126)) ([100e131](https://github.com/NaKoCorp/Barking/commit/100e131c234016113fee8b76679af233fc4c9e53))
* **ios:** file attachments — pick, send as is, Quick Look and share ([#140](https://github.com/NaKoCorp/Barking/issues/140)) ([9bdcb3d](https://github.com/NaKoCorp/Barking/commit/9bdcb3d5096ea2eabf15ab46617e883ed5cc2f83))
* **ios:** photo attachments — albums, preview, viewer, camera, save and share ([#133](https://github.com/NaKoCorp/Barking/issues/133)) ([ea47856](https://github.com/NaKoCorp/Barking/commit/ea478564c51b6c7f26feb6fa06b6b93bff568f98))
* **ios:** share to Barking from the iOS share sheet (partie G) ([#142](https://github.com/NaKoCorp/Barking/issues/142)) ([aa8b73d](https://github.com/NaKoCorp/Barking/commit/aa8b73d3eb99dfe5472a7fa2e5f0b4db06390f35))
* **ios:** video attachments — compress, send, play, save and share ([#135](https://github.com/NaKoCorp/Barking/issues/135)) ([05d08f0](https://github.com/NaKoCorp/Barking/commit/05d08f091157df4924124ed186a7956d7f275c17))
* **ios:** voice messages — record, review, send, play, chain and lock screen ([#137](https://github.com/NaKoCorp/Barking/issues/137)) ([259a1f8](https://github.com/NaKoCorp/Barking/commit/259a1f84fac1003375434bb519d24080fec20ee4))


### Bug Fixes

* **attachments:** attachment security review fixes ([#146](https://github.com/NaKoCorp/Barking/issues/146)) ([b2e42fb](https://github.com/NaKoCorp/Barking/commit/b2e42fb7e532a104e779e72008ff73c6504bb967))
* **deps:** ecdsa 0.17.1 replaces 0.17.0, yanked from crates.io ([#145](https://github.com/NaKoCorp/Barking/issues/145)) ([e2f3da5](https://github.com/NaKoCorp/Barking/commit/e2f3da5c4c448f39aee4e94809be1ab20051a987))
* **deps:** ecdsa 0.17.1 replaces 0.17.0, yanked from crates.io, which cargo-deny refuses ([e2f3da5](https://github.com/NaKoCorp/Barking/commit/e2f3da5c4c448f39aee4e94809be1ab20051a987))
* **ios:** attachment screens meet the partie H design rules (contrast, reserved space, one ring, one curve, AX sizes) ([#143](https://github.com/NaKoCorp/Barking/issues/143)) ([9be87ee](https://github.com/NaKoCorp/Barking/commit/9be87eeac974f13f3ec8cf088cb4ad4694145f7a))
* main builds again after the rustls, alpine and lockfile updates ([#149](https://github.com/NaKoCorp/Barking/issues/149)) ([fcac52f](https://github.com/NaKoCorp/Barking/commit/fcac52f78b1c974eb94b340c8399d91513b366dc))

## [0.12.0](https://github.com/NaKoCorp/Barking/compare/v0.11.0...v0.12.0) (2026-12-06)


### ⚠ BREAKING CHANGES

* post-quantum hardening (hybrid X25519+ML-KEM-768, prekey rotation, security scan fixes) ([#121](https://github.com/NaKoCorp/Barking/issues/121))

### Features

* post-quantum hardening (hybrid X25519+ML-KEM-768, prekey rotation, security scan fixes) ([#121](https://github.com/NaKoCorp/Barking/issues/121)) ([eb22cdd](https://github.com/NaKoCorp/Barking/commit/eb22cddd7c9181b8f224df68506ea381118e7bd0))

## [0.11.0](https://github.com/NaKoCorp/Barking/compare/v0.10.0...v0.11.0) (2026-12-04)


### ⚠ BREAKING CHANGES

* Klipy stickers, clips and memes in a tabbed media sheet ([#116](https://github.com/NaKoCorp/Barking/issues/116))

### Features

* Klipy stickers, clips and memes in a tabbed media sheet ([#116](https://github.com/NaKoCorp/Barking/issues/116)) ([84b7145](https://github.com/NaKoCorp/Barking/commit/84b714576c8dcb8b1c4d944a962fbb2a5d1b66fa))

## [0.10.0](https://github.com/NaKoCorp/Barking/compare/v0.9.0...v0.10.0) (2026-11-30)


### ⚠ BREAKING CHANGES

* rescue path, readable invitations and opt-in contacts backup ([#109](https://github.com/NaKoCorp/Barking/issues/109))

### Features

* rescue path, readable invitations and opt-in contacts backup ([#109](https://github.com/NaKoCorp/Barking/issues/109)) ([d9abb12](https://github.com/NaKoCorp/Barking/commit/d9abb12efff72c172ca59eed02a9d39efec65239))


### Bug Fixes

* **ios:** answer the verify tap at once and ignore repeat taps ([#102](https://github.com/NaKoCorp/Barking/issues/102)) ([7fc9fe0](https://github.com/NaKoCorp/Barking/commit/7fc9fe0008bd2cd5256326e3d7a57d13a6ea9246))
* **ios:** keep the last message above the keyboard on iOS 26 ([#110](https://github.com/NaKoCorp/Barking/issues/110)) ([d70bf68](https://github.com/NaKoCorp/Barking/commit/d70bf68e40996882e5a318517dbec796a1dcf7d1))

## [0.9.0](https://github.com/NaKoCorp/Barking/compare/v0.8.0...v0.9.0) (2026-11-28)


### Features

* GIFs from Klipy, off by default, called directly from the phone ([#98](https://github.com/NaKoCorp/Barking/issues/98)) ([c0632b3](https://github.com/NaKoCorp/Barking/commit/c0632b307cfef1540fa9039eaf85e533a50cad00))


### Bug Fixes

* **ios:** open Sam from Contacts in the localised tour ([#101](https://github.com/NaKoCorp/Barking/issues/101)) ([7146e88](https://github.com/NaKoCorp/Barking/commit/7146e88f939a77877bad9d5215c5b569add961e8))
* **ios:** open Sam's conversation from Contacts in UI tests ([#99](https://github.com/NaKoCorp/Barking/issues/99)) ([316871b](https://github.com/NaKoCorp/Barking/commit/316871bf9ece17fff03cf267db8c9515d467e1b3))

## [0.8.0](https://github.com/NaKoCorp/Barking/compare/v0.7.0...v0.8.0) (2026-11-28)


### Features

* **cli:** barking census, a public list of the network's nodes ([#95](https://github.com/NaKoCorp/Barking/issues/95)) ([8e80426](https://github.com/NaKoCorp/Barking/commit/8e80426282631396433958770751cbf704defa99))
* contact avatars (photo or emoji) synced to my linked devices ([#94](https://github.com/NaKoCorp/Barking/issues/94)) ([b2ee383](https://github.com/NaKoCorp/Barking/commit/b2ee383809c9d73fcdb707e85fc4cf8355ad10ff))
* **ios:** separate Contacts and Chats, invite again after removal ([#92](https://github.com/NaKoCorp/Barking/issues/92)) ([9f968a4](https://github.com/NaKoCorp/Barking/commit/9f968a410619045913caf95eb0b7ba6425ff9495))

## [0.7.0](https://github.com/NaKoCorp/Barking/compare/v0.6.0...v0.7.0) (2026-11-26)


### ⚠ BREAKING CHANGES

* a 0.6.0 device can no longer open a session started by an updated device.

### Features

* contact requests and invitations ([#90](https://github.com/NaKoCorp/Barking/issues/90)) ([f1e8b75](https://github.com/NaKoCorp/Barking/commit/f1e8b750baf430f96036972ceb54258e58b6b427))


### Bug Fixes

* **ios:** show the known relays at once while a sync runs ([#88](https://github.com/NaKoCorp/Barking/issues/88)) ([0004d13](https://github.com/NaKoCorp/Barking/commit/0004d139dfecec871367a984db33026f5cc1bbb4))

## [0.6.0](https://github.com/NaKoCorp/Barking/compare/v0.5.0...v0.6.0) (2026-11-25)


### ⚠ BREAKING CHANGES

* **core:** Barking 0.5.0 and earlier reject the padded envelope; messages sent to them are lost until they update.

### Bug Fixes

* **core:** pad the plaintext so a message fills its tier ([#85](https://github.com/NaKoCorp/Barking/issues/85)) ([9253b24](https://github.com/NaKoCorp/Barking/commit/9253b243ff10eca2c013411f18fe3bb60c0d115e))

## [0.5.0](https://github.com/NaKoCorp/Barking/compare/v0.4.0...v0.5.0) (2026-11-25)


### Features

* node transparency with origin check and blocking ([#83](https://github.com/NaKoCorp/Barking/issues/83)) ([dceb243](https://github.com/NaKoCorp/Barking/commit/dceb2430100463c2ed8023334d8ac4788bea4a1b))

## [0.4.0](https://github.com/NaKoCorp/Barking/compare/v0.3.0...v0.4.0) (2026-11-24)


### Features

* push relay replicas with failover ([#80](https://github.com/NaKoCorp/Barking/issues/80)) ([d089a7e](https://github.com/NaKoCorp/Barking/commit/d089a7e87a5af12883d17c2a382d49298df5d027))

## [0.3.0](https://github.com/NaKoCorp/Barking/compare/v0.2.0...v0.3.0) (2026-11-23)


### Features

* block a contact ([#66](https://github.com/NaKoCorp/Barking/issues/66)) ([56333f1](https://github.com/NaKoCorp/Barking/commit/56333f1105f27408333ffcfc27a58c4a9e7eb63a))
* drafts and a 7-day message lifetime before TestFlight ([#70](https://github.com/NaKoCorp/Barking/issues/70)) ([2e001fa](https://github.com/NaKoCorp/Barking/commit/2e001fad30027a49b4aa3dd12bc84007f0038e20))
* **ios:** add privacy manifests and declare non-exempt encryption ([#65](https://github.com/NaKoCorp/Barking/issues/65)) ([83c50e3](https://github.com/NaKoCorp/Barking/commit/83c50e3bb4158c416992958291461ad338e493df))
* **ios:** add relays by QR code and confirm shared Barking links ([#60](https://github.com/NaKoCorp/Barking/issues/60)) ([ab4f70a](https://github.com/NaKoCorp/Barking/commit/ab4f70a76f9f507b2be862ca9c504bce993ac4ef))
* **ios:** reply with a quote and react with emoji ([#72](https://github.com/NaKoCorp/Barking/issues/72)) ([555d1e7](https://github.com/NaKoCorp/Barking/commit/555d1e7f393c4185eee4747d17e0d04ebcfeefd9))
* **ios:** sync deletions and add disappearing messages ([#74](https://github.com/NaKoCorp/Barking/issues/74)) ([4fe359d](https://github.com/NaKoCorp/Barking/commit/4fe359d07fe5caa05594766477e6d7e5291dc403))


### Bug Fixes

* **deps:** update rust crate rusqlite to 0.43.0 ([#62](https://github.com/NaKoCorp/Barking/issues/62)) ([4867f17](https://github.com/NaKoCorp/Barking/commit/4867f17676a4c281a6830d8836c21b8c12ce12f4))
* **ios:** put feature paddings and stack spacings on the 4pt grid ([#77](https://github.com/NaKoCorp/Barking/issues/77)) ([fa7a391](https://github.com/NaKoCorp/Barking/commit/fa7a3918244ce24f6f07289de816ec1c18c9b462))
* **ios:** split the conversation body so CI type-checks it in time ([#78](https://github.com/NaKoCorp/Barking/issues/78)) ([07fe55a](https://github.com/NaKoCorp/Barking/commit/07fe55a99f90981c0d11bee18f75aa2ffb530336))
* reads no longer wait for a sync in flight ([#68](https://github.com/NaKoCorp/Barking/issues/68)) ([20cbb72](https://github.com/NaKoCorp/Barking/commit/20cbb720d1230b5641de2058610ebf99f8721120))

## [0.2.0](https://github.com/NaKoCorp/Barking/compare/v0.1.0...v0.2.0) (2026-11-16)


### Features

* **ios:** notification settings, background refresh and wake transparency ([#49](https://github.com/NaKoCorp/Barking/issues/49)) ([25d987c](https://github.com/NaKoCorp/Barking/commit/25d987c6712af48ffe9fe8cdd1d6913bdb68eb27))


### Bug Fixes

* let the owner reclaim a full intro mailbox with an ownership proof ([#59](https://github.com/NaKoCorp/Barking/issues/59)) ([f495e22](https://github.com/NaKoCorp/Barking/commit/f495e228c01e5575d14205ab50ef3bcd3617f4fa))
* **push:** accept APNs device tokens up to 128 bytes ([#50](https://github.com/NaKoCorp/Barking/issues/50)) ([4768086](https://github.com/NaKoCorp/Barking/commit/4768086c7a9734becda5bff7ddf00e609b994c6f))

## [0.1.0](https://github.com/NaKoCorp/Barking/compare/v0.0.1...v0.1.0) (2026-11-13)


### Features

* **ios:** TestFlight-ready release builds ([#46](https://github.com/NaKoCorp/Barking/issues/46)) ([cb43912](https://github.com/NaKoCorp/Barking/commit/cb439128bfa97be942b1b3003859541ae653043f))

## 0.0.1 (2026-11-13)


### Features

* **apple:** export dev files for scripted device measurements ([#31](https://github.com/NaKoCorp/Barking/issues/31)) ([8fa7ed4](https://github.com/NaKoCorp/Barking/commit/8fa7ed43450a27800c67c159a29c0c31276e59dc))
* **cli:** device linking and history on the command line ([59934ac](https://github.com/NaKoCorp/Barking/commit/59934acc66030473dc0e82d35bcb75c0275fef6f))
* **cli:** end-to-end barking commands ([a82cae6](https://github.com/NaKoCorp/Barking/commit/a82cae6eb43264518808a72bd18f717402944034))
* **cli:** sync and node commands on barking-net ([19e3278](https://github.com/NaKoCorp/Barking/commit/19e3278b1e53ed2b87e6e9228a81b472ef80dd34))
* **cli:** sync through nodes and related transparency ([1b831bb](https://github.com/NaKoCorp/Barking/commit/1b831bb880e3a2a003c586a7b63b0f6244b70804))
* **core:** certificates and signed device list ([75fa1f1](https://github.com/NaKoCorp/Barking/commit/75fa1f1534ae09d2a99e5875627131705d9286c4))
* **core:** Core facade and end-to-end scenario ([5fec333](https://github.com/NaKoCorp/Barking/commit/5fec333a171c4baf4db76dc9c83510a359caa48a))
* **core:** device linking by offer, request and encrypted packet ([c79c53c](https://github.com/NaKoCorp/Barking/commit/c79c53c02dbc4930cb6ee542bb6b1d5803ae414b))
* **core:** double ratchet with encrypted headers ([d1d7a24](https://github.com/NaKoCorp/Barking/commit/d1d7a24cc1146e50448424f93b27b6fe21917335))
* **core:** encrypted history transfer during linking ([1d902b7](https://github.com/NaKoCorp/Barking/commit/1d902b7a0fbbcf7b9f87750097a65c6a1decac11))
* **core:** encrypted message identifier and sessions between my devices ([a92e050](https://github.com/NaKoCorp/Barking/commit/a92e0504756164df510439e1691fb184fb2567fc))
* **core:** fetch window since the last fetch (at most 8 days) ([adc51ec](https://github.com/NaKoCorp/Barking/commit/adc51ecb988db454eeda79d5e97478b2b5da29d2))
* **core:** fragmentation, reassembly, fuzz targets ([4ba505e](https://github.com/NaKoCorp/Barking/commit/4ba505ef418e03943b314a2e30216a1b8cc3f9de))
* **core:** frame-based receive with verified reassembly ([bcd3727](https://github.com/NaKoCorp/Barking/commit/bcd3727eafae907b8edea3cf56aa293a024a4e96))
* **core:** hybrid PQXDH handshake ([e48a9b4](https://github.com/NaKoCorp/Barking/commit/e48a9b4e534f36b256fc7620bad0254a52f70d77))
* **core:** node hints in contact cards and NodeAvoided event ([8ddc83e](https://github.com/NaKoCorp/Barking/commit/8ddc83e13e12a13026fded18ddb54a60ae3b5256))
* **core:** persistent outbox queue ([fc3db9b](https://github.com/NaKoCorp/Barking/commit/fc3db9b815cefbcb4f515dca369d141575086e51))
* **core:** purge skipped keys at rest (send, open) ([5285f85](https://github.com/NaKoCorp/Barking/commit/5285f856a3b6441add807abe9967713c6056030c))
* **core:** root identity, fingerprint, recovery phrase ([2e07f2a](https://github.com/NaKoCorp/Barking/commit/2e07f2a3ab25067dc6dd38eb6e08ac79d6e62d42))
* **core:** rotating mailboxes ([e59f813](https://github.com/NaKoCorp/Barking/commit/e59f813f7a8229375ab6bf6279604238bc2c26fc))
* **core:** sealed sender envelope ([48cfa9c](https://github.com/NaKoCorp/Barking/commit/48cfa9c80cb97cff0d73a609bc2c1663d338c047))
* **core:** send new card to contacts after a device link ([0b3bca3](https://github.com/NaKoCorp/Barking/commit/0b3bca335abe90af7a3ce45030d22d3042c01903))
* **core:** signed contact card ([8064170](https://github.com/NaKoCorp/Barking/commit/8064170482123263a0e6e244af4083680f1831a0))
* **core:** SQLCipher encrypted storage ([acf9b51](https://github.com/NaKoCorp/Barking/commit/acf9b517bd332028520bf8b2856b9c7d248daea3))
* **core:** sync sent messages and contacts between my devices ([67c130f](https://github.com/NaKoCorp/Barking/commit/67c130fe2149027259aee4761598c3cda7c16b7b))
* **core:** transparency log ([58d15cf](https://github.com/NaKoCorp/Barking/commit/58d15cf80e19f13905549acbffb6b4c740f8c253))
* **core:** universal packet, tiers, per-secret acks ([4dd8a63](https://github.com/NaKoCorp/Barking/commit/4dd8a631eeb6a2be48bd5be1014cd320787ff54b))
* **core:** workspace, errors and crypto primitives ([ba6ad87](https://github.com/NaKoCorp/Barking/commit/ba6ad8733487eb0a764e315e99fba5036d512245))
* **deploy:** Docker Compose stack for a node and the push relay ([#42](https://github.com/NaKoCorp/Barking/issues/42)) ([091ff4e](https://github.com/NaKoCorp/Barking/commit/091ff4ebcd62aa89555ac7bea74330317c11f2d6))
* **dht:** disjoint-path lookup and bootstrap list ([325427e](https://github.com/NaKoCorp/Barking/commit/325427e9fb9c8a2027914b22c52f8be630f7ea96))
* **dht:** diversity limits configurable per table, for network tests ([1998c91](https://github.com/NaKoCorp/Barking/commit/1998c91e9005c7e5efd93dcd573263d724e8b866))
* **dht:** S/Kademlia routing table and responsibles computation ([51ae2ee](https://github.com/NaKoCorp/Barking/commit/51ae2eeaae9a53c6e1eb723e097f2681c6e1c60c))
* **docker:** runtime image of barking-node on an empty base ([0efa4b5](https://github.com/NaKoCorp/Barking/commit/0efa4b5f2df7931a16ec7da91cee4b6ef567d332))
* **fragment:** frame key verified by the packet hash ([e03ff4d](https://github.com/NaKoCorp/Barking/commit/e03ff4db9cbaeabcd8d8bb2d141ad0b94bd834f4))
* **net:** bootstrap, random and fallback lookups ([4d9445b](https://github.com/NaKoCorp/Barking/commit/4d9445b54fe286dae92b2c804be67ce7115d45fb))
* **net:** full sync with state, resume and migration ([adb7dd6](https://github.com/NaKoCorp/Barking/commit/adb7dd6d8532fd283f11c6a54e72ee1dced430ae))
* **net:** local network view and responsible selection ([22e83b8](https://github.com/NaKoCorp/Barking/commit/22e83b8882569794edae956d3aec5c3e07af6e4a))
* **net:** plan wake subscriptions over a seven-day horizon ([b3d5ca5](https://github.com/NaKoCorp/Barking/commit/b3d5ca5c00519ad29b51b4b98f96d87339063d50))
* **net:** quick sync for the notification extension ([9086134](https://github.com/NaKoCorp/Barking/commit/9086134e819663fe765836930701bad8e6975b17))
* **net:** reliability score, loss detection and deposit plan ([5862ae5](https://github.com/NaKoCorp/Barking/commit/5862ae5a1d5e69f5d832421cac799126131d1e69))
* **net:** subscribe for wake-ups at the end of each sync ([728a0e3](https://github.com/NaKoCorp/Barking/commit/728a0e3156e216212dd55a1074969b3d9195d51d))
* **node:** barking-node binary, configuration and systemd unit ([cf485dd](https://github.com/NaKoCorp/Barking/commit/cf485dd3275dc35d03595b91f080dd313560654a))
* **node:** bounded wake sender to push relays ([626249e](https://github.com/NaKoCorp/Barking/commit/626249e6d72e2b66c8bca3e4c0115d45202b181f))
* **node:** DHT in the node, node-to-node calls and maintenance ([eafa22b](https://github.com/NaKoCorp/Barking/commit/eafa22bc1048c780b417ef40ee2ebf8e38837849))
* **node:** QUIC server with pinned identity, limits and client ([fbb7aac](https://github.com/NaKoCorp/Barking/commit/fbb7aacedd627e5e78e938cf36593eedee76632a))
* **node:** replication between responsibles and operator commands ([fdda40f](https://github.com/NaKoCorp/Barking/commit/fdda40f4f3b094f981f952005967028400b3c654))
* **node:** schema 3, kept proof, peers table and replication rules ([28272ff](https://github.com/NaKoCorp/Barking/commit/28272ffefb972c682c48003fa63d3ab2fb0f8d02))
* **node:** serve subscriptions and send wake-ups ([772239e](https://github.com/NaKoCorp/Barking/commit/772239ee2f8428ef596d377cb772f74d461ac226))
* **node:** SQLite storage and deposit and fetch rules ([adf6bfc](https://github.com/NaKoCorp/Barking/commit/adf6bfca6d3a7a3eae02341a93918b5509e9c8b4))
* **node:** wake subscriptions, marked on first message arrival ([0bf832c](https://github.com/NaKoCorp/Barking/commit/0bf832ccdbd174db8cc95668d6f677b221bf77f5))
* **proto:** messages, frames, proof of work and node identity ([ce1cfe3](https://github.com/NaKoCorp/Barking/commit/ce1cfe30ee332982b1d8d9d88abce99eb28dc52d))
* **proto:** optional authentication of calling nodes ([38cd7a2](https://github.com/NaKoCorp/Barking/commit/38cd7a2cab61370ea66350896fa403c2891c3d6c))
* **proto:** sealed wake tokens and subscription types ([733bdf1](https://github.com/NaKoCorp/Barking/commit/733bdf1775b74a93f1e1123657840a098bf43f2c))
* **proto:** signed node records and DHT messages ([6a73cf9](https://github.com/NaKoCorp/Barking/commit/6a73cf92364d29e9340a81f29a8e541cefef7d03))
* **proto:** subscribe, unsubscribe and wake requests, protocol version 1 ([e3579ea](https://github.com/NaKoCorp/Barking/commit/e3579ea882c75b7437e2bed120fb564ad2df511a))
* **push:** APNs client and relay binary ([551b0c4](https://github.com/NaKoCorp/Barking/commit/551b0c44d7ca40ec2a13e877ef97f85148c79bf4))
* **push:** stateless relay core ([e34c2a0](https://github.com/NaKoCorp/Barking/commit/e34c2a0953331889b603d1b420482db95b145cbb))
* **store:** bounded transparency log (30 days, 10,000 entries) ([49df046](https://github.com/NaKoCorp/Barking/commit/49df04677b8c81340d63e83adf36115ed09daff6))
* **store:** schema v2, one message per identifier and per-device deliveries ([ddbe104](https://github.com/NaKoCorp/Barking/commit/ddbe104a0bf0f3fd3f11caa9616b0fa7390879b8))


### Bug Fixes

* **apple:** read every segment of a scanned QR code ([#36](https://github.com/NaKoCorp/Barking/issues/36)) ([4133943](https://github.com/NaKoCorp/Barking/commit/413394368473b286a0c0b4919f863ca6d3b23508))
* **apple:** show a sent message at once, before the core has its row ([#35](https://github.com/NaKoCorp/Barking/issues/35)) ([d8783e3](https://github.com/NaKoCorp/Barking/commit/d8783e3c118629b5994f937c0842494638754b23))
* **build:** fixed paths for the macOS build and workflow hardening ([649c8e3](https://github.com/NaKoCorp/Barking/commit/649c8e31dd521a098e6d4d34ac6f1cc0ba1cd939))
* **ci:** refresh APK pins and deflake outbox backlog test ([#25](https://github.com/NaKoCorp/Barking/issues/25)) ([c814f34](https://github.com/NaKoCorp/Barking/commit/c814f34f32c9805436b770c4ac2f81bb64b4a649))
* **cli:** attributable message lines and bidi controls replaced ([714cbde](https://github.com/NaKoCorp/Barking/commit/714cbde1e9264f511fa8a0d7ea372397e7bd2f79))
* **cli:** check for an identity before prompting, keep existing home permissions ([7d58f74](https://github.com/NaKoCorp/Barking/commit/7d58f744e70d058c36d744ffb23e91b2e6ed6c3e))
* **cli:** encrypted sync state, redeposit delays, time share for introductions ([d675f25](https://github.com/NaKoCorp/Barking/commit/d675f25737a0d17d567e15dd09c41aa13f7b0f14))
* **cli:** fetch before deposits, deposits ordered and not repeated ([f89303f](https://github.com/NaKoCorp/Barking/commit/f89303f33597e514a0815b9d85b152d82f37bd37))
* **cli:** fetch not recorded after a receive error, sanitized outputs ([4a125e0](https://github.com/NaKoCorp/Barking/commit/4a125e0514b1c99d889862361cda919b087f45e6))
* **cli:** fetch sessions first, bounded and resumable introductions ([82444a8](https://github.com/NaKoCorp/Barking/commit/82444a862f0708df5ac9a9dfb6555c4d408f4d9c))
* **cli:** linking robust to write errors, link packet bounded at generation ([e732fc3](https://github.com/NaKoCorp/Barking/commit/e732fc31eac20e2fc2021e1dbfd594f97ec340f4))
* **cli:** sanitize log on display, remind to delete files after linking ([f0089c7](https://github.com/NaKoCorp/Barking/commit/f0089c7e1600c06d6d603ba5a7af686136c7caf1))
* **core:** 9-day fetch window ([fef8133](https://github.com/NaKoCorp/Barking/commit/fef81334a2c38bf07c10b88f5d79fc671fa51347))
* **core:** a booby-trapped card no longer blocks receive ([2111702](https://github.com/NaKoCorp/Barking/commit/2111702f24a15bb54dee99b29034008c6edc69ab))
* **core:** a device belongs to a single contact ([da55479](https://github.com/NaKoCorp/Barking/commit/da55479503d455bc7a2cad5cb9147736a24ebb97))
* **core:** accept mailboxes across the whole freshness window ([3619226](https://github.com/NaKoCorp/Barking/commit/3619226485d54f8d860bc4693d5f0638d8bef546))
* **core:** ack in the original message's mailbox ([6eda060](https://github.com/NaKoCorp/Barking/commit/6eda060ad37205b0b70b2025f245d55d505dd895))
* **core:** acks addressed to a mailbox the sender fetches ([609b3c1](https://github.com/NaKoCorp/Barking/commit/609b3c1ec4ec61f5360a7ec7ee79a6c818d3eac2))
* **core:** an unreadable session no longer blocks opening ([f28d207](https://github.com/NaKoCorp/Barking/commit/f28d207d1e33905e58649f23e1a32a2191494a9c))
* **core:** an unreadable session no longer fails receive ([dcc1f3a](https://github.com/NaKoCorp/Barking/commit/dcc1f3a6ad2ac779fe2572bfba6537c39d5ff770))
* **core:** bound size of link and history files ([7d8ef73](https://github.com/NaKoCorp/Barking/commit/7d8ef7386417370453a443d34a4ff056332953ad))
* **core:** card node hints fit a packet, read old own_card meta ([9b0397a](https://github.com/NaKoCorp/Barking/commit/9b0397a9b99e23a553fc49314b917a8f4f82dbd1))
* **core:** check link packet size on the encoded file ([952e517](https://github.com/NaKoCorp/Barking/commit/952e51703bc69a2cd40924accbf634b8375edb9a))
* **core:** dated initial device list for recovery ([95fe915](https://github.com/NaKoCorp/Barking/commit/95fe915086f47e1c633a2772ba7eb7a1ff9b6cd8))
* **core:** deterministic contact sync and bounded text card ([7c5b45e](https://github.com/NaKoCorp/Barking/commit/7c5b45ef865de9dd836a69a6edd09480ce2cdae1))
* **core:** device changes visible everywhere, delayed list acked ([45fea61](https://github.com/NaKoCorp/Barking/commit/45fea619ba1f68cb3a95a6f549d17f6ab109b076))
* **core:** encode truncates an oversized payload to the tier size ([06802c4](https://github.com/NaKoCorp/Barking/commit/06802c4853d077203acc9dadf24095ad03d46a7e))
* **core:** exact transparency texts on what relays see ([6d60a54](https://github.com/NaKoCorp/Barking/commit/6d60a54c9e4721f356c0176b9cbef07f45e5b903))
* **core:** harden linking (expired offer, device keys, atomic consumption) ([9bce075](https://github.com/NaKoCorp/Barking/commit/9bce075b1a3a08c7b1a4785aa8149e650bb35564))
* **core:** idempotent sync, oversized copies no longer fail ([5296cf0](https://github.com/NaKoCorp/Barking/commit/5296cf0301571b91820a35fd86664a901d0ede74))
* **core:** link packet and history archive signed by the root ([16a8f17](https://github.com/NaKoCorp/Barking/commit/16a8f17d0321c42d782f53148450ff7db535a6a5))
* **core:** log rejected frames without amplification ([5db4126](https://github.com/NaKoCorp/Barking/commit/5db412671893ec13e3f31728f62ade9082d1ff45))
* **core:** log updated card with alias, single verification ([a4c29b3](https://github.com/NaKoCorp/Barking/commit/a4c29b3fd4f66abdf69e96f1f2da6eb4ddd3cf73))
* **core:** mailboxes watched by class, rounded expiry, node transparency ([a8971dc](https://github.com/NaKoCorp/Barking/commit/a8971dc349c1fd81379d6d10c3925190bd39a223))
* **core:** opaque transport state in the encrypted database ([4302e0a](https://github.com/NaKoCorp/Barking/commit/4302e0abeb3ca19406a74af1ae943080efdf4e01))
* **core:** protect the transparency log against eviction ([e7b5dd1](https://github.com/NaKoCorp/Barking/commit/e7b5dd1de0ba6ed534ff7970e348a784971d51a2))
* **core:** refuse diverging list at equal version ([09e2c6d](https://github.com/NaKoCorp/Barking/commit/09e2c6d85335de1670c3ff5bed31728c30d755de))
* **core:** send card to a contact's new devices (cross links) ([88b1011](https://github.com/NaKoCorp/Barking/commit/88b10111ab80dd21eb1105ca63e31b15308127dd))
* **core:** surface watch-list errors, drop card updates of removed contacts ([dae2fa3](https://github.com/NaKoCorp/Barking/commit/dae2fa3a059935ae2a819e85f203c094a759305a))
* **dht,proto:** refresh peers on refused updates, refuse port 0, add adversarial tests ([99751a4](https://github.com/NaKoCorp/Barking/commit/99751a440b9f9c36c628d048039f492ee1c2a6e4))
* **dht:** a node dropped without being queried is released for other paths ([dddce72](https://github.com/NaKoCorp/Barking/commit/dddce72ccbee8c695ede366bdc25343f2d5a5c63))
* **fragment:** bound frames and entries in bytes ([1d4f32d](https://github.com/NaKoCorp/Barking/commit/1d4f32d398bc01779a7e31eefd21df5ef186c217))
* **fuzz:** reset harness on every input, non-root files ([6c48cc8](https://github.com/NaKoCorp/Barking/commit/6c48cc8e05d153869c621b67876ea20cb51cdbd3))
* minor fixes from the final review ([74b6de6](https://github.com/NaKoCorp/Barking/commit/74b6de631e51e81228106e7f3988637d7f30b62a))
* **net,cli:** fast sync when nodes are down, same-sync intro receipts ([323f856](https://github.com/NaKoCorp/Barking/commit/323f856d64e7c0e05fbaee046b3eb22798ea2c10))
* **net,cli:** tell the user when the network state is unreadable or unsaved ([a7095f4](https://github.com/NaKoCorp/Barking/commit/a7095f4f92bccdeb5a3632290cd2ab9922be6abb))
* **net:** a failed redial during audit re-reads moves on to the next node ([14bf4c7](https://github.com/NaKoCorp/Barking/commit/14bf4c71662fbc571ca369ff434c2d55b83cd6d3))
* **net:** audit re-reads after every regular fetch, capped and backed off ([96286e8](https://github.com/NaKoCorp/Barking/commit/96286e8a08168384d6421df88e5ff8827d095fa0))
* **net:** cap quick sync bytes, close within its deadline ([3cdd879](https://github.com/NaKoCorp/Barking/commit/3cdd8793edd5515f03be78bd510fa3c2d2beac88))
* **net:** client caps shorter than the dial timeout no longer fail nodes ([a8ed5f0](https://github.com/NaKoCorp/Barking/commit/a8ed5f0fc8948ce0ed098ccd106369e64af7e7ac))
* **net:** cross-check a second responsible, end syncs early when the network is down ([6e4c124](https://github.com/NaKoCorp/Barking/commit/6e4c124200932a049fcc520dba91389f89ab5b1d))
* **net:** failures need another node's answer; consistent tries and down records ([977dbe3](https://github.com/NaKoCorp/Barking/commit/977dbe372ecaa57ff63e7d598cd9daa4bbac6d28))
* **net:** fetch stop reasons; audit re-reads after the regular fetch ([b0e07f0](https://github.com/NaKoCorp/Barking/commit/b0e07f0c9a62961c11ec79de3c709aac1fd4117d))
* **net:** gate the push stage on records, keep unreached cancels ([581ae54](https://github.com/NaKoCorp/Barking/commit/581ae545f79fb493791d0f637a87b3ea18cd49ce))
* **net:** hour-round clamped avoidance on expire; test partial fetches ([6b1f4be](https://github.com/NaKoCorp/Barking/commit/6b1f4be5ad8fb26ed4c935b02fd5f1c2662bb4df))
* **net:** hour-rounded view dates, runtime-only policy with restore, insert never confirms ([08eca31](https://github.com/NaKoCorp/Barking/commit/08eca314489d56998bea4d27250ef38c03117ed9))
* **net:** incremental lookups with request timeouts, bounded bootstrap ([9158934](https://github.com/NaKoCorp/Barking/commit/9158934b42e0d787d205c4a7dafae32f73b442bd))
* **net:** only a verified receipt proves a message was delivered ([fd57917](https://github.com/NaKoCorp/Barking/commit/fd57917e00c73654ea7dae606d53e6d9534f20f2))
* **net:** periodic loss audits, fair never-completing rule, one failure per sync ([2b63824](https://github.com/NaKoCorp/Barking/commit/2b638248486cd0361938cde6cc83b5a9d5090b93))
* **net:** probe a seed before declaring the network down, rank down failures last ([4eb025b](https://github.com/NaKoCorp/Barking/commit/4eb025b4153998b3cb8b35b4ac0fa468d3a2120b))
* **net:** push state load surfaces read errors, apply_config, wider plan coverage ([e0191fe](https://github.com/NaKoCorp/Barking/commit/e0191fe9c9ab666d5131905c479df6ffb50a99be))
* **net:** receipts and expiry grace prevent false losses, avoid only on negative events ([618b832](https://github.com/NaKoCorp/Barking/commit/618b83225c9cce5030cd56a7c7c2ade62c0f863c))
* **net:** redial a dead kept session instead of failing the node ([650d77a](https://github.com/NaKoCorp/Barking/commit/650d77ad0b44ca27d2d83cbfa6010523a19475d0))
* **net:** subscribe at three responsibles, Full falls through to the next ([d879120](https://github.com/NaKoCorp/Barking/commit/d879120d80aac8b3dd9e578be207512b57d8fd27))
* **node,proto:** proof of work bound to content, ack stored in each relevant mailbox ([70b2d8c](https://github.com/NaKoCorp/Barking/commit/70b2d8cf968ca0bc8722db853e0c9c8799e4f78e))
* **node,proto:** response budget per connection and per IP, page size chosen by the client ([dadcbb8](https://github.com/NaKoCorp/Barking/commit/dadcbb86bdeac9bdd8c9130f3dc8a07994d03718))
* **node:** acks authenticated by their target, unsquattable identifiers, progressive proof ([350b880](https://github.com/NaKoCorp/Barking/commit/350b8805b7d7e5fb070dd9273fd868471c1c94ea))
* **node:** an address family is reachable only if the node publishes it ([d86748f](https://github.com/NaKoCorp/Barking/commit/d86748f42f9db45c1719d1f403f1dbecdc02a50b))
* **node:** bounded memory and database queue, fetch without global sort ([2e99502](https://github.com/NaKoCorp/Barking/commit/2e995020f072ae854e53f78e528c60ac1ae2cf08))
* **node:** dial-back limited to the source IP, unreachable families skipped, table disabled without public_addr ([7661e17](https://github.com/NaKoCorp/Barking/commit/7661e171f7782be817532a7ec8fc1e5497c841c6))
* **node:** hierarchical connection caps, per-group rate and queue, proof by tier ([9e2e4ab](https://github.com/NaKoCorp/Barking/commit/9e2e4ab93200b520ea76f254612dc66b7837776e))
* **node:** private db on run, future budget window, delayed maintenance ticks ([14125a3](https://github.com/NaKoCorp/Barking/commit/14125a3cbb1dd48a2c01250996aef62560ffd38a))
* **node:** queue share per /48 and /24 ([cbc5007](https://github.com/NaKoCorp/Barking/commit/cbc500738bb2d63bd4a8ddb11081a6074f251b14))
* **node:** replicate messages whose proof is nonce 0 ([c0814f3](https://github.com/NaKoCorp/Barking/commit/c0814f3adc5769e28a6bdb3303ddd565dd616704))
* **node:** replication no longer counts a failure in the table ([3b38e55](https://github.com/NaKoCorp/Barking/commit/3b38e55e3fb87e7bcc9940058edfba10c40c7dfb))
* **node:** replication paced under the group bucket, hourly share per responsible ([05e8c65](https://github.com/NaKoCorp/Barking/commit/05e8c652609110408632af9ec32bd85df8d98233))
* **node:** startable and hardened systemd unit, safe init ([160b721](https://github.com/NaKoCorp/Barking/commit/160b72101b344e8f8ef1e199a545716c3795bd06))
* **node:** wake loop backs off on db errors, subscribe prechecked, non-hollow ack test ([8f3d57b](https://github.com/NaKoCorp/Barking/commit/8f3d57b8f6dc2cb45f78ae46968d5fb24d0aad6a))
* **node:** wake loop retries a busy queue soon; leak and deploy-config tests ([51e64bd](https://github.com/NaKoCorp/Barking/commit/51e64bd1e1f4061464395733e39e3891f3d8d4eb))
* **node:** wake sender backs off unreachable relays, shares permits per host ([4850669](https://github.com/NaKoCorp/Barking/commit/4850669f6f9e7ac80a31cf1c3f0a5c5a8746ea6a))
* **node:** wake sender reconnects dead sessions, bounds concurrency and kept sessions ([5cb4ecc](https://github.com/NaKoCorp/Barking/commit/5cb4eccb378b11c2e21e957d2c9c203f2cbf0348))
* **proto,net:** a node can no longer escape the audit through page tricks ([f94bb06](https://github.com/NaKoCorp/Barking/commit/f94bb0627b977527960dcc199833cdf430189de0))
* **proto,net:** a node cannot force small fetch pages to escape the audit ([4cbeee6](https://github.com/NaKoCorp/Barking/commit/4cbeee62fb4fed388e6bf8020636905df990112a))
* **proto,net:** page sizes follow the link across calls and syncs ([92122fa](https://github.com/NaKoCorp/Barking/commit/92122faff561642df8b733fa8ee8f1ed28fe38ae))
* **proto:** bounded proof of work, frames allocated as they are read ([4a5576c](https://github.com/NaKoCorp/Barking/commit/4a5576c8e8b398dfdd6e44711c9a4aaa7126d0d6))
* **proto:** connect_peer no longer masks Version or Refused ([3c03bcd](https://github.com/NaKoCorp/Barking/commit/3c03bcd5c428abe80d7d49c6ea90a295c5554ca7))
* **proto:** count a page failure as slow from a third of its timeout ([099dceb](https://github.com/NaKoCorp/Barking/commit/099dceb776efb8e969fabd11159afbdf72ca167e))
* **proto:** fetch duration configurable per session ([bc08c9e](https://github.com/NaKoCorp/Barking/commit/bc08c9e4ef69bc88437f27e7d59443f4c8b45535))
* **proto:** fetch position per mailbox, robust to list changes ([a00ac5f](https://github.com/NaKoCorp/Barking/commit/a00ac5fa614d1516250e29a6b857554427834f56))
* **proto:** IPv4-in-IPv6 refused in records, node TLS identity built once ([265525e](https://github.com/NaKoCorp/Barking/commit/265525e21ce859e06b8a38adaedc29793a14f10a))
* **proto:** late resets confirm slow links; kept sessions keep small pages ([78a10b0](https://github.com/NaKoCorp/Barking/commit/78a10b0b78894dbb404df69abc0ae18cd17058c2))
* **proto:** proof starts from the tier, proof budget, resumed fetch ([260ec4f](https://github.com/NaKoCorp/Barking/commit/260ec4fa9230a221e0cd0ec6564010d9c63e49c7))
* **push:** bound relay intake per peer, cap the token limiter, open off the workers ([072282d](https://github.com/NaKoCorp/Barking/commit/072282df827bc512f81c7c91064f3479ceeddc26))
* **push:** fail fast without a trust store, single JWT renewal per rejection ([c69c108](https://github.com/NaKoCorp/Barking/commit/c69c1089175cf649ca65159a390f14b81ce60326))
* **push:** validate addresses before counting, count Apple errors by code ([05786b4](https://github.com/NaKoCorp/Barking/commit/05786b48b0e1b5e8bcefc0eb6785547508fe82e1))
* **ratchet:** skipped keys erased after 7 days (spec §11) ([138d8b8](https://github.com/NaKoCorp/Barking/commit/138d8b8e79cef044ceb25597f0e2f23a6c905054))
* **ratchet:** try header key copies without reallocation ([39a5f52](https://github.com/NaKoCorp/Barking/commit/39a5f52fa65824a9b8b3869dfed825cfacb89fe3))
* **release:** harden signing and verification scripts ([b230105](https://github.com/NaKoCorp/Barking/commit/b23010580f4ec0eda4831cc322ad595edac1a9ad))
* **release:** name a missing origin remote, never prompt for ssh ([f2891da](https://github.com/NaKoCorp/Barking/commit/f2891da8c7a5d4d74d0b37cf39f1bfed35dad96f))
* **release:** pin CI Xcode, rebuild from the tag, bind commit to signature ([b7d2287](https://github.com/NaKoCorp/Barking/commit/b7d22877ba6973326b2fd7d440a2c071cff00da4))
* **release:** refuse to sign a tag that differs from origin; deploy checklist ([f5f5980](https://github.com/NaKoCorp/Barking/commit/f5f59809557a3b0cd0ab02706211c4a5c0850368))
* **release:** require the full cli+node set, single rebuild per target ([fd7f1a8](https://github.com/NaKoCorp/Barking/commit/fd7f1a8dff899d3dd2cc30096b433ad5d09eae25))
* **store:** create the inbound table on every open (earlier v2 databases) ([ac2300d](https://github.com/NaKoCorp/Barking/commit/ac2300d59959d6a8240c04b7d3d631fac12900b6))
* **store:** monotonic purge clock, log survives a clock running ahead ([5a34c9d](https://github.com/NaKoCorp/Barking/commit/5a34c9d7a0984be698cb1a6aca77efc40bd1e916))


### Performance

* **core:** verify the header before copying the session state ([54a1172](https://github.com/NaKoCorp/Barking/commit/54a11720097c6f311957bc6f07dbe5adac8bb532))
* **dht:** a lookup does not re-verify an already verified record ([80c9ea2](https://github.com/NaKoCorp/Barking/commit/80c9ea2e1264bace1093f04f8db8e2659cf6e1b7))
* **node:** group commit, read connections and batched purge ([091d880](https://github.com/NaKoCorp/Barking/commit/091d8800797cdabbd1f069aa685f67bb54e569a6))
* **node:** wake loop is signalled only once the node takes subscriptions ([548d592](https://github.com/NaKoCorp/Barking/commit/548d5926802aa2802559413fffb03c2be08dc8c0))


### chore

* prepare the first release ([#44](https://github.com/NaKoCorp/Barking/issues/44)) ([dcf638e](https://github.com/NaKoCorp/Barking/commit/dcf638e3f4a4c74c11ab13375d21588a24273d9f))
