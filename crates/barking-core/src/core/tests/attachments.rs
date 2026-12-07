//! Attachment contents (spec partie B, "Référence dans le message"): the
//! largest album still fits tier L.

use super::*;
use crate::attachment::crypto::{chunk_count, padded_size};
use crate::attachment::{HOLDERS, MAX_ALBUM, MAX_ATTACHMENT_BYTES};
use crate::content::{
    MAX_BLURHASH_LEN, MAX_FILE_NAME_LEN, MAX_MIME_LEN, MAX_TTL_SECS, MAX_VOICE_MS,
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
        key: [0xff; 32],
        chunks: chunk_count(padded),
        padded_size: padded,
        size,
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
            a.duration_ms = Some(u32::MAX);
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

// --- Task 7: sending, sealing once uploaded.

use crate::attachment::crypto::FileKey;
use crate::attachment::{LIFETIME_SECS, MAX_RECIPIENTS, STRIPPED_DATE, STRIPPED_LOCATION};
use crate::core::AttachmentInput;
use crate::store::AttachmentState;
use std::path::{Path, PathBuf};

/// Writes a prepared file of `len` bytes under `dir`, named `name`.
fn prepared(dir: &Path, name: &str, len: usize) -> PathBuf {
    let path = dir.join(name);
    let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, bytes).unwrap();
    path
}

fn photo(path: PathBuf) -> AttachmentInput {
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

fn count(c: &Core, sql: &str) -> i64 {
    c.store.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Files and directories under `dir` (none if it does not exist).
fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, Iterator::count)
}

/// `pair`-like contact between `a` and a new party, sessions not opened.
fn befriend(a: &mut Core, name: &str, seed: u8) -> (TempDir, Core) {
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
        FileKey(r.key).0
    };
    assert_ne!(key(&keys[0]), key(&keys[1]));
}
