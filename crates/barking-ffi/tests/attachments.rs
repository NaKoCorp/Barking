//! Attachments through the bindings (spec partie B): sending from a local
//! file, transfer runs with their progress, downloads and the previews,
//! over a local test network.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use barking_ffi::{
    AttachmentInput, AttachmentKind, AttachmentPhase, AttachmentPreview, BarkingError, Device,
    NetworkKind, attachment_auto_download,
};
use barking_node::testing::{TestNode, network_with, stop_all};
use common::{config, device};

/// Test nodes: enough capable ones around any placement.
const NODES: usize = 5;
/// Deadline of a sync or a transfer run in these tests.
const DEADLINE_MS: u64 = 30_000;

/// The test network, each node adjusted by `configure`.
async fn nodes_with(configure: impl Fn(&mut barking_node::testing::NodeSpec)) -> Vec<TestNode> {
    network_with(0..NODES, configure).await
}

/// Alice and Bob, each the other's contact, both knowing the network
/// (synced once) and on Wi-Fi. Returns them with each one's fingerprint as
/// the other knows it: (alice, bob, bob's, alice's).
fn parties(
    da: &tempfile::TempDir,
    db: &tempfile::TempDir,
    node: &(String, String),
) -> (Arc<Device>, Arc<Device>, String, String) {
    let alice = device(da, 1, "Alice");
    let bob = device(db, 2, "Bob");
    let fb = alice
        .add_contact_bytes(bob.contact_card_bytes().unwrap(), None)
        .unwrap();
    let fa = bob
        .add_contact_bytes(alice.contact_card_bytes().unwrap(), None)
        .unwrap();
    for d in [&alice, &bob] {
        d.add_node(node.0.clone(), node.1.clone()).unwrap();
        d.set_network(NetworkKind::Wifi);
        assert!(d.sync(DEADLINE_MS).unwrap().network_up);
    }
    (alice, bob, fb, fa)
}

fn first_node(nodes: &[TestNode]) -> (String, String) {
    (nodes[0].id.to_string(), nodes[0].addr.to_string())
}

/// A prepared file of `len` bytes drawn from `seed`, in `dir`.
fn prepared(dir: &Path, name: &str, len: usize, seed: u8) -> (PathBuf, Vec<u8>) {
    let bytes: Vec<u8> = (0..len)
        .map(|i| (i as u64 * 31 + u64::from(seed)) as u8 ^ (i >> 12) as u8)
        .collect();
    let path = dir.join(name);
    std::fs::write(&path, &bytes).unwrap();
    (path, bytes)
}

fn item(path: &Path, kind: AttachmentKind, len: usize) -> AttachmentInput {
    AttachmentInput {
        path: path.display().to_string(),
        kind,
        mime: match kind {
            AttachmentKind::Photo => "image/jpeg",
            AttachmentKind::Video => "video/mp4",
            AttachmentKind::Voice => "audio/mp4",
            AttachmentKind::File => "application/pdf",
        }
        .into(),
        width: 640,
        height: 480,
        duration_ms: matches!(kind, AttachmentKind::Video | AttachmentKind::Voice).then_some(4_000),
        waveform: (kind == AttachmentKind::Voice).then(|| vec![7; 32]),
        file_name: (kind == AttachmentKind::File).then(|| "notes.pdf".into()),
        blurhash: matches!(kind, AttachmentKind::Photo | AttachmentKind::Video)
            .then(|| "LEHV6nWB2yk8".into()),
        original_bytes: len as u64 * 2,
        stripped: 1,
    }
}

/// The last message `contact` sent `d`.
fn last_received(d: &Device, contact: &str) -> barking_ffi::Message {
    d.messages_with(contact.to_owned())
        .unwrap()
        .into_iter()
        .rfind(|m| !m.outgoing)
        .expect("a received message")
}

/// Alice sends `items` to Bob with `caption`, uploads them (sealed: the
/// run reports it) and both sync: Bob holds the message. Returns Alice's
/// message row.
fn send_and_deliver(
    alice: &Device,
    bob: &Device,
    fb: &str,
    items: Vec<AttachmentInput>,
    caption: &str,
) -> (i64, barking_ffi::SyncSummary) {
    let rows = alice
        .send_attachments(vec![fb.to_owned()], items, caption.into(), None, None)
        .unwrap();
    assert_eq!(rows.len(), 1);
    let up = alice.run_attachment_transfers(DEADLINE_MS).unwrap();
    assert_eq!((up.sealed, up.failed), (1, 0), "{up:?}");
    assert!(alice.sync(DEADLINE_MS).unwrap().network_up);
    let s = bob.sync(DEADLINE_MS).unwrap();
    (rows[0], s)
}

/// Spec: a photo goes end to end, the nodes erase it once the recipient
/// confirmed it, and the log tells both.
#[tokio::test(flavor = "multi_thread")]
async fn photo_end_to_end() {
    let nodes = nodes_with(|_| {}).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob, fb, fa) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        let (path, bytes) = prepared(src.path(), "photo.jpg", 300_000, 1);
        let rows = alice
            .send_attachments(
                vec![fb.clone()],
                vec![item(&path, AttachmentKind::Photo, bytes.len())],
                String::new(),
                None,
                None,
            )
            .unwrap();
        let row = rows[0];
        // Moved into the attachment directory.
        assert!(!path.exists());
        let mine = alice.attachments(row).unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].phase, AttachmentPhase::Uploading);
        assert_eq!(mine[0].size, bytes.len() as u64);

        let up = alice.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!((up.sealed, up.uploaded, up.failed), (1, 1, 0), "{up:?}");
        assert_eq!(
            alice.attachments(row).unwrap()[0].phase,
            AttachmentPhase::Sent
        );
        assert!(alice.sync(DEADLINE_MS).unwrap().network_up);
        bob.sync(DEADLINE_MS).unwrap();

        let got = last_received(&bob, &fa);
        assert_eq!(got.attachments.len(), 1);
        assert_eq!(got.attachments[0].phase, AttachmentPhase::ToDownload);
        assert_eq!(got.attachments[0].kind, Some(AttachmentKind::Photo));
        assert!(
            got.attachments[0].auto,
            "a photo downloads by itself on Wi-Fi"
        );
        assert_eq!(got.attachments[0].path, None);

        let down = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!((down.downloaded, down.failed), (1, 0), "{down:?}");
        let ready = bob.attachments(got.id).unwrap();
        assert_eq!(ready[0].phase, AttachmentPhase::Ready);
        assert_eq!(ready[0].done_bytes, bytes.len() as u64);
        let file = ready[0].path.clone().expect("the downloaded file");
        assert!(std::fs::read(file).unwrap() == bytes);

        // Bob's confirmation leaves, Alice takes it and erases the chunks.
        bob.sync(DEADLINE_MS).unwrap();
        alice.sync(DEADLINE_MS).unwrap();
        let erase = alice.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!(erase.erased, 1, "{erase:?}");
        assert!(alice.attachments(row).unwrap()[0].erased_at.is_some());
        let keys: Vec<String> = alice
            .transparency_log(100, None, false)
            .unwrap()
            .into_iter()
            .map(|e| e.key)
            .collect();
        assert!(
            keys.iter().any(|k| k == "log.attachment_stored"),
            "{keys:?}"
        );
        assert!(
            keys.iter().any(|k| k == "log.attachment_erased"),
            "{keys:?}"
        );
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Spec partie C: an album of ten photos with a 4000-byte caption goes end
/// to end: one message, the ten references in album order with their
/// dimensions and BlurHash, ten byte-identical downloads, ten erasures.
#[tokio::test(flavor = "multi_thread")]
async fn album_of_ten_photos_with_caption() {
    // A 28-character BlurHash.
    const BLURHASH: &str = "LEHV6nWB2yk8pyo0adR*.7kCMdnj";
    let nodes = nodes_with(|_| {}).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob, fb, fa) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        // Incompressible, distinct per photo (xorshift64, one seed each).
        let mut files: Vec<Vec<u8>> = Vec::new();
        let mut items = Vec::new();
        for n in 0..10usize {
            let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ ((n as u64 + 1) << 32);
            let bytes: Vec<u8> = (0..300_000)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 24) as u8
                })
                .collect();
            let path = src.path().join(format!("photo{n}.jpg"));
            std::fs::write(&path, &bytes).unwrap();
            let mut it = item(&path, AttachmentKind::Photo, bytes.len());
            it.width = 2048;
            it.height = 1536;
            it.blurhash = Some(BLURHASH.into());
            items.push(it);
            files.push(bytes);
        }
        let caption = "é".repeat(2000);
        assert_eq!(caption.len(), 4000);

        let (row, _) = send_and_deliver(&alice, &bob, &fb, items, &caption);
        assert_eq!(alice.attachments(row).unwrap().len(), 10);

        let got = last_received(&bob, &fa);
        assert_eq!(
            bob.messages_with(fa.clone())
                .unwrap()
                .iter()
                .filter(|m| !m.outgoing)
                .count(),
            1,
            "one message for the whole album"
        );
        assert_eq!(got.body, caption);
        assert_eq!(got.attachments.len(), 10);
        for (n, a) in got.attachments.iter().enumerate() {
            assert_eq!(usize::from(a.index), n, "album order");
            assert_eq!(a.phase, AttachmentPhase::ToDownload);
            assert_eq!(a.kind, Some(AttachmentKind::Photo));
            assert_eq!((a.width, a.height), (2048, 1536));
            assert_eq!(a.blurhash.as_deref(), Some(BLURHASH));
            assert_eq!(a.size, 300_000);
        }

        let down = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!((down.downloaded, down.failed), (10, 0), "{down:?}");
        let ready = bob.attachments(got.id).unwrap();
        assert_eq!(ready.len(), 10);
        for (n, a) in ready.iter().enumerate() {
            assert_eq!(a.phase, AttachmentPhase::Ready, "photo {n}");
            let file = a.path.clone().expect("the downloaded file");
            assert!(std::fs::read(file).unwrap() == files[n], "photo {n}");
        }

        bob.sync(DEADLINE_MS).unwrap();
        alice.sync(DEADLINE_MS).unwrap();
        let erase = alice.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!(erase.erased, 10, "{erase:?}");
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Spec, automatic download: a video on cellular waits for a touch.
#[tokio::test(flavor = "multi_thread")]
async fn video_on_cellular_waits_for_tap() {
    let nodes = nodes_with(|_| {}).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob, fb, fa) = parties(&da, &db, &node);
        bob.set_network(NetworkKind::Cellular);
        let src = tempfile::tempdir().unwrap();
        let (path, bytes) = prepared(src.path(), "clip.mp4", 200_000, 2);
        send_and_deliver(
            &alice,
            &bob,
            &fb,
            vec![item(&path, AttachmentKind::Video, bytes.len())],
            "",
        );
        let got = last_received(&bob, &fa);
        assert_eq!(got.attachments[0].phase, AttachmentPhase::ToDownload);
        assert!(!got.attachments[0].auto);
        let idle = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!(idle.downloaded, 0, "{idle:?}");
        assert_eq!(
            bob.attachments(got.id).unwrap()[0].phase,
            AttachmentPhase::ToDownload
        );

        bob.download_attachment(got.id, 0).unwrap();
        let down = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!(down.downloaded, 1, "{down:?}");
        let ready = bob.attachments(got.id).unwrap();
        assert_eq!(ready[0].phase, AttachmentPhase::Ready);
        assert!(std::fs::read(ready[0].path.clone().unwrap()).unwrap() == bytes);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Spec partie D: a video goes end to end; while it downloads, its file
/// shows as `head_path` once the first chunk is in (a poster frame's
/// bytes), then `path` once `Ready`.
#[tokio::test(flavor = "multi_thread")]
async fn video_end_to_end_with_early_head() {
    // A 28-character BlurHash.
    const BLURHASH: &str = "LEHV6nWB2yk8pyo0adR*.7kCMdnj";
    const CHUNK: usize = 4 << 20;
    // 1 MiB/s per chunk stream: chunks 0 and 1 come in parallel from the
    // two holders, chunk 2 after them, about 4 s with the head shown.
    let nodes = nodes_with(|spec| spec.chunk_rate = Some(1 << 20)).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob, fb, fa) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        // Incompressible (xorshift64).
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let bytes: Vec<u8> = (0..9 << 20)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        let path = src.path().join("clip.mp4");
        std::fs::write(&path, &bytes).unwrap();
        let mut it = item(&path, AttachmentKind::Video, bytes.len());
        it.width = 1280;
        it.height = 720;
        it.duration_ms = Some(62_000);
        it.blurhash = Some(BLURHASH.into());
        let row = alice
            .send_attachments(vec![fb.clone()], vec![it], String::new(), None, None)
            .unwrap()[0];
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(120), "never sealed");
            let up = alice.run_attachment_transfers(60_000).unwrap();
            assert_eq!(up.failed, 0, "{up:?}");
            if up.sealed == 1 {
                break;
            }
        }
        assert!(alice.sync(DEADLINE_MS).unwrap().network_up);

        bob.set_network(NetworkKind::Cellular);
        bob.sync(DEADLINE_MS).unwrap();
        let got = last_received(&bob, &fa);
        let shown = &got.attachments[0];
        assert_eq!(shown.phase, AttachmentPhase::ToDownload);
        assert_eq!(shown.kind, Some(AttachmentKind::Video));
        assert!(!shown.auto, "a video waits for Wi-Fi");
        assert_eq!(shown.head_path, None);

        bob.set_network(NetworkKind::Wifi);
        let runner = Arc::clone(&bob);
        let run = std::thread::spawn(move || runner.run_attachment_transfers(120_000));
        let mut heads = 0;
        let start = Instant::now();
        while !run.is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(120),
                "the download never ended"
            );
            match bob.attachments(got.id) {
                Ok(v) => {
                    if let Some(head) = &v[0].head_path {
                        assert_eq!(v[0].phase, AttachmentPhase::Downloading);
                        assert!(v[0].path.is_none());
                        let file = std::fs::read(head).unwrap();
                        assert!(file.len() >= CHUNK, "{} bytes", file.len());
                        assert!(file[..CHUNK] == bytes[..CHUNK], "the first chunk");
                        heads += 1;
                    }
                }
                // The run records a chunk at that moment.
                Err(BarkingError::Locked) => {}
                Err(e) => panic!("{e}"),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let down = run.join().unwrap().unwrap();
        assert_eq!((down.downloaded, down.failed), (1, 0), "{down:?}");
        assert!(heads > 0, "the head never showed while downloading");
        let ready = &bob.attachments(got.id).unwrap()[0];
        assert_eq!(ready.phase, AttachmentPhase::Ready);
        assert_eq!(ready.head_path, None);
        assert_eq!(ready.duration_ms, Some(62_000));
        assert_eq!((ready.width, ready.height), (1280, 720));
        assert_eq!(ready.blurhash.as_deref(), Some(BLURHASH));
        let file = ready.path.clone().expect("the downloaded file");
        assert!(std::fs::read(file).unwrap() == bytes);

        bob.sync(DEADLINE_MS).unwrap();
        alice.sync(DEADLINE_MS).unwrap();
        let erase = alice.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!(erase.erased, 1, "{erase:?}");
        assert!(alice.attachments(row).unwrap()[0].erased_at.is_some());
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// The progress of an upload running in the background shows in
/// `attachments`: growing, never above the size.
#[tokio::test(flavor = "multi_thread")]
async fn progress_counts_bytes() {
    // 4 MiB/s per chunk stream: a 4 MiB chunk takes a second.
    let nodes = nodes_with(|spec| spec.chunk_rate = Some(4 << 20)).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, _bob, fb, _) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        let len = 9 << 20;
        let (path, _) = prepared(src.path(), "long.mp4", len, 3);
        let row = alice
            .send_attachments(
                vec![fb],
                vec![item(&path, AttachmentKind::Video, len)],
                String::new(),
                None,
                None,
            )
            .unwrap()[0];
        let runner = Arc::clone(&alice);
        let run = std::thread::spawn(move || runner.run_attachment_transfers(60_000));
        let mut seen: Vec<u64> = vec![0];
        let start = Instant::now();
        while !run.is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the upload never ended"
            );
            match alice.attachments(row) {
                Ok(v) => {
                    let done = v[0].done_bytes;
                    assert!(done <= v[0].size, "{done} above {}", v[0].size);
                    if done > *seen.last().unwrap() {
                        seen.push(done);
                    }
                }
                // The run records a chunk at that moment.
                Err(BarkingError::Locked) => {}
                Err(e) => panic!("{e}"),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let up = run.join().unwrap().unwrap();
        assert_eq!((up.sealed, up.uploaded), (1, 1), "{up:?}");
        assert!(seen.len() >= 3, "progress seen: {seen:?}");
        assert_eq!(alice.attachments(row).unwrap()[0].done_bytes, len as u64);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Plan, "live byte progress": a photo is one chunk, yet its upload shows
/// bytes moving within it, not 0 then done.
#[tokio::test(flavor = "multi_thread")]
async fn single_chunk_progress_moves() {
    // 1 MiB/s per chunk stream: a 3 MiB chunk takes about 3 s.
    let nodes = nodes_with(|spec| spec.chunk_rate = Some(1 << 20)).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, _bob, fb, _) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        let len = 3 << 20;
        let (path, _) = prepared(src.path(), "photo.jpg", len, 5);
        let row = alice
            .send_attachments(
                vec![fb],
                vec![item(&path, AttachmentKind::Photo, len)],
                String::new(),
                None,
                None,
            )
            .unwrap()[0];
        let runner = Arc::clone(&alice);
        let run = std::thread::spawn(move || runner.run_attachment_transfers(60_000));
        let mut between = Vec::new();
        let mut last = 0;
        let start = Instant::now();
        while !run.is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the upload never ended"
            );
            match alice.attachments(row) {
                Ok(v) => {
                    let done = v[0].done_bytes;
                    assert!(done <= v[0].size, "{done} above {}", v[0].size);
                    assert!(done >= last, "{done} after {last}");
                    last = done;
                    if done > 0 && done < v[0].size {
                        between.push(done);
                    }
                }
                Err(BarkingError::Locked) => {}
                Err(e) => panic!("{e}"),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let up = run.join().unwrap().unwrap();
        assert_eq!((up.sealed, up.uploaded), (1, 1), "{up:?}");
        assert!(!between.is_empty(), "no progress within the chunk");
        assert_eq!(alice.attachments(row).unwrap()[0].done_bytes, len as u64);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Review Focus 5: `stop_attachment_transfers` ends a run within a piece:
/// it returns in under 2 s, nothing failed, the upload still `Uploading`;
/// the next run resumes it and seals the message.
#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_run_quickly_and_resumes() {
    // 4 MiB/s per chunk stream: the 9 MiB upload takes seconds.
    let nodes = nodes_with(|spec| spec.chunk_rate = Some(4 << 20)).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, _bob, fb, _) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        let len = 9 << 20;
        let (path, _) = prepared(src.path(), "long.mp4", len, 6);
        let row = alice
            .send_attachments(
                vec![fb],
                vec![item(&path, AttachmentKind::Video, len)],
                String::new(),
                None,
                None,
            )
            .unwrap()[0];
        let runner = Arc::clone(&alice);
        let run = std::thread::spawn(move || runner.run_attachment_transfers(60_000));
        let start = Instant::now();
        loop {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "no progress seen"
            );
            assert!(!run.is_finished(), "the run ended before any progress");
            if alice.attachments(row).is_ok_and(|v| v[0].done_bytes > 0) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let stopped = Instant::now();
        alice.stop_attachment_transfers();
        let up = run.join().unwrap().unwrap();
        assert!(
            stopped.elapsed() < Duration::from_secs(2),
            "stopped in {:?}",
            stopped.elapsed()
        );
        assert_eq!((up.failed, up.sealed, up.uploaded), (0, 0, 0), "{up:?}");
        let mine = alice.attachments(row).unwrap();
        assert_eq!(mine[0].phase, AttachmentPhase::Uploading);
        assert!(mine[0].done_bytes < len as u64);

        let again = alice.run_attachment_transfers(60_000).unwrap();
        assert_eq!(
            (again.sealed, again.uploaded, again.failed),
            (1, 1, 0),
            "{again:?}"
        );
        assert_eq!(
            alice.attachments(row).unwrap()[0].phase,
            AttachmentPhase::Sent
        );
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// A run that resumes an upload starts its progress from what the earlier
/// run recorded: chunk 0 already on its holders counts whole, and chunk 1
/// in flight shows on top of it. Without that, nothing between 5 and 8 MiB
/// could show (the run would count only its own chunks, under the
/// recorded figure).
#[tokio::test(flavor = "multi_thread")]
async fn resumed_upload_progress_starts_from_recorded() {
    // 4 MiB/s per chunk stream: each 4 MiB chunk takes about a second.
    let nodes = nodes_with(|spec| spec.chunk_rate = Some(4 << 20)).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, _bob, fb, _) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        const MIB: u64 = 1 << 20;
        let len = 9 << 20;
        let (path, _) = prepared(src.path(), "long.mp4", len, 7);
        let row = alice
            .send_attachments(
                vec![fb],
                vec![item(&path, AttachmentKind::Video, len)],
                String::new(),
                None,
                None,
            )
            .unwrap()[0];
        // First run, stopped once chunk 1 moves: its holders got their
        // answers for chunk 0, recorded before they send the next one.
        let runner = Arc::clone(&alice);
        let run = std::thread::spawn(move || runner.run_attachment_transfers(60_000));
        let start = Instant::now();
        while !alice
            .attachments(row)
            .is_ok_and(|v| v[0].done_bytes > 4 * MIB + (512 << 10))
        {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "chunk 0 never up"
            );
            assert!(!run.is_finished(), "the run ended early");
            std::thread::sleep(Duration::from_millis(10));
        }
        alice.stop_attachment_transfers();
        let up = run.join().unwrap().unwrap();
        assert_eq!((up.failed, up.sealed), (0, 0), "{up:?}");
        let recorded = alice.attachments(row).unwrap()[0].done_bytes;
        assert!((4 * MIB..len as u64).contains(&recorded), "{recorded}");

        // Second run: never under the recorded figure, growing, and chunk
        // 1's bytes show on top of chunk 0.
        let runner = Arc::clone(&alice);
        let run = std::thread::spawn(move || runner.run_attachment_transfers(60_000));
        let mut last = recorded;
        let mut over_chunk_0 = Vec::new();
        while !run.is_finished() {
            match alice.attachments(row) {
                Ok(v) => {
                    let done = v[0].done_bytes;
                    assert!(done >= last, "{done} after {last}");
                    last = done;
                    if done > 5 * MIB && done < 8 * MIB {
                        over_chunk_0.push(done);
                    }
                }
                Err(BarkingError::Locked) => {}
                Err(e) => panic!("{e}"),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let again = run.join().unwrap().unwrap();
        assert_eq!((again.sealed, again.failed), (1, 0), "{again:?}");
        assert!(
            !over_chunk_0.is_empty(),
            "chunk 1's bytes never showed on top of chunk 0"
        );
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// The automatic download table of the spec, for the app's own checks.
#[test]
fn auto_download_table_exported() {
    assert!(!attachment_auto_download(
        AttachmentKind::Video,
        1,
        NetworkKind::Cellular
    ));
    assert!(attachment_auto_download(
        AttachmentKind::Voice,
        1,
        NetworkKind::Constrained
    ));
    assert!(attachment_auto_download(
        AttachmentKind::Photo,
        1,
        NetworkKind::Cellular
    ));
    assert!(!attachment_auto_download(
        AttachmentKind::File,
        (10 << 20) + 1,
        NetworkKind::Wifi
    ));
}

/// A waveform is 32 bytes (64 values of 4 bits): anything else is the
/// app's mistake, nothing sent and the file left where it is.
#[test]
fn waveform_must_be_32_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let alice = device(&dir, 1, "Alice");
    let other = tempfile::tempdir().unwrap();
    let bob = Device::create(config(&other, 2), "bob-phone".into())
        .unwrap()
        .device;
    let fb = alice
        .add_contact_bytes(bob.contact_card_bytes().unwrap(), None)
        .unwrap();
    let src = tempfile::tempdir().unwrap();
    let (path, _) = prepared(src.path(), "voice.m4a", 1_000, 4);
    let mut voice = item(&path, AttachmentKind::Voice, 1_000);
    voice.waveform = Some(vec![1; 31]);
    assert!(matches!(
        alice.send_attachments(vec![fb], vec![voice], String::new(), None, None),
        Err(BarkingError::InvalidInput { .. })
    ));
    assert!(path.exists());
}

/// Previews (plan, "previews"): a received album gives its kind and count
/// for the app to word, the caption as its text; the chats list says the
/// same of a last message.
#[tokio::test(flavor = "multi_thread")]
async fn preview_in_new_message_and_chats() {
    let nodes = nodes_with(|_| {}).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob, fb, fa) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        let items = (0..3)
            .map(|i| {
                let (path, bytes) = prepared(src.path(), &format!("p{i}.jpg"), 20_000, i);
                item(&path, AttachmentKind::Photo, bytes.len())
            })
            .collect();
        let (_, s) = send_and_deliver(&alice, &bob, &fb, items, "trois photos");
        let three = Some(AttachmentPreview {
            kind: AttachmentKind::Photo,
            count: 3,
            mixed: false,
        });
        assert_eq!(s.new_messages.len(), 1, "{s:?}");
        assert_eq!(s.new_messages[0].text, "trois photos");
        assert_eq!(s.new_messages[0].attachments, three);
        let chats = bob.chat_summaries().unwrap();
        let chat = chats.iter().find(|c| c.contact.fingerprint == fa).unwrap();
        assert_eq!(chat.attachments, three);
        assert_eq!(chat.last.as_ref().unwrap().body, "trois photos");

        // Without a caption: no English word in the text, the app words it.
        let (path, bytes) = prepared(src.path(), "v.mp4", 20_000, 9);
        let (_, s) = send_and_deliver(
            &alice,
            &bob,
            &fb,
            vec![item(&path, AttachmentKind::Video, bytes.len())],
            "",
        );
        assert_eq!(s.new_messages.len(), 1, "{s:?}");
        assert_eq!(s.new_messages[0].text, "");
        assert_eq!(
            s.new_messages[0].attachments,
            Some(AttachmentPreview {
                kind: AttachmentKind::Video,
                count: 1,
                mixed: false,
            })
        );
        // A text has none.
        alice
            .send_text(fb.clone(), "salut".into(), None, None)
            .unwrap();
        alice.sync(DEADLINE_MS).unwrap();
        let s = bob.sync(DEADLINE_MS).unwrap();
        assert_eq!(s.new_messages[0].attachments, None);
        let chats = bob.chat_summaries().unwrap();
        let chat = chats.iter().find(|c| c.contact.fingerprint == fa).unwrap();
        assert_eq!(chat.attachments, None);
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Spec partie E: two voices go end to end and download by themselves even
/// in Low Data Mode (spec B); the first is unplayed until marked, then the
/// chain goes to the second. The sender's own voices are never unplayed.
#[tokio::test(flavor = "multi_thread")]
async fn voice_end_to_end_played_and_chained() {
    let nodes = nodes_with(|_| {}).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob, fb, fa) = parties(&da, &db, &node);
        let src = tempfile::tempdir().unwrap();
        // Incompressible (xorshift64), one seed per voice.
        let mut sent = Vec::new();
        for n in 0..2u64 {
            let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ ((n + 1) << 40);
            let bytes: Vec<u8> = (0..10 << 10)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 24) as u8
                })
                .collect();
            let path = src.path().join(format!("voice{n}.m4a"));
            std::fs::write(&path, &bytes).unwrap();
            let mut it = item(&path, AttachmentKind::Voice, bytes.len());
            it.width = 0;
            it.height = 0;
            it.duration_ms = Some(42_000);
            it.waveform = Some(vec![0x5a; 32]);
            let rows = alice
                .send_attachments(vec![fb.clone()], vec![it], String::new(), None, None)
                .unwrap();
            assert_eq!(rows.len(), 1);
            sent.push(rows[0]);
        }
        let up = alice.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!((up.sealed, up.failed), (2, 0), "{up:?}");
        assert!(alice.sync(DEADLINE_MS).unwrap().network_up);
        for row in &sent {
            assert!(
                !alice.attachments(*row).unwrap()[0].unplayed,
                "my own voice"
            );
        }

        bob.set_network(NetworkKind::Constrained);
        bob.sync(DEADLINE_MS).unwrap();
        let received: Vec<i64> = bob
            .messages_with(fa.clone())
            .unwrap()
            .into_iter()
            .filter(|m| !m.outgoing)
            .map(|m| m.id)
            .collect();
        assert_eq!(received.len(), 2);
        let (m1, m2) = (received[0], received[1]);
        let down = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!((down.downloaded, down.failed), (2, 0), "{down:?}");

        let first = &bob.attachments(m1).unwrap()[0];
        assert_eq!(first.kind, Some(AttachmentKind::Voice));
        assert_eq!(first.phase, AttachmentPhase::Ready);
        assert!(first.unplayed);
        assert_eq!(first.waveform, Some(vec![0x5a; 32]));
        assert_eq!(first.duration_ms, Some(42_000));

        assert_eq!(bob.next_unplayed_voice(fa.clone(), 0).unwrap(), Some(m1));
        assert!(bob.mark_voice_played(m1, 0).unwrap());
        assert!(!bob.attachments(m1).unwrap()[0].unplayed);
        assert!(!bob.mark_voice_played(m1, 0).unwrap(), "once");
        assert_eq!(bob.next_unplayed_voice(fa.clone(), m1).unwrap(), Some(m2));
        assert_eq!(bob.next_unplayed_voice(fa, m2).unwrap(), None);
        for row in &sent {
            assert!(!alice.attachments(*row).unwrap()[0].unplayed);
        }
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}

/// Plan partie F, Review Focus 5: files end to end, Bob on cellular. A
/// 2 MiB file downloads by itself and shows its cleaned name (never in the
/// previews); a 12 MiB one waits for a touch; a 0-byte one arrives whole;
/// in Low Data Mode a 2 MiB one waits.
#[tokio::test(flavor = "multi_thread")]
async fn file_end_to_end_names_and_policy() {
    const MIB: usize = 1 << 20;
    let nodes = nodes_with(|_| {}).await;
    let node = first_node(&nodes);
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    tokio::task::spawn_blocking(move || {
        let (alice, bob, fb, fa) = parties(&da, &db, &node);
        bob.set_network(NetworkKind::Cellular);
        let src = tempfile::tempdir().unwrap();
        let file = |name: &str, len: usize, seed: u8| {
            let (path, bytes) = prepared(src.path(), name, len, seed);
            let mut it = item(&path, AttachmentKind::File, len);
            it.file_name = Some(format!("{name}\u{202E} 2026.pdf"));
            (it, bytes)
        };

        // 2 MiB on cellular: downloads without a touch, its name cleaned.
        let (it, bytes) = file("Notes", 2 * MIB, 3);
        let (_, s) = send_and_deliver(&alice, &bob, &fb, vec![it], "");
        assert_eq!(s.new_messages.len(), 1, "{s:?}");
        assert!(!s.new_messages[0].text.contains("Notes"));
        let got = last_received(&bob, &fa);
        assert!(!got.body.contains("Notes"));
        let a = &got.attachments[0];
        assert_eq!(a.kind, Some(AttachmentKind::File));
        assert_eq!(a.file_name.as_deref(), Some("Notes 2026.pdf"));
        assert_eq!(a.mime, "application/pdf");
        assert!(a.auto, "a file of 2 MiB downloads by itself on cellular");
        let chats = bob.chat_summaries().unwrap();
        let chat = chats.iter().find(|c| c.contact.fingerprint == fa).unwrap();
        assert!(!chat.last.as_ref().unwrap().body.contains("Notes"));
        let down = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!((down.downloaded, down.failed), (1, 0), "{down:?}");
        let ready = bob.attachments(got.id).unwrap();
        assert_eq!(ready[0].phase, AttachmentPhase::Ready);
        assert_eq!(ready[0].file_name.as_deref(), Some("Notes 2026.pdf"));
        assert!(std::fs::read(ready[0].path.clone().unwrap()).unwrap() == bytes);

        // 12 MiB: waits for a touch, then downloads.
        let (it, bytes) = file("Big", 12 * MIB, 4);
        send_and_deliver(&alice, &bob, &fb, vec![it], "");
        let got = last_received(&bob, &fa);
        assert_eq!(got.attachments[0].phase, AttachmentPhase::ToDownload);
        assert!(!got.attachments[0].auto);
        let idle = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!(idle.downloaded, 0, "{idle:?}");
        assert_eq!(
            bob.attachments(got.id).unwrap()[0].phase,
            AttachmentPhase::ToDownload
        );
        bob.download_attachment(got.id, 0).unwrap();
        let down = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!((down.downloaded, down.failed), (1, 0), "{down:?}");
        let ready = bob.attachments(got.id).unwrap();
        assert_eq!(ready[0].phase, AttachmentPhase::Ready);
        assert!(std::fs::read(ready[0].path.clone().unwrap()).unwrap() == bytes);

        // 0 bytes: sent, and whole at Bob's.
        let (it, _) = file("Empty", 0, 5);
        send_and_deliver(&alice, &bob, &fb, vec![it], "");
        let got = last_received(&bob, &fa);
        assert_eq!(got.attachments[0].size, 0);
        let down = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!((down.downloaded, down.failed), (1, 0), "{down:?}");
        let ready = bob.attachments(got.id).unwrap();
        assert_eq!(ready[0].phase, AttachmentPhase::Ready);
        assert_eq!(ready[0].size, 0);
        assert!(
            std::fs::read(ready[0].path.clone().unwrap())
                .unwrap()
                .is_empty()
        );

        // Low Data Mode: 2 MiB waits.
        bob.set_network(NetworkKind::Constrained);
        let (it, _) = file("Low", 2 * MIB, 6);
        send_and_deliver(&alice, &bob, &fb, vec![it], "");
        let got = last_received(&bob, &fa);
        assert_eq!(got.attachments[0].phase, AttachmentPhase::ToDownload);
        assert!(!got.attachments[0].auto);
        let idle = bob.run_attachment_transfers(DEADLINE_MS).unwrap();
        assert_eq!(idle.downloaded, 0, "{idle:?}");
        assert_eq!(
            bob.attachments(got.id).unwrap()[0].phase,
            AttachmentPhase::ToDownload
        );
    })
    .await
    .unwrap();
    stop_all(nodes).await;
}
