//! Durable encrypted slots on the nodes (protocol 6): the signed bytes of a
//! write or a deletion, the owner-bound slot identifier and the checks a node
//! runs before it stores anything. A slot is an opaque blob split into parts
//! of at most `MAX_SLOT_PART` bytes, so that each request stays small.
//!
//! The labels and layouts here are shared with `barking-core`, which signs
//! the same bytes without depending on this crate: see the pinned vector in
//! the tests.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::msg::{ErrorReason, Request};

/// Derivation of the slot identifier from the owner key.
pub const BACKUP_SLOT: &[u8] = b"barking backup slot";
/// Signature domain of a slot deposit.
pub const SLOT_PUT: &[u8] = b"barking/v1/slot-put";
/// Signature domain of a slot deletion.
pub const SLOT_DELETE: &[u8] = b"barking/v1/slot-delete";

/// Most bytes of data in one part of a slot.
pub const MAX_SLOT_PART: usize = 48 * 1024;
/// Most bytes a slot holds (the largest backup tier).
pub const MAX_SLOT_BYTES: usize = 1024 * 1024;

/// Identifier of the slot of `owner`: `BLAKE3(BACKUP_SLOT || owner)`.
pub fn slot_of(owner: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(BACKUP_SLOT);
    h.update(owner);
    *h.finalize().as_bytes()
}

/// Bytes the owner signs to write one part: `SLOT_PUT || slot || seq_le ||
/// part_le || parts_le || BLAKE3(data)`.
pub fn put_signed_bytes(slot: &[u8; 32], seq: u64, part: u16, parts: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SLOT_PUT.len() + 32 + 8 + 2 + 2 + 32);
    out.extend_from_slice(SLOT_PUT);
    out.extend_from_slice(slot);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&part.to_le_bytes());
    out.extend_from_slice(&parts.to_le_bytes());
    out.extend_from_slice(blake3::hash(data).as_bytes());
    out
}

/// Bytes the owner signs to delete a slot: `SLOT_DELETE || slot || seq_le`.
pub fn delete_signed_bytes(slot: &[u8; 32], seq: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(SLOT_DELETE.len() + 32 + 8);
    out.extend_from_slice(SLOT_DELETE);
    out.extend_from_slice(slot);
    out.extend_from_slice(&seq.to_le_bytes());
    out
}

/// The fields of `Request::PutSlot`. `pow` is the proof of work the caller
/// computed for the node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutSlot {
    pub slot: [u8; 32],
    pub owner: [u8; 32],
    pub seq: u64,
    pub part: u16,
    pub parts: u16,
    pub data: Vec<u8>,
    #[serde(with = "crate::push::signature_bytes")]
    pub sig: [u8; 64],
    pub pow: u64,
}

impl From<PutSlot> for Request {
    fn from(p: PutSlot) -> Request {
        Request::PutSlot {
            slot: p.slot,
            owner: p.owner,
            seq: p.seq,
            part: p.part,
            parts: p.parts,
            data: p.data,
            sig: p.sig,
            pow: p.pow,
        }
    }
}

/// One part of a slot, as a node returns it (`Response::Slot`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotPart {
    pub seq: u64,
    pub part: u16,
    pub parts: u16,
    pub data: Vec<u8>,
    /// When the node stored it, seconds since the Unix epoch.
    pub stored_at: u64,
}

/// True if `part` of `parts` and its `len` bytes fit the slot limits.
pub(crate) fn part_fits(part: u16, parts: u16, len: usize) -> bool {
    part < parts
        && len <= MAX_SLOT_PART
        && usize::from(parts) * MAX_SLOT_PART <= MAX_SLOT_BYTES + MAX_SLOT_PART
}

/// Checks a slot write the way a node must before storing it: the slot is
/// the owner's, the part is in range and within size, and the owner signed
/// it. Everything refused is `Malformed`. Neither `seq` freshness nor proof
/// of work are checked here.
pub fn check_put(req: &PutSlot) -> Result<(), ErrorReason> {
    if req.slot != slot_of(&req.owner) || !part_fits(req.part, req.parts, req.data.len()) {
        return Err(ErrorReason::Malformed);
    }
    let msg = put_signed_bytes(&req.slot, req.seq, req.part, req.parts, &req.data);
    verify(&req.owner, &msg, &req.sig)
}

/// Checks a slot deletion: the slot is the owner's and the owner signed it.
pub fn check_delete(
    slot: &[u8; 32],
    owner: &[u8; 32],
    seq: u64,
    sig: &[u8; 64],
) -> Result<(), ErrorReason> {
    if *slot != slot_of(owner) {
        return Err(ErrorReason::Malformed);
    }
    verify(owner, &delete_signed_bytes(slot, seq), sig)
}

fn verify(owner: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> Result<(), ErrorReason> {
    let key = VerifyingKey::from_bytes(owner).map_err(|_| ErrorReason::Malformed)?;
    key.verify_strict(msg, &Signature::from_bytes(sig))
        .map_err(|_| ErrorReason::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ErrorReason, Request};
    use ed25519_dalek::{Signer, SigningKey};

    fn owner_key() -> SigningKey {
        SigningKey::from_bytes(&[9; 32])
    }

    fn signed_put(seq: u64, part: u16, parts: u16, data: Vec<u8>) -> PutSlot {
        let key = owner_key();
        let owner = key.verifying_key().to_bytes();
        let slot = slot_of(&owner);
        let sig = key
            .sign(&put_signed_bytes(&slot, seq, part, parts, &data))
            .to_bytes();
        PutSlot {
            slot,
            owner,
            seq,
            part,
            parts,
            data,
            sig,
            pow: 0,
        }
    }

    #[test]
    fn slot_is_bound_to_owner() {
        let ok = signed_put(1, 0, 1, vec![1, 2, 3]);
        assert_eq!(check_put(&ok), Ok(()));
        let mut other = ok.clone();
        other.slot = slot_of(&[1; 32]);
        assert_eq!(check_put(&other), Err(ErrorReason::Malformed));
    }

    #[test]
    fn put_with_wrong_signature_is_malformed() {
        let mut p = signed_put(1, 0, 1, vec![1, 2, 3]);
        p.sig[0] ^= 1;
        assert_eq!(check_put(&p), Err(ErrorReason::Malformed));
        // A signature over other data, a newer seq or another part fails too.
        let mut p = signed_put(1, 0, 1, vec![1, 2, 3]);
        p.data[0] ^= 1;
        assert_eq!(check_put(&p), Err(ErrorReason::Malformed));
        let mut p = signed_put(1, 0, 2, vec![1, 2, 3]);
        p.seq = 2;
        assert_eq!(check_put(&p), Err(ErrorReason::Malformed));
        let mut p = signed_put(1, 0, 2, vec![1, 2, 3]);
        p.part = 1;
        assert_eq!(check_put(&p), Err(ErrorReason::Malformed));
    }

    #[test]
    fn part_out_of_range_is_malformed() {
        assert_eq!(
            check_put(&signed_put(1, 1, 1, vec![0])),
            Err(ErrorReason::Malformed)
        );
        assert_eq!(
            check_put(&signed_put(1, 0, 0, vec![0])),
            Err(ErrorReason::Malformed)
        );
        assert_eq!(check_put(&signed_put(1, 21, 22, vec![0])), Ok(()));
    }

    #[test]
    fn oversized_part_is_refused() {
        let full = signed_put(1, 0, 1, vec![0; MAX_SLOT_PART]);
        assert_eq!(check_put(&full), Ok(()));
        let big = signed_put(1, 0, 1, vec![0; MAX_SLOT_PART + 1]);
        assert_eq!(check_put(&big), Err(ErrorReason::Malformed));
        // 22 parts of 48 KiB hold the 1 MiB maximum plus the padding of the
        // last part; 23 hold more than that.
        assert_eq!(check_put(&signed_put(1, 0, 22, vec![0])), Ok(()));
        assert_eq!(
            check_put(&signed_put(1, 0, 23, vec![0])),
            Err(ErrorReason::Malformed)
        );
    }

    #[test]
    fn put_slot_round_trips_postcard() {
        let put = signed_put(7, 1, 3, vec![5; 100]);
        let req: Request = put.clone().into();
        let bytes = postcard::to_allocvec(&req).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), req);
        let get = Request::GetSlot {
            slot: put.slot,
            part: 2,
        };
        let bytes = postcard::to_allocvec(&get).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), get);
        let del = Request::DeleteSlot {
            slot: put.slot,
            owner: put.owner,
            seq: 8,
            sig: put.sig,
            pow: 3,
        };
        let bytes = postcard::to_allocvec(&del).unwrap();
        assert_eq!(postcard::from_bytes::<Request>(&bytes).unwrap(), del);
    }

    /// Fixed vector shared with barking-core (Task 12 asserts the same):
    /// owner = bytes 0..32, data = `i * 7` for i in 0..40, seq =
    /// 0x0102030405060708, part 2 of 5.
    #[test]
    fn shared_slot_vector() {
        let owner: [u8; 32] = core::array::from_fn(|i| i as u8);
        let slot = slot_of(&owner);
        assert_eq!(
            hex(&slot),
            "79abbc06b30ef038a67fd6486902796e1bf7bb7c74cb3948362065d06360e6ed"
        );
        let data: Vec<u8> = (0..40u8).map(|i| i.wrapping_mul(7)).collect();
        assert_eq!(
            hex(&put_signed_bytes(&slot, 0x0102_0304_0506_0708, 2, 5, &data)),
            "6261726b696e672f76312f736c6f742d70757479abbc06b30ef038a67fd6486902796e1bf7bb7c74cb3948362065d06360e6ed080706050403020102000500fa3ba8715a2554b8584a9b21bd0b9566a2610ee32d813c575bc90747888369cb"
        );
        assert_eq!(
            hex(&delete_signed_bytes(&slot, 0x0102_0304_0506_0708)),
            "6261726b696e672f76312f736c6f742d64656c65746579abbc06b30ef038a67fd6486902796e1bf7bb7c74cb3948362065d06360e6ed0807060504030201"
        );
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }
}
