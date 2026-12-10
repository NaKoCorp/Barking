//! "Demander à nouveau": the ask of a recipient, the answer of its sender
//! and the renewal the recipient applies (module doc of `attachment_jobs`).

use rand_core::CryptoRng;
use rusqlite::{OptionalExtension, params};

use super::reupload::{ReuploadCause, ReuploadPlan, held_fresh, plan_reupload};
use super::{AskOutcome, attachment_at, load_row, mine, set_state};
use crate::attachment::{ASK_INTERVAL_SECS, EXPIRY_SKEW_SECS, LIFETIME_SECS, MAX_ASKS, NetKind};
use crate::content::ExtContent;
use crate::core::attachments::{
    attachment_of, clamp_expiry, known, log_stored, rebuild_ref, store_ref,
};
use crate::core::send::{Target, nothing_sealed};
use crate::core::{Core, sync};
use crate::identity::{DeviceKeys, Fingerprint};
use crate::media::HolderNode;
use crate::store::{AttachmentState, Direction, Queries, arr, map_err, to_i64, to_u64};
use crate::{CoreError, Result};

impl Core {
    /// "Demander à nouveau" on attachment `index` of the received message
    /// `message_row`, expired before it was downloaded (`Expired`, or still
    /// `Announced` or `Downloading` past its expiry: its view shows
    /// `Expired`): `NoAsksLeft` once asked `MAX_ASKS` times, `TooSoon`
    /// within `ASK_INTERVAL_SECS` of the last ask; otherwise
    /// `AttachmentAsk { id }` is sealed for its sender's devices (queued
    /// without a message row) and counted (`asks`, `asked_at = now`): `Sent`.
    /// `MessageNotFound`; `Malformed` for no such attachment, one I send, a
    /// copy of mine from another device of mine, one of a kind this client
    /// does not know, or one not expired; `UnknownContact` or
    /// `ContactBlocked` for its sender; `NoSession` or `StaleCard` when no
    /// device of the sender could be sealed for (nothing spent).
    pub fn ask_again(
        &mut self,
        message_row: i64,
        index: u8,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<AskOutcome> {
        self.ensure_active()?;
        let me = self.fingerprint();
        let Core { store, device, .. } = self;
        store.transaction(|tx| {
            let id = attachment_at(tx, message_row, index)?;
            let mut row = load_row(tx, id)?.ok_or(CoreError::Store("missing attachment".into()))?;
            let sender = match row.sender_fp {
                Some(sender)
                    if row.direction == Direction::In
                        && sender != me
                        && known(&row.media).is_some() =>
                {
                    sender
                }
                _ => return Err(CoreError::Malformed("attachment")),
            };
            let expired = match row.state {
                AttachmentState::Expired => true,
                AttachmentState::Announced | AttachmentState::Downloading => {
                    now >= attachment_of(&mut row.media)?.expires_at
                }
                _ => false,
            };
            if !expired {
                return Err(CoreError::Malformed("attachment not expired"));
            }
            if row.asks >= MAX_ASKS {
                return Ok(AskOutcome::NoAsksLeft);
            }
            let asked_at: Option<i64> = tx
                .conn()
                .query_row(
                    "SELECT asked_at FROM attachments WHERE id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .map_err(map_err)?;
            if asked_at.is_some_and(|at| to_u64(at).saturating_add(ASK_INTERVAL_SECS) > now) {
                return Ok(AskOutcome::TooSoon);
            }
            if tx.get_contact(sender)?.is_none() {
                return Err(CoreError::UnknownContact);
            }
            if tx.block_state(sender)?.blocked {
                return Err(CoreError::ContactBlocked);
            }
            let body = ExtContent::AttachmentAsk { id: row.wire_id }.to_body();
            if sync::seal_rowless(tx, device, &Target::Contact(sender), &body, now, rng)?.is_empty()
            {
                // Nothing left: the ask is not spent.
                return Err(nothing_sealed(tx, sender, now)?);
            }
            tx.conn()
                .execute(
                    "UPDATE attachments SET asks = asks + 1, asked_at = ?2 WHERE id = ?1",
                    params![id, to_i64(now)],
                )
                .map_err(map_err)?;
            Ok(AskOutcome::Sent)
        })
    }

    /// Answers the asks owed (`record_ask`), oldest first, at `now`, each in
    /// its own transaction (`answer_ask`): one that fails is left owed, tried
    /// again by the next pass (and lapses in time), without stopping the
    /// others nor undoing the caller's work. Returns the uploads again it
    /// planned. For each:
    ///
    /// - its contact gone or blocked: no answer (nothing goes to a blocked
    ///   contact), the ask no longer owed;
    /// - owed for `LIFETIME_SECS` already (an upload again still waiting for
    ///   its network or budget, or running): it lapses unanswered, nothing
    ///   more charged for it; the asker may ask again within its limits;
    /// - its attachment `Uploaded` and held for a while yet (`held_fresh`):
    ///   its reference rebuilt from its holders (`rebuild_ref`) and sent as
    ///   `AttachmentRenewed { id, holders, expires_at }`, to the asker's
    ///   devices only (none reachable: still owed);
    ///   `AttachmentStored { again: true }` logged when it was uploaded
    ///   again since the ask;
    /// - its prepared file gone (`ReuploadPlan::NoFile`):
    ///   `AttachmentRenewed { id, holders: [], expires_at: 0 }`, "plus
    ///   disponible";
    /// - otherwise (its chunks erased from the nodes too: a new cycle), on
    ///   `net` (`None`: a pass that plans nothing), an upload again
    ///   (`plan_reupload`, `ReuploadCause::Ask`) through the guards and
    ///   budget of a resend's: the answer waits for it, or for a pass where
    ///   it may run.
    pub(in crate::core) fn answer_asks(
        &mut self,
        net: Option<NetKind>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> u32 {
        let Ok(owed) = owed_asks(&self.store) else {
            return 0;
        };
        let mut planned = 0u32;
        for (id, contact, asked_at) in owed {
            let Core { store, device, .. } = self;
            let answered = store
                .transaction(|tx| answer_ask(tx, device, id, &contact, asked_at, net, now, rng));
            // An error leaves the ask owed: the next pass tries it again.
            if let Ok(true) = answered {
                planned += 1;
            }
        }
        planned
    }
}

/// Records the `AttachmentAsk { id }` of the contact `from` at `now`, on
/// the device that sent attachment `id` (plan, Decisions): only from a
/// recipient of a message of mine linking it, that still needs a copy (a
/// device of `from` expected to confirm it has not: one that has the file
/// never asks), while the nodes do not hold it fresh (`held_fresh`: its
/// reference still works, nothing to answer), and within the limits kept
/// per attachment and contact (`attachment_asks`): `MAX_ASKS` asks, one per
/// `ASK_INTERVAL_SECS`. An ask honoured is counted and owed an answer
/// (`answer_asks`); anything else is ignored. A contact asking for every
/// media it got so gets nothing uploaded again for what it has, and its
/// uploads again have a budget of their own
/// (`ASK_REUPLOAD_BYTES_PER_CONTACT`, `plan_reupload`).
pub(in crate::core) fn record_ask(
    q: &impl Queries,
    from: Fingerprint,
    id: &[u8; 16],
    now: u64,
) -> Result<()> {
    let attachment: Option<i64> = q
        .conn()
        .query_row(
            "SELECT a.id FROM attachments a WHERE a.direction = ?1 AND a.wire_id = ?2 \
             AND EXISTS (SELECT 1 FROM message_attachments ma \
                 JOIN messages m ON m.id = ma.message_row \
                 WHERE ma.attachment = a.id AND m.direction = ?1 AND m.contact_fp = ?3) \
             ORDER BY a.id LIMIT 1",
            params![Direction::Out as i64, id.as_slice(), from.0.as_slice()],
            |r| r.get(0),
        )
        .optional()
        .map_err(map_err)?;
    let Some(attachment) = attachment else {
        return Ok(());
    };
    let needed: bool = q
        .conn()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM attachment_expected \
             WHERE attachment = ?1 AND account = ?2 AND confirmed_at IS NULL)",
            params![attachment, from.0.as_slice()],
            |r| r.get(0),
        )
        .map_err(map_err)?;
    if !needed {
        return Ok(());
    }
    match load_row(q, attachment)? {
        Some(row) if !held_fresh(q, &row, now)? => {}
        _ => return Ok(()),
    }
    let before: Option<(i64, i64)> = q
        .conn()
        .query_row(
            "SELECT count, last_at FROM attachment_asks WHERE attachment = ?1 AND contact = ?2",
            params![attachment, from.0.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(map_err)?;
    if let Some((count, last_at)) = before
        && (count >= i64::from(MAX_ASKS) || to_u64(last_at).saturating_add(ASK_INTERVAL_SECS) > now)
    {
        return Ok(());
    }
    q.conn()
        .execute(
            "INSERT INTO attachment_asks(attachment, contact, count, last_at, owed) \
             VALUES (?1, ?2, 1, ?3, 1) \
             ON CONFLICT (attachment, contact) DO UPDATE \
             SET count = count + 1, last_at = ?3, owed = 1",
            params![attachment, from.0.as_slice(), to_i64(now)],
        )
        .map_err(map_err)?;
    Ok(())
}

/// The asks owed an answer (`record_ask`), oldest first:
/// `(attachment, contact, last_at)`.
fn owed_asks(q: &impl Queries) -> Result<Vec<(i64, Vec<u8>, u64)>> {
    let mut stmt = q
        .conn()
        .prepare(
            "SELECT attachment, contact, last_at FROM attachment_asks \
             WHERE owed = 1 ORDER BY last_at, attachment, contact",
        )
        .map_err(map_err)?;
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?)))
        .map_err(map_err)?
        .map(|r| r.map(|(id, contact, at)| (id, contact, to_u64(at))))
        .collect::<rusqlite::Result<_>>()
        .map_err(map_err)
}

/// Answers the ask of `contact` for my attachment `id`, honoured at
/// `asked_at` (`Core::answer_asks`), in the caller's transaction. Returns
/// whether it planned an upload again.
#[allow(clippy::too_many_arguments)]
fn answer_ask(
    q: &impl Queries,
    device: &DeviceKeys,
    id: i64,
    contact: &[u8],
    asked_at: u64,
    net: Option<NetKind>,
    now: u64,
    rng: &mut impl CryptoRng,
) -> Result<bool> {
    let contact = Fingerprint(arr(contact.to_vec())?);
    let reachable = q.get_contact(contact)?.is_some() && !q.block_state(contact)?.blocked;
    if !reachable || asked_at.saturating_add(LIFETIME_SECS) <= now {
        settle_ask(q, id, contact)?;
        return Ok(false);
    }
    let row = match load_row(q, id)? {
        Some(row) if row.direction == Direction::Out => row,
        _ => {
            settle_ask(q, id, contact)?;
            return Ok(false);
        }
    };
    let held = if held_fresh(q, &row, now)? {
        true
    } else {
        let Some(net) = net else {
            return Ok(false);
        };
        match plan_reupload(q, id, ReuploadCause::Ask(contact), net, now)? {
            ReuploadPlan::Planned => return Ok(true),
            ReuploadPlan::Running | ReuploadPlan::Waiting => return Ok(false),
            ReuploadPlan::NoFile => false,
        }
    };
    let (holders, expires_at) = if held {
        rebuild_ref(q, id)?;
        let mut row = mine(q, id)?;
        let a = attachment_of(&mut row.media)?;
        (std::mem::take(&mut a.holders), a.expires_at)
    } else {
        (Vec::new(), 0)
    };
    let body = ExtContent::AttachmentRenewed {
        id: row.wire_id,
        holders,
        expires_at,
    }
    .to_body();
    let sealed = sync::seal_rowless(q, device, &Target::Contact(contact), &body, now, rng)?;
    // No device of the asker reachable now: still owed, tried again.
    if sealed.is_empty() {
        return Ok(false);
    }
    if held && row.reupload_at.is_some_and(|at| at >= asked_at) {
        log_stored(q, &[id], contact, true, now)?;
    }
    settle_ask(q, id, contact)?;
    Ok(false)
}

/// The ask of `contact` for attachment `id` is no longer owed an answer.
fn settle_ask(q: &impl Queries, id: i64, contact: Fingerprint) -> Result<()> {
    q.conn()
        .execute(
            "UPDATE attachment_asks SET owed = 0 WHERE attachment = ?1 AND contact = ?2",
            params![id, contact.0.as_slice()],
        )
        .map_err(map_err)?;
    Ok(())
}

/// Applies the `AttachmentRenewed` of `from` to the attachment `id` it sent
/// me (`direction = In`, `sender_fp = from`; anything else is ignored),
/// only while an ask of this device is outstanding (`ask_again`: asked,
/// the last time less than `LIFETIME_SECS` and `EXPIRY_SKEW_SECS` before
/// `now`, as long as the sender keeps an ask owed): a renewal nobody asked
/// for never turns a download under way, failed or finished back. Its
/// reference gets `holders` and `expires_at` (at most `LIFETIME_SECS` and
/// the skew after `now`: no node keeps a chunk longer), and it becomes
/// `Announced` to download again, `Unavailable` with no holder, or
/// `Expired` (still to ask again) when already past its expiry at `now`.
/// A `Downloaded` one, or one of a kind this client does not know, is left
/// as it is.
pub(in crate::core) fn apply_renewal(
    q: &impl Queries,
    from: Fingerprint,
    id: &[u8; 16],
    holders: Vec<HolderNode>,
    expires_at: u64,
    now: u64,
) -> Result<()> {
    let row: Option<(i64, Option<i64>)> = q
        .conn()
        .query_row(
            "SELECT id, asked_at FROM attachments \
             WHERE direction = ?1 AND sender_fp = ?2 AND wire_id = ?3",
            params![Direction::In as i64, from.0.as_slice(), id.as_slice()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(map_err)?;
    let Some((row, asked_at)) = row else {
        return Ok(());
    };
    let outstanding = asked_at
        .is_some_and(|at| to_u64(at).saturating_add(LIFETIME_SECS + EXPIRY_SKEW_SECS) > now);
    if !outstanding {
        return Ok(());
    }
    let Some(mut row) = load_row(q, row)? else {
        return Ok(());
    };
    if row.asks == 0 || row.state == AttachmentState::Downloaded || known(&row.media).is_none() {
        return Ok(());
    }
    let expires_at = clamp_expiry(expires_at, now);
    let state = if holders.is_empty() {
        AttachmentState::Unavailable
    } else if expires_at <= now {
        AttachmentState::Expired
    } else {
        AttachmentState::Announced
    };
    let a = attachment_of(&mut row.media)?;
    a.holders = holders;
    a.expires_at = expires_at;
    store_ref(q, row.id, &row.media)?;
    set_state(q, row.id, state)
}
