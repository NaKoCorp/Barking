//! Reports (anti-abuse spec §5): the messages of a contact that a report
//! can carry, and the sealed report file of a contact or of a contact
//! request. The file is returned, never written: the app attaches it to
//! the e-mail the person sends (spec §5.1, nothing leaves before).
//!
//! Also the moderation bulletin as the app shows it (spec §6.5, §6.6):
//! its age, whether my identity or a contact is excluded, and my appeal
//! (§6.7), the text the Contest mail carries.

use barking_core::moderation::{PUBLIC_KEY_LEN, public_ok};
use barking_core::parse_fingerprint;
use barking_core::report::{self, Category, Shown, ShownMedia};

use crate::device::{Device, now};
use crate::{BarkingError, guard};

/// Why a person reports (the categories of the terms of use).
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReportCategory {
    /// Illegal content.
    Illegal,
    /// Harassment or threats.
    Harassment,
    /// Intimate images shared without consent.
    IntimateImages,
    Spam,
    Other,
}

impl From<ReportCategory> for Category {
    fn from(c: ReportCategory) -> Category {
        match c {
            ReportCategory::Illegal => Category::Illegal,
            ReportCategory::Harassment => Category::Harassment,
            ReportCategory::IntimateImages => Category::IntimateImages,
            ReportCategory::Spam => Category::Spam,
            ReportCategory::Other => Category::Other,
        }
    }
}

/// An attachment of a reportable message, as the report describes it
/// ("Photo · 2.3 MB · not joined"): never its content.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ReportAttachment {
    /// Raw media kind (photo, video, voice, file...).
    pub kind: u8,
    /// MIME type; empty for a media at a provider (a GIF).
    pub mime: String,
    /// Bytes; 0 for a media at a provider.
    pub size: u64,
    pub duration_ms: Option<u32>,
    pub file_name: Option<String>,
}

/// A received message a report can carry (spec §5.1, step 2).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ReportableMessage {
    /// The message's id in the conversation (`Message::id`).
    pub id: i64,
    /// When it was received (Unix seconds).
    pub at: u64,
    /// When its sender sealed it: the date the report proves.
    pub sent_at: u64,
    /// Its text or caption.
    pub text: Option<String>,
    /// A reaction's emoji.
    pub emojis: Vec<String>,
    pub attachments: Vec<ReportAttachment>,
}

/// A sealed report file, to attach as is.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ReportFile {
    /// `signalement.barkingreport`.
    pub name: String,
    pub bytes: Vec<u8>,
}

fn attachments(shown: &Shown) -> Vec<ReportAttachment> {
    shown
        .media
        .iter()
        .map(|m| match m {
            ShownMedia::Attachment {
                kind,
                mime,
                size,
                duration_ms,
                file_name,
            } => ReportAttachment {
                kind: *kind,
                mime: mime.clone(),
                size: *size,
                duration_ms: *duration_ms,
                file_name: file_name.clone(),
            },
            ShownMedia::Provider { kind, .. } | ShownMedia::Unknown { kind } => ReportAttachment {
                kind: *kind,
                mime: String::new(),
                size: 0,
                duration_ms: None,
                file_name: None,
            },
        })
        .collect()
}

/// The moderation key the app pins (`BarkingModerationPublic`): 1,216
/// bytes that seal; anything else is the caller's input.
fn moderation_key(public: Vec<u8>) -> Result<Box<[u8; PUBLIC_KEY_LEN]>, BarkingError> {
    let key: Box<[u8; PUBLIC_KEY_LEN]> = public
        .into_boxed_slice()
        .try_into()
        .map_err(|_| BarkingError::invalid("moderation key"))?;
    if !public_ok(&key) {
        return Err(BarkingError::invalid("moderation key"));
    }
    Ok(key)
}

fn file(bytes: Vec<u8>) -> ReportFile {
    ReportFile {
        name: report::FILE_NAME.to_owned(),
        bytes,
    }
}

/// The moderation bulletin this device applies (spec §6.5), and whether it
/// excludes my identity.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModerationStatus {
    /// `issued_at` of the bulletin applied (Unix seconds); `None` before
    /// the first one: nothing is excluded.
    pub issued_at: Option<u64>,
    pub expires_at: Option<u64>,
    pub exclusions: u32,
    /// Past its expiry: still applied, its age shown.
    pub stale: bool,
    /// My identity is excluded: nothing can be sent (`IdentityExcluded`),
    /// reception goes on.
    pub identity_excluded: bool,
    /// Since when (`YYYY-MM-DD`, as the bulletin dates it), for the
    /// "identity excluded" screen; set exactly when `identity_excluded`.
    pub identity_excluded_since: Option<String>,
}

#[uniffi::export]
impl Device {
    /// The bulletin applied and my exclusion, for the Network tab and the
    /// "identity excluded" screen. A read: answered during a sync too (the
    /// sync logs a stale bulletin).
    pub fn moderation_status(&self) -> Result<ModerationStatus, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let status = core.bulletin_status(now())?;
                let since = core.identity_excluded_since()?;
                Ok(ModerationStatus {
                    issued_at: status.map(|s| s.issued_at),
                    expires_at: status.map(|s| s.expires_at),
                    exclusions: status.map_or(0, |s| s.exclusions),
                    stale: status.is_some_and(|s| s.stale),
                    identity_excluded: since.is_some(),
                    identity_excluded_since: since,
                })
            })
        })
    }

    /// Since when `contact` (alias or fingerprint) is excluded
    /// (`YYYY-MM-DD`, as the bulletin dates it); `None` when it is not. Its
    /// conversation stays readable; sending to it is refused
    /// (`ContactExcluded`).
    pub fn contact_excluded_since(&self, contact: String) -> Result<Option<String>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let fp = core.resolve(&contact)?;
                Ok(core.contact_excluded_since(&fp)?)
            })
        })
    }

    /// My appeal against an exclusion (spec §6.7), dated now and signed by
    /// this device: one line for the Contest mail to support.
    pub fn appeal(&self) -> Result<String, BarkingError> {
        guard(|| self.with_core_read(|core| Ok(core.appeal(now())?)))
    }

    /// The messages of `contact` a report can carry: received from them,
    /// with their proof, oldest first.
    pub fn reportable_messages(
        &self,
        contact: String,
    ) -> Result<Vec<ReportableMessage>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let fp = core.resolve(&contact)?;
                Ok(core
                    .reportable_messages(&fp)?
                    .into_iter()
                    .map(|r| ReportableMessage {
                        id: r.id,
                        at: r.at,
                        sent_at: r.sent_at,
                        attachments: attachments(&r.shown),
                        text: r.shown.text,
                        emojis: r.shown.emojis,
                    })
                    .collect())
            })
        })
    }

    /// The report file on `contact` with the messages `message_ids` (none
    /// is allowed), sealed to `moderation_public`. An id that is not one of
    /// `reportable_messages`: `InvalidInput`.
    pub fn build_report(
        &self,
        contact: String,
        message_ids: Vec<i64>,
        category: ReportCategory,
        moderation_public: Vec<u8>,
    ) -> Result<ReportFile, BarkingError> {
        guard(|| {
            let key = moderation_key(moderation_public)?;
            self.with_core_read(|core| {
                let fp = core.resolve(&contact)?;
                let all = core.reportable_messages(&fp)?;
                let ids = message_ids
                    .iter()
                    .map(|id| {
                        all.iter()
                            .find(|r| r.id == *id)
                            .map(|r| r.message_id)
                            .ok_or_else(|| BarkingError::invalid("message not reportable"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let bytes =
                    core.build_report(&fp, &ids, category.into(), &key, now(), &mut rand::rng())?;
                Ok(file(bytes))
            })
        })
    }

    /// The report file on the contact request of `fingerprint`: the
    /// requester's card and the proof of its invitation, sealed to
    /// `moderation_public`.
    pub fn build_request_report(
        &self,
        fingerprint: String,
        category: ReportCategory,
        moderation_public: Vec<u8>,
    ) -> Result<ReportFile, BarkingError> {
        guard(|| {
            let key = moderation_key(moderation_public)?;
            let fp = parse_fingerprint(&fingerprint)
                .ok_or_else(|| BarkingError::invalid("fingerprint"))?;
            self.with_core_read(|core| {
                let bytes =
                    core.build_request_report(&fp, category.into(), &key, now(), &mut rand::rng())?;
                Ok(file(bytes))
            })
        })
    }
}
