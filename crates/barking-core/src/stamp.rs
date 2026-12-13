//! Identity stamp (anti-abuse spec F3 §7.3): a memory-hard proof of work,
//! computed once per identity and carried by its card, which whoever
//! receives the card checks.
//!
//! A nonce is the stamp of the root key `R` when
//! `Argon2id(m = 8 MiB, t = 1, p = 1, password = nonce LE,
//! salt = BLAKE3(STAMP_CONTEXT || R))` has `STAMP_BITS` leading zero bits:
//! the construction of the nodes' slot proof (`barking_packet::proof`),
//! with its own salt and parameters. It checks alone, without a signature:
//! it is bound to the root key it was computed for. Solving it takes
//! `2^STAMP_BITS` evaluations on average (a median of about a minute on an
//! iPhone 13 Pro, anti-abuse plan lot 0.2), checking it one.
//!
//! The search is random and resumes without state: each slice starts from
//! a random nonce, so a search cut short is never run again over the same
//! nonces. The core counts the evaluations to show progress.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use barking_packet::proof::{self, ProofParams, Prover};

use crate::crypto::labels;
use crate::identity::RootPublic;

/// Leading zero bits of a stamp (anti-abuse plan, lot 0.2): a median of
/// 34 s on an iPhone 13 Pro, one search in twenty past about two and a half
/// minutes; about a minute expected on the slower A13 of the oldest
/// supported iPhone, which was not measured. The maintainer's choice.
pub const STAMP_BITS: u8 = 14;
/// Working memory of one evaluation, in KiB: 8 MiB, so that the
/// notification extension checks a stamp within its memory budget
/// (lot 0.3: a peak of 11.6 MB).
pub const STAMP_MEM_KIB: u32 = 8 * 1024;
/// The stamp on the network.
pub const STAMP: ProofParams = ProofParams {
    mem_kib: STAMP_MEM_KIB,
    bits: STAMP_BITS,
};
/// The stamp between test identities: 8 KiB, 2 bits.
pub const LIGHT: ProofParams = ProofParams {
    mem_kib: 8,
    bits: 2,
};

/// Whether this process uses `LIGHT`: in the core's own tests, and in a
/// debug build with the `light-stamp` feature (the other crates' tests).
static LIGHT_ON: AtomicBool = AtomicBool::new(cfg!(any(
    test,
    all(feature = "light-stamp", debug_assertions)
)));

/// The stamp's parameters in this process: `STAMP`, or `LIGHT` in tests.
pub fn params() -> ProofParams {
    if is_light() { LIGHT } else { STAMP }
}

/// True if this process uses `LIGHT` (tests only).
pub fn is_light() -> bool {
    LIGHT_ON.load(Ordering::Relaxed)
}

/// Switches this process to `LIGHT`, in debug builds only: for an app run
/// by UI tests, whose identities must all be in such a process.
#[cfg(debug_assertions)]
pub fn use_light_params() {
    LIGHT_ON.store(true, Ordering::Relaxed);
}

/// Salt of the stamp of `root`: `BLAKE3(STAMP_CONTEXT || root)`.
pub fn salt(root: &RootPublic) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(labels::IDENTITY_STAMP);
    h.update(&root.0);
    *h.finalize().as_bytes()
}

/// Checks remembered, by root key, nonce and parameters: a check costs a
/// few tens of milliseconds, and a flood of requests carries the same card.
const MEMO_MAX: usize = 256;
type MemoKey = ([u8; 32], u64, u32, u8);
static MEMO: Mutex<Option<HashMap<MemoKey, bool>>> = Mutex::new(None);

/// True if `nonce` is the stamp of `root` (one evaluation, remembered).
pub fn check(root: &RootPublic, nonce: u64) -> bool {
    let p = params();
    let key = (root.0, nonce, p.mem_kib, p.bits);
    if let Ok(memo) = MEMO.lock()
        && let Some(ok) = memo.as_ref().and_then(|m| m.get(&key))
    {
        return *ok;
    }
    let ok = proof::check(p, salt(root), nonce);
    if let Ok(mut memo) = MEMO.lock() {
        let m = memo.get_or_insert_with(HashMap::new);
        if m.len() >= MEMO_MAX {
            m.clear();
        }
        m.insert(key, ok);
    }
    ok
}

/// What a slice of the search did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Searched {
    /// The stamp, if this slice found it.
    pub found: Option<u64>,
    /// Evaluations run.
    pub evaluated: u64,
}

/// Searches the stamp of `root` from nonce `start` on (a random one), until
/// `deadline`. Pure computation, a few milliseconds per evaluation: run it
/// outside an async loop and outside any lock on the core.
pub fn search(root: &RootPublic, start: u64, deadline: Option<Instant>) -> Searched {
    let Some(mut prover) = Prover::new(params(), salt(root)) else {
        return Searched {
            found: None,
            evaluated: 0,
        };
    };
    let mut nonce = start;
    let mut evaluated = 0u64;
    loop {
        evaluated += 1;
        if prover.passes(nonce) {
            return Searched {
                found: Some(nonce),
                evaluated,
            };
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Searched {
                found: None,
                evaluated,
            };
        }
        nonce = nonce.wrapping_add(1);
    }
}

/// Evaluations a search takes on average at the current parameters.
pub fn expected_evaluations() -> u64 {
    1u64 << params().bits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stamp, pinned: salt = BLAKE3("barking/v0/identity-stamp" ||
    /// root), then Argon2id v1.3 (8 MiB, t = 1, p = 1, 32 bytes) of the
    /// nonce's 8 little-endian bytes, at the network's parameters.
    #[test]
    fn stamp_vector() {
        let root = RootPublic(core::array::from_fn(|i| i as u8));
        let mut input = b"barking/v0/identity-stamp".to_vec();
        input.extend_from_slice(&root.0);
        assert_eq!(salt(&root), *blake3::hash(&input).as_bytes());
        let mut prover = Prover::new(STAMP, salt(&root)).unwrap();
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(&prover.output(42)),
            "a91eba5736e908fc4ea4a21729c33280b40b0e00901a6330f62f6cc944e14f3c"
        );
    }

    /// A stamp found checks for its root only; a search past its deadline
    /// gives up; the test parameters are light.
    #[test]
    fn a_stamp_checks_for_its_root_only() {
        assert_eq!(params(), LIGHT);
        let root = RootPublic([7; 32]);
        let found = search(&root, 1_000, None);
        let nonce = found.found.unwrap();
        assert!(found.evaluated >= 1);
        assert!(check(&root, nonce));
        // Another root: a fresh draw at 2 bits; find one that fails.
        let other = (0u8..32)
            .map(|b| RootPublic([b; 32]))
            .find(|r| !proof::check(LIGHT, salt(r), nonce))
            .unwrap();
        assert!(!check(&other, nonce));
        let steep = search(&root, 0, Some(Instant::now()));
        assert!(steep.evaluated >= 1);
    }
}
