//! Sending: encrypting a content for each device of a contact, or
//! for each of my other devices.

use rand_core::CryptoRng;
use rusqlite::{OptionalExtension, params};
use zeroize::Zeroize;

use super::attachment_jobs::{ResendReady, attachments_ready};
use super::auto_resend;
use super::log_limit::log_per_contact;
use super::media::MediaUse;
use super::{
    Core, MAX_AGE_SECS, OwnDevices, contacts, de_init, de_state, delivery, ephemeral, load_card,
    log, route, ser_init, ser_state, session_ad, session_id, sync,
};
use crate::attachment::NetKind;
use crate::content::{self, ExtContent, MessageRef, SeenEntry};
use crate::envelope::{self, Body, Envelope, MAX_TEXT_LEN};
use crate::handshake::{PrekeyBundle, VersionedBundle, pqxdh};
use crate::identity::{DeviceId, DeviceKeys, DevicePublic, Fingerprint};
use crate::mailbox::{day_of, intro_mailbox, rescue_mailbox, session_mailbox};
use crate::media::{MediaRef, MediaSource};
use crate::packet::{DEFAULT_TTL_SECS, Packet, PacketId, Tier};
use crate::ratchet::RatchetState;
use crate::store::{
    Direction, MessageId, MessageInsert, MessageRow, MessageStatus, Queries, SessionRow, arr,
    map_err, to_i64, to_u64,
};
use crate::transparency::{SyncKind, TransparencyEvent};
use crate::{CoreError, Result};

/// Recipients of a send.
pub(super) enum Target {
    /// Every device in the contact's card.
    Contact(Fingerprint),
    /// Only these devices of the contact's card (its new
    /// devices, see `sync::send_own_card`).
    ContactDevices(Fingerprint, Vec<DeviceId>),
    /// Every device in the contact's card, each through a new session (a
    /// fresh Initial), even where one is established: a new invite to a
    /// contact who may have dropped our sessions (`Core::invite`). The
    /// older sessions are pruned as on receipt (`prune_sessions`) and no
    /// longer chosen (`demote_others`).
    ContactAnew(Fingerprint),
    /// Each of my other devices (my list, minus this device). The
    /// sessions are filed under my own fingerprint. Used by the
    /// sync contents (`Sync*`, see `sync.rs`).
    OwnDevices,
    /// Only this one of my other devices (admin transfer).
    OwnDevice(DeviceId),
    /// The rescue device of the contact, from the rescue certificate I hold
    /// for it (spec §7.4): a fresh Initial in that device's introduction
    /// mailbox, every time. The session is not kept (no row, no pending
    /// Initial): the rescue device never answers in it. No certificate:
    /// nothing is sealed.
    Rescue(Fingerprint),
}

/// Dates of a sealing: `now` (wall clock) sets the mailbox day,
/// the packet expiry, the creation of a session, the send queue and the
/// log; `sent_at` is the only date carried by the envelope. They
/// differ only for a contact sync copy, dated with
/// the contact's clock (which may exceed `now` by a few seconds).
#[derive(Clone, Copy, Debug)]
pub(super) struct SealTime {
    pub now: u64,
    pub sent_at: u64,
}

impl SealTime {
    /// Envelope dated with the wall clock.
    pub fn at(now: u64) -> Self {
        SealTime { now, sent_at: now }
    }
}

pub(super) fn new_message_id(rng: &mut impl CryptoRng) -> MessageId {
    let mut id = [0u8; 16];
    rng.fill_bytes(&mut id);
    MessageId(id)
}

/// Logs a device skipped by `seal_for` because of its keys (routine
/// class: capped with the other routine entries).
fn log_seal_skipped(
    q: &impl Queries,
    now: u64,
    contact: Fingerprint,
    device: DeviceId,
) -> Result<()> {
    log(
        q,
        now,
        None,
        &TransparencyEvent::SealSkipped { contact, device },
    )
}

/// Age past which a bundle is too old to open a session with (spec §2): 7
/// days of rotation plus 30 days of retirement. A device compromised, then
/// rotated, is not written to under keys only its thief may still hold.
pub(super) const MAX_BUNDLE_AGE_SECS: u64 = 3_196_800;

/// Is a bundle issued at `issued_at` too old to seal an Initial to at
/// `now`? The rescue bundle (`issued_at` 0, never rotated) never is.
pub(super) fn bundle_stale(issued_at: u64, now: u64) -> bool {
    issued_at != 0 && issued_at < now.saturating_sub(MAX_BUNDLE_AGE_SECS)
}

/// Why nothing could be sealed for the contact `fp` at `now`: `StaleCard`
/// if a device of its card has only a bundle too old (`bundle_stale`),
/// otherwise `NoSession`.
pub(super) fn nothing_sealed(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<CoreError> {
    let Some(contact) = q.get_contact(fp)? else {
        return Ok(CoreError::UnknownContact);
    };
    for cert in &load_card(&contact.card)?.devices.certs {
        if contacts::effective_bundle(q, fp, cert.device.id())?
            .is_some_and(|vb| bundle_stale(vb.issued_at, now))
        {
            return Ok(CoreError::StaleCard);
        }
    }
    Ok(CoreError::NoSession)
}

/// For a send to `fp` that sealed nothing and otherwise reports no error:
/// `Err(StaleCard)` when the card is too old (`nothing_sealed`), so that
/// the user is told instead of the send going nowhere; `Ok(())` otherwise.
pub(super) fn refuse_if_stale(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<()> {
    match nothing_sealed(q, fp, now)? {
        CoreError::StaleCard => Err(CoreError::StaleCard),
        _ => Ok(()),
    }
}

/// A device's bundle as a send knows it: the key packet and its issue date
/// (0 for the rescue bundle).
struct PeerBundle {
    bundle: PrekeyBundle,
    issued_at: u64,
}

impl From<VersionedBundle> for PeerBundle {
    fn from(vb: VersionedBundle) -> Self {
        PeerBundle {
            bundle: vb.bundle,
            issued_at: vb.issued_at,
        }
    }
}

/// Encrypts `body` for each reachable device of `target`: one packet per
/// device, all carrying `message_id`. Sessions (new or advanced),
/// send queue and log are written to `q`; it is up to the caller
/// to record the message itself. A device with neither a session nor a key
/// packet is skipped (unreachable for now), as is a device whose
/// public keys make the handshake or the sealing fail
/// (low-order prekey, invalid ML-KEM key, signed by the contact
/// itself): a booby-trapped card must make neither the send to its
/// other devices nor the receipt that reveals it fail. Only
/// storage errors are propagated.
///
/// The bundle of a device is its effective one: for a contact, the high
/// mark (`contacts::effective_bundle`); for my devices, `linked_bundles`;
/// for a rescue device, the bundle of its certificate. Every `Wire::Initial`
/// is sealed to the ML-KEM key of that bundle, even when the PQXDH message
/// inside, a `pending_initial` sent again, names an older generation. A
/// device whose bundle is too old (`bundle_stale`) gets no Initial at all,
/// neither a new session nor a pending one sent again: it is skipped and
/// logged (`nothing_sealed` tells a caller with nothing sealed why).
pub(super) fn seal_for(
    q: &impl Queries,
    device: &DeviceKeys,
    target: &Target,
    body: &Body,
    message_id: MessageId,
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<Vec<(Packet, DeviceId)>> {
    Ok(
        seal_split(q, device, target, body, message_id, &[], time, rng)?
            .into_iter()
            .map(|s| (s.packet, s.peer))
            .collect(),
    )
}

/// What `seal_split` sealed for one device: the packet of the first
/// content, then those of the contents that follow it, in order. When the
/// first content needed an Initial too small for it, `opener` is that
/// Initial (`Padding`) and `packet` the `Normal` that follows it.
pub(super) struct Sealed {
    pub opener: Option<Packet>,
    pub packet: Packet,
    pub follow: Vec<Packet>,
    pub peer: DeviceId,
}

/// `seal_for` of `body`, then of each of `follow` (a content and its
/// envelope identifier) in the same session, right after: each a
/// `Wire::Normal` of tier L in the mailbox of the first packet, its
/// introduction mailbox when the first is an Initial (spec, "Tailles": the
/// card follows a first packet so). A device for which one of them cannot
/// be sealed gets none (logged as `seal_for` does); nothing is written for
/// it.
///
/// A device that needs an Initial (no session, or none answered yet) for a
/// `body` that fits only a `Normal` (`fits_normal`, not `fits_initial`: a
/// card at `MAX_DEVICES`) gets a small Initial first, `Padding` under its
/// own rowless delivery (`opener`), then `body` as a `Normal` in the same
/// mailbox, tier L: the receiver opens it in the session the Initial opened.
#[allow(clippy::too_many_arguments)]
pub(super) fn seal_split(
    q: &impl Queries,
    device: &DeviceKeys,
    target: &Target,
    body: &Body,
    message_id: MessageId,
    follow: &[(Body, MessageId)],
    time: SealTime,
    rng: &mut impl CryptoRng,
) -> Result<Vec<Sealed>> {
    let SealTime { now, sent_at } = time;
    let me = device.public();
    // The recipient identity's introduction secret, for a first packet
    // (`None`: a rescue device, whose mailbox takes none).
    let mut intro = None;
    let (fp, peers): (Fingerprint, Vec<(DevicePublic, Option<PeerBundle>)>) = match target {
        Target::Contact(fp) | Target::ContactDevices(fp, _) | Target::ContactAnew(fp) => {
            let contact = q.get_contact(*fp)?.ok_or(CoreError::UnknownContact)?;
            // Card verified when added (`add_contact`): its devices are
            // certified by the contact's root, and so is each bundle kept
            // for one of them.
            let card = load_card(&contact.card)?;
            intro = Some(card.intro);
            let mut peers = Vec::new();
            for c in card.devices.certs.iter().filter(|c| match target {
                Target::ContactDevices(_, only) => only.contains(&c.device.id()),
                _ => true,
            }) {
                let bundle = contacts::effective_bundle(q, *fp, c.device.id())?
                    .filter(|vb| vb.bundle.device == c.device)
                    .map(PeerBundle::from);
                peers.push((c.device, bundle));
            }
            (*fp, peers)
        }
        Target::OwnDevices | Target::OwnDevice(_) => {
            let own = OwnDevices::read(q)?.ok_or(CoreError::LinkPending)?;
            intro = Some(super::intro::my_intro(q)?);
            let mut others = own.others(&me);
            if let Target::OwnDevice(only) = target {
                others.retain(|(d, _)| d.id() == *only);
            }
            let others = others
                .into_iter()
                .map(|(d, vb)| (d, vb.map(PeerBundle::from)))
                .collect();
            (own.list.root.fingerprint(), others)
        }
        Target::Rescue(fp) => {
            // Verified against the contact's root when received
            // (`rescue::on_rescue_key`).
            // Not versioned, never rotated: issue date 0, never stale
            // (spec §5.8).
            let peers = q
                .contact_rescue(*fp)?
                .map(|cert| {
                    let bundle = PeerBundle {
                        bundle: cert.bundle.clone(),
                        issued_at: 0,
                    };
                    (*cert.device(), Some(bundle))
                })
                .into_iter()
                .collect();
            (*fp, peers)
        }
    };
    let day = day_of(now);
    let mut out = Vec::with_capacity(peers.len());
    'peers: for (peer, bundle) in peers {
        let peer_id = peer.id();
        let anew = matches!(target, Target::ContactAnew(_));
        let rescue = matches!(target, Target::Rescue(_));
        // Most recently received session, otherwise most recently created
        // (none for `ContactAnew` and `Rescue`: a new one is opened).
        let chosen = if anew || rescue {
            None
        } else {
            q.sessions_for(fp, peer_id)?
                .into_iter()
                .max_by_key(|s| (s.last_rx, s.created_at))
        };
        // An Initial (new session, or none answered yet) needs the
        // device's current bundle, fresh enough.
        if chosen.as_ref().is_none_or(|r| r.pending_initial.is_some()) {
            let Some(b) = &bundle else {
                continue;
            };
            if bundle_stale(b.issued_at, now) {
                log_seal_skipped(q, now, fp, peer_id)?;
                continue;
            }
        }
        let (mut row, mut ratchet, init, opened_here) = match chosen {
            Some(row) => {
                let ratchet = de_state(&row.state)?;
                let init = row.pending_initial.as_deref().map(de_init).transpose()?;
                (row, ratchet, init, false)
            }
            None => {
                let Some(PeerBundle { bundle, .. }) = &bundle else {
                    continue;
                };
                let opened = pqxdh::initiate(device, bundle, rng).and_then(|(secrets, init)| {
                    let ratchet = RatchetState::init_initiator(&secrets.sk, bundle.spk, rng)?;
                    Ok((secrets, init, ratchet))
                });
                let (secrets, init, ratchet) = match opened {
                    Ok(v) => v,
                    Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
                    Err(_) => {
                        log_seal_skipped(q, now, fp, peer_id)?;
                        continue;
                    }
                };
                let row = SessionRow {
                    contact_device: peer_id,
                    contact_fp: fp,
                    session_id: session_id(&init.ek),
                    state: Vec::new(),
                    mailbox_secret: secrets.mailbox_secret,
                    ad: session_ad(&secrets.ad, &me.id(), &peer_id),
                    pending_initial: Some(ser_init(&init)?),
                    last_rx: 0,
                    created_at: now,
                };
                (row, ratchet, Some(init), true)
            }
        };
        let first_contact = init.is_some();
        let mailbox = if first_contact {
            // A device key that is no valid point: no mailbox, nothing
            // written for this device.
            let m = match &intro {
                Some(intro) => intro_mailbox(&peer, day, intro),
                None => rescue_mailbox(&peer, day),
            };
            let Some(m) = m else {
                log_seal_skipped(q, now, fp, peer_id)?;
                continue;
            };
            m
        } else {
            session_mailbox(&row.mailbox_secret, &peer_id, day)
        };
        // Franked for this device of the identity `fp`, unless it is mine.
        let recipient = envelope::Recipient {
            to: &fp,
            device: peer_id,
            own: matches!(target, Target::OwnDevices | Target::OwnDevice(_)),
        };
        let env = Envelope::new(device, recipient, sent_at, message_id.0, body.clone(), rng)?;
        // The outer seal: the current bundle's ML-KEM key (checked above).
        let seal_to = match (&init, &bundle) {
            (Some(i), Some(b)) => Some((i, &peer.dh, b.bundle.pq_ek.as_slice())),
            (Some(_), None) => continue,
            (None, _) => None,
        };
        // Too large for an Initial: a `Padding` one opens the session, the
        // body follows it.
        let split =
            seal_to.is_some() && !envelope::fits_initial(body) && envelope::fits_normal(body);
        let opener = if split {
            let padding_id = new_message_id(rng).0;
            let padding_body = ExtContent::Padding.to_body();
            let padding = Envelope::new(device, recipient, sent_at, padding_id, padding_body, rng)?;
            match envelope::seal(&padding, &mut ratchet, &row.ad, seal_to, mailbox, now, rng) {
                Ok(p) => Some(p),
                Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
                Err(_) => {
                    log_seal_skipped(q, now, fp, peer_id)?;
                    continue;
                }
            }
        } else {
            None
        };
        let (first_to, first_min) = if split {
            (None, Tier::L)
        } else {
            (seal_to, Tier::S)
        };
        let packet = match envelope::seal_at_least(
            &env,
            &mut ratchet,
            &row.ad,
            first_to,
            mailbox,
            first_min,
            now,
            rng,
        ) {
            Ok(p) => p,
            Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
            // Nothing was written for this device.
            Err(_) => {
                log_seal_skipped(q, now, fp, peer_id)?;
                continue;
            }
        };
        let mut followers = Vec::with_capacity(follow.len());
        for (next, next_id) in follow {
            let env = Envelope::new(device, recipient, sent_at, next_id.0, next.clone(), rng)?;
            match envelope::seal_at_least(
                &env,
                &mut ratchet,
                &row.ad,
                None,
                mailbox,
                Tier::L,
                now,
                rng,
            ) {
                Ok(p) => followers.push(p),
                Err(e @ (CoreError::Store(_) | CoreError::StoreLocked)) => return Err(e),
                // Nothing was written for this device yet.
                Err(_) => {
                    log_seal_skipped(q, now, fp, peer_id)?;
                    continue 'peers;
                }
            }
        }
        // Session opened by this sealing: logged once sealed. A rescue
        // session is dropped right away: neither logged nor written.
        if opened_here && !rescue {
            log_per_contact(
                q,
                fp,
                &TransparencyEvent::SessionEstablished {
                    contact: fp,
                    device: peer_id,
                    initiator: true,
                    post_quantum: true,
                },
                now,
            )?;
        }
        if !rescue {
            row.state = ser_state(&ratchet)?;
            q.put_session(&row)?;
        }
        if anew {
            super::receive::prune_sessions(q, &row)?;
            demote_others(q, &row)?;
        }
        if let Some(p) = &opener {
            // Its own delivery, apart from the body's: its ack only clears it.
            let own = matches!(target, Target::OwnDevices | Target::OwnDevice(_));
            let size = delivery::packet_size(p);
            q.add_delivery(new_message_id(rng), p.id, peer_id, own, now, size)?;
        }
        for (p, first) in opener
            .iter()
            .map(|p| (p, true))
            .chain(core::iter::once((
                &packet,
                first_contact && opener.is_none(),
            )))
            .chain(followers.iter().map(|p| (p, false)))
        {
            q.outbox_put(
                p.id,
                &p.encode(),
                p.kind,
                u64::from(p.expires_at),
                now,
                None,
            )?;
            log(
                q,
                now,
                Some(p.id),
                &TransparencyEvent::PacketSealed {
                    packet_id: p.id,
                    tier: p.tier,
                    size: delivery::packet_size(p),
                    mailbox: p.mailbox,
                    expires_at: p.expires_at,
                    recipient_device: peer_id,
                    first_contact: first,
                },
            )?;
        }
        out.push(Sealed {
            opener,
            packet,
            follow: followers,
            peer: peer_id,
        });
    }
    Ok(out)
}

/// Makes the other sessions with the device of `new`, opened anew by a
/// `ContactAnew` sealing, lose to it: their date of last receipt is
/// cleared, so that the most recently created session (`new`) is chosen
/// until one of them receives again. They stay readable: a contact who
/// kept them may still write in them.
fn demote_others(q: &impl Queries, new: &SessionRow) -> Result<()> {
    for mut row in q.sessions_for(new.contact_fp, new.contact_device)? {
        if row.session_id != new.session_id && row.last_rx != 0 {
            row.last_rx = 0;
            q.put_session(&row)?;
        }
    }
    Ok(())
}

impl Core {
    /// `send_message` without a quote or a delay.
    pub fn send_text(
        &mut self,
        to: &Fingerprint,
        text: &str,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.send_message(to, text, None, None, now, rng)
    }

    /// Encrypts `text` for each device in the contact's list; one packet
    /// per reachable device. A single message (a randomly drawn
    /// identifier), one delivery per packet. A copy, with the same
    /// identifier (`SyncSent`, `SyncReply` for a reply, `SyncMessage` for an
    /// ephemeral), is also encrypted for each of my other devices (packets returned after the
    /// contact's). Everything is written in a single transaction, including
    /// the advanced ratchet state, before the packets are returned.
    ///
    /// `reply_to`: row id of a message of the conversation with `to`, which
    /// the text answers. The envelope carries a reference to it (never its
    /// text); a missing row, one of another conversation or a received one
    /// without a wire identifier gives `MessageNotFound`, writing nothing.
    /// Without `reply_to` the body stays a plain text.
    ///
    /// `ttl_secs`: an ephemeral message, erased that long after it is seen
    /// (`MIN_TTL_SECS..=MAX_TTL_SECS`, else `InvalidTtl`, writing nothing).
    /// It travels as a `Message` (`SyncMessage` for my devices), with or
    /// without a quote; it is seen here as it is sent, and that "seen" goes
    /// to my other devices in the same transaction (`SyncSeen`, returned
    /// after the copy), so that they erase it at the same time.
    pub fn send_message(
        &mut self,
        to: &Fingerprint,
        text: &str,
        reply_to: Option<i64>,
        ttl_secs: Option<u32>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        if text.len() > MAX_TEXT_LEN {
            return Err(CoreError::TooLarge);
        }
        if !content::ttl_in_bounds(ttl_secs) {
            return Err(CoreError::InvalidTtl);
        }
        self.send_content(to, text, None, reply_to, ttl_secs, now, rng)
    }

    /// Sends the media `media` to `to`, as `send_message` sends a text: the same
    /// quote (`reply_to`) and delay (`ttl_secs`) rules, the same sealing for
    /// the contact's devices, then a copy (`SyncMedia`) for my other devices.
    /// The stored row carries `media` and an empty body. A reference that is
    /// not valid (provider 0, identifier empty, too long, not printable
    /// ASCII, or not `[A-Za-z0-9-]` for Klipy) gives `Malformed`, writing
    /// nothing. Counted as sent on the local day of `now`, the device being
    /// `utc_offset_secs` ahead of UTC ([`super::media::local_day`]).
    #[allow(clippy::too_many_arguments)]
    pub fn send_media(
        &mut self,
        to: &Fingerprint,
        media: MediaRef,
        reply_to: Option<i64>,
        ttl_secs: Option<u32>,
        now: u64,
        utc_offset_secs: i32,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        content::check_media(&media)?;
        if !content::ttl_in_bounds(ttl_secs) {
            return Err(CoreError::InvalidTtl);
        }
        let media = (&media, utc_offset_secs);
        self.send_content(to, "", Some(media), reply_to, ttl_secs, now, rng)
    }

    /// The common part of `send_message` and `send_media`, once their
    /// content is checked: a text (`media` `None`) or a media (`text` empty),
    /// with the UTC offset its use is counted under.
    #[allow(clippy::too_many_arguments)]
    fn send_content(
        &mut self,
        to: &Fingerprint,
        text: &str,
        media: Option<(&MediaRef, i32)>,
        reply_to: Option<i64>,
        ttl_secs: Option<u32>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        if self.store.block_state(*to)?.blocked {
            return Err(CoreError::ContactBlocked);
        }
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let reference = reply_to.map(|id| quote_ref(tx, to, id, now)).transpose()?;
            let message_id = new_message_id(rng);
            let (body, copy) = match media {
                Some((media, _)) => bodies_media(*to, media, reference, ttl_secs),
                None => bodies(*to, text, reference, ttl_secs),
            };
            let (body, copy) = (Plain(body), Plain(copy));
            let (body, copy) = (&body.0, &copy.0);
            let sealed = seal_for(
                tx,
                device,
                &Target::Contact(*to),
                body,
                message_id,
                SealTime::at(now),
                rng,
            )?;
            if sealed.is_empty() {
                return Err(nothing_sealed(tx, *to, now)?);
            }
            // Identifier drawn on 128 bits: a collision is a local failure.
            if !tx.insert_message_row(&MessageInsert {
                contact_fp: *to,
                direction: Direction::Out,
                body: text.to_owned(),
                status: MessageStatus::Pending,
                at: now,
                message_id,
                wire_id: None,
                reply_to: reference.map(|r| r.resolve(true, to)),
                reply_ref: reference,
                placeholder: false,
                ttl_secs,
                seen_at: ttl_secs.map(|_| now),
                expire_at: ttl_secs.map(|t| now.saturating_add(u64::from(t))),
                media: media.map(|(m, _)| m.clone()),
            })? {
                return Err(CoreError::Store("duplicate message identifier".into()));
            }
            for (packet, peer_id) in &sealed {
                let size = delivery::packet_size(packet);
                tx.add_delivery(message_id, packet.id, *peer_id, false, now, size)?;
                route::record_sealed(tx, packet, now)?;
            }
            delivery::recompute_message_status(tx, message_id)?;
            let mine = sync::seal_to_own(
                tx,
                device,
                copy,
                SyncKind::Sent,
                message_id,
                SealTime::at(now),
                rng,
            )?;
            let mut out: Vec<Packet> = sealed.into_iter().map(|(p, _)| p).collect();
            out.extend(mine);
            // Counted for the media's provider; a source this client does
            // not know has no provider to count it under.
            if let Some((
                MediaRef {
                    source: MediaSource::Provider { provider, .. },
                    ..
                },
                utc_offset_secs,
            )) = media
            {
                super::media::record_use(tx, *provider, MediaUse::Sent, now, utc_offset_secs)?;
            }
            if ttl_secs.is_some() {
                let seen = SeenEntry {
                    id: message_id,
                    contact: *to,
                    at: now,
                };
                out.extend(ephemeral::seal_seen(tx, device, &[seen], now, rng)?);
            }
            Ok(out)
        })
    }
}

/// Reference to the message of row `row_id` in the conversation with `to`:
/// `MessageNotFound` if it is not there, belongs to another conversation, is
/// an ephemeral due at `now`, or is a received message without a wire
/// identifier (nothing to refer to).
pub(super) fn quote_ref(
    q: &impl Queries,
    to: &Fingerprint,
    row_id: i64,
    now: u64,
) -> Result<MessageRef> {
    let row = q
        .message_by_row(row_id)?
        .filter(|m| m.contact_fp == *to && ephemeral::is_live(m.expire_at, now))
        .ok_or(CoreError::MessageNotFound)?;
    match (row.direction, row.wire_id) {
        (Direction::Out, _) => Ok(MessageRef {
            id: row.message_id.0,
            by_sender: true,
        }),
        (Direction::In, Some(id)) => Ok(MessageRef {
            id,
            by_sender: false,
        }),
        (Direction::In, None) => Err(CoreError::MessageNotFound),
    }
}

/// The contact's body and my devices' copy for `text`: `Text` and
/// `SyncSent`; `Reply` and `SyncReply` with a quote; `Message` and
/// `SyncMessage` with a delay, quoting or not.
fn bodies(
    to: Fingerprint,
    text: &str,
    reply_to: Option<MessageRef>,
    ttl_secs: Option<u32>,
) -> (Body, Body) {
    match (reply_to, ttl_secs) {
        (None, None) => (
            Body::Text(text.to_owned()),
            Body::SyncSent {
                to,
                text: text.to_owned(),
            },
        ),
        (Some(reply_to), None) => ext_bodies(
            ExtContent::Reply {
                text: text.to_owned(),
                reply_to,
            },
            ExtContent::SyncReply {
                to,
                text: text.to_owned(),
                reply_to,
            },
        ),
        (_, Some(_)) => ext_bodies(
            ExtContent::Message {
                text: text.to_owned(),
                reply_to,
                ttl_secs,
            },
            ExtContent::SyncMessage {
                to,
                text: text.to_owned(),
                reply_to,
                ttl_secs,
            },
        ),
    }
}

/// The contact's body and my devices' copy for `media`: `Media` and `SyncMedia`,
/// with or without a quote or a delay.
fn bodies_media(
    to: Fingerprint,
    media: &MediaRef,
    reply_to: Option<MessageRef>,
    ttl_secs: Option<u32>,
) -> (Body, Body) {
    ext_bodies(
        ExtContent::Media {
            media: media.clone(),
            reply_to,
            ttl_secs,
        },
        ExtContent::SyncMedia {
            to,
            media: media.clone(),
            reply_to,
            ttl_secs,
        },
    )
}

/// The contact's body and my devices' copy for the attachments `items`
/// with `caption`: `Attachments` and `SyncAttachments`, with or without a
/// quote or a delay.
fn bodies_attachments(
    to: Fingerprint,
    items: Vec<MediaRef>,
    caption: &str,
    reply_to: Option<MessageRef>,
    ttl_secs: Option<u32>,
) -> (Body, Body) {
    ext_bodies(
        ExtContent::Attachments {
            items: items.clone(),
            caption: caption.to_owned(),
            reply_to,
            ttl_secs,
        },
        ExtContent::SyncAttachments {
            to,
            items,
            caption: caption.to_owned(),
            reply_to,
            ttl_secs,
        },
    )
}

/// The `Body::Ext` of `ext` and of `copy`, their texts wiped: the
/// encoded bodies are the only copies left.
fn ext_bodies(mut ext: ExtContent, mut copy: ExtContent) -> (Body, Body) {
    let out = (ext.to_body(), copy.to_body());
    for c in [&mut ext, &mut copy] {
        if let ExtContent::Reply { text, .. }
        | ExtContent::SyncReply { text, .. }
        | ExtContent::Message { text, .. }
        | ExtContent::SyncMessage { text, .. }
        | ExtContent::Attachments { caption: text, .. }
        | ExtContent::SyncAttachments { caption: text, .. } = c
        {
            text.zeroize();
        }
    }
    out
}

/// Wipes the plaintext a body carries (text, or encoded `Ext` content).
fn wipe_body(body: &mut Body) {
    match body {
        Body::Text(t) | Body::SyncSent { text: t, .. } => t.zeroize(),
        Body::Ext { data, .. } => data.zeroize(),
        _ => {}
    }
}

/// A body built from stored plaintext, wiped when dropped (`reseal`).
pub(super) struct Plain(pub(super) Body);

impl Drop for Plain {
    fn drop(&mut self) {
        wipe_body(&mut self.0);
    }
}

impl Core {
    /// Sends the undelivered message `row_id` again (spec §5.6): its
    /// contact devices whose delivery is `NotDelivered` get a new packet
    /// with the **same** message identifier (the recipient dedups by it if
    /// the old one arrived after all) and an envelope dated `now` (a
    /// recipient refuses a too old one). The failed deliveries give way to
    /// new `Pending` ones; a device no longer in the contact's card is
    /// skipped, its delivery keeps its state. If no copy for my other
    /// devices had left this device, they are sealed again too. The
    /// message keeps its row and its time (`messages.at`). One transaction.
    ///
    /// A message with an attachment that is not fresh (spec partie B,
    /// "Renvoi des médias"; `attachment_jobs::attachments_ready` on `net`)
    /// is not sealed: its re-upload is planned (or waits for its guards)
    /// and the next automatic pass seals it once uploaded; nothing is
    /// returned. Either way the retry starts a new cycle of automatic
    /// resends (`auto_resends` back to 0).
    ///
    /// `NothingToRetry` if no delivery to the contact is `NotDelivered`
    /// (or no such sent message, or an ephemeral due at `now`: its text is
    /// gone, nothing is left to send); `NoSession` if no device is left to
    /// try.
    pub fn retry_message(
        &mut self,
        row_id: i64,
        now: u64,
        net: NetKind,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<Packet>> {
        self.ensure_active()?;
        let Core { store, device, .. } = self;
        let sealed = store.transaction(|tx| {
            let sealed = reseal(tx, device, row_id, net, now, rng)?;
            reset_auto_resends(tx, row_id)?;
            Ok(sealed)
        })?;
        let Some((packets, change)) = sealed else {
            return Ok(Vec::new());
        };
        self.note_changes([change]);
        Ok(packets)
    }

    /// `retry_message` for each `NotDelivered` message to `contact`, oldest
    /// first, in one transaction: how many were sealed again (`sent`) and
    /// how many wait for their attachments to upload again first
    /// (`uploading`, sealed by the automatic pass once uploaded), both
    /// starting a new cycle of automatic resends. An ephemeral due at `now`
    /// is left out. A message with no device left to try is skipped;
    /// `NoSession` (or `StaleCard`) if that is the case of every one.
    pub fn retry_all(
        &mut self,
        contact: &Fingerprint,
        now: u64,
        net: NetKind,
        rng: &mut impl CryptoRng,
    ) -> Result<RetryAllReport> {
        self.ensure_active()?;
        let Core { store, device, .. } = self;
        let (report, changes) = store.transaction(|tx| {
            tx.get_contact(*contact)?.ok_or(CoreError::UnknownContact)?;
            let rows: Vec<i64> = {
                let mut stmt = tx
                    .conn()
                    .prepare(
                        "SELECT m.id FROM messages m \
                         WHERE m.contact_fp = ?1 AND m.direction = ?2 AND m.status = ?3 \
                         AND (m.expire_at IS NULL OR m.expire_at > ?4) \
                         AND EXISTS (SELECT 1 FROM deliveries d \
                         WHERE d.message_id = m.message_id AND d.own = 0) \
                         ORDER BY m.at, m.id",
                    )
                    .map_err(map_err)?;
                stmt.query_map(
                    params![
                        contact.0.as_slice(),
                        Direction::Out as i64,
                        MessageStatus::NotDelivered as i64,
                        crate::store::to_i64(now)
                    ],
                    |r| r.get(0),
                )
                .map_err(map_err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(map_err)?
            };
            let mut report = RetryAllReport::default();
            let mut changes = Vec::new();
            let mut unreachable = None;
            for row in rows {
                match reseal(tx, device, row, net, now, rng) {
                    Ok(Some((_, change))) => {
                        reset_auto_resends(tx, row)?;
                        report.sent += 1;
                        changes.push(change);
                    }
                    Ok(None) => {
                        reset_auto_resends(tx, row)?;
                        report.uploading += 1;
                    }
                    // `StaleCard` wins over `NoSession`, whatever the order.
                    Err(CoreError::StaleCard) => unreachable = Some(CoreError::StaleCard),
                    Err(CoreError::NoSession) => {
                        unreachable.get_or_insert(CoreError::NoSession);
                    }
                    Err(e) => return Err(e),
                }
            }
            if report == RetryAllReport::default()
                && let Some(e) = unreachable
            {
                return Err(e);
            }
            Ok((report, changes))
        })?;
        self.note_changes(changes);
        Ok(report)
    }
}

/// What `Core::retry_all` did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetryAllReport {
    /// Messages sealed again.
    pub sent: u32,
    /// Messages whose attachments upload again (or wait to) before the
    /// automatic pass seals them.
    pub uploading: u32,
}

/// The contact's body and my devices' copy of my sent message `row`, built
/// again from what is stored: a reply keeps its reference (the original may
/// be deleted since), an ephemeral its delay, a media its reference, a
/// message with attachments (`message_attachments`) their current
/// references (`Attachments`, `SyncAttachments`, the text as caption). The
/// stored text is wiped from `row` and ends up in the two bodies only, both
/// wiped when dropped.
pub(super) fn stored_bodies(q: &impl Queries, row: &mut MessageRow) -> Result<(Plain, Plain)> {
    let contact = row.contact_fp;
    let items = match super::attachments::linked_refs(q, row.id) {
        Ok(items) => items,
        Err(e) => {
            row.body.zeroize();
            return Err(e);
        }
    };
    let (body, copy) = match &row.media {
        _ if !items.is_empty() => {
            bodies_attachments(contact, items, &row.body, row.reply_ref, row.ttl_secs)
        }
        Some(media) => bodies_media(contact, media, row.reply_ref, row.ttl_secs),
        None => bodies(contact, &row.body, row.reply_ref, row.ttl_secs),
    };
    row.body.zeroize();
    Ok((Plain(body), Plain(copy)))
}

/// Most messages `resend_unreceived` sends again in one go, and most
/// packets it seals for one contact in one day (Minor 13): a contact that
/// keeps changing devices cannot make me deposit 50 packets each time.
pub(super) const MAX_RESENT: u32 = 50;
/// Prefix of the per-contact resend budget: `(day, packets sealed that day)`.
const META_RESEND_BUDGET: &str = "resend_budget/";

fn resend_budget_key(fp: Fingerprint) -> String {
    let hex: String = fp.0.iter().map(|b| format!("{b:02x}")).collect();
    format!("{META_RESEND_BUDGET}{hex}")
}

/// Packets already sealed again for the contact `fp` on the day of `now`
/// (`resend_unreceived` and the automatic pass together), out of
/// `MAX_RESENT`.
pub(super) fn resend_budget_used(q: &impl Queries, fp: Fingerprint, now: u64) -> Result<u32> {
    Ok(match q.get_meta::<(u32, u32)>(&resend_budget_key(fp))? {
        Some((day, used)) if day == crate::mailbox::day_of(now) => used,
        _ => 0,
    })
}

/// Counts `packets` more sealed again for the contact `fp` on the day of
/// `now` (`resend_budget_used`).
pub(super) fn spend_resend_budget(
    q: &impl Queries,
    fp: Fingerprint,
    now: u64,
    packets: u32,
) -> Result<()> {
    let used = resend_budget_used(q, fp, now)?.saturating_add(packets);
    q.put_meta(&resend_budget_key(fp), &(crate::mailbox::day_of(now), used))
}

/// Sends my messages to the contact `fp` that no device of it received
/// again to its devices `new_devices`, after a card update added them (spec
/// §9: the contact changed devices, or restored from its phrase). Each one
/// goes with the **same** message identifier: the recipient dedups by it,
/// and acks a copy it already holds (from a rescue copy, say), so that its
/// receipt alone makes the message `Received` here.
///
/// A message goes again when it was sealed for a contact device from this
/// device (a copy synced from another of my devices is that device's to
/// resend), no contact delivery nor rescue packet of it is `Received`, it
/// is younger than `MAX_AGE_SECS` and is not an ephemeral due at `now`. At
/// most `MAX_RESENT`, oldest first, and at most `MAX_RESENT` packets for
/// this contact per day, all calls together.
///
/// A `REQUEST_ACCEPTED` read before the card excludes the messages it
/// lists (they are `Received`). In an acceptance through rescue (spec §7.7)
/// the card comes first, in the invite, so those messages are resealed too;
/// the list that follows cancels them: `delivery::mark_replayed` and
/// `mark_received_by_fingerprint` make every contact delivery of a listed
/// message `Received` and take its packet out of the send queue. Both
/// packets come in the same introduction mailbox, and barking-net deposits
/// only receipts after an introduction fetch, so the cancelled packets
/// never leave unless the list reaches me in a later sync. Each packet gets a new `Pending`
/// delivery (the earlier ones keep theirs); the envelope is dated `now`, as
/// for `retry_message` (a recipient refuses a too old one), and no copy goes
/// to my other devices (they have theirs). The changes are noted.
///
/// Runs in the receive transaction: a device it cannot seal for is skipped,
/// a blocked contact gets nothing, only storage errors are returned.
/// Returns how many messages were sent again.
pub(super) fn resend_unreceived(
    q: &impl Queries,
    device: &DeviceKeys,
    fp: Fingerprint,
    new_devices: &[DeviceId],
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<u32> {
    if new_devices.is_empty() || q.block_state(fp)?.blocked {
        return Ok(0);
    }
    let rows: Vec<i64> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT m.id FROM messages m \
                 WHERE m.contact_fp = ?1 AND m.direction = ?2 AND m.status <> ?3 \
                 AND m.at > ?4 AND (m.expire_at IS NULL OR m.expire_at > ?5) \
                 AND EXISTS (SELECT 1 FROM deliveries d \
                 WHERE d.message_id = m.message_id AND d.own = 0) \
                 AND NOT EXISTS (SELECT 1 FROM deliveries d \
                 WHERE d.message_id = m.message_id AND d.own = 0 AND d.status = ?3) \
                 AND NOT EXISTS (SELECT 1 FROM rescue_packets p \
                 JOIN rescue_packet_messages rm ON rm.packet_id = p.packet_id \
                 WHERE rm.message_id = m.message_id AND p.status = ?3) \
                 ORDER BY m.at, m.id LIMIT ?6",
            )
            .map_err(map_err)?;
        stmt.query_map(
            params![
                fp.0.as_slice(),
                Direction::Out as i64,
                MessageStatus::Received as i64,
                crate::store::to_i64(now.saturating_sub(MAX_AGE_SECS)),
                crate::store::to_i64(now),
                MAX_RESENT,
            ],
            |r| r.get(0),
        )
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?
    };
    let target = Target::ContactDevices(fp, new_devices.to_vec());
    let used = resend_budget_used(q, fp, now)?;
    let mut spent = 0u32;
    let mut resent = 0u32;
    for row_id in rows {
        if used.saturating_add(spent) >= MAX_RESENT {
            break;
        }
        let Some(mut row) = q.message_by_row(row_id)? else {
            continue;
        };
        let message_id = row.message_id;
        let (body, _copy) = stored_bodies(q, &mut row)?;
        let sealed = seal_for(
            q,
            device,
            &target,
            &body.0,
            message_id,
            SealTime::at(now),
            rng,
        )?;
        if sealed.is_empty() {
            continue;
        }
        for (packet, peer) in &sealed {
            let size = delivery::packet_size(packet);
            q.add_delivery(message_id, packet.id, *peer, false, now, size)?;
            route::record_sealed(q, packet, now)?;
        }
        delivery::recompute_message_status(q, message_id)?;
        q.note_change(fp, row_id);
        resent += 1;
        spent = spent.saturating_add(u32::try_from(sealed.len()).unwrap_or(u32::MAX));
    }
    if resent > 0 {
        spend_resend_budget(q, fp, now, spent)?;
    }
    Ok(resent)
}

/// The new sealing of `retry_message`, inside the caller's transaction,
/// with the message's change. Seals before writing anything else: a
/// `NoSession` leaves the message as it was. The failed deliveries are
/// replaced with their route steps: only the latest attempt is known.
/// `None` when an attachment of it uploads again first, or waits to
/// (`attachments_ready` on `net`): nothing sealed, the automatic pass seals
/// it once uploaded. Nothing is planned for a message `reseal_failed` could
/// not seal (`check_resealable`).
fn reseal(
    q: &impl Queries,
    device: &DeviceKeys,
    row_id: i64,
    net: NetKind,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<Option<(Vec<Packet>, delivery::Change)>> {
    check_resealable(q, row_id, false, now)?;
    if let ResendReady::Waiting { .. } = attachments_ready(q, row_id, net, now)? {
        return Ok(None);
    }
    reseal_failed(q, device, row_id, false, now, rng).map(Some)
}

/// A manual Retry starts a new cycle of automatic resends: the message
/// has none behind it (`auto_resends`, `auto_resent_at`) and no stop
/// logged (`auto_stopped_at`).
fn reset_auto_resends(q: &impl Queries, row_id: i64) -> Result<()> {
    q.conn()
        .execute(
            "UPDATE messages SET auto_resends = 0, auto_resent_at = NULL, auto_stopped_at = NULL \
             WHERE id = ?1",
            params![row_id],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Turns every lost contact delivery of the message `row_id` into
/// `NotDelivered` (`expired_at` = its sealing plus the packet lifetime,
/// when it expired), leaving the ones already failed alone, and recomputes
/// the message (`delivery::recompute_failed`). Returns its change and its
/// failure notice, both empty if nothing is lost at `now`. The automatic
/// pass ends this way a message it will not send again (at its cap, or to
/// a silent contact): it then waits for a manual Retry
/// (`lost_delivery_sql`), and the user is told.
pub(super) fn fail_lost(q: &impl Queries, row_id: i64, now: u64) -> Result<delivery::Failed> {
    let Some(message_id) = q
        .conn()
        .query_row(
            "SELECT message_id FROM messages WHERE id = ?1 AND direction = ?2",
            params![row_id, Direction::Out as i64],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()
        .map_err(map_err)?
    else {
        return Ok(delivery::Failed::default());
    };
    let failed = q
        .conn()
        .execute(
            &format!(
                "UPDATE deliveries AS d SET status = ?3, expired_at = d.sealed_at + {ttl} \
                 WHERE d.message_id = ?1 AND {lost}",
                ttl = DEFAULT_TTL_SECS,
                lost = auto_resend::lost_delivery_sql("?2"),
            ),
            params![
                message_id.as_slice(),
                to_i64(now),
                MessageStatus::NotDelivered as i64
            ],
        )
        .map_err(map_err)?;
    if failed == 0 {
        return Ok(delivery::Failed::default());
    }
    delivery::recompute_failed(q, MessageId(arr(message_id)?), now)
}

/// The failed (and, with `include_lost`, lost at `now`) contact
/// deliveries of the message `message_id`, as (packet, device): those
/// `reseal_failed` replaces.
fn failed_deliveries(
    q: &impl Queries,
    message_id: MessageId,
    include_lost: bool,
    now: u64,
) -> Result<Vec<(PacketId, DeviceId)>> {
    let mut stmt = q
        .conn()
        .prepare(&format!(
            "SELECT d.packet_id, d.device FROM deliveries d \
             WHERE d.message_id = ?1 AND d.own = 0 \
             AND (d.status = ?2 OR (?4 AND {lost}))",
            lost = auto_resend::lost_delivery_sql("?3"),
        ))
        .map_err(map_err)?;
    let rows: Vec<(Vec<u8>, Vec<u8>)> = stmt
        .query_map(
            params![
                message_id.0.as_slice(),
                MessageStatus::NotDelivered as i64,
                to_i64(now),
                include_lost
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?;
    rows.into_iter()
        .map(|(p, d)| Ok((PacketId(arr(p)?), DeviceId(arr(d)?))))
        .collect()
}

/// Whether `seal_for` could seal for the device `peer` of the contact `fp`
/// at `now`: in the contact's card, and either its chosen session (most
/// recently received, else most recently created) answered already, or a
/// bundle of it fresh enough for an Initial (`bundle_stale`). A device
/// whose keys make the handshake fail is not foreseen here.
fn reachable(q: &impl Queries, fp: Fingerprint, peer: DeviceId, now: u64) -> Result<bool> {
    let Some(contact) = q.get_contact(fp)? else {
        return Ok(false);
    };
    let card = load_card(&contact.card)?;
    let Some(cert) = card.devices.certs.iter().find(|c| c.device.id() == peer) else {
        return Ok(false);
    };
    let chosen = q
        .sessions_for(fp, peer)?
        .into_iter()
        .max_by_key(|s| (s.last_rx, s.created_at));
    if chosen.is_some_and(|s| s.pending_initial.is_none()) {
        return Ok(true);
    }
    Ok(contacts::effective_bundle(q, fp, peer)?
        .is_some_and(|vb| vb.bundle.device == cert.device && !bundle_stale(vb.issued_at, now)))
}

/// Checks, before anything is planned or sealed, that `reseal_failed`
/// would seal my message `row_id` at `now` (`include_lost` as there): a
/// sent message, sealed (not `Uploading`), not an ephemeral due, with a
/// failed (or lost) contact delivery (`NothingToRetry` otherwise), one of
/// whose devices `seal_for` can still reach (`reachable`; otherwise
/// `NoSession` or `StaleCard`, as `nothing_sealed` tells). The automatic
/// pass and a manual Retry call it before planning any re-upload: a
/// message that cannot leave never charges the re-upload budget.
pub(super) fn check_resealable(
    q: &impl Queries,
    row_id: i64,
    include_lost: bool,
    now: u64,
) -> Result<()> {
    let found: Option<(Vec<u8>, Vec<u8>)> = q
        .conn()
        .query_row(
            "SELECT contact_fp, message_id FROM messages WHERE id = ?1 AND direction = ?2 \
             AND status <> ?3 AND (expire_at IS NULL OR expire_at > ?4)",
            params![
                row_id,
                Direction::Out as i64,
                MessageStatus::Uploading as i64,
                to_i64(now)
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(map_err)?;
    let Some((contact, message_id)) = found else {
        return Err(CoreError::NothingToRetry);
    };
    let contact = Fingerprint(arr(contact)?);
    let failed = failed_deliveries(q, MessageId(arr(message_id)?), include_lost, now)?;
    if failed.is_empty() {
        return Err(CoreError::NothingToRetry);
    }
    for (_, peer) in failed {
        if reachable(q, contact, peer, now)? {
            return Ok(());
        }
    }
    Err(nothing_sealed(q, contact, now)?)
}

/// `reseal` that may also take the deliveries lost at `now`
/// (`include_lost`, the automatic pass; `lost_delivery_sql`) for failed
/// ones: a message may mix both, and each gives way to a new `Pending`
/// delivery. Without it, only the `NotDelivered` ones go again (manual
/// Retry). The message keeps its identifier. Its attachments uploaded
/// again since it was last sealed are logged (`AttachmentStored { again:
/// true }`, `attachments::log_uploaded_again`), once.
pub(super) fn reseal_failed(
    q: &impl Queries,
    device: &DeviceKeys,
    row_id: i64,
    include_lost: bool,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<(Vec<Packet>, delivery::Change)> {
    let Some(mut row) = q
        .message_by_row(row_id)?
        .filter(|m| m.direction == Direction::Out)
    else {
        return Err(CoreError::NothingToRetry);
    };
    // An ephemeral due here is never sent again: its text is to be erased.
    // A message whose attachments are still uploading was never sealed.
    if !ephemeral::is_live(row.expire_at, now) || row.status == MessageStatus::Uploading {
        row.body.zeroize();
        return Err(CoreError::NothingToRetry);
    }
    let contact = row.contact_fp;
    let message_id = row.message_id;
    let (body, copy) = stored_bodies(q, &mut row)?;
    let (body, copy) = (&body.0, &copy.0);
    let failed = failed_deliveries(q, message_id, include_lost, now)?;
    if failed.is_empty() {
        return Err(CoreError::NothingToRetry);
    }
    let last_sealed: Option<i64> = q
        .conn()
        .query_row(
            "SELECT max(sealed_at) FROM deliveries WHERE message_id = ?1 AND own = 0",
            params![message_id.0.as_slice()],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    let devices: Vec<DeviceId> = failed.iter().map(|(_, d)| *d).collect();
    // Devices out of the contact's card are left out by `ContactDevices`.
    let sealed = seal_for(
        q,
        device,
        &Target::ContactDevices(contact, devices),
        body,
        message_id,
        SealTime::at(now),
        rng,
    )?;
    if sealed.is_empty() {
        return Err(nothing_sealed(q, contact, now)?);
    }
    for (packet, peer) in &sealed {
        for (old, _) in failed.iter().filter(|(_, d)| d == peer) {
            delivery::remove_delivery(q, *old)?;
        }
        let size = delivery::packet_size(packet);
        q.add_delivery(message_id, packet.id, *peer, false, now, size)?;
        route::record_sealed(q, packet, now)?;
    }
    let mut out: Vec<Packet> = sealed.into_iter().map(|(p, _)| p).collect();
    // My other devices: sealed again only if no copy had left this device.
    let own: Vec<(Vec<u8>, i64, bool)> = {
        let mut stmt = q
            .conn()
            .prepare(
                "SELECT d.packet_id, d.status, o.deposit_tried_at IS NOT NULL \
                 FROM deliveries d LEFT JOIN outbox o ON o.packet_id = d.packet_id \
                 WHERE d.message_id = ?1 AND d.own = 1",
            )
            .map_err(map_err)?;
        stmt.query_map(params![message_id.0.as_slice()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)?
    };
    if !own
        .iter()
        .any(|(_, s, tried)| delivery::may_have_left(*s, *tried))
    {
        for (packet, _, _) in own {
            delivery::remove_delivery(q, PacketId(arr(packet)?))?;
        }
        out.extend(sync::seal_to_own(
            q,
            device,
            copy,
            SyncKind::Sent,
            message_id,
            SealTime::at(now),
            rng,
        )?);
    }
    super::attachments::log_uploaded_again(q, row_id, contact, last_sealed.map(to_u64), now)?;
    delivery::recompute_message_status(q, message_id)?;
    Ok((out, (contact, row_id)))
}

#[cfg(test)]
mod wipe_tests {
    use super::*;

    /// The bodies a retry builds from the stored text are wiped once
    /// sealed (`reseal`): no plaintext copy outlives it.
    #[test]
    fn plain_bodies_are_wiped() {
        let to = Fingerprint([3; 32]);
        let reply_to = MessageRef {
            id: [1; 16],
            by_sender: true,
        };
        let mut all = Vec::new();
        for (reply_to, ttl) in [
            (None, None),
            (Some(reply_to), None),
            (None, Some(300)),
            (Some(reply_to), Some(300)),
        ] {
            let (body, copy) = bodies(to, "secret", reply_to, ttl);
            all.extend([body, copy]);
        }
        for mut b in all {
            wipe_body(&mut b);
            match b {
                Body::Text(t) | Body::SyncSent { text: t, .. } => assert!(t.is_empty()),
                Body::Ext { data, .. } => assert!(data.is_empty()),
                _ => unreachable!(),
            }
        }
    }
}
