//! Receiving: bytes coming from outside, never a panic nor an `Err`
//! because of their content. `Err` is reserved for local failures (storage).

use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::delivery;
use super::exclusion;
use super::log_limit::{LogLimiter, log_limited, log_per_contact};
use super::proofs;
use super::route::{self, RouteStep};
use super::send::SealTime;
use super::{
    Core, MAX_AGE_SECS, MAX_FUTURE_SECS, OwnDevices, ReceiveOutcome, SEEN_RETENTION_SECS, admin,
    attachment_jobs, attachments, contacts, de_state, ephemeral, load_card, log, reactions, remove,
    removed, requests, rescue, ser_state, session_ad, session_id, sync,
};
use crate::contact::ContactCard;
use crate::content::{ExtContent, MessageRef, UNSEEN_CEILING_SECS, UnknownPolicy};
use crate::envelope::Recipient;
use crate::envelope::{self, Body, Envelope, SyncOp, Wire, parse_wire};
use crate::handshake::pqxdh::{self, InitialMessage, SessionSecrets};
use crate::handshake::ring::{load_ring, update_ring};
use crate::handshake::{PrekeySecrets, VersionedBundle};
use crate::identity::DeviceId;
use crate::identity::{
    DeviceKeys, DeviceList, DevicePublic, Fingerprint, RescueKeys, RootIdentity,
};
use crate::mailbox::{day_of, session_mailbox};
use crate::media::{HolderNode, MediaRef, attachment_preview};
use crate::packet::{ACK_GRACE_SECS, Kind, Packet, PacketId, ack};
use crate::ratchet::{RatchetMessage, RatchetState};
use crate::store::{Direction, MessageId, MessageInsert, MessageStatus, Queries, SessionRow};
use crate::transparency::{SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

// Quarantine reasons: fixed texts, never content nor key.
pub const R_UNREADABLE: &str = "unreadable content";
pub const R_UNEXPECTED: &str = "unexpected content for this mailbox";
pub const R_UNDECRYPTABLE: &str = "decryption impossible";
pub const R_UNKNOWN_SENDER: &str = "unknown sender";
pub const R_AMBIGUOUS_SENDER: &str = "ambiguous sender";
pub const R_HANDSHAKE: &str = "session opening impossible";
pub const R_BAD_CONTENT: &str = "authenticated but malformed content";
pub const R_ID_MISMATCH: &str = "inconsistent packet identifier";
pub const R_STALE: &str = "message too old or dated in the future";
pub const R_ID_REUSED: &str = "packet identifier already used";
pub const R_BLOCKED: &str = "blocked contact";
/// A sender the moderation bulletin excludes (anti-abuse spec §6.6).
pub const R_EXCLUDED: &str = "excluded identity";
/// An invite whose card does not list the device that sealed it.
pub const R_REQUEST_FORGED: &str = "contact request not signed by its sender";
/// A first packet held until its sender's contact request is resolved.
pub const R_PENDING_REQUEST: &str = "pending contact request";
/// An envelope whose frank does not verify for its sealing device and for
/// me (spec §4.2): never acked, no session written.
pub const R_FRANK: &str = "invalid frank";
/// A contact request whose card has no valid identity stamp (spec F3
/// §7.3): dropped, never acked, nothing kept.
pub const R_STAMP: &str = "contact request without a valid identity stamp";

/// Transport noted for a held packet opened by a replay (`requests::replay_held`).
pub(super) const REPLAY_TRANSPORT: &str = "replay";

/// The clocks of a receive. `check` dates the time-dependent checks
/// (accepted mailbox days, `check_envelope`, the ratchet), `write` what is
/// written (session, messages, log, acks). Equal for a packet received now;
/// a held packet replayed later is checked at its reception date, when it
/// was fresh (spec §7.3), and written at the real time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RxClock {
    pub check: u64,
    pub write: u64,
}

impl RxClock {
    /// A packet received at `now`.
    pub(super) fn live(now: u64) -> Self {
        RxClock {
            check: now,
            write: now,
        }
    }
}

/// Maximum number of sessions kept per remote device.
const MAX_SESSIONS_PER_DEVICE: usize = 2;

/// Output of a receive transaction. Nothing of the key packets is kept in
/// memory: a session opened by the packet consumed them in the database
/// (`commit_session`).
pub(super) type RxOut = ReceiveOutcome;

/// Where a responder session takes its key packet secrets from.
#[derive(Clone, Copy)]
pub(super) enum PrekeySource<'a> {
    /// The generation of my ring, read in the transaction, that the Initial
    /// names (`spk_id` and `pq_id` of one generation).
    Ring,
    /// Fixed secrets (my rescue keys), never consumed.
    Fixed(&'a PrekeySecrets),
    /// No key packet: the responder state kept with a held first packet
    /// when it arrived (spec §5.5).
    Held(&'a HeldResponder),
}

/// What a held first packet keeps of its handshake, run on arrival (spec
/// §5.5): the session secrets, and the responder ratchet with the DH step of
/// the packet's message done and its key set aside (`hold_first`). Neither
/// holds a key packet secret, so a held packet still opens once its
/// generation is destroyed. Nor does its replay need the ML-KEM key its
/// outer seal was opened with on arrival: the initial message read then is
/// kept too (`init`, wire bytes). Stored as postcard in the encrypted
/// database, as the session states are.
#[derive(Serialize, Deserialize)]
pub(super) struct HeldResponder {
    secrets: SessionSecrets,
    ratchet: RatchetState,
    init: Vec<u8>,
}

impl HeldResponder {
    pub(super) fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        postcard::to_allocvec(self)
            .map(Zeroizing::new)
            .map_err(|_| CoreError::Store("serialization".into()))
    }

    pub(super) fn decode(bytes: &[u8]) -> Result<Self> {
        postcard::from_bytes(bytes).map_err(|_| CoreError::Store("corrupted held state".into()))
    }

    /// The initial message the packet's outer seal held, read on arrival.
    pub(super) fn init(&self) -> Result<InitialMessage> {
        InitialMessage::decode(&self.init)
    }

    /// Opens `msg`, a later message of the held session (the card that
    /// follows a first packet, spec "Tailles"), sealed by `peer`: its
    /// plaintext, the held ratchet advanced past it. `None`, nothing
    /// changed, if it does not open.
    pub(super) fn open_next(
        &mut self,
        device: &DeviceKeys,
        peer: crate::identity::DeviceId,
        msg: &RatchetMessage,
        now: u64,
    ) -> Option<Zeroizing<Vec<u8>>> {
        let ad = session_ad(&self.secrets.ad, &peer, &device.public().id());
        if !self.ratchet.could_open(msg) {
            return None;
        }
        self.ratchet.decrypt(msg, &ad, now).ok().map(Zeroizing::new)
    }
}

/// Key packet that a new responder session used: its generation's ids, and
/// the one-time key to consume when the session is stored.
struct UsedPrekeys {
    spk_id: u32,
    pq_id: u32,
    opk_id: Option<u32>,
}

/// Session that authenticated the message.
struct Opened {
    row: SessionRow,
    ratchet: RatchetState,
    pt: Zeroizing<Vec<u8>>,
    /// Session opened by this packet, not yet stored.
    new_session: Option<UsedPrekeys>,
    first_contact: bool,
}

impl Core {
    /// Handles a packet received by `transport` (free text noted in the log).
    pub fn receive(
        &mut self,
        bytes: &[u8],
        transport: &str,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<ReceiveOutcome> {
        // Local state (not the packet content): a device awaiting
        // link has neither a device list nor contacts.
        self.ensure_linked()?;
        let Ok(packet) = Packet::decode(bytes) else {
            return Ok(ReceiveOutcome::NotForUs);
        };
        // A receipt's expiry is checked against the packet it acknowledges
        // (`receive_ack`): nodes keep it until the later of the two, plus
        // `ACK_GRACE_SECS`.
        if packet.kind == Kind::Message && u64::from(packet.expires_at) < now {
            return Ok(ReceiveOutcome::Expired);
        }
        match packet.kind {
            Kind::Ack => self.receive_ack(&packet, now, rng),
            Kind::Message => {
                let outcome = self.receive_message(&packet, transport, now, rng)?;
                if moves_root(&outcome) {
                    // A list may also remove this device: its root goes.
                    if matches!(
                        outcome,
                        ReceiveOutcome::Synced {
                            kind: SyncKind::Devices,
                            ..
                        }
                    ) {
                        self.reload_own_devices()?;
                    }
                    self.reload_root()?;
                }
                // Messages deleted on another of my devices (`SyncDelete`),
                // committed: the files of their attachments go now. A sweep
                // that fails is done again at the next `next_transfers`.
                if matches!(
                    outcome,
                    ReceiveOutcome::Synced {
                        kind: SyncKind::Delete,
                        ..
                    }
                ) {
                    let _ = self.sweep_attachment_files(now);
                }
                // A contact added by another of my devices (`SyncContact`), or
                // a known contact's card updated by its invite (spec §7.7):
                // what was held for it is replayed, each packet in its own
                // transaction, after this one (`replay_pending` needs the
                // committed contact and this device's state). Their outcomes
                // are not returned: the messages are in the conversation.
                if !matches!(outcome, ReceiveOutcome::Removed) && self.ensure_active().is_ok() {
                    requests::replay_for_contacts(self, now, rng);
                }
                Ok(outcome)
            }
        }
    }

    fn receive_ack(
        &mut self,
        packet: &Packet,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<ReceiveOutcome> {
        // Ack payload: exactly `acked.id(16) || secret(16)`.
        let Ok(payload) = <&[u8; 32]>::try_from(packet.payload.as_slice()) else {
            return Ok(ReceiveOutcome::NotForUs);
        };
        let mut acked = [0u8; 16];
        acked.copy_from_slice(&payload[..16]);
        let acked = PacketId(acked);
        let mut secret = [0u8; 16];
        secret.copy_from_slice(&payload[16..]);
        if !ack::verify(&acked, &secret) {
            return Ok(ReceiveOutcome::NotForUs);
        }
        let Core {
            store,
            device,
            log_limiter,
            ..
        } = self;
        let (outcome, transferred, change) = store.transaction(|tx| {
            // A delivery is always one of my sent packets: a
            // message for a contact, or a sync for one of my
            // devices (without a message row for `SyncContact`/`SyncDevices`).
            if !tx.is_my_packet(acked)? {
                // A superseded reaction packet (no delivery, no state):
                // received, it only leaves the send queue.
                reactions::drop_acked_superseded(tx, acked)?;
                return Ok((ReceiveOutcome::NotForUs, false, None));
            }
            // Nodes keep a receipt until `max(its expiry, the acknowledged
            // packet's) + ACK_GRACE_SECS`: so long it still proves the
            // delivery, even when the recipient's clock was behind and
            // gave the receipt an earlier expiry.
            let own = u64::from(packet.expires_at);
            let acked_expiry = delivery::acked_expiry(tx, acked)?.unwrap_or(own);
            if own.max(acked_expiry).saturating_add(ACK_GRACE_SECS) < now {
                return Ok((ReceiveOutcome::Expired, false, None));
            }
            if tx.delivery_acked(acked)? {
                // A replayed ack (identifier and expiry rewritten at
                // will): grouped in the log.
                log_limited(
                    tx,
                    log_limiter,
                    now,
                    Some(packet.id),
                    &TransparencyEvent::DuplicateIgnored {
                        packet_id: packet.id,
                    },
                )?;
                return Ok((ReceiveOutcome::Duplicate, false, None));
            }
            // The ack of one of my devices (`SyncSent` copy, `own`
            // delivery) does not make the message `Received`: only that of a
            // contact's device counts.
            delivery::note_contact_ack(tx, acked, now)?;
            let change = match tx.mark_delivered_by_packet(acked, now)? {
                Some(message_id) => {
                    delivery::recompute_message_status(tx, message_id)?;
                    delivery::change_of(tx, message_id)?
                }
                None => None,
            };
            // The ack of an invite: the invited person accepted it, or
            // already knew me (spec §6.2).
            // My other devices learn it from this one
            // (`requests::note_invite_acked`).
            if let Some(invited) = requests::invite_packet_fp(tx, acked)? {
                requests::note_invite_acked(tx, device, invited, now, rng)?;
            }
            requests::settle_invite_card(tx, acked, now)?;
            route::record(tx, acked, RouteStep::AckVerified, now, None)?;
            tx.outbox_remove(acked)?;
            // An acked request to be removed has left, whatever the transport saw.
            super::remove::note_left(tx, &[acked])?;
            log(
                tx,
                now,
                Some(acked),
                &TransparencyEvent::AckVerified { for_packet: acked },
            )?;
            // Ack of an admin transfer: the root leaves this device (and
            // `RemoveMe` follows after `transfer_and_leave`).
            let transferred = admin::on_ack(tx, device, acked, now, rng)?;
            Ok((
                ReceiveOutcome::AckReceived { packet_id: acked },
                transferred,
                change,
            ))
        })?;
        self.note_changes(change);
        if transferred {
            self.reload_root()?;
        }
        Ok(outcome)
    }

    fn receive_message(
        &mut self,
        packet: &Packet,
        transport: &str,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<ReceiveOutcome> {
        let my_fp = self.fingerprint();
        let Core {
            store,
            device,
            root,
            rescue,
            log_limiter,
            intro_memo,
            ..
        } = self;
        let me = device.public();
        let my_id = me.id();
        let days = accepted_days(now);
        // Absent only while awaiting the link (no receive then).
        let intro = super::intro::my_intro(store).ok();
        let to_intro = intro.is_some_and(|intro| {
            days.iter()
                .any(|d| intro_memo.get(&me, *d, &intro) == Some(packet.mailbox))
        });

        // The write lock from the start: the ring read here (a first packet)
        // cannot change before this transaction ends.
        store.immediate_transaction(|tx| -> Result<RxOut> {
            let matching: Vec<SessionRow> = tx
                .all_sessions()?
                .into_iter()
                .filter(|s| {
                    days.iter()
                        .any(|d| session_mailbox(&s.mailbox_secret, &my_id, *d) == packet.mailbox)
                })
                .collect();
            // My rescue device's introduction mailbox (spec §7.6), where the
            // root is: checked only for a packet in none of my other mailboxes.
            let rescue = if to_intro || !matching.is_empty() {
                None
            } else {
                rescue.as_ref().filter(|keys| {
                    let public = keys.device.public();
                    days.iter()
                        .any(|d| intro_memo.get_rescue(&public, *d) == Some(packet.mailbox))
                })
            };
            if !to_intro && matching.is_empty() && rescue.is_none() {
                return Ok(ReceiveOutcome::NotForUs);
            }
            let rx = Rx {
                limiter: log_limiter,
                device,
                root: root.as_ref(),
                my_fp: &my_fp,
                rescue,
            };
            rx_packet(
                tx,
                rx,
                packet,
                to_intro,
                matching,
                None,
                transport,
                RxClock::live(now),
                rng,
            )
        })
    }
}

/// This device's keys and log, for one receive.
pub(super) struct Rx<'a> {
    pub limiter: &'a mut LogLimiter,
    pub device: &'a DeviceKeys,
    pub root: Option<&'a RootIdentity>,
    pub my_fp: &'a Fingerprint,
    /// My rescue keys, when the packet is in my rescue device's
    /// introduction mailbox.
    pub rescue: Option<&'a RescueKeys>,
}

/// Whether `outcome` may have moved the root (and so the rescue keys
/// derived from it) to or from this device: a device list or admin sync,
/// or this device removed. The caller then reloads them (`reload_root`).
pub(super) fn moves_root(outcome: &ReceiveOutcome) -> bool {
    matches!(
        outcome,
        ReceiveOutcome::Synced {
            kind: SyncKind::Devices | SyncKind::Admin,
            ..
        } | ReceiveOutcome::Removed
    )
}

/// A packet for me (`to_intro`: it is in my introduction mailbox;
/// `matching`: the sessions whose mailbox it is in), in the receive
/// transaction: deduplicated, opened, then accepted or quarantined.
///
/// A held first packet replayed (`replay`: the responder state kept with it,
/// spec §7.3 and §5.5) comes here with `to_intro` and no session, past the
/// mailbox match: its sender is a contact by now, and a device no contact
/// lists is quarantined rather than held again. A new session starts from
/// that state, never from my key packets.
///
/// A packet in my rescue device's introduction mailbox (`me.rescue`) is
/// opened with the rescue keys instead (`rescue::rx_rescue`): no session is
/// written, nothing is acked.
#[allow(clippy::too_many_arguments)]
pub(super) fn rx_packet(
    tx: &impl Queries,
    me: Rx<'_>,
    packet: &Packet,
    to_intro: bool,
    mut matching: Vec<SessionRow>,
    replay: Option<&HeldResponder>,
    transport: &str,
    clock: RxClock,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let Rx {
        limiter,
        device,
        root,
        my_fp,
        rescue,
    } = me;
    let now = clock.write;
    let public = device.public();
    tx.purge_seen(now.saturating_sub(SEEN_RETENTION_SECS))?;
    // Verified without being recorded: only an authenticated packet is
    // marked seen, otherwise a fake packet carrying the same identifier
    // would make the original pass for a duplicate.
    if tx.is_seen(packet.id)? {
        log_limited(
            tx,
            limiter,
            now,
            Some(packet.id),
            &TransparencyEvent::DuplicateIgnored {
                packet_id: packet.id,
            },
        )?;
        return repeat_outcome(tx, packet.id);
    }
    if let Some(keys) = rescue {
        return rescue::rx_rescue(tx, limiter, device, keys, packet, my_fp, now, rng);
    }
    let opened = match parse_wire(&packet.payload) {
        Err(_) => Err(R_UNREADABLE),
        Ok(Wire::Initial {
            ek,
            kem_ct,
            sealed_init,
            msg,
        }) if to_intro => match match replay {
            // Its outer seal was opened on arrival, with a key that may be
            // destroyed by now (spec §5.5).
            Some(held) => held.init(),
            // My ML-KEM keys as read now, current then retired (spec §2).
            None => {
                let ring = load_ring(tx)?;
                envelope::open_initial(device, ring.kem_keys(), &ek, &kem_ct, &sealed_init)
            }
        } {
            Err(_) => Err(R_UNDECRYPTABLE),
            Ok(init) => match find_sender(tx, &init.ik, &init.sig, &public)? {
                Ok((contact_fp, peer)) => {
                    let source = replay.map_or(PrekeySource::Ring, PrekeySource::Held);
                    open_initial(tx, device, source, &init, contact_fp, &peer, &msg, clock)?
                }
                // A device no contact lists: maybe a contact request.
                Err(R_UNKNOWN_SENDER) if replay.is_none() => {
                    return requests::on_unknown_initial(
                        tx, limiter, device, packet, &init, &msg, my_fp, now,
                    );
                }
                Err(reason) => Err(reason),
            },
        },
        // In my introduction mailbox, a `Normal` follows a first packet in
        // its session (spec, "Tailles"): the card of an invite held until it
        // arrives, otherwise that of a contact whose first packet opened a
        // session here.
        Ok(Wire::Normal { msg }) if to_intro && replay.is_none() => {
            if let Some(out) =
                requests::on_intro_normal(tx, limiter, device, packet, &msg, my_fp, now, rng)?
            {
                return Ok(out);
            }
            let recent: Vec<SessionRow> = tx
                .all_sessions()?
                .into_iter()
                .filter(|s| s.created_at.saturating_add(MAX_AGE_SECS) >= now)
                .collect();
            open_normal(recent, &msg, clock.check)?
        }
        Ok(Wire::Normal { msg }) if !matching.is_empty() => {
            // Sessions that received most recently first.
            matching.sort_by_key(|s| core::cmp::Reverse((s.last_rx, s.created_at)));
            open_normal(matching, &msg, clock.check)?
        }
        Ok(_) => Err(R_UNEXPECTED),
    };
    match opened {
        Err(reason) => quarantine(tx, limiter, packet, now, reason),
        Ok(o) => {
            let from = o.row.contact_fp;
            let out = accept(
                tx, limiter, packet, o, device, root, my_fp, transport, clock, rng,
            )?;
            // The first authenticated packet of a contact (spec §7.2): it
            // gets my rescue certificate, once. Not for my own devices, nor
            // for a packet that was refused or already seen.
            let accepted = !matches!(
                out,
                ReceiveOutcome::Quarantined { .. }
                    | ReceiveOutcome::Duplicate
                    | ReceiveOutcome::DuplicateMessage
                    | ReceiveOutcome::Partial
                    | ReceiveOutcome::NotForUs
                    | ReceiveOutcome::Expired
            );
            if accepted && from != *my_fp {
                rescue::send_rescue_key_once(tx, device, from, now, rng)?;
            }
            Ok(out)
        }
    }
}

/// What a repeat of the received packet `packet_id` is: `DuplicateMessage`
/// when the message it carried (text, reply or update placeholder) is still
/// a row of the conversation, `Duplicate` otherwise (a reaction, a sync, a
/// card, content set aside, or a message deleted since).
fn repeat_outcome(q: &impl Queries, packet_id: PacketId) -> Result<ReceiveOutcome> {
    let shown = q
        .message_by_packet(packet_id)?
        .is_some_and(|m| m.direction == Direction::In);
    Ok(if shown {
        ReceiveOutcome::DuplicateMessage
    } else {
        ReceiveOutcome::Duplicate
    })
}

/// Days for which a mailbox (session or introduction) is accepted at
/// receive time: the whole freshness window, from the day of `now - MAX_AGE_SECS`
/// to the day after `now`. A packet's mailbox is fixed at the day of its
/// sealing; a packet delivered late (sealed offline, deposited within its
/// lifetime) must remain readable. `watched_mailboxes` (poll) covers
/// `MAX_POLL_BACK_DAYS` back to the next day, a superset of this window.
pub(super) fn accepted_days(now: u64) -> Vec<u32> {
    let first = day_of(now.saturating_sub(MAX_AGE_SECS));
    let last = day_of(now).saturating_add(1);
    (first..=last).collect()
}

/// Copy of fixed key-packet secrets (round trip through the stored form):
/// `respond` modifies it, and the original never changes.
fn copy_prekeys(p: &PrekeySecrets) -> Result<PrekeySecrets> {
    let bytes = Zeroizing::new(
        postcard::to_allocvec(p).map_err(|_| CoreError::Store("serialization".into()))?,
    );
    postcard::from_bytes(&bytes).map_err(|_| CoreError::Store("serialization".into()))
}

/// Device of a known contact, or one of my other devices (returned with
/// my own fingerprint), that is the device `(sig, dh)` an Initial names
/// (spec B4: never its X25519 key alone, which any card may list). This
/// device (`me`) is never a sender.
///
/// Requires a unique match: if two contacts (or a contact and one of
/// my devices) claimed the same device (`add_contact` and
/// `claimed_by_other` forbid it), the sender would be ambiguous and the packet
/// refused rather than attributed to the first one found.
fn find_sender(
    q: &impl Queries,
    dh: &[u8; 32],
    sig: &[u8; 32],
    me: &DevicePublic,
) -> Result<core::result::Result<(Fingerprint, DevicePublic), &'static str>> {
    let named = |d: &DevicePublic| d.dh == *dh && d.sig == *sig;
    let mut found = None;
    if let Some(own) = OwnDevices::read(q)? {
        let my_fp = own.list.root.fingerprint();
        for (d, _) in own.others(me).into_iter().filter(|(d, _)| named(d)) {
            if found.is_some() {
                return Ok(Err(R_AMBIGUOUS_SENDER));
            }
            found = Some((my_fp, d));
        }
    }
    for row in q.list_contacts()? {
        let card = load_card(&row.card)?;
        for c in card.devices.certs.iter().filter(|c| named(&c.device)) {
            if found.is_some() {
                return Ok(Err(R_AMBIGUOUS_SENDER));
            }
            found = Some((row.fp, c.device));
        }
    }
    Ok(found.ok_or(R_UNKNOWN_SENDER))
}

/// `Wire::Initial` from `peer`, a device of `contact_fp` (a contact, or my
/// own fingerprint for my other devices) found by `find_sender`: decrypts in
/// the existing session (Initial resent) or in a new responder session
/// started from `source`. Nothing is written here. A device no contact
/// lists goes to `requests::on_unknown_initial` instead.
#[allow(clippy::too_many_arguments)]
fn open_initial(
    q: &impl Queries,
    device: &DeviceKeys,
    source: PrekeySource<'_>,
    init: &InitialMessage,
    contact_fp: Fingerprint,
    peer: &DevicePublic,
    msg: &RatchetMessage,
    clock: RxClock,
) -> Result<core::result::Result<Opened, &'static str>> {
    // The device the Initial names must be the device found
    // (`find_sender` matches both keys; kept as a guard).
    if init.sig != peer.sig || init.ik != peer.dh {
        return Ok(Err(R_HANDSHAKE));
    }
    let peer_id = peer.id();
    let sid = session_id(&init.ek);
    if let Some(row) = q
        .sessions_for(contact_fp, peer_id)?
        .into_iter()
        .find(|s| s.session_id == sid)
    {
        // Unreadable row: refusal, without error or new session (reopening
        // the session from a replayable Initial is not a repair).
        let Ok(mut ratchet) = de_state(&row.state) else {
            return Ok(Err(R_UNDECRYPTABLE));
        };
        if !ratchet.could_open(msg) {
            return Ok(Err(R_UNDECRYPTABLE));
        }
        return Ok(match ratchet.decrypt(msg, &row.ad, clock.check) {
            Ok(pt) => Ok(Opened {
                row,
                ratchet,
                pt: Zeroizing::new(pt),
                new_session: None,
                first_contact: true,
            }),
            Err(_) => Err(R_UNDECRYPTABLE),
        });
    }
    open_new_session(
        q, device, source, init, contact_fp, peer_id, sid, msg, clock,
    )
}

/// Trial opening of a first packet from `peer`, a device no contact lists
/// (as its Initial names it): a responder session on the key-packet secrets
/// of `prekeys` as read now, then the envelope and its checks
/// (`check_envelope`). Nothing is written and nothing is marked seen: the
/// session and the secrets read are dropped. Authenticated: the envelope,
/// and the responder state to keep if the packet is held (`HeldResponder`).
/// Refusal (`respond` failing included): `Ok(Err(reason))`.
#[allow(clippy::too_many_arguments)]
pub(super) fn trial_open(
    q: &impl Queries,
    device: &DeviceKeys,
    prekeys: PrekeySource<'_>,
    packet: &Packet,
    init: &InitialMessage,
    peer: &DevicePublic,
    msg: &RatchetMessage,
    my_fp: &Fingerprint,
    now: u64,
) -> Result<core::result::Result<(Envelope, HeldResponder), &'static str>> {
    // The sender's fingerprint is not known yet: the row, dropped, gets none.
    let unknown = Fingerprint([0; 32]);
    let sid = session_id(&init.ek);
    let clock = RxClock::live(now);
    let (secrets, ratchet) = match responder_start(q, device, prekeys, init)? {
        Ok(start) => start,
        Err(reason) => return Ok(Err(reason)),
    };
    let mut held = ratchet.clone();
    if held.hold_first(msg, now).is_err() {
        return Ok(Err(R_UNDECRYPTABLE));
    }
    let o = match open_responder(
        device,
        &secrets,
        ratchet,
        init,
        unknown,
        peer.id(),
        sid,
        msg,
        clock,
    ) {
        Ok(o) => o,
        Err(reason) => return Ok(Err(reason)),
    };
    let Ok(env) = envelope::decode(&o.pt) else {
        return Ok(Err(R_BAD_CONTENT));
    };
    let me = Recipient {
        to: my_fp,
        device: device.public().id(),
        own: false,
    };
    if let Err(reason) = check_envelope(q, packet, &env, now, peer, me)? {
        return Ok(Err(reason));
    }
    let held = HeldResponder {
        secrets,
        ratchet: held,
        init: init.encode()?,
    };
    Ok(Ok((env, held)))
}

/// Start of a responder session: the session secrets and the ratchet. From
/// my ring (read in `q`): `respond` on the generation, current or retired,
/// whose `spk_id` and `pq_id` the Initial names, its signed key starting
/// the ratchet; none: `R_HANDSHAKE`. From fixed secrets: the same on a
/// copy. From a held state: that state, no key packet involved.
fn responder_start(
    q: &impl Queries,
    device: &DeviceKeys,
    prekeys: PrekeySource<'_>,
    init: &InitialMessage,
) -> Result<core::result::Result<(SessionSecrets, RatchetState), &'static str>> {
    let mut ring;
    let mut fixed;
    let pk = match prekeys {
        PrekeySource::Ring => {
            ring = load_ring(q)?;
            match ring.find_mut(init.spk_id, init.pq_id) {
                Some(pk) => pk,
                None => return Ok(Err(R_HANDSHAKE)),
            }
        }
        PrekeySource::Fixed(p) => {
            fixed = copy_prekeys(p)?;
            &mut fixed
        }
        PrekeySource::Held(h) => return Ok(Ok((h.secrets.clone(), h.ratchet.clone()))),
    };
    let Ok(secrets) = pqxdh::respond(device, pk, init) else {
        return Ok(Err(R_HANDSHAKE));
    };
    let ratchet = RatchetState::init_responder(&secrets.sk, pk.spk());
    Ok(Ok((secrets, ratchet)))
}

/// New responder session, nothing written (`responder_start`, then the
/// message). A one-time key it uses is consumed only when the session is
/// stored (`commit_session`).
#[allow(clippy::too_many_arguments)]
fn open_new_session(
    q: &impl Queries,
    device: &DeviceKeys,
    prekeys: PrekeySource<'_>,
    init: &InitialMessage,
    contact_fp: Fingerprint,
    peer_id: crate::identity::DeviceId,
    sid: [u8; 16],
    msg: &RatchetMessage,
    clock: RxClock,
) -> Result<core::result::Result<Opened, &'static str>> {
    let (secrets, ratchet) = match responder_start(q, device, prekeys, init)? {
        Ok(start) => start,
        Err(reason) => return Ok(Err(reason)),
    };
    Ok(open_responder(
        device, &secrets, ratchet, init, contact_fp, peer_id, sid, msg, clock,
    ))
}

/// Decrypts `msg` in the responder session `secrets` and `ratchet` start.
#[allow(clippy::too_many_arguments)]
fn open_responder(
    device: &DeviceKeys,
    secrets: &SessionSecrets,
    mut ratchet: RatchetState,
    init: &InitialMessage,
    contact_fp: Fingerprint,
    peer_id: crate::identity::DeviceId,
    sid: [u8; 16],
    msg: &RatchetMessage,
    clock: RxClock,
) -> core::result::Result<Opened, &'static str> {
    let ad = session_ad(&secrets.ad, &peer_id, &device.public().id());
    if !ratchet.could_open(msg) {
        return Err(R_UNDECRYPTABLE);
    }
    let Ok(pt) = ratchet.decrypt(msg, &ad, clock.check) else {
        return Err(R_UNDECRYPTABLE);
    };
    let row = SessionRow {
        contact_device: peer_id,
        contact_fp,
        session_id: sid,
        state: Vec::new(),
        mailbox_secret: secrets.mailbox_secret,
        ad,
        pending_initial: None,
        last_rx: clock.write,
        created_at: clock.write,
    };
    Ok(Opened {
        row,
        ratchet,
        pt: Zeroizing::new(pt),
        new_session: Some(UsedPrekeys {
            spk_id: init.spk_id,
            pq_id: init.pq_id,
            opk_id: init.opk_id,
        }),
        first_contact: true,
    })
}

/// `Wire::Normal`: tries each session with a matching candidate mailbox.
fn open_normal(
    candidates: Vec<SessionRow>,
    msg: &RatchetMessage,
    now: u64,
) -> Result<core::result::Result<Opened, &'static str>> {
    for row in candidates {
        // An unreadable row is ignored (as in `sweep_skipped`).
        let Ok(mut ratchet) = de_state(&row.state) else {
            continue;
        };
        if !ratchet.could_open(msg) {
            continue;
        }
        if let Ok(pt) = ratchet.decrypt(msg, &row.ad, now) {
            return Ok(Ok(Opened {
                row,
                ratchet,
                pt: Zeroizing::new(pt),
                new_session: None,
                first_contact: false,
            }));
        }
    }
    Ok(Err(R_UNDECRYPTABLE))
}

/// Refusal without decryption: no session state changes. In the log,
/// grouped by reason (noise toward my introduction mailbox is free).
pub(super) fn quarantine(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    now: u64,
    reason: &'static str,
) -> Result<RxOut> {
    log_limited(
        q,
        limiter,
        now,
        Some(packet.id),
        &TransparencyEvent::DecryptFailed {
            packet_id: packet.id,
            reason: reason.to_owned(),
        },
    )?;
    Ok(ReceiveOutcome::Quarantined {
        reason: reason.to_owned(),
    })
}

/// Message authenticated by a session: verifies the content, then records.
///
/// Message identifier: the envelope's, bound to the sender's
/// fingerprint (`MessageId::incoming`). The same message received a second
/// time (resend, new packet) is not reinserted: `Duplicate`, but the
/// session advances and the ack of this new packet is still emitted
/// (queued for sending), so that the sender stops resending it.
///
/// A text is accepted only from a contact, a synchronization only from one of
/// my devices (`accept_sync`).
#[allow(clippy::too_many_arguments)]
fn accept(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    device: &DeviceKeys,
    admin: Option<&RootIdentity>,
    my_fp: &Fingerprint,
    transport: &str,
    clock: RxClock,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    // Only `check_envelope` is dated at `check`: what follows is written.
    let now = clock.write;
    let env = match envelope::decode(&o.pt) {
        // No authenticated ack secret: nothing to mark as seen.
        Err(_) => return reject_authenticated(q, limiter, packet, o, now, R_BAD_CONTENT, None),
        Ok(env) => env,
    };
    // Only the identifier derived from the authenticated content is marked seen, never
    // the plaintext header identifier (which a relay can rewrite).
    let authenticated_id = ack::packet_id_for(&env.ack_secret);
    // The device that sealed it, as my list or the contact's card names it:
    // a device neither names any more cannot prove what it sent.
    let Some(sealer) = sealing_device(q, &o.row, my_fp, &device.public())? else {
        let reason = if o.row.contact_fp == *my_fp {
            sync::R_NOT_MINE
        } else {
            R_FRANK
        };
        return reject_unproven(q, limiter, packet, now, authenticated_id, reason);
    };
    let me = Recipient {
        to: my_fp,
        device: device.public().id(),
        own: o.row.contact_fp == *my_fp,
    };
    match check_envelope(q, packet, &env, clock.check, &sealer, me)? {
        Ok(()) => {}
        // Before any effect: no session written, no ack (spec §4.2).
        Err(R_FRANK) => {
            return reject_unproven(q, limiter, packet, now, authenticated_id, R_FRANK);
        }
        Err(reason) => {
            let id = Some(authenticated_id);
            return reject_authenticated(q, limiter, packet, o, now, reason, id);
        }
    }
    let from_me = o.row.contact_fp == *my_fp;
    let text = match (&env.body, from_me) {
        // My own card relayed by a contact that dropped this device.
        (Body::CardUpdate(card), false) if card.devices.root.fingerprint() == *my_fp => {
            return accept_own_card(q, limiter, packet, o, &env, card, device, now, rng);
        }
        (Body::CardUpdate(card), false) => {
            return accept_card_update(q, limiter, packet, o, &env, card, device, now, rng);
        }
        // My own card circulates through `SyncDevices`, never through `CardUpdate`.
        (Body::CardUpdate(_), true) => {
            let id = Some(authenticated_id);
            return reject_authenticated(q, limiter, packet, o, now, R_UNEXPECTED, id);
        }
        // A blocked or excluded contact's text: dropped like a refused
        // packet (ratchet kept, marked seen, no ack), so its sender sees it
        // undelivered.
        (Body::Text(t), false) => {
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                let id = Some(authenticated_id);
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            t.clone()
        }
        // My devices do not exchange texts with each other: a text coming from me
        // is unexpected (copies go through `SyncSent`).
        (Body::Text(_), true) => {
            let id = Some(authenticated_id);
            return reject_authenticated(q, limiter, packet, o, now, R_UNEXPECTED, id);
        }
        // Extensible contents: replies, ephemeral messages and reactions,
        // and kinds this version does not know (`accept_ext`).
        (
            Body::Ext {
                kind,
                unknown,
                data,
            },
            _,
        ) => {
            let ext = Ext {
                kind: *kind,
                unknown: *unknown,
                data,
            };
            return accept_ext(
                q, limiter, packet, o, &env, &ext, from_me, device, admin, my_fp, transport, now,
                rng,
            );
        }
        (_, false) => {
            let id = Some(authenticated_id);
            return reject_authenticated(q, limiter, packet, o, now, sync::R_NOT_MINE, id);
        }
        (_, true) => {
            return accept_sync(q, limiter, packet, o, &env, device, admin, my_fp, now, rng);
        }
    };
    record_message(
        q,
        limiter,
        packet,
        o,
        &device.public().id(),
        &env,
        text,
        None,
        None,
        None,
        &[],
        transport,
        now,
        rng,
    )
}

/// A text (or a reply, `reply_ref`, or an ephemeral, `ttl_secs`, or a GIF,
/// `gif` with an empty `text`, or attachments with their caption as
/// `text`) from a contact, once accepted: session written, message
/// recorded with its attachment rows
/// (`attachments::record_received_attachments`), ack emitted. An ephemeral
/// is not seen yet: it is erased `UNSEEN_CEILING_SECS` after `now` unless
/// one of my devices shows it first. A GIF's outcome text is
/// [`MediaRef::preview`], what its notification shows; attachments keep
/// their caption as text (possibly empty) and give their kind and count
/// (`attachment_preview`), which the app words in its language.
#[allow(clippy::too_many_arguments)]
fn record_message(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    me: &DeviceId,
    env: &Envelope,
    text: String,
    reply_ref: Option<MessageRef>,
    ttl_secs: Option<u32>,
    media: Option<MediaRef>,
    attachments: &[MediaRef],
    transport: &str,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let (row, first_contact) = commit_session(q, o, now)?;
    // Any message from the contact answers my invite (spec §6.2).
    requests::set_invite_accepted(q, row.contact_fp, now)?;
    // Before `insert_message` (unique packet identifier).
    q.mark_seen(packet.id, now)?;
    let message_id = MessageId::incoming(&row.contact_fp, &env.message_id);
    // A message already received once (`inbound`, never purged) stays as
    // it is: a resend or a retry of it, even one I deleted since, is a
    // duplicate.
    let preview = media.as_ref().map(MediaRef::preview);
    let inserted = !q.inbound_has_message(message_id)?
        && q.insert_message_row(&MessageInsert {
            contact_fp: row.contact_fp,
            direction: Direction::In,
            body: text.clone(),
            status: MessageStatus::Received,
            at: now,
            message_id,
            wire_id: Some(env.message_id),
            reply_to: reply_ref.map(|r| r.resolve(false, &row.contact_fp)),
            reply_ref,
            placeholder: false,
            ttl_secs,
            seen_at: None,
            expire_at: ttl_secs.map(|_| now.saturating_add(UNSEEN_CEILING_SECS)),
            media,
        })?;
    if inserted {
        // What a report proves later (anti-abuse spec §4.2).
        proofs::record(q, message_id, row.contact_fp, row.contact_device, me, env)?;
    }
    if inserted && !attachments.is_empty() {
        let message_row = attachments::message_row(q, message_id)?;
        attachments::record_received_attachments(q, message_row, row.contact_fp, attachments, now)?;
    }
    // Packet → message: found again through the emitted ack (`delete_contact`).
    q.record_inbound(packet.id, message_id, row.contact_fp)?;
    route::record(q, packet.id, RouteStep::Opened, now, None)?;
    if inserted {
        log(
            q,
            now,
            Some(packet.id),
            &TransparencyEvent::PacketOpened {
                packet_id: packet.id,
                sender: row.contact_fp,
                transport: transport.to_owned(),
                first_contact,
            },
        )?;
    } else {
        log_limited(
            q,
            limiter,
            now,
            Some(packet.id),
            &TransparencyEvent::DuplicateIgnored {
                packet_id: packet.id,
            },
        )?;
    }
    let ack = emit_ack(q, packet, env, now, rng)?;
    let alias = Core::alias_in(q, row.contact_fp)?;
    if !inserted {
        return repeat_outcome(q, packet.id);
    }
    // An ephemeral born due (an earlier "seen" from another of my devices,
    // `pending_seen`, already ran out): never openable, so never notified.
    // Erased and tombstoned at once, as the sweep would; acked all the same.
    if ttl_secs.is_some() && ephemeral::erase_if_due(q, message_id, now)? {
        return Ok(ReceiveOutcome::Ignored);
    }
    Ok(ReceiveOutcome::Message {
        from: row.contact_fp,
        alias,
        text: preview.map_or(text, str::to_owned),
        ack,
        ephemeral: ttl_secs.is_some(),
        attachments: attachment_preview(attachments),
    })
}

/// The content of a `Body::Ext`, as received.
struct Ext<'a> {
    kind: u16,
    unknown: UnknownPolicy,
    data: &'a [u8],
}

/// `Body::Ext` authenticated by a session. Sender x kind:
///
/// | Sender | `Reply` / `Message` / `Reaction` / `Gif` / `Attachments` | `SyncReply` / `SyncMessage` / `SyncReaction` / `SyncDelete` / `SyncSeen` / `SyncInvite` / `SyncInviteState` / `SyncRefused` / `SyncGif` / `SyncGifSettings` / `SyncAttachments` | Unknown |
/// |---|---|---|---|
/// | A contact | accepted | `R_NOT_MINE` | `unknown` policy |
/// | One of my devices | `R_UNEXPECTED` | the sync path | `unknown` policy |
///
/// Every `Ext` from my own fingerprint first requires the sending device to
/// be in my current list. A `Reply`, a `Message`, a `Gif` or `Attachments`
/// is recorded like a text (dropped likewise from a blocked contact), a
/// `Reaction` applied as the contact's (`accept_reaction`); `SyncReply`,
/// `SyncMessage`, `SyncReaction`, `SyncDelete`, `SyncSeen`, `SyncInvite`,
/// `SyncInviteState`, `SyncRefused`, `SyncGif`, `SyncGifSettings`, `SyncAttachments`,
/// `SyncRescue` and `SyncBackup` go through the sync path (`accept_sync`).
/// A contact's `RescueKey` is stored if its root attests it
/// (`rescue::on_rescue_key`) and acked; from one of my devices it is
/// `R_UNEXPECTED`. An `AttachmentReceived`, from a contact or one of my
/// devices, is applied (`accept_attachment_note`) and acked; so are a
/// contact's `AttachmentAsk` and `AttachmentRenewed` (from one of my
/// devices they are `R_UNEXPECTED`).
/// An unknown kind is acknowledged like a message (the sender stops
/// resending it) and, per its `unknown` policy, ignored or shown as a
/// placeholder asking for an update (never for my own devices: they would
/// show it twice).
#[allow(clippy::too_many_arguments)]
fn accept_ext(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    env: &Envelope,
    ext: &Ext<'_>,
    from_me: bool,
    device: &DeviceKeys,
    admin: Option<&RootIdentity>,
    my_fp: &Fingerprint,
    transport: &str,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let id = Some(ack::packet_id_for(&env.ack_secret));
    if from_me && !sync::sender_is_listed(q, o.row.contact_device)? {
        return reject_authenticated(q, limiter, packet, o, now, sync::R_NOT_MINE, id);
    }
    let content = match ExtContent::decode(ext.kind, ext.data) {
        Ok(content) => content,
        Err(_) => return reject_authenticated(q, limiter, packet, o, now, R_BAD_CONTENT, id),
    };
    // Nothing to read (spec, "Tailles"): taken in as an unknown kind,
    // session opened and acked, nothing shown.
    let Some(content) = content.filter(|c| *c != ExtContent::Padding) else {
        return accept_unknown(
            q,
            limiter,
            packet,
            o,
            &device.public().id(),
            env,
            ext,
            from_me,
            now,
            rng,
        );
    };
    let reason = match (content, from_me) {
        (ExtContent::Reply { text, reply_to }, false) => {
            // Blocked: dropped like a text (ratchet kept, no ack).
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            return record_message(
                q,
                limiter,
                packet,
                o,
                &device.public().id(),
                env,
                text,
                Some(reply_to),
                None,
                None,
                &[],
                transport,
                now,
                rng,
            );
        }
        (
            ExtContent::Message {
                text,
                reply_to,
                ttl_secs,
            },
            false,
        ) => {
            // Blocked: dropped like a text (ratchet kept, no ack).
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            return record_message(
                q,
                limiter,
                packet,
                o,
                &device.public().id(),
                env,
                text,
                reply_to,
                ttl_secs,
                None,
                &[],
                transport,
                now,
                rng,
            );
        }
        (
            ExtContent::Media {
                media,
                reply_to,
                ttl_secs,
            },
            false,
        ) => {
            // Blocked: dropped like a text (ratchet kept, no ack).
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            return record_message(
                q,
                limiter,
                packet,
                o,
                &device.public().id(),
                env,
                String::new(),
                reply_to,
                ttl_secs,
                Some(media),
                &[],
                transport,
                now,
                rng,
            );
        }
        (
            ExtContent::Attachments {
                items,
                caption,
                reply_to,
                ttl_secs,
            },
            false,
        ) => {
            // Blocked: dropped like a text (ratchet kept, no ack).
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            return record_message(
                q,
                limiter,
                packet,
                o,
                &device.public().id(),
                env,
                caption,
                reply_to,
                ttl_secs,
                None,
                &items,
                transport,
                now,
                rng,
            );
        }
        (ExtContent::Reaction { target, emojis }, false) => {
            // Blocked: dropped like a text (ratchet kept, no ack).
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            return accept_reaction(
                q, limiter, packet, o, env, target, emojis, transport, now, rng,
            );
        }
        // An invite from a contact: a known kind without effect (spec
        // §7.6). A held invite replayed after acceptance opens its session here.
        (ExtContent::ContactRequest { .. } | ExtContent::ContactRequestCard { .. }, false) => {
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            return accept_answer(q, limiter, packet, o, env, &[], transport, now, rng);
        }
        // The contact accepted my invite (spec §6.2): the messages it lists
        // were replayed there, whatever their state here. Only from a
        // contact: from one of my devices it falls to `R_UNEXPECTED`.
        (ExtContent::RequestAccepted { replayed }, false) => {
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            return accept_answer(q, limiter, packet, o, env, &replayed, transport, now, rng);
        }
        // A contact's rescue certificate (spec §7.2): kept if its root
        // attests it, refused (and logged) otherwise. Authenticated either
        // way: acked like any content from a contact. From one of my
        // devices it falls to `R_UNEXPECTED`: rescue keys never travel there.
        (ExtContent::RescueKey { cert }, false) => {
            if let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
            rescue::on_rescue_key(q, o.row.contact_fp, cert, now)?;
            return accept_answer(q, limiter, packet, o, env, &[], transport, now, rng);
        }
        // A device downloaded one of my attachments (a contact's, or one
        // of mine for the synced copy).
        (ExtContent::AttachmentReceived { ids }, from_me) => {
            let note = AttachmentNote::Received(ids);
            return accept_attachment_note(q, limiter, packet, o, env, note, from_me, now, rng);
        }
        // A contact asks again for an attachment I sent it.
        (ExtContent::AttachmentAsk { id }, false) => {
            let note = AttachmentNote::Ask(id);
            return accept_attachment_note(q, limiter, packet, o, env, note, false, now, rng);
        }
        // A contact uploaded again an attachment it sent me.
        (
            ExtContent::AttachmentRenewed {
                id,
                holders,
                expires_at,
            },
            false,
        ) => {
            let note = AttachmentNote::Renewed {
                id,
                holders,
                expires_at,
            };
            return accept_attachment_note(q, limiter, packet, o, env, note, false, now, rng);
        }
        // A contact device's new key bundle (spec §5.6).
        (ExtContent::BundleUpdate { bundle }, false) => {
            return accept_bundle_update(q, limiter, packet, o, env, &bundle, device, now, rng);
        }
        (
            ExtContent::SyncReply { .. }
            | ExtContent::SyncMessage { .. }
            | ExtContent::SyncReaction { .. }
            | ExtContent::SyncDelete { .. }
            | ExtContent::SyncSeen { .. }
            | ExtContent::SyncInvite { .. }
            | ExtContent::SyncInviteState { .. }
            | ExtContent::SyncRefused { .. }
            | ExtContent::SyncMedia { .. }
            | ExtContent::SyncMediaSettings { .. }
            | ExtContent::SyncAttachments { .. }
            | ExtContent::SyncRescue { .. }
            | ExtContent::SyncBackup(_)
            | ExtContent::BundleUpdate { .. },
            true,
        ) => {
            return accept_sync(q, limiter, packet, o, env, device, admin, my_fp, now, rng);
        }
        (
            ExtContent::SyncReply { .. }
            | ExtContent::SyncMessage { .. }
            | ExtContent::SyncReaction { .. }
            | ExtContent::SyncDelete { .. }
            | ExtContent::SyncSeen { .. }
            | ExtContent::SyncInvite { .. }
            | ExtContent::SyncInviteState { .. }
            | ExtContent::SyncRefused { .. }
            | ExtContent::SyncMedia { .. }
            | ExtContent::SyncMediaSettings { .. }
            | ExtContent::SyncAttachments { .. }
            | ExtContent::SyncRescue { .. }
            | ExtContent::SyncBackup(_),
            false,
        ) => sync::R_NOT_MINE,
        _ => R_UNEXPECTED,
    };
    reject_authenticated(q, limiter, packet, o, now, reason, id)
}

/// A contact's `Reaction`, once accepted: session written, packet marked
/// seen, the set applied as the contact's (`reactions::apply`), ack emitted.
/// Deduplicated by envelope identifier (`inbound`), like a text. A target
/// deleted here or of another conversation is ignored: nothing written,
/// acked, `Ignored` (nothing to notify).
#[allow(clippy::too_many_arguments)]
fn accept_reaction(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    env: &Envelope,
    target: MessageRef,
    emojis: Vec<String>,
    transport: &str,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let (row, first_contact) = commit_session(q, o, now)?;
    q.mark_seen(packet.id, now)?;
    let from = row.contact_fp;
    requests::set_invite_accepted(q, from, now)?;
    let received = MessageId::incoming(&from, &env.message_id);
    let already = q.inbound_has_message(received)?;
    q.record_inbound(packet.id, received, from)?;
    route::record(q, packet.id, RouteStep::Opened, now, None)?;
    if already {
        log_limited(
            q,
            limiter,
            now,
            Some(packet.id),
            &TransparencyEvent::DuplicateIgnored {
                packet_id: packet.id,
            },
        )?;
        emit_ack(q, packet, env, now, rng)?;
        return Ok(ReceiveOutcome::Duplicate);
    }
    log(
        q,
        now,
        Some(packet.id),
        &TransparencyEvent::PacketOpened {
            packet_id: packet.id,
            sender: from,
            transport: transport.to_owned(),
            first_contact,
        },
    )?;
    let target = target.resolve(false, &from);
    let applied = reactions::apply(q, from, from.0, target, emojis, env.sent_at, env.message_id)?;
    emit_ack(q, packet, env, now, rng)?;
    let Some(added) = applied else {
        return Ok(ReceiveOutcome::Ignored);
    };
    let alias = Core::alias_in(q, from)?;
    Ok(ReceiveOutcome::Reaction {
        from,
        alias,
        target,
        added,
    })
}

/// An invite (`ContactRequest`) or a `RequestAccepted` from a contact:
/// session written, packet marked seen, my invite to it marked accepted,
/// acked, `Ignored`. An invite's card is not applied: a contact's card
/// changes only by `CardUpdate` (a newer one from an unlisted device was
/// applied before the replay, `requests::on_unknown_initial`). The
/// `replayed` messages of a `RequestAccepted` become `Received`
/// (`delivery::mark_replayed`).
#[allow(clippy::too_many_arguments)]
fn accept_answer(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    env: &Envelope,
    replayed: &[MessageId],
    transport: &str,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let device = o.row.contact_device;
    let (row, first_contact) = commit_session(q, o, now)?;
    q.mark_seen(packet.id, now)?;
    let from = row.contact_fp;
    requests::set_invite_accepted(q, from, now)?;
    delivery::mark_replayed(q, from, device, replayed, now)?;
    let received = MessageId::incoming(&from, &env.message_id);
    let already = q.inbound_has_message(received)?;
    q.record_inbound(packet.id, received, from)?;
    route::record(q, packet.id, RouteStep::Opened, now, None)?;
    let outcome = if already {
        log_limited(
            q,
            limiter,
            now,
            Some(packet.id),
            &TransparencyEvent::DuplicateIgnored {
                packet_id: packet.id,
            },
        )?;
        ReceiveOutcome::Duplicate
    } else {
        log(
            q,
            now,
            Some(packet.id),
            &TransparencyEvent::PacketOpened {
                packet_id: packet.id,
                sender: from,
                transport: transport.to_owned(),
                first_contact,
            },
        )?;
        ReceiveOutcome::Ignored
    };
    emit_ack(q, packet, env, now, rng)?;
    Ok(outcome)
}

/// An attachment content without a bubble (`accept_attachment_note`).
enum AttachmentNote {
    /// `AttachmentReceived`: a contact's device, or one of mine.
    Received(Vec<[u8; 16]>),
    /// `AttachmentAsk`: a contact's.
    Ask([u8; 16]),
    /// `AttachmentRenewed`: a contact's.
    Renewed {
        id: [u8; 16],
        holders: Vec<HolderNode>,
        expires_at: u64,
    },
}

/// An attachment content without a bubble (`AttachmentNote`): session
/// written, packet marked seen, deduplicated by envelope identifier
/// (`inbound`), applied, acked, `Ignored`: an `AttachmentReceived` records
/// its confirmations (`attachment_jobs::record_confirmations`: only pairs
/// of wire id and sending device expected here count), an
/// `AttachmentAsk` its ask (`attachment_jobs::record_ask`: only from a
/// recipient, within the limits), an `AttachmentRenewed` the new holders
/// and expiry of the attachment that contact sent me
/// (`attachment_jobs::apply_renewal`). Nothing is logged for it beyond its
/// ack, whether it counted or not (a duplicate is logged like any). A
/// blocked contact's is dropped like its texts.
#[allow(clippy::too_many_arguments)]
fn accept_attachment_note(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    env: &Envelope,
    note: AttachmentNote,
    from_me: bool,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    if !from_me && let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
        let id = Some(ack::packet_id_for(&env.ack_secret));
        return reject_authenticated(q, limiter, packet, o, now, reason, id);
    }
    let device = o.row.contact_device;
    let (row, _) = commit_session(q, o, now)?;
    q.mark_seen(packet.id, now)?;
    // For my own devices `row.contact_fp` is my fingerprint, as in `accept_sync`.
    let from = row.contact_fp;
    let received = MessageId::incoming(&from, &env.message_id);
    let already = q.inbound_has_message(received)?;
    q.record_inbound(packet.id, received, from)?;
    route::record(q, packet.id, RouteStep::Opened, now, None)?;
    if already {
        log_limited(
            q,
            limiter,
            now,
            Some(packet.id),
            &TransparencyEvent::DuplicateIgnored {
                packet_id: packet.id,
            },
        )?;
        emit_ack(q, packet, env, now, rng)?;
        return Ok(ReceiveOutcome::Duplicate);
    }
    match note {
        AttachmentNote::Received(ids) => {
            attachment_jobs::record_confirmations(q, from, device, &ids, now)?;
        }
        AttachmentNote::Ask(id) => attachment_jobs::record_ask(q, from, &id, now)?,
        AttachmentNote::Renewed {
            id,
            holders,
            expires_at,
        } => attachment_jobs::apply_renewal(q, from, &id, holders, expires_at, now)?,
    }
    emit_ack(q, packet, env, now, rng)?;
    Ok(ReceiveOutcome::Ignored)
}

/// Unknown kind of `Body::Ext`: see `accept_ext`.
#[allow(clippy::too_many_arguments)]
fn accept_unknown(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    me: &DeviceId,
    env: &Envelope,
    ext: &Ext<'_>,
    from_me: bool,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let id = Some(ack::packet_id_for(&env.ack_secret));
    // A blocked or excluded contact's content is dropped like its texts.
    if !from_me && let Some(reason) = exclusion::refusal(q, o.row.contact_fp, env.sent_at)? {
        return reject_authenticated(q, limiter, packet, o, now, reason, id);
    }
    let (row, _) = commit_session(q, o, now)?;
    q.mark_seen(packet.id, now)?;
    // For my own devices `row.contact_fp` is my fingerprint, as in `accept_sync`.
    let message_id = MessageId::incoming(&row.contact_fp, &env.message_id);
    let already = q.inbound_has_message(message_id)?;
    q.record_inbound(packet.id, message_id, row.contact_fp)?;
    route::record(q, packet.id, RouteStep::Opened, now, None)?;
    if already {
        log_limited(
            q,
            limiter,
            now,
            Some(packet.id),
            &TransparencyEvent::DuplicateIgnored {
                packet_id: packet.id,
            },
        )?;
        emit_ack(q, packet, env, now, rng)?;
        return repeat_outcome(q, packet.id);
    }
    log(
        q,
        now,
        Some(packet.id),
        &TransparencyEvent::UnknownContent {
            packet_id: packet.id,
            kind: ext.kind,
        },
    )?;
    let show = ext.unknown.shows_update() && !from_me;
    let inserted = show
        && q.insert_message_row(&MessageInsert {
            contact_fp: row.contact_fp,
            direction: Direction::In,
            body: String::new(),
            status: MessageStatus::Received,
            at: now,
            message_id,
            wire_id: Some(env.message_id),
            reply_to: None,
            reply_ref: None,
            placeholder: true,
            ttl_secs: None,
            seen_at: None,
            expire_at: None,
            media: None,
        })?;
    if inserted {
        proofs::record(q, message_id, row.contact_fp, row.contact_device, me, env)?;
    }
    emit_ack(q, packet, env, now, rng)?;
    if !inserted {
        // Ignored, or a placeholder deleted since (tombstone).
        let outcome = if show {
            ReceiveOutcome::Duplicate
        } else {
            ReceiveOutcome::Ignored
        };
        return Ok(outcome);
    }
    let alias = Core::alias_in(q, row.contact_fp)?;
    Ok(ReceiveOutcome::NeedsUpdate {
        from: row.contact_fp,
        alias,
    })
}

/// New card from a contact, authenticated by a session with one of its
/// devices (spec §3.2). Verified without writing anything (`verify_card_update`);
/// refusal: quarantine, ratchet kept. Accepted: the session is written, then
/// the card replaced and the sessions of removed devices deleted (including
/// the sender's if it is removed), in the
/// receive transaction. A card with the same root already known or older
/// (superseded): duplicate, acked; other root or other fingerprint: refusal.
/// From a blocked contact: applied the same, never acked (spec B6).
///
/// New devices of the contact: my current card is sent to them
/// (`sync::send_own_card`, crossed linkings), unless it is blocked.
#[allow(clippy::too_many_arguments)]
fn accept_card_update(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    env: &Envelope,
    card: &ContactCard,
    device: &DeviceKeys,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let fp = o.row.contact_fp;
    let id = Some(ack::packet_id_for(&env.ack_secret));
    let Some(current) = q.get_contact(fp)? else {
        return reject_authenticated(q, limiter, packet, o, now, contacts::R_CARD_REFUSED, id);
    };
    let verified = match contacts::verify_card_update(q, &current, card)? {
        Err(reason) => {
            return reject_authenticated(q, limiter, packet, o, now, reason, id);
        }
        Ok(contacts::CardUpdate::Superseded) => None,
        Ok(contacts::CardUpdate::Newer(v)) => Some(v),
    };
    // Applied, never acked (spec B6): the sender must not learn that it
    // got through, nor when.
    let blocked = exclusion::refusal(q, fp, env.sent_at)?.is_some();
    commit_session(q, o, now)?;
    q.mark_seen(packet.id, now)?;
    q.record_inbound(packet.id, MessageId::incoming(&fp, &env.message_id), fp)?;
    let Some(verified) = verified else {
        // Card already known or superseded: acked so that the sender
        // stops resending it, the card kept. Its bundles still pass by
        // `observe_bundle` (spec §5.3): a card signed anew with the same
        // list may carry newer ones.
        // The same list with a newer introduction secret: the contact
        // renewed its card (`renew_card`).
        super::intro::adopt_contact(q, fp, card, now)?;
        let kept = load_card(&current.card)?;
        contacts::observe_card_and_resend(q, device, fp, &kept, &card.bundles, now, rng)?;
        log_limited(
            q,
            limiter,
            now,
            Some(packet.id),
            &TransparencyEvent::DuplicateIgnored {
                packet_id: packet.id,
            },
        )?;
        if !blocked {
            emit_ack(q, packet, env, now, rng)?;
        }
        return Ok(ReceiveOutcome::Duplicate);
    };
    let (added, removed) =
        contacts::apply_card_update(q, device, &current, card, verified, now, rng)?;
    log_per_contact(
        q,
        fp,
        &TransparencyEvent::ContactCardUpdated {
            contact: fp,
            alias: current.alias.clone(),
            added: u32::try_from(added.len()).unwrap_or(u32::MAX),
            removed,
        },
        now,
    )?;
    if !blocked {
        emit_ack(q, packet, env, now, rng)?;
    }
    sync::send_own_card(q, device, fp, &added, now, rng)?;
    let alias = Core::alias_in(q, fp)?;
    Ok(ReceiveOutcome::CardUpdated { from: fp, alias })
}

/// A contact device's new key bundle (`BundleUpdate`, spec §5.6), from that
/// very device: checked before anything is written (certified by the stored
/// card, signed by the sending device; otherwise quarantined, ratchet
/// kept), then the session written and the bundle observed
/// (`contacts::observe_and_resend`), once per envelope identifier. Accepted
/// (logged) or set aside: passed on to my other devices
/// (`SyncOp::ContactBundle`), so that those without a session with that
/// device learn it too. Acked like a message, except from a blocked
/// contact (spec B6): applied, never acked.
#[allow(clippy::too_many_arguments)]
fn accept_bundle_update(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    env: &Envelope,
    vb: &VersionedBundle,
    device: &DeviceKeys,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let fp = o.row.contact_fp;
    let sender = o.row.contact_device;
    let id = Some(ack::packet_id_for(&env.ack_secret));
    let Some(current) = q.get_contact(fp)? else {
        return reject_authenticated(q, limiter, packet, o, now, contacts::R_BUNDLE_REFUSED, id);
    };
    let card = load_card(&current.card)?;
    if vb.bundle.device.id() != sender || !contacts::bundle_ok(&card.devices, vb) {
        return reject_authenticated(q, limiter, packet, o, now, contacts::R_BUNDLE_REFUSED, id);
    }
    commit_session(q, o, now)?;
    q.mark_seen(packet.id, now)?;
    let received = MessageId::incoming(&fp, &env.message_id);
    let already = q.inbound_has_message(received)?;
    q.record_inbound(packet.id, received, fp)?;
    route::record(q, packet.id, RouteStep::Opened, now, None)?;
    let seen = if already {
        contacts::Observed::Stale
    } else {
        contacts::observe_and_resend(q, device, fp, &card, vb, now, rng)?
    };
    let outcome = match seen {
        contacts::Observed::Accepted | contacts::Observed::Deferred => {
            if seen == contacts::Observed::Accepted {
                log_per_contact(
                    q,
                    fp,
                    &TransparencyEvent::BundleUpdated {
                        contact: fp,
                        device: sender,
                    },
                    now,
                )?;
            }
            let op = SyncOp::ContactBundle {
                fp,
                bundle: Box::new(vb.clone()),
            };
            sync::send_op(q, device, op, SealTime::at(now), rng)?;
            ReceiveOutcome::Ignored
        }
        // Checked above: a refusal here cannot happen, taken as a replay.
        contacts::Observed::Stale | contacts::Observed::Refused => {
            log_limited(
                q,
                limiter,
                now,
                Some(packet.id),
                &TransparencyEvent::DuplicateIgnored {
                    packet_id: packet.id,
                },
            )?;
            ReceiveOutcome::Duplicate
        }
    };
    if exclusion::refusal(q, fp, env.sent_at)?.is_none() {
        emit_ack(q, packet, env, now, rng)?;
    }
    Ok(outcome)
}

/// A card of my own identity relayed by a contact (`sync::notify_revoked` on
/// its side): a valid card whose newer list no longer contains this device
/// removes it (`removed.rs`); any other valid card (older, already known,
/// containing me) is acked without effect; an invalid one is quarantined.
/// Relayed by a blocked contact: applied the same, never acked (spec B6).
#[allow(clippy::too_many_arguments)]
fn accept_own_card(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    env: &Envelope,
    card: &ContactCard,
    device: &DeviceKeys,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    let fp = o.row.contact_fp;
    if card.verify().is_err() {
        let id = Some(ack::packet_id_for(&env.ack_secret));
        return reject_authenticated(q, limiter, packet, o, now, contacts::R_CARD_REFUSED, id);
    }
    let own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
    let removal = removed::is_removal(&own.list, &device.public(), card);
    // From a blocked contact: applied, never acked (spec B6).
    let blocked = exclusion::refusal(q, fp, env.sent_at)?.is_some();
    commit_session(q, o, now)?;
    q.mark_seen(packet.id, now)?;
    q.record_inbound(packet.id, MessageId::incoming(&fp, &env.message_id), fp)?;
    if removal && removed::enter(q, device, card, now, rng)? {
        if !blocked {
            emit_ack(q, packet, env, now, rng)?;
        }
        return Ok(ReceiveOutcome::Removed);
    }
    log_limited(
        q,
        limiter,
        now,
        Some(packet.id),
        &TransparencyEvent::DuplicateIgnored {
            packet_id: packet.id,
        },
    )?;
    if !blocked {
        emit_ack(q, packet, env, now, rng)?;
    }
    Ok(ReceiveOutcome::Duplicate)
}

/// Authenticated synchronization coming from one of my devices: applied with
/// the checks of the local operation (refusal: quarantine, ratchet kept),
/// only once per envelope identifier (`inbound` table, identifier
/// derived from my fingerprint). Acked like a message. `RemoveMe` is
/// handled once the session is written, so that the removed sender's
/// `SyncDevices` is sealed on its current state (`remove.rs`).
#[allow(clippy::too_many_arguments)]
fn accept_sync(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    env: &Envelope,
    device: &DeviceKeys,
    admin: Option<&RootIdentity>,
    my_fp: &Fingerprint,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<RxOut> {
    // The sending device must be in my current list (not just
    // have kept a session from before its removal).
    if !sync::sender_is_listed(q, o.row.contact_device)? {
        let id = Some(ack::packet_id_for(&env.ack_secret));
        return reject_authenticated(q, limiter, packet, o, now, sync::R_NOT_MINE, id);
    }
    let sync_id = MessageId::incoming(my_fp, &env.message_id);
    // My list before applying, to log its change.
    let before = OwnDevices::read(q)?.map(|own| own.list);
    let already = q.inbound_has_message(sync_id)?;
    let mut kind = if already {
        None
    } else {
        match sync::apply(q, device, o.row.contact_device, env, now, rng)? {
            Ok(kind) => kind,
            Err(reason) => {
                let id = Some(ack::packet_id_for(&env.ack_secret));
                return reject_authenticated(q, limiter, packet, o, now, reason, id);
            }
        }
    };
    let sender = o.row.contact_device;
    commit_session(q, o, now)?;
    if !already
        && env.body == Body::RemoveMe
        && remove::on_remove_me(q, device, admin, sender, Some(packet.id), now, rng)?
    {
        kind = Some(SyncKind::Devices);
    }
    let mut devices_change = None;
    if kind == Some(SyncKind::Devices) {
        // The new list may remove the sending device: its session,
        // which `commit_session` has just rewritten, disappears too.
        if let Some(own) = OwnDevices::read(q)? {
            sync::purge_removed_own_sessions(q, &own.list)?;
            devices_change = before.map(|old| device_diff(&old, &own.list));
        }
    }
    q.mark_seen(packet.id, now)?;
    q.record_inbound(packet.id, sync_id, *my_fp)?;
    route::record(q, packet.id, RouteStep::Opened, now, None)?;
    // A new bundle of the sending device is no change of my list: logged
    // as such, at most once per type and hour like a contact's (spec B5).
    let own_bundle = matches!(
        &env.body,
        Body::Ext { kind, data, .. }
            if matches!(ExtContent::decode(*kind, data), Ok(Some(ExtContent::BundleUpdate { .. })))
    );
    match kind {
        Some(_) if own_bundle => log_per_contact(
            q,
            *my_fp,
            &TransparencyEvent::BundleUpdated {
                contact: *my_fp,
                device: sender,
            },
            now,
        )?,
        Some(kind) => log(
            q,
            now,
            Some(packet.id),
            &TransparencyEvent::SyncApplied { kind },
        )?,
        None => log_limited(
            q,
            limiter,
            now,
            Some(packet.id),
            &TransparencyEvent::DuplicateIgnored {
                packet_id: packet.id,
            },
        )?,
    }
    if kind == Some(SyncKind::Admin) {
        log(q, now, Some(packet.id), &TransparencyEvent::AdminReceived)?;
    }
    if let Some((added, removed)) = devices_change.filter(|c| *c != (0, 0)) {
        // Security proof, like a link seen from the admin.
        log(
            q,
            now,
            Some(packet.id),
            &TransparencyEvent::OwnDevicesUpdated { added, removed },
        )?;
    }
    emit_ack(q, packet, env, now, rng)?;
    let outcome = match kind {
        Some(kind) => ReceiveOutcome::Synced {
            kind,
            contact: match &env.body {
                body if matches!(kind, SyncKind::Sent | SyncKind::Reaction) => sync::sent_to(body),
                _ => None,
            },
        },
        None => ReceiveOutcome::Duplicate,
    };
    Ok(outcome)
}

/// Number of devices added and removed between two of my lists.
fn device_diff(old: &DeviceList, new: &DeviceList) -> (u32, u32) {
    let count = |from: &DeviceList, other: &DeviceList| {
        let n = from
            .certs
            .iter()
            .filter(|c| !other.certs.iter().any(|o| o.device.id() == c.device.id()))
            .count();
        u32::try_from(n).unwrap_or(u32::MAX)
    };
    (count(new, old), count(old, new))
}

/// Records the session that authenticated the message: new session
/// (one-time key consumed in my ring, excess sessions deleted) or advanced
/// state, and the contact heard of at `now` (`Queries::note_heard`).
/// Returns the written row and "first message of a session".
fn commit_session(q: &impl Queries, o: Opened, now: u64) -> Result<(SessionRow, bool)> {
    let Opened {
        mut row,
        ratchet,
        new_session,
        first_contact,
        ..
    } = o;
    if let Some(used) = new_session {
        prune_sessions(q, &row)?;
        if let Some(opk) = used.opk_id {
            update_ring(q, |ring| {
                if let Some(pk) = ring.find_mut(used.spk_id, used.pq_id) {
                    pk.remove_opk(opk);
                }
                Ok(())
            })?;
        }
        log_per_contact(
            q,
            row.contact_fp,
            &TransparencyEvent::SessionEstablished {
                contact: row.contact_fp,
                device: row.contact_device,
                initiator: false,
                post_quantum: true,
            },
            now,
        )?;
    }
    row.state = ser_state(&ratchet)?;
    row.pending_initial = None;
    row.last_rx = now;
    q.put_session(&row)?;
    // Kept apart from the session, which a newer one demotes and a prune
    // deletes: the silence guard of the automatic resends reads it.
    q.note_heard(row.contact_fp, now)?;
    Ok((row, first_contact))
}

/// Receipt ack of the packet, queued for sending (unless the packet has
/// expired past `ACK_GRACE_SECS`: a late replay). In the message's
/// mailbox: answering elsewhere would link the two directions of the
/// conversation, and the nodes that keep the message would not see it.
fn emit_ack(
    q: &impl Queries,
    packet: &Packet,
    env: &Envelope,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Packet> {
    let mut ack = Packet::ack(packet, env.ack_secret, now, rng);
    // Same granularity as sealed messages.
    ack.expires_at = crate::envelope::sealed_expiry(now);
    // A held packet replayed once its sender no longer waits for it (spec
    // §7.3, §8.3): the ack would tell nobody anything but the time of the
    // acceptance. Built, never queued nor logged. The header expiry is
    // not authenticated (a node may serve a copy with a later one): the
    // expiry its sender gave it, sealed at the authenticated `sent_at`,
    // bounds it. A packet received live has not expired (`Core::receive`)
    // and was sent recently (`check_envelope`): it is acked.
    let expiry =
        u64::from(packet.expires_at).min(u64::from(crate::envelope::sealed_expiry(env.sent_at)));
    if expiry.saturating_add(ACK_GRACE_SECS) < now {
        return Ok(ack);
    }
    log(
        q,
        now,
        Some(packet.id),
        &TransparencyEvent::AckEmitted {
            for_packet: packet.id,
        },
    )?;
    q.outbox_put(
        ack.id,
        &ack.encode(),
        ack.kind,
        u64::from(ack.expires_at),
        now,
        Some(packet.id),
    )?;
    Ok(ack)
}

/// Checks of an authenticated content: identifier bound to the ack secret,
/// timestamp freshness, identifier not already used by one of my messages,
/// and its frank, where one belongs, made by `from`, the device that sealed
/// it, for my device `recipient` (spec §4.2).
pub(super) fn check_envelope(
    q: &impl Queries,
    packet: &Packet,
    env: &Envelope,
    now: u64,
    from: &DevicePublic,
    recipient: Recipient<'_>,
) -> Result<core::result::Result<(), &'static str>> {
    if !ack::verify(&packet.id, &env.ack_secret) {
        return Ok(Err(R_ID_MISMATCH));
    }
    if env.sent_at.saturating_add(MAX_AGE_SECS) < now
        || env.sent_at > now.saturating_add(MAX_FUTURE_SECS)
    {
        return Ok(Err(R_STALE));
    }
    if q.is_my_packet(packet.id)? {
        return Ok(Err(R_ID_REUSED));
    }
    if !env.frank_verifies(from, recipient) {
        return Ok(Err(R_FRANK));
    }
    Ok(Ok(()))
}

/// The device of the session `row`: one of my other devices (`row` under my
/// own fingerprint) or one the contact's current card lists. `None` when
/// neither names it any more.
fn sealing_device(
    q: &impl Queries,
    row: &SessionRow,
    my_fp: &Fingerprint,
    me: &DevicePublic,
) -> Result<Option<DevicePublic>> {
    let id = row.contact_device;
    if row.contact_fp == *my_fp {
        return Ok(OwnDevices::read(q)?.and_then(|own| {
            own.others(me)
                .into_iter()
                .map(|(d, _)| d)
                .find(|d| d.id() == id)
        }));
    }
    let Some(contact) = q.get_contact(row.contact_fp)? else {
        return Ok(None);
    };
    let card = load_card(&contact.card)?;
    Ok(card
        .devices
        .certs
        .iter()
        .map(|c| c.device)
        .find(|d| d.id() == id))
}

/// An envelope whose frank does not verify (`R_FRANK`), or from a device
/// no longer listed: the packet is marked seen, by the identifier its
/// authenticated content gives, and quarantined; the session is not written
/// and nothing is acked (spec §4.2).
fn reject_unproven(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    now: u64,
    seen: PacketId,
    reason: &'static str,
) -> Result<RxOut> {
    q.mark_seen(seen, now)?;
    quarantine(q, limiter, packet, now, reason)
}

/// Authenticated content but refused. The ratchet advanced: this state is kept
/// (an existing session is updated) and the message is
/// quarantined, never "retried later". A session that this packet
/// was opening is not created.
fn reject_authenticated(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    packet: &Packet,
    o: Opened,
    now: u64,
    reason: &'static str,
    seen: Option<PacketId>,
) -> Result<RxOut> {
    if o.new_session.is_none() {
        let mut row = o.row;
        row.state = ser_state(&o.ratchet)?;
        q.put_session(&row)?;
    }
    if let Some(id) = seen {
        q.mark_seen(id, now)?;
    }
    quarantine(q, limiter, packet, now, reason)
}

/// Keeps at most `MAX_SESSIONS_PER_DEVICE` sessions with the device of `new`,
/// counting `new`: first deletes those without recent receipt. Also run by
/// `seal_for` for a session it opens anew (`Target::ContactAnew`).
pub(super) fn prune_sessions(q: &impl Queries, new: &SessionRow) -> Result<()> {
    let mut others: Vec<SessionRow> = q
        .sessions_for(new.contact_fp, new.contact_device)?
        .into_iter()
        .filter(|s| s.session_id != new.session_id)
        .collect();
    others.sort_by_key(|s| (s.last_rx, s.created_at));
    while others.len() >= MAX_SESSIONS_PER_DEVICE {
        let oldest = others.remove(0);
        q.delete_session(oldest.contact_fp, oldest.contact_device, &oldest.session_id)?;
    }
    Ok(())
}
