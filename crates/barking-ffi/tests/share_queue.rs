//! The share queue through the bindings (spec partie G): the extension
//! queues raw sources, each recipient's bubble shows "Préparation", the app
//! lists the batches, prepares them and completes them.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use barking_ffi::{
    AttachmentInput, AttachmentKind, AttachmentPhase, BarkingError, Device, QueuedInput,
};
use common::{config, device};

/// The share inbox of the device opened in `dir`: `share-inbox`, beside
/// its attachment directory (the app's `SharedPaths.shareInbox`), created.
fn inbox(dir: &tempfile::TempDir) -> PathBuf {
    let path = dir.path().join("share-inbox");
    std::fs::create_dir_all(&path).unwrap();
    path
}

/// A staged source of `len` bytes, in `dir`.
fn staged(dir: &Path, name: &str, len: usize) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, vec![7u8; len]).unwrap();
    path
}

fn queued(path: &Path, kind: AttachmentKind, file_name: Option<&str>, mime: &str) -> QueuedInput {
    QueuedInput {
        path: path.display().to_string(),
        kind,
        file_name: file_name.map(str::to_owned),
        mime: mime.to_owned(),
        width: 0,
        height: 0,
    }
}

/// Alice with Bob and Carol as contacts: (alice, bob's, carol's).
fn alice_with_two(
    da: &tempfile::TempDir,
    db: &tempfile::TempDir,
    dc: &tempfile::TempDir,
) -> (Arc<Device>, String, String) {
    let alice = device(da, 1, "Alice");
    let bob = device(db, 2, "Bob");
    let carol = device(dc, 3, "Carol");
    let fb = alice
        .add_contact_bytes(bob.contact_card_bytes().unwrap(), None)
        .unwrap();
    let fc = alice
        .add_contact_bytes(carol.contact_card_bytes().unwrap(), None)
        .unwrap();
    (alice, fb, fc)
}

/// Queued, each recipient's message shows its items `Preparing` (the path
/// is the source); the app lists the batch, completes it (one item
/// prepared, one not) and the messages continue as a send: `Uploading`,
/// the other item `Unavailable`. The batch is then gone (`NotFound`).
#[test]
fn queue_then_complete_round_trip() {
    let (da, db, dc) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (alice, fb, fc) = alice_with_two(&da, &db, &dc);
    let src = inbox(&da);
    let photo = staged(&src, "0", 2_000);
    let file = staged(&src, "1", 3_000);

    let rows = alice
        .queue_attachments(
            vec![fb.clone(), fc.clone()],
            vec![
                QueuedInput {
                    width: 4032,
                    height: 3024,
                    ..queued(&photo, AttachmentKind::Photo, None, "image/heic")
                },
                queued(
                    &file,
                    AttachmentKind::File,
                    Some("notes.pdf"),
                    "application/pdf",
                ),
            ],
            "regarde".into(),
        )
        .unwrap();
    assert_eq!(rows.len(), 2);
    // Moved in.
    assert!(!photo.exists() && !file.exists());

    for row in &rows {
        let infos = alice.attachments(*row).unwrap();
        assert_eq!(infos.len(), 2);
        assert!(infos.iter().all(|i| i.phase == AttachmentPhase::Preparing));
        assert!(
            infos
                .iter()
                .all(|i| i.path.as_deref().is_some_and(|p| Path::new(p).exists()))
        );
        assert_eq!(infos[1].file_name.as_deref(), Some("notes.pdf"));
        // The pixel size shows before the app prepares it.
        assert_eq!((infos[0].width, infos[0].height), (4032, 3024));
        assert_eq!((infos[1].width, infos[1].height), (0, 0));
    }
    let msg = alice.messages_with(fb.clone()).unwrap().pop().unwrap();
    assert_eq!(msg.body, "regarde");

    let batches = alice.queued_batches().unwrap();
    assert_eq!(batches.len(), 1);
    let batch = &batches[0];
    assert_eq!(batch.items.len(), 2);
    assert_eq!(batch.items[0].index, 0);
    assert_eq!(batch.items[0].kind, AttachmentKind::Photo);
    assert_eq!(batch.items[0].mime, "image/heic");
    assert_eq!(batch.items[0].bytes, 2_000);
    assert_eq!(batch.items[1].index, 1);
    assert_eq!(batch.items[1].file_name.as_deref(), Some("notes.pdf"));
    assert_eq!(batch.items[1].bytes, 3_000);
    // No path nor name in the debug form.
    let shown = format!("{batch:?}");
    assert!(
        !shown.contains("notes.pdf") && !shown.contains("source"),
        "{shown}"
    );

    // The photo prepared, the file not.
    let out = tempfile::tempdir().unwrap();
    let jpeg = staged(out.path(), "photo.jpg", 1_500);
    let prepared = AttachmentInput {
        path: jpeg.display().to_string(),
        kind: AttachmentKind::Photo,
        mime: "image/jpeg".into(),
        width: 640,
        height: 480,
        duration_ms: None,
        waveform: None,
        file_name: None,
        blurhash: None,
        original_bytes: 2_000,
        stripped: 1,
    };
    let live = alice
        .complete_queued(batch.batch, vec![Some(prepared), None])
        .unwrap();
    assert_eq!(live.len(), 2);
    for row in &rows {
        let infos = alice.attachments(*row).unwrap();
        assert_eq!(infos[0].phase, AttachmentPhase::Uploading);
        assert_eq!(infos[1].phase, AttachmentPhase::Unavailable);
    }
    assert!(alice.queued_batches().unwrap().is_empty());
    assert!(matches!(
        alice.complete_queued(batch.batch, vec![None, None]),
        Err(BarkingError::NotFound)
    ));
}

/// The share sheet's contacts: not blocked, the most recent first.
#[test]
fn share_targets_lists_recent_first() {
    let (da, db, dc) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (alice, fb, fc) = alice_with_two(&da, &db, &dc);
    let src = inbox(&da);
    let photo = staged(&src, "0", 100);
    alice
        .queue_attachments(
            vec![fc.clone()],
            vec![queued(&photo, AttachmentKind::Photo, None, "image/jpeg")],
            String::new(),
        )
        .unwrap();
    let targets = alice.share_targets().unwrap();
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].contact.fingerprint, fc);
    assert!(targets[0].last_at.is_some());
    assert_eq!(targets[1].contact.fingerprint, fb);
    assert_eq!(targets[1].last_at, None);
    // No name nor fingerprint in the debug form.
    let shown = format!("{targets:?}");
    assert!(
        !shown.contains("Carol") && !shown.contains("Bob") && !shown.contains(&fc),
        "{shown}"
    );
}

/// A device opened without an attachment directory (an extension's
/// before partie G) cannot queue: nothing written, the source left.
#[test]
fn queue_without_attachment_dir_fails() {
    let (da, db, dc) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (alice, fb, _) = alice_with_two(&da, &db, &dc);
    drop(alice);
    let mut cfg = config(&da, 1);
    cfg.attachments_dir = String::new();
    let alice = Device::open(cfg).unwrap();
    let src = inbox(&da);
    let photo = staged(&src, "0", 100);
    let err = alice
        .queue_attachments(
            vec![fb.clone()],
            vec![queued(&photo, AttachmentKind::Photo, None, "image/jpeg")],
            String::new(),
        )
        .unwrap_err();
    assert!(matches!(err, BarkingError::Storage { .. }), "{err:?}");
    assert!(photo.exists());
    assert!(alice.messages_with(fb).unwrap().is_empty());
    assert!(matches!(
        alice.complete_queued(1, vec![None]),
        Err(BarkingError::Storage { .. })
    ));
}

/// A voice cannot be queued: `InvalidInput`.
#[test]
fn queue_refuses_a_voice() {
    let (da, db, dc) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (alice, fb, _) = alice_with_two(&da, &db, &dc);
    let src = inbox(&da);
    let voice = staged(&src, "0", 100);
    assert!(matches!(
        alice.queue_attachments(
            vec![fb],
            vec![queued(&voice, AttachmentKind::Voice, None, "audio/mp4")],
            String::new(),
        ),
        Err(BarkingError::InvalidInput { .. })
    ));
}

/// Only a regular file staged in the share inbox is queued: a source
/// elsewhere in the container (the database), or a link in the inbox that
/// names it, is refused (`Storage`), nothing queued, nothing moved.
#[test]
fn queue_takes_sources_from_the_inbox_only() {
    let (da, db, dc) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (alice, fb, _) = alice_with_two(&da, &db, &dc);
    let src = inbox(&da);
    let database = PathBuf::from(&config(&da, 1).db_path);
    let outside = staged(da.path(), "outside", 100);
    let link = src.join("link");
    std::os::unix::fs::symlink(&database, &link).unwrap();
    let escape = src.join("..").join("outside");
    for path in [&outside, &link, &database, &escape] {
        let err = alice
            .queue_attachments(
                vec![fb.clone()],
                vec![queued(path, AttachmentKind::File, None, "application/x")],
                String::new(),
            )
            .unwrap_err();
        assert!(matches!(err, BarkingError::Storage { .. }), "{err:?}");
    }
    assert!(outside.exists() && database.exists());
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(alice.messages_with(fb.clone()).unwrap().is_empty());
    // A file staged in the inbox is taken.
    let ok = staged(&src, "0", 100);
    alice
        .queue_attachments(
            vec![fb],
            vec![queued(&ok, AttachmentKind::File, None, "application/x")],
            String::new(),
        )
        .unwrap();
    assert!(!ok.exists());
}
