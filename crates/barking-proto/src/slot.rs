//! Durable encrypted slots on the nodes (protocol 6): the signed bytes of a
//! write or a deletion, the owner-bound slot identifier and the checks a node
//! runs before it stores anything. A slot is an opaque blob split into parts
//! of at most `MAX_SLOT_PART` bytes, so that each request stays small.
//!
//! The labels and layouts here are shared with `barking-core`, which signs
//! the same bytes without depending on this crate: see the pinned vector in
//! the tests.
//!
//! **Slot proof** (security review E1). Beside the cheap BLAKE3 proof of
//! work of each request, a node requires a memory-hard proof of the owner's
//! slot for each epoch of its writes (`proof_epoch`: `seq >> 21`, about 24
//! days of the Unix-time seqs the core writes): a nonce whose
//! `Argon2id(m = ProofParams::mem_kib, t = 1, p = 1, password = nonce_le,
//! salt = proof_salt(slot, owner, epoch))` has `ProofParams::bits` leading
//! zero bits. A node checks it with one evaluation, on the first part of a
//! creation and on the first write of a slot it holds in a newer epoch. The
//! proof is bound to the slot, its owner and the epoch, not to a node: the
//! client solves it once per epoch, for every node of the write
//! (`solve_proof`). With `ProofParams::SLOT` (16 MiB, 7 bits), one
//! evaluation takes about 4.5 ms on an Apple M4 core, so a solve takes 128
//! evaluations on average, about 0.6 s there and 1 to 2 s on a phone.

use std::time::Instant;

use argon2::{Algorithm, Argon2, Block, Params, Version};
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
/// The sizes a slot's seq may hold, smallest first: the core's backup
/// buckets (`barking_core::core::BACKUP_BUCKETS`). A node lets a new slot
/// hold the first one only, and a slot grow one bucket a day.
pub const SLOT_BUCKETS: [u32; 4] = [16 << 10, 64 << 10, 256 << 10, 1 << 20];

/// Salt context of the slot proof.
pub const SLOT_PROOF_CONTEXT: &[u8] = b"barking/v1/slot-proof";
/// A slot proof holds for the seqs of one epoch: `seq >> SLOT_EPOCH_SHIFT`.
pub const SLOT_EPOCH_SHIFT: u32 = 21;
/// Most leading zero bits a slot proof may be asked: no solve beyond.
pub const MAX_PROOF_BITS: u8 = 16;

/// Cost of the slot proof: Argon2id over `mem_kib` KiB, one pass, one
/// lane, and `bits` leading zero bits of its 32-byte output (`2^bits`
/// evaluations to solve on average, one to check). Node and client must
/// agree: `SLOT` on the network, `LIGHT` between test nodes and clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofParams {
    pub mem_kib: u32,
    pub bits: u8,
}

impl ProofParams {
    /// The network's: 16 MiB, 7 bits.
    pub const SLOT: ProofParams = ProofParams {
        mem_kib: 16 * 1024,
        bits: 7,
    };
    /// Tests only: 8 KiB, 2 bits.
    pub const LIGHT: ProofParams = ProofParams {
        mem_kib: 8,
        bits: 2,
    };
}

impl Default for ProofParams {
    fn default() -> Self {
        ProofParams::SLOT
    }
}

/// The epoch of a slot write's `seq`: the proof it needs is that epoch's.
pub fn proof_epoch(seq: u64) -> u64 {
    seq >> SLOT_EPOCH_SHIFT
}

/// Salt of the slot proof: `BLAKE3(SLOT_PROOF_CONTEXT || slot || owner ||
/// epoch_le)`.
pub fn proof_salt(slot: &[u8; 32], owner: &[u8; 32], epoch: u64) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(SLOT_PROOF_CONTEXT);
    h.update(slot);
    h.update(owner);
    h.update(&epoch.to_le_bytes());
    *h.finalize().as_bytes()
}

/// Evaluates the slot proof of one slot, owner and epoch, nonce after
/// nonce, in one working memory.
pub struct SlotProver {
    argon: Argon2<'static>,
    memory: Vec<Block>,
    salt: [u8; 32],
    bits: u8,
}

impl SlotProver {
    /// `None` if `params` are not valid Argon2 parameters (below 8 KiB)
    /// or ask more than `MAX_PROOF_BITS`.
    pub fn new(
        params: ProofParams,
        slot: &[u8; 32],
        owner: &[u8; 32],
        epoch: u64,
    ) -> Option<SlotProver> {
        if params.bits > MAX_PROOF_BITS {
            return None;
        }
        let argon_params = Params::new(params.mem_kib, 1, 1, Some(32)).ok()?;
        let blocks = argon_params.block_count();
        Some(SlotProver {
            argon: Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params),
            memory: vec![Block::default(); blocks],
            salt: proof_salt(slot, owner, epoch),
            bits: params.bits,
        })
    }

    /// The 32-byte Argon2id output for `nonce` (one evaluation).
    pub fn output(&mut self, nonce: u64) -> [u8; 32] {
        let mut out = [0; 32];
        // Cannot fail: the parameters were checked by `new`, the salt is
        // 32 bytes, the output 32 and the memory sized for them.
        let _ = self.argon.hash_password_into_with_memory(
            &nonce.to_le_bytes(),
            &self.salt,
            &mut out,
            &mut self.memory,
        );
        out
    }

    /// True if `nonce` solves the proof (one evaluation).
    pub fn passes(&mut self, nonce: u64) -> bool {
        pow::leading_zero_bits(&self.output(nonce)) >= u32::from(self.bits)
    }
}

/// True if `nonce` is the slot proof of `slot`, `owner` and `epoch` at
/// `params`: one Argon2id evaluation (a node runs it off its async loop).
pub fn check_proof(
    params: ProofParams,
    slot: &[u8; 32],
    owner: &[u8; 32],
    epoch: u64,
    nonce: u64,
) -> bool {
    SlotProver::new(params, slot, owner, epoch).is_some_and(|mut p| p.passes(nonce))
}

/// Searches a slot proof from nonce `start` on (a random one, so that a
/// search cut short is not run again over the same nonces), until
/// `deadline`; `None` past it or for invalid `params`. Pure computation,
/// about `2^bits` evaluations: run it outside an async loop.
pub fn solve_proof(
    params: ProofParams,
    slot: &[u8; 32],
    owner: &[u8; 32],
    epoch: u64,
    start: u64,
    deadline: Option<Instant>,
) -> Option<u64> {
    let mut prover = SlotProver::new(params, slot, owner, epoch)?;
    let mut nonce = start;
    loop {
        if prover.passes(nonce) {
            return Some(nonce);
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return None;
        }
        nonce = nonce.wrapping_add(1);
    }
}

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
/// computed for the node: `solve_pow` over `put_signed_bytes`. `slot_proof`
/// is the slot proof of `proof_epoch(seq)` (`solve_proof`), which a node
/// asks for with `SlotProofRequired`.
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
    pub slot_proof: Option<u64>,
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
            slot_proof: p.slot_proof,
        }
    }
}

/// Index in `SLOT_BUCKETS` of the smallest bucket that holds `bytes`;
/// `SLOT_BUCKETS.len()` beyond the largest.
pub fn bucket_index(bytes: u64) -> usize {
    SLOT_BUCKETS
        .iter()
        .position(|b| u64::from(*b) >= bytes)
        .unwrap_or(SLOT_BUCKETS.len())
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
            slot_proof: None,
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

    /// The slot proof, pinned: salt = BLAKE3("barking/v1/slot-proof" ||
    /// slot || owner || epoch_le), then Argon2id v1.3 (16 MiB, t = 1,
    /// p = 1, 32 bytes) of the nonce's 8 little-endian bytes under it, and
    /// the network's 7 bits. The real parameters, a dozen evaluations.
    #[test]
    fn slot_proof_vector() {
        let owner: [u8; 32] = core::array::from_fn(|i| i as u8);
        let slot = slot_of(&owner);
        let epoch = proof_epoch(0x0102_0304_0506_0708);
        assert_eq!(epoch, 0x0102_0304_0506_0708 >> 21);
        let mut salt_input = SLOT_PROOF_CONTEXT.to_vec();
        salt_input.extend_from_slice(&slot);
        salt_input.extend_from_slice(&owner);
        salt_input.extend_from_slice(&epoch.to_le_bytes());
        let salt = proof_salt(&slot, &owner, epoch);
        assert_eq!(salt, *blake3::hash(&salt_input).as_bytes());
        assert_eq!(
            hex(&salt),
            "4f846b4ada31edb07302981c85b57f98aa71646830b1d93d849bd6bcd99dc02f"
        );
        let mut prover = SlotProver::new(ProofParams::SLOT, &slot, &owner, epoch).unwrap();
        assert_eq!(
            hex(&prover.output(42)),
            "d637f42681963fafd268adbcecf7ac63ddbe8c6966efa55aed9420b2172632c1"
        );
        // 98 is the first nonce from 0 with 7 leading zero bits.
        assert_eq!(
            hex(&prover.output(98)),
            "01d19b83b8622700ae4841b8605f9614bbecb322d6c7ac846fd9564e9c068a4a"
        );
        assert!(!check_proof(ProofParams::SLOT, &slot, &owner, epoch, 42));
        assert!(check_proof(ProofParams::SLOT, &slot, &owner, epoch, 98));
        assert_eq!(
            solve_proof(ProofParams::SLOT, &slot, &owner, epoch, 90, None),
            Some(98)
        );
    }

    /// A solved proof checks once, for its slot, owner and epoch only.
    #[test]
    fn slot_proof_solves_and_checks() {
        let params = ProofParams {
            mem_kib: 8,
            bits: 6,
        };
        let owner = [3; 32];
        let slot = slot_of(&owner);
        let nonce = solve_proof(params, &slot, &owner, 5, 1_000, None).unwrap();
        assert!(nonce >= 1_000);
        assert!(check_proof(params, &slot, &owner, 5, nonce));
        // Another epoch, owner or slot: a fresh draw at 6 bits each, so
        // these fixed inputs fail (deterministic).
        let others = [
            check_proof(params, &slot, &owner, 6, nonce),
            check_proof(params, &slot, &[4; 32], 5, nonce),
            check_proof(params, &slot_of(&[4; 32]), &owner, 5, nonce),
        ];
        assert_eq!(others, [false; 3]);
        // Invalid parameters: nothing solves, nothing checks.
        let tiny = ProofParams {
            mem_kib: 4,
            bits: 1,
        };
        assert_eq!(solve_proof(tiny, &slot, &owner, 5, 0, None), None);
        assert!(!check_proof(tiny, &slot, &owner, 5, nonce));
        let steep = ProofParams {
            mem_kib: 8,
            bits: MAX_PROOF_BITS + 1,
        };
        assert_eq!(solve_proof(steep, &slot, &owner, 5, 0, None), None);
    }

    /// A search past its deadline gives up instead of running on.
    #[test]
    fn slot_proof_search_stops_at_its_deadline() {
        let steep = ProofParams {
            mem_kib: 8,
            bits: MAX_PROOF_BITS,
        };
        let owner = [3; 32];
        let past = Instant::now();
        assert_eq!(
            solve_proof(steep, &slot_of(&owner), &owner, 5, 0, Some(past)),
            None
        );
    }

    #[test]
    fn epochs_and_buckets() {
        // About 24 days of Unix-time seqs per epoch.
        assert_eq!(1u64 << SLOT_EPOCH_SHIFT, 2_097_152);
        assert_eq!(proof_epoch((7 << 21) - 1), 6);
        assert_eq!(proof_epoch(7 << 21), 7);
        assert_eq!(bucket_index(0), 0);
        assert_eq!(bucket_index(16 << 10), 0);
        assert_eq!(bucket_index((16 << 10) + 1), 1);
        assert_eq!(bucket_index(1 << 20), 3);
        assert_eq!(bucket_index((1 << 20) + 1), 4);
        assert_eq!(ProofParams::default(), ProofParams::SLOT);
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }
}
