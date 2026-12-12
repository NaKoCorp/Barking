//! Memory-hard proof: a nonce whose `Argon2id(m = mem_kib, t = 1, p = 1,
//! password = nonce_le, salt)` has `bits` leading zero bits. One
//! evaluation checks it; `2^bits` evaluations on average solve it.
//!
//! Two proofs use it, each with its own salt and parameters: the slot proof
//! of the nodes (`barking_proto::slot`) and the identity stamp of a card
//! (`barking_core`). It lives here so that the core checks a stamp without
//! depending on the protocol crate.

use std::time::Instant;

use argon2::{Algorithm, Argon2, Block, Params, Version};

/// Most leading zero bits a proof may be asked: no solve beyond.
pub const MAX_PROOF_BITS: u8 = 16;

/// Cost of a proof: Argon2id over `mem_kib` KiB, one pass, one lane, and
/// `bits` leading zero bits of its 32-byte output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofParams {
    pub mem_kib: u32,
    pub bits: u8,
}

impl ProofParams {
    /// The slot proof on the network: 16 MiB, 7 bits.
    pub const SLOT: ProofParams = ProofParams {
        mem_kib: 16 * 1024,
        bits: 7,
    };
    /// The slot proof between test nodes and clients: 8 KiB, 2 bits.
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

/// Number of leading zero bits in `bytes`.
pub fn leading_zero_bits(bytes: &[u8]) -> u32 {
    let mut n = 0;
    for b in bytes {
        if *b == 0 {
            n += 8;
        } else {
            return n + b.leading_zeros();
        }
    }
    n
}

/// Evaluates the proof of one salt, nonce after nonce, in one working
/// memory.
pub struct Prover {
    argon: Argon2<'static>,
    memory: Vec<Block>,
    salt: [u8; 32],
    bits: u8,
}

impl Prover {
    /// `None` if `params` are not valid Argon2 parameters (below 8 KiB)
    /// or ask more than `MAX_PROOF_BITS`.
    pub fn new(params: ProofParams, salt: [u8; 32]) -> Option<Prover> {
        if params.bits > MAX_PROOF_BITS {
            return None;
        }
        let argon_params = Params::new(params.mem_kib, 1, 1, Some(32)).ok()?;
        let blocks = argon_params.block_count();
        Some(Prover {
            argon: Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params),
            memory: vec![Block::default(); blocks],
            salt,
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
        leading_zero_bits(&self.output(nonce)) >= u32::from(self.bits)
    }
}

/// True if `nonce` is the proof of `salt` at `params`: one evaluation.
pub fn check(params: ProofParams, salt: [u8; 32], nonce: u64) -> bool {
    Prover::new(params, salt).is_some_and(|mut p| p.passes(nonce))
}

/// Searches a proof from nonce `start` on (a random one, so that a search
/// cut short is not run again over the same nonces), until `deadline`;
/// `None` past it or for invalid `params`. Pure computation, about
/// `2^bits` evaluations: run it outside an async loop.
pub fn solve(
    params: ProofParams,
    salt: [u8; 32],
    start: u64,
    deadline: Option<Instant>,
) -> Option<u64> {
    let mut prover = Prover::new(params, salt)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leading_zero_bits_counts() {
        assert_eq!(leading_zero_bits(&[0xff]), 0);
        assert_eq!(leading_zero_bits(&[0x7f]), 1);
        assert_eq!(leading_zero_bits(&[0x00, 0x10]), 11);
        assert_eq!(leading_zero_bits(&[0, 0]), 16);
        assert_eq!(leading_zero_bits(&[]), 0);
    }

    #[test]
    fn a_solved_proof_checks_and_bad_params_never_do() {
        let params = ProofParams {
            mem_kib: 8,
            bits: 6,
        };
        let nonce = solve(params, [1; 32], 500, None).unwrap();
        assert!(nonce >= 500);
        assert!(check(params, [1; 32], nonce));
        let tiny = ProofParams {
            mem_kib: 4,
            bits: 1,
        };
        assert_eq!(solve(tiny, [1; 32], 0, None), None);
        assert!(!check(tiny, [1; 32], nonce));
        let steep = ProofParams {
            mem_kib: 8,
            bits: MAX_PROOF_BITS + 1,
        };
        assert!(Prover::new(steep, [1; 32]).is_none());
    }
}
