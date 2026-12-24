//! Client-to-node requests and responses. New variants always go
//! at the end (postcard encoding numbers the variants).

use barking_packet::MailboxId;
use serde::{Deserialize, Serialize};

use crate::{
    node_id::NodeId,
    push::{OwnerProof, Subscription},
    record::NodeRecord,
    relay_list::SignerId,
};

/// Pickup cursors: packets first (cursor = their sequence number,
/// below this base), then acknowledgements (`ACK_CURSOR_BASE + number`).
pub const ACK_CURSOR_BASE: u64 = 1 << 62;

/// Smallest pickup page served by a node (bytes of packets).
pub const MIN_PAGE_BYTES: u32 = 16 * 1024;
/// Most items a node puts in one fetch page, whatever its byte size: a page
/// with more is a protocol violation.
pub const MAX_PAGE_ITEMS: usize = 1024;

/// At most this many records in a `Nodes` response.
pub const MAX_NODES_PER_RESPONSE: usize = 20;

/// At most this many sealed tokens in a `Wake` request: 40 tokens of
/// `push::MAX_SEALED` bytes fit a 64 KiB request frame.
pub const MAX_WAKE_ITEMS: usize = 40;

/// At most this many fingerprints in a `Holdings` page.
pub const MAX_HOLDINGS_PER_PAGE: usize = 1024;

/// Longest `NodeInfoReport::software` a node sends (bytes).
pub const MAX_SOFTWARE_LEN: usize = 32;

/// Longest `NodeOrigin::as_name` a node sends (bytes).
pub const MAX_AS_NAME_LEN: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Hello {
        version: u16,
        min_version: u16,
    },
    Deposit {
        packet: Vec<u8>,
        pow: u64,
        /// Proof that the packet's sender was admitted for a day (protocol
        /// 9, spec §8.4); `None` for an acknowledgement or a node in open
        /// mode.
        admission: Option<crate::admission::AdmissionProof>,
    },
    Fetch {
        mailboxes: Vec<MailboxId>,
        cursor: Option<u64>,
        /// Desired page size in bytes of packets; the node clamps it
        /// between `MIN_PAGE_BYTES` and its own limit (an item larger
        /// than the page is sent alone).
        max_bytes: u32,
    },
    /// Hash table between nodes. `from` is the caller's record if it
    /// is a node.
    Ping {
        from: Option<NodeRecord>,
    },
    FindNode {
        target: [u8; 32],
        from: Option<NodeRecord>,
    },
    /// Deposit of a packet replicated between responsible nodes.
    Store {
        packet: Vec<u8>,
        pow: u64,
        /// The deposit's admission proof, kept with the packet so that a
        /// peer checks it too (protocol 9).
        admission: Option<crate::admission::AdmissionProof>,
    },
    /// Fingerprints of the packets held for a mailbox, by pages.
    FindValue {
        mailbox: MailboxId,
        cursor: Option<u64>,
    },
    /// Registers a wake subscription for a mailbox; `pow` is the proof of
    /// work over `push::subscription_hash(&sub)`.
    Subscribe {
        sub: Subscription,
        pow: u64,
    },
    /// Cancels the subscriptions of a mailbox whose `cancel_hash` is the
    /// hash of `cancel_secret`.
    Unsubscribe {
        mailbox: MailboxId,
        cancel_secret: [u8; 32],
    },
    /// Node to relay: sealed wake tokens to push (at most `MAX_WAKE_ITEMS`).
    Wake {
        items: Vec<Vec<u8>>,
    },
    /// `Subscribe` for an intro mailbox, with proof that the sender owns it
    /// (protocol 3). `pow` is over `push::subscription_hash(&sub)`.
    SubscribeOwned {
        sub: Subscription,
        pow: u64,
        owner: OwnerProof,
    },
    /// Public report on the node (protocol 5): the node's own report, plus,
    /// with `relay`, the state of its link to the push relay that node id
    /// names (`NodeInfoReport::push_link`), as the node's own periodic probe
    /// of that relay found it.
    Info {
        relay: Option<NodeId>,
    },
    /// Writes part `part` of `parts` of the slot `slot` (protocol 6): replaces
    /// the stored slot if `seq` is newer, `sig` is `owner`'s signature of
    /// `slot::put_signed_bytes` and `slot == slot::slot_of(owner)`.
    PutSlot {
        slot: [u8; 32],
        owner: [u8; 32],
        seq: u64,
        part: u16,
        parts: u16,
        data: Vec<u8>,
        #[serde(with = "crate::push::signature_bytes")]
        sig: [u8; 64],
        pow: u64,
        /// The slot proof (`slot::check_proof`) for the epoch of `seq`,
        /// which the node requires of a creation and of the first write of
        /// a new epoch (`ErrorReason::SlotProofRequired`).
        slot_proof: Option<u64>,
    },
    /// Reads part `part` of a slot (protocol 6).
    GetSlot {
        slot: [u8; 32],
        part: u16,
    },
    /// Deletes a slot (protocol 6): `sig` is `owner`'s signature of
    /// `slot::delete_signed_bytes`.
    DeleteSlot {
        slot: [u8; 32],
        owner: [u8; 32],
        seq: u64,
        #[serde(with = "crate::push::signature_bytes")]
        sig: [u8; 64],
        pow: u64,
    },
    /// Stores an attachment chunk (protocol 7): exactly `len` raw bytes,
    /// hashing to `data_hash`, follow this frame on the same stream.
    /// `delete_key` is the attachment's deletion public key. See
    /// `chunk::PutChunk`.
    PutChunk {
        chunk: [u8; 32],
        len: u32,
        data_hash: [u8; 32],
        delete_key: [u8; 32],
        expires_at: u64,
        pow: u64,
    },
    /// Reads a chunk (protocol 7): answered by `Response::Chunk`, then its
    /// bytes, or `Error(NotFound)`.
    GetChunk {
        chunk: [u8; 32],
    },
    /// Erases the chunks of `delete_key` stored at or before `at` (protocol
    /// 7): `sig` is its signature of `chunk::delete_signed_bytes`.
    DeleteChunks {
        delete_key: [u8; 32],
        at: u64,
        #[serde(with = "crate::push::signature_bytes")]
        sig: [u8; 64],
        pow: u64,
    },
    /// Part `part` of the moderation bulletin the node holds, if it was
    /// issued after `have` (protocol 8, spec §6.5). Served from memory,
    /// never logged.
    Bulletin {
        have: u64,
        part: u16,
    },
    /// A request for admission tokens, sealed to the gate `gate` (protocol
    /// 9, spec §8.3). The node forwards it to that gate only if its
    /// bulletin lists it, and returns the sealed answer: it reads neither.
    /// `pow` proves work over `SHA-256(sealed)` at the base difficulty,
    /// like a subscription.
    Issue {
        gate: NodeId,
        sealed: Vec<u8>,
        pow: u64,
    },
    /// The public day keys a gate holds (protocol 9), asked of the gate
    /// itself by the site's build (`barking gate-keys`).
    GateKeys,
    /// The signed relay list of `signer` the node holds, if its `seq` is
    /// above `have` (protocol 10). Served from memory, never logged.
    RelayList {
        signer: SignerId,
        have: u64,
    },
}

/// Largest sealed issuance request (`Request::Issue`): a full batch of
/// blinded tokens, a certificate and the seal's header, under the request
/// frame.
pub const MAX_ISSUE_SEALED: usize = 40 * 1024;

/// One public day key of a gate (`Response::GateKeys`): the RSA-2048
/// modulus of `day`, big-endian.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateDayKey {
    pub day: u32,
    pub n: Vec<u8>,
}

/// Bytes of a bulletin part: a full bulletin (`bulletin::MAX_BYTES`) does
/// not fit one response frame.
pub const BULLETIN_PART_BYTES: usize = 512 * 1024;

/// One part of the bulletin file (`Response::Bulletin`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulletinPart {
    /// The bulletin's `issued_at`: parts of different bulletins never mix.
    pub issued_at: u64,
    pub part: u16,
    pub parts: u16,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub max_mailboxes_per_fetch: u16,
    pub max_request_bytes: u32,
    pub max_response_bytes: u32,
    /// True if the node accepts wake subscriptions.
    pub wake: bool,
    /// Largest chunk the node stores (protocol 7); 0: it stores none.
    pub max_chunk_bytes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Hello {
        version: u16,
        min_version: u16,
        node_id: NodeId,
        pow_bits: u8,
        limits: Limits,
    },
    Ok,
    Items {
        items: Vec<Vec<u8>>,
        next: Option<u64>,
    },
    Error(ErrorReason),
    Pong {
        record: NodeRecord,
    },
    Nodes {
        records: Vec<NodeRecord>,
    },
    Holdings {
        hashes: Vec<[u8; 32]>,
        next: Option<u64>,
    },
    /// Answer to `Request::Info` (protocol 5).
    Info(NodeInfoReport),
    /// Answer to `Request::GetSlot` (protocol 6): one part of the slot, the
    /// sequence number it was written with and when it was stored (seconds
    /// since the Unix epoch).
    Slot {
        seq: u64,
        part: u16,
        parts: u16,
        data: Vec<u8>,
        stored_at: u64,
        /// The owner's signature of the part (`slot::put_signed_bytes`),
        /// as written: the reader checks it.
        #[serde(with = "crate::push::signature_bytes")]
        sig: [u8; 64],
    },
    /// Answer to `Request::GetSlot` for a deleted slot (protocol 6): the
    /// tombstone's seq and the owner's signature of the deletion
    /// (`slot::delete_signed_bytes`), so that a restore reading it knows
    /// the backup was erased, and that no node can fake it.
    SlotDeleted {
        seq: u64,
        #[serde(with = "crate::push::signature_bytes")]
        sig: [u8; 64],
    },
    /// Answer to `Request::PutChunk` (protocol 7): the expiry the node
    /// stored, at most 7 days out.
    ChunkStored {
        expires_at: u64,
    },
    /// Answer to `Request::GetChunk` (protocol 7): exactly `len` raw bytes
    /// follow this frame on the same stream.
    Chunk {
        len: u32,
        expires_at: u64,
    },
    /// Answer to `Request::Bulletin` (protocol 8): `None` when the node
    /// holds nothing issued after `have`.
    Bulletin(Option<BulletinPart>),
    /// Answer to `Request::Issue` (protocol 9): the gate's answer, sealed
    /// to the request's reply key.
    Issued {
        sealed: Vec<u8>,
    },
    /// Answer to `Request::GateKeys` (protocol 9), sorted by day.
    GateKeys(Vec<GateDayKey>),
    /// Answer to `Request::RelayList` (protocol 10): the list file, at most
    /// `relay_list::MAX_LIST_BYTES`; `None` when the node holds nothing
    /// with a `seq` above `have`.
    RelayList(Option<Vec<u8>>),
}

/// How full a resource is, coarsely: exact figures stay private.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FillTier {
    /// Under 50 %.
    Low,
    /// From 50 % to under 80 %.
    Medium,
    /// From 80 % to under 95 %.
    High,
    /// 95 % or more (also a resource without capacity).
    Full,
}

impl FillTier {
    /// Tier of `used` out of `max`; `max == 0` is `Full`.
    pub fn of(used: u64, max: u64) -> FillTier {
        if max == 0 {
            return FillTier::Full;
        }
        let used = u128::from(used) * 100;
        let max = u128::from(max);
        if used >= max * 95 {
            FillTier::Full
        } else if used >= max * 80 {
            FillTier::High
        } else if used >= max * 50 {
            FillTier::Medium
        } else {
            FillTier::Low
        }
    }
}

/// State of a node's link to a push relay, from the node's own periodic
/// probe of that relay (a connection checking its identity, no wake-up):
/// never from the wake-ups it sends, so it tells nothing of when users
/// receive messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PushLink {
    /// The relay answered the last probe with its identity. A relay accepts
    /// connections only while its own push provider (APNs) works.
    Ok,
    /// No host of the relay that answered before did at the last probe.
    Failing,
    /// Not probed: the node's operator does not list the relay among those
    /// it probes, or it never answered since the node started. Never
    /// depends on the node's subscriptions.
    Unknown,
}

/// Where a node's address sits on the network.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeOrigin {
    /// Autonomous system number.
    pub asn: u32,
    /// Name of the autonomous system (at most `MAX_AS_NAME_LEN` bytes).
    pub as_name: String,
    /// ISO 3166-1 alpha-2 country code.
    pub country: [u8; 2],
    /// True if this describes the node's IPv6 address, false for IPv4.
    pub for_v6: bool,
}

/// Public self-report of a node (protocol 5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeInfoReport {
    /// Software name and version (at most `MAX_SOFTWARE_LEN` bytes).
    pub software: String,
    /// Highest protocol version the node speaks.
    pub protocol: u16,
    /// Seconds since the node started.
    pub uptime_secs: u64,
    /// Fill of the node's message storage.
    pub storage: FillTier,
    /// Fill of the wake subscription table, if the node takes subscriptions.
    pub wake: Option<FillTier>,
    /// Push link state, if the node fronts a push relay.
    pub push_link: Option<PushLink>,
    /// Network origin of the node, if known.
    pub origin: Option<NodeOrigin>,
}

/// Printable ASCII (0x20 to 0x7E) only, at most `max` bytes.
fn printable(s: &str, max: usize) -> bool {
    s.len() <= max && s.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

impl NodeOrigin {
    /// The origin if every node-sent field is well formed: `as_name`
    /// printable ASCII of at most `MAX_AS_NAME_LEN` bytes, `country` two
    /// uppercase ASCII letters. `None` otherwise: a node is free to send
    /// anything, and the app shows these strings.
    pub fn sanitized(self) -> Option<NodeOrigin> {
        let ok = printable(&self.as_name, MAX_AS_NAME_LEN)
            && self.country.iter().all(u8::is_ascii_uppercase);
        ok.then_some(self)
    }
}

impl NodeInfoReport {
    /// The report as a client may keep and show it: `None` if `software` is
    /// not printable ASCII of at most `MAX_SOFTWARE_LEN` bytes; an origin
    /// that `NodeOrigin::sanitized` refuses is dropped, the rest kept.
    pub fn sanitized(mut self) -> Option<NodeInfoReport> {
        if !printable(&self.software, MAX_SOFTWARE_LEN) {
            return None;
        }
        self.origin = self.origin.and_then(NodeOrigin::sanitized);
        Some(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorReason {
    VersionTooOld,
    Malformed,
    Expired,
    TooFarInFuture,
    WrongTier,
    PowTooWeak,
    UnknownAckTarget,
    MailboxFull,
    NodeFull,
    RateLimited,
    TooManyMailboxes,
    Unsupported,
    NotResponsible,
    /// A slot write whose `seq` is not above the stored one (protocol 6).
    StaleSeq,
    /// No such slot (protocol 6).
    NotFound,
    /// A slot write needs a valid slot proof for the epoch of its `seq`
    /// (protocol 6): a creation, or the first write of a new epoch.
    SlotProofRequired,
    /// A slot write larger than the slot may hold yet (protocol 6): a new
    /// slot holds the smallest bucket, and grows one bucket a day.
    SlotTooLarge,
    /// A deposit without a valid admission proof for a node that requires
    /// one (protocol 9, spec §8.4).
    NotAdmitted,
    /// An issuance request for a gate the node's bulletin does not list
    /// (protocol 9).
    UnknownGate,
    /// The gate did not answer the node (protocol 9).
    GateUnreachable,
}

impl ErrorReason {
    /// English text intended for the user.
    pub fn describe(&self) -> &'static str {
        match self {
            ErrorReason::VersionTooOld => "protocol version too old for this node",
            ErrorReason::Malformed => "malformed request or packet",
            ErrorReason::Expired => "the packet has already expired",
            ErrorReason::TooFarInFuture => "the packet expires too far in the future",
            ErrorReason::WrongTier => "the packet size matches no tier",
            ErrorReason::PowTooWeak => "the proof of work is too weak",
            ErrorReason::UnknownAckTarget => {
                "the acknowledgement targets a packet the node does not know"
            }
            ErrorReason::MailboxFull => "the mailbox is full",
            ErrorReason::NodeFull => "the node is full",
            ErrorReason::RateLimited => "too many requests, try again later",
            ErrorReason::TooManyMailboxes => "too many mailboxes requested in a single request",
            ErrorReason::Unsupported => "request not supported by this node",
            ErrorReason::NotResponsible => "this node is not responsible for this mailbox",
            ErrorReason::StaleSeq => "the node holds a newer version of this slot",
            ErrorReason::NotFound => "the node holds no such slot",
            ErrorReason::SlotProofRequired => "the slot write needs a valid slot proof",
            ErrorReason::SlotTooLarge => "the slot cannot grow that much yet",
            ErrorReason::NotAdmitted => "the node requires an admission proof for this packet",
            ErrorReason::UnknownGate => "the node does not know this gate",
            ErrorReason::GateUnreachable => "the gate did not answer",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> NodeRecord {
        NodeRecord::sign(
            &ed25519_dalek::SigningKey::from_bytes(&[5; 32]),
            Some("1.2.3.4:4433".parse().unwrap()),
            None,
            7_200,
        )
    }

    fn rt<T: Serialize + for<'a> Deserialize<'a> + PartialEq + std::fmt::Debug>(v: T) {
        let bytes = postcard::to_allocvec(&v).unwrap();
        assert_eq!(postcard::from_bytes::<T>(&bytes).unwrap(), v);
    }

    #[test]
    fn request_roundtrip_all_variants() {
        rt(Request::Hello {
            version: 0,
            min_version: 0,
        });
        rt(Request::Deposit {
            packet: vec![1, 2, 3],
            pow: 42,
            admission: None,
        });
        rt(Request::Deposit {
            packet: vec![1, 2, 3],
            pow: 42,
            admission: Some(crate::admission::AdmissionProof {
                day: 20_800,
                admit_key: [3; 32],
                token: [4; 256],
                packet_sig: [5; 64],
            }),
        });
        rt(Request::Issue {
            gate: NodeId([6; 32]),
            sealed: vec![7; 40],
            pow: 8,
        });
        rt(Request::GateKeys);
        rt(Request::RelayList {
            signer: [9; 8],
            have: 12,
        });
        rt(Request::Fetch {
            mailboxes: vec![MailboxId([3; 16])],
            cursor: Some(7),
            max_bytes: 1 << 20,
        });
        rt(Request::Fetch {
            mailboxes: vec![],
            cursor: None,
            max_bytes: 0,
        });
        rt(Request::Ping { from: None });
        rt(Request::Ping {
            from: Some(record()),
        });
        rt(Request::FindNode {
            target: [9; 32],
            from: None,
        });
        rt(Request::FindNode {
            target: [9; 32],
            from: Some(record()),
        });
        rt(Request::Store {
            packet: vec![5; 10],
            pow: 77,
            admission: None,
        });
        rt(Request::FindValue {
            mailbox: MailboxId([4; 16]),
            cursor: None,
        });
        rt(Request::FindValue {
            mailbox: MailboxId([4; 16]),
            cursor: Some(9),
        });
        rt(Request::Subscribe {
            sub: crate::push::Subscription {
                mailbox: MailboxId([6; 16]),
                relay: crate::push::RelayRef {
                    host: "relay.example.org".into(),
                    port: 443,
                    id: NodeId([2; 32]),
                },
                sealed: vec![7; 100],
                cancel_hash: [8; 32],
                expires_day: 20_000,
                kind: crate::push::SubKind::Messages,
            },
            pow: 99,
        });
        rt(Request::Unsubscribe {
            mailbox: MailboxId([6; 16]),
            cancel_secret: [5; 32],
        });
        rt(Request::Wake {
            items: vec![vec![1, 2], vec![]],
        });
        rt(Request::PutChunk {
            chunk: [1; 32],
            len: 4_194_320,
            data_hash: [2; 32],
            delete_key: [3; 32],
            expires_at: 1_900_000_000,
            pow: 5,
        });
        rt(Request::GetChunk { chunk: [4; 32] });
        rt(Request::DeleteChunks {
            delete_key: [5; 32],
            at: 1_900_000_000,
            sig: [6; 64],
            pow: 7,
        });
    }

    #[test]
    fn response_roundtrip_all_variants() {
        rt(Response::Issued {
            sealed: vec![1; 30],
        });
        rt(Response::GateKeys(vec![GateDayKey {
            day: 20_800,
            n: vec![2; 256],
        }]));
        rt(Response::RelayList(None));
        rt(Response::RelayList(Some(vec![3; 40])));
        rt(Response::Error(ErrorReason::NotAdmitted));
        rt(Response::Hello {
            version: 0,
            min_version: 0,
            node_id: NodeId([8; 32]),
            pow_bits: 18,
            limits: Limits {
                max_mailboxes_per_fetch: 64,
                max_request_bytes: 65536,
                max_response_bytes: 1 << 20,
                wake: true,
                max_chunk_bytes: (4 << 20) + 16,
            },
        });
        rt(Response::Ok);
        rt(Response::Items {
            items: vec![vec![1], vec![2, 3]],
            next: Some(5),
        });
        for r in [
            ErrorReason::VersionTooOld,
            ErrorReason::Malformed,
            ErrorReason::Expired,
            ErrorReason::TooFarInFuture,
            ErrorReason::WrongTier,
            ErrorReason::PowTooWeak,
            ErrorReason::UnknownAckTarget,
            ErrorReason::MailboxFull,
            ErrorReason::NodeFull,
            ErrorReason::RateLimited,
            ErrorReason::TooManyMailboxes,
            ErrorReason::Unsupported,
            ErrorReason::NotResponsible,
            ErrorReason::StaleSeq,
            ErrorReason::NotFound,
            ErrorReason::SlotProofRequired,
            ErrorReason::SlotTooLarge,
        ] {
            rt(Response::Error(r));
            assert!(!r.describe().is_empty());
        }
        rt(Response::Pong { record: record() });
        rt(Response::Nodes { records: vec![] });
        rt(Response::Nodes {
            records: vec![record(), record()],
        });
        rt(Response::Holdings {
            hashes: vec![[1; 32], [2; 32]],
            next: Some(3),
        });
        rt(Response::Holdings {
            hashes: vec![],
            next: None,
        });
        rt(Response::ChunkStored {
            expires_at: 1_900_000_000,
        });
        rt(Response::Chunk {
            len: 1040,
            expires_at: 1_900_000_000,
        });
    }

    #[test]
    fn chunk_variants_are_last() {
        let req = |r: &Request| postcard::to_allocvec(r).unwrap()[0];
        let resp = |r: &Response| postcard::to_allocvec(r).unwrap()[0];
        let delete_slot = req(&Request::DeleteSlot {
            slot: [0; 32],
            owner: [0; 32],
            seq: 0,
            sig: [0; 64],
            pow: 0,
        });
        assert_eq!(delete_slot, 14);
        let put = Request::PutChunk {
            chunk: [0; 32],
            len: 0,
            data_hash: [0; 32],
            delete_key: [0; 32],
            expires_at: 0,
            pow: 0,
        };
        assert_eq!(req(&put), 15);
        assert_eq!(req(&Request::GetChunk { chunk: [0; 32] }), 16);
        let delete = Request::DeleteChunks {
            delete_key: [0; 32],
            at: 0,
            sig: [0; 64],
            pow: 0,
        };
        assert_eq!(req(&delete), 17);
        let deleted = Response::SlotDeleted {
            seq: 0,
            sig: [0; 64],
        };
        assert_eq!(resp(&deleted), 9);
        assert_eq!(resp(&Response::ChunkStored { expires_at: 0 }), 10);
        assert_eq!(
            resp(&Response::Chunk {
                len: 0,
                expires_at: 0
            }),
            11
        );
    }

    #[test]
    fn variant_order_is_stable() {
        // Reserved variants follow the active variants: frozen order.
        assert_eq!(
            postcard::to_allocvec(&Request::Ping { from: None }).unwrap(),
            [3, 0]
        );
        assert_eq!(
            postcard::to_allocvec(&Response::Error(ErrorReason::Unsupported)).unwrap(),
            [3, 11]
        );
    }

    #[test]
    fn push_variants_are_appended() {
        let first = |r: &Request| postcard::to_allocvec(r).unwrap()[0];
        let find_value = first(&Request::FindValue {
            mailbox: MailboxId([0; 16]),
            cursor: None,
        });
        let sub = crate::push::Subscription {
            mailbox: MailboxId([0; 16]),
            relay: crate::push::RelayRef {
                host: "r".into(),
                port: 1,
                id: NodeId([0; 32]),
            },
            sealed: vec![],
            cancel_hash: [0; 32],
            expires_day: 0,
            kind: crate::push::SubKind::Messages,
        };
        let sub2 = sub.clone();
        assert_eq!(first(&Request::Subscribe { sub, pow: 0 }), find_value + 1);
        assert_eq!(
            first(&Request::Unsubscribe {
                mailbox: MailboxId([0; 16]),
                cancel_secret: [0; 32]
            }),
            find_value + 2
        );
        assert_eq!(first(&Request::Wake { items: vec![] }), find_value + 3);
        let owner = crate::push::OwnerProof {
            day: 7,
            blinded: [1; 32],
            day_key: [2; 32],
            sig: [3; 64],
        };
        let owned = Request::SubscribeOwned {
            sub: sub2,
            pow: 5,
            owner,
        };
        assert_eq!(first(&owned), find_value + 4);
        rt(owned);
    }

    #[test]
    fn new_variants_are_appended() {
        let first = |r: &Response| postcard::to_allocvec(r).unwrap()[0];
        let error = first(&Response::Error(ErrorReason::Unsupported));
        assert_eq!(error, 3);
        assert_eq!(first(&Response::Pong { record: record() }), error + 1);
        assert_eq!(first(&Response::Nodes { records: vec![] }), error + 2);
        assert_eq!(
            first(&Response::Holdings {
                hashes: vec![],
                next: None
            }),
            error + 3
        );
        let reason = |r| postcard::to_allocvec(&Response::Error(r)).unwrap()[1];
        assert_eq!(reason(ErrorReason::Unsupported), 11);
        assert_eq!(
            reason(ErrorReason::NotResponsible),
            reason(ErrorReason::Unsupported) + 1
        );
        // Protocol 6: appended after `NotResponsible`, in this order.
        assert_eq!(reason(ErrorReason::StaleSeq), 13);
        assert_eq!(reason(ErrorReason::NotFound), 14);
        assert_eq!(reason(ErrorReason::SlotProofRequired), 15);
        assert_eq!(reason(ErrorReason::SlotTooLarge), 16);
    }

    #[test]
    fn old_request_variant_indices_unchanged() {
        let enc = |r: &Request| postcard::to_allocvec(r).unwrap();
        let hello = Request::Hello {
            version: 4,
            min_version: 2,
        };
        assert_eq!(enc(&hello), [0, 4, 2]);
        assert_eq!(postcard::from_bytes::<Request>(&[0, 4, 2]).unwrap(), hello);
        let ping = Request::Ping { from: None };
        assert_eq!(enc(&ping), [3, 0]);
        assert_eq!(postcard::from_bytes::<Request>(&[3, 0]).unwrap(), ping);
        let wake = Request::Wake { items: vec![] };
        assert_eq!(enc(&wake), [9, 0]);
        assert_eq!(postcard::from_bytes::<Request>(&[9, 0]).unwrap(), wake);
        let owned = postcard::to_allocvec(&Request::SubscribeOwned {
            sub: crate::push::Subscription {
                mailbox: MailboxId([0; 16]),
                relay: crate::push::RelayRef {
                    host: "r".into(),
                    port: 1,
                    id: NodeId([0; 32]),
                },
                sealed: vec![],
                cancel_hash: [0; 32],
                expires_day: 0,
                kind: crate::push::SubKind::Messages,
            },
            pow: 0,
            owner: crate::push::OwnerProof {
                day: 0,
                blinded: [0; 32],
                day_key: [0; 32],
                sig: [0; 64],
            },
        })
        .unwrap()[0];
        let info = enc(&Request::Info { relay: None })[0];
        assert!(info > owned);
        assert_eq!(info, owned + 1);
        // The new response goes after the last old one (`Holdings`).
        let holdings = postcard::to_allocvec(&Response::Holdings {
            hashes: vec![],
            next: None,
        })
        .unwrap()[0];
        let report = postcard::to_allocvec(&Response::Info(report_none())).unwrap()[0];
        assert_eq!(report, holdings + 1);
    }

    #[test]
    fn relay_list_variants_are_last() {
        let req = |r: &Request| postcard::to_allocvec(r).unwrap();
        let resp = |r: &Response| postcard::to_allocvec(r).unwrap();
        // Protocols 8 and 9: frozen.
        assert_eq!(req(&Request::Bulletin { have: 1, part: 2 }), [18, 1, 2]);
        let issue = Request::Issue {
            gate: NodeId([0; 32]),
            sealed: vec![],
            pow: 0,
        };
        assert_eq!(req(&issue)[0], 19);
        assert_eq!(req(&Request::GateKeys), [20]);
        assert_eq!(resp(&Response::Bulletin(None)), [12, 0]);
        assert_eq!(resp(&Response::Issued { sealed: vec![] }), [13, 0]);
        assert_eq!(resp(&Response::GateKeys(vec![])), [14, 0]);
        // Protocol 10: appended.
        let list = Request::RelayList {
            signer: [7; 8],
            have: 5,
        };
        assert_eq!(req(&list), [21, 7, 7, 7, 7, 7, 7, 7, 7, 5]);
        assert_eq!(resp(&Response::RelayList(None)), [15, 0]);
        assert_eq!(resp(&Response::RelayList(Some(vec![4]))), [15, 1, 1, 4]);
    }

    #[test]
    fn slot_answers_round_trip_and_deleted_goes_last() {
        let slot = Response::Slot {
            seq: 3,
            part: 0,
            parts: 1,
            data: vec![1, 2],
            stored_at: 9,
            sig: [7; 64],
        };
        rt(slot.clone());
        let deleted = Response::SlotDeleted {
            seq: 4,
            sig: [8; 64],
        };
        rt(deleted.clone());
        let tag = |r: &Response| postcard::to_allocvec(r).unwrap()[0];
        assert_eq!(tag(&deleted), tag(&slot) + 1);
    }

    fn report_none() -> NodeInfoReport {
        NodeInfoReport {
            software: String::new(),
            protocol: 0,
            uptime_secs: 0,
            storage: FillTier::Low,
            wake: None,
            push_link: None,
            origin: None,
        }
    }

    #[test]
    fn info_report_roundtrip() {
        rt(Request::Info { relay: None });
        rt(Request::Info {
            relay: Some(NodeId([4; 32])),
        });
        rt(Response::Info(report_none()));
        rt(Response::Info(NodeInfoReport {
            software: "barking-node 0.1.0".into(),
            protocol: 5,
            uptime_secs: 86_400,
            storage: FillTier::High,
            wake: Some(FillTier::Medium),
            push_link: Some(PushLink::Failing),
            origin: Some(NodeOrigin {
                asn: 64_496,
                as_name: "EXAMPLE-AS".into(),
                country: *b"FR",
                for_v6: true,
            }),
        }));
        for t in [
            FillTier::Low,
            FillTier::Medium,
            FillTier::High,
            FillTier::Full,
        ] {
            rt(t);
        }
        for l in [PushLink::Ok, PushLink::Failing, PushLink::Unknown] {
            rt(l);
        }
    }

    #[test]
    fn fill_tier_thresholds() {
        assert_eq!(FillTier::of(49, 100), FillTier::Low);
        assert_eq!(FillTier::of(50, 100), FillTier::Medium);
        assert_eq!(FillTier::of(79, 100), FillTier::Medium);
        assert_eq!(FillTier::of(80, 100), FillTier::High);
        assert_eq!(FillTier::of(94, 100), FillTier::High);
        assert_eq!(FillTier::of(95, 100), FillTier::Full);
        assert_eq!(FillTier::of(0, 0), FillTier::Full);
        // Beyond the maximum, and no overflow on huge values.
        assert_eq!(FillTier::of(200, 100), FillTier::Full);
        assert_eq!(FillTier::of(u64::MAX / 2 + 1, u64::MAX), FillTier::Medium);
    }

    fn origin(as_name: &str, country: [u8; 2]) -> NodeOrigin {
        NodeOrigin {
            asn: 16276,
            as_name: as_name.into(),
            country,
            for_v6: false,
        }
    }

    fn with(software: &str, origin: Option<NodeOrigin>) -> NodeInfoReport {
        NodeInfoReport {
            software: software.into(),
            origin,
            ..report_none()
        }
    }

    #[test]
    fn sanitized_keeps_a_well_formed_report() {
        let r = with("0.5.0", Some(origin("OVH SAS", *b"FR")));
        assert_eq!(r.clone().sanitized(), Some(r));
        let longest = with(
            &"v".repeat(MAX_SOFTWARE_LEN),
            Some(origin(&"A".repeat(MAX_AS_NAME_LEN), *b"NL")),
        );
        assert_eq!(longest.clone().sanitized(), Some(longest));
        assert_eq!(with("", None).sanitized(), Some(with("", None)));
    }

    #[test]
    fn sanitized_drops_a_hostile_origin_only() {
        let hostile = [
            origin(&"A".repeat(1 << 20), *b"FR"),
            origin(&"A".repeat(MAX_AS_NAME_LEN + 1), *b"FR"),
            origin("OVH\u{202E}SAS", *b"FR"),
            origin("OVH\nSAS", *b"FR"),
            origin("OVH\u{7F}", *b"FR"),
            origin("OVH SAS", *b"fr"),
            origin("OVH SAS", *b"F1"),
            origin("OVH SAS", [0xC3, 0x89]),
        ];
        for o in hostile {
            let r = with("0.5.0", Some(o.clone())).sanitized();
            assert_eq!(r, Some(with("0.5.0", None)), "{:?}", o.as_name.get(..20));
        }
    }

    #[test]
    fn sanitized_drops_a_report_with_a_hostile_software() {
        for software in [
            "v".repeat(40),
            "0.5.0\u{202E}".to_string(),
            "0.5\n0".to_string(),
            "v".repeat(1 << 20),
        ] {
            assert_eq!(
                with(&software, Some(origin("OVH SAS", *b"FR"))).sanitized(),
                None
            );
        }
    }
}
