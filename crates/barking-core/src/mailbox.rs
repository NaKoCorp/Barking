//! Rotating mailboxes: a 16-byte identifier that changes
//! every day and that only the two correspondents can compute.

use crate::contact::Intro;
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
/// signing key blinded for the day and from its identity's introduction
/// secret (`barking_packet::intro_mailbox`), so its owner proves it to a
/// node without showing its long-term keys nor the secret, and a holder of
/// a card whose secret was renewed no longer finds it. `None` for a signing
/// key that is not a valid point of large order.
pub fn intro_mailbox(recipient: &DevicePublic, day: u32, intro: &Intro) -> Option<MailboxId> {
    barking_packet::intro_mailbox(&recipient.sig, day, &intro.secret)
}

/// Introduction mailbox of a rescue device (spec §7.3 of the recovery
/// design): its blinded key alone, which only the holders of its
/// certificate know (`barking_packet::rescue_mailbox`).
pub fn rescue_mailbox(rescue: &DevicePublic, day: u32) -> Option<MailboxId> {
    barking_packet::rescue_mailbox(&rescue.sig, day)
}

/// Entries `IntroMemo` holds at most before starting over: my device's and
/// my rescue device's keys over the accepted days, with room to spare.
const INTRO_MEMO_MAX: usize = 128;

/// The introduction mailboxes already computed (`intro_mailbox` and
/// `rescue_mailbox`, a scalar multiplication each), by signing key, day
/// and secret (none for a rescue device): receiving a packet checks
/// it against every accepted day of my keys, and an attacker can fill my
/// introduction mailbox. Public values only (what a node is told).
#[derive(Debug, Default)]
pub(crate) struct IntroMemo {
    known: std::collections::HashMap<MemoKey, Option<MailboxId>>,
    computed: u32,
}

/// Signing key, day and introduction secret (`None`: a rescue mailbox).
type MemoKey = ([u8; 32], u32, Option<Intro>);

impl IntroMemo {
    /// `intro_mailbox(recipient, day, intro)`, computed once.
    pub(crate) fn get(
        &mut self,
        recipient: &DevicePublic,
        day: u32,
        intro: &Intro,
    ) -> Option<MailboxId> {
        self.memo((recipient.sig, day, Some(*intro)), || {
            intro_mailbox(recipient, day, intro)
        })
    }

    /// `rescue_mailbox(rescue, day)`, computed once.
    pub(crate) fn get_rescue(&mut self, rescue: &DevicePublic, day: u32) -> Option<MailboxId> {
        self.memo((rescue.sig, day, None), || rescue_mailbox(rescue, day))
    }

    fn memo(
        &mut self,
        key: MemoKey,
        compute: impl FnOnce() -> Option<MailboxId>,
    ) -> Option<MailboxId> {
        if let Some(m) = self.known.get(&key) {
            return *m;
        }
        if self.known.len() >= INTRO_MEMO_MAX {
            self.known.clear();
        }
        self.computed = self.computed.saturating_add(1);
        let m = compute();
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
    const INTRO: Intro = crate::contact::TEST_INTRO;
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
        assert_ne!(
            intro_mailbox(&p, 5, &INTRO).unwrap(),
            intro_mailbox(&p, 6, &INTRO).unwrap()
        );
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
            intro_mailbox(&device(3, 4), 5, &INTRO),
            intro_mailbox(&device(3, 5), 5, &INTRO)
        );
    }

    #[test]
    fn intro_mailbox_changes_with_sig() {
        assert_ne!(
            intro_mailbox(&device(3, 4), 5, &INTRO).unwrap(),
            intro_mailbox(&device(9, 4), 5, &INTRO).unwrap()
        );
    }

    /// A signing key that is no valid point has no intro mailbox.
    #[test]
    fn intro_mailbox_refuses_invalid_key() {
        let mut p = device(3, 4);
        p.sig = [0; 32];
        p.sig[0] = 1; // the identity: small order
        assert_eq!(intro_mailbox(&p, 5, &INTRO), None);
        assert_eq!(rescue_mailbox(&p, 5), None);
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
        // Same vector as `barking_packet`'s `rescue_mailbox_vector`.
        assert_eq!(
            hex(rescue_mailbox(&device(3, 4), 20000).unwrap()),
            "521335eae237493a9311860c7cf1e3ee"
        );
        // Same vector as `barking_packet`'s `intro_mailbox_vector`.
        let intro = Intro {
            secret: core::array::from_fn(|i| i as u8),
            at: 0,
        };
        assert_eq!(
            hex(intro_mailbox(&device(3, 4), 20000, &intro).unwrap()),
            "b8dc228494173b00490e974af0dec5b8"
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
