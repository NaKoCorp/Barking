//! Domain separation labels.
//!
//! Every signature and every key derivation uses a label of the
//! form `b"barking/v0/<usage>"`, centralised here. Later tasks add
//! their own constants here.

/// Seed of the root identity derived from the entropy of the recovery phrase.
pub const ROOT_FROM_ENTROPY: &[u8] = b"barking/v0/root-from-entropy";

/// BLAKE3 context of the fingerprint of a public root key.
pub const FINGERPRINT_CONTEXT: &str = "barking/v0/fingerprint";

/// Safety code domain (hash of the two sorted fingerprints).
pub const SAFETY_NUMBER: &[u8] = b"barking/v0/safety-number";

/// Signature domain of the device certificate by the root.
pub const DEVICE_CERT: &[u8] = b"barking/v0/device-cert";

/// Proof of possession: the device signs its own certificate (root,
/// public keys, name, date) with its signing key.
pub const DEVICE_POSSESSION: &[u8] = b"barking/v0/device-possession";

/// Signature domain of the device list by the root.
pub const DEVICE_LIST: &[u8] = b"barking/v0/device-list";

/// BLAKE3 context of the device identifier.
pub const DEVICE_ID_CONTEXT: &str = "barking/v0/device-id";

/// Signature domain of a key bundle by the device.
pub const PREKEYS: &[u8] = b"barking/v0/prekeys";

/// Derivation of the PQXDH session key.
pub const PQXDH_SK: &[u8] = b"barking/v0/pqxdh-sk";

/// Derivation of the mailbox secret at session opening.
pub const PQXDH_MAILBOX: &[u8] = b"barking/v0/pqxdh-mailbox";

/// Initial header keys of the double ratchet (`shared_hka || shared_nhkb`).
pub const RATCHET_HK: &[u8] = b"barking/v0/ratchet-hk";

/// KDF_RK of the double ratchet : `RK' || CK || NHK`.
pub const RATCHET_RK: &[u8] = b"barking/v0/ratchet-rk";

/// Key and nonce of a message body, derived from the message key.
pub const RATCHET_MK: &[u8] = b"barking/v0/ratchet-mk";

/// Session mailbox domain (hash keyed by `mailbox_secret`).
pub const MAILBOX: &[u8] = b"barking/v0/mailbox";

/// BLAKE3 context of the packet identifier derived from the acknowledgement secret.
pub use barking_packet::labels::ACK_CONTEXT;

/// Hybrid sealing of the initial message (spec §2): `key(32) || nonce(12) =
/// HKDF-SHA256(salt empty, IKM = ss_mlkem || DH(e_seal, IK_B), info =
/// INITIAL_SEAL || ek || kem_ct || IK_B)`, with an ephemeral key and an
/// ML-KEM encapsulation specific to each Initial packet.
pub const INITIAL_SEAL: &[u8] = b"barking/v2/initial-seal";

/// Signature domain of the contact card by the root.
pub const CONTACT_CARD: &[u8] = b"barking/v0/contact-card";

/// Signature domain of a versioned key bundle by the device (spec §5.1):
/// `gen (8 LE) || issued_at (8 LE) || PrekeyBundle::signed_bytes()`.
pub const VERSIONED_BUNDLE: &[u8] = b"barking/v1/versioned-bundle";

/// BLAKE3 context of the frame key: 8 bytes of the hash of the whole packet.
pub use barking_packet::labels::FRAME_CONTEXT;

/// BLAKE3 context of the MAC key of the link request (derived from the
/// link secret).
pub const LINK_MAC: &str = "barking/v0/link/mac";

/// BLAKE3 context of the key of the link bundle (derived from the link secret).
pub const LINK_BUNDLE: &str = "barking/v0/link/bundle";

/// BLAKE3 context of the key of the history archive (derived from the link secret).
pub const LINK_HISTORY: &str = "barking/v0/link/history";

/// BLAKE3 context of the stored identifier of a received message:
/// `derive_key(MESSAGE_ID_IN, sender fingerprint || envelope
/// identifier)[..16]`. The sender chooses the envelope identifier;
/// binding it to their fingerprint prevents them from reaching another sender's messages.
pub const MESSAGE_ID_IN: &str = "barking/v0/message-id/in";

/// Domain of the root's signature over the plaintext of the link bundle
/// (`BLAKE3(postcard(plaintext))`): only the administrator can produce it, not
/// a mere holder of the link secret.
pub const LINK_BUNDLE_SIG: &[u8] = b"barking/v0/link/bundle-sig";

/// Domain of the root's signature over the plaintext of the history archive
/// (`BLAKE3(postcard(entries))`).
pub const LINK_HISTORY_SIG: &[u8] = b"barking/v0/link/history-sig";

/// HKDF info deriving the rescue device keys from the root seed.
pub const RESCUE_DEVICE: &[u8] = b"barking/v1/rescue-device";

/// HKDF info deriving the rescue prekeys (X25519 and ML-KEM seed) from the root seed.
pub const RESCUE_PREKEYS: &[u8] = b"barking/v1/rescue-prekeys";

/// Signature domain of the rescue certificate by the root.
pub const RESCUE_CERT: &[u8] = b"barking/v1/rescue-cert";

/// Derivation of the backup key from the root seed.
pub const BACKUP_KEY: &[u8] = b"barking/v1/backup-key";

/// Derivation of the backup owner key from the root seed.
pub const BACKUP_OWNER: &[u8] = b"barking/v1/backup-owner";

/// Derivation of the backup slot identifier.
pub const BACKUP_SLOT: &[u8] = b"barking backup slot";

/// Associated data of the sealed backup block, followed by the slot and the
/// seq (little-endian): a block served under another slot or seq does not open.
pub const BACKUP_BLOB: &[u8] = b"barking/v1/backup-blob";

/// HKDF info deriving, from the root seed, the key of the nonce of the
/// sealed backup block (a keyed hash of its associated data and plaintext).
pub const BACKUP_NONCE: &[u8] = b"barking/v1/backup-nonce";

/// HKDF info deriving, from the root seed, the key of the delay added to a
/// backup write after a change (a keyed hash of the change generation).
pub const BACKUP_JITTER: &[u8] = b"barking/v1/backup-jitter";

/// Signature domain of a slot deposit (shared with `barking-proto`).
pub const SLOT_PUT: &[u8] = b"barking/v1/slot-put";

/// Signature domain of a slot deletion (shared with `barking-proto`).
pub const SLOT_DELETE: &[u8] = b"barking/v1/slot-delete";

/// Signature domain of the root over a backup state copied to my other
/// devices (`BackupSync::signed_bytes`).
pub const BACKUP_SYNC: &[u8] = b"barking/v1/backup-sync";

/// BLAKE3 context of an attachment's AEAD key, derived from its file key.
pub const ATTACHMENT_ENC: &str = "barking/v1/attachment-enc";

/// BLAKE3 context of the key of an attachment's chunk ids (derived from its
/// file key): the id of chunk `i` is `keyed_hash(key, i as u32 LE)`.
pub const ATTACHMENT_CHUNK_ID: &str = "barking/v1/attachment-chunk-id";

/// BLAKE3 context of an attachment's wire id (the first 16 bytes of the key
/// derived from its file key).
pub const ATTACHMENT_ID: &str = "barking/v1/attachment-id";

/// BLAKE3 context of an attachment's placement mailbox (the first 16 bytes
/// of the key derived from its file key): the nodes closest to it hold it.
pub const ATTACHMENT_PLACE: &str = "barking/v1/attachment-place";

/// BLAKE3 context of an attachment row's local directory name, over
/// `direction ‖ sender fingerprint ‖ wire id` (`attachment::files::LocalId`).
pub const ATTACHMENT_LOCAL: &str = "barking/v1/attachment-local";

/// BLAKE3 context of the stand-in wire id of an attachment whose key is
/// unknown here (imported from a history archive, which does not export
/// it, or of a kind or source this client does not know), over `message
/// id ‖ position`.
pub const ATTACHMENT_STAND_IN_ID: &str = "barking/v1/attachment-stand-in-id";

/// Associated data of an attachment chunk, followed by the chunk count
/// (`u16` LE) and the padded size (`u64` LE): a chunk of another layout does
/// not open.
pub const ATTACHMENT_AAD: &[u8] = b"barking/v1/attachment";

/// Signature domain of a chunk deletion (shared with `barking-proto`).
pub const CHUNK_DELETE: &[u8] = b"barking/v1/chunk-delete";

/// HKDF info of the moderation seal (spec §5.2): the AEAD key of a file
/// sealed to the moderation key (`moderation.rs`).
pub const MODERATION_SEAL: &[u8] = b"barking/v0/moderation-seal";

/// HKDF label deriving the moderation key's X25519 secret from its secret.
pub const MODERATION_SEAL_X25519: &[u8] = b"barking/v0/moderation-seal/x25519";

/// HKDF label deriving the moderation key's ML-KEM-768 seed from its secret.
pub const MODERATION_SEAL_MLKEM: &[u8] = b"barking/v0/moderation-seal/mlkem";

/// BLAKE3 context of an identity's exclusion entry in the moderation
/// bulletin (spec §6.3): `derive_key(EXCLUSION_ENTRY, fingerprint)`.
pub const EXCLUSION_ENTRY: &str = "barking/v0/exclusion-entry";

/// Signature domain of an appeal against an exclusion, by a device of the
/// excluded identity (anti-abuse spec §6.7).
pub const APPEAL: &[u8] = b"barking/v0/appeal";
/// Context of a token request sealed to a gate (spec §8.3): the HKDF info
/// prefix of the moderation seal's layout.
pub const GATE_SEAL: &[u8] = b"barking/v0/gate-seal";
/// Derivation of the gate seal key's X25519 half from its secret.
pub const GATE_SEAL_X25519: &[u8] = b"barking/v0/gate-seal/x25519";
/// Derivation of the gate seal key's ML-KEM half from its secret.
pub const GATE_SEAL_MLKEM: &[u8] = b"barking/v0/gate-seal/mlkem";
/// A device's signature of a token request (spec §8.3).
pub const ADMISSION_ISSUE: &[u8] = b"barking/v0/admission-issue";
/// The gate's answer, encrypted with the request's reply key.
pub const ADMISSION_REPLY: &[u8] = b"barking/v0/admission-reply";

/// BLAKE3 context of the first introduction secret of an identity, derived
/// from its first device's secret keys (`contact::Intro::first`).
pub const INTRO_FIRST: &str = "barking/v3/intro-first";

/// Prefix of the salt of an identity stamp (anti-abuse spec F3 §7.3):
/// `BLAKE3(IDENTITY_STAMP || root key)` (`crate::stamp`).
pub const IDENTITY_STAMP: &[u8] = b"barking/v0/identity-stamp";

/// BLAKE3 context of the key of a frank's engagement, derived from its
/// salt (spec §4.2).
pub const FRANK_COMMIT: &str = "barking/v0/frank-commit";

/// Key-derivation context of a frank's salt, derived from the message
/// identifier and the recipient device, never sent (anti-abuse spec §4.2).
pub const FRANK_SALT: &str = "barking/v0/frank-salt";

/// Signature domain of a frank: the sending device signs `FRANK ||
/// engagement` (spec §4.2).
pub const FRANK: &[u8] = b"barking/v0/frank";
