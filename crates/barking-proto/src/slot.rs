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

use barking_packet::MailboxId;

use crate::msg::{ErrorReason, Request};
use crate::pow;

/// Derivation of the slot identifier from the owner key.
pub const BACKUP_SLOT: &[u8] = b"barking backup slot";
/// Signature domain of a slot deposit.
pub const SLOT_PUT: &[u8] = b"barking/v1/slot-put";
/// Signature domain of a slot deletion.
pub const SLOT_DELETE: &[u8] = b"barking/v1/slot-delete";

/// BLAKE3 context of the content a slot proof of work covers.
pub const SLOT_POW_CONTEXT: &str = "barking/v1/slot-pow";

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

/// Content of a slot proof of work: `BLAKE3::derive_key(SLOT_POW_CONTEXT,
/// signed)`, where `signed` is `put_signed_bytes` of a write or
/// `delete_signed_bytes` of a deletion.
pub fn pow_content(signed: &[u8]) -> [u8; 32] {
    blake3::derive_key(SLOT_POW_CONTEXT, signed)
}

/// Mailbox a slot proof of work is bound to: the first 16 bytes of the slot.
pub fn pow_mailbox(slot: &[u8; 32]) -> MailboxId {
    let mut id = [0; 16];
    id.copy_from_slice(&slot[..16]);
    MailboxId(id)
}

/// True if `nonce` is a deposit proof of work (`pow::check`) of at least
/// `bits` bits over `pow_content(signed)` and `pow_mailbox(slot)`.
pub fn check_pow(slot: &[u8; 32], signed: &[u8], nonce: u64, bits: u8) -> bool {
    pow::check(&pow_content(signed), &pow_mailbox(slot), nonce, bits)
}

/// Searches for a nonce `check_pow` accepts at `bits` bits; `None` beyond
/// `pow::MAX_POW_BITS`. Pure computation: run it outside an async loop.
/// The bits come from the node, as for a deposit: its base difficulty
/// (`Session::pow_bits`) plus a surcharge as its slots fill up, which it
/// signals with `PowTooWeak`; `Session::put_slot_proved` and
/// `delete_slot_proved` run that loop.
pub fn solve_pow(slot: &[u8; 32], signed: &[u8], bits: u8) -> Option<u64> {
    pow::solve(&pow_content(signed), &pow_mailbox(slot), bits)
}

/// The fields of `Request::PutSlot`. `pow` is the proof of work the caller
/// computed for the node: `solve_pow` over `put_signed_bytes`.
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
    /// The owner's signature of `put_signed_bytes` for this part, as the
    /// writer sent it: the reader checks it (`part_signed`), so a node
    /// cannot serve bytes the owner never wrote.
    pub sig: [u8; 64],
}

/// What a node answers to `GetSlot` (`Session::get_slot`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotRead {
    /// A part of the complete seq it holds.
    Part(SlotPart),
    /// The slot was deleted at `seq` (its tombstone): `sig` is the owner's
    /// signature of `delete_signed_bytes` (`deletion_signed`).
    Deleted { seq: u64, sig: [u8; 64] },
    /// Nothing held for this slot, or not this part.
    NotFound,
}

/// True if `part`, served for `slot`, was signed by `owner` (whose slot it
/// is): a reader drops a part that fails it.
pub fn part_signed(slot: &[u8; 32], owner: &[u8; 32], part: &SlotPart) -> bool {
    *slot == slot_of(owner)
        && part_fits(part.part, part.parts, part.data.len())
        && verify(
            owner,
            &put_signed_bytes(slot, part.seq, part.part, part.parts, &part.data),
            &part.sig,
        )
        .is_ok()
}

/// True if a deletion of `slot` at `seq` was signed by `owner`.
pub fn deletion_signed(slot: &[u8; 32], owner: &[u8; 32], seq: u64, sig: &[u8; 64]) -> bool {
    check_delete(slot, owner, seq, sig).is_ok()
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
    use crate::{ErrorReason, Request, pow};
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

    /// M6, R57: a reader checks what a node served against the owner it
    /// expects: every part, and a deletion answer.
    #[test]
    fn served_part_and_deletion_are_checked_against_the_owner() {
        let put = signed_put(7, 1, 3, vec![5; 10]);
        let part = SlotPart {
            seq: put.seq,
            part: put.part,
            parts: put.parts,
            data: put.data.clone(),
            stored_at: 1,
            sig: put.sig,
        };
        assert!(part_signed(&put.slot, &put.owner, &part));
        let mut forged = part.clone();
        forged.data[0] ^= 1;
        assert!(!part_signed(&put.slot, &put.owner, &forged));
        let mut forged = part.clone();
        forged.seq += 1;
        assert!(!part_signed(&put.slot, &put.owner, &forged));
        // Another owner's slot: refused even with a valid signature.
        assert!(!part_signed(&slot_of(&[1; 32]), &put.owner, &part));
        let key = owner_key();
        let sig = key.sign(&delete_signed_bytes(&put.slot, 9)).to_bytes();
        assert!(deletion_signed(&put.slot, &put.owner, 9, &sig));
        assert!(!deletion_signed(&put.slot, &put.owner, 10, &sig));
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

    fn signed_delete(seq: u64) -> ([u8; 32], [u8; 32], [u8; 64]) {
        let key = owner_key();
        let owner = key.verifying_key().to_bytes();
        let slot = slot_of(&owner);
        let sig = key.sign(&delete_signed_bytes(&slot, seq)).to_bytes();
        (slot, owner, sig)
    }

    #[test]
    fn check_delete_requires_owner_signature() {
        let (slot, owner, sig) = signed_delete(4);
        assert_eq!(check_delete(&slot, &owner, 4, &sig), Ok(()));
        // Altered signature, or a signature of another seq.
        let mut bad = sig;
        bad[0] ^= 1;
        assert_eq!(
            check_delete(&slot, &owner, 4, &bad),
            Err(ErrorReason::Malformed)
        );
        assert_eq!(
            check_delete(&slot, &owner, 5, &sig),
            Err(ErrorReason::Malformed)
        );
        // Another key's signature, presented under its own key, does not
        // match the slot.
        let other = SigningKey::from_bytes(&[3; 32]);
        let other_owner = other.verifying_key().to_bytes();
        let other_sig = other.sign(&delete_signed_bytes(&slot, 4)).to_bytes();
        assert_eq!(
            check_delete(&slot, &other_owner, 4, &other_sig),
            Err(ErrorReason::Malformed)
        );
        // A slot that is not the owner's.
        let elsewhere = slot_of(&[1; 32]);
        let sig = owner_key()
            .sign(&delete_signed_bytes(&elsewhere, 4))
            .to_bytes();
        assert_eq!(
            check_delete(&elsewhere, &owner, 4, &sig),
            Err(ErrorReason::Malformed)
        );
        // A put signature does not delete.
        let put = signed_put(4, 0, 1, vec![1]);
        assert_eq!(
            check_delete(&put.slot, &put.owner, 4, &put.sig),
            Err(ErrorReason::Malformed)
        );
    }

    #[test]
    fn slot_pow_is_bound_to_the_signed_bytes() {
        let put = signed_put(4, 0, 1, vec![1, 2, 3]);
        let put_bytes = put_signed_bytes(&put.slot, 4, 0, 1, &put.data);
        let del_bytes = delete_signed_bytes(&put.slot, 4);
        let nonce = solve_pow(&put.slot, &put_bytes, 12).unwrap();
        assert!(check_pow(&put.slot, &put_bytes, nonce, 12));
        // The same nonce does not pass for other bytes (fixed inputs, so
        // this is deterministic): a delete, another slot, another seq.
        let others = [
            check_pow(&put.slot, &del_bytes, nonce, 12),
            check_pow(&slot_of(&[1; 32]), &put_bytes, nonce, 12),
            check_pow(
                &put.slot,
                &put_signed_bytes(&put.slot, 5, 0, 1, &put.data),
                nonce,
                12,
            ),
        ];
        assert_eq!(others, [false; 3]);
        // Beyond the maximum difficulty nothing is solved nor valid.
        assert_eq!(
            solve_pow(&put.slot, &put_bytes, pow::MAX_POW_BITS + 1),
            None
        );
        assert!(!check_pow(
            &put.slot,
            &put_bytes,
            nonce,
            pow::MAX_POW_BITS + 1
        ));
    }

    /// The proof inputs, pinned: content = BLAKE3 derive_key("barking/v1/slot-pow",
    /// signed bytes), mailbox = the first 16 bytes of the slot, then the
    /// deposit proof (`pow::check`).
    #[test]
    fn slot_pow_inputs_are_pinned() {
        let slot: [u8; 32] = core::array::from_fn(|i| i as u8);
        let signed = delete_signed_bytes(&slot, 1);
        assert_eq!(
            pow_content(&signed),
            blake3::derive_key("barking/v1/slot-pow", &signed)
        );
        assert_eq!(
            pow_mailbox(&slot).0,
            <[u8; 16]>::try_from(&slot[..16]).unwrap()
        );
        for nonce in 0..64 {
            assert_eq!(
                check_pow(&slot, &signed, nonce, 4),
                pow::check(&pow_content(&signed), &pow_mailbox(&slot), nonce, 4)
            );
        }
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
