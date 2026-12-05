//! Contact requests and invites: the requests received from unknown
//! senders (accept, refuse, block, hide), and the invite I send to a contact
//! who has not added me yet.

use barking_core::contact::is_default_ignorable;
use barking_core::identity::root::Fingerprint;
use barking_core::{
    ContactRequest, ContactSummary, CoreError, InviteState, RequestOverflow as CoreOverflow,
    parse_fingerprint,
};
use unicode_normalization::UnicodeNormalization;

use crate::device::{Device, device_taken, now};
use crate::{BarkingError, guard};

/// A pending request, as shown to the user.
#[derive(Debug, uniffi::Record)]
pub struct ContactRequestInfo {
    pub fingerprint: String,
    /// The name the requester declares (unverified).
    pub display_name: String,
    pub first_seen: u64,
    pub last_seen: u64,
    /// Invites received from this sender.
    pub invite_count: u32,
    /// Messages held until the request is accepted.
    pub pending_messages: u32,
    /// Hidden by the user on this device.
    pub hidden: bool,
    /// Not shown to the user yet.
    pub unseen: bool,
    /// The declared name equals (ignoring case) the alias or the name of a
    /// contact that is not blocked.
    pub name_clash: bool,
    /// The request came (at least once) through a rescue copy (spec §11.2:
    /// "Arrivée par la voie de secours").
    #[uniffi(default = false)]
    pub via_rescue: bool,
    /// Messages of its rescue copies held until the request is accepted.
    #[uniffi(default = 0)]
    pub held_count: u32,
}

/// What a full list of requests did to new senders since the Invitations
/// screen was last opened (spec B8): requests never opened removed to make
/// room, invitations ignored for lack of room.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RequestOverflow {
    pub evicted: u32,
    pub ignored: u32,
}

impl From<CoreOverflow> for RequestOverflow {
    fn from(o: CoreOverflow) -> Self {
        Self {
            evicted: o.evicted,
            ignored: o.ignored,
        }
    }
}

/// State of the invite I sent to a contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum InviteStatus {
    /// No invite sent.
    None,
    /// Sent at `at`, no answer yet.
    Sent { at: u64 },
    /// Sent at `at`, refused or no answer before it expired.
    Unanswered { at: u64 },
    /// Accepted; `at` is when I learned it.
    Accepted { at: u64 },
}

impl From<InviteState> for InviteStatus {
    fn from(s: InviteState) -> Self {
        match s {
            InviteState::None => InviteStatus::None,
            InviteState::Sent { at } => InviteStatus::Sent { at },
            InviteState::Unanswered { at } => InviteStatus::Unanswered { at },
            InviteState::Accepted { at } => InviteStatus::Accepted { at },
        }
    }
}

/// How long "Accepted" stays under a contact's name (spec §11.1), in
/// seconds from when I learned it.
pub(crate) const ACCEPTED_LINE_SECS: u64 = 7 * 86_400;

/// The invitation line under a contact's name in the list (spec §11.1):
/// the invitation's state, except that `Accepted` shows for
/// `ACCEPTED_LINE_SECS` only, then the line goes (`None`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum InviteLine {
    /// No line.
    None,
    /// Sent at `at`, no answer yet.
    Sent { at: u64 },
    /// Sent at `at`, refused or no answer before it expired.
    Unanswered { at: u64 },
    /// Accepted; `at` is when I learned it, less than 7 days ago.
    Accepted { at: u64 },
}

/// The line of an invitation in `state` at `now`.
pub(crate) fn invite_line(state: InviteState, now: u64) -> InviteLine {
    match state {
        InviteState::None => InviteLine::None,
        InviteState::Sent { at } => InviteLine::Sent { at },
        InviteState::Unanswered { at } => InviteLine::Unanswered { at },
        InviteState::Accepted { at } if now < at.saturating_add(ACCEPTED_LINE_SECS) => {
            InviteLine::Accepted { at }
        }
        InviteState::Accepted { .. } => InviteLine::None,
    }
}

/// The fingerprint of a request (not a contact: `resolve` does not know it).
fn request_fp(s: &str) -> Result<Fingerprint, BarkingError> {
    parse_fingerprint(s).ok_or_else(|| BarkingError::invalid("fingerprint"))
}

/// Does `name` equal, ignoring case, the alias or the name of one of the
/// (not blocked) `contacts`? Both sides are compared as `comparable`
/// makes them. An empty name clashes with nothing.
fn name_clash(name: &str, contacts: &[ContactSummary]) -> bool {
    let name = comparable(name);
    !name.is_empty()
        && contacts.iter().filter(|c| !c.blocked).any(|c| {
            comparable(&c.display_name) == name
                || c.alias.as_deref().is_some_and(|a| comparable(a) == name)
        })
}

/// A name as it reads (spec B9, F17): NFKC, without any
/// `Default_Ignorable_Code_Point` (zero-width characters, joiners and
/// variation selectors, bidi controls, BOM), lowercased, without the
/// Unicode spaces around it. "Mom\u{200B}", "\u{202E}Mom" and "Zoe\u{301}"
/// pass for no one else than "Mom" and "Zo\u{e9}".
fn comparable(name: &str) -> String {
    let strip = |s: &str| {
        s.chars()
            .filter(|c| !is_default_ignorable(*c))
            .collect::<String>()
    };
    // Stripped on both sides of NFKC: a compatibility mapping can yield one.
    strip(&strip(name).nfkc().collect::<String>())
        .trim()
        .to_lowercase()
}

fn info(r: ContactRequest, contacts: &[ContactSummary]) -> ContactRequestInfo {
    ContactRequestInfo {
        fingerprint: r.fingerprint.to_string(),
        name_clash: name_clash(&r.display_name, contacts),
        display_name: r.display_name,
        first_seen: r.first_seen,
        last_seen: r.last_seen,
        invite_count: r.invite_count,
        pending_messages: r.pending_messages,
        hidden: r.hidden,
        unseen: r.unseen,
        via_rescue: r.via_rescue,
        held_count: r.held,
    }
}

#[uniffi::export]
impl Device {
    /// The pending requests, hidden ones included, most recently seen first.
    pub fn requests(&self) -> Result<Vec<ContactRequestInfo>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let contacts = core.contacts()?;
                Ok(core
                    .requests()?
                    .into_iter()
                    .map(|r| info(r, &contacts))
                    .collect())
            })
        })
    }

    /// The safety code with a requester, before accepting: 12 groups of 5
    /// digits, the same as `safety_number` once accepted.
    pub fn request_safety_number(&self, fingerprint: String) -> Result<Vec<String>, BarkingError> {
        guard(|| {
            let fp = request_fp(&fingerprint)?;
            self.with_core_read(|core| {
                Ok(core
                    .request_safety_number(&fp)?
                    .split(' ')
                    .map(str::to_owned)
                    .collect())
            })
        })
    }

    /// Accepts a request: the requester becomes a contact (unverified) and
    /// its held messages are shown. Returns the contact's fingerprint. An
    /// alias already used: `InvalidInput { detail: "alias taken" }`, and
    /// nothing is written.
    pub fn accept_request(
        &self,
        fingerprint: String,
        alias: Option<String>,
    ) -> Result<String, BarkingError> {
        guard(|| {
            let fp = request_fp(&fingerprint)?;
            self.with_core(|core| {
                let accepted = core
                    .accept_request(&fp, alias.as_deref(), now(), &mut rand::rng())
                    .map_err(|e| match e {
                        CoreError::DeviceTaken { by } => device_taken(core, by),
                        other => other.into(),
                    })?;
                Ok(accepted.contact.to_string())
            })
        })
    }

    /// Refuses a request: it and its messages are dropped, nothing goes to
    /// the requester.
    pub fn refuse_request(&self, fingerprint: String) -> Result<(), BarkingError> {
        guard(|| {
            let fp = request_fp(&fingerprint)?;
            self.with_core(|core| {
                core.refuse_request(&fp, now(), &mut rand::rng())?;
                Ok(())
            })
        })
    }

    /// Blocks a requester: the request is dropped, and so are its later
    /// invites.
    pub fn block_request(&self, fingerprint: String) -> Result<(), BarkingError> {
        guard(|| {
            let fp = request_fp(&fingerprint)?;
            self.with_core(|core| {
                core.block_request(&fp, now(), &mut rand::rng())?;
                Ok(())
            })
        })
    }

    /// Hides or shows a request in the main list (this device only).
    pub fn set_request_hidden(
        &self,
        fingerprint: String,
        hidden: bool,
    ) -> Result<(), BarkingError> {
        guard(|| {
            let fp = request_fp(&fingerprint)?;
            self.with_core(|core| Ok(core.set_request_hidden(&fp, hidden)?))
        })
    }

    /// The user opened the list of requests: none is `unseen` any more.
    pub fn mark_requests_seen(&self) -> Result<(), BarkingError> {
        guard(|| self.with_core(|core| Ok(core.mark_requests_seen()?)))
    }

    /// The Invitations screen opened: what a full list of requests did
    /// since the last call, read and set back to zero in one step.
    pub fn take_request_overflow(&self) -> Result<RequestOverflow, BarkingError> {
        guard(|| self.with_core(|core| Ok(core.take_request_overflow()?.into())))
    }

    /// The page of a request was opened: a full list never gives it up for
    /// a new sender (spec B8).
    pub fn mark_request_opened(&self, fingerprint: String) -> Result<(), BarkingError> {
        guard(|| {
            let fp = request_fp(&fingerprint)?;
            self.with_core(|core| Ok(core.mark_request_opened(&fp)?))
        })
    }

    /// Invites a contact who has not added me yet, or again one who
    /// accepted and may have deleted me since (a fresh session). Again
    /// within 24 hours: `TooSoon { retry_at }`.
    pub fn invite(&self, contact: String) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| {
                let fp = core.resolve(&contact)?;
                core.invite(&fp, now(), &mut rand::rng())?;
                Ok(())
            })
        })
    }

    /// State of the invite I sent to a contact.
    pub fn invite_status(&self, contact: String) -> Result<InviteStatus, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let fp = core.resolve(&contact)?;
                Ok(core.invite_state(&fp, now())?.into())
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(display_name: &str, alias: Option<&str>) -> ContactSummary {
        ContactSummary {
            fingerprint: Fingerprint([1; 32]),
            alias: alias.map(str::to_owned),
            display_name: display_name.into(),
            verified: false,
            blocked: false,
        }
    }

    #[test]
    fn clash_despite_zero_width() {
        assert!(name_clash("Mom\u{200B}", &[contact("Mom", None)]));
        assert!(name_clash("Mom\u{200D}\u{FE0F}", &[contact("Mom", None)]));
        assert!(name_clash("M\u{200B}om", &[contact("Bob", Some("mom"))]));
    }

    #[test]
    fn clash_despite_nfd() {
        assert!(name_clash("Zoe\u{301}", &[contact("Zo\u{e9}", None)]));
        assert!(name_clash("\u{FF2D}om", &[contact("Mom", None)]));
    }

    #[test]
    fn clash_despite_word_joiner_and_bom() {
        assert!(name_clash("\u{FEFF}Mom\u{2060}", &[contact("Mom", None)]));
        assert!(name_clash("Mom\u{00A0}\u{3000}", &[contact("Mom", None)]));
    }

    /// Spaces around the name and invisible direction marks do not hide a
    /// clash: "Alice " and "\u{202E}Alice" read as "Alice".
    #[test]
    fn name_clash_ignores_spaces_and_bidi_controls() {
        let alice = [contact("Alice", None)];
        for name in [
            "Alice",
            "alice",
            "Alice ",
            " Alice\t",
            "\u{202E}Alice",
            "Al\u{200F}ice",
            "\u{2066}Alice\u{2069}",
            "\u{202A}\u{202B}\u{202C}\u{202D}Alice\u{200E}\u{2067}\u{2068}",
        ] {
            assert!(name_clash(name, &alice), "{name:?}");
        }
        assert!(name_clash("Ali ", &[contact("Bob", Some(" ali"))]));
        assert!(!name_clash("Alicia", &alice));
        // Nothing left once cleaned: clashes with nothing.
        assert!(!name_clash(" \u{202E} ", &[contact("", None)]));
    }

    /// The line under a contact's name (spec §11.1): "Accepted" shows for
    /// 7 days after I learned it, then the line goes; the other states
    /// stay as long as they hold.
    #[test]
    fn accepted_invite_line_disappears_after_7_days() {
        let at = 1_800_000_000;
        let accepted = InviteState::Accepted { at };
        assert_eq!(invite_line(accepted, at), InviteLine::Accepted { at });
        assert_eq!(
            invite_line(accepted, at + 7 * 86_400 - 1),
            InviteLine::Accepted { at }
        );
        assert_eq!(invite_line(accepted, at + 7 * 86_400), InviteLine::None);
        assert_eq!(invite_line(accepted, at + 30 * 86_400), InviteLine::None);
        let far = at + 365 * 86_400;
        assert_eq!(
            invite_line(InviteState::Sent { at }, far),
            InviteLine::Sent { at }
        );
        assert_eq!(
            invite_line(InviteState::Unanswered { at }, far),
            InviteLine::Unanswered { at }
        );
        assert_eq!(invite_line(InviteState::None, far), InviteLine::None);
    }
}
