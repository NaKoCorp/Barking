//! Reports (anti-abuse spec §5): the messages of a contact a report can
//! carry, and the report file of a contact or of a contact request, built
//! from the proofs the store kept (`proofs.rs`) through the `report` module.

use rand_core::CryptoRng;
use rusqlite::params;

use super::requests::get_request;
use super::{Core, load_card, proofs};
use crate::envelope::Proof;
use crate::identity::{DeviceCertificate, Fingerprint};
use crate::moderation::PUBLIC_KEY_LEN;
use crate::report::{self, Category, Selection, Shown};
use crate::store::{MessageId, Queries, arr, map_err, to_u64};
use crate::{CoreError, Result};

/// A message a report can carry: received from the contact and proven.
#[derive(Clone, Debug)]
pub struct Reportable {
    /// The message's row (`messages.id`), as the conversation names it.
    pub id: i64,
    pub message_id: MessageId,
    /// When it was received (the conversation's date).
    pub at: u64,
    /// The date its sender sealed it (the one the report proves).
    pub sent_at: u64,
    pub shown: Shown,
}

/// The received messages of `fp` that have a proof, oldest first, with
/// their proofs.
/// `(row, message id, received at, proof)`.
fn proven(q: &impl Queries, fp: Fingerprint) -> Result<Vec<(i64, MessageId, u64, Proof)>> {
    let mut st = q
        .conn()
        .prepare(
            "SELECT m.id, m.message_id, m.at FROM messages m \
             JOIN message_proofs p ON p.message_id = m.message_id \
             WHERE m.contact_fp = ?1 AND m.direction = 1 ORDER BY m.at, m.id",
        )
        .map_err(map_err)?;
    let rows = st
        .query_map(params![fp.0.as_slice()], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;
    let mut out = Vec::with_capacity(rows.len());
    for (row, id, at) in rows {
        let id = MessageId(arr(id)?);
        if let Some(proof) = proofs::get(q, id)? {
            out.push((row, id, to_u64(at), proof));
        }
    }
    Ok(out)
}

/// The certificates kept for the devices `proofs` name.
fn kept_devices<'a>(
    q: &impl Queries,
    proofs: impl IntoIterator<Item = &'a Proof>,
) -> Result<Vec<DeviceCertificate>> {
    let mut certs = Vec::new();
    for p in proofs {
        if let Some(c) = proofs::device_certificate(q, p.device)? {
            certs.push(c);
        }
    }
    Ok(certs)
}

impl Core {
    /// The messages of the contact `fp` a report can carry (spec §5.1,
    /// step 2): received, with a proof, oldest first. Not a contact:
    /// `UnknownContact`.
    pub fn reportable_messages(&self, fp: &Fingerprint) -> Result<Vec<Reportable>> {
        if self.store.get_contact(*fp)?.is_none() {
            return Err(CoreError::UnknownContact);
        }
        proven(&self.store, *fp)?
            .into_iter()
            .map(|(id, message_id, at, proof)| {
                Ok(Reportable {
                    id,
                    message_id,
                    at,
                    sent_at: proof.sent_at,
                    shown: report::describe(&proof.decode_body()?),
                })
            })
            .collect()
    }

    /// The sealed report file on the contact `fp` with the messages
    /// `selected` (none is allowed), for the moderation key `public`. A
    /// selected message that is not a proven message of `fp`:
    /// `Malformed("message not reportable")`. Not a contact:
    /// `UnknownContact`.
    pub fn build_report(
        &self,
        fp: &Fingerprint,
        selected: &[MessageId],
        category: Category,
        public: &[u8; PUBLIC_KEY_LEN],
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<u8>> {
        let contact = self
            .store
            .get_contact(*fp)?
            .ok_or(CoreError::UnknownContact)?;
        if selected.len() > report::MAX_ITEMS {
            return Err(CoreError::TooLarge);
        }
        let mut proven = proven(&self.store, *fp)?;
        let mut proofs = Vec::with_capacity(selected.len());
        for id in selected {
            let i = proven
                .iter()
                .position(|(_, m, _, _)| m == id)
                .ok_or(CoreError::Malformed("message not reportable"))?;
            proofs.push(proven.swap_remove(i).3);
        }
        proofs.sort_by_key(|p| p.sent_at);
        let devices = kept_devices(&self.store, &proofs)?;
        report::build(
            Selection {
                created_at: now,
                category,
                reporter: self.fingerprint(),
                reported: load_card(&contact.card)?,
                devices,
                proofs,
                invitation: None,
            },
            public,
            rng,
        )
    }

    /// The sealed report file on the contact request of `fp` (spec §5.1):
    /// the requester's card and the proof of its invitation; the held
    /// messages are not readable and not joined. No request:
    /// `UnknownContact`.
    pub fn build_request_report(
        &self,
        fp: &Fingerprint,
        category: Category,
        public: &[u8; PUBLIC_KEY_LEN],
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<u8>> {
        let request = get_request(&self.store, *fp)?.ok_or(CoreError::UnknownContact)?;
        let invitation = proofs::invitation(&self.store, *fp)?;
        let devices = kept_devices(&self.store, &invitation)?;
        report::build(
            Selection {
                created_at: now,
                category,
                reporter: self.fingerprint(),
                reported: load_card(&request.card)?,
                devices,
                proofs: Vec::new(),
                invitation,
            },
            public,
            rng,
        )
    }
}
