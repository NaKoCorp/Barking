//! The share queue (spec partie G; plan, "the queue lives in the core"):
//! the extension queues raw sources, the app prepares them and completes
//! the batch, the message ids kept throughout.

use super::attachments::{befriend, count, entries, photo, prepared};
use super::*;
use crate::attachment::{MAX_ATTACHMENT_BYTES, MAX_RECIPIENTS, NetKind, UPLOAD_GIVE_UP_SECS};
use crate::core::{
    AttachmentInput, AttachmentPhase, QueuedInput, TransferJob, attachments::linked_refs,
};
use crate::envelope::MAX_TEXT_LEN;
use crate::media::{HolderNode, MediaKind};
use crate::store::{MessageStatus, Store};
use std::path::{Path, PathBuf};

fn input(path: PathBuf, kind: MediaKind, file_name: Option<&str>, mime: &str) -> QueuedInput {
    QueuedInput {
        path,
        kind,
        file_name: file_name.map(str::to_owned),
        mime: mime.into(),
        width: 0,
        height: 0,
    }
}

/// `input` with its pixel size.
fn sized(mut i: QueuedInput, width: u32, height: u32) -> QueuedInput {
    i.width = width;
    i.height = height;
    i
}

/// Alice with an attachment directory, two contacts and a staging folder
/// holding a photo and a file.
struct Setup {
    dir: TempDir,
    a: Core,
    b: Fingerprint,
    c: Fingerprint,
    rng: StdRng,
    _others: (TempDir, Core, TempDir, Core),
}

impl Setup {
    fn new() -> Setup {
        let (dir, mut a) = party("a", 1);
        a.set_attachments_dir(dir.path().join("att"));
        std::fs::create_dir(dir.path().join("staging")).unwrap();
        let (db, b) = befriend(&mut a, "b", 2);
        let (dc, c) = befriend(&mut a, "c", 3);
        Setup {
            dir,
            b: b.fingerprint(),
            c: c.fingerprint(),
            a,
            rng: StdRng::seed_from_u64(9),
            _others: (db, b, dc, c),
        }
    }

    fn att(&self) -> PathBuf {
        self.dir.path().join("att")
    }

    fn staged(&self, name: &str, len: usize) -> PathBuf {
        prepared(&self.dir.path().join("staging"), name, len)
    }

    /// A photo and a file, staged.
    fn two(&self) -> (Vec<QueuedInput>, [PathBuf; 2]) {
        let p = self.staged("IMG_1.HEIC", 3_000);
        let f = self.staged("doc", 500);
        (
            vec![
                input(p.clone(), MediaKind::Photo, None, "image/heic"),
                input(
                    f.clone(),
                    MediaKind::File,
                    Some("a\u{202E}b.pdf"),
                    "application/pdf",
                ),
            ],
            [p, f],
        )
    }

    fn queue_two(&mut self, to: &[Fingerprint]) -> (Vec<i64>, [PathBuf; 2]) {
        let (items, paths) = self.two();
        let rows = self
            .a
            .queue_attachments(to, items, "look", NOW, &mut self.rng)
            .unwrap();
        (rows, paths)
    }

    fn views(&self, row: i64) -> Vec<crate::core::AttachmentView> {
        self.a.attachment_views(row, NOW, NetKind::Wifi).unwrap()
    }

    fn phases(&self, row: i64) -> Vec<AttachmentPhase> {
        self.views(row).iter().map(|v| v.phase).collect()
    }

    fn status(&self, row: i64) -> MessageStatus {
        self.a.store.message_by_row(row).unwrap().unwrap().status
    }

    fn sources(&self, row: i64) -> Vec<PathBuf> {
        self.views(row)
            .into_iter()
            .map(|v| v.path.expect("source shown"))
            .collect()
    }

    fn uploads(&mut self, now: u64) -> usize {
        self.a
            .next_transfers(now, NetKind::Wifi)
            .unwrap()
            .iter()
            .filter(|j| matches!(j, TransferJob::Upload(_)))
            .count()
    }

    /// Nothing queued is stored: no attachment, no message, no batch, no
    /// directory.
    fn assert_nothing_stored(&self) {
        assert_eq!(count(&self.a, "SELECT count(*) FROM attachments"), 0);
        assert_eq!(count(&self.a, "SELECT count(*) FROM messages"), 0);
        assert_eq!(count(&self.a, "SELECT count(*) FROM share_batches"), 0);
        assert_eq!(entries(&self.att()), 0);
    }
}

fn prepared_photo(dir: &Path, name: &str) -> AttachmentInput {
    photo(prepared(dir, name, 1_200))
}

fn file_input(path: PathBuf) -> AttachmentInput {
    AttachmentInput {
        path,
        kind: MediaKind::File,
        mime: "application/pdf".into(),
        width: 0,
        height: 0,
        duration_ms: None,
        waveform: None,
        file_name: Some("ab.pdf".into()),
        blurhash: None,
        original_bytes: 500,
        stripped: 0,
    }
}

#[test]
fn queue_creates_preparing_messages() {
    let mut s = Setup::new();
    let to = [s.b, s.c];
    let (rows, staged) = s.queue_two(&to);
    assert_eq!(rows.len(), 2);
    for (row, fp) in rows.iter().zip(to) {
        let m = s.a.store.message_by_row(*row).unwrap().unwrap();
        assert_eq!(m.contact_fp, fp);
        assert_eq!(m.status, MessageStatus::Uploading);
        assert_eq!(m.body, "look");
        let views = s.views(*row);
        assert_eq!(views.len(), 2);
        assert!(views.iter().all(|v| v.phase == AttachmentPhase::Preparing));
        for v in &views {
            let path = v.path.as_ref().expect("source shown");
            assert!(path.starts_with(s.att()) && path.ends_with("source"));
            assert!(path.is_file());
        }
        assert_eq!(views[0].kind, Some(MediaKind::Photo));
        assert_eq!(views[0].size, 3_000);
        assert_eq!(views[0].mime, "image/heic");
        assert_eq!(views[1].kind, Some(MediaKind::File));
        assert_eq!(views[1].file_name.as_deref(), Some("ab.pdf"));
        assert_eq!(views[1].size, 500);
    }
    // One source per item, shared by both messages.
    assert_eq!(s.sources(rows[0]), s.sources(rows[1]));
    assert_eq!(entries(&s.att()), 2);
    assert!(staged.iter().all(|p| !p.exists()), "the staged files moved");
}

/// A queued photo or video shows its pixel size from the first
/// "Préparation" bubble (C#1); a file stores none, whatever it is given; an
/// oversize one keeps its ratio; the prepared size replaces it.
#[test]
fn queued_keeps_dimensions() {
    let mut s = Setup::new();
    let p = s.staged("IMG_1.HEIC", 3_000);
    let f = s.staged("doc", 500);
    let g = s.staged("doc2", 500);
    let v = s.staged("MOV_1.MOV", 4_000);
    let w = s.staged("PANO.JPG", 4_000);
    let rows =
        s.a.queue_attachments(
            &[s.b],
            vec![
                sized(input(p, MediaKind::Photo, None, "image/heic"), 4032, 3024),
                sized(
                    input(f, MediaKind::File, Some("a.pdf"), "application/pdf"),
                    0,
                    0,
                ),
                sized(
                    input(g, MediaKind::File, Some("b.pdf"), "application/pdf"),
                    640,
                    480,
                ),
                sized(
                    input(v, MediaKind::Video, None, "video/quicktime"),
                    1080,
                    1920,
                ),
                sized(
                    input(w, MediaKind::Photo, None, "image/jpeg"),
                    131_070,
                    1_000,
                ),
            ],
            "",
            NOW,
            &mut s.rng,
        )
        .unwrap();
    let sizes = |s: &Setup| -> Vec<(u16, u16)> {
        s.views(rows[0])
            .iter()
            .map(|v| (v.width, v.height))
            .collect()
    };
    assert!(
        s.phases(rows[0])
            .iter()
            .all(|p| *p == AttachmentPhase::Preparing)
    );
    assert_eq!(
        sizes(&s),
        [(4032, 3024), (0, 0), (0, 0), (1080, 1920), (65_535, 500)]
    );
    let batch = s.a.queued_batches(NOW + 5).unwrap().remove(0);
    let mut prep = prepared_photo(s.dir.path(), "prep.jpg");
    (prep.width, prep.height) = (2048, 1536);
    s.a.complete_queued(
        batch.batch,
        vec![Some(prep), None, None, None, None],
        NOW + 10,
        &mut s.rng,
    )
    .unwrap();
    assert_eq!(sizes(&s)[0], (2048, 1536));
}

#[test]
fn queue_mime_falls_back() {
    let mut s = Setup::new();
    let odd = s.staged("odd", 10);
    let long = s.staged("long", 10);
    let rows =
        s.a.queue_attachments(
            &[s.b],
            vec![
                input(odd, MediaKind::File, Some("odd"), "image/h\u{e9}ic"),
                input(long, MediaKind::File, Some("long"), &"m".repeat(65)),
            ],
            "",
            NOW,
            &mut s.rng,
        )
        .unwrap();
    let views = s.views(rows[0]);
    assert!(views.iter().all(|v| v.mime == "application/octet-stream"));
}

#[test]
fn queue_validates_like_send() {
    let mut s = Setup::new();
    let fake = |i: u8| Fingerprint([i; 32]);
    let six: Vec<Fingerprint> = (0..=u8::try_from(MAX_RECIPIENTS).unwrap())
        .map(fake)
        .collect();
    let (items, staged) = s.two();
    assert!(matches!(
        s.a.queue_attachments(&six, items, "", NOW, &mut s.rng),
        Err(CoreError::Malformed(_))
    ));
    let (items, _) = s.two();
    assert!(matches!(
        s.a.queue_attachments(&[s.b, s.b], items, "", NOW, &mut s.rng),
        Err(CoreError::Malformed(_))
    ));
    let eleven: Vec<QueuedInput> = (0..11)
        .map(|i| {
            input(
                s.staged(&format!("{i}.jpg"), 10),
                MediaKind::Photo,
                None,
                "image/jpeg",
            )
        })
        .collect();
    let eleven_paths: Vec<PathBuf> = eleven.iter().map(|i| i.path.clone()).collect();
    assert!(matches!(
        s.a.queue_attachments(&[s.b], eleven, "", NOW, &mut s.rng),
        Err(CoreError::Malformed(_))
    ));
    assert!(matches!(
        s.a.queue_attachments(&[s.b], Vec::new(), "", NOW, &mut s.rng),
        Err(CoreError::Malformed(_))
    ));
    let (items, _) = s.two();
    assert!(matches!(
        s.a.queue_attachments(
            &[s.b],
            items,
            &"c".repeat(MAX_TEXT_LEN + 1),
            NOW,
            &mut s.rng
        ),
        Err(CoreError::TooLarge)
    ));
    // A source one byte over 200 MiB (sparse); exactly 200 MiB is taken.
    let big = s.dir.path().join("staging").join("big.bin");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(MAX_ATTACHMENT_BYTES + 1)
        .unwrap();
    let (mut items, _) = s.two();
    items.push(input(big.clone(), MediaKind::Video, None, "video/mp4"));
    assert!(matches!(
        s.a.queue_attachments(&[s.b], items, "", NOW, &mut s.rng),
        Err(CoreError::TooLarge)
    ));
    let (mut items, _) = s.two();
    items.push(input(
        s.staged("voice.m4a", 10),
        MediaKind::Voice,
        None,
        "audio/mp4",
    ));
    assert!(matches!(
        s.a.queue_attachments(&[s.b], items, "", NOW, &mut s.rng),
        Err(CoreError::Malformed(_))
    ));
    // A source that is no file.
    let (mut items, _) = s.two();
    items.push(input(
        s.dir.path().join("staging"),
        MediaKind::File,
        None,
        "x/y",
    ));
    assert!(matches!(
        s.a.queue_attachments(&[s.b], items, "", NOW, &mut s.rng),
        Err(CoreError::File(_))
    ));
    s.assert_nothing_stored();
    assert!(staged.iter().chain(&eleven_paths).all(|p| p.exists()));
    assert!(big.exists());

    // Without an attachment directory.
    let (_d, mut lone) = party("lone", 7);
    let (_db, bob) = befriend(&mut lone, "bob", 8);
    let (items, staged) = s.two();
    assert_eq!(
        lone.queue_attachments(&[bob.fingerprint()], items, "", NOW, &mut s.rng)
            .err(),
        Some(CoreError::File("no attachment directory"))
    );
    assert!(staged.iter().all(|p| p.exists()));
    assert_eq!(count(&lone, "SELECT count(*) FROM messages"), 0);
}

#[test]
fn queue_failure_leaves_sources() {
    let mut s = Setup::new();
    // An unknown recipient after the first one.
    let (items, staged) = s.two();
    assert_eq!(
        s.a.queue_attachments(&[s.b, Fingerprint([9; 32])], items, "", NOW, &mut s.rng)
            .err(),
        Some(CoreError::UnknownContact)
    );
    assert!(staged.iter().all(|p| p.exists()));
    s.assert_nothing_stored();
    // The same staged file twice: the second move fails once the first
    // one moved in, which is moved back.
    let same = s.staged("same.jpg", 100);
    let original = std::fs::read(&same).unwrap();
    let items = vec![
        input(same.clone(), MediaKind::Photo, None, "image/jpeg"),
        input(same.clone(), MediaKind::Photo, None, "image/jpeg"),
    ];
    assert!(
        s.a.queue_attachments(&[s.b], items, "", NOW, &mut s.rng)
            .is_err()
    );
    assert_eq!(std::fs::read(&same).unwrap(), original);
    s.assert_nothing_stored();
}

#[test]
fn queued_survives_sweep_give_up_and_resend() {
    let mut s = Setup::new();
    let (rows, _) = s.queue_two(&[s.b, s.c]);
    let sources = s.sources(rows[0]);
    let later = NOW + 3 * 86_400;
    assert!(later > NOW + UPLOAD_GIVE_UP_SECS);
    s.a.sweep_attachment_files(later).unwrap();
    assert!(sources.iter().all(|p| p.is_file()));
    // `next_transfers` gives uploads up first: none for a queued item.
    assert_eq!(s.uploads(later), 0);
    let outbox = count(&s.a, "SELECT count(*) FROM outbox");
    s.a.send_auto_resends(later, NetKind::Wifi, &mut s.rng)
        .unwrap();
    s.a.seal_ready_attachments(later, &mut s.rng).unwrap();
    assert_eq!(count(&s.a, "SELECT count(*) FROM outbox"), outbox);
    for row in &rows {
        assert_eq!(s.status(*row), MessageStatus::Uploading);
        assert_eq!(s.phases(*row), [AttachmentPhase::Preparing; 2]);
    }
    assert!(sources.iter().all(|p| p.is_file()));
    assert_eq!(s.a.queued_batches(later).unwrap().len(), 1);
}

#[test]
fn complete_keeps_ids_and_uploads() {
    let mut s = Setup::new();
    let (rows, _) = s.queue_two(&[s.b, s.c]);
    let sources = s.sources(rows[0]);
    let batches = s.a.queued_batches(NOW + 5).unwrap();
    assert_eq!(batches.len(), 1);
    let batch = &batches[0];
    assert_eq!(batch.items.len(), 2);
    let item = &batch.items[0];
    assert_eq!((item.index, item.kind), (0, MediaKind::Photo));
    assert_eq!((item.bytes, item.mime.as_str()), (3_000, "image/heic"));
    assert_eq!(item.path, sources[0]);
    let item = &batch.items[1];
    assert_eq!((item.index, item.kind), (1, MediaKind::File));
    assert_eq!(item.file_name.as_deref(), Some("ab.pdf"));
    assert_eq!(item.path, sources[1]);
    // The photo prepared from its source; the file sent as is, its source
    // handed back.
    let prep = prepared_photo(s.dir.path(), "prep.jpg");
    let prep_path = prep.path.clone();
    let file = std::fs::read(&sources[1]).unwrap();
    let ids =
        s.a.complete_queued(
            batch.batch,
            vec![Some(prep), Some(file_input(sources[1].clone()))],
            NOW + 10,
            &mut s.rng,
        )
        .unwrap();
    assert_eq!(ids, rows);
    for row in &rows {
        assert_eq!(s.status(*row), MessageStatus::Uploading);
        assert_eq!(s.phases(*row), [AttachmentPhase::Uploading; 2]);
    }
    let moved = s.sources(rows[0]);
    assert_eq!(std::fs::read(&moved[1]).unwrap(), file);
    assert_eq!(moved[0].file_name().unwrap(), "file");
    assert!(!prep_path.exists(), "the prepared photo moved in");
    assert!(sources.iter().all(|p| !p.exists()), "the sources went");
    assert_eq!(entries(&s.att()), 2);
    assert_eq!(s.uploads(NOW + 10), 2);
    assert!(s.a.queued_batches(NOW + 10).unwrap().is_empty());
    assert_eq!(count(&s.a, "SELECT count(*) FROM share_batches"), 0);
    // Gone: a second completion finds nothing.
    assert_eq!(
        s.a.complete_queued(batch.batch, vec![None, None], NOW + 11, &mut s.rng)
            .err(),
        Some(CoreError::NotFound)
    );
}

/// Records chunk 0 of `attachment` on two nodes: uploaded.
fn upload_one_chunk(a: &mut Core, attachment: i64, now: u64) {
    for n in [1u8, 2] {
        let node = HolderNode {
            id: [n; 32],
            addr: format!("10.0.0.{n}:4000").parse().unwrap(),
        };
        a.record_chunk_stored(attachment, node, 0, now + 86_400, now)
            .unwrap();
    }
}

#[test]
fn complete_partial_and_none() {
    let mut s = Setup::new();
    let (rows, _) = s.queue_two(&[s.b]);
    let sources = s.sources(rows[0]);
    let batch = s.a.queued_batches(NOW).unwrap()[0].batch;
    let prep = prepared_photo(s.dir.path(), "prep.jpg");
    assert_eq!(
        s.a.complete_queued(batch, vec![Some(prep), None], NOW + 10, &mut s.rng)
            .unwrap(),
        rows
    );
    assert_eq!(
        s.phases(rows[0]),
        [AttachmentPhase::Uploading, AttachmentPhase::Unavailable]
    );
    assert!(sources.iter().all(|p| !p.exists()));
    assert_eq!(s.uploads(NOW + 10), 1);
    // Only the prepared item goes with the message, once uploaded.
    assert_eq!(linked_refs(&s.a.store, rows[0]).unwrap().len(), 1);
    let attachment = s.a.attachment_rows(rows[0]).unwrap()[0];
    upload_one_chunk(&mut s.a, attachment, NOW + 20);
    assert_eq!(s.a.seal_ready_attachments(NOW + 20, &mut s.rng).unwrap(), 1);
    assert_ne!(s.status(rows[0]), MessageStatus::Uploading);
    assert_eq!(
        s.phases(rows[0]),
        [AttachmentPhase::Sent, AttachmentPhase::Unavailable]
    );

    // Nothing prepared: nothing is sent.
    let (rows, _) = s.queue_two(&[s.b]);
    let sources = s.sources(rows[0]);
    let batch = s.a.queued_batches(NOW).unwrap()[0].batch;
    s.a.complete_queued(batch, vec![None, None], NOW + 30, &mut s.rng)
        .unwrap();
    assert_eq!(s.status(rows[0]), MessageStatus::NotDelivered);
    assert_eq!(s.phases(rows[0]), [AttachmentPhase::Unavailable; 2]);
    assert!(sources.iter().all(|p| !p.exists()));
    // The first message's third holder may still fill: no job for this one.
    let mine = s.a.attachment_rows(rows[0]).unwrap();
    let jobs = s.a.next_transfers(NOW + 30, NetKind::Wifi).unwrap();
    assert!(!jobs.iter().any(|j| matches!(
        j,
        TransferJob::Upload(u) if mine.contains(&u.attachment)
    )));
    assert!(s.a.queued_batches(NOW + 30).unwrap().is_empty());
    let outbox = count(&s.a, "SELECT count(*) FROM outbox");
    s.a.seal_ready_attachments(NOW + 40, &mut s.rng).unwrap();
    s.a.send_auto_resends(NOW + 40, NetKind::Wifi, &mut s.rng)
        .unwrap();
    assert_eq!(count(&s.a, "SELECT count(*) FROM outbox"), outbox);
}

#[test]
fn complete_gone_batch() {
    let mut s = Setup::new();
    let (rows, _) = s.queue_two(&[s.b, s.c]);
    let batch = s.a.queued_batches(NOW).unwrap()[0].batch;
    // The wrong number of items.
    let prep = prepared_photo(s.dir.path(), "prep.jpg");
    let prep_path = prep.path.clone();
    assert!(matches!(
        s.a.complete_queued(batch, vec![Some(prep)], NOW, &mut s.rng),
        Err(CoreError::Malformed(_))
    ));
    assert!(prep_path.exists());
    for row in &rows {
        s.a.cancel_transfer(*row, 0, NOW).unwrap();
        assert!(s.a.store.message_by_row(*row).unwrap().is_none());
    }
    let prep = prepared_photo(s.dir.path(), "prep.jpg");
    assert_eq!(
        s.a.complete_queued(batch, vec![Some(prep), None], NOW, &mut s.rng)
            .err(),
        Some(CoreError::NotFound)
    );
    assert!(prep_path.exists(), "left for the caller to remove");
    assert!(s.a.queued_batches(NOW).unwrap().is_empty());
    s.assert_nothing_stored();
}

#[test]
fn cancel_and_strand_release_sources() {
    let mut s = Setup::new();
    let (rows, _) = s.queue_two(&[s.b, s.c]);
    let sources = s.sources(rows[0]);
    s.a.cancel_transfer(rows[0], 1, NOW).unwrap();
    assert!(s.a.store.message_by_row(rows[0]).unwrap().is_none());
    let batches = s.a.queued_batches(NOW).unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].items.len(), 2);
    assert!(sources.iter().all(|p| p.is_file()));
    let c = s.c;
    s.a.block_contact(&c, NOW + 1, &mut s.rng).unwrap();
    assert!(s.a.queued_batches(NOW + 2).unwrap().is_empty());
    assert_eq!(s.status(rows[1]), MessageStatus::NotDelivered);
    assert_eq!(s.phases(rows[1]), [AttachmentPhase::Unavailable; 2]);
    assert!(sources.iter().all(|p| !p.exists()));
    assert_eq!(entries(&s.att()), 0);
    assert_eq!(count(&s.a, "SELECT count(*) FROM share_batches"), 0);
}

#[test]
fn sweep_releases_a_dropped_batch() {
    let mut s = Setup::new();
    let (rows, _) = s.queue_two(&[s.b]);
    let sources = s.sources(rows[0]);
    let b = s.b;
    s.a.remove_contact(&b, NOW + 1, &mut s.rng).unwrap();
    s.a.sweep_attachment_files(NOW + 2).unwrap();
    assert_eq!(s.status(rows[0]), MessageStatus::NotDelivered);
    assert!(sources.iter().all(|p| !p.exists()));
    assert_eq!(count(&s.a, "SELECT count(*) FROM share_batches"), 0);
}

/// A batch the app never completes does not keep its raw sources (photos
/// with their location and capture date) for ever: `STALE_BATCH_SECS`
/// after it was queued, the sweep stops its messages and removes them.
#[test]
fn stale_batch_releases_its_sources() {
    use crate::core::share_queue::STALE_BATCH_SECS;
    let mut s = Setup::new();
    let (rows, _) = s.queue_two(&[s.b, s.c]);
    let sources = s.sources(rows[0]);
    let last = NOW + STALE_BATCH_SECS - 1;
    assert_eq!(s.a.queued_batches(last).unwrap().len(), 1);
    assert!(sources.iter().all(|p| p.is_file()));
    assert!(s.a.queued_batches(last + 1).unwrap().is_empty());
    for row in &rows {
        assert_eq!(s.status(*row), MessageStatus::NotDelivered);
        assert_eq!(s.phases(*row), [AttachmentPhase::Unavailable; 2]);
    }
    assert!(sources.iter().all(|p| !p.exists()));
    assert_eq!(entries(&s.att()), 0);
    assert_eq!(count(&s.a, "SELECT count(*) FROM share_batches"), 0);
}

/// With a share inbox set (`set_share_inbox`, the app's staging folder),
/// only a regular file inside it is queued: a path outside, `..` out of
/// it, the inbox itself or a symbolic link (to the database, say) is
/// refused, nothing stored, and the target left in place.
#[test]
fn queue_takes_sources_from_the_share_inbox_only() {
    let mut s = Setup::new();
    let inbox = s.dir.path().join("staging");
    s.a.set_share_inbox(inbox.clone());
    let outside = prepared(s.dir.path(), "outside.jpg", 500);
    let mut refused = vec![
        outside.clone(),
        inbox.join("..").join("outside.jpg"),
        inbox.clone(),
    ];
    #[cfg(unix)]
    {
        let link = inbox.join("link.jpg");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        refused.push(link);
    }
    for path in refused {
        let items = vec![input(path.clone(), MediaKind::Photo, None, "image/jpeg")];
        let b = s.b;
        assert!(
            matches!(
                s.a.queue_attachments(&[b], items, "", NOW, &mut s.rng),
                Err(CoreError::File(_))
            ),
            "{path:?}"
        );
        s.assert_nothing_stored();
    }
    assert!(outside.is_file(), "left in place");
    let (rows, _) = s.queue_two(&[s.b]);
    assert_eq!(rows.len(), 1);
}

#[test]
fn share_targets_newest_first() {
    let (_d, mut a) = party("a", 1);
    let (_db, b) = befriend(&mut a, "b", 2);
    let (_dc, c) = befriend(&mut a, "c", 3);
    let (_dd, d) = befriend(&mut a, "d", 4);
    let (_de, e) = befriend(&mut a, "e", 5);
    let mut rng = StdRng::seed_from_u64(6);
    a.send_text(&b.fingerprint(), "old", NOW + 10, &mut rng)
        .unwrap();
    a.send_text(&c.fingerprint(), "new", NOW + 20, &mut rng)
        .unwrap();
    a.send_text(&e.fingerprint(), "newest", NOW + 30, &mut rng)
        .unwrap();
    a.block_contact(&e.fingerprint(), NOW + 40, &mut rng)
        .unwrap();
    let targets = a.share_targets().unwrap();
    let order: Vec<(Fingerprint, Option<u64>)> = targets
        .iter()
        .map(|t| (t.contact.fingerprint, t.last_at))
        .collect();
    assert_eq!(
        order,
        [
            (c.fingerprint(), Some(NOW + 20)),
            (b.fingerprint(), Some(NOW + 10)),
            (d.fingerprint(), None),
        ]
    );
}

#[test]
fn migration_14_to_15() {
    let (dir, a) = party("a", 1);
    drop(a);
    let path = dir.path().join("db");
    {
        // The v14 schema: no share queue.
        let store = Store::open(&path, &[1; 32]).unwrap();
        store
            .conn()
            .execute_batch(
                "DROP INDEX attachments_batch; \
                 ALTER TABLE attachments DROP COLUMN batch; \
                 DROP TABLE share_batches;",
            )
            .unwrap();
        store.put_meta("schema_version", &14u32).unwrap();
    }
    // Read only, before the writer migrated it: an error, never an old
    // database to erase.
    assert!(matches!(
        Store::open_read(&path, &[1; 32]),
        Err(CoreError::Store(_))
    ));
    let mut a = Core::open(&path, &[1; 32], NOW).unwrap();
    assert_eq!(a.store.get_meta::<u32>("schema_version").unwrap(), Some(15));
    a.set_attachments_dir(dir.path().join("att"));
    let (_db, b) = befriend(&mut a, "b", 2);
    let src = prepared(dir.path(), "p.jpg", 10);
    let rows = a
        .queue_attachments(
            &[b.fingerprint()],
            vec![input(src, MediaKind::Photo, None, "image/jpeg")],
            "",
            NOW,
            &mut StdRng::seed_from_u64(3),
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(a.queued_batches(NOW).unwrap().len(), 1);
    drop(a);
    assert!(Store::open_read(&path, &[1; 32]).is_ok());
}

/// The prepared files move in under the write lock (as the sources do in
/// `queue_attachments`): while another opening of the database (another
/// process: the notification extension sweeps after a receive) holds the
/// lock, nothing has moved in yet, so its sweep cannot take a directory
/// not committed yet for one left behind.
#[test]
fn complete_moves_files_in_under_the_lock() {
    let mut s = Setup::new();
    let (rows, _) = s.queue_two(&[s.b]);
    let sources = s.sources(rows[0]);
    let batch = s.a.queued_batches(NOW).unwrap()[0].batch;
    let prep = prepared_photo(s.dir.path(), "prep.jpg");
    let prep_path = prep.path.clone();
    let holder = rusqlite::Connection::open(s.dir.path().join("db")).unwrap();
    let hex = data_encoding::HEXLOWER.encode(&[1u8; 32]);
    holder
        .execute_batch(&format!("PRAGMA key = \"x'{hex}'\"; BEGIN IMMEDIATE;"))
        .unwrap();
    let att = s.att();
    let watcher = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        // The completion waits for the lock: nothing moved in meanwhile.
        let seen = (entries(&att), prep_path.exists());
        holder.execute_batch("ROLLBACK;").unwrap();
        seen
    });
    let ids =
        s.a.complete_queued(
            batch,
            vec![Some(prep), Some(file_input(sources[1].clone()))],
            NOW + 10,
            &mut s.rng,
        )
        .unwrap();
    assert_eq!(watcher.join().unwrap(), (2, true));
    assert_eq!(ids, rows);
    assert_eq!(s.phases(rows[0]), [AttachmentPhase::Uploading; 2]);
    assert!(s.sources(rows[0]).iter().all(|p| p.is_file()));
    assert!(sources.iter().all(|p| !p.exists()));
}
