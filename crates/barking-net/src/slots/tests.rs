use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use barking_core::core::BACKUP_NODES;
use barking_proto::NodeRecord;
use barking_proto::slot::{ProofParams, SlotPart, check_proof, pow_mailbox, proof_epoch};

use super::*;
use crate::View;
use crate::test_support::{addr, id_of, record, record_at, subject};

const NOW: u64 = 1_800_000_000;
/// The seq of `write()`: an hour before `NOW`, as the core dates them.
const SEQ: u64 = NOW - 3_600;
/// A date at which the small seqs of the verdict tests are all recent.
const SMALL_NOW: u64 = 1_000;

/// Not concluded, by nodes that answered.
const UNREACHABLE: SlotLookup = SlotLookup::Unreachable { answered: true };

/// `verdict` at `SMALL_NOW`, some node having answered.
fn judge(answers: Vec<NodeAnswer>) -> SlotLookup {
    verdict(answers, true, SMALL_NOW)
}

/// The backup owner's signing key of these tests.
fn owner_key() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[4; 32])
}

fn owner() -> [u8; 32] {
    owner_key().verifying_key().to_bytes()
}

/// The slot of `owner()`.
fn slot() -> [u8; 32] {
    slot_of(&owner())
}

fn sign(bytes: &[u8]) -> [u8; 64] {
    use ed25519_dalek::Signer;
    owner_key().sign(bytes).to_bytes()
}

fn write(parts: &[&[u8]]) -> SlotWrite {
    let count = u16::try_from(parts.len()).unwrap();
    let slot = slot();
    SlotWrite {
        slot,
        owner: owner(),
        seq: SEQ,
        parts: parts
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let i = u16::try_from(i).unwrap();
                let sig = sign(&barking_proto::slot::put_signed_bytes(
                    &slot, SEQ, i, count, d,
                ));
                (i, count, d.to_vec(), sig)
            })
            .collect(),
        size_bucket: 16 * 1024,
        generation: 1,
    }
}

/// A part of `slot()` as a node serves it, signed by the owner.
fn part(seq: u64, part: u16, parts: u16, data: &[u8]) -> SlotPart {
    SlotPart {
        seq,
        part,
        parts,
        data: data.to_vec(),
        stored_at: NOW,
        sig: sign(&barking_proto::slot::put_signed_bytes(
            &slot(),
            seq,
            part,
            parts,
            data,
        )),
    }
}

/// The owner's deletion of `slot()` at `seq`.
fn deletion(seq: u64) -> SlotDelete {
    SlotDelete {
        slot: slot(),
        owner: owner(),
        seq,
        sig: sign(&barking_proto::slot::delete_signed_bytes(&slot(), seq)),
    }
}

/// The slot's place among the nodes is the first 16 bytes of the slot,
/// read as a mailbox, the same bytes its proof of work is bound to.
/// Pinned: another key would leave every backup on nodes no device asks.
#[test]
fn slot_mailbox_is_pinned() {
    let slot: [u8; 32] = core::array::from_fn(|i| u8::try_from(i).unwrap());
    let mailbox = slot_mailbox(&slot);
    assert_eq!(
        mailbox.0,
        core::array::from_fn(|i| u8::try_from(i).unwrap())
    );
    assert_eq!(mailbox, pow_mailbox(&slot));
}

/// A write goes to as many nodes as the core counts for a full write.
#[test]
fn backup_nodes_are_the_responsibles() {
    assert_eq!(BACKUP_NODES, crate::RESPONSIBLES);
}

/// The nodes read on restore extend the ranking of the nodes written to:
/// the first 5 are the responsibles, in the same order.
#[test]
fn restore_nodes_extend_the_responsibles() {
    let mut view = View::new(true);
    for n in 0..8 {
        view.insert(record(n, NOW), NOW);
    }
    // Three more in one /24: at most two of them count.
    for n in 8..11 {
        let host = u8::try_from(n).unwrap();
        view.insert(record_at(n, addr(9, 9, host), NOW), NOW);
    }
    let mailbox = slot_mailbox(&[0xA5; 32]);
    let responsibles = view.responsibles(&mailbox, NOW);
    let closest = view.closest(&mailbox, RESTORE_NODES, NOW);
    assert_eq!(closest.len(), RESTORE_NODES);
    assert_eq!(&closest[..crate::RESPONSIBLES], responsibles.as_slice());
    let same_block: HashSet<_> = (8..11).map(id_of).collect();
    assert!(closest.iter().filter(|id| same_block.contains(id)).count() <= 2);
    // An avoided node comes last.
    let first = closest[0];
    view.avoid(&first, NOW + 3600, NOW);
    let again = view.closest(&mailbox, RESTORE_NODES, NOW);
    assert_eq!(again.last(), Some(&first));
}

/// A node holds the write once it reads back every part of my seq, with
/// my bytes. A part refused as `StaleSeq` (the node already holds my seq)
/// leads to that check, which tells it from a node holding a newer seq.
#[test]
fn a_node_counts_only_once_it_reads_back_my_seq() {
    let w = write(&[b"one", b"two"]);
    assert!(put_answer_goes_on(&Ok(())));
    assert!(put_answer_goes_on(&Err(ErrorReason::StaleSeq)));
    assert!(!put_answer_goes_on(&Err(ErrorReason::NodeFull)));
    assert!(!put_answer_goes_on(&Err(ErrorReason::PowTooWeak)));
    let mine = [part(SEQ, 0, 2, b"one"), part(SEQ, 1, 2, b"two")];
    assert!(holds_write(&w, &mine));
    // A newer seq (another write landed there): not mine.
    let newer = [part(78, 0, 2, b"one"), part(78, 1, 2, b"two")];
    assert!(!holds_write(&w, &newer));
    // A part missing, other bytes, another chunking.
    assert!(!holds_write(&w, &mine[..1]));
    assert!(!holds_write(
        &w,
        &[part(SEQ, 0, 2, b"one"), part(SEQ, 1, 2, b"xxx")]
    ));
    assert!(!holds_write(
        &w,
        &[part(SEQ, 0, 3, b"one"), part(SEQ, 1, 3, b"two")]
    ));
}

/// A deletion counts on a node that took it, or that holds nothing
/// (rulings R20, R21); a node holding a newer write did not take it.
#[test]
fn delete_counts_where_nothing_is_left() {
    assert!(delete_taken(&Ok(())));
    assert!(delete_taken(&Err(ErrorReason::NotFound)));
    assert!(!delete_taken(&Err(ErrorReason::StaleSeq)));
    assert!(!delete_taken(&Err(ErrorReason::RateLimited)));
}

/// What one node served for my slot.
#[test]
fn a_node_answer_is_a_candidate_only_whole_and_of_one_seq() {
    let whole = [part(9, 0, 2, b"a"), part(9, 1, 2, b"b")];
    assert_eq!(
        node_answer(Ok(&whole)),
        NodeAnswer::Candidate(SlotCandidate {
            seq: 9,
            parts: vec![b"a".to_vec(), b"b".to_vec()],
        })
    );
    // Mixed seqs, a part short, a part count that changes: served, no candidate.
    let mixed = [part(9, 0, 2, b"a"), part(8, 1, 2, b"b")];
    assert_eq!(node_answer(Ok(&mixed)), NodeAnswer::Served(9));
    assert_eq!(node_answer(Ok(&whole[..1])), NodeAnswer::Served(9));
    let recount = [part(9, 0, 2, b"a"), part(9, 1, 3, b"b")];
    assert_eq!(node_answer(Ok(&recount)), NodeAnswer::Served(9));
    // Nothing held.
    assert_eq!(node_answer(Ok(&[])), NodeAnswer::NotFound);
    // Part 0 read, then the node failed: it served something.
    assert_eq!(node_answer(Err(&whole[..1])), NodeAnswer::Served(9));
    // Failed before any part.
    assert_eq!(node_answer(Err(&[])), NodeAnswer::Failed);
}

/// The restore's verdict (spec §8.5, rulings R20, R25, R56, M2): a whole
/// slot is found once the 5 closest all answered or 3 nodes served it; no
/// backup takes every one of the 5 closest answering, at least 3 of them
/// `NotFound`, and no node serving anything; anything else is unreachable,
/// and the caller writes nothing.
#[test]
fn restore_verdict_needs_the_five_closest_and_three_not_found() {
    let candidate = |seq| {
        NodeAnswer::Candidate(SlotCandidate {
            seq,
            parts: vec![vec![1]],
        })
    };
    use NodeAnswer::{Failed, NotFound, Served};
    // M2: one candidate while a close node failed: unreachable (this was
    // found before).
    assert_eq!(
        judge(vec![NotFound, NotFound, NotFound, candidate(1), Failed]),
        UNREACHABLE
    );
    let found = judge(vec![NotFound, NotFound, NotFound, candidate(1), NotFound]);
    assert!(
        matches!(&found, SlotLookup::Found(c) if c.len() == 1),
        "{found:?}"
    );
    assert_eq!(
        judge(vec![NotFound, NotFound, NotFound, NotFound, NotFound]),
        SlotLookup::NoBackup
    );
    let mut five = vec![NotFound, NotFound, NotFound, Served(1), NotFound];
    assert_eq!(judge(five.clone()), UNREACHABLE);
    five[3] = NotFound;
    five.extend(vec![Failed; 5]);
    assert_eq!(judge(five), SlotLookup::NoBackup);
    // R56: one of the 5 closest failed or timed out: it may hold the
    // backup, so never no backup.
    assert_eq!(
        judge(vec![NotFound, NotFound, NotFound, Failed]),
        UNREACHABLE
    );
    assert_eq!(
        judge(vec![NotFound, NotFound, NotFound, NotFound, Failed]),
        UNREACHABLE
    );
    // Fewer than 5 nodes read: the 5 closest did not all answer.
    assert_eq!(judge(vec![NotFound, NotFound, NotFound]), UNREACHABLE);
    assert_eq!(judge(Vec::new()), UNREACHABLE);
    // Ruling R32: the 5 closest unreachable, the 5 farther (which never
    // held the slot) all `NotFound`: not a verdict of no backup.
    let mut far = vec![Failed; 5];
    far.extend(vec![NotFound; 5]);
    assert_eq!(judge(far), UNREACHABLE);
    // 3 `NotFound` among the 5 closest, 2 failed: unreachable (R56; this
    // gave no backup before).
    let mut three = vec![Failed, NotFound, NotFound, Failed, NotFound];
    three.extend(vec![Failed; 5]);
    assert_eq!(judge(three), UNREACHABLE);
    // M2: 3 nodes read only, 2 of them serving it whole: unreachable (this
    // was found before).
    assert_eq!(
        judge(vec![candidate(1), Served(1), candidate(1)]),
        UNREACHABLE
    );
}

/// M2: one reachable node keeping an older signed seq, while the holders
/// of the newer one are cut off, is never restored: the next write would
/// overwrite the newer one everywhere.
#[test]
fn restore_verdict_never_rolls_back_to_an_older_seq_one_node_kept() {
    let candidate = |seq| {
        NodeAnswer::Candidate(SlotCandidate {
            seq,
            parts: vec![vec![1]],
        })
    };
    use NodeAnswer::{Failed, NotFound, Served};
    // The 4 holders of seq 20 are down; one node keeps seq 10.
    let mut rollback = vec![Failed, Failed, candidate(10), Failed, Failed];
    rollback.extend(vec![NotFound; 5]);
    assert_eq!(judge(rollback), UNREACHABLE);
    // A small or eclipsed view: the only node read keeps seq 10.
    assert_eq!(judge(vec![candidate(10)]), UNREACHABLE);
    // The holders of seq 20 cut mid-read (part 0 only): the older whole
    // seq is not found, even with every close node answering.
    let cut = vec![
        candidate(10),
        candidate(10),
        candidate(10),
        Served(20),
        NotFound,
    ];
    assert_eq!(judge(cut), UNREACHABLE);
    // 3 nodes agreeing on the highest seq: found, close failures or not,
    // and the lower seqs are left out.
    let mut agree = vec![Failed, candidate(20), Failed, candidate(20), candidate(10)];
    agree.extend(vec![Failed, candidate(20), NotFound]);
    assert_eq!(
        judge(agree),
        SlotLookup::Found(vec![
            SlotCandidate {
                seq: 20,
                parts: vec![vec![1]],
            };
            3
        ])
    );
    // 2 nodes agreeing, a close one failed: unreachable.
    assert_eq!(
        judge(vec![
            candidate(20),
            candidate(20),
            Failed,
            NotFound,
            NotFound
        ]),
        UNREACHABLE
    );
    // Every close node answered: the highest seq only.
    assert_eq!(
        judge(vec![
            candidate(10),
            candidate(20),
            NotFound,
            NotFound,
            NotFound
        ]),
        SlotLookup::Found(vec![SlotCandidate {
            seq: 20,
            parts: vec![vec![1]],
        }])
    );
}

/// F4: a seq older than the nodes' retention (and its margin) counts as
/// nothing held: a backup erased or replaced long ago, replayed on a node,
/// is never restored, and never blocks a verdict of no backup.
#[test]
fn restore_verdict_drops_seqs_older_than_the_retention() {
    let now = NOW;
    let oldest = now - SLOT_RETENTION_SECS - SEQ_MARGIN_SECS;
    let candidate = |seq| {
        NodeAnswer::Candidate(SlotCandidate {
            seq,
            parts: vec![vec![1]],
        })
    };
    use NodeAnswer::{Deleted, NotFound, Served};
    let ancient = oldest - 1;
    // Served whole by every close node: still nothing.
    assert_eq!(
        verdict(vec![candidate(ancient); 5], true, now),
        SlotLookup::NoBackup
    );
    // In part, or as a tombstone: nothing either.
    assert_eq!(
        verdict(
            vec![Served(ancient), NotFound, NotFound, NotFound, NotFound],
            true,
            now
        ),
        SlotLookup::NoBackup
    );
    assert_eq!(
        verdict(
            vec![Deleted(ancient), NotFound, NotFound, NotFound, NotFound],
            true,
            now
        ),
        SlotLookup::NoBackup
    );
    // Beside a recent backup, the ancient one is not a candidate.
    let mixed = vec![
        candidate(ancient),
        candidate(oldest),
        candidate(oldest),
        candidate(oldest),
        NotFound,
    ];
    assert_eq!(
        verdict(mixed, true, now),
        SlotLookup::Found(vec![
            SlotCandidate {
                seq: oldest,
                parts: vec![vec![1]],
            };
            3
        ])
    );
    // The retention and margin pinned: two days past the nodes' 90.
    assert_eq!(
        SLOT_RETENTION_SECS,
        barking_node::store::SLOT_RETENTION_SECS
    );
    const { assert!(SEQ_MARGIN_SECS >= 2 * 86_400 && SEQ_MARGIN_SECS >= 65_536) };
}

/// R57, R59, M3: a signed deletion at or above every seq served is an
/// erase: no backup, even with nodes holding the older backup, but only
/// with the 5 closest all answering, 3 of them holding nothing or the
/// tombstone. A newer write (turned on again after the erase) is found.
#[test]
fn restore_verdict_takes_a_signed_deletion_as_an_erase() {
    let candidate = |seq| {
        NodeAnswer::Candidate(SlotCandidate {
            seq,
            parts: vec![vec![1]],
        })
    };
    use NodeAnswer::{Deleted, Failed, NotFound, Served};
    // Erased on 3 of 5, 2 unreached still hold the old backup.
    assert_eq!(
        judge(vec![
            Deleted(9),
            candidate(5),
            Deleted(9),
            candidate(5),
            Deleted(9)
        ]),
        SlotLookup::NoBackup
    );
    // R59: a close node failed: it may hold a newer write the deletion
    // does not cover, so never no backup.
    assert_eq!(judge(vec![Failed, Deleted(9)]), UNREACHABLE);
    // M3: a small or eclipsed view, every node read answering: a stale or
    // replayed tombstone there is no erase (this was no backup before).
    assert_eq!(judge(vec![Deleted(9), Deleted(9)]), UNREACHABLE);
    assert_eq!(judge(vec![Deleted(9), Served(9), NotFound]), UNREACHABLE);
    assert_eq!(
        judge(vec![Deleted(9), Served(9), NotFound, NotFound, NotFound]),
        SlotLookup::NoBackup
    );
    // M3: every close node answered, but only 2 of them hold nothing or
    // the tombstone (3 still serve the older backup): unreachable.
    assert_eq!(
        judge(vec![
            Deleted(9),
            candidate(5),
            Deleted(9),
            candidate(5),
            candidate(5)
        ]),
        UNREACHABLE
    );
    // The tombstones on farther nodes, the 5 closest holding nothing (newer
    // nodes joined them): the erase stands.
    let mut moved = vec![NotFound; 5];
    moved.extend([Deleted(9), Deleted(9), candidate(5)]);
    assert_eq!(judge(moved), SlotLookup::NoBackup);
    // Written again after the erase: only the newer candidates count,
    // and only as M2 allows (a close node failed: 3 must agree).
    assert_eq!(
        judge(vec![Deleted(9), candidate(12), candidate(5), Failed]),
        UNREACHABLE
    );
    let after = judge(vec![
        Deleted(9),
        candidate(12),
        candidate(5),
        candidate(12),
        NotFound,
    ]);
    assert_eq!(
        after,
        SlotLookup::Found(vec![
            SlotCandidate {
                seq: 12,
                parts: vec![vec![1]],
            };
            2
        ])
    );
    // R59: an older signed deletion (stale or replayed) while the holders
    // of the newer write time out: unreachable, never no backup.
    assert_eq!(
        judge(vec![Deleted(9), Failed, Failed, Failed, Failed]),
        UNREACHABLE
    );
    // A newer seq served in part only: not an erase, not found either.
    assert_eq!(
        judge(vec![Deleted(9), Served(12), NotFound, NotFound, NotFound]),
        UNREACHABLE
    );
}

// --- Against an in-memory network of 11 nodes, each in a /24 of its own.

/// What one test node holds of the slot: the last whole seq, and the seq
/// being written.
/// A part's bytes and the owner's signature of it.
type Signed = (Vec<u8>, [u8; 64]);

#[derive(Clone, Debug, Default)]
struct Held {
    complete: Option<(u64, Vec<Signed>)>,
    pending: Option<(u64, Vec<Option<Signed>>)>,
    /// The tombstone of the last deletion: its seq and signature.
    deleted: Option<(u64, [u8; 64])>,
    /// The newest epoch whose slot proof the node checked.
    proven: Option<u64>,
}

impl Held {
    /// The whole seq `seq` with `parts`, signed by the owner.
    fn whole(seq: u64, parts: &[&[u8]]) -> Held {
        let count = u16::try_from(parts.len()).unwrap();
        Held {
            complete: Some((
                seq,
                parts
                    .iter()
                    .enumerate()
                    .map(|(i, d)| {
                        let p = part(seq, u16::try_from(i).unwrap(), count, d);
                        (p.data, p.sig)
                    })
                    .collect(),
            )),
            ..Held::default()
        }
    }
}

/// Test nodes that keep slots as a node does, as far as these calls go.
#[derive(Default)]
struct SlotNet {
    records: HashMap<NodeId, NodeRecord>,
    /// Unreachable nodes.
    down: HashSet<NodeId>,
    /// Nodes that refuse every connection (rate limit).
    refusing: HashSet<NodeId>,
    /// Nodes that answer a ping even when `down`.
    ping_only: HashSet<NodeId>,
    /// Nodes that refuse every write (`NodeFull`).
    full: HashSet<NodeId>,
    /// Nodes whose read fails after part 0.
    cut_after_first: HashSet<NodeId>,
    /// Nodes that serve altered bytes under the owner's signature.
    forged: HashSet<NodeId>,
    /// Nodes reached only after a while.
    slow: HashSet<NodeId>,
    /// Nodes that refuse every write as too large (`SlotTooLarge`).
    too_large: HashSet<NodeId>,
    /// The slot proof the nodes ask for, as a node does: on a creation and
    /// on the first write of a newer epoch. `None`: never.
    proof: Option<ProofParams>,
    /// `SlotProofRequired` answers, per node.
    asked: Mutex<HashMap<NodeId, usize>>,
    /// Every valid slot proof the nodes were sent.
    proofs: Mutex<HashSet<u64>>,
    held: Mutex<HashMap<NodeId, Held>>,
}

impl SlotNet {
    fn new() -> SlotNet {
        let mut net = SlotNet {
            proof: Some(ProofParams::LIGHT),
            ..SlotNet::default()
        };
        for n in 0..11 {
            net.records.insert(id_of(n), record(n, NOW));
        }
        net
    }

    fn up(&self, id: &NodeId) -> bool {
        self.records.contains_key(id) && !self.down.contains(id)
    }

    fn holds(&self, id: &NodeId) -> Option<u64> {
        let held = self.held.lock().unwrap();
        held.get(id)?.complete.as_ref().map(|(seq, _)| *seq)
    }
}

impl Dialer for SlotNet {
    async fn ping(&self, id: NodeId, _addrs: &[SocketAddr]) -> Result<NodeRecord, DialError> {
        match self.records.get(&id) {
            Some(r) if self.up(&id) || self.ping_only.contains(&id) => Ok(r.clone()),
            _ => Err(DialError::Unreachable),
        }
    }

    async fn find_node(
        &self,
        id: NodeId,
        _addrs: &[SocketAddr],
        _target: [u8; 32],
    ) -> Result<Vec<NodeRecord>, DialError> {
        if self.up(&id) {
            Ok(self.records.values().cloned().collect())
        } else {
            Err(DialError::Unreachable)
        }
    }
}

impl Connector for SlotNet {
    type Conn = NodeId;

    async fn connect(&self, id: NodeId, _addrs: &[SocketAddr]) -> Result<NodeId, DialError> {
        if self.slow.contains(&id) {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if self.refusing.contains(&id) {
            Err(DialError::Refused(ErrorReason::RateLimited))
        } else if self.up(&id) {
            Ok(id)
        } else {
            Err(DialError::Unreachable)
        }
    }

    async fn close(&self, _conn: NodeId) {}

    fn remote_addr(&self, _conn: &NodeId) -> Option<SocketAddr> {
        None
    }
}

impl Slotter for SlotNet {
    async fn put_slot(
        &self,
        conn: &mut NodeId,
        req: PutSlot,
    ) -> Result<Result<(), ErrorReason>, DialError> {
        if self.full.contains(conn) {
            return Ok(Err(ErrorReason::NodeFull));
        }
        if self.too_large.contains(conn) {
            return Ok(Err(ErrorReason::SlotTooLarge));
        }
        let mut all = self.held.lock().unwrap();
        let held = all.entry(*conn).or_default();
        let stored = held
            .complete
            .as_ref()
            .map(|(seq, _)| *seq)
            .max(held.deleted.map(|(seq, _)| seq));
        if stored.is_some_and(|seq| req.seq <= seq) {
            return Ok(Err(ErrorReason::StaleSeq));
        }
        let epoch = proof_epoch(req.seq);
        if let Some(params) = self.proof
            && held.proven.is_none_or(|e| e < epoch)
        {
            match req.slot_proof {
                Some(n) if check_proof(params, &req.slot, &req.owner, epoch, n) => {
                    held.proven = Some(epoch);
                    self.proofs.lock().unwrap().insert(n);
                }
                _ => {
                    *self.asked.lock().unwrap().entry(*conn).or_default() += 1;
                    return Ok(Err(ErrorReason::SlotProofRequired));
                }
            }
        }
        if held.pending.as_ref().is_none_or(|(seq, _)| *seq < req.seq) {
            held.pending = Some((req.seq, vec![None; usize::from(req.parts)]));
        }
        let Some((seq, parts)) = held.pending.as_mut() else {
            unreachable!("set above");
        };
        if *seq != req.seq {
            return Ok(Err(ErrorReason::StaleSeq));
        }
        parts[usize::from(req.part)] = Some((req.data, req.sig));
        if parts.iter().all(Option::is_some) {
            let whole = parts.iter().flatten().cloned().collect();
            held.complete = Some((*seq, whole));
            held.pending = None;
            held.deleted = None;
        }
        Ok(Ok(()))
    }

    async fn get_slot(
        &self,
        conn: &mut NodeId,
        _slot: [u8; 32],
        part: u16,
    ) -> Result<SlotRead, DialError> {
        if part > 0 && self.cut_after_first.contains(conn) {
            return Err(DialError::Unreachable);
        }
        let all = self.held.lock().unwrap();
        let Some(held) = all.get(conn) else {
            return Ok(SlotRead::NotFound);
        };
        if let Some((seq, sig)) = held.deleted {
            return Ok(SlotRead::Deleted { seq, sig });
        }
        let Some((seq, parts)) = held.complete.clone() else {
            return Ok(SlotRead::NotFound);
        };
        let forged = self.forged.contains(conn);
        Ok(parts
            .get(usize::from(part))
            .map_or(SlotRead::NotFound, |(data, sig)| {
                let mut data = data.clone();
                if forged {
                    data[0] ^= 1;
                }
                SlotRead::Part(SlotPart {
                    seq,
                    part,
                    parts: u16::try_from(parts.len()).unwrap(),
                    data,
                    stored_at: NOW,
                    sig: *sig,
                })
            }))
    }

    async fn delete_slot(
        &self,
        conn: &mut NodeId,
        del: &SlotDelete,
    ) -> Result<Result<(), ErrorReason>, DialError> {
        let mut all = self.held.lock().unwrap();
        let Some(held) = all.get_mut(conn).filter(|h| h.complete.is_some()) else {
            return Ok(Err(ErrorReason::NotFound));
        };
        if held
            .complete
            .as_ref()
            .is_some_and(|(seq, _)| del.seq <= *seq)
        {
            return Ok(Err(ErrorReason::StaleSeq));
        }
        *held = Held {
            deleted: Some((del.seq, del.sig)),
            ..Held::default()
        };
        Ok(Ok(()))
    }
}

fn opts() -> SlotOptions {
    SlotOptions {
        deadline: Duration::from_secs(30),
        allow_private: true,
        builtin: Vec::new(),
        now: Some(NOW),
        proof: ProofParams::LIGHT,
    }
}

/// A core whose saved view holds the 11 test nodes, confirmed.
fn core_with_view(net: &SlotNet) -> (tempfile::TempDir, Core) {
    let (dir, mut core) = subject(NOW);
    let mut state = NetState::new(true);
    for (id, r) in &net.records {
        state.view.insert(r.clone(), NOW);
        state.view.confirm(id, NOW);
    }
    state.save(&mut core).unwrap();
    (dir, core)
}

fn responsibles_of(core: &mut Core, slot: &[u8; 32]) -> Vec<NodeId> {
    let state = NetState::load(core, NOW, true).unwrap();
    state.view.responsibles(&slot_mailbox(slot), NOW)
}

/// The write goes to the slot's 5 responsibles, each of which then holds
/// my seq; the restore reads them back as 5 candidates.
#[tokio::test]
async fn write_reaches_the_responsibles_and_reads_back() {
    let net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one", b"two"]);
    let responsibles = responsibles_of(&mut core, &w.slot);
    let held = write_slot(&mut core, &net, &w, opts()).await;
    let expected: Vec<String> = responsibles.iter().map(short_id).collect();
    assert_eq!(held, expected);
    for id in &responsibles {
        assert_eq!(net.holds(id), Some(SEQ));
    }
    assert_eq!(
        net.held
            .lock()
            .unwrap()
            .values()
            .filter(|h| h.complete.is_some())
            .count(),
        5
    );
    let found = read_slot(&mut core, &net, owner(), opts()).await;
    let SlotLookup::Found(candidates) = found else {
        panic!("{found:?}");
    };
    assert_eq!(candidates.len(), 5);
    assert!(
        candidates
            .iter()
            .all(|c| c.seq == SEQ && c.parts == [b"one".to_vec(), b"two".to_vec()])
    );
}

/// E1: the nodes ask for the slot proof; the write solves it once and
/// every node of the write gets the same one: retried to the nodes that
/// asked, sent with the first part to a node reached later. It is kept for
/// the next writes of the epoch.
#[tokio::test]
async fn write_solves_the_slot_proof_once_for_every_node() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one", b"two"]);
    let r = responsibles_of(&mut core, &w.slot);
    net.slow.insert(r[4]);
    let held = write_slot(&mut core, &net, &w, opts()).await;
    assert_eq!(held.len(), 5);
    for id in &r {
        assert_eq!(net.holds(id), Some(SEQ));
    }
    // One solve: one proof, sent to all; the slow node never asked.
    assert_eq!(net.proofs.lock().unwrap().len(), 1);
    let asked = net.asked.lock().unwrap().clone();
    assert_eq!(asked.get(&r[4]), None);
    assert!(
        r[..4].iter().all(|id| asked.get(id) == Some(&1)),
        "{asked:?}"
    );
    // Kept: another write of the epoch, to nodes that never saw the
    // slot, sends it with its first part and solves nothing.
    let fresh = SlotNet::new();
    assert_eq!(write_slot(&mut core, &fresh, &w, opts()).await.len(), 5);
    assert!(fresh.asked.lock().unwrap().is_empty());
    assert_eq!(*fresh.proofs.lock().unwrap(), *net.proofs.lock().unwrap());
    // The epoch proved on every node: the next write asks nothing.
    let mut next = write(&[b"three"]);
    next.seq = SEQ + 1;
    next.parts[0].3 = sign(&barking_proto::slot::put_signed_bytes(
        &next.slot, next.seq, 0, 1, b"three",
    ));
    net.asked.lock().unwrap().clear();
    assert_eq!(write_slot(&mut core, &net, &next, opts()).await.len(), 5);
    assert!(net.asked.lock().unwrap().is_empty());
}

/// E1: a slot proof that cannot be solved within the write's deadline
/// gives up there: the nodes waiting for it do not count, and the call
/// returns on time.
#[tokio::test]
async fn slot_proof_solve_stops_at_the_deadline() {
    // 16 MiB and 16 bits: about 65,000 evaluations of ~5 ms, never solved
    // within the deadline.
    let steep = ProofParams {
        mem_kib: 16 * 1024,
        bits: barking_proto::slot::MAX_PROOF_BITS,
    };
    let mut net = SlotNet::new();
    net.proof = Some(steep);
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one"]);
    let deadline = Duration::from_millis(800);
    let started = std::time::Instant::now();
    let held = write_slot(
        &mut core,
        &net,
        &w,
        SlotOptions {
            deadline,
            proof: steep,
            ..opts()
        },
    )
    .await;
    assert!(held.is_empty());
    assert!(
        started.elapsed() < deadline + Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

/// A node that refuses a write as too large for the slot yet
/// (`SlotTooLarge`, measure 3) does not count; the others do.
#[tokio::test]
async fn a_node_refusing_the_size_does_not_count() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one"]);
    let r = responsibles_of(&mut core, &w.slot);
    net.too_large.insert(r[0]);
    let held = write_slot(&mut core, &net, &w, opts()).await;
    assert_eq!(held.len(), 4);
    assert!(!held.contains(&short_id(&r[0])));
    assert!(!put_answer_goes_on(&Err(ErrorReason::SlotTooLarge)));
    assert!(!put_answer_goes_on(&Err(ErrorReason::SlotProofRequired)));
}

/// A node that cannot be reached, refuses the write, or holds a newer
/// seq (its `StaleSeq` then reads back as not mine) does not count.
#[tokio::test]
async fn write_counts_only_the_nodes_holding_my_seq() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one"]);
    let r = responsibles_of(&mut core, &w.slot);
    net.down.insert(r[0]);
    net.full.insert(r[1]);
    net.held
        .lock()
        .unwrap()
        .insert(r[2], Held::whole(SEQ + 3, &[b"newer"]));
    let held = write_slot(&mut core, &net, &w, opts()).await;
    assert_eq!(held, vec![short_id(&r[3]), short_id(&r[4])]);
    // A second try of the same write: the nodes that hold it answer
    // `StaleSeq` and still count.
    net.down.clear();
    net.full.clear();
    let again = write_slot(&mut core, &net, &w, opts()).await;
    assert_eq!(
        again,
        vec![
            short_id(&r[0]),
            short_id(&r[1]),
            short_id(&r[3]),
            short_id(&r[4])
        ]
    );
}

/// No node holds the slot: 10 `NotFound`, no backup. Every node down:
/// unreachable. A node that serves part 0 then fails blocks `NoBackup`.
#[tokio::test]
async fn restore_tells_no_backup_from_unreachable() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let slot = slot();
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::NoBackup
    );
    let r = responsibles_of(&mut core, &slot);
    // One node holds the slot, but fails after part 0.
    net.held
        .lock()
        .unwrap()
        .insert(r[0], Held::whole(SEQ, &[b"one", b"two"]));
    net.cut_after_first.insert(r[0]);
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        UNREACHABLE
    );
    net.down = net.records.keys().copied().collect();
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Unreachable { answered: false }
    );
}

/// Any answer says that the network works: a refusal, or that of a node of
/// the bootstrap, even when no node of the slot can then be reached.
#[tokio::test]
async fn an_unreachable_restore_says_whether_a_node_answered() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    net.down = net.records.keys().copied().collect();
    net.refusing.insert(id_of(3));
    let read = read_slot(&mut core, &net, owner(), opts()).await;
    assert_eq!(read, UNREACHABLE);

    // A recovered device: an empty view, and one built-in node, that
    // answers the bootstrap's ping then no more.
    let (_dir, mut core) = subject(NOW);
    net.refusing.clear();
    let builtin = || SlotOptions {
        builtin: vec![BootstrapEntry {
            id: id_of(0),
            addr: SocketAddr::V4(addr(1, 1, 1)),
        }],
        ..opts()
    };
    let read = read_slot(&mut core, &net, owner(), builtin()).await;
    assert_eq!(read, SlotLookup::Unreachable { answered: false });
    net.ping_only.insert(id_of(0));
    let read = read_slot(&mut core, &net, owner(), builtin()).await;
    assert_eq!(read, UNREACHABLE);
}

/// R56: a holder among the 5 closest timing out, the others answering
/// `NotFound`: unreachable, never no backup.
#[tokio::test]
async fn restore_with_one_close_node_down_is_unreachable() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let r = responsibles_of(&mut core, &slot());
    net.held
        .lock()
        .unwrap()
        .insert(r[4], Held::whole(SEQ, &[b"one"]));
    net.down.insert(r[4]);
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        UNREACHABLE
    );
}

/// Minor 6: a node serving bytes the owner did not sign is dropped, as if
/// it had failed: its candidate never reaches the core.
#[tokio::test]
async fn restore_drops_a_forged_candidate() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one"]);
    let r = responsibles_of(&mut core, &w.slot);
    assert_eq!(write_slot(&mut core, &net, &w, opts()).await.len(), 5);
    net.forged.insert(r[0]);
    let SlotLookup::Found(candidates) = read_slot(&mut core, &net, owner(), opts()).await else {
        panic!("the 4 honest holders are found");
    };
    assert_eq!(candidates.len(), 4);
    assert!(candidates.iter().all(|c| c.parts == [b"one".to_vec()]));
    // Alone, with the others answering nothing: unreachable, not found.
    net.held.lock().unwrap().retain(|id, _| *id == r[0]);
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        UNREACHABLE
    );
}

/// R57: an erase that reached 3 of the 5 holders: the 2 others still serve
/// the old backup, but the signed deletion above it says it was erased. A
/// deletion signed by someone else counts as a failed node.
#[tokio::test]
async fn restore_after_a_partial_erase_finds_no_backup() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one"]);
    let r = responsibles_of(&mut core, &w.slot);
    assert_eq!(write_slot(&mut core, &net, &w, opts()).await.len(), 5);
    net.down.extend([r[3], r[4]]);
    let taken = delete_slot(&mut core, &net, &deletion(SEQ + 23), opts())
        .await
        .taken;
    assert_eq!(taken.len(), 3);
    net.down.clear();
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::NoBackup
    );
    // Forged deletions on the 3: they count as failed, and the 2 holders
    // alone are too few to trust (M2; this was found before).
    for id in &r[..3] {
        net.held.lock().unwrap().get_mut(id).unwrap().deleted = Some((SEQ + 23, [0; 64]));
    }
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        UNREACHABLE
    );
}

/// Ruling R32: the backup is on its 5 holders, which cannot be reached;
/// the 5 farther nodes of the restore answer `NotFound`, having never held
/// it. The restore must not conclude there is no backup.
#[tokio::test]
async fn restore_with_the_holders_down_is_unreachable() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one"]);
    let holders = responsibles_of(&mut core, &w.slot);
    assert_eq!(write_slot(&mut core, &net, &w, opts()).await.len(), 5);
    net.down.extend(holders.iter().copied());
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        UNREACHABLE
    );
    // Back up: found.
    net.down.clear();
    assert!(matches!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Found(_)
    ));
}

/// R59: erased at seq `SEQ + 23`, then written again at `SEQ + 43` on new
/// holders;
/// a node still keeps the old tombstone. With the new holders timing out,
/// the restore is unreachable: the old deletion never hides the newer
/// backup.
#[tokio::test]
async fn restore_with_an_old_deletion_and_the_new_holders_down_is_unreachable() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let r = responsibles_of(&mut core, &slot());
    {
        let mut all = net.held.lock().unwrap();
        all.insert(
            r[0],
            Held {
                deleted: Some((SEQ + 23, deletion(SEQ + 23).sig)),
                ..Held::default()
            },
        );
        for id in &r[1..] {
            all.insert(*id, Held::whole(SEQ + 43, &[b"newer"]));
        }
    }
    net.down.extend(r[1..].iter().copied());
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        UNREACHABLE
    );
    // The new holders back: the newer write is found above the deletion.
    net.down.clear();
    assert!(matches!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Found(c) if c.iter().all(|c| c.seq == SEQ + 43)
    ));
}

/// A deletion counts on the nodes that took it and on those that hold
/// nothing; a node holding a newer write refuses it.
#[tokio::test]
async fn delete_counts_the_nodes_left_without_it() {
    let net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let w = write(&[b"one"]);
    let r = responsibles_of(&mut core, &w.slot);
    write_slot(&mut core, &net, &w, opts()).await;
    // A newer write on one node, nothing on another.
    {
        let mut all = net.held.lock().unwrap();
        all.insert(r[0], Held::whole(SEQ + 123, &[b"newer"]));
        all.remove(&r[1]);
    }
    let taken = delete_slot(&mut core, &net, &deletion(SEQ + 23), opts())
        .await
        .taken;
    assert_eq!(taken, r[1..].iter().map(short_id).collect::<Vec<_>>());
    assert_eq!(net.holds(&r[0]), Some(SEQ + 123));
    assert_eq!(net.holds(&r[2]), None);
}

/// A recovered device starts from a view without records: the nodes
/// added by hand are pinged, the slot's key looked up, and the view
/// saved; the restore then reads the nodes the write went to.
#[tokio::test]
async fn restore_from_a_cold_view_finds_the_written_nodes() {
    let net = SlotNet::new();
    let (_dir, mut writer) = core_with_view(&net);
    let w = write(&[b"one"]);
    assert_eq!(write_slot(&mut writer, &net, &w, opts()).await.len(), 5);
    let (_dir2, mut cold) = subject(NOW);
    let mut state = NetState::new(true);
    for n in 0..3 {
        state.view.add_manual(
            id_of(n),
            std::net::SocketAddr::V4(addr(0, u8::try_from(n).unwrap(), 1)),
            NOW,
        );
    }
    state.save(&mut cold).unwrap();
    let found = read_slot(&mut cold, &net, owner(), opts()).await;
    assert!(
        matches!(&found, SlotLookup::Found(c) if c.len() == 5),
        "{found:?}"
    );
    let saved = NetState::load(&mut cold, NOW, true).unwrap();
    assert!(saved.view.len() >= RESTORE_NODES);
}

/// M3: the backup erased at `SEQ + 23`, then written again at `SEQ + 43`;
/// a restored device whose view holds only 2 nodes, each replaying the old
/// signed tombstone, reads no erase: unreachable, so the next enable never
/// overwrites the newer backup. Its full view finds it.
#[tokio::test]
async fn restore_with_a_replayed_tombstone_on_a_small_view_is_unreachable() {
    let net = SlotNet::new();
    let (_dir, mut full) = core_with_view(&net);
    let r = responsibles_of(&mut full, &slot());
    let far: Vec<NodeId> = net
        .records
        .keys()
        .filter(|id| !r.contains(id))
        .copied()
        .take(2)
        .collect();
    {
        let mut all = net.held.lock().unwrap();
        for id in &r {
            all.insert(*id, Held::whole(SEQ + 43, &[b"newer"]));
        }
        for id in &far {
            all.insert(
                *id,
                Held {
                    deleted: Some((SEQ + 23, deletion(SEQ + 23).sig)),
                    ..Held::default()
                },
            );
        }
    }
    // A view of the 2 replaying nodes only, no lookup reaching the others.
    let mut small_net = SlotNet::new();
    small_net.records.retain(|id, _| far.contains(id));
    *small_net.held.lock().unwrap() = net.held.lock().unwrap().clone();
    let (_dir2, mut small) = core_with_view(&small_net);
    assert_eq!(
        read_slot(&mut small, &small_net, owner(), opts()).await,
        UNREACHABLE
    );
    assert!(matches!(
        read_slot(&mut full, &net, owner(), opts()).await,
        SlotLookup::Found(c) if c.iter().all(|c| c.seq == SEQ + 43)
    ));
}

/// A core holding the root, its saved view the 11 test nodes, the backup
/// turned on, and its first write (due at once).
fn admin_with_backup(net: &SlotNet) -> (tempfile::TempDir, Core, SlotWrite) {
    let (dir, mut core) = core_with_view(net);
    core.enable_backup(NOW, &mut rand::rng()).unwrap();
    let w = core.backup_due(NOW).unwrap().expect("due once turned on");
    (dir, core, w)
}

fn opts_at(now: u64) -> SlotOptions {
    SlotOptions {
        now: Some(now),
        ..opts()
    }
}

/// The cover read (the `GetSlot` residual): after a write, the admin reads
/// its slot back as a restore would, once, between an hour and a day
/// later, then at most daily; it checks the nodes serve that write. A read
/// that finds no node, or no copy, consumes its day too.
#[tokio::test]
async fn cover_read_follows_a_write_at_most_daily() {
    let mut net = SlotNet::new();
    let (_dir, mut core, w) = admin_with_backup(&net);
    assert_eq!(write_slot(&mut core, &net, &w, opts()).await.len(), 5);
    // Never on the heels of the write.
    for t in [NOW, NOW + COVER_AFTER_WRITE_SECS - 1] {
        assert_eq!(cover_read(&mut core, &net, opts_at(t)).await, None);
    }
    let first = NOW + COVER_EVERY_SECS;
    assert_eq!(
        cover_read(&mut core, &net, opts_at(first)).await,
        Some(CoverCheck::Verified(5))
    );
    // At most once a day.
    assert_eq!(cover_read(&mut core, &net, opts_at(first)).await, None);
    assert_eq!(
        cover_read(&mut core, &net, opts_at(first + COVER_EVERY_SECS - 1)).await,
        None
    );
    let second = first + COVER_EVERY_SECS + COVER_JITTER_SECS;
    // The nodes lost it: a mismatch (logged).
    net.held.lock().unwrap().clear();
    assert_eq!(
        cover_read(&mut core, &net, opts_at(second)).await,
        Some(CoverCheck::Mismatch)
    );
    // Every node down: unreachable, and the day is consumed all the same.
    let third = second + COVER_EVERY_SECS + COVER_JITTER_SECS;
    net.down = net.records.keys().copied().collect();
    assert_eq!(
        cover_read(&mut core, &net, opts_at(third)).await,
        Some(CoverCheck::Unreachable)
    );
    assert_eq!(cover_read(&mut core, &net, opts_at(third)).await, None);
}

/// Writes more frequent than the cover read's delay never keep pushing it
/// back: a later write puts it off by `COVER_AFTER_WRITE_SECS` at most,
/// and the read then checks the later seq.
#[tokio::test]
async fn frequent_writes_never_starve_the_cover_read() {
    let net = SlotNet::new();
    let (_dir, mut core, w) = admin_with_backup(&net);
    write_slot(&mut core, &net, &w, opts()).await;
    let planned = load_cover(&core).unwrap();
    assert_eq!(planned.seq, w.seq);
    assert!(planned.next >= NOW + COVER_AFTER_WRITE_SECS && planned.next < NOW + COVER_EVERY_SECS);
    // Each write just before the read is due.
    let mut due = planned.next;
    let mut seq = w.seq;
    for _ in 0..5 {
        let at = due - 1;
        seq += 10;
        cover_after_write(&mut core, seq, at);
        let next = load_cover(&core).unwrap();
        assert_eq!(next.seq, seq);
        assert!(next.next <= at + COVER_AFTER_WRITE_SECS, "{next:?}");
        due = next.next;
    }
    assert!(due <= planned.next + 5 * COVER_AFTER_WRITE_SECS);
}

/// A cover read finding a seq newer than my last write (another holder of
/// the root wrote since, or a node serves something else) is a mismatch;
/// one that finds part of the nodes holding it is verified for those.
#[test]
fn cover_check_compares_with_my_last_write() {
    let candidate = |seq| {
        NodeAnswer::Candidate(SlotCandidate {
            seq,
            parts: vec![vec![1]],
        })
    };
    use NodeAnswer::{Deleted, Failed, NotFound, Served};
    assert_eq!(
        cover_check(&[candidate(9), Failed, NotFound, candidate(9)], 9),
        CoverCheck::Verified(2)
    );
    assert_eq!(
        cover_check(&[candidate(9), candidate(5), NotFound], 9),
        CoverCheck::Verified(1)
    );
    for newer in [candidate(12), Served(12), Deleted(12)] {
        assert_eq!(cover_check(&[candidate(9), newer], 9), CoverCheck::Mismatch);
    }
    assert_eq!(
        cover_check(&[candidate(5), NotFound], 9),
        CoverCheck::Mismatch
    );
    assert_eq!(cover_check(&[Failed, Failed], 9), CoverCheck::Unreachable);
    assert_eq!(cover_check(&[], 9), CoverCheck::Unreachable);
    assert_eq!(cover_check(&[candidate(9)], 0), CoverCheck::Unchecked);
}

/// No cover read with the backup off, on a device without the root, or
/// once erased; a backup on but not written since this check exists gets
/// its first one within a day, with nothing to compare.
#[tokio::test]
async fn cover_read_only_for_a_backup_on() {
    let net = SlotNet::new();
    // Off.
    let (_dir, mut off) = core_with_view(&net);
    for t in [NOW, NOW + 2 * COVER_EVERY_SECS] {
        assert_eq!(cover_read(&mut off, &net, opts_at(t)).await, None);
    }
    // On, never written here: scheduled, then read, unchecked.
    let (_dir2, mut on, _) = admin_with_backup(&net);
    assert_eq!(cover_read(&mut on, &net, opts_at(NOW)).await, None);
    assert_eq!(
        cover_read(&mut on, &net, opts_at(NOW + COVER_EVERY_SECS)).await,
        Some(CoverCheck::Unchecked)
    );
    // Erased: the state goes with it, and the backup is off.
    let (_dir3, mut erased, w) = admin_with_backup(&net);
    write_slot(&mut erased, &net, &w, opts()).await;
    let del = erased.erase_backup(NOW, &mut rand::rng()).unwrap();
    delete_slot(&mut erased, &net, &del, opts()).await;
    assert!(load_cover(&erased).is_none());
    assert_eq!(
        cover_read(&mut erased, &net, opts_at(NOW + 2 * COVER_EVERY_SECS)).await,
        None
    );
}

/// M2 against the network: the 4 holders of the newest seq are down, one
/// close node keeps an older one, validly signed: unreachable, never that
/// older seq. With the holders back, the newest one is found alone.
#[tokio::test]
async fn restore_with_one_older_node_reachable_is_unreachable() {
    let mut net = SlotNet::new();
    let (_dir, mut core) = core_with_view(&net);
    let r = responsibles_of(&mut core, &slot());
    {
        let mut all = net.held.lock().unwrap();
        for id in &r[..4] {
            all.insert(*id, Held::whole(SEQ + 43, &[b"newer"]));
        }
        all.insert(r[4], Held::whole(SEQ, &[b"older"]));
    }
    net.down.extend(r[..4].iter().copied());
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        UNREACHABLE
    );
    net.down.clear();
    let found = read_slot(&mut core, &net, owner(), opts()).await;
    assert!(
        matches!(&found, SlotLookup::Found(c) if c.len() == 4
            && c.iter().all(|c| c.seq == SEQ + 43)),
        "{found:?}"
    );
}

/// An admin whose backup is on its 5 nodes, erased on none yet, with the
/// deletion.
async fn erased_on_none(net: &SlotNet) -> (tempfile::TempDir, Core, SlotDelete) {
    let (dir, mut core, w) = admin_with_backup(net);
    let held = write_slot(&mut core, net, &w, opts()).await;
    assert_eq!(held.len(), 5);
    let rng = &mut rand::rng();
    core.record_backup_written(w.seq, w.generation, held, w.size_bucket, NOW, rng)
        .unwrap();
    let del = core.erase_backup(NOW, rng).unwrap();
    (dir, core, del)
}

/// The nodes that took the write are asked for the deletion even when others
/// came closer to the slot since; a retry asks those left only.
#[tokio::test]
async fn an_erase_asks_the_nodes_left_wherever_they_rank() {
    let net = SlotNet::new();
    let (_dir, mut core, w) = admin_with_backup(&net);
    let state = NetState::load(&mut core, NOW, true).unwrap();
    let ranked = state.view.closest(&slot_mailbox(&w.slot), 11, NOW);
    let far: Vec<String> = ranked[6..].iter().map(short_id).collect();
    let rng = &mut rand::rng();
    core.record_backup_written(w.seq, w.generation, far.clone(), w.size_bucket, NOW, rng)
        .unwrap();
    let del = core.erase_backup(NOW, rng).unwrap();
    let set = |names: &[String]| names.iter().cloned().collect::<HashSet<_>>();
    let retried = retry_erase(&mut core, &net, opts()).await.unwrap();
    assert_eq!(set(&retried.asked), set(&far));
    assert_eq!(core.backup_status().unwrap().erase, None);
    // By hand, before any answer: the closest ones too.
    core.enable_backup(NOW, rng).unwrap();
    core.record_backup_written(del.seq + 1, 0, far.clone(), w.size_bucket, NOW, rng)
        .unwrap();
    let del = core.erase_backup(NOW, rng).unwrap();
    let asked = delete_slot(&mut core, &net, &del, opts()).await.asked;
    let near: Vec<String> = ranked[..5].iter().map(short_id).collect();
    assert_eq!(set(&asked), &set(&far) | &set(&near));
}

/// A device that has just taken the root may not know the nodes left: it
/// looks for them, and the back-off holds between two tries.
#[tokio::test]
async fn a_retry_looks_for_the_nodes_it_does_not_know() {
    let mut net = SlotNet::new();
    let (_dir, mut core, del) = erased_on_none(&net).await;
    let r = responsibles_of(&mut core, &del.slot);
    // Two of them out of the view and down.
    net.down.extend([r[0], r[1]]);
    let mut state = NetState::new(true);
    for (id, record) in net.records.iter().filter(|(id, _)| !r[..2].contains(id)) {
        state.view.insert(record.clone(), NOW);
        state.view.confirm(id, NOW);
    }
    state.save(&mut core).unwrap();
    retry_erase(&mut core, &net, opts()).await.unwrap();
    assert_eq!(core.backup_status().unwrap().erase.unwrap().left, 2);
    assert_eq!(retry_erase(&mut core, &net, opts_at(NOW + 59)).await, None);
    net.down.clear();
    let done = retry_erase(&mut core, &net, opts_at(NOW + 60))
        .await
        .unwrap();
    let asked: HashSet<String> = done.asked.into_iter().collect();
    assert_eq!(asked, r[..2].iter().map(short_id).collect());
    assert_eq!(core.backup_status().unwrap().erase, None);
    for id in &r {
        assert_eq!(net.holds(id), None);
    }
}
