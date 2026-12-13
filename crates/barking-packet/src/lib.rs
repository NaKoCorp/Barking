//! Universal packet: 40-byte cleartext header, three size tiers.

pub mod ack;
pub mod bulletin;
pub mod error;
pub mod fragment;
mod header;
pub mod labels;
pub mod proof;

use curve25519_dalek::Scalar;
use curve25519_dalek::edwards::CompressedEdwardsY;
use ed25519_dalek::hazmat::{ExpandedSecretKey, raw_sign};
use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use zeroize::Zeroizing;

pub use error::{PacketError, Result};

/// Mailbox identifier (16 bytes).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub struct MailboxId(pub [u8; 16]);

/// Size of the cleartext header (excluding the 2 length bytes).
pub const HEADER_LEN: usize = 40;
/// Default number of hops.
pub const DEFAULT_HOPS: u8 = 8;
/// Default lifetime: 7 days (relays speaking protocol 4 and later).
pub const DEFAULT_TTL_SECS: u64 = 604_800;
// Whole days: day windows derived from it (`lifetime_days`) never floor.
const _: () = assert!(DEFAULT_TTL_SECS.is_multiple_of(86_400));
/// How long past `max(ack expiry, acknowledged message's expiry)` a node
/// keeps a receipt, and how long past its own expiry a sender still takes
/// it: an app that missed the receipt wake-up and syncs a day later still
/// finds it, instead of concluding that the message was not delivered.
pub const ACK_GRACE_SECS: u64 = 86_400;

/// Header bytes + length field.
pub const OVERHEAD: usize = HEADER_LEN + 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Message = 0,
    Ack = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tier {
    S = 0,
    M = 1,
    L = 2,
}

impl Tier {
    /// Total size of the encoded packet.
    pub fn size(self) -> usize {
        match self {
            Tier::S => 245,
            Tier::M => 1024,
            Tier::L => 16384,
        }
    }

    /// Smallest tier able to hold `payload_len` bytes of payload.
    pub fn fit(payload_len: usize) -> Result<Tier> {
        let total = payload_len
            .checked_add(OVERHEAD)
            .ok_or(PacketError::TooLarge)?;
        [Tier::S, Tier::M, Tier::L]
            .into_iter()
            .find(|t| total <= t.size())
            .ok_or(PacketError::TooLarge)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PacketId(pub [u8; 16]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub kind: Kind,
    pub hops: u8,
    pub tier: Tier,
    pub id: PacketId,
    pub expires_at: u32,
    pub mailbox: MailboxId,
    pub payload: Vec<u8>,
}

/// Default expiry from `now`, saturated into a `u32`.
pub fn default_expiry(now: u64) -> u32 {
    u32::try_from(now.saturating_add(DEFAULT_TTL_SECS)).unwrap_or(u32::MAX)
}

/// SHA-512 label of the daily blinding factor of an intro mailbox key.
pub const INTRO_BLIND_LABEL: &[u8] = b"barking/v2/intro-blind";
/// SHA-512 label of the daily nonce prefix of the blinded secret key.
pub const INTRO_BLIND_PREFIX_LABEL: &[u8] = b"barking/v2/intro-blind-prefix";
/// BLAKE3 context of the introduction mailbox (first message), spec F3 §7.2.
pub const INTRO_MAILBOX_CONTEXT: &str = "barking/v3/intro-mailbox";
/// BLAKE3 context of the day key of an introduction secret: what the
/// mailbox takes in place of the secret, so that a node shown one day's key
/// (a push subscription) can neither link the days nor compute another.
pub const INTRO_DAY_CONTEXT: &str = "barking/v3/intro-day";
/// BLAKE3 context of a rescue device's introduction mailbox: derived from
/// its blinded key alone. Only the holders of its certificate (my
/// contacts) know that key, so no secret is needed.
pub const RESCUE_MAILBOX_CONTEXT: &str = "barking/v2/intro-mailbox";
/// Size of an identity's introduction secret, carried by its card.
pub const INTRO_SECRET_LEN: usize = 16;

/// Daily blinding factor of the device signing key `a` (Tor v3 style key
/// blinding, spec B3): `h_d = SHA-512(INTRO_BLIND_LABEL || a || day LE)`,
/// reduced modulo the group order `l`.
fn blind_factor(a: &[u8; 32], day: u32) -> Scalar {
    let h: [u8; 64] = Sha512::new()
        .chain_update(INTRO_BLIND_LABEL)
        .chain_update(a)
        .chain_update(day.to_le_bytes())
        .finalize()
        .into();
    Scalar::from_bytes_mod_order_wide(&h)
}

/// The device signing key `a` blinded for `day`: `A_d = h_d · A`. Anyone
/// holding the device's card computes it; from `A_d` nobody can find `A`
/// nor the key of another day. `None` unless `a` is the canonical encoding
/// of a curve point of large order (a device's key always is).
pub fn blind_public(a: &[u8; 32], day: u32) -> Option<[u8; 32]> {
    let point = CompressedEdwardsY(*a).decompress_rfc8032()?;
    if point.is_small_order() {
        return None;
    }
    Some((blind_factor(a, day) * point).compress().to_bytes())
}

/// Day key of the introduction secret `intro`:
/// `BLAKE3 derive_key(INTRO_DAY_CONTEXT, intro || day LE)`.
pub fn intro_day_key(intro: &[u8; INTRO_SECRET_LEN], day: u32) -> [u8; 32] {
    let mut input = [0u8; INTRO_SECRET_LEN + 4];
    input[..INTRO_SECRET_LEN].copy_from_slice(intro);
    input[INTRO_SECRET_LEN..].copy_from_slice(&day.to_le_bytes());
    blake3::derive_key(INTRO_DAY_CONTEXT, &input)
}

fn first_16(full: &[u8; 32]) -> MailboxId {
    let mut out = [0u8; 16];
    out.copy_from_slice(&full[..16]);
    MailboxId(out)
}

/// Introduction mailbox of the day's blinded key `a_d` (`blind_public`)
/// under the day key `k_d` (`intro_day_key`):
/// `BLAKE3 derive_key(INTRO_MAILBOX_CONTEXT, a_d || day LE || k_d)`, first
/// 16 bytes. What a node checks an owner proof against: it never sees `A`
/// nor the secret.
pub fn intro_mailbox_blinded(a_d: &[u8; 32], day: u32, k_d: &[u8; 32]) -> MailboxId {
    let mut input = [0u8; 68];
    input[..32].copy_from_slice(a_d);
    input[32..36].copy_from_slice(&day.to_le_bytes());
    input[36..].copy_from_slice(k_d);
    first_16(&blake3::derive_key(INTRO_MAILBOX_CONTEXT, &input))
}

/// Introduction mailbox of the device whose signing key is `a`, for `day`,
/// under its identity's introduction secret `intro`: without the current
/// secret, nobody finds it. `None` for a key `blind_public` refuses.
pub fn intro_mailbox(a: &[u8; 32], day: u32, intro: &[u8; INTRO_SECRET_LEN]) -> Option<MailboxId> {
    blind_public(a, day).map(|a_d| intro_mailbox_blinded(&a_d, day, &intro_day_key(intro, day)))
}

/// Introduction mailbox of a rescue device whose signing key is `a`, for
/// `day`: `BLAKE3 derive_key(RESCUE_MAILBOX_CONTEXT, a_d || day LE)`, first
/// 16 bytes. `None` for a key `blind_public` refuses.
pub fn rescue_mailbox(a: &[u8; 32], day: u32) -> Option<MailboxId> {
    let a_d = blind_public(a, day)?;
    let mut input = [0u8; 36];
    input[..32].copy_from_slice(&a_d);
    input[32..].copy_from_slice(&day.to_le_bytes());
    Some(first_16(&blake3::derive_key(
        RESCUE_MAILBOX_CONTEXT,
        &input,
    )))
}

/// Signs `msg` with the device key `dev` blinded for `day`; returns the
/// blinded public key (`blind_public` of the device key) and the Ed25519
/// signature, which verifies (`verify_strict`) under that key only. Secret
/// scalar `a_d = h_d · a mod l`, nonce prefix
/// `SHA-512(INTRO_BLIND_PREFIX_LABEL || prefix || day LE)[..32]`: each day
/// is a distinct Ed25519 key with its own deterministic nonces, and the
/// public key given to `raw_sign` is always the one of the secret scalar.
pub fn sign_blinded(dev: &SigningKey, day: u32, msg: &[u8]) -> ([u8; 32], [u8; 64]) {
    let a = dev.verifying_key().to_bytes();
    let esk = ExpandedSecretKey::from(dev.as_bytes());
    // The nonce key, and the hash it is cut from, are secrets: wiped on drop.
    let prefix: Zeroizing<[u8; 64]> = Zeroizing::new(
        Sha512::new()
            .chain_update(INTRO_BLIND_PREFIX_LABEL)
            .chain_update(esk.hash_prefix)
            .chain_update(day.to_le_bytes())
            .finalize()
            .into(),
    );
    let mut hash_prefix = Zeroizing::new([0u8; 32]);
    hash_prefix.copy_from_slice(&prefix[..32]);
    let blinded = ExpandedSecretKey {
        scalar: blind_factor(&a, day) * esk.scalar,
        hash_prefix: *hash_prefix,
    };
    let key = VerifyingKey::from(&blinded);
    let sig = raw_sign::<Sha512>(&blinded, msg, &key);
    (key.to_bytes(), sig.to_bytes())
}

/// BLAKE3 context of the owner signature over a push subscription.
pub const OWNER_CONTEXT: &str = "barking/v1/subscribe-owner";

/// Message the owner of an intro mailbox signs, with its key blinded for
/// `day` (`sign_blinded`), to prove ownership of a push subscription: BLAKE3
/// `derive_key(OWNER_CONTEXT, subscription_hash || day.to_be_bytes() ||
/// blinded)`, raw 32 bytes. Lives here, beside `intro_mailbox`, so the
/// device key is only ever asked to sign this domain-separated message.
pub fn owner_message(subscription_hash: &[u8; 32], day: u32, blinded: &[u8; 32]) -> [u8; 32] {
    let mut input = [0u8; 68];
    input[..32].copy_from_slice(subscription_hash);
    input[32..36].copy_from_slice(&day.to_be_bytes());
    input[36..].copy_from_slice(blinded);
    blake3::derive_key(OWNER_CONTEXT, &input)
}

#[cfg(test)]
mod tests;
