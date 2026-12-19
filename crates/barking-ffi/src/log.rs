//! Transparency log for the app (spec block 2b §5): each event becomes a
//! `key` and `args` the app translates, never the English text of
//! `describe()`. The args hold no more than the event already stores:
//! short node and device identifiers, contact names, counts, dates.

use std::collections::HashMap;

use barking_core::Core;
use barking_core::attachment::{STRIPPED_DATE, STRIPPED_DEVICE, STRIPPED_LOCATION};
use barking_core::core::{
    R_AMBIGUOUS_SENDER, R_AWAITING_CARD, R_BAD_CONTENT, R_BLOCKED, R_CARD_MISMATCH, R_EXCLUDED,
    R_HANDSHAKE, R_ID_MISMATCH, R_ID_REUSED, R_PENDING_REQUEST, R_REQUEST_FORGED, R_STALE,
    R_UNDECRYPTABLE, R_UNEXPECTED, R_UNKNOWN_SENDER, R_UNREADABLE,
};
use barking_core::fragment::{REASON_BAD_HASH, REASON_CONTRADICTORY};
use barking_core::identity::root::Fingerprint;
use barking_core::media::MediaProviderId;
use barking_core::packet::Tier;
use barking_core::transparency::{
    AutoResendStop, AvoidReason, RESCUE_HELD, RequestResolution, SyncKind, TransparencyEvent,
};

use crate::device::Device;
use crate::{BarkingError, guard};

/// One line of the transparency log.
#[derive(Debug, uniffi::Record)]
pub struct LogEntry {
    /// Id of the event in the log: the cursor of the next page
    /// (`transparency_log`'s `before`).
    pub id: i64,
    /// Unix seconds.
    pub at: u64,
    /// `session`, `packet`, `device`, `node` or `security`: the icon.
    pub family: String,
    /// One of `log_keys()`: the app's text.
    pub key: String,
    /// Values of the text, in order. An arg starting with `@` is a token
    /// (see `log_arg_tokens()`) the app translates, or a list of tokens
    /// separated by `,` (each with its `@`) the app shows translated and
    /// joined; the others are shown as they are (names, counts, short
    /// identifiers, sizes in bytes, Unix seconds).
    pub args: Vec<String>,
    /// Security class of the log.
    pub security: bool,
}

/// Number of variants of `TransparencyEvent`: one more than the last
/// position `index` gives.
const VARIANTS: usize = 48;

/// Every key `LogEntry::key` can take, one per `TransparencyEvent` variant,
/// in the order of `index`. The key of an event is `KEYS[index(event)]`: there
/// is no other place a key is written.
const KEYS: [&str; VARIANTS] = [
    "log.session_established",
    "log.packet_sealed",
    "log.packet_opened",
    "log.ack_emitted",
    "log.ack_verified",
    "log.decrypt_failed",
    "log.duplicate_ignored",
    "log.contact_key_changed",
    "log.frame_rejected",
    "log.device_linked",
    "log.link_finished",
    "log.sync_applied",
    "log.sync_skipped",
    "log.contact_card_updated",
    "log.history_imported",
    "log.own_devices_updated",
    "log.node_deposit",
    "log.node_fetch",
    "log.node_avoided",
    "log.seal_skipped",
    "log.admin_transfer_started",
    "log.admin_transferred",
    "log.admin_received",
    "log.this_device_removed",
    "log.device_removed",
    "log.remove_requested",
    "log.messages_deleted",
    "log.unknown_content",
    "log.node_blocked",
    "log.node_unblocked",
    "log.invite_sent",
    "log.contact_request_received",
    "log.contact_request_resolved",
    "log.gif_consent",
    "log.rescue_key_refused",
    "log.rescue_sent",
    "log.rescue_received",
    "log.backup_written",
    "log.backup_deleted",
    "log.bundle_updated",
    "log.card_skipped",
    "log.auto_resent",
    "log.auto_resend_stopped",
    "log.auto_reinvited",
    "log.attachment_stored",
    "log.attachment_erased",
    "log.bulletin_accepted",
    "log.bulletin_stale",
];

/// Position of a variant in `KEYS`. No wildcard: a new variant does not
/// compile until it has a position here (and `VARIANTS`, `KEYS` follow).
fn index(e: &TransparencyEvent) -> usize {
    use TransparencyEvent as E;
    match e {
        E::SessionEstablished { .. } => 0,
        E::PacketSealed { .. } => 1,
        E::PacketOpened { .. } => 2,
        E::AckEmitted { .. } => 3,
        E::AckVerified { .. } => 4,
        E::DecryptFailed { .. } => 5,
        E::DuplicateIgnored { .. } => 6,
        E::ContactKeyChanged { .. } => 7,
        E::FrameRejected { .. } => 8,
        E::DeviceLinked { .. } => 9,
        E::LinkFinished { .. } => 10,
        E::SyncApplied { .. } => 11,
        E::SyncSkipped { .. } => 12,
        E::ContactCardUpdated { .. } => 13,
        E::HistoryImported { .. } => 14,
        E::OwnDevicesUpdated { .. } => 15,
        E::NodeDeposit { .. } => 16,
        E::NodeFetch { .. } => 17,
        E::NodeAvoided { .. } => 18,
        E::SealSkipped { .. } => 19,
        E::AdminTransferStarted { .. } => 20,
        E::AdminTransferred { .. } => 21,
        E::AdminReceived => 22,
        E::ThisDeviceRemoved { .. } => 23,
        E::DeviceRemoved { .. } => 24,
        E::RemoveRequested { .. } => 25,
        E::MessagesDeleted { .. } => 26,
        E::UnknownContent { .. } => 27,
        E::NodeBlocked { .. } => 28,
        E::NodeUnblocked { .. } => 29,
        E::InviteSent { .. } => 30,
        E::ContactRequestReceived { .. } => 31,
        E::ContactRequestResolved { .. } => 32,
        E::GifConsent { .. } => 33,
        E::RescueKeyRefused { .. } => 34,
        E::RescueSent { .. } => 35,
        E::RescueReceived { .. } => 36,
        E::BackupWritten { .. } => 37,
        E::BackupDeleted => 38,
        E::BundleUpdated { .. } => 39,
        E::CardSkipped { .. } => 40,
        E::AutoResent { .. } => 41,
        E::AutoResendStopped { .. } => 42,
        E::AutoReinvited { .. } => 43,
        E::AttachmentStored { .. } => 44,
        E::AttachmentErased { .. } => 45,
        E::BulletinAccepted { .. } => 46,
        E::BulletinStale { .. } => 47,
    }
}

/// Every token an arg can take (without its `@`); the app has a text
/// `log.arg.<token>` for each.
const TOKENS: &[&str] = &[
    "initiator",
    "responder",
    "post_quantum",
    "no_post_quantum",
    "tier_small",
    "tier_medium",
    "tier_large",
    "sync_sent",
    "sync_contact",
    "sync_devices",
    "sync_admin",
    "sync_reaction",
    "sync_deletion",
    "sync_seen",
    "deleted_here",
    "deleted_elsewhere",
    "node_lost",
    "node_unreachable",
    "intro_mailbox",
    "daily_mailbox",
    "transport_node",
    "transport_file",
    "transport_other",
    "reason_unreadable",
    "reason_unexpected",
    "reason_undecryptable",
    "reason_unknown_sender",
    "reason_ambiguous_sender",
    "reason_handshake",
    "reason_bad_content",
    "reason_id_mismatch",
    "reason_stale",
    "reason_id_reused",
    "reason_blocked",
    "reason_excluded",
    "reason_request_forged",
    "reason_pending_request",
    "reason_bad_hash",
    "reason_contradictory",
    "reason_unknown",
    "request_accepted",
    "request_refused",
    "request_blocked",
    "request_expired",
    "request_added_directly",
    "request_evicted",
    "sync_gif_settings",
    "gif_on",
    "gif_off",
    "changed_here",
    "changed_elsewhere",
    "device_unrecorded",
    "rescue_recorded",
    "rescue_held",
    "auto_stop_cap",
    "auto_stop_silent",
    "attachment_stored_first",
    "attachment_stored_again",
    "stripped_location",
    "stripped_device",
    "stripped_date",
    "stripped_none",
];

/// Keys of the log, for the app's translation check.
#[uniffi::export]
pub fn log_keys() -> Vec<String> {
    KEYS.iter().map(|k| (*k).to_owned()).collect()
}

/// Arg tokens of the log (without `@`), for the app's translation check.
#[uniffi::export]
pub fn log_arg_tokens() -> Vec<String> {
    TOKENS.iter().map(|t| (*t).to_owned()).collect()
}

fn hex4(bytes: &[u8]) -> String {
    bytes.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

fn token(t: &str) -> String {
    format!("@{t}")
}

/// Token of the transport a packet came by (fixed set; anything else is
/// `transport_other`).
fn transport_token(t: &str) -> String {
    token(match t {
        "node" => "transport_node",
        "file" => "transport_file",
        _ => "transport_other",
    })
}

/// Token of a fixed reason of the core (a quarantined packet, a rejected
/// frame). A reason the app does not know is `reason_unknown`.
fn reason_token(r: &str) -> String {
    token(match r {
        R_UNREADABLE => "reason_unreadable",
        R_UNEXPECTED => "reason_unexpected",
        R_UNDECRYPTABLE => "reason_undecryptable",
        R_UNKNOWN_SENDER => "reason_unknown_sender",
        R_AMBIGUOUS_SENDER => "reason_ambiguous_sender",
        R_HANDSHAKE => "reason_handshake",
        R_BAD_CONTENT => "reason_bad_content",
        R_ID_MISMATCH => "reason_id_mismatch",
        R_STALE => "reason_stale",
        R_ID_REUSED => "reason_id_reused",
        R_BLOCKED => "reason_blocked",
        R_EXCLUDED => "reason_excluded",
        R_REQUEST_FORGED => "reason_request_forged",
        // An invite waiting for its card is a pending request; a card
        // that does not match its first packet, a forged one (no new
        // wording before the interface task).
        R_PENDING_REQUEST | R_AWAITING_CARD => "reason_pending_request",
        R_CARD_MISMATCH => "reason_request_forged",
        REASON_BAD_HASH => "reason_bad_hash",
        REASON_CONTRADICTORY => "reason_contradictory",
        _ => "reason_unknown",
    })
}

/// Token of the way a contact request was closed.
fn resolution_token(how: RequestResolution) -> String {
    token(match how {
        RequestResolution::Accepted => "request_accepted",
        RequestResolution::Refused => "request_refused",
        RequestResolution::Blocked => "request_blocked",
        RequestResolution::Expired => "request_expired",
        RequestResolution::AddedDirectly => "request_added_directly",
        RequestResolution::Evicted => "request_evicted",
    })
}

/// Tokens of the metadata removed from an attachment
/// (`attachment::STRIPPED_*` bits), joined by `,`; `@stripped_none` for
/// none.
fn stripped_tokens(stripped: u8) -> String {
    let tokens: Vec<String> = [
        (STRIPPED_LOCATION, "stripped_location"),
        (STRIPPED_DEVICE, "stripped_device"),
        (STRIPPED_DATE, "stripped_date"),
    ]
    .into_iter()
    .filter(|(bit, _)| stripped & bit != 0)
    .map(|(_, t)| token(t))
    .collect();
    if tokens.is_empty() {
        token("stripped_none")
    } else {
        tokens.join(",")
    }
}

fn sync_token(k: SyncKind) -> String {
    token(match k {
        SyncKind::Sent => "sync_sent",
        SyncKind::Contact => "sync_contact",
        SyncKind::Devices => "sync_devices",
        SyncKind::Admin => "sync_admin",
        SyncKind::Reaction => "sync_reaction",
        SyncKind::Delete => "sync_deletion",
        SyncKind::Seen => "sync_seen",
        SyncKind::GifSettings => "sync_gif_settings",
    })
}

/// Family and args of an event (its key is `KEYS[index(e)]`). `name` gives the name a contact is
/// shown under.
///
/// No wildcard: a new event variant must get its key here.
fn parts(e: &TransparencyEvent, name: &dyn Fn(&Fingerprint) -> String) -> (String, Vec<String>) {
    use TransparencyEvent as E;
    let n = |v: u32| v.to_string();
    let (family, args): (&str, Vec<String>) = match e {
        E::SessionEstablished {
            contact,
            device,
            initiator,
            post_quantum,
        } => (
            "session",
            vec![
                name(contact),
                hex4(&device.0),
                token(if *initiator { "initiator" } else { "responder" }),
                token(if *post_quantum {
                    "post_quantum"
                } else {
                    "no_post_quantum"
                }),
            ],
        ),
        E::PacketSealed {
            tier,
            size,
            expires_at,
            first_contact,
            ..
        } => (
            "packet",
            vec![
                size.to_string(),
                token(match tier {
                    Tier::S => "tier_small",
                    Tier::M => "tier_medium",
                    Tier::L => "tier_large",
                }),
                expires_at.to_string(),
                token(if *first_contact {
                    "intro_mailbox"
                } else {
                    "daily_mailbox"
                }),
            ],
        ),
        E::PacketOpened {
            sender,
            transport,
            first_contact,
            ..
        } => (
            "packet",
            vec![
                name(sender),
                transport_token(transport),
                if *first_contact {
                    token("intro_mailbox")
                } else {
                    String::new()
                },
            ],
        ),
        E::AckEmitted { for_packet } => ("packet", vec![hex4(&for_packet.0)]),
        E::AckVerified { for_packet } => ("packet", vec![hex4(&for_packet.0)]),
        E::DecryptFailed { packet_id, reason } => {
            ("packet", vec![hex4(&packet_id.0), reason_token(reason)])
        }
        E::DuplicateIgnored { packet_id } => ("packet", vec![hex4(&packet_id.0)]),
        E::ContactKeyChanged { alias, old, new } => (
            "security",
            vec![alias.clone(), old.to_string(), new.to_string()],
        ),
        E::FrameRejected { reason } => ("packet", vec![reason_token(reason)]),
        E::DeviceLinked { name, .. } => ("device", vec![name.clone()]),
        E::LinkFinished {
            device_count,
            contacts,
        } => ("device", vec![n(*device_count), n(*contacts)]),
        E::SyncApplied { kind } => ("device", vec![sync_token(*kind)]),
        E::SyncSkipped { kind } => ("device", vec![sync_token(*kind)]),
        E::ContactCardUpdated {
            contact,
            alias,
            added,
            removed,
        } => (
            "device",
            vec![
                if alias.is_empty() {
                    name(contact)
                } else {
                    alias.clone()
                },
                n(*added),
                n(*removed),
            ],
        ),
        E::HistoryImported { count } => ("device", vec![n(*count)]),
        E::OwnDevicesUpdated { added, removed } => ("device", vec![n(*added), n(*removed)]),
        E::NodeDeposit {
            node,
            count,
            refused,
        } => ("node", vec![node.clone(), n(*count), n(*refused)]),
        E::NodeFetch {
            node,
            mailboxes,
            received,
        } => ("node", vec![node.clone(), n(*mailboxes), n(*received)]),
        E::NodeAvoided { node, reason } => (
            "node",
            vec![
                node.clone(),
                token(match reason {
                    AvoidReason::MessageLost => "node_lost",
                    AvoidReason::Unreachable => "node_unreachable",
                }),
            ],
        ),
        E::SealSkipped { contact, device } => ("session", vec![name(contact), hex4(&device.0)]),
        E::AdminTransferStarted { device } => ("device", vec![hex4(&device.0)]),
        E::AdminTransferred { device } => ("device", vec![hex4(&device.0)]),
        E::AdminReceived => ("device", vec![]),
        E::ThisDeviceRemoved { version } => ("security", vec![version.to_string()]),
        E::DeviceRemoved { device, name } => ("device", vec![name.clone(), hex4(&device.0)]),
        E::RemoveRequested { device, name } => ("device", vec![name.clone(), hex4(&device.0)]),
        E::MessagesDeleted {
            count,
            cancelled,
            already_left,
            from_other_device,
        } => (
            "packet",
            vec![
                n(*count),
                n(*cancelled),
                n(*already_left),
                token(if *from_other_device {
                    "deleted_elsewhere"
                } else {
                    "deleted_here"
                }),
            ],
        ),
        E::UnknownContent { kind, .. } => ("packet", vec![kind.to_string()]),
        E::NodeBlocked { id_short } | E::NodeUnblocked { id_short } => {
            ("node", vec![id_short.clone()])
        }
        E::InviteSent { contact } | E::ContactRequestReceived { contact } => {
            ("session", vec![name(contact)])
        }
        E::RescueKeyRefused { from } => ("session", vec![name(from)]),
        E::RescueSent { to, messages } => ("session", vec![name(to), n(u32::from(*messages))]),
        E::BackupWritten { size_bucket, nodes } => (
            "node",
            vec![(size_bucket / 1024).to_string(), nodes.to_string()],
        ),
        E::BackupDeleted => ("node", Vec::new()),
        E::BundleUpdated { contact, device } => ("session", vec![name(contact), hex4(&device.0)]),
        E::CardSkipped { contact } => ("session", vec![name(contact)]),
        E::AutoResent { contact, attempt } | E::AutoReinvited { contact, attempt } => {
            ("session", vec![name(contact), n(u32::from(*attempt))])
        }
        E::AutoResendStopped { contact, reason } => (
            "session",
            vec![
                name(contact),
                token(match reason {
                    AutoResendStop::Cap => "auto_stop_cap",
                    AutoResendStop::Silent => "auto_stop_silent",
                }),
            ],
        ),
        // No contact: the text names none (nor any key, chunk, node
        // address or file name).
        E::AttachmentStored {
            nodes,
            expires_at,
            bytes_before,
            bytes_after,
            stripped,
            again,
            ..
        } => (
            "node",
            vec![
                token(if *again {
                    "attachment_stored_again"
                } else {
                    "attachment_stored_first"
                }),
                nodes.to_string(),
                expires_at.to_string(),
                bytes_before.to_string(),
                bytes_after.to_string(),
                stripped_tokens(*stripped),
            ],
        ),
        E::AttachmentErased { nodes, .. } => ("node", vec![nodes.to_string()]),
        E::BulletinAccepted {
            issued_at,
            added,
            removed,
        } => (
            "security",
            vec![
                issued_at.to_string(),
                added.to_string(),
                removed.to_string(),
            ],
        ),
        E::BulletinStale { issued_at } => ("security", vec![issued_at.to_string()]),
        E::RescueReceived { from, outcome } => {
            let how = if *outcome == RESCUE_HELD {
                "rescue_held"
            } else {
                "rescue_recorded"
            };
            ("session", vec![name(from), token(how)])
        }
        E::ContactRequestResolved { contact, how } => {
            ("session", vec![name(contact), resolution_token(*how)])
        }
        E::GifConsent {
            provider,
            enabled,
            remote,
            by,
        } => (
            "device",
            vec![
                MediaProviderId::from_u8(*provider)
                    .map_or_else(|| provider.to_string(), |p| p.name().to_owned()),
                token(if *enabled { "gif_on" } else { "gif_off" }),
                token(if *remote {
                    "changed_elsewhere"
                } else {
                    "changed_here"
                }),
                match by {
                    Some((_, name)) if !name.is_empty() => name.clone(),
                    Some((device, _)) => hex4(&device.0),
                    None => token("device_unrecorded"),
                },
            ],
        ),
    };
    (family.to_owned(), args)
}

/// Entry of an event, with contacts shown under their alias, otherwise their
/// display name, otherwise their fingerprint.
pub(crate) fn entry_of(
    id: i64,
    at: u64,
    e: &TransparencyEvent,
    names: &HashMap<Fingerprint, String>,
) -> LogEntry {
    let (family, args) = parts(e, &|fp| {
        names.get(fp).cloned().unwrap_or_else(|| fp.to_string())
    });
    LogEntry {
        id,
        at,
        family,
        key: KEYS[index(e)].to_owned(),
        args,
        security: e.is_security(),
    }
}

fn contact_names(core: &Core) -> Result<HashMap<Fingerprint, String>, BarkingError> {
    Ok(core
        .contacts()?
        .into_iter()
        .map(|c| {
            let shown = c.alias.filter(|a| !a.is_empty()).unwrap_or(c.display_name);
            (c.fingerprint, shown)
        })
        .collect())
}

#[uniffi::export]
impl Device {
    /// A page of the log, newest first: up to `limit` entries older than
    /// the entry whose id is `before` (none: from the newest). The next
    /// page's `before` is the last entry's `id`, so events appended or purged
    /// between two pages neither repeat nor skip an entry. `security_only`
    /// keeps the security class only.
    pub fn transparency_log(
        &self,
        limit: u32,
        before: Option<i64>,
        security_only: bool,
    ) -> Result<Vec<LogEntry>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let names = contact_names(core)?;
                Ok(core
                    .transparency_page(limit as usize, before, security_only)?
                    .iter()
                    .map(|(id, at, e)| entry_of(*id, *at, e, &names))
                    .collect())
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use barking_core::identity::DeviceId;
    use barking_core::mailbox::MailboxId;
    use barking_core::packet::PacketId;

    use super::*;

    fn fp(b: u8) -> Fingerprint {
        Fingerprint([b; 32])
    }

    fn samples() -> Vec<TransparencyEvent> {
        use TransparencyEvent as E;
        let pid = PacketId([0xab; 16]);
        let dev = DeviceId([2; 16]);
        vec![
            E::SessionEstablished {
                contact: fp(1),
                device: dev,
                initiator: true,
                post_quantum: true,
            },
            E::PacketSealed {
                packet_id: pid,
                tier: Tier::M,
                size: 1024,
                mailbox: MailboxId([1; 16]),
                expires_at: 1_700_000_000,
                recipient_device: dev,
                first_contact: true,
            },
            E::PacketOpened {
                packet_id: pid,
                sender: fp(3),
                transport: "file".into(),
                first_contact: false,
            },
            E::AckEmitted { for_packet: pid },
            E::AckVerified { for_packet: pid },
            E::DecryptFailed {
                packet_id: pid,
                reason: "bad tag".into(),
            },
            E::DuplicateIgnored { packet_id: pid },
            E::ContactKeyChanged {
                alias: "Bob".into(),
                old: fp(4),
                new: fp(5),
            },
            E::FrameRejected {
                reason: "size".into(),
            },
            E::DeviceLinked {
                device: dev,
                name: "iPad".into(),
            },
            E::LinkFinished {
                device_count: 2,
                contacts: 3,
            },
            E::SyncApplied {
                kind: SyncKind::Sent,
            },
            E::SyncSkipped {
                kind: SyncKind::Admin,
            },
            E::ContactCardUpdated {
                contact: fp(6),
                alias: String::new(),
                added: 1,
                removed: 0,
            },
            E::HistoryImported { count: 7 },
            E::OwnDevicesUpdated {
                added: 1,
                removed: 1,
            },
            E::NodeDeposit {
                node: "abcd2345".into(),
                count: 2,
                refused: 0,
            },
            E::NodeFetch {
                node: "abcd2345".into(),
                mailboxes: 3,
                received: 1,
            },
            E::NodeAvoided {
                node: "abcd2345".into(),
                reason: AvoidReason::Unreachable,
            },
            E::SealSkipped {
                contact: fp(7),
                device: dev,
            },
            E::AdminTransferStarted { device: dev },
            E::AdminTransferred { device: dev },
            E::AdminReceived,
            E::ThisDeviceRemoved { version: 4 },
            E::DeviceRemoved {
                device: dev,
                name: "iPad".into(),
            },
            E::RemoveRequested {
                device: dev,
                name: "iPad".into(),
            },
            E::MessagesDeleted {
                count: 3,
                cancelled: 2,
                already_left: 1,
                from_other_device: false,
            },
            E::UnknownContent {
                packet_id: pid,
                kind: 999,
            },
            E::NodeBlocked {
                id_short: "abcd2345".into(),
            },
            E::NodeUnblocked {
                id_short: "abcd2345".into(),
            },
            E::InviteSent { contact: fp(7) },
            E::ContactRequestReceived { contact: fp(7) },
            E::ContactRequestResolved {
                contact: fp(7),
                how: RequestResolution::Accepted,
            },
            E::GifConsent {
                provider: 1,
                enabled: true,
                remote: true,
                by: Some((dev, "iPad".into())),
            },
            E::RescueKeyRefused { from: fp(7) },
            E::RescueSent {
                to: fp(7),
                messages: 2,
            },
            E::RescueReceived {
                from: fp(7),
                outcome: barking_core::transparency::RESCUE_RECORDED,
            },
            E::BackupWritten {
                size_bucket: 65_536,
                nodes: 5,
            },
            E::BackupDeleted,
            E::BundleUpdated {
                contact: fp(8),
                device: dev,
            },
            E::CardSkipped { contact: fp(9) },
            E::AutoResent {
                contact: fp(1),
                attempt: 2,
            },
            E::AutoResendStopped {
                contact: fp(1),
                reason: AutoResendStop::Silent,
            },
            E::AutoReinvited {
                contact: fp(1),
                attempt: 1,
            },
            E::AttachmentStored {
                contact: fp(1),
                kind: 5,
                nodes: 3,
                expires_at: 1_700_604_800,
                bytes_before: 4_000_000,
                bytes_after: 1_500_000,
                stripped: STRIPPED_LOCATION | STRIPPED_DATE,
                again: false,
            },
            E::AttachmentErased {
                contact: fp(1),
                nodes: 3,
            },
            E::BulletinAccepted {
                issued_at: 1_700_000_000,
                added: 2,
                removed: 1,
            },
            E::BulletinStale {
                issued_at: 1_700_000_000,
            },
        ]
    }

    #[test]
    fn every_variant_maps_to_a_listed_key() {
        let samples = samples();
        let keys = log_keys();
        // One sample and one key per variant, no duplicates.
        let indexes: HashSet<usize> = samples.iter().map(index).collect();
        assert_eq!(VARIANTS, KEYS.len());
        assert_eq!(indexes, (0..VARIANTS).collect::<HashSet<_>>());
        // The key of an event is the one at its position.
        for e in &samples {
            assert_eq!(entry_of(1, 1, e, &HashMap::new()).key, KEYS[index(e)]);
        }
        assert_eq!(samples.len(), keys.len());
        assert_eq!(keys.iter().collect::<HashSet<_>>().len(), keys.len());
        let tokens: HashSet<String> = log_arg_tokens().into_iter().map(|t| token(&t)).collect();
        let names = HashMap::from([(fp(1), "Alice".to_owned())]);
        let mut seen = HashSet::new();
        for e in &samples {
            let entry = entry_of(1, 10, e, &names);
            assert!(keys.contains(&entry.key), "{} not listed", entry.key);
            assert!(seen.insert(entry.key.clone()), "{} twice", entry.key);
            assert!(
                ["session", "packet", "device", "node", "security"]
                    .contains(&entry.family.as_str())
            );
            assert_eq!(entry.security, e.is_security());
            // Every token used is listed (a list of tokens: each one).
            for a in entry.args.iter().filter(|a| a.starts_with('@')) {
                for t in a.split(',') {
                    assert!(tokens.contains(t), "token {t} not listed");
                }
            }
        }
    }

    /// Spec partie B: the metadata removed is a list of tokens, the sizes
    /// and the expiry raw numbers; no contact, key, node or file name.
    #[test]
    fn attachment_args() {
        let names = HashMap::from([(fp(1), "Alice".to_owned())]);
        let stored = |stripped, again| TransparencyEvent::AttachmentStored {
            contact: fp(1),
            kind: 5,
            nodes: 2,
            expires_at: 1_700_000_000,
            bytes_before: 4_000_000,
            bytes_after: 1_500_000,
            stripped,
            again,
        };
        let e = entry_of(
            1,
            1,
            &stored(STRIPPED_LOCATION | STRIPPED_DATE, false),
            &names,
        );
        assert_eq!(e.key, "log.attachment_stored");
        assert_eq!(
            e.args,
            [
                "@attachment_stored_first",
                "2",
                "1700000000",
                "4000000",
                "1500000",
                "@stripped_location,@stripped_date"
            ]
        );
        let e = entry_of(1, 1, &stored(0, true), &names);
        assert_eq!(e.args[0], "@attachment_stored_again");
        assert_eq!(e.args[5], "@stripped_none");
        let all = STRIPPED_LOCATION | STRIPPED_DEVICE | STRIPPED_DATE;
        assert_eq!(
            entry_of(1, 1, &stored(all, false), &names).args[5],
            "@stripped_location,@stripped_device,@stripped_date"
        );
        let erased = TransparencyEvent::AttachmentErased {
            contact: fp(1),
            nodes: 3,
        };
        let e = entry_of(1, 1, &erased, &names);
        assert_eq!(
            (e.key.as_str(), e.args),
            ("log.attachment_erased", vec!["3".to_owned()])
        );
    }

    /// Anti-abuse spec §6.6: a bulletin's entries carry its date and counts,
    /// never an exclusion entry or a fingerprint.
    #[test]
    fn bulletin_args() {
        let names = HashMap::new();
        let accepted = TransparencyEvent::BulletinAccepted {
            issued_at: 1_700_000_000,
            added: 2,
            removed: 1,
        };
        let e = entry_of(1, 1, &accepted, &names);
        assert_eq!(e.key, "log.bulletin_accepted");
        assert_eq!(e.args, ["1700000000", "2", "1"]);
        let stale = TransparencyEvent::BulletinStale {
            issued_at: 1_700_000_000,
        };
        let e = entry_of(1, 1, &stale, &names);
        assert_eq!(
            (e.key.as_str(), e.args),
            ("log.bulletin_stale", vec!["1700000000".to_owned()])
        );
    }

    /// The log names the device GIFs were turned on or off from: its name,
    /// else its short identifier, else (an entry stored before it was
    /// recorded) that it is unknown.
    #[test]
    fn gif_consent_names_the_device() {
        let names = HashMap::new();
        let dev = DeviceId([2; 16]);
        let e = |remote, by| TransparencyEvent::GifConsent {
            provider: 1,
            enabled: true,
            remote,
            by,
        };
        for (event, args) in [
            (
                e(true, Some((dev, "iPad".to_owned()))),
                ["Klipy", "@gif_on", "@changed_elsewhere", "iPad"],
            ),
            (
                e(false, Some((dev, "iPhone".to_owned()))),
                ["Klipy", "@gif_on", "@changed_here", "iPhone"],
            ),
            (
                e(true, Some((dev, String::new()))),
                ["Klipy", "@gif_on", "@changed_elsewhere", "02020202"],
            ),
            (
                e(true, None),
                [
                    "Klipy",
                    "@gif_on",
                    "@changed_elsewhere",
                    "@device_unrecorded",
                ],
            ),
        ] {
            let entry = entry_of(1, 1, &event, &names);
            assert_eq!(entry.key, "log.gif_consent");
            assert_eq!(entry.args, args);
        }
    }

    /// Spec §5.1: the log says a deletion came from another of my devices.
    #[test]
    fn deletion_says_where_it_was_asked() {
        let names = HashMap::new();
        for (from_other_device, token) in [(false, "@deleted_here"), (true, "@deleted_elsewhere")] {
            let e = TransparencyEvent::MessagesDeleted {
                count: 3,
                cancelled: 2,
                already_left: 1,
                from_other_device,
            };
            assert_eq!(entry_of(1, 1, &e, &names).args, ["3", "2", "1", token]);
        }
    }

    #[test]
    fn args_carry_names_and_no_addresses() {
        let names = HashMap::from([(fp(1), "Alice".to_owned())]);
        let e = entry_of(1, 1, &samples()[0], &names);
        assert_eq!(e.args[0], "Alice");
        assert_eq!(e.args[1], "02020202");
        // Unknown contact: the fingerprint it is known by.
        let e = entry_of(1, 1, &samples()[2], &names);
        assert_eq!(e.args[0], fp(3).to_string());
    }

    #[test]
    fn fixed_reasons_and_transports_are_tokens() {
        let tokens: HashSet<String> = log_arg_tokens().into_iter().map(|t| token(&t)).collect();
        for r in [
            R_UNREADABLE,
            R_UNEXPECTED,
            R_UNDECRYPTABLE,
            R_UNKNOWN_SENDER,
            R_AMBIGUOUS_SENDER,
            R_HANDSHAKE,
            R_BAD_CONTENT,
            R_ID_MISMATCH,
            R_STALE,
            R_ID_REUSED,
            R_BLOCKED,
            R_EXCLUDED,
            R_REQUEST_FORGED,
            R_PENDING_REQUEST,
            R_AWAITING_CARD,
            R_CARD_MISMATCH,
            REASON_BAD_HASH,
            REASON_CONTRADICTORY,
        ] {
            let t = reason_token(r);
            assert!(tokens.contains(&t), "{r}: {t}");
            assert_ne!(t, "@reason_unknown", "{r} has no token");
        }
        assert_eq!(reason_token("something new"), "@reason_unknown");
        assert_eq!(transport_token("node"), "@transport_node");
        assert_eq!(transport_token("file"), "@transport_file");
        assert_eq!(transport_token("carrier pigeon"), "@transport_other");
        // No English text reaches the args.
        let names = HashMap::new();
        let failed = TransparencyEvent::DecryptFailed {
            packet_id: PacketId([1; 16]),
            reason: R_STALE.into(),
        };
        let e = entry_of(1, 1, &failed, &names);
        assert_eq!(e.args[1], "@reason_stale");
        let rejected = TransparencyEvent::FrameRejected {
            reason: REASON_BAD_HASH.into(),
        };
        assert_eq!(entry_of(1, 1, &rejected, &names).args, ["@reason_bad_hash"]);
    }
}
