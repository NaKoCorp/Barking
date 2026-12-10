//! Chunk crypto of an attachment (spec partie B, "Chiffrement et format").
//!
//! A random 32-byte file key per attachment; BLAKE3 `derive_key` subkeys
//! from it: the AEAD key (`ATTACHMENT_ENC`), the chunk id key
//! (`ATTACHMENT_CHUNK_ID`), the wire id (`ATTACHMENT_ID`) and the placement
//! mailbox (`ATTACHMENT_PLACE`). The file is padded to a size bucket
//! ([`padded_size`]) and cut in `CHUNK_BYTES` chunks; chunk `i` is sealed
//! with ChaCha20-Poly1305 under the nonce `i as u32 LE ‖ 0⁸` and the
//! associated data `ATTACHMENT_AAD ‖ chunks_le_u16 ‖ padded_le_u64`, so a
//! chunk tampered with, moved to another index or opened under another
//! layout (truncated or resized file) fails to open.
//!
//! Each attachment also has a random Ed25519 deletion key ([`DeleteKey`]):
//! its public half goes to the nodes with the chunks, and its signature over
//! `CHUNK_DELETE ‖ public ‖ at_le` (shared with `barking-proto`, pinned by
//! the same test vector) erases them.

use std::fmt;

use ed25519_dalek::{Signer, SigningKey};
use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::{CHUNK_BYTES, MAX_ATTACHMENT_BYTES};
use crate::crypto::{aead, labels};
use crate::{CoreError, Result};

/// Smallest padded size: 1 KiB.
const MIN_PADDED: u64 = 1024;
/// Padded sizes above this are whole multiples of it: 1 MiB.
const PAD_STEP: u64 = 1 << 20;
/// Size of the AEAD tag after each chunk.
const TAG_LEN: u64 = 16;

/// The random key of one attachment: every subkey, id and nonce derives
/// from it. Never logged; zeroized on drop.
///
/// It is also the key an [`AttachmentRef`](crate::media::AttachmentRef)
/// carries (`#[serde(transparent)]`: on the wire it is the bare 32 bytes,
/// as the plain array it replaced), so every clone is a copy that is wiped
/// on drop too. Its bytes are private: no copy leaves it by accident
/// ([`FileKey::from_bytes`], [`FileKey::as_bytes`]).
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FileKey([u8; 32]);

impl fmt::Debug for FileKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FileKey(<secret>)")
    }
}

impl FileKey {
    /// A fresh random key: no deduplication, two sends of one file differ.
    pub fn generate(rng: &mut impl CryptoRng) -> FileKey {
        let mut key = FileKey([0; 32]);
        rng.fill_bytes(&mut key.0);
        key
    }

    /// The all-zero key a history export carries: it never downloads.
    pub fn zero() -> FileKey {
        FileKey([0; 32])
    }

    /// The key of `bytes`, copied (the caller wipes its own copy).
    pub fn from_bytes(bytes: &[u8; 32]) -> FileKey {
        FileKey(*bytes)
    }

    /// The key's bytes, borrowed: never logged, never stored in clear.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn subkey(&self, context: &str) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(blake3::derive_key(context, &self.0))
    }
}

/// Size a file of `size` bytes is padded to before encryption: at least
/// 1 KiB, the next power of two up to 1 MiB, then the next multiple of
/// 1 MiB. The padding is zeros after the file end, all in the last chunk.
pub fn padded_size(size: u64) -> u64 {
    if size <= PAD_STEP {
        size.max(MIN_PADDED).next_power_of_two()
    } else {
        size.div_ceil(PAD_STEP).saturating_mul(PAD_STEP)
    }
}

/// Number of chunks of a padded file (`u16::MAX` past any real size).
pub fn chunk_count(padded: u64) -> u16 {
    u16::try_from(padded.div_ceil(CHUNK_BYTES)).unwrap_or(u16::MAX)
}

/// Plaintext length of chunk `index` of a padded file: `CHUNK_BYTES`, but
/// the rest for the last chunk; 0 for an index past the last chunk.
pub fn chunk_plain_len(padded: u64, index: u16) -> u64 {
    let start = u64::from(index) * CHUNK_BYTES;
    padded.saturating_sub(start).min(CHUNK_BYTES)
}

/// Length of sealed chunk `index` of a padded file, as it goes over the
/// network: its plaintext and the AEAD tag.
pub fn chunk_sealed_len(padded: u64, index: u16) -> u64 {
    chunk_plain_len(padded, index) + TAG_LEN
}

/// Id of chunk `index` on the nodes: `keyed_hash(ATTACHMENT_CHUNK_ID key,
/// index as u32 LE)`. Derived from the key, not from the content.
pub fn chunk_id(key: &FileKey, index: u16) -> [u8; 32] {
    let id_key = key.subkey(labels::ATTACHMENT_CHUNK_ID);
    *blake3::keyed_hash(&id_key, &u32::from(index).to_le_bytes()).as_bytes()
}

/// The attachment's id in messages (confirmations, asks): the first 16
/// bytes of the `ATTACHMENT_ID` subkey.
pub fn wire_id(key: &FileKey) -> [u8; 16] {
    first_16(&key.subkey(labels::ATTACHMENT_ID))
}

/// The mailbox the holders are chosen around: the first 16 bytes of the
/// `ATTACHMENT_PLACE` subkey.
pub fn placement(key: &FileKey) -> [u8; 16] {
    first_16(&key.subkey(labels::ATTACHMENT_PLACE))
}

fn first_16(bytes: &[u8; 32]) -> [u8; 16] {
    let mut out = [0; 16];
    out.copy_from_slice(&bytes[..16]);
    out
}

/// Whether `padded` is a size [`padded_size`] can give, within the limit.
fn is_layout(padded: u64) -> bool {
    (MIN_PADDED..=MAX_ATTACHMENT_BYTES).contains(&padded) && padded_size(padded) == padded
}

fn nonce(index: u16) -> [u8; 12] {
    let mut nonce = [0; 12];
    nonce[..4].copy_from_slice(&u32::from(index).to_le_bytes());
    nonce
}

fn aad(padded: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(labels::ATTACHMENT_AAD.len() + 2 + 8);
    out.extend_from_slice(labels::ATTACHMENT_AAD);
    out.extend_from_slice(&chunk_count(padded).to_le_bytes());
    out.extend_from_slice(&padded.to_le_bytes());
    out
}

/// Seals chunk `index` of a file padded to `padded`. `plain` must be
/// [`chunk_plain_len`] bytes long and `padded` a padded size, else
/// `Malformed`. The same key, index and plaintext always give the same
/// chunk (a re-upload sends identical bytes).
pub fn seal_chunk(key: &FileKey, index: u16, padded: u64, plain: &[u8]) -> Result<Vec<u8>> {
    if !is_layout(padded) || index >= chunk_count(padded) {
        return Err(CoreError::Malformed("attachment chunk layout"));
    }
    if plain.len() as u64 != chunk_plain_len(padded, index) {
        return Err(CoreError::Malformed("attachment chunk length"));
    }
    let enc = key.subkey(labels::ATTACHMENT_ENC);
    Ok(aead::seal(&enc, &nonce(index), &aad(padded), plain))
}

/// Opens chunk `index` of a file padded to `padded`. Any failure is
/// `Crypto`: a length other than `chunk_plain_len + 16`, a tampered byte,
/// another index or another layout.
pub fn open_chunk(key: &FileKey, index: u16, padded: u64, sealed: &[u8]) -> Result<Vec<u8>> {
    if !is_layout(padded) || index >= chunk_count(padded) {
        return Err(CoreError::Crypto);
    }
    if sealed.len() as u64 != chunk_sealed_len(padded, index) {
        return Err(CoreError::Crypto);
    }
    let enc = key.subkey(labels::ATTACHMENT_ENC);
    aead::open(&enc, &nonce(index), &aad(padded), sealed)
}

/// Bytes a deletion sent to node `node` signs: `CHUNK_DELETE ‖ node ‖
/// delete_key ‖ at_le`, as `barking_proto::chunk::delete_signed_bytes`
/// (same pinned vector). Naming the node keeps a deletion one holder saw
/// from being replayed on another.
pub fn delete_signed_bytes(node: &[u8; 32], delete_key: &[u8; 32], at: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(labels::CHUNK_DELETE.len() + 32 + 32 + 8);
    out.extend_from_slice(labels::CHUNK_DELETE);
    out.extend_from_slice(node);
    out.extend_from_slice(delete_key);
    out.extend_from_slice(&at.to_le_bytes());
    out
}

/// The deletion key pair of one attachment (spec: "Clé de suppression"):
/// the nodes hold its public half with the chunks; only the device that
/// keeps the private half can erase them. Zeroized on drop (`SigningKey`).
pub struct DeleteKey(SigningKey);

impl fmt::Debug for DeleteKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeleteKey(<secret>)")
    }
}

impl DeleteKey {
    /// A fresh random key pair.
    pub fn generate(rng: &mut impl CryptoRng) -> DeleteKey {
        let mut seed = Zeroizing::new([0u8; 32]);
        rng.fill_bytes(seed.as_mut());
        DeleteKey(SigningKey::from_bytes(&seed))
    }

    /// The key pair of a stored secret, borrowed: no copy of it is left
    /// behind on the stack (the caller wipes its own).
    pub fn from_bytes(secret: &[u8; 32]) -> DeleteKey {
        DeleteKey(SigningKey::from_bytes(secret))
    }

    /// The secret, for encrypted storage only.
    pub fn to_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    /// The public key the nodes check deletions against.
    pub fn public(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// Signature of a deletion sent to node `node` at time `at` over
    /// [`delete_signed_bytes`].
    pub fn sign_delete(&self, node: &[u8; 32], at: u64) -> [u8; 64] {
        self.0
            .sign(&delete_signed_bytes(node, &self.public(), at))
            .to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    const MIB: u64 = 1 << 20;

    fn rng() -> StdRng {
        StdRng::seed_from_u64(4)
    }

    #[test]
    fn file_key_serializes_as_32_bytes() {
        assert_eq!(
            postcard::to_allocvec(&FileKey([7; 32])).unwrap(),
            postcard::to_allocvec(&[7u8; 32]).unwrap()
        );
        let back: FileKey = postcard::from_bytes(&[7u8; 32]).unwrap();
        assert_eq!(back, FileKey([7; 32]));
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// The file of `size` bytes padded with zeros, cut in its chunks.
    fn chunks(size: u64) -> (u64, Vec<Vec<u8>>) {
        let padded = padded_size(size);
        let mut file: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        file.resize(padded as usize, 0);
        let mut out = Vec::new();
        let mut at = 0usize;
        for i in 0..chunk_count(padded) {
            let len = chunk_plain_len(padded, i) as usize;
            out.push(file[at..at + len].to_vec());
            at += len;
        }
        (padded, out)
    }

    fn sealed(key: &FileKey, size: u64) -> (u64, Vec<Vec<u8>>) {
        let (padded, plain) = chunks(size);
        let sealed = plain
            .iter()
            .enumerate()
            .map(|(i, p)| seal_chunk(key, i as u16, padded, p).unwrap())
            .collect();
        (padded, sealed)
    }

    #[test]
    fn padded_size_buckets() {
        assert_eq!(padded_size(0), 1024);
        assert_eq!(padded_size(1), 1024);
        assert_eq!(padded_size(1024), 1024);
        assert_eq!(padded_size(1025), 2048);
        assert_eq!(padded_size(700_000), MIB);
        assert_eq!(padded_size(MIB), MIB);
        assert_eq!(padded_size(MIB + 1), 2 * MIB);
        assert_eq!(padded_size(200 * MIB), 200 * MIB);
        assert_eq!(chunk_count(200 * MIB), 50);
        assert_eq!(chunk_count(200 * MIB), crate::attachment::MAX_CHUNKS);
        assert_eq!(chunk_count(10 * MIB), 3);
        assert_eq!(chunk_count(1024), 1);
    }

    #[test]
    fn stored_size_is_a_bucket() {
        for size in [1, 5_000, 3 * MIB, 9 * MIB] {
            let padded = padded_size(size);
            let total: u64 = (0..chunk_count(padded))
                .map(|i| chunk_plain_len(padded, i))
                .sum();
            assert_eq!(total, padded, "size {size}");
            assert_eq!(chunk_plain_len(padded, chunk_count(padded)), 0);
        }
        // The padding sits in the last chunk: the others are full.
        assert_eq!(chunk_plain_len(10 * MIB, 0), 4 * MIB);
        assert_eq!(chunk_plain_len(10 * MIB, 2), 2 * MIB);
    }

    #[test]
    fn chunks_roundtrip() {
        let key = FileKey::generate(&mut rng());
        for size in [0, 1, 5_000, 9 * MIB] {
            let (padded, plain) = chunks(size);
            let (_, sealed) = sealed(&key, size);
            for (i, s) in sealed.iter().enumerate() {
                assert_eq!(s.len() as u64, chunk_plain_len(padded, i as u16) + 16);
                assert_eq!(open_chunk(&key, i as u16, padded, s).unwrap(), plain[i]);
            }
        }
    }

    #[test]
    fn seal_refuses_a_wrong_length() {
        let key = FileKey::generate(&mut rng());
        let padded = padded_size(9 * MIB);
        let short = vec![0; (chunk_plain_len(padded, 0) - 1) as usize];
        assert!(matches!(
            seal_chunk(&key, 0, padded, &short),
            Err(CoreError::Malformed(_))
        ));
        assert!(matches!(
            seal_chunk(&key, 3, padded, &[]),
            Err(CoreError::Malformed(_))
        ));
        assert!(matches!(
            seal_chunk(&key, 0, 1000, &[0; 1000]),
            Err(CoreError::Malformed(_))
        ));
    }

    #[test]
    fn tampered_chunk_is_rejected() {
        let key = FileKey::generate(&mut rng());
        let (padded, mut sealed) = sealed(&key, 5_000);
        sealed[0][100] ^= 1;
        assert!(matches!(
            open_chunk(&key, 0, padded, &sealed[0]),
            Err(CoreError::Crypto)
        ));
    }

    #[test]
    fn reordered_chunk_is_rejected() {
        let key = FileKey::generate(&mut rng());
        let (padded, sealed) = sealed(&key, 9 * MIB);
        assert!(open_chunk(&key, 0, padded, &sealed[1]).is_err());
        assert!(open_chunk(&key, 1, padded, &sealed[0]).is_err());
    }

    #[test]
    fn truncated_or_resized_is_rejected() {
        let key = FileKey::generate(&mut rng());
        let (padded, sealed) = sealed(&key, 9 * MIB);
        let last = sealed.len() - 1;
        let index = last as u16;
        // The same last chunk read under another layout of the file.
        assert!(open_chunk(&key, index, 11 * MIB, &sealed[last]).is_err());
        assert!(open_chunk(&key, index, 12 * MIB, &sealed[last]).is_err());
        // A chunk cut by one byte.
        let cut = &sealed[last][..sealed[last].len() - 1];
        assert!(matches!(
            open_chunk(&key, index, padded, cut),
            Err(CoreError::Crypto)
        ));
        // An index past the last chunk.
        assert!(matches!(
            open_chunk(&key, index + 1, padded, &sealed[last]),
            Err(CoreError::Crypto)
        ));
    }

    /// Chunk 0 of a 9 MiB and of a 10 MiB layout has the same length and
    /// nonce: only the associated data tells the layouts apart.
    #[test]
    fn chunk_is_bound_to_its_layout() {
        let key = FileKey::generate(&mut rng());
        let (_, sealed) = sealed(&key, 9 * MIB);
        assert_eq!(chunk_plain_len(9 * MIB, 0), chunk_plain_len(10 * MIB, 0));
        assert!(open_chunk(&key, 0, 9 * MIB, &sealed[0]).is_ok());
        assert!(matches!(
            open_chunk(&key, 0, 10 * MIB, &sealed[0]),
            Err(CoreError::Crypto)
        ));
        // Same chunk count, other padded size; other chunk count.
        assert_eq!(chunk_count(9 * MIB), chunk_count(10 * MIB));
        assert_ne!(aad(9 * MIB), aad(10 * MIB));
        assert_ne!(chunk_count(4 * MIB), chunk_count(8 * MIB));
        assert_ne!(aad(4 * MIB), aad(8 * MIB));
        assert!(aad(9 * MIB).starts_with(labels::ATTACHMENT_AAD));
    }

    #[test]
    fn two_sends_differ() {
        let mut rng = rng();
        let a = FileKey::generate(&mut rng);
        let b = FileKey::generate(&mut rng);
        assert_ne!(chunk_id(&a, 0), chunk_id(&b, 0));
        assert_ne!(wire_id(&a), wire_id(&b));
        assert_ne!(placement(&a), placement(&b));
        assert_ne!(sealed(&a, 5_000).1, sealed(&b, 5_000).1);
    }

    #[test]
    fn ids_are_key_derived() {
        let key = FileKey::generate(&mut rng());
        assert_ne!(chunk_id(&key, 0), chunk_id(&key, 1));
        assert_eq!(chunk_id(&key, 0), chunk_id(&key, 0));
        assert_eq!(wire_id(&key), wire_id(&key));
        assert_eq!(placement(&key), placement(&key));
        assert_ne!(wire_id(&key), placement(&key));
        assert_ne!(wire_id(&key)[..], chunk_id(&key, 0)[..16]);
        // A re-upload sends the very same bytes.
        assert_eq!(sealed(&key, 5_000).1, sealed(&key, 5_000).1);
    }

    /// Same vector as `barking_proto::chunk::tests::PINNED_DELETE`: core
    /// and proto sign and check the same bytes.
    const PINNED_DELETE: &str = "6261726b696e672f76312f6368756e6b2d64656c6574650505050505050505050505050505050505050505050505050505050505050505070707070707070707070707070707070707070707070707070707070707070700b33f7100000000";

    #[test]
    fn delete_signed_bytes_matches_proto() {
        assert_eq!(
            hex(&delete_signed_bytes(&[5; 32], &[7; 32], 1_900_000_000)),
            PINNED_DELETE
        );
        let dk = DeleteKey::generate(&mut rng());
        let at = 1_900_000_000;
        let node = [5; 32];
        let public = ed25519_dalek::VerifyingKey::from_bytes(&dk.public()).unwrap();
        let sig = ed25519_dalek::Signature::from_bytes(&dk.sign_delete(&node, at));
        public
            .verify_strict(&delete_signed_bytes(&node, &dk.public(), at), &sig)
            .unwrap();
        assert!(
            public
                .verify_strict(&delete_signed_bytes(&node, &dk.public(), at + 1), &sig)
                .is_err()
        );
        // Another node's deletion is another signature.
        assert!(
            public
                .verify_strict(&delete_signed_bytes(&[6; 32], &dk.public(), at), &sig)
                .is_err()
        );
        let again = DeleteKey::from_bytes(&dk.to_bytes());
        assert_eq!(again.public(), dk.public());
    }

    #[test]
    fn secrets_are_zeroized_and_not_debugged() {
        fn assert_zod<T: ZeroizeOnDrop>() {}
        assert_zod::<FileKey>();
        assert_zod::<SigningKey>();
        let key = FileKey([0xab; 32]);
        assert!(!format!("{key:?}").contains("ab"));
        let dk = DeleteKey::from_bytes(&[0xab; 32]);
        assert!(!format!("{dk:?}").contains("ab"));
    }
}
