//! Attachment chunks on the nodes (protocol 7): the limits, the signed bytes
//! of a deletion, the proof of work contents and the shape checks a node runs
//! before it stores or erases anything. A chunk is an opaque blob of
//! `MIN_CHUNK_BYTES..=MAX_CHUNK_BYTES` bytes (ciphertext plus its 16-byte
//! tag); its bytes stream on the request's stream after the request frame, so
//! the frame itself stays small.
//!
//! The deletion labels and layout are shared with `barking-core`, which signs
//! the same bytes without depending on this crate: see the pinned vector in
//! the tests.

use std::time::Duration;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use barking_packet::MailboxId;

use crate::msg::{ErrorReason, Request};
use crate::pow;

/// Largest chunk a node stores: 4 MiB of plaintext plus the 16-byte tag.
pub const MAX_CHUNK_BYTES: u32 = (4 << 20) + 16;
/// Smallest chunk a node stores: 1 KiB of padded plaintext plus the tag.
pub const MIN_CHUNK_BYTES: u32 = 1024 + 16;
/// Longest a node keeps a chunk: 7 days.
pub const CHUNK_LIFETIME_SECS: u64 = 604_800;
/// Clock tolerance on a chunk's expiry: one hour.
pub const CHUNK_EXPIRY_SKEW_SECS: u64 = 3_600;
/// Clock tolerance on a deletion's time: one hour either way.
pub const CHUNK_DELETE_SKEW_SECS: u64 = 3_600;

/// Part of a chunk transfer's deadline that does not depend on its size.
pub const CHUNK_DEADLINE_BASE: Duration = Duration::from_secs(10);
/// Lowest throughput a chunk transfer's deadline allows for: 32 KiB/s, the
/// nodes' default `min_send_rate`.
pub const CHUNK_DEADLINE_RATE: u64 = 32 * 1024;

/// Deadline of a chunk transfer of `len` bytes, either way, shared by the
/// client and the node: `CHUNK_DEADLINE_BASE + len / CHUNK_DEADLINE_RATE`
/// (4 MiB: about 138 s). A node never cuts a transfer before it: it may
/// only add a grace on top, so a slow phone is never cut by the node first.
pub fn chunk_deadline(len: u32) -> Duration {
    let transfer = Duration::from_secs_f64(f64::from(len) / CHUNK_DEADLINE_RATE as f64);
    CHUNK_DEADLINE_BASE.saturating_add(transfer)
}

/// Signature domain of a chunk deletion.
pub const CHUNK_DELETE: &[u8] = b"barking/v1/chunk-delete";
/// BLAKE3 context of the content a chunk proof of work covers.
pub const CHUNK_POW_CONTEXT: &str = "barking/v1/chunk-pow";

/// The fields of `Request::PutChunk`. `pow` is the proof of work the caller
/// computed for the node: `pow::solve` over `put_pow_content` and the
/// mailbox `chunk[..16]` (`pow_mailbox`). `len` raw bytes follow the request
/// frame; `data_hash` is their BLAKE3 hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutChunk {
    pub chunk: [u8; 32],
    pub len: u32,
    pub data_hash: [u8; 32],
    /// Public key of the attachment's deletion key pair.
    pub delete_key: [u8; 32],
    pub expires_at: u64,
    pub pow: u64,
}

impl From<PutChunk> for Request {
    fn from(p: PutChunk) -> Request {
        Request::PutChunk {
            chunk: p.chunk,
            len: p.len,
            data_hash: p.data_hash,
            delete_key: p.delete_key,
            expires_at: p.expires_at,
            pow: p.pow,
        }
    }
}

/// What a node answers to `GetChunk` (`Response::Chunk`, then the bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChunkRead {
    /// The chunk's bytes and the expiry the node stored.
    Data { bytes: Vec<u8>, expires_at: u64 },
    /// The node holds no such chunk.
    NotFound,
}

/// Content of a chunk deposit's proof of work: `BLAKE3::derive_key(
/// CHUNK_POW_CONTEXT, chunk || data_hash || delete_key || expires_at_le)`.
pub fn put_pow_content(p: &PutChunk) -> [u8; 32] {
    let mut input = Vec::with_capacity(32 * 3 + 8);
    input.extend_from_slice(&p.chunk);
    input.extend_from_slice(&p.data_hash);
    input.extend_from_slice(&p.delete_key);
    input.extend_from_slice(&p.expires_at.to_le_bytes());
    blake3::derive_key(CHUNK_POW_CONTEXT, &input)
}

/// Bytes the deletion key signs to erase an attachment's chunks:
/// `CHUNK_DELETE || delete_key || at_le`.
pub fn delete_signed_bytes(delete_key: &[u8; 32], at: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(CHUNK_DELETE.len() + 32 + 8);
    out.extend_from_slice(CHUNK_DELETE);
    out.extend_from_slice(delete_key);
    out.extend_from_slice(&at.to_le_bytes());
    out
}

/// Content of a chunk deletion's proof of work: `BLAKE3::derive_key(
/// CHUNK_POW_CONTEXT, delete_signed_bytes)`.
pub fn delete_pow_content(delete_key: &[u8; 32], at: u64) -> [u8; 32] {
    blake3::derive_key(CHUNK_POW_CONTEXT, &delete_signed_bytes(delete_key, at))
}

/// Mailbox a chunk deposit's proof of work is bound to: the first 16 bytes
/// of the chunk id.
pub fn put_pow_mailbox(chunk: &[u8; 32]) -> MailboxId {
    mailbox_of(chunk)
}

/// Mailbox a chunk deletion's proof of work is bound to: the first 16 bytes
/// of the deletion key.
pub fn delete_pow_mailbox(delete_key: &[u8; 32]) -> MailboxId {
    mailbox_of(delete_key)
}

fn mailbox_of(bytes: &[u8; 32]) -> MailboxId {
    let mut id = [0; 16];
    id.copy_from_slice(&bytes[..16]);
    MailboxId(id)
}

/// True if `nonce` is a deposit proof of work of at least `bits` bits.
pub fn check_put_pow(p: &PutChunk, nonce: u64, bits: u8) -> bool {
    pow::check(&put_pow_content(p), &put_pow_mailbox(&p.chunk), nonce, bits)
}

/// Searches a deposit proof of work; `None` beyond `pow::MAX_POW_BITS`. Pure
/// computation: run it outside an async loop.
pub fn solve_put_pow(p: &PutChunk, bits: u8) -> Option<u64> {
    pow::solve(&put_pow_content(p), &put_pow_mailbox(&p.chunk), bits)
}

/// True if `nonce` is a deletion proof of work of at least `bits` bits.
pub fn check_delete_pow(delete_key: &[u8; 32], at: u64, nonce: u64, bits: u8) -> bool {
    pow::check(
        &delete_pow_content(delete_key, at),
        &delete_pow_mailbox(delete_key),
        nonce,
        bits,
    )
}

/// Searches a deletion proof of work; `None` beyond `pow::MAX_POW_BITS`.
pub fn solve_delete_pow(delete_key: &[u8; 32], at: u64, bits: u8) -> Option<u64> {
    pow::solve(
        &delete_pow_content(delete_key, at),
        &delete_pow_mailbox(delete_key),
        bits,
    )
}

/// Checks a chunk deposit's shape the way a node must before it reads the
/// body: `len` within `MIN_CHUNK_BYTES..=MAX_CHUNK_BYTES` (`Malformed`),
/// then `now < expires_at <= now + CHUNK_LIFETIME_SECS +
/// CHUNK_EXPIRY_SKEW_SECS` (`Expired`, `TooFarInFuture`). Proof of work and
/// quotas are not checked here.
pub fn check_put_shape(p: &PutChunk, now: u64) -> Result<(), ErrorReason> {
    if !(MIN_CHUNK_BYTES..=MAX_CHUNK_BYTES).contains(&p.len) {
        return Err(ErrorReason::Malformed);
    }
    if p.expires_at <= now {
        return Err(ErrorReason::Expired);
    }
    let furthest = now
        .saturating_add(CHUNK_LIFETIME_SECS)
        .saturating_add(CHUNK_EXPIRY_SKEW_SECS);
    if p.expires_at > furthest {
        return Err(ErrorReason::TooFarInFuture);
    }
    Ok(())
}

/// Checks a chunk deletion: `at` within `CHUNK_DELETE_SKEW_SECS` of `now`,
/// then `delete_key`'s signature of `delete_signed_bytes`. Everything
/// refused is `Malformed`.
pub fn check_delete(
    delete_key: &[u8; 32],
    at: u64,
    sig: &[u8; 64],
    now: u64,
) -> Result<(), ErrorReason> {
    if at.abs_diff(now) > CHUNK_DELETE_SKEW_SECS {
        return Err(ErrorReason::Malformed);
    }
    let key = VerifyingKey::from_bytes(delete_key).map_err(|_| ErrorReason::Malformed)?;
    key.verify_strict(
        &delete_signed_bytes(delete_key, at),
        &Signature::from_bytes(sig),
    )
    .map_err(|_| ErrorReason::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const NOW: u64 = 1_900_000_000;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[9; 32])
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn sign_delete(key: &SigningKey, at: u64) -> [u8; 64] {
        let delete_key = key.verifying_key().to_bytes();
        key.sign(&delete_signed_bytes(&delete_key, at)).to_bytes()
    }

    fn put(len: u32, expires_at: u64) -> PutChunk {
        PutChunk {
            chunk: [1; 32],
            len,
            data_hash: [2; 32],
            delete_key: [3; 32],
            expires_at,
            pow: 0,
        }
    }

    /// The deletion's signed bytes, pinned: the same vector is pinned in
    /// `barking-core`, which signs without depending on this crate.
    #[test]
    fn delete_signed_bytes_pinned() {
        assert_eq!(
            hex(&delete_signed_bytes(&[7; 32], 1_900_000_000)),
            PINNED_DELETE
        );
    }

    const PINNED_DELETE: &str = "6261726b696e672f76312f6368756e6b2d64656c657465070707070707070707070707070707070707070707070707070707070707070700b33f7100000000";

    #[test]
    fn check_delete_skew_and_signature() {
        let k = key();
        let dk = k.verifying_key().to_bytes();
        assert_eq!(check_delete(&dk, NOW, &sign_delete(&k, NOW), NOW), Ok(()));
        // The edge of the skew, either way.
        let early = NOW - CHUNK_DELETE_SKEW_SECS;
        assert_eq!(
            check_delete(&dk, early, &sign_delete(&k, early), NOW),
            Ok(())
        );
        let late = NOW + CHUNK_DELETE_SKEW_SECS;
        assert_eq!(check_delete(&dk, late, &sign_delete(&k, late), NOW), Ok(()));
        let old = NOW - 3_601;
        assert_eq!(
            check_delete(&dk, old, &sign_delete(&k, old), NOW),
            Err(ErrorReason::Malformed)
        );
        let ahead = NOW + 3_601;
        assert_eq!(
            check_delete(&dk, ahead, &sign_delete(&k, ahead), NOW),
            Err(ErrorReason::Malformed)
        );
        let other = SigningKey::from_bytes(&[10; 32]);
        assert_eq!(
            check_delete(&dk, NOW, &sign_delete(&other, NOW), NOW),
            Err(ErrorReason::Malformed)
        );
    }

    #[test]
    fn chunk_deadline_grows_with_the_chunk() {
        assert_eq!(chunk_deadline(0), Duration::from_secs(10));
        assert_eq!(chunk_deadline(32 * 1024), Duration::from_secs(11));
        let big = chunk_deadline(MAX_CHUNK_BYTES);
        assert!(big > Duration::from_secs(138) && big < Duration::from_secs(139));
    }

    #[test]
    fn put_shape_bounds() {
        let ok_exp = NOW + 3_600;
        assert_eq!(check_put_shape(&put(MIN_CHUNK_BYTES, ok_exp), NOW), Ok(()));
        assert_eq!(check_put_shape(&put(MAX_CHUNK_BYTES, ok_exp), NOW), Ok(()));
        assert_eq!(
            check_put_shape(&put(MAX_CHUNK_BYTES + 1, ok_exp), NOW),
            Err(ErrorReason::Malformed)
        );
        assert_eq!(
            check_put_shape(&put(MIN_CHUNK_BYTES - 1, ok_exp), NOW),
            Err(ErrorReason::Malformed)
        );
        assert_eq!(
            check_put_shape(&put(MIN_CHUNK_BYTES, NOW + 604_800 + 3_601), NOW),
            Err(ErrorReason::TooFarInFuture)
        );
        assert_eq!(
            check_put_shape(&put(MIN_CHUNK_BYTES, NOW + 604_800 + 3_600), NOW),
            Ok(())
        );
        assert_eq!(
            check_put_shape(&put(MIN_CHUNK_BYTES, NOW), NOW),
            Err(ErrorReason::Expired)
        );
    }

    #[test]
    fn put_converts_to_the_request() {
        let p = put(MIN_CHUNK_BYTES, NOW + 1);
        let Request::PutChunk {
            chunk, len, pow, ..
        } = Request::from(p.clone())
        else {
            panic!("not a PutChunk");
        };
        assert_eq!((chunk, len, pow), (p.chunk, p.len, p.pow));
    }

    #[test]
    fn pow_round_trips_and_binds_its_inputs() {
        let p = put(MIN_CHUNK_BYTES, NOW + 1);
        let nonce = solve_put_pow(&p, 4).unwrap();
        assert!(check_put_pow(&p, nonce, 4));
        let mut moved = p.clone();
        moved.expires_at += 1;
        assert_ne!(put_pow_content(&p), put_pow_content(&moved));
        let dk = [5; 32];
        let nonce = solve_delete_pow(&dk, NOW, 4).unwrap();
        assert!(check_delete_pow(&dk, NOW, nonce, 4));
        assert_ne!(
            delete_pow_content(&dk, NOW),
            delete_pow_content(&dk, NOW + 1)
        );
    }
}
