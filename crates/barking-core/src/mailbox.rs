//! Rotating mailboxes: a 16-byte identifier that changes
//! every day and that only the two correspondents can compute.

use crate::crypto::labels;
use crate::identity::{DeviceId, DevicePublic};

pub use barking_packet::MailboxId;

fn truncate(full: &[u8; 32]) -> MailboxId {
    let mut out = [0u8; 16];
    out.copy_from_slice(&full[..16]);
    MailboxId(out)
}

/// Day number (`now / 86400`).
pub fn day_of(now: u64) -> u32 {
    u32::try_from(now / 86400).unwrap_or(u32::MAX)
}

/// Previous day, current day and next day, saturating at 0.
pub fn candidate_days(now: u64) -> [u32; 3] {
    let d = day_of(now);
    [d.saturating_sub(1), d, d.saturating_add(1)]
}

/// Session mailbox of a recipient for a given day.
pub fn session_mailbox(secret: &[u8; 32], recipient: &DeviceId, day: u32) -> MailboxId {
    let mut h = blake3::Hasher::new_keyed(secret);
    h.update(labels::MAILBOX);
    h.update(&recipient.0);
    h.update(&day.to_be_bytes());
    truncate(h.finalize().as_bytes())
}

/// Introduction mailbox, for the first message: derived from the device
/// signing key blinded for the day (`barking_packet::intro_mailbox`), so
/// its owner proves it to a node without showing its long-term keys.
/// `None` for a signing key that is not a valid point of large order.
pub fn intro_mailbox(recipient: &DevicePublic, day: u32) -> Option<MailboxId> {
    barking_packet::intro_mailbox(&recipient.sig, day)
}

/// Entries `IntroMemo` holds at most before starting over: my device's and
/// my rescue device's keys over the accepted days, with room to spare.
const INTRO_MEMO_MAX: usize = 128;

/// The introduction mailboxes already computed (`intro_mailbox`, a scalar
/// multiplication each), by signing key and day: receiving a packet checks
/// it against every accepted day of my keys, and an attacker can fill my
/// introduction mailbox. Public values only (what a node is told).
#[derive(Debug, Default)]
pub(crate) struct IntroMemo {
    known: std::collections::HashMap<([u8; 32], u32), Option<MailboxId>>,
    computed: u32,
}

impl IntroMemo {
    /// `intro_mailbox(recipient, day)`, computed once.
    pub(crate) fn get(&mut self, recipient: &DevicePublic, day: u32) -> Option<MailboxId> {
        let key = (recipient.sig, day);
        if let Some(m) = self.known.get(&key) {
            return *m;
        }
        if self.known.len() >= INTRO_MEMO_MAX {
            self.known.clear();
        }
        self.computed = self.computed.saturating_add(1);
        let m = intro_mailbox(recipient, day);
        self.known.insert(key, m);
        m
    }

    /// Mailboxes computed so far (tests).
    #[cfg(test)]
    pub(crate) fn computed(&self) -> u32 {
        self.computed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: DeviceId = DeviceId([1; 16]);
    const B: DeviceId = DeviceId([2; 16]);

    #[test]
    fn same_for_both_parties() {
        let s = [7u8; 32];
        assert_eq!(session_mailbox(&s, &A, 5), session_mailbox(&s, &A, 5));
    }

    /// A device with the signing key of `seed` and the X25519 key `dh`.
    fn device(seed: u8, dh: u8) -> DevicePublic {
        DevicePublic {
            sig: ed25519_dalek::SigningKey::from_bytes(&[seed; 32])
                .verifying_key()
                .to_bytes(),
            dh: [dh; 32],
        }
    }

    #[test]
    fn changes_every_day() {
        let s = [7u8; 32];
        assert_ne!(session_mailbox(&s, &A, 5), session_mailbox(&s, &A, 6));
        let p = device(3, 4);
        assert_ne!(intro_mailbox(&p, 5).unwrap(), intro_mailbox(&p, 6).unwrap());
    }

    #[test]
    fn direction_matters() {
        let s = [7u8; 32];
        assert_ne!(session_mailbox(&s, &A, 5), session_mailbox(&s, &B, 5));
        assert_ne!(
            session_mailbox(&s, &A, 5),
            session_mailbox(&[8u8; 32], &A, 5)
        );
    }

    /// Spec B3: the key-agreement key no longer enters the intro mailbox.
    #[test]
    fn intro_ignores_dh_key() {
        assert_eq!(
            intro_mailbox(&device(3, 4), 5),
            intro_mailbox(&device(3, 5), 5)
        );
    }

    #[test]
    fn intro_mailbox_changes_with_sig() {
        assert_ne!(
            intro_mailbox(&device(3, 4), 5).unwrap(),
            intro_mailbox(&device(9, 4), 5).unwrap()
        );
    }

    /// A signing key that is no valid point has no intro mailbox.
    #[test]
    fn intro_mailbox_refuses_invalid_key() {
        let mut p = device(3, 4);
        p.sig = [0; 32];
        p.sig[0] = 1; // the identity: small order
        assert_eq!(intro_mailbox(&p, 5), None);
    }

    /// Mailbox ids are on the wire: any change to their derivation breaks
    /// interoperability. Pinned outputs guard against silent drift.
    #[test]
    fn pinned_vectors() {
        let hex = |m: MailboxId| data_encoding::HEXLOWER.encode(&m.0);
        assert_eq!(
            hex(session_mailbox(&[1; 32], &B, 20000)),
            "d5466435d9e45ee4c773e3468cf8b1dd"
        );
        // Same vector as `barking_packet`'s `intro_mailbox_vector`.
        assert_eq!(
            hex(intro_mailbox(&device(3, 4), 20000).unwrap()),
            "521335eae237493a9311860c7cf1e3ee"
        );
        assert_eq!(day_of(20000 * 86400 + 86399), 20000);
        assert_eq!(day_of(1_800_000_000), 20833);
    }

    #[test]
    fn candidates_cover_skew() {
        assert_eq!(candidate_days(86400 * 10 + 5), [9, 10, 11]);
        assert_eq!(candidate_days(0), [0, 0, 1]);
        assert_eq!(day_of(86399), 0);
        assert_eq!(day_of(86400), 1);
    }
}
