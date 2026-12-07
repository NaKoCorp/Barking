//! Log-write limiters for events a third party can trigger at will.
//! Rejected frames, undecryptable packets, duplicates: at most one entry
//! per type and per reason every `NOISY_EVENT_LOG_INTERVAL_SECS`, in memory
//! only (a reopen starts from zero). Events a contact triggers (a session,
//! a new card, a new bundle): at most one entry per contact and per type
//! every `PER_CONTACT_LOG_INTERVAL_SECS`, the others counted on it, in the
//! store (spec B5).

use super::{log, log_about};
use crate::Result;
use crate::identity::root::Fingerprint;
use crate::packet::PacketId;
use crate::store::Queries;
use crate::transparency::TransparencyEvent;

/// Interval, per contact and per type, between two entries of an event
/// that contact triggers (`log_per_contact`).
pub const PER_CONTACT_LOG_INTERVAL_SECS: u64 = 3_600;

/// Minimum interval, per noisy event type and per reason, between
/// two log entries.
pub const NOISY_EVENT_LOG_INTERVAL_SECS: u64 = 60;

/// Last log write per key (type, reason). The reasons are fixed
/// core texts: the number of keys is bounded.
#[derive(Default)]
pub(super) struct LogLimiter {
    last: Vec<(u8, String, u64)>,
}

/// Grouping key of a noisy event; `None`: never grouped.
fn key(e: &TransparencyEvent) -> Option<(u8, &str)> {
    match e {
        TransparencyEvent::FrameRejected { reason } => Some((0, reason)),
        TransparencyEvent::DecryptFailed { reason, .. } => Some((1, reason)),
        TransparencyEvent::DuplicateIgnored { .. } => Some((2, "")),
        _ => None,
    }
}

impl LogLimiter {
    /// `true` if `e` must be written at `now`; the write is then counted
    /// (if the transaction writing it fails, the entry is lost: at most
    /// one per interval).
    fn admit(&mut self, e: &TransparencyEvent, now: u64) -> bool {
        let Some((kind, reason)) = key(e) else {
            return true;
        };
        match self
            .last
            .iter_mut()
            .find(|(k, r, _)| *k == kind && r == reason)
        {
            Some((_, _, last)) => {
                if now.saturating_sub(*last) < NOISY_EVENT_LOG_INTERVAL_SECS {
                    return false;
                }
                *last = now;
            }
            None => self.last.push((kind, reason.to_owned(), now)),
        }
        true
    }
}

/// Logs `e`, unless it is noisy and an entry of the same type and
/// same reason was written less than one interval ago.
pub(super) fn log_limited(
    q: &impl Queries,
    limiter: &mut LogLimiter,
    at: u64,
    packet: Option<PacketId>,
    e: &TransparencyEvent,
) -> Result<()> {
    if limiter.admit(e, at) {
        log(q, at, packet, e)?;
    }
    Ok(())
}

/// Events written at most once per contact (`fp`) and hour: those a
/// contact triggers at will, the automatic resends to a contact and
/// their stops, and the attachments stored and erased for a contact (spec
/// pièces jointes, parties A and B: "par contact et par heure, comme les
/// autres", spec B5).
fn per_contact(e: &TransparencyEvent) -> bool {
    matches!(
        e,
        TransparencyEvent::SessionEstablished { .. }
            | TransparencyEvent::ContactCardUpdated { .. }
            | TransparencyEvent::BundleUpdated { .. }
            | TransparencyEvent::AutoResent { .. }
            | TransparencyEvent::AutoReinvited { .. }
            | TransparencyEvent::AutoResendStopped { .. }
            | TransparencyEvent::AttachmentStored { .. }
            | TransparencyEvent::AttachmentErased { .. }
    )
}

/// Whether `new` may be counted on the entry `old` of the same type: a
/// stop of the automatic resends only on one of the same reason, so that
/// a contact fallen silent is never hidden behind a cap reached; an
/// attachment stored again only on one stored again, so that a re-upload
/// is never hidden behind a first upload.
fn groups_with(old: &TransparencyEvent, new: &TransparencyEvent) -> bool {
    match (old, new) {
        (
            TransparencyEvent::AutoResendStopped { reason: a, .. },
            TransparencyEvent::AutoResendStopped { reason: b, .. },
        ) => a == b,
        (
            TransparencyEvent::AttachmentStored { again: a, .. },
            TransparencyEvent::AttachmentStored { again: b, .. },
        ) => a == b,
        _ => true,
    }
}

/// Logs `e`, triggered by the contact `fp` (or by one of my devices, `fp`
/// then my own fingerprint), dated `now`. A session, a new card or a new
/// bundle, an automatic resend or its stop is written at most once per
/// contact, type and `PER_CONTACT_LOG_INTERVAL_SECS`: within that time the
/// latest entry of that type counts one more instead (a card's added and
/// removed devices summed, so that a later update cannot hide a
/// replacement), unless it cannot hold it (`groups_with`). Any other event
/// is written as is.
pub(super) fn log_per_contact(
    q: &impl Queries,
    fp: Fingerprint,
    e: &TransparencyEvent,
    now: u64,
) -> Result<()> {
    if per_contact(e) {
        let after = now.saturating_sub(PER_CONTACT_LOG_INTERVAL_SECS);
        if let Some((id, bytes)) = q.latest_event_about(fp, e.kind(), after)? {
            let old = postcard::from_bytes::<TransparencyEvent>(&bytes).ok();
            if old.as_ref().is_none_or(|old| groups_with(old, e)) {
                let merged = old
                    .map(|old| merge(old, e))
                    .and_then(|m| postcard::to_allocvec(&m).ok())
                    .unwrap_or(bytes);
                return q.bump_event(id, &merged);
            }
        }
    }
    log_about(q, now, None, Some(fp), e)
}

/// The entry `old` once `new`, of the same type, is counted on it: a card
/// update sums the devices added and removed, under the newest alias; any
/// other keeps the first event.
fn merge(old: TransparencyEvent, new: &TransparencyEvent) -> TransparencyEvent {
    match (old, new) {
        (
            TransparencyEvent::ContactCardUpdated {
                contact,
                added,
                removed,
                ..
            },
            TransparencyEvent::ContactCardUpdated {
                alias,
                added: more,
                removed: fewer,
                ..
            },
        ) => TransparencyEvent::ContactCardUpdated {
            contact,
            alias: alias.clone(),
            added: added.saturating_add(*more),
            removed: removed.saturating_add(*fewer),
        },
        (old, _) => old,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(reason: &str) -> TransparencyEvent {
        TransparencyEvent::DecryptFailed {
            packet_id: PacketId([0; 16]),
            reason: reason.into(),
        }
    }

    #[test]
    fn merged_card_updates_keep_a_replacement_visible() {
        let fp = crate::identity::root::Fingerprint([3; 32]);
        let update = |alias: &str, added, removed| TransparencyEvent::ContactCardUpdated {
            contact: fp,
            alias: alias.into(),
            added,
            removed,
        };
        assert_eq!(
            merge(update("a", 0, 0), &update("b", 1, 1)),
            update("b", 1, 1)
        );
        assert_eq!(
            merge(update("a", 2, 0), &update("a", u32::MAX, 3)),
            update("a", u32::MAX, 3)
        );
        let session = |initiator| TransparencyEvent::SessionEstablished {
            contact: fp,
            device: crate::identity::device::DeviceId([1; 16]),
            initiator,
            post_quantum: true,
        };
        assert_eq!(merge(session(true), &session(false)), session(true));
    }

    #[test]
    fn a_reupload_is_never_counted_on_a_first_upload() {
        let fp = crate::identity::root::Fingerprint([3; 32]);
        let stored = |again| TransparencyEvent::AttachmentStored {
            contact: fp,
            kind: 5,
            nodes: 2,
            expires_at: 10,
            bytes_before: 1,
            bytes_after: 1,
            stripped: 0,
            again,
        };
        assert!(per_contact(&stored(false)));
        assert!(per_contact(&TransparencyEvent::AttachmentErased {
            contact: fp,
            nodes: 3
        }));
        assert!(groups_with(&stored(false), &stored(false)));
        assert!(groups_with(&stored(true), &stored(true)));
        assert!(!groups_with(&stored(false), &stored(true)));
        assert!(!groups_with(&stored(true), &stored(false)));
    }

    #[test]
    fn one_entry_per_kind_and_reason_per_interval() {
        let mut l = LogLimiter::default();
        assert!(l.admit(&failed("a"), 100));
        assert!(!l.admit(&failed("a"), 159));
        assert!(l.admit(&failed("b"), 159));
        assert!(l.admit(&failed("a"), 160));
        let rejected = TransparencyEvent::FrameRejected { reason: "a".into() };
        assert!(l.admit(&rejected, 160));
        let opened = TransparencyEvent::AckVerified {
            for_packet: PacketId([0; 16]),
        };
        assert!(l.admit(&opened, 160));
        assert!(l.admit(&opened, 160));
    }
}
