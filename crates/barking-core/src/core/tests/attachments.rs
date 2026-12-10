//! Attachment contents (spec partie B, "Référence dans le message"): the
//! largest album still fits tier L.

use super::*;
use crate::attachment::crypto::{chunk_count, padded_size};
use crate::attachment::{HOLDERS, MAX_ALBUM, MAX_ATTACHMENT_BYTES};
use crate::content::{
    MAX_BLURHASH_LEN, MAX_FILE_NAME_LEN, MAX_MIME_LEN, MAX_TTL_SECS, MAX_VIDEO_MS, MAX_VOICE_MS,
};
use crate::envelope::MAX_TEXT_LEN;
use crate::media::{AttachmentRef, HolderNode, MediaKind, MediaRef, MediaSource};

/// An attachment of `kind` with every field at its largest encoding.
fn largest(kind: MediaKind) -> MediaRef {
    let size = MAX_ATTACHMENT_BYTES;
    let padded = padded_size(size);
    let holders = (0..HOLDERS)
        .map(|i| HolderNode {
            id: [0xff - u8::try_from(i).unwrap(); 32],
            addr: format!("[ffff:ffff:ffff:ffff:ffff:ffff:ffff:fff{i}]:65535")
                .parse()
                .unwrap(),
        })
        .collect();
    let mut a = AttachmentRef {
        key: FileKey::from_bytes(&[0xff; 32]),
        chunks: chunk_count(padded),
        padded_size: padded,
        size,
        plain_hash: [0xff; 32],
        mime: "m".repeat(MAX_MIME_LEN),
        duration_ms: None,
        waveform: None,
        file_name: None,
        blurhash: None,
        holders,
        expires_at: u64::MAX,
    };
    match kind {
        MediaKind::Photo => a.blurhash = Some("~".repeat(MAX_BLURHASH_LEN)),
        MediaKind::Video => {
            a.duration_ms = Some(MAX_VIDEO_MS);
            a.blurhash = Some("~".repeat(MAX_BLURHASH_LEN));
        }
        MediaKind::Voice => {
            a.duration_ms = Some(MAX_VOICE_MS);
            a.waveform = Some([0xff; 32]);
        }
        _ => a.file_name = Some("\u{e9}".repeat(MAX_FILE_NAME_LEN / 2) + "n"),
    }
    MediaRef {
        kind: kind.as_u8(),
        source: MediaSource::Attachment(Box::new(a)),
        width: u16::MAX,
        height: u16::MAX,
    }
}

#[test]
fn album_of_ten_with_max_caption_fits_tier_l() {
    let (_d, mut a, mut t, b, _v1, mut rng) = alice_tablet_bob();
    answer_own_session(&mut a, &mut t, &mut rng);
    let mut items = vec![
        largest(MediaKind::Photo),
        largest(MediaKind::Video),
        largest(MediaKind::Voice),
    ];
    items.resize_with(MAX_ALBUM, || largest(MediaKind::File));
    let caption = "c".repeat(MAX_TEXT_LEN);
    let reply_to = Some(MessageRef {
        id: [0xff; 16],
        by_sender: true,
    });
    let message = ExtContent::Attachments {
        items: items.clone(),
        caption: caption.clone(),
        reply_to,
        ttl_secs: Some(MAX_TTL_SECS),
    };
    let copy = ExtContent::SyncAttachments {
        to: b.fingerprint(),
        items,
        caption,
        reply_to,
        ttl_secs: Some(MAX_TTL_SECS),
    };
    // Both are valid as they stand: the receiver would take them.
    for c in [&message, &copy] {
        let Body::Ext { kind, data, .. } = c.to_body() else {
            panic!("Ext expected")
        };
        assert_eq!(ExtContent::decode(kind, &data).unwrap().as_ref(), Some(c));
    }
    for (content, target, id) in [
        (&message, send::Target::Contact(b.fingerprint()), 0x53),
        (&copy, send::Target::OwnDevices, 0x54),
    ] {
        let sealed = seal_body(
            &mut a,
            &target,
            &content.to_body(),
            MessageId([id; 16]),
            &mut rng,
        );
        assert!(!sealed.is_empty());
        for (packet, _) in sealed {
            assert_eq!(packet.tier, Tier::L, "{content:?}");
        }
    }
}

/// The wire bytes of a reference did not change when its key became a
/// [`FileKey`]: a mirror struct with a plain `[u8; 32]` encodes the same
/// (the file's hash, `plain_hash`, after its size).
#[test]
fn reference_wire_bytes_unchanged() {
    #[derive(serde::Serialize)]
    struct Mirror {
        key: [u8; 32],
        chunks: u16,
        padded_size: u64,
        size: u64,
        plain_hash: [u8; 32],
        mime: String,
        duration_ms: Option<u32>,
        waveform: Option<[u8; 32]>,
        file_name: Option<String>,
        blurhash: Option<String>,
        holders: Vec<HolderNode>,
        expires_at: u64,
    }
    let MediaSource::Attachment(a) = largest(MediaKind::Photo).source else {
        panic!("attachment source expected")
    };
    let mirror = Mirror {
        key: *a.key.as_bytes(),
        chunks: a.chunks,
        padded_size: a.padded_size,
        size: a.size,
        plain_hash: a.plain_hash,
        mime: a.mime.clone(),
        duration_ms: a.duration_ms,
        waveform: a.waveform,
        file_name: a.file_name.clone(),
        blurhash: a.blurhash.clone(),
        holders: a.holders.clone(),
        expires_at: a.expires_at,
    };
    assert_eq!(
        postcard::to_allocvec(&*a).unwrap(),
        postcard::to_allocvec(&mirror).unwrap()
    );
}

// --- Task 7: sending, sealing once uploaded.

use crate::attachment::crypto::FileKey;
use crate::attachment::{LIFETIME_SECS, MAX_RECIPIENTS, STRIPPED_DATE, STRIPPED_LOCATION};
use crate::core::AttachmentInput;
use crate::store::AttachmentState;
use std::path::{Path, PathBuf};

/// Writes a prepared file of `len` bytes under `dir`, named `name`.
pub(super) fn prepared(dir: &Path, name: &str, len: usize) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, content(0, len as u64)).unwrap();
    path
}

/// Bytes `start..end` of every file `prepared` writes.
fn content(start: u64, end: u64) -> Vec<u8> {
    (start..end).map(|i| (i % 251) as u8).collect()
}

/// The BLAKE3 hash of a file of `size` bytes `prepared` writes: the
/// `plain_hash` of a received stub whose download `got` writes.
pub(super) fn content_hash(size: u64) -> [u8; 32] {
    *blake3::hash(&content(0, size)).as_bytes()
}

/// What a runner does for chunk `index` of the received `attachment`: its
/// plaintext (as `prepared` writes it) written at its offset in the local
/// file, when it has one (`AttachmentFiles::write_plain`), then recorded
/// (`Core::record_chunk_downloaded`).
pub(super) fn got(
    c: &mut Core,
    attachment: i64,
    index: u16,
    now: u64,
    rng: &mut impl rand_core::CryptoRng,
) -> crate::Result<()> {
    let row: Option<(Option<String>, Vec<u8>)> = c
        .store
        .conn()
        .query_row(
            "SELECT file, ref FROM attachments WHERE id = ?1",
            [attachment],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    if let Some((Some(file), media)) = row {
        let media: MediaRef = postcard::from_bytes(&media).unwrap();
        if let MediaSource::Attachment(a) = media.source {
            let start = u64::from(index) * crate::attachment::CHUNK_BYTES;
            let end = (start + crate::attachment::CHUNK_BYTES).min(a.size);
            if start < end {
                let _ = crate::attachment::files::AttachmentFiles::write_plain(
                    Path::new(&file),
                    a.size,
                    index,
                    &content(start, end),
                );
            }
        }
    }
    c.record_chunk_downloaded(attachment, index, now, rng)
}

pub(super) fn photo(path: PathBuf) -> AttachmentInput {
    AttachmentInput {
        path,
        kind: MediaKind::Photo,
        mime: "image/jpeg".into(),
        width: 640,
        height: 480,
        duration_ms: None,
        waveform: None,
        file_name: None,
        blurhash: Some("LEHV6nWB2yk8".into()),
        original_bytes: 2_000_000,
        stripped: STRIPPED_LOCATION | STRIPPED_DATE,
    }
}

pub(super) fn count(c: &Core, sql: &str) -> i64 {
    c.store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Files and directories under `dir` (none if it does not exist).
pub(super) fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, Iterator::count)
}

/// `pair`-like contact between `a` and a new party, sessions not opened.
pub(super) fn befriend(a: &mut Core, name: &str, seed: u8) -> (TempDir, Core) {
    let (d, mut c) = party(name, seed);
    let mut rng = StdRng::seed_from_u64(u64::from(seed));
    a.add_contact(&c.contact_card(name).unwrap(), Some(name), NOW, &mut rng)
        .unwrap();
    c.add_contact(
        &a.contact_card("Alice").unwrap(),
        Some("alice"),
        NOW,
        &mut rng,
    )
    .unwrap();
    (d, c)
}

#[test]
fn send_attachments_creates_uploading_rows() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let att = dir.path().join("att");
    a.set_attachments_dir(att.clone());
    let src = prepared(dir.path(), "photo.jpg", 5_000);
    let original = std::fs::read(&src).unwrap();
    let outbox = count(&a, "SELECT count(*) FROM outbox");
    let rows = a
        .send_attachments(
            &[b.fingerprint()],
            vec![photo(src.clone())],
            "the caption",
            None,
            None,
            NOW,
            &mut rng,
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    let row = a.store.message_by_row(rows[0]).unwrap().unwrap();
    assert_eq!(row.status, MessageStatus::Uploading);
    assert_eq!(row.body, "the caption");
    assert_eq!(row.contact_fp, b.fingerprint());
    // Nothing sealed: the send queue is as it was.
    assert_eq!(count(&a, "SELECT count(*) FROM outbox"), outbox);
    // The prepared file moved in: the source is gone, the copy whole.
    assert!(!src.exists());
    let (file, hash, state, bytes): (String, Vec<u8>, i64, Vec<u8>) = a
        .store
        .conn()
        .query_row(
            "SELECT file, plain_hash, state, ref FROM attachments",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert!(Path::new(&file).starts_with(&att));
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert_eq!(hash, blake3::hash(&original).as_bytes().to_vec());
    assert_eq!(state, AttachmentState::Uploading as i64);
    let media: MediaRef = postcard::from_bytes(&bytes).unwrap();
    let MediaSource::Attachment(r) = &media.source else {
        panic!("attachment source expected")
    };
    assert_eq!(r.size, 5_000);
    assert!(r.holders.is_empty());
    assert_eq!(r.expires_at, NOW + LIFETIME_SECS);
    assert_eq!(
        count(&a, "SELECT count(*) FROM message_attachments"),
        1,
        "linked"
    );
}

#[test]
fn send_attachments_limits() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    let att = dir.path().join("att");
    a.set_attachments_dir(att.clone());
    let bob = b.fingerprint();
    let one = || vec![photo(prepared(dir.path(), "p.jpg", 1_000))];
    let fake = |i: u8| Fingerprint([i; 32]);
    // 6 recipients.
    let six: Vec<Fingerprint> = (0..=u8::try_from(MAX_RECIPIENTS).unwrap())
        .map(fake)
        .collect();
    assert!(
        a.send_attachments(&six, one(), "", None, None, NOW, &mut rng)
            .is_err()
    );
    // 11 items.
    let eleven = (0..11)
        .map(|i| photo(prepared(dir.path(), &format!("{i}.jpg"), 100)))
        .collect();
    assert!(
        a.send_attachments(&[bob], eleven, "", None, None, NOW, &mut rng)
            .is_err()
    );
    // A file one byte over 200 MiB (sparse).
    let big = dir.path().join("big.bin");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(MAX_ATTACHMENT_BYTES + 1)
        .unwrap();
    let mut file = photo(big.clone());
    file.kind = MediaKind::File;
    file.blurhash = None;
    file.file_name = Some("big.bin".into());
    assert!(matches!(
        a.send_attachments(&[bob], vec![file], "", None, None, NOW, &mut rng),
        Err(CoreError::TooLarge)
    ));
    assert!(big.exists(), "a refused file is left where it was");
    // A reply to two recipients.
    let quoted = a.send_text(&bob, "quoted", NOW, &mut rng).unwrap();
    assert!(!quoted.is_empty());
    let quoted_row = full_row(&a, &bob, "quoted").id;
    assert!(matches!(
        a.send_attachments(
            &[bob, fake(9)],
            one(),
            "",
            Some(quoted_row),
            None,
            NOW,
            &mut rng
        ),
        Err(CoreError::Malformed(_))
    ));
    // The same prepared file twice: the second import fails after the
    // first one moved it in, which is then removed.
    let same = prepared(dir.path(), "same.jpg", 2_000);
    assert!(
        a.send_attachments(
            &[bob],
            vec![photo(same.clone()), photo(same)],
            "",
            None,
            None,
            NOW,
            &mut rng
        )
        .is_err()
    );
    // No row, no file left.
    assert_eq!(count(&a, "SELECT count(*) FROM attachments"), 0);
    assert_eq!(count(&a, "SELECT count(*) FROM message_attachments"), 0);
    assert_eq!(
        count(
            &a,
            &format!(
                "SELECT count(*) FROM messages WHERE status = {}",
                MessageStatus::Uploading as i64
            )
        ),
        0
    );
    assert_eq!(entries(&att), 0);
}

#[test]
fn shared_upload_one_attachment_many_messages() {
    let (da, mut a) = party("a", 1);
    a.set_attachments_dir(da.path().join("att"));
    let (_db, b) = befriend(&mut a, "b", 2);
    let (_dc, c) = befriend(&mut a, "c", 3);
    let (_dd, d) = befriend(&mut a, "d", 4);
    let mut rng = StdRng::seed_from_u64(5);
    let src = prepared(da.path(), "p.jpg", 3_000);
    let to = [b.fingerprint(), c.fingerprint(), d.fingerprint()];
    let rows = a
        .send_attachments(&to, vec![photo(src)], "", None, None, NOW, &mut rng)
        .unwrap();
    assert_eq!(rows.len(), 3);
    for (row, fp) in rows.iter().zip(to) {
        let m = a.store.message_by_row(*row).unwrap().unwrap();
        assert_eq!(m.contact_fp, fp);
        assert_eq!(m.status, MessageStatus::Uploading);
    }
    assert_eq!(count(&a, "SELECT count(*) FROM attachments"), 1);
    assert_eq!(count(&a, "SELECT count(*) FROM message_attachments"), 3);
    assert_eq!(
        count(
            &a,
            "SELECT count(DISTINCT attachment) FROM message_attachments"
        ),
        1
    );
}

/// The packets of my message `row` for the contact's devices (`own = 0`)
/// and for my other devices (`own = 1`), from the send queue.
fn queued(c: &Core, row: i64, own: bool) -> Vec<Packet> {
    let id = c.store.message_by_row(row).unwrap().unwrap().message_id;
    let mut stmt = c
        .store
        .conn()
        .prepare(
            "SELECT o.bytes FROM outbox o JOIN deliveries d ON d.packet_id = o.packet_id \
             WHERE d.message_id = ?1 AND d.own = ?2",
        )
        .unwrap();
    stmt.query_map(rusqlite::params![id.0.as_slice(), own], |r| {
        r.get::<_, Vec<u8>>(0)
    })
    .unwrap()
    .map(|b| Packet::decode(&b.unwrap()).unwrap())
    .collect()
}

#[test]
fn seal_waits_for_two_holders_per_chunk() {
    let (dir, mut a, t, mut b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let alice = a.fingerprint();
    let bob = b.fingerprint();
    // Bob answers: Alice's session with him is no longer an Initial.
    let a_id = a.device.public().id();
    let hello = seal_body(
        &mut b,
        &send::Target::ContactDevices(alice, vec![a_id]),
        &Body::Text("hello".into()),
        MessageId([0x70; 16]),
        &mut rng,
    );
    deliver(&mut a, &hello[0].0, &mut rng);
    let src = prepared(dir.path(), "nine.jpg", 9 << 20);
    let rows = a
        .send_attachments(&[bob], vec![photo(src)], "nine", None, None, NOW, &mut rng)
        .unwrap();
    let attachment: i64 = count(&a, "SELECT id FROM attachments");
    let holder = |b: u8| HolderNode {
        id: [b; 32],
        addr: format!("192.0.2.{b}:4433").parse().unwrap(),
    };
    let (ha, hb) = (holder(1), holder(2));
    let soon = NOW + LIFETIME_SECS - 600;
    for i in 0..3 {
        a.record_chunk_stored(attachment, ha, i, NOW + LIFETIME_SECS, NOW)
            .unwrap();
    }
    for i in 0..2 {
        a.record_chunk_stored(attachment, hb, i, soon, NOW).unwrap();
    }
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 0);
    let row = a.store.message_by_row(rows[0]).unwrap().unwrap();
    assert_eq!(row.status, MessageStatus::Uploading);
    a.record_chunk_stored(attachment, hb, 2, soon, NOW).unwrap();
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 1);
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 0);
    let row = a.store.message_by_row(rows[0]).unwrap().unwrap();
    assert_eq!(row.status, MessageStatus::Pending);
    // Bob's packet: `Attachments` with both holders and the smallest expiry.
    let packets = queued(&a, rows[0], false);
    assert_eq!(packets.len(), 1);
    let ExtContent::Attachments { items, caption, .. } = ext_of(&peek_envelope(&b, &packets[0]))
    else {
        panic!("Attachments expected")
    };
    assert_eq!(caption, "nine");
    assert_eq!(items.len(), 1);
    let MediaSource::Attachment(r) = &items[0].source else {
        panic!("attachment source expected")
    };
    assert_eq!(r.holders, vec![ha, hb]);
    assert_eq!(r.expires_at, soon);
    assert_eq!(r.size, 9 << 20);
    assert_eq!(r.chunks, 3);
    // A copy for my tablet.
    assert_eq!(queued(&a, rows[0], true).len(), 1);
    // Expected devices: Bob's device, then my tablet.
    let mut expected: Vec<(Vec<u8>, Vec<u8>)> = {
        let mut stmt = a
            .store
            .conn()
            .prepare("SELECT account, device FROM attachment_expected WHERE attachment = ?1")
            .unwrap();
        stmt.query_map([attachment], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    expected.sort();
    let mut want = vec![
        (bob.0.to_vec(), b.device.public().id().0.to_vec()),
        (alice.0.to_vec(), t.device.public().id().0.to_vec()),
    ];
    want.sort();
    assert_eq!(expected, want);
    // One `AttachmentStored`, first upload, on the two holders.
    let stored: Vec<TransparencyEvent> = a
        .transparency_log(100_000)
        .unwrap()
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| matches!(e, TransparencyEvent::AttachmentStored { .. }))
        .collect();
    assert_eq!(
        stored,
        vec![TransparencyEvent::AttachmentStored {
            contact: bob,
            kind: MediaKind::Photo.as_u8(),
            nodes: 2,
            expires_at: soon,
            bytes_before: 2_000_000,
            bytes_after: 9 << 20,
            stripped: STRIPPED_LOCATION | STRIPPED_DATE,
            again: false,
        }]
    );
}

#[test]
fn record_chunk_stored_refuses_a_fourth_holder() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let src = prepared(dir.path(), "p.jpg", 1_000);
    a.send_attachments(
        &[b.fingerprint()],
        vec![photo(src)],
        "",
        None,
        None,
        NOW,
        &mut rng,
    )
    .unwrap();
    let attachment: i64 = count(&a, "SELECT id FROM attachments");
    let holder = |b: u8| HolderNode {
        id: [b; 32],
        addr: format!("192.0.2.{b}:4433").parse().unwrap(),
    };
    for h in 1..=3 {
        a.record_chunk_stored(attachment, holder(h), 0, NOW + 100, NOW)
            .unwrap();
    }
    // The same holder again is no new holder.
    a.record_chunk_stored(attachment, holder(1), 0, NOW + 100, NOW)
        .unwrap();
    assert!(matches!(
        a.record_chunk_stored(attachment, holder(4), 0, NOW + 100, NOW),
        Err(CoreError::Malformed(_))
    ));
    // No such chunk.
    assert!(matches!(
        a.record_chunk_stored(attachment, holder(1), 1, NOW + 100, NOW),
        Err(CoreError::Malformed(_))
    ));
    let state: i64 = count(&a, "SELECT state FROM attachments");
    assert_eq!(state, AttachmentState::Uploaded as i64);
}

/// An uploading message has no delivery to recompute from: its state is
/// kept until it is sealed, even if a delivery row shows up.
#[test]
fn recompute_never_overwrites_uploading() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let src = prepared(dir.path(), "p.jpg", 1_000);
    let rows = a
        .send_attachments(
            &[b.fingerprint()],
            vec![photo(src)],
            "",
            None,
            None,
            NOW,
            &mut rng,
        )
        .unwrap();
    let id = a.store.message_by_row(rows[0]).unwrap().unwrap().message_id;
    a.store
        .transaction(|tx| {
            tx.add_delivery(
                id,
                PacketId([0x31; 16]),
                b.device.public().id(),
                false,
                NOW,
                1,
            )?;
            delivery::recompute_message_status(tx, id)
        })
        .unwrap();
    let row = a.store.message_by_row(rows[0]).unwrap().unwrap();
    assert_eq!(row.status, MessageStatus::Uploading);
}

/// A file key is never reused between two sends of the same file.
#[test]
fn each_send_draws_its_own_key() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    for name in ["x.jpg", "y.jpg"] {
        let src = prepared(dir.path(), name, 1_000);
        a.send_attachments(
            &[b.fingerprint()],
            vec![photo(src)],
            "",
            None,
            None,
            NOW,
            &mut rng,
        )
        .unwrap();
    }
    let keys: Vec<Vec<u8>> = {
        let mut stmt = a
            .store
            .conn()
            .prepare("SELECT ref FROM attachments")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    let key = |bytes: &[u8]| {
        let m: MediaRef = postcard::from_bytes(bytes).unwrap();
        let MediaSource::Attachment(r) = m.source else {
            panic!()
        };
        *r.key.as_bytes()
    };
    assert_ne!(key(&keys[0]), key(&keys[1]));
}

// --- Task 8: transfer jobs and progress.

use crate::attachment::crypto::{delete_signed_bytes, placement};
use crate::attachment::{NetKind, UPLOAD_GIVE_UP_SECS};
use crate::core::{AttachmentPhase, TransferJob};
use crate::store::MessageInsert;

fn holder(b: u8) -> HolderNode {
    HolderNode {
        id: [b; 32],
        addr: format!("192.0.2.{b}:4433").parse().unwrap(),
    }
}

/// Bob answers Alice: her session with him is no longer an Initial.
fn bob_answers(a: &mut Core, b: &mut Core, rng: &mut StdRng) {
    let hello = seal_body(
        b,
        &send::Target::ContactDevices(a.fingerprint(), vec![a.device.public().id()]),
        &Body::Text("hello".into()),
        MessageId([0x70; 16]),
        rng,
    );
    deliver(a, &hello[0].0, rng);
}

/// Alice sends Bob a photo of `len` bytes; returns its message row and
/// attachment row.
fn send_photo(dir: &Path, a: &mut Core, b: &Core, len: usize, rng: &mut StdRng) -> (i64, i64) {
    let src = prepared(dir, "send.jpg", len);
    let rows = a
        .send_attachments(
            &[b.fingerprint()],
            vec![photo(src)],
            "",
            None,
            None,
            NOW,
            rng,
        )
        .unwrap();
    let attachment = a
        .store
        .conn()
        .query_row(
            "SELECT attachment FROM message_attachments WHERE message_row = ?1",
            [rows[0]],
            |r| r.get(0),
        )
        .unwrap();
    (rows[0], attachment)
}

fn uploads(jobs: &[TransferJob]) -> Vec<&crate::core::UploadJob> {
    jobs.iter()
        .filter_map(|j| match j {
            TransferJob::Upload(u) => Some(u),
            _ => None,
        })
        .collect()
}

fn downloads(jobs: &[TransferJob]) -> Vec<&crate::core::DownloadJob> {
    jobs.iter()
        .filter_map(|j| match j {
            TransferJob::Download(d) => Some(d),
            _ => None,
        })
        .collect()
}

fn erasures(jobs: &[TransferJob]) -> Vec<&crate::core::EraseJob> {
    jobs.iter()
        .filter_map(|j| match j {
            TransferJob::Erase(e) => Some(e),
            _ => None,
        })
        .collect()
}

fn state_of(c: &Core, attachment: i64) -> i64 {
    c.store
        .conn()
        .query_row(
            "SELECT state FROM attachments WHERE id = ?1",
            [attachment],
            |r| r.get(0),
        )
        .unwrap()
}

/// What receiving would store (Task 9 receives for real): a message from
/// `from` carrying one attachment of `kind` and `size` bytes on two
/// holders, `Announced`. Returns its message row and attachment row.
fn received_stub(
    c: &mut Core,
    from: Fingerprint,
    kind: MediaKind,
    size: u64,
    seed: u8,
) -> (i64, i64) {
    let key = FileKey::from_bytes(&[seed; 32]);
    let padded = padded_size(size);
    let media = MediaRef {
        kind: kind.as_u8(),
        source: MediaSource::Attachment(Box::new(AttachmentRef {
            key: key.clone(),
            chunks: chunk_count(padded),
            padded_size: padded,
            size,
            plain_hash: content_hash(size),
            mime: "video/mp4".into(),
            duration_ms: Some(3_000),
            waveform: None,
            file_name: None,
            blurhash: None,
            holders: vec![holder(1), holder(2)],
            expires_at: NOW + LIFETIME_SECS,
        })),
        width: 1280,
        height: 720,
    };
    c.store
        .transaction(|tx| {
            tx.insert_message_row(&MessageInsert {
                contact_fp: from,
                direction: Direction::In,
                body: String::new(),
                status: MessageStatus::Received,
                at: NOW,
                message_id: MessageId([seed; 16]),
                wire_id: Some([seed; 16]),
                reply_to: None,
                reply_ref: None,
                placeholder: false,
                ttl_secs: None,
                seen_at: None,
                expire_at: None,
                media: None,
            })?;
            let row: i64 = tx
                .conn()
                .query_row(
                    "SELECT id FROM messages WHERE message_id = ?1",
                    [[seed; 16].as_slice()],
                    |r| r.get(0),
                )
                .unwrap();
            tx.conn().execute(
                "INSERT INTO attachments(wire_id, direction, sender_fp, ref, state, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    crate::attachment::crypto::wire_id(&key).as_slice(),
                    Direction::In as i64,
                    from.0.as_slice(),
                    postcard::to_allocvec(&media).unwrap(),
                    AttachmentState::Announced as i64,
                    NOW as i64,
                ],
            ).unwrap();
            let attachment = tx.conn().last_insert_rowid();
            tx.conn().execute(
                "INSERT INTO message_attachments(message_row, idx, attachment) VALUES (?1, 0, ?2)",
                [row, attachment],
            ).unwrap();
            Ok((row, attachment))
        })
        .unwrap()
}

/// Review Focus 1: the app killed mid-upload and reopened resumes at the
/// next chunk not on a holder, and seals the message once.
#[test]
fn upload_resumes_at_the_next_chunk() {
    let (dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let att = dir.path().join("att");
    a.set_attachments_dir(att.clone());
    bob_answers(&mut a, &mut b, &mut rng);
    let (row, attachment) = send_photo(dir.path(), &mut a, &b, 9 << 20, &mut rng);
    for h in [holder(1), holder(2)] {
        for i in 0..2 {
            a.record_chunk_stored(attachment, h, i, NOW + LIFETIME_SECS, NOW)
                .unwrap();
        }
    }
    drop(a);
    let mut a = Core::open(&dir.path().join("a"), &[1; 32], NOW + 60).unwrap();
    a.set_attachments_dir(att);
    let jobs = a.next_transfers(NOW + 60, NetKind::Cellular).unwrap();
    assert_eq!(jobs.len(), 1);
    let up = uploads(&jobs)[0];
    assert_eq!(up.attachment, attachment);
    assert_eq!(up.size, 9 << 20);
    assert_eq!(up.padded, padded_size(9 << 20));
    assert_eq!(up.expires_at, NOW + LIFETIME_SECS);
    assert_eq!(up.placement, placement(&up.key));
    assert!(!up.again);
    assert!(up.file.is_file());
    let progress: Vec<_> = up
        .holders
        .iter()
        .map(|h| (h.node, h.done.clone()))
        .collect();
    assert_eq!(
        progress,
        vec![(holder(1), vec![0, 1]), (holder(2), vec![0, 1])]
    );
    for h in [holder(1), holder(2)] {
        a.record_chunk_stored(attachment, h, 2, NOW + LIFETIME_SECS, NOW + 70)
            .unwrap();
    }
    assert_eq!(a.seal_ready_attachments(NOW + 70, &mut rng).unwrap(), 1);
    assert_eq!(a.seal_ready_attachments(NOW + 70, &mut rng).unwrap(), 0);
    let message = a.store.message_by_row(row).unwrap().unwrap();
    assert_eq!(message.status, MessageStatus::Pending);
    let views = a.attachment_views(row, NOW + 70, NetKind::Wifi).unwrap();
    assert_eq!(views[0].phase, AttachmentPhase::Sent);
    assert_eq!(views[0].done_bytes, 9 << 20);
    assert_eq!(views[0].holders, 2);
    assert!(views[0].path.is_some(), "my own sent file");
}

/// Plan, "message state while uploading": the third holder keeps filling
/// after the seal, and a holder that is not complete can be replaced.
#[test]
fn third_holder_keeps_uploading() {
    let (dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    bob_answers(&mut a, &mut b, &mut rng);
    let (_row, attachment) = send_photo(dir.path(), &mut a, &b, 5 << 20, &mut rng);
    for h in [holder(1), holder(2)] {
        for i in 0..2 {
            a.record_chunk_stored(attachment, h, i, NOW + LIFETIME_SECS, NOW)
                .unwrap();
        }
    }
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 1);
    a.record_chunk_stored(attachment, holder(3), 0, NOW + LIFETIME_SECS, NOW)
        .unwrap();
    let jobs = a.next_transfers(NOW + 10, NetKind::Wifi).unwrap();
    let ups = uploads(&jobs);
    assert_eq!(ups.len(), 1);
    let done: Vec<_> = ups[0]
        .holders
        .iter()
        .map(|h| (h.node, h.done.clone()))
        .collect();
    assert_eq!(
        done,
        vec![
            (holder(1), vec![0, 1]),
            (holder(2), vec![0, 1]),
            (holder(3), vec![0])
        ]
    );
    // A complete holder is kept, an incomplete one goes.
    a.drop_holder(attachment, holder(1).id).unwrap();
    a.drop_holder(attachment, holder(3).id).unwrap();
    let jobs = a.next_transfers(NOW + 20, NetKind::Wifi).unwrap();
    let nodes: Vec<_> = uploads(&jobs)[0].holders.iter().map(|h| h.node).collect();
    assert_eq!(nodes, vec![holder(1), holder(2)]);
    // Once on three holders, nothing left to upload.
    for i in 0..2 {
        a.record_chunk_stored(attachment, holder(4), i, NOW + LIFETIME_SECS, NOW + 30)
            .unwrap();
    }
    let jobs = a.next_transfers(NOW + 40, NetKind::Wifi).unwrap();
    assert!(uploads(&jobs).is_empty());
    assert_eq!(state_of(&a, attachment), AttachmentState::Uploaded as i64);
}

#[test]
fn upload_gives_up_after_a_day() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let (row, attachment) = send_photo(dir.path(), &mut a, &b, 5 << 20, &mut rng);
    a.record_chunk_stored(attachment, holder(1), 0, NOW + LIFETIME_SECS, NOW)
        .unwrap();
    // Just under a day: still going.
    let jobs = a
        .next_transfers(NOW + UPLOAD_GIVE_UP_SECS - 1, NetKind::Wifi)
        .unwrap();
    assert_eq!(uploads(&jobs).len(), 1);
    let later = NOW + 86_401;
    let jobs = a.next_transfers(later, NetKind::Wifi).unwrap();
    assert!(uploads(&jobs).is_empty());
    assert_eq!(
        state_of(&a, attachment),
        AttachmentState::UploadFailed as i64
    );
    let views = a.attachment_views(row, later, NetKind::Wifi).unwrap();
    assert_eq!(views[0].phase, AttachmentPhase::Failed);
    let now = later + 5;
    a.retry_transfer(row, now).unwrap();
    assert_eq!(state_of(&a, attachment), AttachmentState::Uploading as i64);
    let jobs = a.next_transfers(now, NetKind::Wifi).unwrap();
    let ups = uploads(&jobs);
    assert_eq!(ups.len(), 1);
    assert_eq!(ups[0].expires_at, now + 604_800);
    // The holder that took part of it is dropped: new nodes are tried.
    assert!(ups[0].holders.is_empty());
    assert_eq!(count(&a, "SELECT count(*) FROM attachment_holders"), 0);
}

/// The path of the prepared file of my attachment `attachment`.
fn file_of(c: &Core, attachment: i64) -> PathBuf {
    c.store
        .conn()
        .query_row(
            "SELECT file FROM attachments WHERE id = ?1",
            [attachment],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
        .into()
}

/// Changes the first byte of the read-only file `file`, its length kept.
fn alter(file: &Path) {
    let mut perms = std::fs::metadata(file).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(file, perms).unwrap();
    let mut bytes = std::fs::read(file).unwrap();
    bytes[0] ^= 1;
    std::fs::write(file, bytes).unwrap();
}

/// "Réessayer" after an upload gave up keeps a holder that took every
/// chunk (its chunks put again under the new expiry) and drops those that
/// took part of it (gone for good, they would end every run again).
#[test]
fn retry_drops_partial_holders() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let (row, attachment) = send_photo(dir.path(), &mut a, &b, 5 << 20, &mut rng);
    for h in [holder(1), holder(2)] {
        a.record_chunk_stored(attachment, h, 0, NOW + LIFETIME_SECS, NOW)
            .unwrap();
    }
    for i in 0..2 {
        a.record_chunk_stored(attachment, holder(3), i, NOW + LIFETIME_SECS, NOW)
            .unwrap();
    }
    let later = NOW + UPLOAD_GIVE_UP_SECS + 1;
    assert!(uploads(&a.next_transfers(later, NetKind::Wifi).unwrap()).is_empty());
    assert_eq!(
        state_of(&a, attachment),
        AttachmentState::UploadFailed as i64
    );
    a.retry_transfer(row, later).unwrap();
    let jobs = a.next_transfers(later, NetKind::Wifi).unwrap();
    let ups = uploads(&jobs);
    assert_eq!(ups.len(), 1);
    let progress: Vec<_> = ups[0]
        .holders
        .iter()
        .map(|h| (h.node, h.done.clone()))
        .collect();
    assert_eq!(progress, vec![(holder(3), vec![])]);
}

/// "Réessayer" never encrypts a prepared file changed since its import
/// under the same key and nonces: the attachment leaves with no holder
/// (the recipient shows it "plus disponible"), nothing uploads.
#[test]
fn retry_with_changed_file_leaves_without_holder() {
    let (dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    bob_answers(&mut a, &mut b, &mut rng);
    let (row, attachment) = send_photo(dir.path(), &mut a, &b, 5 << 20, &mut rng);
    a.record_chunk_stored(attachment, holder(1), 0, NOW + LIFETIME_SECS, NOW)
        .unwrap();
    let later = NOW + UPLOAD_GIVE_UP_SECS + 1;
    assert!(uploads(&a.next_transfers(later, NetKind::Wifi).unwrap()).is_empty());
    alter(&file_of(&a, attachment));
    a.retry_transfer(row, later).unwrap();
    assert!(uploads(&a.next_transfers(later, NetKind::Wifi).unwrap()).is_empty());
    assert_eq!(count(&a, "SELECT count(*) FROM attachment_holders"), 0);
    assert_eq!(a.seal_ready_attachments(later, &mut rng).unwrap(), 1);
    assert!(stored_ref(&a, attachment).holders.is_empty());
    assert!(uploads(&a.next_transfers(later + 1, NetKind::Wifi).unwrap()).is_empty());
}

#[test]
fn downloads_follow_policy() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let bob = b.fingerprint();
    let (row, attachment) = received_stub(&mut a, bob, MediaKind::Video, 5 << 20, 0x41);
    assert!(downloads(&a.next_transfers(NOW, NetKind::Cellular).unwrap()).is_empty());
    let views = a.attachment_views(row, NOW, NetKind::Cellular).unwrap();
    assert_eq!(views.len(), 1);
    assert!(!views[0].auto);
    assert_eq!(views[0].phase, AttachmentPhase::ToDownload);
    assert_eq!(views[0].kind, Some(MediaKind::Video));
    assert_eq!((views[0].width, views[0].height), (1280, 720));
    assert_eq!(views[0].done_bytes, 0);
    assert_eq!(views[0].holders, 2);
    assert_eq!(views[0].asks_left, 3);
    assert!(views[0].path.is_none());
    a.request_download(row, 0, NOW, &mut rng).unwrap();
    let jobs = a.next_transfers(NOW, NetKind::Cellular).unwrap();
    let downs = downloads(&jobs);
    assert_eq!(downs.len(), 1);
    assert_eq!(downs[0].attachment, attachment);
    assert_eq!(downs[0].holders, vec![holder(1), holder(2)]);
    assert!(downs[0].done.is_empty());
    assert!(downs[0].file.is_file(), "created for the download");
    // On Wi-Fi a video goes without a touch.
    let (row2, _) = received_stub(&mut a, bob, MediaKind::Video, 5 << 20, 0x42);
    assert!(a.attachment_views(row2, NOW, NetKind::Wifi).unwrap()[0].auto);
    assert_eq!(
        downloads(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).len(),
        2
    );
    // Chunk by chunk to `Ready`; the path shows only then.
    got(&mut a, attachment, 1, NOW, &mut rng).unwrap();
    let view = &a.attachment_views(row, NOW, NetKind::Wifi).unwrap()[0];
    assert_eq!(view.phase, AttachmentPhase::Downloading);
    assert_eq!(view.done_bytes, 1 << 20);
    assert!(view.path.is_none());
    let job = downloads(&a.next_transfers(NOW, NetKind::Cellular).unwrap())
        .into_iter()
        .find(|d| d.attachment == attachment)
        .map(|d| d.done.clone());
    assert_eq!(job, Some(vec![1]));
    // Cancelled: back to waiting for a touch, the chunk kept.
    a.cancel_transfer(row, 0, NOW).unwrap();
    assert!(downloads(&a.next_transfers(NOW, NetKind::Cellular).unwrap()).is_empty());
    assert_eq!(state_of(&a, attachment), AttachmentState::Announced as i64);
    a.request_download(row, 0, NOW, &mut rng).unwrap();
    got(&mut a, attachment, 0, NOW, &mut rng).unwrap();
    let view = &a.attachment_views(row, NOW, NetKind::Wifi).unwrap()[0];
    assert_eq!(view.phase, AttachmentPhase::Ready);
    assert_eq!(view.done_bytes, 5 << 20);
    assert!(view.path.is_some());
    // Failed, then retried; expired past its expiry.
    a.record_download_failed(row2_attachment(&a, row2), false, NOW)
        .unwrap();
    assert_eq!(
        a.attachment_views(row2, NOW, NetKind::Wifi).unwrap()[0].phase,
        AttachmentPhase::Failed
    );
    a.retry_transfer(row2, NOW).unwrap();
    assert_eq!(
        state_of(&a, row2_attachment(&a, row2)),
        AttachmentState::Downloading as i64
    );
    let past = NOW + LIFETIME_SECS;
    assert!(downloads(&a.next_transfers(past, NetKind::Wifi).unwrap()).is_empty());
    a.record_download_failed(row2_attachment(&a, row2), true, past)
        .unwrap();
    assert_eq!(
        a.attachment_views(row2, past, NetKind::Wifi).unwrap()[0].phase,
        AttachmentPhase::Expired
    );
}

fn row2_attachment(c: &Core, row: i64) -> i64 {
    c.store
        .conn()
        .query_row(
            "SELECT attachment FROM message_attachments WHERE message_row = ?1",
            [row],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn erase_job_only_when_all_confirmed() {
    let (dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    bob_answers(&mut a, &mut b, &mut rng);
    let (_row, attachment) = send_photo(dir.path(), &mut a, &b, 1_000, &mut rng);
    for h in [holder(1), holder(2)] {
        a.record_chunk_stored(attachment, h, 0, NOW + LIFETIME_SECS, NOW)
            .unwrap();
    }
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 1);
    assert_eq!(
        count(&a, "SELECT count(*) FROM attachment_expected"),
        2,
        "Bob's device and my tablet"
    );
    assert!(erasures(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).is_empty());
    let confirm = |c: &Core, limit: &str| {
        c.store
            .conn()
            .execute(
                &format!(
                    "UPDATE attachment_expected SET confirmed_at = {NOW} \
                     WHERE rowid IN (SELECT rowid FROM attachment_expected \
                     WHERE confirmed_at IS NULL {limit})"
                ),
                [],
            )
            .unwrap();
    };
    confirm(&a, "LIMIT 1");
    assert!(erasures(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).is_empty());
    confirm(&a, "");
    let at = NOW + 5;
    let jobs = a.next_transfers(at, NetKind::Wifi).unwrap();
    let erase = erasures(&jobs);
    assert_eq!(erase.len(), 1);
    let e = erase[0];
    assert_eq!(e.attachment, attachment);
    assert_eq!(e.at, at);
    assert_eq!(e.holders, vec![holder(1), holder(2)]);
    let key = ed25519_dalek::VerifyingKey::from_bytes(&e.delete_public).unwrap();
    // One signature per holder, naming it.
    assert_eq!(e.sigs.len(), e.holders.len());
    for (h, sig) in e.holders.iter().zip(&e.sigs) {
        key.verify_strict(
            &delete_signed_bytes(&h.id, &e.delete_public, at),
            &ed25519_dalek::Signature::from_bytes(sig),
        )
        .unwrap();
    }
    assert_ne!(e.sigs[0], e.sigs[1]);
    // Erased: logged once per contact, never listed again.
    a.record_erased(attachment, &BOTH_HOLDERS, at).unwrap();
    a.record_erased(attachment, &BOTH_HOLDERS, at + 1).unwrap();
    assert!(erasures(&a.next_transfers(at + 2, NetKind::Wifi).unwrap()).is_empty());
    let erased: Vec<TransparencyEvent> = a
        .transparency_log(100_000)
        .unwrap()
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| matches!(e, TransparencyEvent::AttachmentErased { .. }))
        .collect();
    assert_eq!(
        erased,
        vec![TransparencyEvent::AttachmentErased {
            contact: b.fingerprint(),
            nodes: 2
        }]
    );
}

#[test]
fn cancel_upload_deletes_the_message() {
    let (da, mut a) = party("a", 1);
    let att = da.path().join("att");
    a.set_attachments_dir(att.clone());
    let (_db, b) = befriend(&mut a, "b", 2);
    let (_dc, c) = befriend(&mut a, "c", 3);
    let mut rng = StdRng::seed_from_u64(6);
    // A shared photo and a photo of Bob's alone.
    let shared = a
        .send_attachments(
            &[b.fingerprint(), c.fingerprint()],
            vec![photo(prepared(da.path(), "s.jpg", 1_000))],
            "",
            None,
            None,
            NOW,
            &mut rng,
        )
        .unwrap();
    let alone = a
        .send_attachments(
            &[b.fingerprint()],
            vec![photo(prepared(da.path(), "x.jpg", 1_000))],
            "",
            None,
            None,
            NOW,
            &mut rng,
        )
        .unwrap();
    assert_eq!(entries(&att), 2);
    // Bob's copy of the shared photo goes; Carol's keeps the attachment.
    a.cancel_transfer(shared[0], 0, NOW + 9).unwrap();
    assert!(a.store.message_by_row(shared[0]).unwrap().is_none());
    // Tombstoned at the cancel.
    assert_eq!(
        count(&a, "SELECT max(at) FROM deleted_messages"),
        i64::try_from(NOW + 9).unwrap()
    );
    assert_eq!(count(&a, "SELECT count(*) FROM attachments"), 2);
    assert_eq!(entries(&att), 2);
    // Bob's own photo goes with its file.
    let (_, alone_attachment) = (alone[0], row2_attachment(&a, alone[0]));
    a.record_chunk_stored(alone_attachment, holder(1), 0, NOW + 100, NOW)
        .unwrap();
    a.cancel_transfer(alone[0], 0, NOW + 9).unwrap();
    assert!(a.store.message_by_row(alone[0]).unwrap().is_none());
    assert_eq!(count(&a, "SELECT count(*) FROM attachments"), 1);
    assert_eq!(count(&a, "SELECT count(*) FROM attachment_holders"), 0);
    assert_eq!(count(&a, "SELECT count(*) FROM message_attachments"), 1);
    assert_eq!(entries(&att), 1);
    assert!(uploads(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).len() == 1);
    // A message gone or an index past the album.
    assert!(matches!(
        a.cancel_transfer(alone[0], 0, NOW + 9),
        Err(CoreError::MessageNotFound)
    ));
    assert!(matches!(
        a.cancel_transfer(shared[1], 1, NOW + 9),
        Err(CoreError::Malformed(_))
    ));
}

/// A download the user cancelled never starts again by itself, whatever
/// the network; a touch on it downloads it.
#[test]
fn cancelled_auto_download_sticks() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let (row, attachment) = received_stub(&mut a, b.fingerprint(), MediaKind::Photo, 1_000, 0x43);
    let listed = |a: &mut Core| {
        downloads(&a.next_transfers(NOW, NetKind::Wifi).unwrap())
            .iter()
            .any(|d| d.attachment == attachment)
    };
    assert!(listed(&mut a), "a photo downloads by itself on Wi-Fi");
    a.cancel_transfer(row, 0, NOW).unwrap();
    assert!(!listed(&mut a));
    assert!(!listed(&mut a), "still not on a later call");
    assert!(!a.attachment_views(row, NOW, NetKind::Wifi).unwrap()[0].auto);
    a.request_download(row, 0, NOW, &mut rng).unwrap();
    assert!(listed(&mut a));
}

/// A chunk the runner still records after a cancel is kept, but the
/// download stays cancelled; a touch then finds it whole.
#[test]
fn chunk_after_cancel_keeps_download_cancelled() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let (row, attachment) = received_stub(&mut a, b.fingerprint(), MediaKind::Photo, 1_000, 0x44);
    assert_eq!(
        downloads(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).len(),
        1
    );
    a.cancel_transfer(row, 0, NOW).unwrap();
    got(&mut a, attachment, 0, NOW, &mut rng).unwrap();
    assert_eq!(state_of(&a, attachment), AttachmentState::Announced as i64);
    assert_eq!(
        a.attachment_views(row, NOW, NetKind::Wifi).unwrap()[0].phase,
        AttachmentPhase::ToDownload
    );
    assert!(downloads(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).is_empty());
    a.request_download(row, 0, LATER, &mut rng).unwrap();
    assert_eq!(state_of(&a, attachment), AttachmentState::Downloaded as i64);
    // Downloaded by the touch: its confirmation leaves then.
    assert_eq!(rowless_to(&a, b.device.public().id(), LATER).len(), 1);
}

/// Spec partie D: a received video shows its file once its first chunk is
/// in (for a poster frame), and only until it is `Ready`, where `path`
/// takes over. Never for a photo, nor for my own video.
#[test]
fn head_path_once_first_chunk_of_received_video() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let bob = b.fingerprint();
    let size = 9 << 20;
    assert_eq!(chunk_count(padded_size(size)), 3);
    let (row, attachment) = received_stub(&mut a, bob, MediaKind::Video, size, 0x45);
    let head = |a: &Core| a.attachment_views(row, NOW, NetKind::Wifi).unwrap()[0].clone();
    assert!(head(&a).head_path.is_none(), "no file before the download");
    // The download job creates the file.
    let file = downloads(&a.next_transfers(NOW, NetKind::Wifi).unwrap())
        .into_iter()
        .find(|d| d.attachment == attachment)
        .map(|d| d.file.clone())
        .unwrap();
    assert!(file.is_file());
    got(&mut a, attachment, 1, NOW, &mut rng).unwrap();
    let view = head(&a);
    assert_eq!(view.phase, AttachmentPhase::Downloading);
    assert!(view.head_path.is_none(), "chunk 0 not in yet");
    got(&mut a, attachment, 0, NOW, &mut rng).unwrap();
    let view = head(&a);
    assert_eq!(view.phase, AttachmentPhase::Downloading);
    assert_eq!(view.head_path.as_deref(), Some(file.as_path()));
    assert!(view.path.is_none());
    // A file gone shows none.
    let bytes = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert!(head(&a).head_path.is_none(), "missing file");
    std::fs::write(&file, bytes).unwrap();
    assert!(head(&a).head_path.is_some());
    // Ready: `path` takes over.
    got(&mut a, attachment, 2, NOW, &mut rng).unwrap();
    let view = head(&a);
    assert_eq!(view.phase, AttachmentPhase::Ready);
    assert!(view.head_path.is_none());
    assert_eq!(view.path.as_deref(), Some(file.as_path()));

    // A received photo, its first chunk in: none.
    let (prow, photo_att) = received_stub(&mut a, bob, MediaKind::Photo, size, 0x46);
    assert!(
        downloads(&a.next_transfers(NOW, NetKind::Wifi).unwrap())
            .iter()
            .any(|d| d.attachment == photo_att && d.file.is_file())
    );
    got(&mut a, photo_att, 0, NOW, &mut rng).unwrap();
    let view = &a.attachment_views(prow, NOW, NetKind::Wifi).unwrap()[0];
    assert_eq!(view.phase, AttachmentPhase::Downloading);
    assert!(view.head_path.is_none());

    // My own video: `path`, never `head_path`.
    let src = prepared(dir.path(), "mine.mp4", 300_000);
    let mine = a
        .send_attachments(&[bob], vec![video(src)], "", None, None, NOW, &mut rng)
        .unwrap()[0];
    let view = &a.attachment_views(mine, NOW, NetKind::Wifi).unwrap()[0];
    assert_eq!(view.phase, AttachmentPhase::Uploading);
    assert!(view.path.is_some());
    assert!(view.head_path.is_none());
}

/// Once every expected device confirmed, the erasure takes the attachment
/// and the third holder is no longer filled in the same run.
#[test]
fn no_third_holder_once_all_confirmed() {
    let (dir, mut a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    bob_answers(&mut a, &mut b, &mut rng);
    let (_row, attachment) = send_photo(dir.path(), &mut a, &b, 1_000, &mut rng);
    for h in [holder(1), holder(2)] {
        a.record_chunk_stored(attachment, h, 0, NOW + LIFETIME_SECS, NOW)
            .unwrap();
    }
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 1);
    assert_eq!(
        uploads(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).len(),
        1
    );
    a.store
        .conn()
        .execute("UPDATE attachment_expected SET confirmed_at = 1", [])
        .unwrap();
    let jobs = a.next_transfers(NOW, NetKind::Wifi).unwrap();
    assert!(uploads(&jobs).is_empty());
    assert_eq!(erasures(&jobs).len(), 1);
}

// --- Task 9: receiving attachments, the sync copy, history.

const CAPTION: &str = "holiday";

/// Alice sends `to` an album of `n` photos (one chunk each) with
/// [`CAPTION`], every chunk on two holders, and seals it; returns her
/// message rows, in the order of `to`.
fn send_album(
    dir: &Path,
    a: &mut Core,
    to: &[Fingerprint],
    n: usize,
    rng: &mut StdRng,
) -> Vec<i64> {
    let items = (0..n)
        .map(|i| photo(prepared(dir, &format!("album{i}.jpg"), 5_000 + i)))
        .collect();
    let rows = a
        .send_attachments(to, items, CAPTION, None, None, NOW, rng)
        .unwrap();
    for attachment in linked_attachments(a, rows[0]) {
        for h in [holder(1), holder(2)] {
            a.record_chunk_stored(attachment, h, 0, NOW + LIFETIME_SECS, NOW)
                .unwrap();
        }
    }
    assert_eq!(
        a.seal_ready_attachments(NOW, rng).unwrap(),
        u32::try_from(to.len()).unwrap()
    );
    rows
}

/// The attachment rows linked to the message row `row`, in album order.
fn linked_attachments(c: &Core, row: i64) -> Vec<i64> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT attachment FROM message_attachments WHERE message_row = ?1 ORDER BY idx")
        .unwrap();
    stmt.query_map([row], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// The rows of the conversation with `contact` whose body is [`CAPTION`].
fn album_rows(c: &Core, contact: &Fingerprint) -> Vec<crate::store::MessageRow> {
    c.messages_with(contact, NOW)
        .unwrap()
        .into_iter()
        .filter(|m| m.body == CAPTION)
        .collect()
}

/// An attachment row's `(sender_fp, delete_key)`.
type SenderKey = (Option<Vec<u8>>, Option<Vec<u8>>);

/// The `(sender_fp, delete_key)` of each attachment row of `c`.
fn senders(c: &Core) -> Vec<SenderKey> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT sender_fp, delete_key FROM attachments ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// Alice and Bob with sessions answered both ways (and Alice's with her
/// tablet), an attachment directory each.
fn album_parties() -> (TempDir, Core, Core, Core, StdRng) {
    let (dir, mut a, mut t, mut b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att-a"));
    t.set_attachments_dir(dir.path().join("att-t"));
    b.set_attachments_dir(dir.path().join("att-b"));
    answer_own_session(&mut a, &mut t, &mut rng);
    bob_answers(&mut a, &mut b, &mut rng);
    (dir, a, t, b, rng)
}

#[test]
fn received_album_shows_at_once() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let rows = send_album(dir.path(), &mut a, &[bob], 3, &mut rng);
    let packets = queued(&a, rows[0], false);
    assert_eq!(packets.len(), 1);
    let out = deliver(&mut b, &packets[0], &mut rng);
    assert!(
        matches!(&out, ReceiveOutcome::Message { from, text, .. } if *from == alice && text == CAPTION),
        "{out:?}"
    );
    let shown = album_rows(&b, &alice);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].direction, Direction::In);
    let views = b
        .attachment_views(shown[0].id, NOW, NetKind::Cellular)
        .unwrap();
    assert_eq!(views.len(), 3);
    for (i, v) in views.iter().enumerate() {
        assert_eq!(usize::from(v.index), i);
        assert_eq!(v.kind, Some(MediaKind::Photo));
        assert_eq!(v.phase, AttachmentPhase::ToDownload);
        assert_eq!((v.width, v.height), (640, 480));
        assert_eq!(v.blurhash.as_deref(), Some("LEHV6nWB2yk8"));
        assert_eq!(v.size, 5_000 + u64::try_from(i).unwrap());
        assert_eq!(v.done_bytes, 0);
        assert_eq!(v.holders, 2);
        assert!(v.path.is_none());
    }
    // Rows from Alice, no file before the download starts.
    assert_eq!(senders(&b), vec![(Some(alice.0.to_vec()), None); 3]);
    assert_eq!(
        count(
            &b,
            "SELECT count(*) FROM attachments WHERE file IS NOT NULL"
        ),
        0
    );
    assert_eq!(
        count(
            &b,
            &format!(
                "SELECT count(*) FROM attachments WHERE state = {}",
                AttachmentState::Announced as i64
            )
        ),
        3
    );
}

/// A received attachment of `size` bytes, its key from `seed`, on
/// `holders` until `expires_at`.
fn received_photo(seed: u8, holders: Vec<HolderNode>, expires_at: u64) -> MediaRef {
    let size = 2_000;
    let padded = padded_size(size);
    MediaRef {
        kind: MediaKind::Photo.as_u8(),
        source: MediaSource::Attachment(Box::new(AttachmentRef {
            key: FileKey::from_bytes(&[seed; 32]),
            chunks: chunk_count(padded),
            padded_size: padded,
            size,
            plain_hash: content_hash(size),
            mime: "image/jpeg".into(),
            duration_ms: None,
            waveform: None,
            file_name: None,
            blurhash: None,
            holders,
            expires_at,
        })),
        width: 10,
        height: 10,
    }
}

#[test]
fn received_without_holders_is_unavailable() {
    let (_dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let body = ExtContent::Attachments {
        items: vec![
            // No holder: no longer available.
            received_photo(1, Vec::new(), NOW + LIFETIME_SECS),
            // Already expired when it arrives.
            received_photo(2, vec![holder(1)], NOW),
            received_photo(3, vec![holder(1)], NOW + LIFETIME_SECS),
        ],
        caption: CAPTION.into(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let out = seal_body(
        &mut a,
        &send::Target::Contact(bob),
        &body,
        MessageId([0x91; 16]),
        &mut rng,
    );
    deliver(&mut b, &out[0].0, &mut rng);
    let row = album_rows(&b, &alice)[0].id;
    let phases: Vec<AttachmentPhase> = b
        .attachment_views(row, NOW, NetKind::Wifi)
        .unwrap()
        .iter()
        .map(|v| v.phase)
        .collect();
    assert_eq!(
        phases,
        vec![
            AttachmentPhase::Unavailable,
            AttachmentPhase::Unavailable,
            AttachmentPhase::ToDownload
        ]
    );
    // Only the available one downloads.
    let jobs = b.next_transfers(NOW, NetKind::Wifi).unwrap();
    assert_eq!(downloads(&jobs).len(), 1);
}

#[test]
fn blocked_sender_attachments_dropped() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let bob = b.fingerprint();
    let rows = send_album(dir.path(), &mut a, &[bob], 3, &mut rng);
    let packets = queued(&a, rows[0], false);
    let alice = b.resolve("alice").unwrap();
    b.block_contact(&alice, NOW, &mut rng).unwrap();
    let r = b.receive(&packets[0].encode(), "t", NOW, &mut rng).unwrap();
    assert_eq!(reason(r), "blocked contact");
    assert_eq!(acks_for(&mut b, &packets[0]), 0);
    assert!(album_rows(&b, &alice).is_empty());
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 0);
    assert_eq!(count(&b, "SELECT count(*) FROM message_attachments"), 0);
}

#[test]
fn sync_copy_on_my_other_device() {
    let (dir, mut a, mut t, b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let rows = send_album(dir.path(), &mut a, &[bob], 3, &mut rng);
    let copies = queued(&a, rows[0], true);
    assert_eq!(copies.len(), 1);
    deliver(&mut t, &copies[0], &mut rng);
    let shown = album_rows(&t, &bob);
    assert_eq!(shown.len(), 1);
    // Shown as sent, from another device: nothing for this one to deliver.
    assert_eq!(shown[0].direction, Direction::Out);
    assert_eq!(shown[0].status, MessageStatus::OnNetwork);
    assert_eq!(count(&t, "SELECT count(*) FROM deliveries"), 0);
    let views = t.attachment_views(shown[0].id, NOW, NetKind::Wifi).unwrap();
    assert_eq!(views.len(), 3);
    assert!(views.iter().all(|v| v.phase == AttachmentPhase::ToDownload));
    // Received rows from me, without the deletion key (it stays on the
    // sending device).
    assert_eq!(senders(&t), vec![(Some(alice.0.to_vec()), None); 3]);
    assert_eq!(
        downloads(&t.next_transfers(NOW, NetKind::Wifi).unwrap()).len(),
        3
    );
}

/// One upload shared by two recipients reaches my other device as two
/// copies of the same references: one row each, linked to both messages.
#[test]
fn shared_upload_copies_share_rows_on_my_other_device() {
    let (dir, mut a, mut t, b, mut rng) = album_parties();
    let (_dc, c) = befriend(&mut a, "carol", 9);
    let to = [b.fingerprint(), c.fingerprint()];
    let rows = send_album(dir.path(), &mut a, &to, 2, &mut rng);
    for row in &rows {
        for copy in queued(&a, *row, true) {
            deliver(&mut t, &copy, &mut rng);
        }
    }
    assert_eq!(album_rows(&t, &to[0]).len(), 1);
    assert_eq!(album_rows(&t, &to[1]).len(), 1);
    assert_eq!(count(&t, "SELECT count(*) FROM attachments"), 2);
    assert_eq!(count(&t, "SELECT count(*) FROM message_attachments"), 4);
}

#[test]
fn history_import_marks_unavailable() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let rows = send_album(dir.path(), &mut a, &[bob], 3, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    // Alice's album (sent) on her new device, Bob's (received) on his.
    for (from, seed, contact, sender) in [(&mut a, 5, bob, alice), (&mut b, 6, alice, alice)] {
        let offer = from.link_offer(NOW, &mut rng).unwrap();
        let (mut n, req) = Core::begin_link(
            &dir.path().join(format!("new{seed}")),
            &[seed; 32],
            &offer,
            "new",
            NOW,
            &mut rng,
        )
        .unwrap();
        let out = from.link_device(&req, true, NOW, &mut rng).unwrap();
        n.finish_link(&out.bundle, out.history.as_ref(), NOW + 1)
            .unwrap();
        n.set_attachments_dir(dir.path().join(format!("att-new{seed}")));
        let shown = album_rows(&n, &contact);
        assert_eq!(shown.len(), 1);
        let views = n.attachment_views(shown[0].id, NOW, NetKind::Wifi).unwrap();
        assert_eq!(views.len(), 3);
        for v in &views {
            assert_eq!(v.phase, AttachmentPhase::Unavailable);
            assert_eq!(v.kind, Some(MediaKind::Photo));
            assert_eq!((v.width, v.height), (640, 480));
            assert_eq!(v.blurhash.as_deref(), Some("LEHV6nWB2yk8"));
            assert_eq!(v.holders, 0);
        }
        // No key stored, no holder, nothing to download.
        let refs: Vec<MediaRef> = {
            let mut stmt = n
                .store
                .conn()
                .prepare("SELECT ref FROM attachments")
                .unwrap();
            stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))
                .unwrap()
                .map(|b| postcard::from_bytes(&b.unwrap()).unwrap())
                .collect()
        };
        assert_eq!(refs.len(), 3);
        for r in refs {
            let MediaSource::Attachment(a) = r.source else {
                panic!("attachment source expected")
            };
            assert_eq!(a.key, FileKey::zero());
            assert!(a.holders.is_empty());
        }
        assert_eq!(senders(&n), vec![(Some(sender.0.to_vec()), None); 3]);
        assert!(n.next_transfers(NOW + 1, NetKind::Wifi).unwrap().is_empty());
    }
}

#[test]
fn resend_after_receipt_adds_nothing() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let rows = send_album(dir.path(), &mut a, &[bob], 3, &mut rng);
    let packet = queued(&a, rows[0], false).remove(0);
    let env = peek_envelope(&b, &packet);
    deliver(&mut b, &packet, &mut rng);
    // The same message again, in a new packet.
    let again = seal_body(
        &mut a,
        &send::Target::Contact(bob),
        &env.body,
        MessageId(env.message_id),
        &mut rng,
    );
    assert_ne!(again[0].0.id, packet.id);
    deliver(&mut b, &again[0].0, &mut rng);
    assert_eq!(album_rows(&b, &alice).len(), 1);
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 3);
    assert_eq!(count(&b, "SELECT count(*) FROM message_attachments"), 3);
}

/// Anyone holding a reference can send it again: the same attachments from
/// another sender get rows (and local directories) of their own.
#[test]
fn same_reference_from_another_sender_gets_its_own_rows() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let bob = b.fingerprint();
    let (_dc, mut c) = befriend(&mut b, "carol", 9);
    let rows = send_album(dir.path(), &mut a, &[bob], 3, &mut rng);
    let packet = queued(&a, rows[0], false).remove(0);
    let env = peek_envelope(&b, &packet);
    deliver(&mut b, &packet, &mut rng);
    let forwarded = seal_body(
        &mut c,
        &send::Target::Contact(bob),
        &env.body,
        MessageId([0x92; 16]),
        &mut rng,
    );
    deliver(&mut b, &forwarded[0].0, &mut rng);
    assert_eq!(album_rows(&b, &c.fingerprint()).len(), 1);
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 6);
    assert_eq!(
        count(&b, "SELECT count(DISTINCT wire_id) FROM attachments"),
        3
    );
    let jobs = b.next_transfers(NOW, NetKind::Wifi).unwrap();
    let files: std::collections::HashSet<_> =
        downloads(&jobs).iter().map(|d| d.file.clone()).collect();
    assert_eq!(files.len(), 6, "one file per row");
}

/// An album item of a kind or a source this client does not know is kept:
/// its bubble says unavailable with its raw kind; it is never downloaded,
/// and a history export carries it as it came.
#[test]
fn unknown_album_item_shows_unavailable() {
    let (_dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let mut unknown_kind = received_photo(4, vec![holder(1)], NOW + LIFETIME_SECS);
    unknown_kind.kind = 9;
    let unknown_source = MediaRef {
        kind: MediaKind::Photo.as_u8(),
        source: MediaSource::Unknown {
            tag: 7,
            payload: vec![1, 2, 3],
        },
        width: 30,
        height: 20,
    };
    let body = ExtContent::Attachments {
        items: vec![
            received_photo(3, vec![holder(1)], NOW + LIFETIME_SECS),
            unknown_kind,
            unknown_source,
        ],
        caption: CAPTION.into(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let out = seal_body(
        &mut a,
        &send::Target::Contact(bob),
        &body,
        MessageId([0x93; 16]),
        &mut rng,
    );
    assert!(matches!(
        deliver(&mut b, &out[0].0, &mut rng),
        ReceiveOutcome::Message { .. }
    ));
    let row = album_rows(&b, &alice)[0].id;
    let views = b.attachment_views(row, NOW, NetKind::Wifi).unwrap();
    let shown: Vec<_> = views
        .iter()
        .map(|v| (v.index, v.kind, v.raw_kind, v.phase))
        .collect();
    assert_eq!(
        shown,
        vec![
            (0, Some(MediaKind::Photo), 5, AttachmentPhase::ToDownload),
            (1, None, 9, AttachmentPhase::Unavailable),
            (2, Some(MediaKind::Photo), 5, AttachmentPhase::Unavailable),
        ]
    );
    assert_eq!((views[2].width, views[2].height), (30, 20));
    // Never downloaded, even when asked; a cancel changes nothing.
    b.request_download(row, 1, NOW, &mut rng).unwrap();
    b.request_download(row, 2, NOW, &mut rng).unwrap();
    b.cancel_transfer(row, 2, NOW).unwrap();
    let jobs = b.next_transfers(NOW, NetKind::Wifi).unwrap();
    assert_eq!(downloads(&jobs).len(), 1);
    assert_eq!(
        b.attachment_views(row, NOW, NetKind::Wifi).unwrap()[1].phase,
        AttachmentPhase::Unavailable
    );
    // Through a history export: still three items, the unknown ones as
    // they came.
    let history = history::export(&b.store, &std::collections::HashSet::from([alice])).unwrap();
    let bytes = postcard::to_allocvec(&history).unwrap();
    let history: history::History = postcard::from_bytes(&bytes).unwrap();
    history::check_entries(&history, &std::collections::HashSet::from([alice])).unwrap();
    let (_dn, n) = party("n", 11);
    history::import(&n.store, &history, bob, NOW).unwrap();
    let row = album_rows(&n, &alice)[0].id;
    let shown: Vec<_> = n
        .attachment_views(row, NOW, NetKind::Wifi)
        .unwrap()
        .iter()
        .map(|v| (v.raw_kind, v.phase))
        .collect();
    assert_eq!(
        shown,
        vec![
            (5, AttachmentPhase::Unavailable),
            (9, AttachmentPhase::Unavailable),
            (5, AttachmentPhase::Unavailable),
        ]
    );
}

// --- Task 10: confirmations and erasure.

/// When downloads finish in these tests: their confirmations are the
/// rowless deliveries sealed then.
const LATER: u64 = NOW + 60;

/// The packets `c` queued at `at` for `device` without a message row (the
/// confirmations sealed then).
fn rowless_to(c: &Core, device: DeviceId, at: u64) -> Vec<Packet> {
    let mut stmt = c
        .store
        .conn()
        .prepare(
            "SELECT o.bytes FROM outbox o JOIN deliveries d ON d.packet_id = o.packet_id \
             WHERE d.device = ?1 AND d.sealed_at = ?2 \
             AND d.message_id NOT IN (SELECT message_id FROM messages) ORDER BY o.rowid",
        )
        .unwrap();
    stmt.query_map(rusqlite::params![device.0.as_slice(), at as i64], |r| {
        r.get::<_, Vec<u8>>(0)
    })
    .unwrap()
    .map(|b| Packet::decode(&b.unwrap()).unwrap())
    .collect()
}

/// `c` downloads every attachment it may on Wi-Fi at `LATER`, chunk by
/// chunk; returns how many it downloaded.
fn download_all(c: &mut Core, rng: &mut StdRng) -> usize {
    let jobs = c.next_transfers(LATER, NetKind::Wifi).unwrap();
    let downs = downloads(&jobs);
    for d in &downs {
        for i in 0..chunk_count(d.padded) {
            got(c, d.attachment, i, LATER, rng).unwrap();
        }
    }
    downs.len()
}

/// `from` downloads what it may, then `to` receives each confirmation
/// `from` sealed for it; returns how many it received.
fn download_and_confirm(from: &mut Core, to: &mut Core, rng: &mut StdRng) -> usize {
    download_all(from, rng);
    let packets = rowless_to(from, to.device.public().id(), LATER);
    for p in &packets {
        let out = to.receive(&p.encode(), "t", LATER, rng).unwrap();
        assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
        assert_eq!(acks_for(to, p), 1, "acked");
    }
    packets.len()
}

/// `(account, device, confirmed_at)` of each expected device of `c`.
fn expected(c: &Core) -> Vec<(Vec<u8>, Vec<u8>, Option<i64>)> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT account, device, confirmed_at FROM attachment_expected ORDER BY rowid")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// The devices of `c`'s expected set that confirmed.
fn confirmed(c: &Core) -> Vec<Vec<u8>> {
    expected(c)
        .into_iter()
        .filter(|(_, _, at)| at.is_some())
        .map(|(_, d, _)| d)
        .collect()
}

#[test]
fn confirmation_goes_to_sender() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let rows = send_album(dir.path(), &mut a, &[bob], 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    let theirs = linked_attachments(&b, album_rows(&b, &alice)[0].id);
    assert_eq!(download_all(&mut b, &mut rng), 1);
    assert_eq!(state_of(&b, theirs[0]), AttachmentState::Downloaded as i64);
    let a_id = a.device.public().id();
    let packets = rowless_to(&b, a_id, LATER);
    assert_eq!(packets.len(), 1, "one confirmation for Alice's phone");
    // Recording the chunk again seals nothing more.
    got(&mut b, theirs[0], 0, LATER, &mut rng).unwrap();
    assert_eq!(rowless_to(&b, a_id, LATER).len(), 1);
    // Besides its ack, nothing is logged for a confirmation.
    let events = |c: &Core| {
        c.transparency_log(100_000)
            .unwrap()
            .into_iter()
            .filter(|(_, e)| !matches!(e, TransparencyEvent::AckEmitted { .. }))
            .count()
    };
    let logged = events(&a);
    let out = a
        .receive(&packets[0].encode(), "t", LATER, &mut rng)
        .unwrap();
    assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
    assert_eq!(acks_for(&mut a, &packets[0]), 1);
    assert_eq!(confirmed(&a), vec![b.device.public().id().0.to_vec()]);
    assert_eq!(
        expected(&a)
            .into_iter()
            .find(|(acc, _, _)| *acc == bob.0.to_vec())
            .unwrap()
            .2,
        Some(LATER as i64)
    );
    assert_eq!(events(&a), logged, "nothing logged");
    // The same packet again: a duplicate, nothing changes.
    let again = a
        .receive(&packets[0].encode(), "t", LATER + 1, &mut rng)
        .unwrap();
    assert!(matches!(again, ReceiveOutcome::Duplicate), "{again:?}");
    assert_eq!(confirmed(&a).len(), 1);
}

/// A download whose whole plaintext is not the one the reference names
/// (`plain_hash`: chunks of another file under the same key, or a file
/// changed on disk meanwhile) is discarded: `DownloadFailed`, no file, no
/// confirmation, so the sender keeps it on the nodes.
#[test]
fn download_of_another_content_is_discarded() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let rows = send_album(dir.path(), &mut a, &[bob], 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    let theirs = linked_attachments(&b, album_rows(&b, &alice)[0].id)[0];
    let jobs = b.next_transfers(LATER, NetKind::Wifi).unwrap();
    let padded = downloads(&jobs)[0].padded;
    let file: String = b
        .store
        .conn()
        .query_row(
            "SELECT file FROM attachments WHERE id = ?1",
            [theirs],
            |r| r.get(0),
        )
        .unwrap();
    let size = stored_ref(&b, theirs).size;
    for i in 0..chunk_count(padded) {
        let start = u64::from(i) * crate::attachment::CHUNK_BYTES;
        let end = (start + crate::attachment::CHUNK_BYTES).min(size);
        if start < end {
            let mut plain = content(start, end);
            plain[0] ^= 1;
            crate::attachment::files::AttachmentFiles::write_plain(
                Path::new(&file),
                size,
                i,
                &plain,
            )
            .unwrap();
        }
        b.record_chunk_downloaded(theirs, i, LATER, &mut rng)
            .unwrap();
    }
    assert_eq!(state_of(&b, theirs), AttachmentState::DownloadFailed as i64);
    assert!(!Path::new(&file).exists(), "discarded");
    assert_eq!(
        count(
            &b,
            &format!("SELECT count(*) FROM attachments WHERE id = {theirs} AND file IS NOT NULL")
        ),
        0
    );
    assert!(rowless_to(&b, a.device.public().id(), LATER).is_empty());
}

#[test]
fn erase_waits_for_my_other_devices() {
    let (dir, mut a, mut t, mut b, mut rng) = album_parties();
    let bob = b.fingerprint();
    let rows = send_album(dir.path(), &mut a, &[bob], 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    deliver(&mut t, &queued(&a, rows[0], true)[0], &mut rng);
    assert_eq!(download_and_confirm(&mut b, &mut a, &mut rng), 1);
    assert!(erasures(&a.next_transfers(LATER, NetKind::Wifi).unwrap()).is_empty());
    // My tablet downloads the synced copy and confirms to my other devices.
    assert_eq!(download_and_confirm(&mut t, &mut a, &mut rng), 1);
    assert_eq!(confirmed(&a).len(), 2);
    let jobs = a.next_transfers(LATER, NetKind::Wifi).unwrap();
    assert_eq!(erasures(&jobs).len(), 1);
    assert_eq!(
        erasures(&jobs)[0].attachment,
        linked_attachments(&a, rows[0])[0]
    );
}

#[test]
fn shared_upload_waits_for_every_recipient() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (_dc, c) = befriend(&mut a, "carol", 9);
    let to = [b.fingerprint(), c.fingerprint()];
    let rows = send_album(dir.path(), &mut a, &to, 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    assert_eq!(download_and_confirm(&mut b, &mut a, &mut rng), 1);
    assert_eq!(expected(&a).len(), 3, "Bob, Carol and my tablet");
    assert_eq!(confirmed(&a).len(), 1);
    assert!(erasures(&a.next_transfers(LATER, NetKind::Wifi).unwrap()).is_empty());
}

#[test]
fn confirmation_from_unexpected_device_ignored() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let rows = send_album(dir.path(), &mut a, &[bob], 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    let wire: Vec<u8> = count_bytes(&b, "SELECT wire_id FROM attachments");
    let wire: [u8; 16] = wire.try_into().unwrap();
    // Bob links a new device after the send (it gets his contacts); Alice
    // learns its card.
    let offer = b.link_offer(NOW, &mut rng).unwrap();
    let (mut b2, req) = Core::begin_link(
        &dir.path().join("b2"),
        &[5; 32],
        &offer,
        "b2",
        NOW,
        &mut rng,
    )
    .unwrap();
    let out = b.link_device(&req, false, NOW, &mut rng).unwrap();
    b2.finish_link(&out.bundle, None, NOW).unwrap();
    let updated = out
        .packets
        .iter()
        .filter(|p| {
            matches!(
                a.receive(&p.encode(), "t", NOW, &mut rng),
                Ok(ReceiveOutcome::CardUpdated { .. })
            )
        })
        .count();
    assert_eq!(updated, 1);
    let body = ExtContent::AttachmentReceived { ids: vec![wire] }.to_body();
    let a_id = a.device.public().id();
    let sealed = seal_body(
        &mut b2,
        &send::Target::Contact(alice),
        &body,
        MessageId([0xA1; 16]),
        &mut rng,
    );
    let (p, _) = sealed.iter().find(|(_, d)| *d == a_id).unwrap();
    let out = a.receive(&p.encode(), "t", LATER, &mut rng).unwrap();
    assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
    assert_eq!(acks_for(&mut a, p), 1, "acked");
    // Bob's expected device, an unknown id: nothing either.
    let body = ExtContent::AttachmentReceived {
        ids: vec![[0xEE; 16]],
    }
    .to_body();
    let sealed = seal_body(
        &mut b,
        &send::Target::Contact(alice),
        &body,
        MessageId([0xA2; 16]),
        &mut rng,
    );
    let (p, _) = sealed.iter().find(|(_, d)| *d == a_id).unwrap();
    let out = a.receive(&p.encode(), "t", LATER, &mut rng).unwrap();
    assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
    assert!(confirmed(&a).is_empty(), "nothing recorded");
    assert!(erasures(&a.next_transfers(LATER, NetKind::Wifi).unwrap()).is_empty());
}

#[test]
fn record_erased_logs_once() {
    let (dir, mut a, mut t, mut b, mut rng) = album_parties();
    let (_dc, mut c) = befriend(&mut a, "carol", 9);
    c.set_attachments_dir(dir.path().join("att-c"));
    let to = [b.fingerprint(), c.fingerprint()];
    let rows = send_album(dir.path(), &mut a, &to, 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    deliver(&mut c, &queued(&a, rows[1], false)[0], &mut rng);
    deliver(&mut t, &queued(&a, rows[0], true)[0], &mut rng);
    for from in [&mut b, &mut c, &mut t] {
        assert_eq!(download_and_confirm(from, &mut a, &mut rng), 1);
    }
    assert_eq!(confirmed(&a).len(), 3);
    let jobs = a.next_transfers(LATER, NetKind::Wifi).unwrap();
    let erase = erasures(&jobs);
    assert_eq!(erase.len(), 1);
    let attachment = erase[0].attachment;
    let at = LATER + 5;
    a.record_erased(attachment, &BOTH_HOLDERS, at).unwrap();
    a.record_erased(attachment, &BOTH_HOLDERS, at + 1).unwrap();
    assert_eq!(
        count(
            &a,
            &format!("SELECT erased_at FROM attachments WHERE id = {attachment}")
        ),
        at as i64
    );
    assert!(erasures(&a.next_transfers(at + 2, NetKind::Wifi).unwrap()).is_empty());
    let mut erased: Vec<TransparencyEvent> = a
        .transparency_log(100_000)
        .unwrap()
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| matches!(e, TransparencyEvent::AttachmentErased { .. }))
        .collect();
    let mut want: Vec<TransparencyEvent> = to
        .iter()
        .map(|contact| TransparencyEvent::AttachmentErased {
            contact: *contact,
            nodes: 2,
        })
        .collect();
    let key = |e: &TransparencyEvent| format!("{e:?}");
    erased.sort_by_key(key);
    want.sort_by_key(key);
    assert_eq!(erased, want);
}

fn count_bytes(c: &Core, sql: &str) -> Vec<u8> {
    c.store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

// --- Task 11: re-upload on automatic resend.

use crate::attachment::{REUPLOAD_BYTES_PER_DAY, WIFI_ONLY_ABOVE};
use crate::core::attachment_jobs::{ReuploadCause, ReuploadPlan, plan_reupload};

/// A prepared file of `len` zero bytes, sparse: large files cost nothing
/// to write.
fn sparse(dir: &Path, name: &str, len: u64) -> PathBuf {
    let path = dir.join(name);
    std::fs::File::create(&path).unwrap().set_len(len).unwrap();
    path
}

fn video(path: PathBuf) -> AttachmentInput {
    AttachmentInput {
        kind: MediaKind::Video,
        mime: "video/mp4".into(),
        duration_ms: Some(10_000),
        ..photo(path)
    }
}

/// Records every chunk of my attachment `attachment` on holders 1 and 2,
/// kept until `at + LIFETIME_SECS`.
fn store_on_two(c: &mut Core, attachment: i64, at: u64) {
    let chunks = {
        let mut media: MediaRef = postcard::from_bytes(&count_bytes(
            c,
            &format!("SELECT ref FROM attachments WHERE id = {attachment}"),
        ))
        .unwrap();
        crate::core::attachments::attachment_of(&mut media)
            .unwrap()
            .chunks
    };
    for h in [holder(1), holder(2)] {
        for i in 0..chunks {
            c.record_chunk_stored(attachment, h, i, at + LIFETIME_SECS, at)
                .unwrap();
        }
    }
}

/// The re-upload budget spent: `(UTC day, bytes)`.
fn reupload_day(c: &Core) -> Option<(u32, u64)> {
    c.store.get_meta("attachment_reupload_day").unwrap()
}

fn plan(c: &mut Core, attachment: i64, net: NetKind, now: u64) -> ReuploadPlan {
    c.store
        .transaction(|tx| plan_reupload(tx, attachment, ReuploadCause::Resend, net, now))
        .unwrap()
}

fn message_status(c: &Core, row: i64) -> MessageStatus {
    c.store.message_by_row(row).unwrap().unwrap().status
}

/// The reference of `c`'s attachment `attachment`.
fn stored_ref(c: &Core, attachment: i64) -> AttachmentRef {
    let mut media: MediaRef = postcard::from_bytes(&count_bytes(
        c,
        &format!("SELECT ref FROM attachments WHERE id = {attachment}"),
    ))
    .unwrap();
    crate::core::attachments::attachment_of(&mut media)
        .unwrap()
        .clone()
}

/// The received attachment rows of `c`.
fn received_ids(c: &Core) -> Vec<i64> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT id FROM attachments WHERE direction = 1 ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// Alice (settled with Bob, her attachment directory set) sent Bob a
/// photo of `len` bytes, held on two holders until `NOW + LIFETIME_SECS`;
/// its packet expired in the send queue: `NotDelivered`. Returns its
/// message row, its attachment and the time just past the expiry.
fn not_delivered_photo(p: &mut Pair, len: usize) -> (i64, i64, u64) {
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let (row, attachment) = send_photo(&dir, &mut p.a, &p.b, len, &mut p.rng);
    store_on_two(&mut p.a, attachment, NOW);
    assert_eq!(p.a.seal_ready_attachments(NOW, &mut p.rng).unwrap(), 1);
    let at = NOW + DEFAULT_TTL_SECS + 1;
    p.a.expire_due(at).unwrap();
    assert_eq!(message_status(&p.a, row), MessageStatus::NotDelivered);
    (row, attachment, at)
}

#[test]
fn not_delivered_attachment_reuploads_then_resends() {
    let mut p = settled_pair();
    let (row, attachment, at) = not_delivered_photo(&mut p, 3 << 20);
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (1, 0));
    assert_eq!(auto_counter(&p.a, row).0, 0);
    assert_eq!(
        state_of(&p.a, attachment),
        AttachmentState::Reuploading as i64
    );
    assert_eq!(sealed_at(&p.a, at), 0);
    let jobs = p.a.next_transfers(at, NetKind::Wifi).unwrap();
    let ups = uploads(&jobs);
    assert_eq!(ups.len(), 1);
    assert_eq!(ups[0].attachment, attachment);
    assert_eq!(ups[0].expires_at, at + 604_800);
    assert!(ups[0].again);
    // The same holders, their chunks to be put again.
    let progress: Vec<_> = ups[0]
        .holders
        .iter()
        .map(|h| (h.node, h.done.clone()))
        .collect();
    assert_eq!(progress, vec![(holder(1), vec![]), (holder(2), vec![])]);
    // While it runs, the pass neither plans it again nor sends it.
    let report =
        p.a.send_auto_resends(at + 10, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (0, 0));
    assert_eq!(reupload_day(&p.a), Some((day_of(at), 3 << 20)));
    store_on_two(&mut p.a, attachment, at + 20);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    let report =
        p.a.send_auto_resends(at + 30, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (0, 1));
    assert_eq!(auto_counter(&p.a, row), (1, Some(i(at + 30))));
    // Same message identifier, the reference with its new expiry.
    let queued = queued_messages(&mut p.a, at + 30);
    assert_eq!(queued.len(), 1);
    let carried: Vec<u8> =
        p.a.store
            .conn()
            .query_row(
                "SELECT message_id FROM deliveries WHERE packet_id = ?1",
                [queued[0].id.0.as_slice()],
                |r| r.get(0),
            )
            .unwrap();
    let message_id = p.a.store.message_by_row(row).unwrap().unwrap().message_id;
    assert_eq!(carried, message_id.0.to_vec());
    assert!(matches!(
        p.b.receive(&queued[0].encode(), "t", at + 30, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    let theirs = received_ids(&p.b);
    assert_eq!(theirs.len(), 1);
    let received = stored_ref(&p.b, theirs[0]);
    // The expiry asked of the nodes when the re-upload was planned.
    assert_eq!(received.expires_at, at + 604_800);
    assert_eq!(received.holders, vec![holder(1), holder(2)]);
    assert_eq!(state_of(&p.b, theirs[0]), AttachmentState::Announced as i64);
}

/// A resend never brings a recipient's downloaded copy back: the repeat
/// is a duplicate, the attachment stays `Downloaded` and no second
/// confirmation is sealed.
#[test]
fn resend_keeps_downloaded_copy() {
    let mut p = settled_pair();
    p.b.set_attachments_dir(p._d.1.path().join("att"));
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let (row, attachment) = send_photo(&dir, &mut p.a, &p.b, 3 << 20, &mut p.rng);
    store_on_two(&mut p.a, attachment, NOW);
    assert_eq!(p.a.seal_ready_attachments(NOW, &mut p.rng).unwrap(), 1);
    // Bob gets it and downloads it; Alice never hears of it.
    let first = queued(&p.a, row, false);
    assert_eq!(first.len(), 1);
    deliver(&mut p.b, &first[0], &mut p.rng);
    assert_eq!(download_all(&mut p.b, &mut p.rng), 1);
    let theirs = received_ids(&p.b);
    assert_eq!(
        state_of(&p.b, theirs[0]),
        AttachmentState::Downloaded as i64
    );
    let rowless = "SELECT count(*) FROM deliveries \
         WHERE message_id NOT IN (SELECT message_id FROM messages)";
    let confirmations = count(&p.b, rowless);
    let alice_phone = p.a.device.public().id();
    assert_eq!(rowless_to(&p.b, alice_phone, LATER).len(), 1);
    let at = NOW + DEFAULT_TTL_SECS + 1;
    p.a.expire_due(at).unwrap();
    assert_eq!(message_status(&p.a, row), MessageStatus::NotDelivered);
    assert_eq!(
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap()
            .reuploads,
        1
    );
    store_on_two(&mut p.a, attachment, at);
    assert_eq!(
        p.a.send_auto_resends(at + 1, NetKind::Wifi, &mut p.rng)
            .unwrap()
            .messages,
        1
    );
    let again = queued_messages(&mut p.a, at + 1);
    assert_eq!(again.len(), 1);
    let out =
        p.b.receive(&again[0].encode(), "t", at + 1, &mut p.rng)
            .unwrap();
    assert!(!matches!(out, ReceiveOutcome::Message { .. }), "{out:?}");
    assert_eq!(received_ids(&p.b), theirs);
    assert_eq!(
        state_of(&p.b, theirs[0]),
        AttachmentState::Downloaded as i64
    );
    assert_eq!(
        count(&p.b, rowless),
        confirmations,
        "no second confirmation"
    );
    assert_eq!(rowless_to(&p.b, alice_phone, LATER).len(), 1);
}

/// An upload again keeps the holders that took every chunk and drops one
/// that took part of it: it is not dialed again.
#[test]
fn reupload_drops_partial_holders() {
    let mut p = settled_pair();
    let (_row, attachment, at) = not_delivered_photo(&mut p, 5 << 20);
    p.a.record_chunk_stored(attachment, holder(3), 0, NOW + LIFETIME_SECS, NOW)
        .unwrap();
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.reuploads, 1);
    let jobs = p.a.next_transfers(at, NetKind::Wifi).unwrap();
    let ups = uploads(&jobs);
    assert_eq!(ups.len(), 1);
    let progress: Vec<_> = ups[0]
        .holders
        .iter()
        .map(|h| (h.node, h.done.clone()))
        .collect();
    assert_eq!(progress, vec![(holder(1), vec![]), (holder(2), vec![])]);
}

#[test]
fn reupload_counts_in_the_cap() {
    use crate::transparency::AutoResendStop;
    let mut p = settled_pair();
    let (row, attachment, mut at) = not_delivered_photo(&mut p, 3 << 20);
    for cycle in 1..=3 {
        let report =
            p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
                .unwrap();
        assert_eq!((report.reuploads, report.messages), (1, 0), "cycle {cycle}");
        assert_eq!(auto_counter(&p.a, row).0, cycle - 1);
        store_on_two(&mut p.a, attachment, at);
        let report =
            p.a.send_auto_resends(at + 1, NetKind::Wifi, &mut p.rng)
                .unwrap();
        assert_eq!((report.reuploads, report.messages), (0, 1), "cycle {cycle}");
        assert_eq!(auto_counter(&p.a, row).0, cycle);
        // The new packet expires undeposited, the chunks with it.
        at += 1 + DEFAULT_TTL_SECS + 1;
        p.a.expire_due(at).unwrap();
        assert_eq!(message_status(&p.a, row), MessageStatus::NotDelivered);
    }
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(
        report,
        AutoResendReport {
            messages: 0,
            invites: 0,
            stopped: 1,
            reuploads: 0,
        }
    );
    assert_eq!(auto_stopped(&p.a, AutoResendStop::Cap), 1);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    assert_eq!(message_status(&p.a, row), MessageStatus::NotDelivered);
}

#[test]
fn reupload_guards() {
    let mut p = settled_pair();
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let bob = p.b.fingerprint();
    let rows =
        p.a.send_attachments(
            &[bob],
            vec![
                video(sparse(&dir, "big.mp4", 30 << 20)),
                photo(prepared(&dir, "small.jpg", 1 << 20)),
            ],
            "",
            None,
            None,
            NOW,
            &mut p.rng,
        )
        .unwrap();
    let [big, small] = linked_attachments(&p.a, rows[0])[..] else {
        panic!("two attachments")
    };
    // Sealed long ago.
    p.a.store
        .conn()
        .execute("UPDATE attachments SET state = 1", [])
        .unwrap();
    assert!(padded_size(30 << 20) > WIFI_ONLY_ABOVE);
    let late = NOW + LIFETIME_SECS + 1;
    assert_eq!(
        plan(&mut p.a, big, NetKind::Cellular, late),
        ReuploadPlan::Waiting
    );
    assert_eq!(
        plan(&mut p.a, big, NetKind::Constrained, late),
        ReuploadPlan::Waiting
    );
    assert_eq!(
        plan(&mut p.a, small, NetKind::Constrained, late),
        ReuploadPlan::Waiting
    );
    // Nothing charged while waiting.
    assert_eq!(reupload_day(&p.a), None);
    assert_eq!(state_of(&p.a, big), AttachmentState::Uploaded as i64);
    assert_eq!(
        plan(&mut p.a, big, NetKind::Wifi, late),
        ReuploadPlan::Planned
    );
    assert_eq!(
        plan(&mut p.a, small, NetKind::Cellular, late),
        ReuploadPlan::Planned
    );
    assert_eq!(state_of(&p.a, big), AttachmentState::Reuploading as i64);
    assert_eq!(
        plan(&mut p.a, big, NetKind::Wifi, late),
        ReuploadPlan::Running
    );
    assert_eq!(
        reupload_day(&p.a),
        Some((day_of(late), padded_size(30 << 20) + padded_size(1 << 20)))
    );
    let (reupload_at, expiry): (Option<i64>, i64) = (
        Some(count(
            &p.a,
            &format!("SELECT reupload_at FROM attachments WHERE id = {big}"),
        )),
        i64::try_from(stored_ref(&p.a, big).expires_at).unwrap(),
    );
    assert_eq!(reupload_at, Some(i(late)));
    assert_eq!(expiry, i(late + LIFETIME_SECS));
}

/// Review Focus 3, at planning: a prepared file gone or changed is no
/// file, and nothing is charged for it.
#[test]
fn missing_or_changed_file_is_no_file() {
    let mut p = settled_pair();
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let bob = p.b.fingerprint();
    let rows =
        p.a.send_attachments(
            &[bob],
            vec![
                photo(prepared(&dir, "one.jpg", 5_000)),
                photo(prepared(&dir, "two.jpg", 5_000)),
            ],
            "",
            None,
            None,
            NOW,
            &mut p.rng,
        )
        .unwrap();
    let [gone, changed] = linked_attachments(&p.a, rows[0])[..] else {
        panic!("two attachments")
    };
    let path = |id: i64| -> PathBuf {
        p.a.store
            .conn()
            .query_row("SELECT file FROM attachments WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
            .into()
    };
    std::fs::remove_file(path(gone)).unwrap();
    let file = path(changed);
    let mut perms = std::fs::metadata(&file).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    std::fs::set_permissions(&file, perms).unwrap();
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&file, bytes).unwrap();
    let late = NOW + LIFETIME_SECS + 1;
    assert_eq!(
        plan(&mut p.a, gone, NetKind::Wifi, late),
        ReuploadPlan::NoFile
    );
    assert_eq!(
        plan(&mut p.a, changed, NetKind::Wifi, late),
        ReuploadPlan::NoFile
    );
    assert_eq!(reupload_day(&p.a), None);
}

#[test]
fn reupload_daily_budget() {
    let mut p = settled_pair();
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let bob = p.b.fingerprint();
    let size = 200 << 20;
    let items = (0..3)
        .map(|i| {
            let mut input = photo(sparse(&dir, &format!("{i}.jpg"), size));
            input.kind = MediaKind::File;
            input.mime = "application/octet-stream".into();
            input.blurhash = None;
            input.file_name = Some(format!("{i}.bin"));
            input
        })
        .collect();
    let rows =
        p.a.send_attachments(&[bob], items, "", None, None, NOW, &mut p.rng)
            .unwrap();
    let ids = linked_attachments(&p.a, rows[0]);
    let day = (u64::from(day_of(NOW)) + 10) * 86_400;
    let late = day + 86_400 - 1;
    assert_eq!(
        plan(&mut p.a, ids[0], NetKind::Wifi, day),
        ReuploadPlan::Planned
    );
    assert_eq!(
        plan(&mut p.a, ids[1], NetKind::Wifi, day + 60),
        ReuploadPlan::Planned
    );
    assert_eq!(
        plan(&mut p.a, ids[2], NetKind::Wifi, late),
        ReuploadPlan::Waiting
    );
    assert_eq!(reupload_day(&p.a), Some((day_of(day), 2 * size)));
    assert!(3 * size > REUPLOAD_BYTES_PER_DAY);
    // The next UTC day has its own budget.
    let next = late + 1;
    assert_eq!(
        plan(&mut p.a, ids[2], NetKind::Wifi, next),
        ReuploadPlan::Planned
    );
    assert_eq!(reupload_day(&p.a), Some((day_of(next), size)));
}

/// One contact's asks take at most `ASK_REUPLOAD_BYTES_PER_CONTACT` a day
/// out of the day's budget: past it its asks wait, while a resend or
/// another contact's ask still goes on that day's budget.
#[test]
fn ask_reupload_budget_per_contact() {
    use crate::attachment::ASK_REUPLOAD_BYTES_PER_CONTACT;
    let mut p = settled_pair();
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let bob = p.b.fingerprint();
    let carol = Fingerprint([0x99; 32]);
    let size = 100 << 20;
    let items = (0..4)
        .map(|i| {
            let mut input = photo(sparse(&dir, &format!("{i}.jpg"), size));
            input.kind = MediaKind::File;
            input.mime = "application/octet-stream".into();
            input.blurhash = None;
            input.file_name = Some(format!("{i}.bin"));
            input
        })
        .collect();
    let rows =
        p.a.send_attachments(&[bob], items, "", None, None, NOW, &mut p.rng)
            .unwrap();
    let ids = linked_attachments(&p.a, rows[0]);
    let day = (u64::from(day_of(NOW)) + 10) * 86_400;
    let ask = |c: &mut Core, attachment, who, at| {
        c.store
            .transaction(|tx| {
                plan_reupload(tx, attachment, ReuploadCause::Ask(who), NetKind::Wifi, at)
            })
            .unwrap()
    };
    assert_eq!(ask(&mut p.a, ids[0], bob, day), ReuploadPlan::Planned);
    assert_eq!(ask(&mut p.a, ids[1], bob, day), ReuploadPlan::Planned);
    assert_eq!(2 * size, ASK_REUPLOAD_BYTES_PER_CONTACT);
    assert_eq!(ask(&mut p.a, ids[2], bob, day), ReuploadPlan::Waiting);
    assert_eq!(reupload_day(&p.a), Some((day_of(day), 2 * size)));
    // Another contact's ask, and a resend, still go.
    assert_eq!(ask(&mut p.a, ids[2], carol, day), ReuploadPlan::Planned);
    assert_eq!(
        plan(&mut p.a, ids[3], NetKind::Wifi, day),
        ReuploadPlan::Planned
    );
    assert_eq!(reupload_day(&p.a), Some((day_of(day), 4 * size)));
}

#[test]
fn manual_retry_plans_reupload() {
    let mut p = settled_pair();
    let (row, attachment, at) = not_delivered_photo(&mut p, 3 << 20);
    cap_auto_resends(&p.a);
    let packets =
        p.a.retry_message(row, at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert!(packets.is_empty(), "nothing sealed");
    assert_eq!(sealed_at(&p.a, at), 0);
    assert_eq!(auto_counter(&p.a, row), (0, None));
    assert_eq!(
        state_of(&p.a, attachment),
        AttachmentState::Reuploading as i64
    );
    assert_eq!(message_status(&p.a, row), MessageStatus::NotDelivered);
    store_on_two(&mut p.a, attachment, at + 10);
    let report =
        p.a.send_auto_resends(at + 20, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (0, 1));
    assert_eq!(auto_counter(&p.a, row).0, 1);
    assert_eq!(stored_ref(&p.a, attachment).expires_at, at + LIFETIME_SECS);
}

/// `retry_all` counts a message whose attachment uploads again first
/// apart from one sealed, and seals nothing for it.
#[test]
fn retry_all_counts_planned_uploads() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let (row, attachment, at) = not_delivered_photo(&mut p, 3 << 20);
    let report = p.a.retry_all(&bob, at, NetKind::Wifi, &mut p.rng).unwrap();
    assert_eq!(
        report,
        crate::core::RetryAllReport {
            sent: 0,
            uploading: 1
        }
    );
    assert_eq!(sealed_at(&p.a, at), 0);
    assert_eq!(
        state_of(&p.a, attachment),
        AttachmentState::Reuploading as i64
    );
    assert_eq!(auto_counter(&p.a, row), (0, None));
}

/// A message no device of the contact can be reached for (its failed
/// delivery's device left the card): nothing is planned nor charged,
/// neither by the pass nor by a manual Retry, which says `NoSession`.
#[test]
fn unreachable_contact_plans_no_reupload() {
    let mut p = settled_pair();
    let (row, attachment, at) = not_delivered_photo(&mut p, 3 << 20);
    p.a.store
        .conn()
        .execute(
            "UPDATE deliveries SET device = ?1 WHERE own = 0 AND status = ?2",
            rusqlite::params![[0x99u8; 16].as_slice(), MessageStatus::NotDelivered as i64],
        )
        .unwrap();
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (0, 0));
    assert_eq!(reupload_day(&p.a), None);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    assert_eq!(auto_counter(&p.a, row).0, 0);
    assert_eq!(
        p.a.retry_message(row, at, NetKind::Wifi, &mut p.rng),
        Err(CoreError::NoSession)
    );
    let bob = p.b.fingerprint();
    assert_eq!(
        p.a.retry_all(&bob, at, NetKind::Wifi, &mut p.rng),
        Err(CoreError::NoSession)
    );
    assert_eq!(reupload_day(&p.a), None);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
}

/// An I/O error other than a file gone or changed is temporary: the
/// re-upload waits, the reference keeps its holders.
#[test]
fn unreadable_file_waits() {
    use std::os::unix::fs::PermissionsExt;
    let mut p = settled_pair();
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let (_row, attachment) = send_photo(&dir, &mut p.a, &p.b, 5_000, &mut p.rng);
    let file: PathBuf =
        p.a.store
            .conn()
            .query_row(
                "SELECT file FROM attachments WHERE id = ?1",
                [attachment],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
            .into();
    let parent = file.parent().unwrap().to_path_buf();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o000)).unwrap();
    let late = NOW + LIFETIME_SECS + 1;
    let planned = plan(&mut p.a, attachment, NetKind::Wifi, late);
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(planned, ReuploadPlan::Waiting);
    assert_eq!(reupload_day(&p.a), None);
    assert_eq!(
        plan(&mut p.a, attachment, NetKind::Wifi, late),
        ReuploadPlan::Planned
    );
}

/// Review Focus 4: a re-upload planned on Wi-Fi does not go on over
/// cellular, goes on once back on Wi-Fi, and is charged once.
#[test]
fn network_switch_keeps_charge() {
    let mut p = settled_pair();
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let bob = p.b.fingerprint();
    let rows =
        p.a.send_attachments(
            &[bob],
            vec![video(sparse(&dir, "clip.mp4", 30 << 20))],
            "",
            None,
            None,
            NOW,
            &mut p.rng,
        )
        .unwrap();
    let attachment = linked_attachments(&p.a, rows[0])[0];
    // Sealed long ago, its chunks expired.
    p.a.store
        .conn()
        .execute("UPDATE attachments SET state = 1", [])
        .unwrap();
    let late = NOW + LIFETIME_SECS + 1;
    assert!(uploads(&p.a.next_transfers(late, NetKind::Wifi).unwrap()).is_empty());
    assert_eq!(
        plan(&mut p.a, attachment, NetKind::Wifi, late),
        ReuploadPlan::Planned
    );
    let charged = Some((day_of(late), padded_size(30 << 20)));
    assert_eq!(reupload_day(&p.a), charged);
    assert!(uploads(&p.a.next_transfers(late + 10, NetKind::Cellular).unwrap()).is_empty());
    assert!(uploads(&p.a.next_transfers(late + 10, NetKind::Constrained).unwrap()).is_empty());
    let jobs = p.a.next_transfers(late + 20, NetKind::Wifi).unwrap();
    let ups = uploads(&jobs);
    assert_eq!(ups.len(), 1);
    assert_eq!(ups[0].attachment, attachment);
    assert!(ups[0].again);
    // A pass on cellular meanwhile: still running, nothing charged again.
    assert_eq!(
        plan(&mut p.a, attachment, NetKind::Cellular, late + 30),
        ReuploadPlan::Running
    );
    assert_eq!(reupload_day(&p.a), charged);
    // Two holders done after the switch back: uploaded, the third one
    // still under the Wi-Fi rule.
    store_on_two(&mut p.a, attachment, late + 40);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    assert!(uploads(&p.a.next_transfers(late + 50, NetKind::Cellular).unwrap()).is_empty());
    assert_eq!(
        uploads(&p.a.next_transfers(late + 50, NetKind::Wifi).unwrap()).len(),
        1
    );
    assert_eq!(reupload_day(&p.a), charged);
}

/// A re-upload not finished within `UPLOAD_GIVE_UP_SECS` is dropped: back
/// to `Uploaded` with expired holders, not listed; the next plan charges
/// again.
#[test]
fn reupload_gives_up_after_a_day() {
    let mut p = settled_pair();
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    let (_row, attachment) = send_photo(&dir, &mut p.a, &p.b, 3 << 20, &mut p.rng);
    store_on_two(&mut p.a, attachment, NOW);
    let late = NOW + LIFETIME_SECS + 1;
    assert_eq!(
        plan(&mut p.a, attachment, NetKind::Wifi, late),
        ReuploadPlan::Planned
    );
    p.a.record_chunk_stored(attachment, holder(1), 0, late + LIFETIME_SECS, late + 5)
        .unwrap();
    let before = late + UPLOAD_GIVE_UP_SECS - 1;
    assert_eq!(
        uploads(&p.a.next_transfers(before, NetKind::Wifi).unwrap()).len(),
        1
    );
    let after = late + UPLOAD_GIVE_UP_SECS;
    assert!(uploads(&p.a.next_transfers(after, NetKind::Wifi).unwrap()).is_empty());
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    assert!(stored_ref(&p.a, attachment).expires_at <= after);
    let day = day_of(late);
    assert_eq!(reupload_day(&p.a), Some((day, 3 << 20)));
    assert_eq!(
        plan(&mut p.a, attachment, NetKind::Wifi, after + 1),
        ReuploadPlan::Planned
    );
    let spent = if day_of(after + 1) == day {
        2 * (3 << 20)
    } else {
        3 << 20
    };
    assert_eq!(reupload_day(&p.a), Some((day_of(after + 1), spent)));
}

/// Review Focus 3: the prepared file gone, the pass sends the message at
/// once with no holder, counted; Bob shows it unavailable.
#[test]
fn missing_file_resends_unavailable() {
    let mut p = settled_pair();
    let (row, attachment, at) = not_delivered_photo(&mut p, 3 << 20);
    let file: String =
        p.a.store
            .conn()
            .query_row(
                "SELECT file FROM attachments WHERE id = ?1",
                [attachment],
                |r| r.get(0),
            )
            .unwrap();
    std::fs::remove_file(file).unwrap();
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (0, 1));
    assert_eq!(auto_counter(&p.a, row).0, 1);
    assert_eq!(reupload_day(&p.a), None);
    assert!(stored_ref(&p.a, attachment).holders.is_empty());
    assert!(uploads(&p.a.next_transfers(at, NetKind::Wifi).unwrap()).is_empty());
    let queued = queued_messages(&mut p.a, at);
    assert_eq!(queued.len(), 1);
    assert!(matches!(
        p.b.receive(&queued[0].encode(), "t", at, &mut p.rng)
            .unwrap(),
        ReceiveOutcome::Message { .. }
    ));
    let alice = p.a.fingerprint();
    let theirs = p.b.messages_with(&alice, at).unwrap();
    let mine = theirs
        .iter()
        .find(|m| !linked_attachments(&p.b, m.id).is_empty())
        .unwrap();
    let views = p.b.attachment_views(mine.id, at, NetKind::Wifi).unwrap();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].phase, AttachmentPhase::Unavailable);
}

// --- Task 12: "Demander à nouveau".

use crate::attachment::{ASK_INTERVAL_SECS, MAX_ASKS};
use crate::core::AskOutcome;

/// Just past the expiry of what was uploaded at `NOW`.
const EXPIRED: u64 = NOW + LIFETIME_SECS + 1;

/// Seals `content` at `at` from `from` to `to`'s devices, under the
/// message identifier `[mid; 16]`.
fn ext_to(
    from: &mut Core,
    to: Fingerprint,
    content: &ExtContent,
    mid: u8,
    at: u64,
    rng: &mut StdRng,
) -> Vec<Packet> {
    let Core { store, device, .. } = from;
    store
        .transaction(|tx| {
            send::seal_for(
                tx,
                device,
                &send::Target::Contact(to),
                &content.to_body(),
                MessageId([mid; 16]),
                send::SealTime::at(at),
                rng,
            )
        })
        .unwrap()
        .into_iter()
        .map(|(p, _)| p)
        .collect()
}

/// `to` receives each packet at `at`: taken in without being shown, acked.
fn take_in(to: &mut Core, packets: &[Packet], at: u64, rng: &mut StdRng) {
    assert!(!packets.is_empty());
    for p in packets {
        let out = to.receive(&p.encode(), "t", at, rng).unwrap();
        assert!(matches!(out, ReceiveOutcome::Ignored), "{out:?}");
        assert_eq!(acks_for(to, p), 1, "acked");
    }
}

/// The wire id of `c`'s attachment `attachment`.
fn wire_of(c: &Core, attachment: i64) -> [u8; 16] {
    count_bytes(
        c,
        &format!("SELECT wire_id FROM attachments WHERE id = {attachment}"),
    )
    .try_into()
    .unwrap()
}

/// `(count, last_at)` of each ask `c` honoured, by attachment and contact.
fn honoured(c: &Core) -> Vec<(i64, Vec<u8>, i64, i64)> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT attachment, contact, count, last_at FROM attachment_asks ORDER BY rowid")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// Alice's message rows.
fn message_rows(c: &Core) -> i64 {
    count(c, "SELECT count(*) FROM messages")
}

/// Alice (settled with Bob, an attachment directory each) sent Bob a photo
/// of 3 MiB held on two holders until `NOW + LIFETIME_SECS`; Bob received
/// it and acked it, never downloaded it. Returns Alice's message row and
/// attachment, then Bob's.
fn received_not_downloaded(p: &mut Pair) -> (i64, i64, i64, i64) {
    received_not_downloaded_of(p, 3 << 20)
}

/// `received_not_downloaded` with a photo of `len` bytes.
fn received_not_downloaded_of(p: &mut Pair, len: usize) -> (i64, i64, i64, i64) {
    let dir = p._d.0.path().to_path_buf();
    p.a.set_attachments_dir(dir.join("att"));
    p.b.set_attachments_dir(p._d.1.path().join("att"));
    let (row, attachment) = send_photo(&dir, &mut p.a, &p.b, len, &mut p.rng);
    store_on_two(&mut p.a, attachment, NOW);
    assert_eq!(p.a.seal_ready_attachments(NOW, &mut p.rng).unwrap(), 1);
    let sent = queued(&p.a, row, false);
    assert_eq!(sent.len(), 1);
    assert!(matches!(
        deliver(&mut p.b, &sent[0], &mut p.rng),
        ReceiveOutcome::Message { .. }
    ));
    for bytes in p.b.pending_outbox(NOW).unwrap() {
        if Packet::decode(&bytes).unwrap().kind == Kind::Ack {
            p.a.receive(&bytes, "t", NOW, &mut p.rng).unwrap();
        }
    }
    assert_eq!(message_status(&p.a, row), MessageStatus::Received);
    let alice = p.a.fingerprint();
    let theirs =
        p.b.messages_with(&alice, NOW)
            .unwrap()
            .into_iter()
            .find(|m| !linked_attachments(&p.b, m.id).is_empty())
            .unwrap()
            .id;
    let their_attachment = linked_attachments(&p.b, theirs)[0];
    (row, attachment, theirs, their_attachment)
}

/// Bob asks Alice again at `at` for attachment 0 of `theirs`; Alice takes
/// the ask in.
fn bob_asks(p: &mut Pair, theirs: i64, at: u64) {
    assert_eq!(
        p.b.ask_again(theirs, 0, at, &mut p.rng).unwrap(),
        AskOutcome::Sent
    );
    let alice_phone = p.a.device.public().id();
    let asks = rowless_to(&p.b, alice_phone, at);
    assert_eq!(asks.len(), 1);
    take_in(&mut p.a, &asks, at, &mut p.rng);
}

#[test]
fn ask_again_limits() {
    let mut p = settled_pair();
    let alice = p.a.fingerprint();
    let (row, _) = received_stub(&mut p.b, alice, MediaKind::Photo, 1_000, 0x51);
    let asks_left = |c: &Core, at| c.attachment_views(row, at, NetKind::Wifi).unwrap()[0].asks_left;
    assert_eq!(asks_left(&p.b, NOW), MAX_ASKS);
    // Not expired: nothing to ask.
    assert!(matches!(
        p.b.ask_again(row, 0, NOW, &mut p.rng),
        Err(CoreError::Malformed(_))
    ));
    assert!(matches!(
        p.b.ask_again(row, 1, EXPIRED, &mut p.rng),
        Err(CoreError::Malformed(_))
    ));
    // Still `Announced`, its view `Expired`: it may be asked for.
    assert_eq!(
        p.b.attachment_views(row, EXPIRED, NetKind::Wifi).unwrap()[0].phase,
        AttachmentPhase::Expired
    );
    let alice_phone = p.a.device.public().id();
    let mut at = EXPIRED;
    assert_eq!(
        p.b.ask_again(row, 0, at, &mut p.rng).unwrap(),
        AskOutcome::Sent
    );
    assert_eq!(rowless_to(&p.b, alice_phone, at).len(), 1);
    assert_eq!(asks_left(&p.b, at), MAX_ASKS - 1);
    // Once a day.
    assert_eq!(
        p.b.ask_again(row, 0, at + ASK_INTERVAL_SECS - 1, &mut p.rng)
            .unwrap(),
        AskOutcome::TooSoon
    );
    assert!(rowless_to(&p.b, alice_phone, at + ASK_INTERVAL_SECS - 1).is_empty());
    for _ in 1..MAX_ASKS {
        at += ASK_INTERVAL_SECS;
        assert_eq!(
            p.b.ask_again(row, 0, at, &mut p.rng).unwrap(),
            AskOutcome::Sent
        );
    }
    assert_eq!(asks_left(&p.b, at), 0);
    at += ASK_INTERVAL_SECS;
    assert_eq!(
        p.b.ask_again(row, 0, at, &mut p.rng).unwrap(),
        AskOutcome::NoAsksLeft
    );
    assert!(rowless_to(&p.b, alice_phone, at).is_empty());
}

/// Bob asks for the photo he let expire: Alice uploads it again within
/// the guards and answers him alone with its new holders and expiry; the
/// message is not sent again.
#[test]
fn ask_answered_with_new_holders() {
    let mut p = settled_pair();
    let (row, attachment, theirs, their_attachment) = received_not_downloaded(&mut p);
    let views = |c: &Core, at| c.attachment_views(theirs, at, NetKind::Wifi).unwrap();
    assert_eq!(views(&p.b, EXPIRED)[0].phase, AttachmentPhase::Expired);
    let (a_rows, b_rows) = (message_rows(&p.a), message_rows(&p.b));
    bob_asks(&mut p, theirs, EXPIRED);
    let bob = p.b.fingerprint();
    assert_eq!(
        honoured(&p.a),
        vec![(attachment, bob.0.to_vec(), 1, i(EXPIRED))]
    );
    // Off the guards (Low Data Mode), nothing is planned.
    let report =
        p.a.send_auto_resends(EXPIRED, NetKind::Constrained, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (0, 0));
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    // On Wi-Fi it is, charged to the day's budget.
    let report =
        p.a.send_auto_resends(EXPIRED + 1, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (1, 0));
    assert_eq!(
        state_of(&p.a, attachment),
        AttachmentState::Reuploading as i64
    );
    assert_eq!(reupload_day(&p.a), Some((day_of(EXPIRED + 1), 3 << 20)));
    let ups = uploads(&p.a.next_transfers(EXPIRED + 1, NetKind::Wifi).unwrap())
        .iter()
        .map(|u| (u.attachment, u.again))
        .collect::<Vec<_>>();
    assert_eq!(ups, vec![(attachment, true)]);
    // Holder 2 fails, holder 3 takes its place.
    p.a.drop_holder(attachment, holder(2).id).unwrap();
    let renewed_at = EXPIRED + 20;
    for h in [holder(1), holder(3)] {
        p.a.record_chunk_stored(attachment, h, 0, renewed_at + LIFETIME_SECS, renewed_at)
            .unwrap();
    }
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    let stored = |c: &Core| {
        count_events(c, |e| {
            matches!(e, TransparencyEvent::AttachmentStored { again: true, .. })
        })
    };
    assert_eq!(stored(&p.a), 0);
    // The upload run seals the answer, to Bob only.
    assert_eq!(
        p.a.seal_ready_attachments(renewed_at, &mut p.rng).unwrap(),
        0
    );
    assert_eq!(stored(&p.a), 1);
    let bob_phone = p.b.device.public().id();
    let answers = rowless_to(&p.a, bob_phone, renewed_at);
    assert_eq!(answers.len(), 1);
    // Answered once.
    p.a.seal_ready_attachments(renewed_at + 1, &mut p.rng)
        .unwrap();
    p.a.send_auto_resends(renewed_at + 1, NetKind::Wifi, &mut p.rng)
        .unwrap();
    assert!(rowless_to(&p.a, bob_phone, renewed_at + 1).is_empty());
    assert_eq!(stored(&p.a), 1);
    take_in(&mut p.b, &answers, renewed_at, &mut p.rng);
    let view = &views(&p.b, renewed_at)[0];
    assert_eq!(view.phase, AttachmentPhase::ToDownload);
    let expires_at = EXPIRED + 1 + LIFETIME_SECS;
    assert_eq!((view.expires_at, view.holders), (expires_at, 2));
    let received = stored_ref(&p.b, their_attachment);
    assert_eq!(received.holders, vec![holder(1), holder(3)]);
    assert_eq!(
        state_of(&p.b, their_attachment),
        AttachmentState::Announced as i64
    );
    // Bob downloads it now.
    let jobs = p.b.next_transfers(renewed_at, NetKind::Wifi).unwrap();
    let downs = downloads(&jobs);
    assert_eq!(downs.len(), 1);
    assert_eq!(downs[0].holders, vec![holder(1), holder(3)]);
    // Not a resend: no new message, Alice's counter unchanged.
    assert_eq!((message_rows(&p.a), message_rows(&p.b)), (a_rows, b_rows));
    assert_eq!(auto_counter(&p.a, row), (0, None));
}

/// Review Focus 3: the prepared file gone when the ask comes, Alice
/// answers with no holder and starts no upload; Bob shows "plus
/// disponible".
#[test]
fn ask_without_file_gives_unavailable() {
    let mut p = settled_pair();
    let (_, attachment, theirs, their_attachment) = received_not_downloaded(&mut p);
    let file: String =
        p.a.store
            .conn()
            .query_row(
                "SELECT file FROM attachments WHERE id = ?1",
                [attachment],
                |r| r.get(0),
            )
            .unwrap();
    std::fs::remove_file(file).unwrap();
    bob_asks(&mut p, theirs, EXPIRED);
    // Alice may have refreshed her keys for Bob on taking the ask in.
    let bob_phone = p.b.device.public().id();
    let before = rowless_to(&p.a, bob_phone, EXPIRED);
    let report =
        p.a.send_auto_resends(EXPIRED, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.reuploads, 0);
    assert_eq!(reupload_day(&p.a), None);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    assert!(uploads(&p.a.next_transfers(EXPIRED, NetKind::Wifi).unwrap()).is_empty());
    let mut answers = rowless_to(&p.a, bob_phone, EXPIRED);
    answers.retain(|a| !before.iter().any(|b| b.id == a.id));
    assert_eq!(answers.len(), 1);
    take_in(&mut p.b, &answers, EXPIRED, &mut p.rng);
    let view =
        &p.b.attachment_views(theirs, EXPIRED, NetKind::Wifi)
            .unwrap()[0];
    assert_eq!(view.phase, AttachmentPhase::Unavailable);
    assert_eq!((view.auto, view.asks_left, view.holders), (false, 0, 0));
    assert!(stored_ref(&p.b, their_attachment).holders.is_empty());
    assert!(downloads(&p.b.next_transfers(EXPIRED, NetKind::Wifi).unwrap()).is_empty());
    assert!(matches!(
        p.b.ask_again(theirs, 0, EXPIRED + ASK_INTERVAL_SECS, &mut p.rng),
        Err(CoreError::Malformed(_))
    ));
}

/// The sender honours an ask only within its own limits: once a day and
/// three times per attachment and contact.
#[test]
fn sender_honours_ask_limits() {
    let mut p = settled_pair();
    let (_, attachment, _, _) = received_not_downloaded(&mut p);
    let alice = p.a.fingerprint();
    let ask = ExtContent::AttachmentAsk {
        id: wire_of(&p.a, attachment),
    };
    let mut at = EXPIRED;
    let mut mid = 0x60;
    let mut ask_at = |p: &mut Pair, at: u64| {
        mid += 1;
        let packets = ext_to(&mut p.b, alice, &ask, mid, at, &mut p.rng);
        take_in(&mut p.a, &packets, at, &mut p.rng);
        honoured(&p.a)[0].2
    };
    assert_eq!(ask_at(&mut p, at), 1);
    assert_eq!(ask_at(&mut p, at + ASK_INTERVAL_SECS - 1), 1, "too soon");
    for n in 2..=i64::from(MAX_ASKS) {
        at += ASK_INTERVAL_SECS;
        assert_eq!(ask_at(&mut p, at), n);
    }
    at += ASK_INTERVAL_SECS;
    assert_eq!(ask_at(&mut p, at), i64::from(MAX_ASKS), "none left");
}

/// Settles `p` (Alice's first message acked by Bob).
fn settle(p: &mut Pair) {
    for bytes in p.b.pending_outbox(NOW).unwrap() {
        if Packet::decode(&bytes).unwrap().kind == Kind::Ack {
            p.a.receive(&bytes, "t", NOW, &mut p.rng).unwrap();
        }
    }
}

/// Carol, a contact of Alice to whom the photo never went, cannot make
/// Alice upload it again.
#[test]
fn ask_from_non_recipient_ignored() {
    let (mut p, _dc, mut c) = with_carol();
    settle(&mut p);
    let (_, attachment, _, _) = received_not_downloaded(&mut p);
    let ask = ExtContent::AttachmentAsk {
        id: wire_of(&p.a, attachment),
    };
    let packets = ext_to(&mut c, p.a.fingerprint(), &ask, 0x61, EXPIRED, &mut p.rng);
    take_in(&mut p.a, &packets, EXPIRED, &mut p.rng);
    assert!(honoured(&p.a).is_empty());
    let rowless = "SELECT count(*) FROM deliveries \
         WHERE message_id NOT IN (SELECT message_id FROM messages)";
    let before = count(&p.a, rowless);
    let report =
        p.a.send_auto_resends(EXPIRED, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.reuploads, 0);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    assert_eq!(count(&p.a, rowless), before, "no answer");
}

/// Only the account that sent an attachment renews it; a renewal never
/// brings a downloaded copy back, and gives an expired one a new life.
#[test]
fn renewal_from_other_contact_ignored() {
    let (mut p, _dc, mut c) = with_carol();
    settle(&mut p);
    p.a.set_attachments_dir(p._d.0.path().join("att"));
    let bob = p.b.fingerprint();
    let (row, attachment) = received_stub(&mut p.a, bob, MediaKind::Photo, 1_000, 0x52);
    assert_eq!(
        p.a.ask_again(row, 0, EXPIRED, &mut p.rng).unwrap(),
        AskOutcome::Sent
    );
    let before = stored_ref(&p.a, attachment);
    let renewed = ExtContent::AttachmentRenewed {
        id: wire_of(&p.a, attachment),
        holders: vec![holder(7), holder(8)],
        expires_at: EXPIRED + LIFETIME_SECS,
    };
    let alice = p.a.fingerprint();
    let packets = ext_to(&mut c, alice, &renewed, 0x62, EXPIRED, &mut p.rng);
    take_in(&mut p.a, &packets, EXPIRED, &mut p.rng);
    assert_eq!(stored_ref(&p.a, attachment), before);
    assert_eq!(
        p.a.attachment_views(row, EXPIRED, NetKind::Wifi).unwrap()[0].phase,
        AttachmentPhase::Expired
    );
    // From Bob, who sent it: a new life.
    let packets = ext_to(&mut p.b, alice, &renewed, 0x63, EXPIRED, &mut p.rng);
    take_in(&mut p.a, &packets, EXPIRED, &mut p.rng);
    let after = stored_ref(&p.a, attachment);
    assert_eq!(after.holders, vec![holder(7), holder(8)]);
    assert_eq!(after.expires_at, EXPIRED + LIFETIME_SECS);
    assert_eq!(
        p.a.attachment_views(row, EXPIRED, NetKind::Wifi).unwrap()[0].phase,
        AttachmentPhase::ToDownload
    );
    assert_eq!(
        downloads(&p.a.next_transfers(EXPIRED, NetKind::Wifi).unwrap()).len(),
        1
    );
    // Downloaded: a later renewal changes nothing.
    got(&mut p.a, attachment, 0, EXPIRED, &mut p.rng).unwrap();
    assert_eq!(
        state_of(&p.a, attachment),
        AttachmentState::Downloaded as i64
    );
    let again = ExtContent::AttachmentRenewed {
        id: wire_of(&p.a, attachment),
        holders: vec![],
        expires_at: 0,
    };
    let packets = ext_to(&mut p.b, alice, &again, 0x64, EXPIRED + 1, &mut p.rng);
    take_in(&mut p.a, &packets, EXPIRED + 1, &mut p.rng);
    assert_eq!(
        state_of(&p.a, attachment),
        AttachmentState::Downloaded as i64
    );
    assert_eq!(stored_ref(&p.a, attachment), after);
}

/// Spec "Renvoi": a photo received (acked) but never downloaded is not
/// sent again automatically once expired.
#[test]
fn received_not_downloaded_is_not_resent_automatically() {
    let mut p = settled_pair();
    let (row, attachment, _, _) = received_not_downloaded(&mut p);
    let report =
        p.a.send_auto_resends(EXPIRED, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!((report.reuploads, report.messages), (0, 0));
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    assert_eq!(reupload_day(&p.a), None);
    assert_eq!(sealed_at(&p.a, EXPIRED), 0);
    assert!(queued_messages(&mut p.a, EXPIRED).is_empty());
    assert_eq!(auto_counter(&p.a, row), (0, None));
}

/// An owed ask whose upload again keeps waiting (above 20 MiB, never on
/// Wi-Fi) lapses after `LIFETIME_SECS`, unanswered and nothing charged;
/// Bob may ask again within his limits.
#[test]
fn owed_ask_lapses_after_a_lifetime() {
    let mut p = settled_pair();
    let len = usize::try_from(WIFI_ONLY_ABOVE).unwrap() + 1;
    let (_, attachment, theirs, _) = received_not_downloaded_of(&mut p, len);
    bob_asks(&mut p, theirs, EXPIRED);
    let owed = |c: &Core| count(c, "SELECT count(*) FROM attachment_asks WHERE owed = 1");
    let rowless = "SELECT count(*) FROM deliveries \
         WHERE message_id NOT IN (SELECT message_id FROM messages)";
    let pass = |p: &mut Pair, at, net| {
        p.a.send_auto_resends(at, net, &mut p.rng)
            .unwrap()
            .reuploads
    };
    assert_eq!(pass(&mut p, EXPIRED, NetKind::Cellular), 0);
    let last = EXPIRED + LIFETIME_SECS - 1;
    assert_eq!(pass(&mut p, last, NetKind::Cellular), 0);
    assert_eq!(owed(&p.a), 1, "still owed");
    let answers = count(&p.a, rowless);
    assert_eq!(pass(&mut p, last + 1, NetKind::Cellular), 0);
    assert_eq!(owed(&p.a), 0, "lapsed");
    assert_eq!(count(&p.a, rowless), answers, "unanswered");
    // Even on Wi-Fi now: nothing planned nor charged for it.
    assert_eq!(pass(&mut p, last + 2, NetKind::Wifi), 0);
    assert_eq!(reupload_day(&p.a), None);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
    // Bob asks again: honoured, owed anew.
    bob_asks(&mut p, theirs, last + 3);
    assert_eq!(honoured(&p.a)[0].2, 2);
    assert_eq!(owed(&p.a), 1);
}

/// A renewal with holders but already past its expiry leaves the
/// attachment `Expired`, still to ask again, never "plus disponible".
#[test]
fn late_renewal_with_holders_is_expired() {
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let (row, attachment) = received_stub(&mut p.a, bob, MediaKind::Photo, 1_000, 0x53);
    assert_eq!(
        p.a.ask_again(row, 0, EXPIRED, &mut p.rng).unwrap(),
        AskOutcome::Sent
    );
    let renewed = ExtContent::AttachmentRenewed {
        id: wire_of(&p.a, attachment),
        holders: vec![holder(7)],
        expires_at: EXPIRED - 1,
    };
    let alice = p.a.fingerprint();
    let packets = ext_to(&mut p.b, alice, &renewed, 0x65, EXPIRED, &mut p.rng);
    take_in(&mut p.a, &packets, EXPIRED, &mut p.rng);
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Expired as i64);
    assert_eq!(stored_ref(&p.a, attachment).holders, vec![holder(7)]);
    let view = &p.a.attachment_views(row, EXPIRED, NetKind::Wifi).unwrap()[0];
    assert_eq!(view.phase, AttachmentPhase::Expired);
    assert_eq!(view.asks_left, MAX_ASKS - 1);
}

/// A renewal nobody asked for is ignored, even from the sender: it can
/// neither swap the holders nor stretch the life of a fresh attachment.
/// One that answers an ask has its expiry clamped to a lifetime (plus the
/// clock skew) from its arrival.
#[test]
fn renewal_needs_an_ask_and_is_clamped() {
    use crate::attachment::EXPIRY_SKEW_SECS;
    let mut p = settled_pair();
    let bob = p.b.fingerprint();
    let alice = p.a.fingerprint();
    let (row, attachment) = received_stub(&mut p.a, bob, MediaKind::Photo, 1_000, 0x54);
    let before = stored_ref(&p.a, attachment);
    let renewed = ExtContent::AttachmentRenewed {
        id: wire_of(&p.a, attachment),
        holders: vec![holder(7)],
        expires_at: u64::MAX,
    };
    let packets = ext_to(&mut p.b, alice, &renewed, 0x66, NOW, &mut p.rng);
    take_in(&mut p.a, &packets, NOW, &mut p.rng);
    assert_eq!(stored_ref(&p.a, attachment), before, "unasked: ignored");
    // Asked once expired: the answer is taken, its expiry clamped.
    assert_eq!(
        p.a.ask_again(row, 0, EXPIRED, &mut p.rng).unwrap(),
        AskOutcome::Sent
    );
    let packets = ext_to(&mut p.b, alice, &renewed, 0x67, EXPIRED, &mut p.rng);
    take_in(&mut p.a, &packets, EXPIRED, &mut p.rng);
    let after = stored_ref(&p.a, attachment);
    assert_eq!(after.holders, vec![holder(7)]);
    assert_eq!(after.expires_at, EXPIRED + LIFETIME_SECS + EXPIRY_SKEW_SECS);
    // An answer arriving after the ask lapsed is ignored.
    let late = EXPIRED + LIFETIME_SECS + EXPIRY_SKEW_SECS;
    let stale = ExtContent::AttachmentRenewed {
        id: wire_of(&p.a, attachment),
        holders: vec![holder(9)],
        expires_at: late + 10,
    };
    let packets = ext_to(&mut p.b, alice, &stale, 0x68, late, &mut p.rng);
    take_in(&mut p.a, &packets, late, &mut p.rng);
    assert_eq!(stored_ref(&p.a, attachment), after, "lapsed ask: ignored");
}

/// An ask that reaches no device of the sender is not spent.
#[test]
fn unsealable_ask_is_not_spent() {
    let mut p = settled_pair();
    let alice = p.a.fingerprint();
    let (row, attachment) = received_stub(&mut p.b, alice, MediaKind::Photo, 1_000, 0x54);
    no_session_with(&p.b, alice);
    assert_eq!(
        p.b.ask_again(row, 0, EXPIRED, &mut p.rng),
        Err(CoreError::NoSession)
    );
    let (asks, asked_at): (i64, Option<i64>) =
        p.b.store
            .conn()
            .query_row(
                "SELECT asks, asked_at FROM attachments WHERE id = ?1",
                [attachment],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
    assert_eq!((asks, asked_at), (0, None));
    assert!(rowless_to(&p.b, p.a.device.public().id(), EXPIRED).is_empty());
    assert_eq!(
        p.b.attachment_views(row, EXPIRED, NetKind::Wifi).unwrap()[0].asks_left,
        MAX_ASKS
    );
}

/// An answer that reaches no device of the asker leaves the ask owed.
#[test]
fn unsealable_answer_stays_owed() {
    let mut p = settled_pair();
    let (_, attachment, theirs, _) = received_not_downloaded(&mut p);
    let file: String =
        p.a.store
            .conn()
            .query_row(
                "SELECT file FROM attachments WHERE id = ?1",
                [attachment],
                |r| r.get(0),
            )
            .unwrap();
    std::fs::remove_file(file).unwrap();
    bob_asks(&mut p, theirs, EXPIRED);
    let bob = p.b.fingerprint();
    no_session_with(&p.a, bob);
    let rowless = "SELECT count(*) FROM deliveries \
         WHERE message_id NOT IN (SELECT message_id FROM messages)";
    let before = count(&p.a, rowless);
    p.a.send_auto_resends(EXPIRED, NetKind::Wifi, &mut p.rng)
        .unwrap();
    assert_eq!(count(&p.a, rowless), before, "nothing sealed");
    assert_eq!(
        count(&p.a, "SELECT count(*) FROM attachment_asks WHERE owed = 1"),
        1,
        "still owed"
    );
}

/// An ask whose answer fails neither holds a ready message back nor ends
/// the automatic pass; it stays owed.
#[test]
fn failing_ask_does_not_hold_messages() {
    let mut p = settled_pair();
    let (_, attachment, _, _) = received_not_downloaded(&mut p);
    let bob = p.b.fingerprint();
    p.a.store
        .conn()
        .execute(
            "INSERT INTO attachment_asks(attachment, contact, count, last_at, owed) \
             VALUES (?1, ?2, 1, ?3, 1)",
            rusqlite::params![attachment, bob.0.as_slice(), i(NOW)],
        )
        .unwrap();
    // Its reference unreadable: answering it fails.
    p.a.store
        .conn()
        .execute(
            "UPDATE attachments SET ref = x'ff' WHERE id = ?1",
            [attachment],
        )
        .unwrap();
    let dir = p._d.0.path().to_path_buf();
    let (row, second) = send_photo(&dir, &mut p.a, &p.b, 1_000, &mut p.rng);
    store_on_two(&mut p.a, second, NOW);
    assert_eq!(p.a.seal_ready_attachments(NOW, &mut p.rng).unwrap(), 1);
    assert_eq!(queued(&p.a, row, false).len(), 1);
    p.a.send_auto_resends(NOW + 1, NetKind::Wifi, &mut p.rng)
        .unwrap();
    assert_eq!(
        count(&p.a, "SELECT count(*) FROM attachment_asks WHERE owed = 1"),
        1
    );
}

/// "Demander à nouveau" is between contacts: an ask or a renewal from one
/// of my own devices is unexpected.
#[test]
fn ask_and_renewal_from_my_devices_unexpected() {
    let (_dir, mut a, mut t, _b, mut rng) = album_parties();
    for (i, content) in [
        ExtContent::AttachmentAsk { id: [3; 16] },
        ExtContent::AttachmentRenewed {
            id: [3; 16],
            holders: vec![holder(1)],
            expires_at: NOW + LIFETIME_SECS,
        },
    ]
    .iter()
    .enumerate()
    {
        let out = seal_body(
            &mut t,
            &send::Target::OwnDevices,
            &content.to_body(),
            MessageId([0x66 + u8::try_from(i).unwrap(); 16]),
            &mut rng,
        );
        let r = a.receive(&out[0].0.encode(), "t", NOW, &mut rng).unwrap();
        assert_eq!(reason(r), "unexpected content for this mailbox");
    }
}

// --- Task 13: local lifecycle.

use crate::attachment::CHUNK_BYTES;
use crate::attachment::files::{AttachmentFiles, LocalId};

/// The `AttachmentErased` entries of `c`'s log.
fn erased_events(c: &Core) -> Vec<TransparencyEvent> {
    c.transparency_log(100_000)
        .unwrap()
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| matches!(e, TransparencyEvent::AttachmentErased { .. }))
        .collect()
}

/// The rows of `c`'s conversation with `contact`, whatever they hold.
fn conversation(c: &Core, contact: &Fingerprint) -> Vec<i64> {
    let mut stmt = c
        .store
        .conn()
        .prepare("SELECT id FROM messages WHERE contact_fp = ?1 ORDER BY id")
        .unwrap();
    stmt.query_map([contact.0.as_slice()], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

#[test]
fn deleting_message_erases_files() {
    let (dir, mut a, mut t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let (att_a, att_b) = (dir.path().join("att-a"), dir.path().join("att-b"));
    let rows = send_album(dir.path(), &mut a, &[bob], 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    deliver(&mut t, &queued(&a, rows[0], true)[0], &mut rng);
    assert_eq!(download_all(&mut b, &mut rng), 1);
    assert_eq!(download_all(&mut t, &mut rng), 1);
    assert_eq!(entries(&att_b), 1);
    // Bob deletes the photo he received: its file and its row go.
    let theirs = album_rows(&b, &alice)[0].id;
    b.delete_messages(&[theirs], LATER, &mut rng).unwrap();
    assert_eq!(entries(&att_b), 0);
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 0);
    // Alice deletes the message she sent: her file goes at once, the row
    // stays with its deletion key and expected devices.
    assert_eq!(entries(&att_a), 1);
    a.delete_messages(&[rows[0]], LATER, &mut rng).unwrap();
    assert_eq!(entries(&att_a), 0);
    assert_eq!(
        count(
            &a,
            "SELECT count(*) FROM attachments WHERE delete_key IS NOT NULL AND file IS NULL"
        ),
        1
    );
    assert_eq!(count(&a, "SELECT count(*) FROM message_attachments"), 0);
    assert_eq!(expected(&a).len(), 2);
    // The confirmations sealed by the downloads still count: an erasure.
    let a_id = a.device.public().id();
    for from in [&b, &t] {
        for p in rowless_to(from, a_id, LATER) {
            a.receive(&p.encode(), "t", LATER, &mut rng).unwrap();
        }
    }
    assert_eq!(confirmed(&a).len(), 2);
    let jobs = a.next_transfers(LATER, NetKind::Wifi).unwrap();
    assert!(uploads(&jobs).is_empty());
    let erase = erasures(&jobs);
    assert_eq!(erase.len(), 1);
    let attachment = erase[0].attachment;
    // Logged for Bob, though the message is gone here.
    a.record_erased(attachment, &BOTH_HOLDERS, LATER + 1)
        .unwrap();
    assert_eq!(
        erased_events(&a),
        vec![TransparencyEvent::AttachmentErased {
            contact: bob,
            nodes: 2
        }]
    );
    // Erased: the next sweep drops the row.
    assert!(
        a.next_transfers(LATER + 2, NetKind::Wifi)
            .unwrap()
            .is_empty()
    );
    assert_eq!(count(&a, "SELECT count(*) FROM attachments"), 0);
    assert_eq!(count(&a, "SELECT count(*) FROM attachment_expected"), 0);
    assert_eq!(count(&a, "SELECT count(*) FROM attachment_holders"), 0);
}

/// Review Focus 5: an ephemeral attachment due while it downloads.
#[test]
fn ephemeral_due_mid_download() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let alice = a.fingerprint();
    let att_b = dir.path().join("att-b");
    let src = prepared(dir.path(), "big.jpg", 9 << 20);
    let rows = a
        .send_attachments(
            &[b.fingerprint()],
            vec![photo(src)],
            CAPTION,
            None,
            Some(60),
            NOW,
            &mut rng,
        )
        .unwrap();
    let mine = linked_attachments(&a, rows[0])[0];
    for h in [holder(1), holder(2)] {
        for i in 0..3 {
            a.record_chunk_stored(mine, h, i, NOW + LIFETIME_SECS, NOW)
                .unwrap();
        }
    }
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 1);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    let row = album_rows(&b, &alice)[0].id;
    b.mark_seen(&[row], NOW, &mut rng).unwrap();
    let jobs = b.next_transfers(NOW, NetKind::Wifi).unwrap();
    let d = downloads(&jobs)[0];
    let (attachment, file, size) = (d.attachment, d.file.clone(), d.size);
    assert_eq!(chunk_count(d.padded), 3);
    // Two chunks of three written and recorded.
    let plain = vec![7u8; usize::try_from(CHUNK_BYTES).unwrap()];
    for i in 0..2 {
        AttachmentFiles::write_plain(&file, size, i, &plain).unwrap();
        got(&mut b, attachment, i, NOW + 1, &mut rng).unwrap();
    }
    assert_eq!(entries(&att_b), 1);
    // The delay passes: the message and every local file of it go.
    assert_eq!(b.expire_ephemeral(NOW + 61).unwrap(), vec![row]);
    assert_eq!(entries(&att_b), 0);
    assert!(!file.exists());
    assert!(downloads(&b.next_transfers(NOW + 62, NetKind::Wifi).unwrap()).is_empty());
    // The runner, still going, cannot write the file back.
    assert_eq!(
        AttachmentFiles::write_plain(&file, size, 2, &plain),
        Err(CoreError::File("missing file"))
    );
    assert!(!file.exists());
    assert_eq!(entries(&att_b), 0);
    // Nor record its chunk.
    got(&mut b, attachment, 2, NOW + 63, &mut rng).unwrap();
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 0);
}

/// "Avec la conversation": deleting every message of a conversation erases
/// its files; removing the contact keeps the history, and so the files.
#[test]
fn deleting_conversation_messages_erases_files() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let att_b = dir.path().join("att-b");
    for n in [2, 1] {
        let rows = send_album(dir.path(), &mut a, &[bob], n, &mut rng);
        deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    }
    assert_eq!(download_all(&mut b, &mut rng), 3);
    assert_eq!(entries(&att_b), 3);
    b.remove_contact(&alice, LATER, &mut rng).unwrap();
    let rows = conversation(&b, &alice);
    assert_eq!(rows.len(), 2, "history kept");
    b.next_transfers(LATER, NetKind::Wifi).unwrap();
    assert_eq!(entries(&att_b), 3, "files kept with it");
    b.delete_messages(&rows, LATER, &mut rng).unwrap();
    assert_eq!(entries(&att_b), 0);
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 0);
}

#[test]
fn synced_deletion_erases_files() {
    let (dir, mut a, mut t, b, mut rng) = album_parties();
    let att_t = dir.path().join("att-t");
    let rows = send_album(dir.path(), &mut a, &[b.fingerprint()], 1, &mut rng);
    deliver(&mut t, &queued(&a, rows[0], true)[0], &mut rng);
    assert_eq!(download_all(&mut t, &mut rng), 1);
    assert_eq!(entries(&att_t), 1);
    let (_, packets) = a.delete_messages(&rows, LATER, &mut rng).unwrap();
    let deletes = packets
        .iter()
        .filter(|p| {
            matches!(
                t.receive(&p.encode(), "t", LATER, &mut rng).unwrap(),
                ReceiveOutcome::Synced {
                    kind: SyncKind::Delete,
                    ..
                }
            )
        })
        .count();
    assert_eq!(deletes, 1);
    assert_eq!(entries(&att_t), 0);
    assert_eq!(count(&t, "SELECT count(*) FROM attachments"), 0);
}

/// One upload for two recipients: the file stays while a message links it,
/// on the sending device and on my other device (where the two copies link
/// the same received row).
#[test]
fn shared_attachment_kept_while_linked() {
    let (dir, mut a, mut t, b, mut rng) = album_parties();
    let (_dc, c) = befriend(&mut a, "carol", 9);
    let (att_a, att_t) = (dir.path().join("att-a"), dir.path().join("att-t"));
    let to = [b.fingerprint(), c.fingerprint()];
    let rows = send_album(dir.path(), &mut a, &to, 1, &mut rng);
    for row in &rows {
        deliver(&mut t, &queued(&a, *row, true)[0], &mut rng);
    }
    assert_eq!(download_all(&mut t, &mut rng), 1);
    assert_eq!(entries(&att_t), 1);
    // The sending device.
    a.delete_messages(&rows[..1], LATER, &mut rng).unwrap();
    assert_eq!(entries(&att_a), 1);
    a.next_transfers(LATER, NetKind::Wifi).unwrap();
    assert_eq!(entries(&att_a), 1, "Carol's message still links it");
    a.delete_messages(&rows[1..], LATER, &mut rng).unwrap();
    assert_eq!(entries(&att_a), 0);
    assert_eq!(
        count(&a, "SELECT count(*) FROM attachments"),
        1,
        "kept until erased"
    );
    // My other device.
    let copies: Vec<i64> = to.iter().flat_map(|fp| conversation(&t, fp)).collect();
    assert_eq!(copies.len(), 2);
    t.delete_messages(&copies[..1], LATER, &mut rng).unwrap();
    assert_eq!(entries(&att_t), 1);
    assert_eq!(count(&t, "SELECT count(*) FROM attachments"), 1);
    t.delete_messages(&copies[1..], LATER, &mut rng).unwrap();
    assert_eq!(entries(&att_t), 0);
    assert_eq!(count(&t, "SELECT count(*) FROM attachments"), 0);
}

/// A message still uploading when its contact is removed or blocked never
/// leaves: it stops waiting (`NotDelivered`) and its upload stops, its
/// file kept with the message.
#[test]
fn uploading_to_removed_or_blocked_contact_stops() {
    let (dir, mut a, _t, b, mut rng) = album_parties();
    let (_dc, c) = befriend(&mut a, "carol", 9);
    let att_a = dir.path().join("att-a");
    let (bob_row, _) = send_photo(dir.path(), &mut a, &b, 1_000, &mut rng);
    let (carol_row, _) = send_photo(dir.path(), &mut a, &c, 1_000, &mut rng);
    assert_eq!(
        uploads(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).len(),
        2
    );
    a.remove_contact(&b.fingerprint(), NOW, &mut rng).unwrap();
    a.block_contact(&c.fingerprint(), NOW, &mut rng).unwrap();
    a.take_delivery_changes();
    assert!(uploads(&a.next_transfers(NOW, NetKind::Wifi).unwrap()).is_empty());
    for row in [bob_row, carol_row] {
        assert_eq!(message_status(&a, row), MessageStatus::NotDelivered);
    }
    let mut changed: Vec<i64> = a
        .take_delivery_changes()
        .into_iter()
        .map(|(_, r)| r)
        .collect();
    changed.sort_unstable();
    assert_eq!(changed, vec![bob_row, carol_row]);
    assert_eq!(entries(&att_a), 2);
    // Nothing sealed for them later either.
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 0);
}

/// A directory left behind (a run interrupted between the commit and the
/// removal) goes at the next sweep; one still linked stays.
#[test]
fn sweep_removes_leftover_directories() {
    let (dir, mut a, _t, b, mut rng) = album_parties();
    let att_a = dir.path().join("att-a");
    send_photo(dir.path(), &mut a, &b, 1_000, &mut rng);
    let stray = LocalId::of(Direction::In, Some(&b.fingerprint()), &[0x5A; 16]);
    a.attachment_files().unwrap().create(&stray).unwrap();
    assert_eq!(entries(&att_a), 2);
    assert_eq!(a.sweep_attachment_files(NOW).unwrap(), 1);
    assert_eq!(entries(&att_a), 1);
    assert_eq!(a.sweep_attachment_files(NOW).unwrap(), 0);
}

/// The sweep a deletion runs once committed may fail or never run (a
/// crash): the deletion marks a sweep due, and the next opening
/// (`sweep_if_due`) removes the deleted message's plaintext. Nothing is
/// due afterwards, nor before any deletion.
#[test]
fn sweep_due_after_a_deletion_runs_at_opening() {
    let (dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let att_b = dir.path().join("att-b");
    assert_eq!(b.sweep_if_due(NOW).unwrap(), 0, "nothing due");
    let rows = send_album(dir.path(), &mut a, &[bob], 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    assert_eq!(download_all(&mut b, &mut rng), 1);
    let theirs = album_rows(&b, &alice)[0].id;
    assert_eq!(entries(&att_b), 1);
    // The sweep after the deletion fails: its directory cannot be listed.
    let not_a_dir = dir.path().join("not-a-dir");
    std::fs::write(&not_a_dir, b"x").unwrap();
    b.set_attachments_dir(not_a_dir);
    b.delete_messages(&[theirs], LATER, &mut rng).unwrap();
    b.set_attachments_dir(att_b.clone());
    assert_eq!(entries(&att_b), 1, "the plaintext is left behind");
    assert_eq!(b.sweep_if_due(LATER).unwrap(), 1);
    assert_eq!(entries(&att_b), 0);
    // Swept whole: nothing due any more.
    let stray = LocalId::of(Direction::In, Some(&alice), &[0x5B; 16]);
    b.attachment_files().unwrap().create(&stray).unwrap();
    assert_eq!(b.sweep_if_due(LATER).unwrap(), 0);
    assert_eq!(entries(&att_b), 1);
}

/// A chunk recorded late for a received row dropped meanwhile (its message
/// deleted) never lands on the row inserted after it: ids are not reused.
#[test]
fn stale_record_for_dropped_row_is_a_no_op() {
    let (_dir, a, _t, mut b, mut rng) = album_parties();
    let alice = a.fingerprint();
    let (row, old) = received_stub(&mut b, alice, MediaKind::Photo, 9 << 20, 0x31);
    b.delete_messages(&[row], NOW, &mut rng).unwrap();
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 0);
    let (_, new) = received_stub(&mut b, alice, MediaKind::Photo, 9 << 20, 0x32);
    assert_ne!(new, old, "the dropped row's id is not given again");
    got(&mut b, old, 0, NOW + 1, &mut rng).unwrap();
    assert_eq!(state_of(&b, new), AttachmentState::Announced as i64);
    assert_eq!(
        count(
            &b,
            &format!("SELECT count(*) FROM attachments WHERE id = {new} AND done IS NULL")
        ),
        1,
        "no chunk marked on the newer row"
    );
    // My own: a late record on a dropped id is refused, never applied.
    assert!(matches!(
        b.record_chunk_stored(old, holder(1), 0, NOW + LIFETIME_SECS, NOW),
        Err(CoreError::Malformed(_))
    ));
}

/// A sweep that fails (its directory unreadable) never holds the transfers
/// back.
#[test]
fn failed_sweep_keeps_transfers_going() {
    let (dir, mut a, _t, b, mut rng) = album_parties();
    let rows = send_album(dir.path(), &mut a, &[b.fingerprint()], 1, &mut rng);
    let attachment = linked_attachments(&a, rows[0])[0];
    a.store
        .conn()
        .execute(
            &format!("UPDATE attachment_expected SET confirmed_at = {NOW}"),
            [],
        )
        .unwrap();
    // Its attachment directory is now a plain file: listing it fails.
    let not_a_dir = dir.path().join("not-a-dir");
    std::fs::write(&not_a_dir, b"x").unwrap();
    a.set_attachments_dir(not_a_dir);
    assert!(a.sweep_attachment_files(LATER).is_err());
    let jobs = a.next_transfers(LATER, NetKind::Wifi).unwrap();
    let erase = erasures(&jobs);
    assert_eq!(erase.len(), 1);
    assert_eq!(erase[0].attachment, attachment);
}

// --- Final review: erasure and new cycles.

/// The node ids of `holder(1)` and `holder(2)`.
const BOTH_HOLDERS: [[u8; 32]; 2] = [[1; 32], [2; 32]];

use crate::core::attachment_jobs::{ResendReady, attachments_ready, record_ask};

/// Alice sent Bob one photo (holders 1 and 2), Bob and her tablet
/// downloaded and confirmed it, and its chunks were erased from both
/// holders at `LATER`. Returns her message row and the attachment.
fn erased_photo(
    dir: &Path,
    a: &mut Core,
    t: &mut Core,
    b: &mut Core,
    rng: &mut StdRng,
) -> (i64, i64) {
    let rows = send_album(dir, a, &[b.fingerprint()], 1, rng);
    deliver(b, &queued(a, rows[0], false)[0], rng);
    deliver(t, &queued(a, rows[0], true)[0], rng);
    assert_eq!(download_and_confirm(b, a, rng), 1);
    assert_eq!(download_and_confirm(t, a, rng), 1);
    let jobs = a.next_transfers(LATER, NetKind::Wifi).unwrap();
    let attachment = erasures(&jobs)[0].attachment;
    a.record_erased(attachment, &BOTH_HOLDERS, LATER).unwrap();
    assert!(
        count(
            a,
            &format!("SELECT erased_at FROM attachments WHERE id = {attachment}")
        ) > 0
    );
    (rows[0], attachment)
}

/// A shared upload is not erased while a message linking it waits to be
/// sealed: the recipients sealed so far confirming is not enough, the
/// later one gets live holders and is waited for.
#[test]
fn shared_upload_not_erased_before_every_message_sealed() {
    let (dir, mut a, mut t, mut b, mut rng) = album_parties();
    let (_dc, mut c) = befriend(&mut a, "carol", 9);
    c.set_attachments_dir(dir.path().join("att-c"));
    let carol = c.fingerprint();
    let to = [b.fingerprint(), carol];
    let items = vec![photo(prepared(dir.path(), "shared.jpg", 5_000))];
    let rows = a
        .send_attachments(&to, items, CAPTION, None, None, NOW, &mut rng)
        .unwrap();
    let attachment = linked_attachments(&a, rows[0])[0];
    for h in [holder(1), holder(2)] {
        a.record_chunk_stored(attachment, h, 0, NOW + LIFETIME_SECS, NOW)
            .unwrap();
    }
    // Carol's message cannot leave yet: Bob's goes alone.
    a.block_contact(&carol, NOW, &mut rng).unwrap();
    assert_eq!(a.seal_ready_attachments(NOW, &mut rng).unwrap(), 1);
    a.unblock_contact(&carol, NOW, &mut rng).unwrap();
    assert_eq!(message_status(&a, rows[1]), MessageStatus::Uploading);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    deliver(&mut t, &queued(&a, rows[0], true)[0], &mut rng);
    assert_eq!(download_and_confirm(&mut b, &mut a, &mut rng), 1);
    assert_eq!(download_and_confirm(&mut t, &mut a, &mut rng), 1);
    assert_eq!(confirmed(&a).len(), expected(&a).len());
    // Every device expected so far confirmed; Carol's message is not
    // sealed yet: nothing is erased.
    assert!(erasures(&a.next_transfers(LATER, NetKind::Wifi).unwrap()).is_empty());
    assert_eq!(a.seal_ready_attachments(LATER, &mut rng).unwrap(), 1);
    assert_eq!(
        stored_ref(&a, attachment).holders,
        vec![holder(1), holder(2)]
    );
    assert!(erasures(&a.next_transfers(LATER, NetKind::Wifi).unwrap()).is_empty());
    deliver(&mut c, &queued(&a, rows[1], false)[0], &mut rng);
    assert_eq!(download_and_confirm(&mut c, &mut a, &mut rng), 1);
    let jobs = a.next_transfers(LATER, NetKind::Wifi).unwrap();
    assert_eq!(erasures(&jobs).len(), 1);
}

/// Erased from the nodes, an attachment is not fresh any more: a resend
/// uploads it again first rather than naming holders that dropped it.
#[test]
fn erased_attachment_is_not_fresh() {
    let (dir, mut a, mut t, mut b, mut rng) = album_parties();
    let (row, attachment) = erased_photo(dir.path(), &mut a, &mut t, &mut b, &mut rng);
    let ready = a
        .store
        .transaction(|tx| attachments_ready(tx, row, NetKind::Wifi, LATER + 1))
        .unwrap();
    assert_eq!(ready, ResendReady::Waiting { planned: 1 });
    assert_eq!(
        state_of(&a, attachment),
        AttachmentState::Reuploading as i64
    );
}

/// An ask for an attachment erased from the nodes whose prepared file is
/// still here starts a new cycle: an upload again, to new holders, rather
/// than "plus disponible". The devices that confirmed keep their
/// confirmations (they never fetch it again): it is erased again once the
/// device still to fetch it confirms, not at the expiry.
#[test]
fn erased_attachment_uploads_again_for_an_ask() {
    let (dir, mut a, mut t, mut b, mut rng) = album_parties();
    let bob = b.fingerprint();
    let (_row, attachment) = erased_photo(dir.path(), &mut a, &mut t, &mut b, &mut rng);
    let wire = wire_of(&a, attachment);
    let at = LATER + 1;
    // Every expected device confirmed: Bob has nothing to ask for.
    a.store
        .transaction(|tx| record_ask(tx, bob, &wire, at))
        .unwrap();
    assert!(honoured(&a).is_empty());
    assert_eq!(a.answer_asks(Some(NetKind::Wifi), at, &mut rng), 0);
    // A device of Bob's still to fetch it.
    let late_device = [0x77_u8; 32];
    a.store
        .conn()
        .execute(
            "INSERT INTO attachment_expected (attachment, account, device) \
             VALUES (?1, ?2, ?3)",
            rusqlite::params![attachment, bob.0.as_slice(), late_device.as_slice()],
        )
        .unwrap();
    let kept = confirmed(&a);
    assert_eq!(kept.len(), 2);
    a.store
        .transaction(|tx| record_ask(tx, bob, &wire, at))
        .unwrap();
    assert_eq!(a.answer_asks(Some(NetKind::Wifi), at, &mut rng), 1);
    assert_eq!(
        state_of(&a, attachment),
        AttachmentState::Reuploading as i64
    );
    let jobs = a.next_transfers(at, NetKind::Wifi).unwrap();
    let ups = uploads(&jobs);
    assert_eq!(ups.len(), 1);
    assert!(ups[0].holders.is_empty(), "the erased holders are gone");
    assert!(erasures(&jobs).is_empty());
    for h in [holder(4), holder(5)] {
        a.record_chunk_stored(attachment, h, 0, at + LIFETIME_SECS, at)
            .unwrap();
    }
    assert_eq!(state_of(&a, attachment), AttachmentState::Uploaded as i64);
    assert_eq!(confirmed(&a), kept, "confirmations kept");
    assert!(erasures(&a.next_transfers(at, NetKind::Wifi).unwrap()).is_empty());
    a.store
        .conn()
        .execute(
            "UPDATE attachment_expected SET confirmed_at = ?1 WHERE device = ?2",
            rusqlite::params![i(at), late_device.as_slice()],
        )
        .unwrap();
    assert_eq!(
        erasures(&a.next_transfers(at, NetKind::Wifi).unwrap()).len(),
        1
    );
}

/// An ask for an attachment still held fresh on the nodes is ignored: the
/// asker can fetch it as it is; it never costs an upload again.
#[test]
fn ask_while_held_fresh_ignored() {
    let mut p = settled_pair();
    let (_, attachment, _, _) = received_not_downloaded(&mut p);
    let wire = wire_of(&p.a, attachment);
    let bob = p.b.fingerprint();
    p.a.store
        .transaction(|tx| record_ask(tx, bob, &wire, NOW + 60))
        .unwrap();
    assert!(honoured(&p.a).is_empty());
    assert_eq!(
        p.a.answer_asks(Some(NetKind::Wifi), NOW + 60, &mut p.rng),
        0
    );
    assert_eq!(state_of(&p.a, attachment), AttachmentState::Uploaded as i64);
}

/// An erasure taken by one holder only is not the end: the other stays
/// listed (and nothing is logged) until it takes it too; then the
/// attachment is erased, logged once with every holder that took it.
#[test]
fn partial_erasure_is_retried() {
    let (dir, mut a, mut t, mut b, mut rng) = album_parties();
    let bob = b.fingerprint();
    let rows = send_album(dir.path(), &mut a, &[bob], 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    deliver(&mut t, &queued(&a, rows[0], true)[0], &mut rng);
    assert_eq!(download_and_confirm(&mut b, &mut a, &mut rng), 1);
    assert_eq!(download_and_confirm(&mut t, &mut a, &mut rng), 1);
    let attachment = linked_attachments(&a, rows[0])[0];
    let erased_at = |a: &Core| -> Option<i64> {
        a.store
            .conn()
            .query_row(
                "SELECT erased_at FROM attachments WHERE id = ?1",
                [attachment],
                |r| r.get(0),
            )
            .unwrap()
    };
    a.record_erased(attachment, &[holder(1).id], LATER).unwrap();
    assert_eq!(erased_at(&a), None);
    assert!(erased_events(&a).is_empty());
    let jobs = a.next_transfers(LATER + 1, NetKind::Wifi).unwrap();
    let erase = erasures(&jobs);
    assert_eq!(erase.len(), 1);
    assert_eq!(erase[0].holders, vec![holder(2)]);
    // Taken again by the first: nothing more.
    a.record_erased(attachment, &[holder(1).id], LATER + 1)
        .unwrap();
    assert_eq!(erased_at(&a), None);
    a.record_erased(attachment, &[holder(2).id], LATER + 2)
        .unwrap();
    assert_eq!(erased_at(&a), Some(i(LATER + 2)));
    assert_eq!(
        erased_events(&a),
        vec![TransparencyEvent::AttachmentErased {
            contact: bob,
            nodes: 2
        }]
    );
    assert!(erasures(&a.next_transfers(LATER + 3, NetKind::Wifi).unwrap()).is_empty());
}

/// A holder that never takes the erasure is listed until its chunks
/// expire there, not after.
#[test]
fn partial_erasure_stops_at_expiry() {
    let (dir, mut a, mut t, mut b, mut rng) = album_parties();
    let rows = send_album(dir.path(), &mut a, &[b.fingerprint()], 1, &mut rng);
    deliver(&mut b, &queued(&a, rows[0], false)[0], &mut rng);
    deliver(&mut t, &queued(&a, rows[0], true)[0], &mut rng);
    assert_eq!(download_and_confirm(&mut b, &mut a, &mut rng), 1);
    assert_eq!(download_and_confirm(&mut t, &mut a, &mut rng), 1);
    let attachment = linked_attachments(&a, rows[0])[0];
    a.record_erased(attachment, &[holder(1).id], LATER).unwrap();
    let last = NOW + LIFETIME_SECS - 1;
    assert_eq!(
        erasures(&a.next_transfers(last, NetKind::Wifi).unwrap()).len(),
        1
    );
    assert!(erasures(&a.next_transfers(last + 1, NetKind::Wifi).unwrap()).is_empty());
}

/// `AttachmentStored { again: true }` entries of `c`'s log.
fn stored_again(c: &Core) -> usize {
    c.transparency_log(100_000)
        .unwrap()
        .into_iter()
        .filter(|(_, e)| matches!(e, TransparencyEvent::AttachmentStored { again: true, .. }))
        .count()
}

/// An upload again before an automatic resend is logged when the message
/// leaves with it, once: a later resend of the same upload logs nothing.
#[test]
fn reupload_logged_at_its_resend() {
    let mut p = settled_pair();
    let (row, attachment, at) = not_delivered_photo(&mut p, 3 << 20);
    let report =
        p.a.send_auto_resends(at, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.reuploads, 1);
    store_on_two(&mut p.a, attachment, at + 20);
    assert_eq!(stored_again(&p.a), 0);
    let report =
        p.a.send_auto_resends(at + 30, NetKind::Wifi, &mut p.rng)
            .unwrap();
    assert_eq!(report.messages, 1);
    assert_eq!(stored_again(&p.a), 1);
    // Lost again; a manual Retry while the holders keep it: sealed again
    // as it is, nothing more logged.
    let message_id = p.a.store.message_by_row(row).unwrap().unwrap().message_id;
    p.a.store
        .conn()
        .execute(
            "UPDATE deliveries SET status = ?2 WHERE message_id = ?1 AND own = 0",
            rusqlite::params![message_id.0.as_slice(), MessageStatus::NotDelivered as i64],
        )
        .unwrap();
    p.a.store
        .conn()
        .execute(
            "UPDATE messages SET status = ?2 WHERE id = ?1",
            rusqlite::params![row, MessageStatus::NotDelivered as i64],
        )
        .unwrap();
    let later = at + 7_200;
    assert_eq!(
        p.a.retry_message(row, later, NetKind::Wifi, &mut p.rng)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(stored_again(&p.a), 1);
}

// --- Partie E, Task 1: played marker and the next unplayed voice.

/// A received message stored as receiving would: in the conversation with
/// `contact`, at `at`, expiring at `expire_at` (ephemeral) or not; with one
/// attachment of `kind` sent by `sender`, in `state`, when `kind` is
/// given, a text otherwise. Returns its message row.
#[allow(clippy::too_many_arguments)]
fn received_at(
    c: &mut Core,
    contact: Fingerprint,
    sender: Fingerprint,
    kind: Option<MediaKind>,
    state: AttachmentState,
    at: u64,
    expire_at: Option<u64>,
    seed: u8,
) -> i64 {
    let key = FileKey::from_bytes(&[seed; 32]);
    let size = 10_240;
    let padded = padded_size(size);
    let media = kind.map(|kind| MediaRef {
        kind: kind.as_u8(),
        source: MediaSource::Attachment(Box::new(AttachmentRef {
            key: key.clone(),
            chunks: chunk_count(padded),
            padded_size: padded,
            size,
            plain_hash: content_hash(size),
            mime: "audio/mp4".into(),
            duration_ms: Some(42_000),
            waveform: Some([0x5a; 32]),
            file_name: None,
            blurhash: None,
            holders: vec![holder(1), holder(2)],
            expires_at: NOW + LIFETIME_SECS,
        })),
        width: 0,
        height: 0,
    });
    c.store
        .transaction(|tx| {
            tx.insert_message_row(&MessageInsert {
                contact_fp: contact,
                direction: Direction::In,
                body: if media.is_some() {
                    String::new()
                } else {
                    "hi".into()
                },
                status: MessageStatus::Received,
                at,
                message_id: MessageId([seed; 16]),
                wire_id: Some([seed; 16]),
                reply_to: None,
                reply_ref: None,
                placeholder: false,
                ttl_secs: expire_at.map(|_| 60),
                seen_at: None,
                expire_at,
                media: None,
            })?;
            let row: i64 = tx
                .conn()
                .query_row(
                    "SELECT id FROM messages WHERE message_id = ?1",
                    [[seed; 16].as_slice()],
                    |r| r.get(0),
                )
                .unwrap();
            if let Some(media) = &media {
                tx.conn()
                    .execute(
                        "INSERT INTO attachments(wire_id, direction, sender_fp, ref, state, \
                         created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        rusqlite::params![
                            crate::attachment::crypto::wire_id(&key).as_slice(),
                            Direction::In as i64,
                            sender.0.as_slice(),
                            postcard::to_allocvec(media).unwrap(),
                            state as i64,
                            NOW as i64,
                        ],
                    )
                    .unwrap();
                let attachment = tx.conn().last_insert_rowid();
                tx.conn()
                    .execute(
                        "INSERT INTO message_attachments(message_row, idx, attachment) \
                         VALUES (?1, 0, ?2)",
                        [row, attachment],
                    )
                    .unwrap();
            }
            Ok(row)
        })
        .unwrap()
}

/// A voice `from` a contact, in its conversation, in `state`, at `at`.
fn voice_from(c: &mut Core, from: Fingerprint, state: AttachmentState, at: u64, seed: u8) -> i64 {
    received_at(c, from, from, Some(MediaKind::Voice), state, at, None, seed)
}

fn unplayed(c: &Core, row: i64) -> bool {
    c.attachment_views(row, NOW, NetKind::Wifi).unwrap()[0].unplayed
}

/// A received voice is unplayed until its first play, here; only a
/// contact's voice, never mine nor a copy of mine, nor a photo, nor one
/// unavailable; only a Ready one is marked.
#[test]
fn voice_unplayed_until_marked() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let (me, bob) = (a.fingerprint(), b.fingerprint());
    let voice = Some(MediaKind::Voice);
    let ready = voice_from(&mut a, bob, AttachmentState::Downloaded, NOW, 0x61);
    let view = &a.attachment_views(ready, NOW, NetKind::Wifi).unwrap()[0];
    assert_eq!(view.phase, AttachmentPhase::Ready);
    assert!(view.unplayed);
    assert_eq!(a.mark_voice_played(ready, 0, 100), Ok(true));
    assert!(!unplayed(&a, ready));
    assert_eq!(a.mark_voice_played(ready, 0, 200), Ok(false));
    assert_eq!(
        count(
            &a,
            "SELECT played_at FROM attachments WHERE played_at IS NOT NULL"
        ),
        100,
        "the first play is kept"
    );

    // Not Ready: unplayed, and stays so.
    let announced = voice_from(&mut a, bob, AttachmentState::Announced, NOW, 0x62);
    assert!(unplayed(&a, announced));
    assert_eq!(a.mark_voice_played(announced, 0, 100), Ok(false));
    assert!(unplayed(&a, announced));

    // A copy of mine, received from another device of mine.
    let copy = received_at(
        &mut a,
        bob,
        me,
        voice,
        AttachmentState::Downloaded,
        NOW,
        None,
        0x63,
    );
    assert!(!unplayed(&a, copy));
    assert_eq!(a.mark_voice_played(copy, 0, 100), Ok(false));

    // My own voice.
    let src = prepared(dir.path(), "mine.m4a", 10_240);
    let input = AttachmentInput {
        kind: MediaKind::Voice,
        mime: "audio/mp4".into(),
        width: 0,
        height: 0,
        duration_ms: Some(42_000),
        waveform: Some([0x5a; 32]),
        blurhash: None,
        ..photo(src)
    };
    let mine = a
        .send_attachments(&[bob], vec![input], "", None, None, NOW, &mut rng)
        .unwrap()[0];
    assert!(!unplayed(&a, mine));
    assert_eq!(a.mark_voice_played(mine, 0, 100), Ok(false));

    // A photo; a voice no longer available.
    let photo_row = received_at(
        &mut a,
        bob,
        bob,
        Some(MediaKind::Photo),
        AttachmentState::Downloaded,
        NOW,
        None,
        0x64,
    );
    assert!(!unplayed(&a, photo_row));
    assert_eq!(a.mark_voice_played(photo_row, 0, 100), Ok(false));
    let gone = voice_from(&mut a, bob, AttachmentState::Unavailable, NOW, 0x65);
    assert!(!unplayed(&a, gone));

    assert!(matches!(
        a.mark_voice_played(ready, 3, 100),
        Err(CoreError::Malformed(_))
    ));
    assert_eq!(
        a.mark_voice_played(9999, 0, 100),
        Err(CoreError::MessageNotFound)
    );
}

/// The next unplayed voice follows the conversation's order (`at`, then
/// row), skips what is played or not Ready, a text, another contact's and
/// an ephemeral due (F1).
#[test]
fn next_unplayed_voice_skips_played_and_not_ready() {
    let (_dir, a, _t, mut b, _v1, _rng) = alice_tablet_bob();
    let (_dc, carol) = befriend(&mut b, "Carol", 0x77);
    let (alice, carol) = (a.fingerprint(), carol.fingerprint());
    let voice = Some(MediaKind::Voice);
    let ready = AttachmentState::Downloaded;
    let ra = voice_from(&mut b, alice, ready, NOW + 1, 0x71);
    let _rb = received_at(&mut b, alice, alice, None, ready, NOW + 2, None, 0x72);
    let _rc = voice_from(&mut b, alice, AttachmentState::Downloading, NOW + 3, 0x73);
    let rd = voice_from(&mut b, alice, ready, NOW + 4, 0x74);
    let re = voice_from(&mut b, alice, ready, NOW + 5, 0x75);
    let next = |b: &Core, after: i64, now: u64| {
        b.next_unplayed_voice(&alice, after, now, NetKind::Wifi)
            .unwrap()
    };
    assert_eq!(next(&b, ra, NOW + 5), Some(rd));
    assert_eq!(next(&b, 0, NOW + 5), Some(ra));
    assert_eq!(next(&b, re, NOW + 5), None);

    // Another contact's voice, later: never in Alice's chain.
    let carols = voice_from(&mut b, carol, ready, NOW + 6, 0x76);
    assert_eq!(next(&b, re, NOW + 6), None);
    assert_eq!(
        b.next_unplayed_voice(&carol, 0, NOW + 6, NetKind::Wifi)
            .unwrap(),
        Some(carols)
    );

    // Stored after e, dated between a and d: played between them.
    let rf = voice_from(&mut b, alice, ready, NOW + 2, 0x78);
    assert!(rf > re);
    assert_eq!(next(&b, ra, NOW + 6), Some(rf));
    assert_eq!(next(&b, rf, NOW + 6), Some(rd));

    // Played: skipped.
    assert_eq!(b.mark_voice_played(rf, 0, NOW + 6), Ok(true));
    assert_eq!(b.mark_voice_played(rd, 0, NOW + 6), Ok(true));
    assert_eq!(next(&b, ra, NOW + 6), Some(re));
    assert_eq!(next(&b, re, NOW + 6), None);

    // An ephemeral voice: in the chain until it is due.
    let rg = received_at(
        &mut b,
        alice,
        alice,
        voice,
        ready,
        NOW + 7,
        Some(NOW + 10),
        0x79,
    );
    assert_eq!(next(&b, re, NOW + 9), Some(rg));
    assert_eq!(next(&b, re, NOW + 10), None);
}

/// The chain's order on a tie: two voices at the same `at` follow their
/// rows; an `after` no longer stored starts from the beginning (T1).
#[test]
fn next_unplayed_voice_ties_and_missing_after() {
    let (_dir, a, _t, mut b, _v1, _rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let ready = AttachmentState::Downloaded;
    let first = voice_from(&mut b, alice, ready, NOW + 3, 0x91);
    let second = voice_from(&mut b, alice, ready, NOW + 3, 0x92);
    assert!(second > first);
    let next = |b: &Core, after: i64| {
        b.next_unplayed_voice(&alice, after, NOW + 5, NetKind::Wifi)
            .unwrap()
    };
    assert_eq!(next(&b, first), Some(second));
    assert_eq!(next(&b, second), None);
    // A row that is not (or no longer) stored: from the start.
    assert_eq!(next(&b, 999_999), Some(first));
}

/// A copy of my own voice, received from another device of mine, is never
/// in the chain, even unplayed and Ready in the SQL's sense (T1).
#[test]
fn next_unplayed_voice_skips_copies_of_mine() {
    let (_dir, a, _t, mut b, _v1, _rng) = alice_tablet_bob();
    let (alice, me) = (a.fingerprint(), b.fingerprint());
    let ready = AttachmentState::Downloaded;
    let _copy = received_at(
        &mut b,
        alice,
        me,
        Some(MediaKind::Voice),
        ready,
        NOW + 1,
        None,
        0x93,
    );
    let theirs = voice_from(&mut b, alice, ready, NOW + 2, 0x94);
    assert_eq!(
        b.next_unplayed_voice(&alice, 0, NOW + 5, NetKind::Wifi)
            .unwrap(),
        Some(theirs)
    );
}

/// No played marker outlives its message (F2): deleted, or an ephemeral
/// expired, its attachment row goes with it.
#[test]
fn played_marker_erased_with_message() {
    let (_dir, a, _t, mut b, _v1, mut rng) = alice_tablet_bob();
    let alice = a.fingerprint();
    let voice = Some(MediaKind::Voice);
    let ready = AttachmentState::Downloaded;
    let row = voice_from(&mut b, alice, ready, NOW, 0x81);
    assert_eq!(b.mark_voice_played(row, 0, NOW), Ok(true));
    assert_eq!(
        count(
            &b,
            "SELECT count(*) FROM attachments WHERE played_at IS NOT NULL"
        ),
        1
    );
    b.delete_messages(&[row], LATER, &mut rng).unwrap();
    b.sweep_attachment_files(LATER).unwrap();
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 0);

    let row = received_at(
        &mut b,
        alice,
        alice,
        voice,
        ready,
        NOW,
        Some(NOW + 60),
        0x82,
    );
    assert_eq!(b.mark_voice_played(row, 0, NOW), Ok(true));
    assert_eq!(b.expire_ephemeral(NOW + 61).unwrap(), vec![row]);
    b.sweep_attachment_files(NOW + 61).unwrap();
    assert_eq!(count(&b, "SELECT count(*) FROM attachments"), 0);
}

// --- Partie F, Task 1: file names.

/// `photo`, as a `File` named `name`.
fn file_input(path: PathBuf, name: &str) -> AttachmentInput {
    AttachmentInput {
        kind: MediaKind::File,
        mime: "application/pdf".into(),
        width: 0,
        height: 0,
        file_name: Some(name.into()),
        blurhash: None,
        stripped: 0,
        ..photo(path)
    }
}

/// A file's name is cleaned before it is sent: bidi characters go, a long
/// name is cut (no longer refused), a name of nothing but bidi characters
/// is none.
#[test]
fn file_name_cleaned_at_send() {
    let (dir, mut a, _t, b, _v1, mut rng) = alice_tablet_bob();
    a.set_attachments_dir(dir.path().join("att"));
    let bob = b.fingerprint();
    let long = "a".repeat(300) + ".pdf";
    for (n, (raw, want)) in [
        ("a\u{202E}b.txt", Some("ab.txt".to_owned())),
        (long.as_str(), Some("a".repeat(251) + ".pdf")),
        ("\u{202E}", None),
    ]
    .into_iter()
    .enumerate()
    {
        let src = prepared(dir.path(), &format!("f{n}"), 1_000 + n);
        let rows = a
            .send_attachments(
                &[bob],
                vec![file_input(src, raw)],
                "",
                None,
                None,
                NOW,
                &mut rng,
            )
            .unwrap();
        let attachment = linked_attachments(&a, rows[0])[0];
        assert_eq!(stored_ref(&a, attachment).file_name, want, "{raw:?}");
        assert_eq!(
            a.attachment_views(rows[0], NOW, NetKind::Wifi).unwrap()[0].file_name,
            want,
            "{raw:?}"
        );
    }
    // A name on a photo is still refused.
    let mut named = photo(prepared(dir.path(), "named.jpg", 1_000));
    named.file_name = Some("p.jpg".into());
    assert!(matches!(
        a.send_attachments(&[bob], vec![named], "", None, None, NOW, &mut rng),
        Err(CoreError::Malformed(_))
    ));
}

/// A received file named `name`, its key from `seed`, on one holder.
fn received_file(seed: u8, name: &str) -> MediaRef {
    let mut media = received_photo(seed, vec![holder(1)], NOW + LIFETIME_SECS);
    media.kind = MediaKind::File.as_u8();
    let MediaSource::Attachment(a) = &mut media.source else {
        unreachable!()
    };
    a.mime = "application/pdf".into();
    a.file_name = Some(name.into());
    media
}

/// An expiry far off (a modified client) is clamped on receipt to a
/// lifetime plus the clock skew: the attachment never shows as fetchable
/// for longer than any node keeps it.
#[test]
fn received_expiry_is_clamped() {
    use crate::attachment::EXPIRY_SKEW_SECS;
    let (_dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    let body = ExtContent::Attachments {
        items: vec![
            received_photo(5, vec![holder(1)], u64::MAX),
            received_photo(6, vec![holder(1)], NOW + 60),
        ],
        caption: CAPTION.into(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let out = seal_body(
        &mut a,
        &send::Target::Contact(bob),
        &body,
        MessageId([0x97; 16]),
        &mut rng,
    );
    assert!(matches!(
        deliver(&mut b, &out[0].0, &mut rng),
        ReceiveOutcome::Message { .. }
    ));
    let row = album_rows(&b, &alice)[0].id;
    let expiries: Vec<u64> = linked_attachments(&b, row)
        .into_iter()
        .map(|id| stored_ref(&b, id).expires_at)
        .collect();
    assert_eq!(
        expiries,
        vec![NOW + LIFETIME_SECS + EXPIRY_SKEW_SECS, NOW + 60]
    );
}

/// Review Focus 1: a modified client sends names the core never would. A
/// name that `clean_file_name` would change (a bidi override, a path
/// separator, `.` or `..`, bidi characters only) refuses the reference, and
/// so the message; a clean name reaches the view as sent. A control
/// character refuses it too, and the envelope will not even carry it.
#[test]
fn hostile_file_name_refused() {
    let (_dir, mut a, _t, mut b, mut rng) = album_parties();
    let (alice, bob) = (a.fingerprint(), b.fingerprint());
    for name in [
        "Facture\u{202E}fdp.exe",
        "\u{2066}\u{202E}",
        "../../etc/passwd",
        "a\\b.pdf",
        "..",
        ".",
        " report.pdf",
    ] {
        let hostile = received_file(5, name);
        assert!(
            matches!(
                crate::content::check_attachment(&hostile),
                Err(CoreError::Malformed(_))
            ),
            "{name:?}"
        );
        let body = ExtContent::Attachments {
            items: vec![received_file(6, "ok.pdf"), hostile],
            caption: CAPTION.into(),
            reply_to: None,
            ttl_secs: None,
        }
        .to_body();
        let Body::Ext { kind, data, .. } = &body else {
            panic!("Ext expected")
        };
        assert!(
            matches!(
                ExtContent::decode(*kind, data),
                Err(CoreError::Malformed(_))
            ),
            "{name:?}"
        );
    }
    let body = ExtContent::Attachments {
        items: vec![received_file(5, "Facturefdp.exe")],
        caption: CAPTION.into(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let out = seal_body(
        &mut a,
        &send::Target::Contact(bob),
        &body,
        MessageId([0x95; 16]),
        &mut rng,
    );
    assert!(matches!(
        deliver(&mut b, &out[0].0, &mut rng),
        ReceiveOutcome::Message { .. }
    ));
    let row = album_rows(&b, &alice)[0].id;
    let names: Vec<_> = b
        .attachment_views(row, NOW, NetKind::Wifi)
        .unwrap()
        .into_iter()
        .map(|v| v.file_name)
        .collect();
    assert_eq!(names, vec![Some("Facturefdp.exe".to_owned())]);

    // A newline in the name: the whole album is refused when decoded, as a
    // receiver decodes it; the envelope will not even carry it.
    let refused = received_file(7, "a\nb");
    assert!(crate::content::check_attachment(&refused).is_err());
    let body = ExtContent::Attachments {
        items: vec![received_file(8, "ok.pdf"), refused],
        caption: "refused".into(),
        reply_to: None,
        ttl_secs: None,
    }
    .to_body();
    let Body::Ext { kind, data, .. } = &body else {
        panic!("Ext expected")
    };
    assert!(matches!(
        ExtContent::decode(*kind, data),
        Err(CoreError::Malformed(_))
    ));
    let out = seal_body(
        &mut a,
        &send::Target::Contact(bob),
        &body,
        MessageId([0x96; 16]),
        &mut rng,
    );
    assert!(out.is_empty());
}
