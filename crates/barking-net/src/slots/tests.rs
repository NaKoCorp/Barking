use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use barking_core::core::BACKUP_NODES;
use barking_proto::NodeRecord;
use barking_proto::slot::{SlotPart, pow_mailbox};

use super::*;
use crate::View;
use crate::test_support::{addr, id_of, record, record_at, subject};

const NOW: u64 = 1_800_000_000;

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
        seq: 77,
        parts: parts
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let i = u16::try_from(i).unwrap();
                let sig = sign(&barking_proto::slot::put_signed_bytes(
                    &slot, 77, i, count, d,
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
    let mine = [part(77, 0, 2, b"one"), part(77, 1, 2, b"two")];
    assert!(holds_write(&w, &mine));
    // A newer seq (another write landed there): not mine.
    let newer = [part(78, 0, 2, b"one"), part(78, 1, 2, b"two")];
    assert!(!holds_write(&w, &newer));
    // A part missing, other bytes, another chunking.
    assert!(!holds_write(&w, &mine[..1]));
    assert!(!holds_write(
        &w,
        &[part(77, 0, 2, b"one"), part(77, 1, 2, b"xxx")]
    ));
    assert!(!holds_write(
        &w,
        &[part(77, 0, 3, b"one"), part(77, 1, 3, b"two")]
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

/// The restore's verdict (spec §8.5, rulings R20, R25, R56): a whole slot
/// from any node is found; no backup takes every one of the 5 closest
/// answering, at least 3 of them `NotFound`, and no node serving anything;
/// anything else is unreachable, and the caller writes nothing.
#[test]
fn restore_verdict_needs_the_five_closest_and_three_not_found() {
    let candidate = |seq| {
        NodeAnswer::Candidate(SlotCandidate {
            seq,
            parts: vec![vec![1]],
        })
    };
    use NodeAnswer::{Failed, NotFound, Served};
    let found = verdict(vec![NotFound, NotFound, NotFound, candidate(1), Failed]);
    assert!(
        matches!(&found, SlotLookup::Found(c) if c.len() == 1),
        "{found:?}"
    );
    assert_eq!(
        verdict(vec![NotFound, NotFound, NotFound, NotFound, NotFound]),
        SlotLookup::NoBackup
    );
    let mut five = vec![NotFound, NotFound, NotFound, Served(1), NotFound];
    assert_eq!(verdict(five.clone()), SlotLookup::Unreachable);
    five[3] = NotFound;
    five.extend(vec![Failed; 5]);
    assert_eq!(verdict(five), SlotLookup::NoBackup);
    // R56: one of the 5 closest failed or timed out: it may hold the
    // backup, so never no backup.
    assert_eq!(
        verdict(vec![NotFound, NotFound, NotFound, Failed]),
        SlotLookup::Unreachable
    );
    assert_eq!(
        verdict(vec![NotFound, NotFound, NotFound, NotFound, Failed]),
        SlotLookup::Unreachable
    );
    // Fewer than 5 nodes read: the 5 closest did not all answer.
    assert_eq!(
        verdict(vec![NotFound, NotFound, NotFound]),
        SlotLookup::Unreachable
    );
    assert_eq!(verdict(Vec::new()), SlotLookup::Unreachable);
    // Ruling R32: the 5 closest unreachable, the 5 farther (which never
    // held the slot) all `NotFound`: not a verdict of no backup.
    let mut far = vec![Failed; 5];
    far.extend(vec![NotFound; 5]);
    assert_eq!(verdict(far), SlotLookup::Unreachable);
    // 3 `NotFound` among the 5 closest, 2 failed: unreachable (R56; this
    // gave no backup before).
    let mut three = vec![Failed, NotFound, NotFound, Failed, NotFound];
    three.extend(vec![Failed; 5]);
    assert_eq!(verdict(three), SlotLookup::Unreachable);
    // Every whole slot is a candidate: the core opens the highest seq.
    let two = verdict(vec![candidate(1), Served(1), candidate(1)]);
    assert!(
        matches!(&two, SlotLookup::Found(c) if c.len() == 2),
        "{two:?}"
    );
}

/// R57, R59: a signed deletion at or above every seq served is an erase:
/// no backup, even with nodes holding the older backup, but not while a
/// close node failed. A newer write (turned on again after the erase) is
/// found.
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
        verdict(vec![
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
    assert_eq!(verdict(vec![Failed, Deleted(9)]), SlotLookup::Unreachable);
    // A small network where every node read answered: the erase stands.
    assert_eq!(verdict(vec![Deleted(9), Deleted(9)]), SlotLookup::NoBackup);
    assert_eq!(
        verdict(vec![Deleted(9), Served(9), NotFound]),
        SlotLookup::NoBackup
    );
    // Written again after the erase: only the newer candidates count.
    let after = verdict(vec![Deleted(9), candidate(12), candidate(5), Failed]);
    assert_eq!(
        after,
        SlotLookup::Found(vec![SlotCandidate {
            seq: 12,
            parts: vec![vec![1]],
        }])
    );
    // R59: an older signed deletion (stale or replayed) while the holders
    // of the newer write time out: unreachable, never no backup.
    assert_eq!(
        verdict(vec![Deleted(9), Failed, Failed, Failed, Failed]),
        SlotLookup::Unreachable
    );
    // A newer seq served in part only: not an erase, not found either.
    assert_eq!(
        verdict(vec![Deleted(9), Served(12), NotFound, NotFound, NotFound]),
        SlotLookup::Unreachable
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
    /// Nodes that refuse every write (`NodeFull`).
    full: HashSet<NodeId>,
    /// Nodes whose read fails after part 0.
    cut_after_first: HashSet<NodeId>,
    /// Nodes that serve altered bytes under the owner's signature.
    forged: HashSet<NodeId>,
    held: Mutex<HashMap<NodeId, Held>>,
}

impl SlotNet {
    fn new() -> SlotNet {
        let mut net = SlotNet::default();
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
            Some(r) if self.up(&id) => Ok(r.clone()),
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
        if self.up(&id) {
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
        assert_eq!(net.holds(id), Some(77));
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
            .all(|c| c.seq == 77 && c.parts == [b"one".to_vec(), b"two".to_vec()])
    );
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
        .insert(r[2], Held::whole(80, &[b"newer"]));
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
        .insert(r[0], Held::whole(77, &[b"one", b"two"]));
    net.cut_after_first.insert(r[0]);
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Unreachable
    );
    net.down = net.records.keys().copied().collect();
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Unreachable
    );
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
        .insert(r[4], Held::whole(77, &[b"one"]));
    net.down.insert(r[4]);
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Unreachable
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
        SlotLookup::Unreachable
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
    let taken = delete_slot(&mut core, &net, &deletion(100), opts()).await;
    assert_eq!(taken.len(), 3);
    net.down.clear();
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::NoBackup
    );
    // Forged deletions on the 3: the 2 holders' backup is found.
    for id in &r[..3] {
        net.held.lock().unwrap().get_mut(id).unwrap().deleted = Some((100, [0; 64]));
    }
    assert!(matches!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Found(c) if c.len() == 2
    ));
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
        SlotLookup::Unreachable
    );
    // Back up: found.
    net.down.clear();
    assert!(matches!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Found(_)
    ));
}

/// R59: erased at seq 100, then written again at seq 120 on new holders;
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
                deleted: Some((100, deletion(100).sig)),
                ..Held::default()
            },
        );
        for id in &r[1..] {
            all.insert(*id, Held::whole(120, &[b"newer"]));
        }
    }
    net.down.extend(r[1..].iter().copied());
    assert_eq!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Unreachable
    );
    // The new holders back: the newer write is found above the deletion.
    net.down.clear();
    assert!(matches!(
        read_slot(&mut core, &net, owner(), opts()).await,
        SlotLookup::Found(c) if c.iter().all(|c| c.seq == 120)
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
        all.insert(r[0], Held::whole(200, &[b"newer"]));
        all.remove(&r[1]);
    }
    let taken = delete_slot(&mut core, &net, &deletion(100), opts()).await;
    assert_eq!(taken, r[1..].iter().map(short_id).collect::<Vec<_>>());
    assert_eq!(net.holds(&r[0]), Some(200));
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
