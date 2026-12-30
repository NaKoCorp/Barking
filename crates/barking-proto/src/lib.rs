//! Client-to-node protocol: messages, frames, deposit proof of work,
//! node identity, pinned TLS and QUIC client.

pub mod addr;
pub mod admission;
pub use barking_packet::bulletin;
#[cfg(feature = "fetch")]
pub mod bulletin_fetch;
pub mod chunk;
pub mod client;
pub mod frame;
pub mod geo;
#[cfg(feature = "server")]
pub mod logging;
pub mod msg;
pub mod node_id;
pub mod pow;
pub mod push;
pub mod record;
pub mod relay_list;
pub mod slot;
pub mod tls;

pub use addr::embeds_ipv4;
pub use chunk::{ChunkRead, MAX_CHUNK_BYTES, MIN_CHUNK_BYTES, PutChunk};
pub use msg::{
    ACK_CURSOR_BASE, BULLETIN_PART_BYTES, BulletinPart, ErrorReason, FillTier, GateDayKey, Limits,
    MAX_AS_NAME_LEN, MAX_HOLDINGS_PER_PAGE, MAX_ISSUE_SEALED, MAX_NODES_PER_RESPONSE,
    MAX_PAGE_ITEMS, MAX_SOFTWARE_LEN, MAX_WAKE_ITEMS, MIN_PAGE_BYTES, NodeInfoReport, NodeOrigin,
    PushLink, Request, Response,
};
pub use node_id::{NodeId, generate_node_key};
pub use record::{NodeRecord, RecordError, RecordPolicy, routable};
pub use slot::{MAX_SLOT_BYTES, MAX_SLOT_PART, PutSlot, SlotPart, SlotRead};

/// Protocol version. 4: messages may live `P4_LIFETIME_SECS` (7 days).
/// 5: the public `Info` request. 6: durable encrypted slots (`PutSlot`,
/// `GetSlot`, `DeleteSlot`). 7: attachment chunks (`PutChunk`, `GetChunk`,
/// `DeleteChunks`). 8: the owner proof of a push subscription carries the
/// day key of the identity's introduction secret (`OwnerProof::day_key`),
/// and the node serves the moderation bulletin (`Request::Bulletin`).
/// 9: admission (spec §8): `Deposit` and `Store` carry an admission proof,
/// and the node relays `Request::Issue` to a gate.
/// 10: the node serves the signed relay lists (`Request::RelayList`).
pub const PROTOCOL_VERSION: u16 = 10;

/// Message lifetime a protocol 4 node accepts: 7 days. Fixed by the
/// protocol, not by the client's `DEFAULT_TTL_SECS`: shortening the client
/// lifetime (the revert switch) changes neither what a protocol 4 node
/// accepts nor which nodes a packet already sealed may go to.
pub const P4_LIFETIME_SECS: u64 = 604_800;
/// Furthest expiry from its own clock a protocol 4 node accepts: the
/// protocol 4 lifetime plus one hour of clock tolerance.
pub const P4_MAX_EXPIRY_SECS: u64 = P4_LIFETIME_SECS + 3_600;
// A client never seals a packet that no protocol 4 node accepts.
const _: () = assert!(barking_packet::DEFAULT_TTL_SECS + 3_600 <= P4_MAX_EXPIRY_SECS);

/// Furthest expiry, from its own clock, that a node speaking protocol
/// `version` accepts: from protocol 4 on, `P4_MAX_EXPIRY_SECS`; before,
/// 24 h plus one hour.
pub const fn max_expiry_secs(version: u16) -> u64 {
    if version >= 4 {
        P4_MAX_EXPIRY_SECS
    } else {
        90_000
    }
}
/// ALPN identifier of the QUIC layer.
pub const ALPN: &[u8] = b"barking/0";

/// True if the version ranges `a_min..=a_max` and `b_min..=b_max` share at least
/// one version.
pub fn versions_overlap(a_min: u16, a_max: u16, b_min: u16, b_max: u16) -> bool {
    a_min.max(b_min) <= a_max.min(b_max)
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_overlap() {
        assert!(super::versions_overlap(0, 0, 0, 0));
        assert!(super::versions_overlap(0, 2, 2, 3));
        assert!(!super::versions_overlap(0, 1, 2, 3));
        assert!(!super::versions_overlap(3, 4, 0, 2));
    }
}
