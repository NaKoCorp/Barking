//! Admission tokens of the client (anti-abuse spec §8.3, §8.4, §8.7).
//!
//! The reserve holds the unspent tokens per UTC day and the proof already
//! given to each queued packet: a packet carries the same proof to every
//! node it goes to, and two packets never share an admission key. It lives
//! in the core's transport state under `STATE_KEY`, apart from the network
//! state, so that the network state's format stays as it is.
//!
//! **Rhythm.** A batch for today while today holds fewer than `LOW_WATER`
//! tokens; a batch for tomorrow once tomorrow holds fewer than `LOW_WATER`,
//! not before a delay after midnight drawn at random each day (spec §8.7:
//! the refill is shifted by a random delay). The first sync of a day thus
//! asks for tomorrow's batch, today's having come the day before, and a
//! second batch for today follows when the day's sends wear it down. A
//! refusal from the gate stops requests until the next UTC day.
//!
//! The client asks for tokens and joins proofs whenever the bulletin lists
//! a gate and a key for the day, `"open": true` included: when the
//! bulletin closes, every client already holds its tokens. A node in open
//! mode ignores the proof.

use std::collections::BTreeMap;

use barking_core::admission::{BLINDED_BYTES, IssueAnswer, IssueRefusal};
use barking_proto::admission::{
    AdmissionProof, BATCH, DAY_SECS, DayKey, Pending, Section, Token, blind, day_of,
};
use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};

/// Tokens under which a day gets another batch (spec §8.3).
pub const LOW_WATER: usize = 32;
/// Key of the reserve in the core's transport state.
pub const STATE_KEY: &str = "admission";
/// Latest delay after midnight UTC before tomorrow's batch is asked for.
pub const AHEAD_JITTER_SECS: u64 = 6 * 3600;
/// Version byte in front of the stored reserve.
const FORMAT: u8 = 1;

/// What one token request cost (anti-abuse plan 10.3: the batch measured
/// on a phone). Counted only when the request went out and its relay
/// answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AdmissionCost {
    /// From the batch drawn to the answer checked, in milliseconds.
    pub wall_ms: u64,
    /// The local part of it: blinding, sealing, opening and unblinding.
    pub compute_ms: u64,
    /// The sealed request handed to the relay.
    pub up_bytes: u64,
    /// The sealed answer, or 0 when the gate was not reached.
    pub down_bytes: u64,
}

/// What the last token request of a sync came to, for the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionStatus {
    /// A batch for `day` came and verified.
    Issued { day: u32 },
    /// The gate refused; its reason was sealed to this device.
    Refused(IssueRefusal),
    /// The relaying node could not reach the gate, or does not know it.
    GateUnreachable,
    /// The gate's answer did not open or did not verify.
    BadAnswer,
    /// No node in use could relay the request during this sync.
    NoRelay,
}

/// Unspent tokens and the proofs given to queued packets.
#[derive(Default, Serialize, Deserialize)]
pub struct Reserve {
    tokens: BTreeMap<u32, Vec<Token>>,
    /// By the packet's proof-of-work content hash.
    proofs: BTreeMap<[u8; 32], AdmissionProof>,
    /// UTC day the gate last refused: no request before the next one.
    refused_on: Option<u32>,
    /// Day and delay after its midnight before tomorrow's batch is asked.
    ahead_after: Option<(u32, u64)>,
}

impl Reserve {
    /// The stored reserve; an empty one when nothing is stored or what is
    /// stored does not read (tokens are cheap to ask for again).
    pub fn decode(bytes: Option<&[u8]>) -> Reserve {
        match bytes {
            Some([FORMAT, rest @ ..]) => postcard::from_bytes(rest).unwrap_or_default(),
            _ => Reserve::default(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![FORMAT];
        out.extend(postcard::to_allocvec(self).expect("a reserve always encodes"));
        out
    }

    /// Unspent tokens for `day`.
    pub fn count(&self, day: u32) -> usize {
        self.tokens.get(&day).map_or(0, Vec::len)
    }

    /// Drops the tokens of days before `today`: no node takes them on a
    /// deposit any more.
    pub fn discard_past(&mut self, today: u32) {
        self.tokens
            .retain(|day, list| *day >= today && !list.is_empty());
    }

    /// Keeps only the proofs of packets still queued or awaiting a verdict.
    pub fn prune(&mut self, live: &std::collections::HashSet<[u8; 32]>) {
        self.proofs.retain(|hash, _| live.contains(hash));
    }

    /// The day to ask a batch for at `now`, if any: today below the low
    /// mark, else tomorrow below it once its random delay has passed.
    /// Nothing when the bulletin lists no gate, has no key for the day, or
    /// the gate refused today.
    pub fn due(&mut self, now: u64, section: &Section, rng: &mut impl CryptoRng) -> Option<u32> {
        let today = day_of(now);
        if section.gates.is_empty() || self.refused_on == Some(today) {
            return None;
        }
        if self.count(today) < LOW_WATER && section.key(today).is_some() {
            return Some(today);
        }
        let tomorrow = today + 1;
        if self.count(tomorrow) >= LOW_WATER || section.key(tomorrow).is_none() {
            return None;
        }
        let delay = match self.ahead_after {
            Some((day, delay)) if day == today => delay,
            _ => {
                let delay = rng.next_u64() % AHEAD_JITTER_SECS;
                self.ahead_after = Some((today, delay));
                delay
            }
        };
        (now >= u64::from(today) * DAY_SECS + delay).then_some(tomorrow)
    }

    /// The gate refused during the UTC day of `now`.
    pub fn refused_today(&self, now: u64) -> bool {
        self.refused_on == Some(day_of(now))
    }

    /// Notes a refusal from the gate at `now`.
    pub fn refused(&mut self, now: u64) {
        self.refused_on = Some(day_of(now));
    }

    pub fn add(&mut self, day: u32, tokens: Vec<Token>) {
        self.tokens.entry(day).or_default().extend(tokens);
    }

    /// The proof for the packet of `hash` at `now`: the one it already
    /// has, else one made with a token of today, or of tomorrow (a node
    /// takes a day off by one). Nothing when no token is left.
    pub fn proof(&mut self, hash: [u8; 32], now: u64) -> Option<AdmissionProof> {
        if let Some(p) = self.proofs.get(&hash) {
            return Some(p.clone());
        }
        let today = day_of(now);
        let token = [today, today + 1]
            .into_iter()
            .find_map(|day| self.tokens.get_mut(&day)?.pop())?;
        let proof = token.prove(&hash);
        self.proofs.insert(hash, proof.clone());
        Some(proof)
    }

    /// The proof of the packet of `hash` was refused: the next deposit
    /// takes a fresh token.
    pub fn forget(&mut self, hash: &[u8; 32]) {
        self.proofs.remove(hash);
    }
}

/// A batch being asked for: the pending tokens and their blinded messages.
pub struct Batch {
    pub day: u32,
    pending: Vec<Pending>,
    pub blinded: Vec<u8>,
}

impl Batch {
    /// `BATCH` fresh admission keys, blinded for `key`.
    pub fn new(key: &DayKey, rng: &mut impl CryptoRng) -> Option<Batch> {
        let mut pending = Vec::with_capacity(BATCH);
        let mut blinded = Vec::with_capacity(BATCH * BLINDED_BYTES);
        for _ in 0..BATCH {
            let (p, b) = blind(key, rng).ok()?;
            pending.push(p);
            blinded.extend_from_slice(&b);
        }
        Some(Batch {
            day: key.day,
            pending,
            blinded,
        })
    }

    /// The tokens from the gate's answer, each verified against `key`.
    /// A refusal is returned as such; an answer of the wrong length or with
    /// a signature that does not verify gives `BadAnswer`.
    pub fn finish(self, key: &DayKey, answer: IssueAnswer) -> Result<Vec<Token>, AdmissionStatus> {
        let signed = match answer {
            IssueAnswer::Signed(signed) => signed,
            IssueAnswer::Refused(r) => return Err(AdmissionStatus::Refused(r)),
        };
        if signed.len() != self.pending.len() * BLINDED_BYTES {
            return Err(AdmissionStatus::BadAnswer);
        }
        self.pending
            .into_iter()
            .zip(signed.as_chunks::<BLINDED_BYTES>().0)
            .map(|(p, sig)| p.finalize(key, sig).map_err(|_| AdmissionStatus::BadAnswer))
            .collect()
    }
}

#[cfg(test)]
mod tests;
