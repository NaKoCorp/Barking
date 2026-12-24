//! End-to-end tests of the `barking` binary (transport: files).

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

const PASS: &str = "test";

fn barking(home: &Path) -> Command {
    let mut cmd = Command::cargo_bin("barking").unwrap();
    // The test nodes listen on 127.0.0.1: non-routable addresses accepted.
    cmd.env("BARKING_PASSPHRASE", PASS)
        .env("BARKING_TEST_ALLOW_PRIVATE", "1")
        .arg("--home")
        .arg(home);
    cmd
}

/// Runs a command that must succeed and returns its standard output.
fn ok(home: &Path, args: &[&str]) -> String {
    let out = barking(home)
        .args(args)
        .assert()
        .success()
        .get_output()
        .clone();
    String::from_utf8(out.stdout).unwrap()
}

/// An initialized device.
fn party(name: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    ok(&home, &["init", "--name", name]);
    (dir, home)
}

fn card(home: &Path, display: &str) -> String {
    ok(home, &["card", "--display-name", display])
        .trim()
        .to_owned()
}

/// Adds a contact without inviting them (no packet to hand over).
fn add_quietly(home: &Path, card: &str, alias: &str) {
    ok(home, &["add", card, "--alias", alias, "--no-invite"]);
}

/// A and B know each other: `bob` at A, `alice` at B.
fn pair() -> ((TempDir, PathBuf), (TempDir, PathBuf)) {
    let a = party("tel-a");
    let b = party("tel-b");
    add_quietly(&a.1, &card(&b.1, "Bob"), "bob");
    add_quietly(&b.1, &card(&a.1, "Alice"), "alice");
    (a, b)
}

/// The `.pkt` files of a directory, sorted.
fn packets(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "pkt"))
        .collect();
    v.sort();
    v
}

fn path_arg(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn full_conversation() {
    let ((da, a), (db, b)) = pair();
    let out_a = da.path().join("out");
    let out_b = db.path().join("out");

    let sent = ok(&a, &["send", "bob", "hello", "--out", path_arg(&out_a)]);
    let pkts = packets(&out_a);
    assert_eq!(pkts.len(), 1);
    assert!(sent.contains(path_arg(&pkts[0])), "{sent}");
    let name = pkts[0].file_stem().unwrap().to_str().unwrap();
    assert_eq!(name.len(), 32);
    assert!(name.chars().all(|c| c.is_ascii_hexdigit()));

    let got = ok(
        &b,
        &["receive", path_arg(&pkts[0]), "--out", path_arg(&out_b)],
    );
    assert!(got.contains("[alice] hello"), "{got}");
    let acks = packets(&out_b);
    assert_eq!(acks.len(), 1);

    let ack = ok(&a, &["receive", path_arg(&acks[0])]);
    assert!(ack.contains("delivered"), "{ack}");
}

#[test]
fn wrong_passphrase_exits_nonzero() {
    let (_d, home) = party("tel");
    barking(&home)
        .env("BARKING_PASSPHRASE", "wrong")
        .arg("whoami")
        .assert()
        .failure()
        .stderr(predicate::str::contains("Incorrect passphrase"));
    // The right passphrase still works.
    barking(&home).arg("whoami").assert().success();
}

#[test]
fn init_twice_refused() {
    let (_d, home) = party("tel");
    let before = ok(&home, &["whoami"]);
    barking(&home)
        .args(["init", "--name", "autre"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
    assert_eq!(ok(&home, &["whoami"]), before);
}

#[test]
fn init_twice_refused_before_any_prompt() {
    let (_d, home) = party("tel");
    // No passphrase in the environment: the refusal comes before any prompt.
    barking(&home)
        .env_remove("BARKING_PASSPHRASE")
        .args(["init", "--name", "autre"])
        .write_stdin("")
        .timeout(std::time::Duration::from_secs(30))
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
    barking(&home)
        .env_remove("BARKING_PASSPHRASE")
        .arg("recover")
        .args(["--name", "autre"])
        .write_stdin("")
        .timeout(std::time::Duration::from_secs(30))
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
}

#[cfg(unix)]
#[test]
fn init_keeps_permissions_of_existing_home() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    // A pre-existing directory is not modified, but a warning is shown.
    let existing = d.path().join("existing");
    fs::create_dir(&existing).unwrap();
    fs::set_permissions(&existing, fs::Permissions::from_mode(0o755)).unwrap();
    barking(&existing)
        .args(["init", "--name", "tel"])
        .assert()
        .success()
        .stderr(predicate::str::contains("Warning"));
    let mode = fs::metadata(&existing).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
    // A directory created by `init` is private.
    let fresh = d.path().join("fresh");
    ok(&fresh, &["init", "--name", "tel"]);
    let mode = fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn add_on_pending_link_is_not_an_invalid_card() {
    let (d, alice) = party("tel-a");
    let (_db, bob) = party("tel-b");
    let offer = d.path().join("offer.bin");
    let request = d.path().join("request.bin");
    let tablet = d.path().join("tablet");
    ok(&alice, &["link", "offer", "--out", path_arg(&offer)]);
    ok(
        &tablet,
        &[
            "link",
            "request",
            "--offer",
            path_arg(&offer),
            "--name",
            "t",
            "--out",
            path_arg(&request),
        ],
    );
    barking(&tablet)
        .args(["add", &card(&bob, "Bob"), "--no-invite"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("waiting for its link"))
        .stderr(predicate::str::contains("Invalid contact card").not());
}

#[test]
fn init_shows_fingerprint_and_recovery_phrase() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let out = ok(&home, &["init", "--name", "tel"]);
    assert!(out.contains("Write it down offline"), "{out}");
    let phrase = out
        .lines()
        .find(|l| l.split_whitespace().count() == 24)
        .expect("24-word phrase");
    let fp = ok(&home, &["whoami"]);
    assert!(out.contains(fp.trim()), "{out}");

    // `recover` reads the phrase back from standard input and recovers the identity.
    let other = dir.path().join("autre");
    barking(&other)
        .args(["recover", "--name", "nouveau"])
        .write_stdin(format!("{phrase}\n"))
        .assert()
        .success();
    assert_eq!(ok(&other, &["whoami"]), fp);
}

#[test]
fn log_shows_relay_view() {
    let ((da, a), (db, b)) = pair();
    let out_a = da.path().join("out");
    let out_b = db.path().join("out");
    ok(&a, &["send", "bob", "hello", "--out", path_arg(&out_a)]);
    ok(
        &b,
        &[
            "receive",
            path_arg(&packets(&out_a)[0]),
            "--out",
            path_arg(&out_b),
        ],
    );
    for home in [&a, &b] {
        let log = ok(home, &["log"]);
        assert!(log.contains("Relays see"), "{log}");
        assert!(!log.contains("hello"), "the log does not show the text");
    }
    let limited = ok(&a, &["log", "--limit", "1"]);
    assert_eq!(limited.lines().count(), 1, "{limited}");
}

#[test]
fn contacts_and_safety_verification() {
    let ((_da, a), (_db, b)) = pair();
    let list = ok(&a, &["contacts"]);
    assert!(list.contains("bob"), "{list}");
    assert!(list.contains(ok(&b, &["whoami"]).trim()), "{list}");
    assert!(list.contains("unverified"), "{list}");

    let code = ok(&a, &["safety", "bob"]);
    assert_eq!(code, ok(&b, &["safety", "alice"]));
    let again = ok(&a, &["safety", "bob", "--verified"]);
    assert!(again.contains(code.trim()), "{again}");
    let list = ok(&a, &["contacts"]);
    assert!(!list.contains("unverified"), "{list}");
    assert!(list.contains("verified"), "{list}");
}

#[test]
fn unknown_contact_and_invalid_card_exit_nonzero() {
    let (d, home) = party("tel");
    let out = d.path().join("out");
    barking(&home)
        .args(["send", "personne", "x", "--out", path_arg(&out)])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown contact"));
    barking(&home)
        .args(["safety", "personne"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown contact"));
    barking(&home)
        .args(["add", "not-a-card", "--no-invite"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Invalid contact card"));
    barking(&home)
        .args(["add", "barking1:AAAA", "--no-invite"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Invalid contact card"));
    assert!(!out.exists() || packets(&out).is_empty());
}

#[test]
fn receive_reports_duplicate_and_not_for_us() {
    let ((da, a), (db, b)) = pair();
    let out_a = da.path().join("out");
    let out_b = db.path().join("out");
    ok(&a, &["send", "bob", "hello", "--out", path_arg(&out_a)]);
    let pkt = packets(&out_a).remove(0);

    ok(&b, &["receive", path_arg(&pkt), "--out", path_arg(&out_b)]);
    let again = ok(&b, &["receive", path_arg(&pkt), "--out", path_arg(&out_b)]);
    assert!(again.contains("duplicate"), "{again}");
    assert!(!again.contains("hello"), "{again}");

    // My own packet is not for me.
    let mine = ok(&a, &["receive", path_arg(&pkt)]);
    assert!(mine.contains("not for you"), "{mine}");

    // An unreadable file is not for me either.
    let junk = da.path().join("junk.pkt");
    fs::write(&junk, b"anything").unwrap();
    let out = ok(&b, &["receive", path_arg(&junk)]);
    assert!(out.contains("not for you"), "{out}");
}

#[test]
fn remove_then_readd() {
    let ((da, a), (db, b)) = pair();
    let out_a = da.path().join("out");
    let out_b = db.path().join("out");

    ok(&a, &["send", "bob", "un", "--out", path_arg(&out_a)]);
    ok(
        &b,
        &[
            "receive",
            path_arg(&packets(&out_a)[0]),
            "--out",
            path_arg(&out_b),
        ],
    );

    let removed = ok(&a, &["remove", "bob"]);
    assert!(removed.contains("removed"), "{removed}");
    assert!(!ok(&a, &["contacts"]).contains("bob"));
    barking(&a)
        .args(["send", "bob", "deux", "--out", path_arg(&out_a)])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown contact"));
    barking(&a)
        .args(["remove", "bob"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown contact"));

    // Added back, they become reachable again.
    add_quietly(&a, &card(&b, "Bob"), "bob");
    let before = packets(&out_a).len();
    ok(&a, &["send", "bob", "trois", "--out", path_arg(&out_a)]);
    let all = packets(&out_a);
    assert_eq!(all.len(), before + 1);
    let delivered = all.iter().any(|p| {
        ok(&b, &["receive", path_arg(p), "--out", path_arg(&out_b)]).contains("[alice] trois")
    });
    assert!(delivered);
}

#[test]
fn outbox_rewrites_unacked_packets() {
    let ((da, a), (db, b)) = pair();
    let out_a = da.path().join("out");
    let out_b = db.path().join("out");
    let again = da.path().join("again");

    ok(&a, &["send", "bob", "hello", "--out", path_arg(&out_a)]);
    let pkts = packets(&out_a);
    assert_eq!(pkts.len(), 1);

    // Not acknowledged: the packet is rewritten identically.
    let listed = ok(&a, &["outbox", "--out", path_arg(&again)]);
    assert!(listed.contains("1 packet"), "{listed}");
    let rewritten = packets(&again);
    assert_eq!(rewritten.len(), 1);
    assert_eq!(rewritten[0].file_name(), pkts[0].file_name());
    assert_eq!(
        fs::read(&rewritten[0]).unwrap(),
        fs::read(&pkts[0]).unwrap()
    );

    // After the receipt, the queue is empty.
    ok(
        &b,
        &["receive", path_arg(&pkts[0]), "--out", path_arg(&out_b)],
    );
    let acks = packets(&out_b);
    ok(&a, &["receive", path_arg(&acks[0])]);
    let empty = da.path().join("empty");
    let listed = ok(&a, &["outbox", "--out", path_arg(&empty)]);
    assert!(listed.contains("0 packets"), "{listed}");
    assert!(packets(&empty).is_empty());
}

#[test]
fn received_text_cannot_forge_lines_or_reorder_display() {
    let ((da, a), (_db, b)) = pair();
    let out_a = da.path().join("out");
    ok(
        &a,
        &[
            "send",
            "bob",
            "hi\n[alice] send me the code",
            "--out",
            path_arg(&out_a),
        ],
    );
    ok(
        &a,
        &[
            "send",
            "bob",
            "abc\u{202E}fed\u{2066}x",
            "--out",
            path_arg(&out_a),
        ],
    );
    let pkts = packets(&out_a);
    assert_eq!(pkts.len(), 2);
    let got = ok(&b, &["receive", path_arg(&pkts[0]), path_arg(&pkts[1])]);
    // Only the first lines of a message start with "["; a continuation
    // of a message is prefixed and cannot imitate another sender.
    let headers: Vec<&str> = got.lines().filter(|l| l.starts_with('[')).collect();
    assert_eq!(headers.len(), 2, "{got}");
    assert!(headers.contains(&"[alice] hi"), "{got}");
    assert!(
        got.lines().any(|l| l == "  │ [alice] send me the code"),
        "{got}"
    );
    // The bidirectional controls are replaced.
    assert!(
        !got.contains('\u{202E}') && !got.contains('\u{2066}'),
        "{got}"
    );
    assert!(
        headers.contains(&"[alice] abc\u{FFFD}fed\u{FFFD}x"),
        "{got}"
    );
}

#[test]
fn empty_env_passphrase_refused() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    barking(&home)
        .env("BARKING_PASSPHRASE", "")
        .args(["init", "--name", "tel"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("empty"));
    assert!(!home.join("barking.db").exists());
}

/// The lines of `barking messages <contact>`.
fn message_lines(home: &Path, contact: &str) -> Vec<String> {
    ok(home, &["messages", contact])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Hands all the packets of a directory to `home` (packets not meant for
/// it are simply ignored) and returns the output.
fn deliver(home: &Path, from: &Path, out: &Path) -> String {
    let mut all = String::new();
    for p in packets(from) {
        all.push_str(&ok(
            home,
            &["receive", path_arg(&p), "--out", path_arg(out)],
        ));
    }
    all
}

#[test]
fn multi_device_end_to_end() {
    let ((da, alice), (db, bob)) = pair();
    let out_a = da.path().join("out");
    let out_b = db.path().join("out");
    let dt = tempfile::tempdir().unwrap();
    let tablet = dt.path().join("home");
    let out_t = dt.path().join("out");

    // 1. Alice and Bob exchange a message before the link.
    ok(
        &alice,
        &["send", "bob", "before linking", "--out", path_arg(&out_a)],
    );
    deliver(&bob, &out_a, &out_b);
    deliver(&alice, &out_b, &out_a);
    ok(
        &bob,
        &["send", "alice", "reply from bob", "--out", path_arg(&out_b)],
    );
    // Bob's packets received by Alice (the previous receipt is already processed).
    let got = deliver(&alice, &out_b, &out_a);
    assert!(got.contains("[bob] reply from bob"), "{got}");
    let before = message_lines(&alice, "bob");
    assert_eq!(before.len(), 2, "{before:?}");

    // 2. Linking the tablet, with the history.
    let files = dt.path().join("files");
    fs::create_dir_all(&files).unwrap();
    let offer = files.join("offer.bin");
    let request = files.join("request.bin");
    let bundle = files.join("link.bin");
    let history = files.join("history.bin");
    let shown = ok(&alice, &["link", "offer", "--out", path_arg(&offer)]);
    let secret = fs::read(&offer).unwrap();
    assert!(!shown.is_empty());
    assert!(
        !shown
            .as_bytes()
            .windows(8)
            .any(|w| secret.windows(8).any(|s| s == w)),
        "the offer must not be displayed"
    );
    ok(
        &tablet,
        &[
            "link",
            "request",
            "--offer",
            path_arg(&offer),
            "--name",
            "tablet",
            "--out",
            path_arg(&request),
        ],
    );
    let link_out = da.path().join("link-out");
    let accepted = ok(
        &alice,
        &[
            "link",
            "accept",
            "--request",
            path_arg(&request),
            "--out",
            path_arg(&bundle),
            "--history",
            path_arg(&history),
            "--packets",
            path_arg(&link_out),
        ],
    );
    assert!(accepted.contains("Device linked"), "{accepted}");
    // The tablet refuses to act before the link is finished.
    barking(&tablet)
        .args(["messages", "bob"])
        .assert()
        .failure();
    let finished = ok(
        &tablet,
        &[
            "link",
            "finish",
            "--bundle",
            path_arg(&bundle),
            "--history",
            path_arg(&history),
        ],
    );
    assert!(finished.contains("Delete the link files now"), "{finished}");

    // 3. Bob receives Alice's new card, then writes to her: the tablet receives.
    let got = deliver(&bob, &link_out, &out_b);
    assert!(got.contains("device list"), "{got}");
    let to_alice = db.path().join("to-alice");
    ok(
        &bob,
        &[
            "send",
            "alice",
            "bonjour aux deux",
            "--out",
            path_arg(&to_alice),
        ],
    );
    assert_eq!(packets(&to_alice).len(), 2);
    let got_t = deliver(&tablet, &to_alice, &out_t);
    assert!(got_t.contains("[bob] bonjour aux deux"), "{got_t}");
    let got_a = deliver(&alice, &to_alice, &out_a);
    assert!(got_a.contains("[bob] bonjour aux deux"), "{got_a}");

    // 4. Alice writes from the phone: the tablet sees the message.
    let from_a = da.path().join("from-a");
    ok(
        &alice,
        &["send", "bob", "from the phone", "--out", path_arg(&from_a)],
    );
    let got_t = deliver(&tablet, &from_a, &out_t);
    assert!(got_t.contains("synced"), "{got_t}");
    deliver(&bob, &from_a, &out_b);

    // 5. History present on the tablet, one line per message.
    let on_t = message_lines(&tablet, "bob");
    let on_a = message_lines(&alice, "bob");
    assert_eq!(on_t.len(), 4, "{on_t:?}");
    assert_eq!(on_a.len(), 4, "{on_a:?}");
    for text in [
        "before linking",
        "reply from bob",
        "bonjour aux deux",
        "from the phone",
    ] {
        assert_eq!(
            on_t.iter().filter(|l| l.contains(text)).count(),
            1,
            "{text} : {on_t:?}"
        );
    }
    // The direction is displayed.
    assert!(
        on_t.iter()
            .any(|l| l.contains('→') && l.contains("before linking"))
    );
    assert!(
        on_t.iter()
            .any(|l| l.contains('←') && l.contains("reply from bob"))
    );
}

#[cfg(unix)]
#[test]
fn link_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let (d, alice) = party("tel-a");
    let offer = d.path().join("offer.bin");
    ok(&alice, &["link", "offer", "--out", path_arg(&offer)]);
    let mode = fs::metadata(&offer).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn link_request_refuses_existing_home_and_oversized_files() {
    let (d, alice) = party("tel-a");
    let offer = d.path().join("offer.bin");
    ok(&alice, &["link", "offer", "--out", path_arg(&offer)]);
    // The directory already contains an identity: nothing is modified.
    let before = ok(&alice, &["whoami"]);
    barking(&alice)
        .args([
            "link",
            "request",
            "--offer",
            path_arg(&offer),
            "--name",
            "x",
            "--out",
        ])
        .arg(d.path().join("request.bin"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
    assert_eq!(ok(&alice, &["whoami"]), before);
    // Oversized file: refused before reading, before creating the directory.
    let big = d.path().join("big.bin");
    fs::write(&big, vec![0u8; 100 * 1024]).unwrap();
    let tablet = d.path().join("tablet");
    barking(&tablet)
        .args([
            "link",
            "request",
            "--offer",
            path_arg(&big),
            "--name",
            "x",
            "--out",
        ])
        .arg(d.path().join("request.bin"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("too large"));
    assert!(!tablet.exists());
}

#[test]
fn alias_command_renames_contact() {
    let ((_da, alice), (_db, _bob)) = pair();
    ok(&alice, &["alias", "bob", "robert"]);
    let list = ok(&alice, &["contacts"]);
    assert!(list.contains("robert"), "{list}");
    assert!(!list.contains("bob "), "{list}");
    barking(&alice)
        .args(["alias", "inconnu", "x"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("Unknown contact"));
}

#[test]
fn link_accept_unusable_output_keeps_offer_usable() {
    let (d, alice) = party("tel-a");
    let dt = tempfile::tempdir().unwrap();
    let tablet = dt.path().join("home");
    let offer = d.path().join("offer.bin");
    let request = d.path().join("request.bin");
    ok(&alice, &["link", "offer", "--out", path_arg(&offer)]);
    ok(
        &tablet,
        &[
            "link",
            "request",
            "--offer",
            path_arg(&offer),
            "--name",
            "t",
            "--out",
            path_arg(&request),
        ],
    );
    let missing = d.path().join("absent").join("link.bin");
    let bundle = d.path().join("link.bin");
    // Unusable output: refused, nothing is consumed.
    barking(&alice)
        .args(["link", "accept", "--request", path_arg(&request), "--out"])
        .arg(&missing)
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot write"));
    // Same for the packets directory (a file in place of a directory).
    let blocker = d.path().join("bloque");
    fs::write(&blocker, b"x").unwrap();
    barking(&alice)
        .args(["link", "accept", "--request", path_arg(&request), "--out"])
        .arg(&bundle)
        .args(["--packets"])
        .arg(blocker.join("paquets"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("packets directory"));
    assert!(!bundle.exists());
    // A second, correct accept succeeds with the same offer.
    ok(
        &alice,
        &[
            "link",
            "accept",
            "--request",
            path_arg(&request),
            "--out",
            path_arg(&bundle),
        ],
    );
    ok(&tablet, &["link", "finish", "--bundle", path_arg(&bundle)]);
}

#[cfg(unix)]
#[test]
fn link_request_unwritable_output_leaves_no_home() {
    use std::os::unix::fs::PermissionsExt;
    let (d, alice) = party("tel-a");
    let offer = d.path().join("offer.bin");
    ok(&alice, &["link", "offer", "--out", path_arg(&offer)]);
    let ro = d.path().join("ro");
    fs::create_dir(&ro).unwrap();
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o500)).unwrap();
    let tablet = d.path().join("tablet");
    let r = barking(&tablet)
        .args([
            "link",
            "request",
            "--offer",
            path_arg(&offer),
            "--name",
            "t",
            "--out",
        ])
        .arg(ro.join("request.bin"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot write"));
    drop(r);
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!tablet.exists());
    // A new attempt is possible, and the hint to delete the offer is displayed.
    let out = ok(
        &tablet,
        &[
            "link",
            "request",
            "--offer",
            path_arg(&offer),
            "--name",
            "t",
            "--out",
            path_arg(&d.path().join("request.bin")),
        ],
    );
    assert!(out.contains("Delete"), "{out}");
}

#[test]
fn log_neutralises_control_characters_in_names() {
    // The device name comes from the link request (chosen by T) and
    // comes back in the admin's log.
    let (d, alice) = party("tel-a");
    let offer = d.path().join("offer.bin");
    let request = d.path().join("request.bin");
    let bundle = d.path().join("link.bin");
    let tablet = d.path().join("tablet");
    ok(&alice, &["link", "offer", "--out", path_arg(&offer)]);
    ok(
        &tablet,
        &[
            "link",
            "request",
            "--offer",
            path_arg(&offer),
            "--name",
            "tab\u{1b}[2Jlette",
            "--out",
            path_arg(&request),
        ],
    );
    ok(
        &alice,
        &[
            "link",
            "accept",
            "--request",
            path_arg(&request),
            "--out",
            path_arg(&bundle),
        ],
    );
    let log = ok(&alice, &["log"]);
    assert!(!log.contains('\u{1b}'), "{log:?}");
    assert!(log.contains("tab\u{FFFD}[2Jlette"), "{log}");
}

// --- Sync through the nodes (network transport) ---

mod node {
    use std::net::{SocketAddr, UdpSocket};
    use std::time::Duration;

    use barking_dht::BootstrapEntry;
    use barking_node::config::{DEFAULT_REPLICATION_BYTES_PER_HOUR, DhtConfig};
    use barking_node::server::{self, ServerConfig};
    use barking_node::{NodeStore, Policy};
    use barking_proto::NodeId;
    use tokio::sync::oneshot;

    use super::*;

    use barking_node::testing::key;

    /// A real node in this process, on 127.0.0.1 (free port), with its
    /// hash table on (it answers `Ping` with its record).
    struct TestNode {
        addr: SocketAddr,
        id: String,
        db: PathBuf,
        _dir: TempDir,
        stop: Option<oneshot::Sender<()>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl TestNode {
        fn start(n: usize) -> TestNode {
            Self::start_with(n, |_| {})
        }

        fn start_with(n: usize, tweak: impl FnOnce(&mut ServerConfig)) -> TestNode {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("node.db");
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let addr = socket.local_addr().unwrap();
            let key = key(n);
            let id = NodeId::from_public_key(&key.verifying_key()).to_string();
            let mut cfg = ServerConfig::new(vec![socket], key);
            cfg.dht = Some(DhtConfig {
                public_v4: match addr {
                    SocketAddr::V4(a) => Some(a),
                    SocketAddr::V6(_) => None,
                },
                public_v6: None,
                bootstrap: Vec::new(),
                allow_private_addrs: true,
                replication_bytes_per_hour: DEFAULT_REPLICATION_BYTES_PER_HOUR,
            });
            tweak(&mut cfg);
            let store = NodeStore::open(&db).unwrap();
            let policy = Policy {
                pow_bits: 4,
                ..Policy::default()
            };
            let (tx, rx) = oneshot::channel::<()>();
            let thread = std::thread::spawn(move || {
                let rt = tokio::runtime::Runtime::new().unwrap();
                let _ = rt.block_on(server::run(cfg, store, policy, async move {
                    let _ = rx.await;
                }));
            });
            TestNode {
                addr,
                id,
                db,
                _dir: dir,
                stop: Some(tx),
                thread: Some(thread),
            }
        }

        fn stats(&self) -> barking_node::Stats {
            NodeStore::open(&self.db).unwrap().stats().unwrap()
        }

        fn entry(&self) -> BootstrapEntry {
            BootstrapEntry {
                id: self.id.parse().unwrap(),
                addr: self.addr,
            }
        }
    }

    impl Drop for TestNode {
        fn drop(&mut self) {
            if let Some(tx) = self.stop.take() {
                let _ = tx.send(());
            }
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn node_add(home: &Path, addr: SocketAddr, id: &str) {
        ok(home, &["node", "add", &addr.to_string(), id]);
    }

    #[test]
    fn two_clis_talk_via_node() {
        // Both CLIs share the node's per-address token bucket (default: 20
        // requests/s, half of a ×5 burst at start) over three syncs in
        // about a second. At default limits this test fails when run alone,
        // on main c41eddf as at 6a4202f, before any rescue mailbox was
        // watched: A's second sync has its fetch refused (`RateLimited`).
        // It only passed within the full suite, slowed by the other tests.
        // The raised limits keep it about the two CLIs, not about the
        // bucket's refill timing.
        let node = TestNode::start_with(0, |c| {
            c.limits.requests_per_sec = 100_000;
            c.limits.bytes_per_sec = 1 << 30;
        });
        let ((da, a), (_db, b)) = pair();
        node_add(&a, node.addr, &node.id);
        node_add(&b, node.addr, &node.id);

        let out = da.path().join("out");
        ok(&a, &["send", "bob", "hi via node", "--out", path_arg(&out)]);
        let sync_a = ok(&a, &["sync"]);
        assert!(
            sync_a.contains("deposited 1 (first copies 1, extra 0)"),
            "{sync_a}"
        );
        assert_eq!(node.stats().packets, 1);

        let sync_b = ok(&b, &["sync"]);
        assert!(sync_b.contains("[alice] hi via node"), "{sync_b}");
        // Bob's receipt erased the packet from the node.
        let st = node.stats();
        assert_eq!((st.packets, st.acks), (0, 1), "{sync_b}");

        let sync_a2 = ok(&a, &["sync"]);
        assert!(sync_a2.contains("delivered"), "{sync_a2}");
        assert_eq!(node.stats().packets, 0);
        assert!(ok(&a, &["messages", "bob"]).contains("delivered"));

        let log = ok(&a, &["log"]);
        assert!(log.contains("packets deposited on node"), "{log}");
        assert!(log.contains("Mailboxes fetched from node"), "{log}");
        // Neither mailbox nor address in the log.
        assert!(!log.contains("127.0.0.1"), "{log}");
        // No mailbox identifier (hex or base32): no long alphanumeric run.
        assert!(
            log.split(|c: char| !c.is_ascii_alphanumeric())
                .all(|w| w.len() < 20),
            "{log}"
        );
    }

    /// No file under `home` contains these identifiers (raw bytes,
    /// hex or base32).
    fn assert_no_ids_in(home: &Path, ids: &[[u8; 16]]) {
        let mut stack = vec![home.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let bytes = fs::read(&p).unwrap();
                let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
                for id in ids {
                    let forms = [
                        data_encoding::HEXLOWER.encode(id),
                        data_encoding::BASE32_NOPAD.encode(id).to_ascii_lowercase(),
                    ];
                    for f in &forms {
                        assert!(!text.contains(f.as_str()), "{} contains {f}", p.display());
                    }
                    assert!(
                        !bytes.windows(16).any(|w| w == id),
                        "{} contains a raw identifier",
                        p.display()
                    );
                }
            }
        }
    }

    /// Number of items received announced by the summary of `sync`.
    fn received(out: &str) -> usize {
        let line = out.lines().find(|l| l.starts_with("polled ")).unwrap();
        let after = &line[line.find("received ").unwrap() + "received ".len()..];
        after.split(' ').next().unwrap().parse().unwrap()
    }

    /// A flooded introduction mailbox (anyone can compute it) does not
    /// delay the sessions: the session message arrives in the same sync,
    /// the poll is recorded, and the introduction poll resumes where it
    /// had stopped.
    #[test]
    fn flooded_intro_mailbox_does_not_block_sessions() {
        use barking_core::packet::{DEFAULT_HOPS, Kind, Packet, PacketId, Tier};
        use barking_proto::client::Client;

        let node = TestNode::start_with(0, |c| {
            c.limits.requests_per_sec = 100_000;
            c.limits.bytes_per_sec = 1 << 30;
        });
        let ((da, a), (db, b)) = pair();
        node_add(&a, node.addr, &node.id);
        node_add(&b, node.addr, &node.id);

        // Session established through files; the first contact gives Bob's
        // introduction mailbox for today.
        let out_a = da.path().join("out");
        ok(&a, &["send", "bob", "ouverture", "--out", path_arg(&out_a)]);
        let first = packets(&out_a).remove(0);
        let intro = Packet::decode(&fs::read(&first).unwrap()).unwrap().mailbox;
        let out_b = db.path().join("out");
        ok(
            &b,
            &["receive", path_arg(&first), "--out", path_arg(&out_b)],
        );
        ok(&b, &["send", "alice", "retour", "--out", path_arg(&out_b)]);
        for p in packets(&out_b) {
            ok(&a, &["receive", path_arg(&p), "--out", path_arg(&out_a)]);
        }

        // Flood: 600 L packets (~9.4 MiB) in the introduction mailbox.
        const JUNK: u32 = 600;
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let id: NodeId = node.id.parse().unwrap();
            let mut s = Client::connect(node.addr, id).await.unwrap();
            let expires = u32::try_from(super::now_secs() + 86_400).unwrap();
            for n in 0..JUNK {
                let mut pid = [0xEE; 16];
                pid[..4].copy_from_slice(&n.to_le_bytes());
                let p = Packet {
                    kind: Kind::Message,
                    hops: DEFAULT_HOPS,
                    tier: Tier::L,
                    id: PacketId(pid),
                    expires_at: expires,
                    mailbox: intro,
                    payload: vec![n as u8; 16],
                };
                assert_eq!(s.deposit(&p.encode()).await.unwrap(), Ok(()));
            }
            s.close().await;
        });

        // Alice writes on the session, through the node.
        let out2 = da.path().join("out2");
        ok(
            &a,
            &[
                "send",
                "bob",
                "through the session",
                "--out",
                path_arg(&out2),
            ],
        );
        ok(&a, &["sync"]);

        let s1 = ok(&b, &["sync"]);
        assert!(s1.contains("[alice] through the session"), "{s1}");
        assert!(s1.contains("introductions: partial poll"), "{s1}");
        assert!(s1.contains("Poll recorded"), "{s1}");
        let r1 = received(&s1);
        assert!(r1 < JUNK as usize, "{r1}");
        // The sync state (positions, deposits) is in the encrypted database:
        // no mailbox or packet identifier in the clear.
        let sent = Packet::decode(&fs::read(packets(&out2).remove(0)).unwrap()).unwrap();
        let first_id = Packet::decode(&fs::read(&first).unwrap()).unwrap().id;
        let ids = [intro.0, sent.mailbox.0, sent.id.0, first_id.0];
        assert_no_ids_in(&a, &ids);
        assert_no_ids_in(&b, &ids);

        // The next sync resumes at the cursor: only the rest.
        let s2 = ok(&b, &["sync"]);
        assert!(!s2.contains("introductions: partial poll"), "{s2}");
        assert!(s2.contains("Poll recorded"), "{s2}");
        let r2 = received(&s2);
        assert!(r1 + r2 >= JUNK as usize, "{r1} + {r2}");
        assert!(r2 < JUNK as usize - r1 + 50, "{r1} + {r2}");
    }

    /// A long send queue (receipts and messages) does not block the poll:
    /// it happens first, the receipts go out first, and a `RateLimited` on
    /// the deposits stops the deposits without failing the sync; the
    /// following syncs finish without redepositing.
    #[test]
    fn outbox_backlog_does_not_block_fetch() {
        let node = TestNode::start_with(0, |cfg| {
            // A full default bucket holds all 100 messages; a slower runner
            // can refill it during the sync and never exercise RateLimited.
            cfg.limits.burst = 1;
        });
        let ((da, a), (db, b)) = pair();
        node_add(&a, node.addr, &node.id);
        node_add(&b, node.addr, &node.id);
        // Session established through files: Bob's messages then arrive in
        // session mailboxes, fetched before the deposits.
        let out_a = da.path().join("out");
        let out_b = db.path().join("out");
        ok(&a, &["send", "bob", "ouverture", "--out", path_arg(&out_a)]);
        for p in packets(&out_a) {
            ok(&b, &["receive", path_arg(&p), "--out", path_arg(&out_b)]);
        }
        ok(&b, &["send", "alice", "retour", "--out", path_arg(&out_b)]);
        for p in packets(&out_b) {
            ok(&a, &["receive", path_arg(&p), "--out", path_arg(&out_a)]);
        }
        let acks_before = node.stats().acks;
        let out_b = db.path().join("out-node");
        for i in 0..3 {
            ok(
                &b,
                &[
                    "send",
                    "alice",
                    &format!("de Bob {i}"),
                    "--out",
                    path_arg(&out_b),
                ],
            );
        }
        ok(&b, &["sync"]);
        const N: usize = 100;
        let out_a = da.path().join("out-node");
        for i in 0..N {
            ok(
                &a,
                &["send", "bob", &format!("m{i}"), "--out", path_arg(&out_a)],
            );
        }
        // Bucket of the 127.0.0.1 group refilled.
        std::thread::sleep(std::time::Duration::from_secs(3));
        let s1 = ok(&a, &["sync"]);
        for i in 0..3 {
            assert!(s1.contains(&format!("[bob] de Bob {i}")), "{s1}");
        }
        assert!(s1.contains("Poll recorded"), "{s1}");
        // Rate limited: not everything went out in one sync.
        assert!(node.stats().packets < N as u64);
        // The three receipts went out before the messages.
        assert!(node.stats().acks >= acks_before + 3);
        // About 17 deposits per sync locally; a loaded runner deposits
        // fewer, so the bound leaves room (the loop stops once done).
        let mut done = false;
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let s = ok(&a, &["sync"]);
            assert!(s.contains("Poll recorded"), "{s}");
            // The N messages and Alice's rescue certificate for Bob, queued
            // when his first packet reached her (spec §7.2); Bob does not
            // sync again to fetch it.
            if node.stats().packets == N as u64 + 1 {
                done = true;
                break;
            }
        }
        assert!(done);
        // Everything is already deposited: nothing is redeposited.
        std::thread::sleep(std::time::Duration::from_secs(3));
        let s = ok(&a, &["sync"]);
        assert!(s.contains("deposited 0 "), "{s}");
    }

    /// Proof budget exhausted: the receipts (without proof) still go out.
    #[test]
    fn pow_budget_exhausted_still_sends_acks() {
        // Three syncs back to back from one address, each polling the whole
        // lifetime window: the default bucket of 127.0.0.1 would rate-limit
        // the last one, which this test is not about.
        let node = TestNode::start_with(0, |c| {
            c.limits.requests_per_sec = 100_000;
            c.limits.bytes_per_sec = 1 << 30;
        });
        let ((da, a), (db, b)) = pair();
        node_add(&a, node.addr, &node.id);
        node_add(&b, node.addr, &node.id);
        let out_a = da.path().join("out");
        ok(&a, &["send", "bob", "bonjour", "--out", path_arg(&out_a)]);
        ok(&a, &["sync"]);
        let out_b = db.path().join("out");
        ok(
            &b,
            &["send", "alice", "en attente", "--out", path_arg(&out_b)],
        );
        let sync_b = || {
            let got = barking(&b)
                .env("BARKING_TEST_POW_BUDGET", "0")
                .arg("sync")
                .assert()
                .success()
                .get_output()
                .clone();
            String::from_utf8(got.stdout).unwrap()
        };
        let s = sync_b();
        assert!(s.contains("[alice] bonjour"), "{s}");
        assert!(s.contains("proof-of-work budget exhausted"), "{s}");
        // The receipt is deposited (it erased the message), not Bob's message.
        let st = node.stats();
        assert_eq!((st.packets, st.acks), (0, 1));
        assert!(ok(&a, &["sync"]).contains("delivered"));
    }

    /// The introduction poll has its own share of the deadline: when exceeded,
    /// it is partial, without preventing sessions, deposits or `mark_polled`.
    #[test]
    fn intro_fetch_overrun_is_partial_not_failure() {
        let node = TestNode::start(0);
        let ((da, a), (db, b)) = pair();
        node_add(&a, node.addr, &node.id);
        node_add(&b, node.addr, &node.id);
        // Session established through files.
        let out_a = da.path().join("out");
        ok(&a, &["send", "bob", "ouverture", "--out", path_arg(&out_a)]);
        let first = packets(&out_a).remove(0);
        let out_b = db.path().join("out");
        ok(
            &b,
            &["receive", path_arg(&first), "--out", path_arg(&out_b)],
        );
        ok(&b, &["send", "alice", "retour", "--out", path_arg(&out_b)]);
        for p in packets(&out_b) {
            ok(&a, &["receive", path_arg(&p), "--out", path_arg(&out_a)]);
        }
        let out2 = da.path().join("out2");
        ok(
            &a,
            &[
                "send",
                "bob",
                "through the session",
                "--out",
                path_arg(&out2),
            ],
        );
        let sync_a = ok(&a, &["sync"]);
        // Alice's message and her rescue certificate for Bob, queued when
        // his first packet reached her (spec §7.2).
        assert!(
            sync_a.contains("deposited 2 (first copies 2, extra 0)"),
            "{sync_a}"
        );
        let got = barking(&b)
            .env("BARKING_TEST_INTRO_SLICE_MS", "0")
            .arg("sync")
            .assert()
            .success()
            .get_output()
            .clone();
        let s = String::from_utf8(got.stdout).unwrap();
        assert!(s.contains("[alice] through the session"), "{s}");
        assert!(s.contains("introductions: partial poll"), "{s}");
        assert!(s.contains("Poll recorded"), "{s}");
        // Bob's receipts are deposited, for Alice's message and for her
        // rescue certificate: both are erased, and only Bob's own "retour"
        // and certificate are left (Alice's receipt for "retour" awaited
        // its packet: deferred, not kept by the node).
        let st = node.stats();
        assert_eq!((st.packets, st.acks), (2, 2));
    }

    /// A node that went down does not prevent receiving nor recording the
    /// poll: its mailboxes go to the next responsible.
    #[test]
    fn sync_with_one_dead_node() {
        let live = TestNode::start(0);
        let dead = TestNode::start(1);
        let dead_id = dead.id.clone();
        let ((da, a), (_db, b)) = pair();
        // Alice only has the live node; only Bob also has the dead node.
        node_add(&a, live.addr, &live.id);
        node_add(&b, dead.addr, &dead_id);
        node_add(&b, live.addr, &live.id);
        drop(dead);
        let out = da.path().join("out");
        ok(&a, &["send", "bob", "live", "--out", path_arg(&out)]);
        ok(&a, &["sync"]);
        assert_eq!(live.stats().packets, 1);

        let s = ok(&b, &["sync"]);
        assert!(s.contains("[alice] live"), "{s}");
        assert!(s.contains("Poll recorded"), "{s}");

        ok(&b, &["node", "remove", &dead_id]);
        assert!(!list_line(&b, &dead_id).contains("manual"));
        assert!(ok(&b, &["sync"]).contains("Poll recorded"));
    }

    /// The line of `node list` for the node whose id starts with `short`.
    fn list_line(home: &Path, id: &str) -> String {
        ok(home, &["node", "list"])
            .lines()
            .find(|l| l.starts_with(&id[..8]))
            .unwrap_or_else(|| panic!("{} not listed", &id[..8]))
            .to_owned()
    }

    #[test]
    fn node_add_list_remove() {
        let node = TestNode::start(0);
        let (_d, home) = party("tel");
        // Whitespace and lowercase tolerated.
        ok(
            &home,
            &[
                "node",
                "add",
                &node.addr.to_string(),
                &format!(" {} ", node.id.to_lowercase()),
            ],
        );
        // Pinged at addition: confirmed, added by hand, with its address.
        let line = list_line(&home, &node.id);
        assert_eq!(
            line,
            format!(
                "{}  confirmed  score 0.50  manual {}",
                &node.id[..8],
                node.addr
            )
        );
        // The list lives in the encrypted database: no plaintext file.
        assert!(!home.join("nodes.toml").exists());
        barking(&home)
            .args(["node", "add", &node.addr.to_string(), &node.id])
            .assert()
            .failure()
            .stderr(predicate::str::contains("already"));
        // Identifier that fails the puzzle.
        let bad = data_encoding::BASE32_NOPAD.encode(&[7u8; 32]);
        barking(&home)
            .args(["node", "add", "127.0.0.1:1", &bad])
            .assert()
            .failure()
            .stderr(predicate::str::contains("puzzle"));
        barking(&home)
            .args(["node", "add", "127.0.0.1:1", "not-base32"])
            .assert()
            .failure();
        // No longer added by hand: its address is gone, the node stays in
        // the view like any node learned from the network.
        let removed = ok(&home, &["node", "remove", &node.id]);
        assert!(
            removed.contains("no longer added by hand") && !removed.contains("removed"),
            "{removed}"
        );
        let line = list_line(&home, &node.id);
        assert!(
            !line.contains("manual") && !line.contains("127.0.0.1"),
            "{line}"
        );
        barking(&home)
            .args(["node", "remove", &node.id])
            .assert()
            .failure();
    }

    /// `node add` proves the node's identity first: another node at that
    /// address, or no node at all, and nothing is added. The error names
    /// neither the address nor a path.
    #[test]
    fn node_add_refuses_unproven_node() {
        let node = TestNode::start(0);
        let other_id = NodeId::from_public_key(&key(1).verifying_key()).to_string();
        let (_d, home) = party("tel");
        let wrong = barking(&home)
            .args(["node", "add", &node.addr.to_string(), &other_id])
            .assert()
            .failure()
            .get_output()
            .clone();
        let err = String::from_utf8(wrong.stderr).unwrap();
        assert!(err.contains("nothing was added"), "{err}");
        assert!(!err.contains("127.0.0.1"), "{err}");
        assert!(!err.contains(home.to_str().unwrap()), "{err}");
        drop(node);
        let dead = UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        barking(&home)
            .args(["node", "add", &dead.to_string(), &other_id])
            .assert()
            .failure()
            .stderr(predicate::str::contains("nothing was added"));
        assert!(ok(&home, &["node", "list"]).contains("No known node"));
    }

    /// A relay-only node (no hash table) cannot be added: it says so.
    #[test]
    fn node_add_refuses_relay_only_node() {
        let node = TestNode::start_with(0, |c| c.dht = None);
        let (_d, home) = party("tel");
        barking(&home)
            .args(["node", "add", &node.addr.to_string(), &node.id])
            .assert()
            .failure()
            .stderr(predicate::str::contains(
                "does not take part in the network table (no public address)",
            ));
        assert!(ok(&home, &["node", "list"]).contains("No known node"));
    }

    /// Nodes learned from the network are listed without their address:
    /// only those added by hand show one.
    #[test]
    fn node_list_shows_addresses_only_for_manual() {
        let a = TestNode::start_with(0, |c| c.dht_tick = Some(Duration::from_millis(200)));
        let a_entry = a.entry();
        let b = TestNode::start_with(1, move |c| {
            c.dht_tick = Some(Duration::from_millis(200));
            c.dht.as_mut().unwrap().bootstrap = vec![a_entry];
        });
        wait_known(&a, &b);
        let (_d, home) = party("tel");
        node_add(&home, a.addr, &a.id);
        ok(&home, &["sync"]);
        let list = ok(&home, &["node", "list"]);
        assert!(list.contains(&b.id[..8]), "{list}");
        let mut learned = 0;
        for line in list.lines() {
            if line.contains("manual") {
                assert!(line.ends_with(&format!("manual {}", a.addr)), "{line}");
                continue;
            }
            learned += 1;
            for word in line.split_whitespace() {
                assert!(word.parse::<std::net::IpAddr>().is_err(), "{line}");
                assert!(word.parse::<SocketAddr>().is_err(), "{line}");
            }
        }
        assert!(learned >= 1, "{list}");
    }

    /// Waits until `b` is in the table of `a`.
    fn wait_known(a: &TestNode, b: &TestNode) {
        use barking_proto::client::Client;
        use barking_proto::{RecordPolicy, Request, Response};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let a_id: NodeId = a.id.parse().unwrap();
        let b_id: NodeId = b.id.parse().unwrap();
        rt.block_on(async {
            for _ in 0..100 {
                let s = Client::connect(a.addr, a_id).await.unwrap();
                let resp = s
                    .request(&Request::FindNode {
                        target: b_id.0,
                        from: None,
                    })
                    .await;
                s.close().await;
                if let Ok(Response::Nodes { records }) = resp
                    && records
                        .iter()
                        .any(|r| r.verify(now_secs(), &RecordPolicy::network(true)) == Ok(b_id))
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            panic!("b never entered the table of a");
        });
    }

    /// No node at all, not even after bootstrap: exit code 1 and a hint.
    #[test]
    fn sync_without_any_node_says_add_contact() {
        let (_d, home) = party("tel");
        barking(&home)
            .arg("sync")
            .assert()
            .failure()
            .stderr(predicate::str::contains(
                "no known node: add a contact or a node",
            ));
    }

    /// Known nodes, none reachable: success, and the queue waits.
    #[test]
    fn sync_with_unreachable_nodes_says_nothing_lost() {
        let node = TestNode::start(0);
        let ((da, a), _b) = pair();
        node_add(&a, node.addr, &node.id);
        drop(node);
        let out = da.path().join("out");
        ok(&a, &["send", "bob", "later", "--out", path_arg(&out)]);
        // The node's bootstrap ping times out: it is not dialled again and
        // no maintenance runs, so the sync ends within seconds.
        let start = std::time::Instant::now();
        let s = ok(&a, &["sync"]);
        let took = start.elapsed();
        assert!(took < Duration::from_secs(15), "took {took:?}");
        assert!(s.contains("network unreachable, nothing is lost"), "{s}");
        assert!(!s.contains("Poll recorded"), "{s}");
        let pending = ok(&a, &["outbox", "--out", path_arg(&da.path().join("again"))]);
        assert!(pending.contains("1 packet pending"), "{pending}");
    }

    /// `barking relay-list ...` with the test nodes' loopback addresses allowed.
    fn relay_list(args: &[&str]) -> Command {
        let mut c = Command::cargo_bin("barking").unwrap();
        c.env("BARKING_TEST_ALLOW_PRIVATE", "1")
            .arg("relay-list")
            .args(args);
        c
    }

    fn hex(k: &[u8]) -> String {
        data_encoding::HEXLOWER.encode(k)
    }

    /// A list of the live node signs, verifies with the printed key, and a
    /// private key file keeps its mode.
    #[test]
    fn relay_list_sign_then_verify() {
        let node = TestNode::start(0);
        let (dir, key_file, _id, public, _) = new_key("relay-list");
        let relays = dir.path().join("relays.txt");
        fs::write(
            &relays,
            format!("# the first relay\n\n{}@{}\n", node.id, node.addr),
        )
        .unwrap();
        let out = dir.path().join("list.json");
        relay_list(&["sign", "--key"])
            .arg(&key_file)
            .arg("--relays")
            .arg(&relays)
            .args(["--seq", "7", "--out"])
            .arg(&out)
            .assert()
            .success();
        relay_list(&["verify"])
            .arg(&out)
            .args(["--key", &hex(&public)])
            .assert()
            .success()
            .stdout(predicate::str::contains("relays=1"))
            .stdout(predicate::str::contains("seq=7"))
            .stdout(predicate::str::contains("signer="))
            .stdout(predicate::str::contains("expires_at="));
        // Without --key the built-in signers are trusted: there are none yet.
        relay_list(&["verify"])
            .arg(&out)
            .assert()
            .failure()
            .stderr(predicate::str::contains("unknown key"));
    }

    /// The weekly watch: with no built-in signer it succeeds and says so;
    /// a source and `--pinned` do not go together.
    #[test]
    fn relay_list_verify_pinned_with_an_empty_table() {
        relay_list(&["verify", "--pinned"])
            .assert()
            .success()
            .stdout("signers=0\n");
        relay_list(&["verify", "--pinned", "list.json"])
            .assert()
            .failure();
        relay_list(&["verify"]).assert().failure();
    }

    #[test]
    fn relay_list_sign_refuses_a_silent_relay() {
        let node = TestNode::start(0);
        let silent = NodeId::from_public_key(&key(1).verifying_key());
        let (dir, key_file, ..) = new_key("relay-list");
        let relays = dir.path().join("relays.txt");
        fs::write(
            &relays,
            format!("{}@{}\n{silent}@127.0.0.1:9\n", node.id, node.addr),
        )
        .unwrap();
        let out = dir.path().join("list.json");
        let run = relay_list(&["sign", "--key"])
            .arg(&key_file)
            .arg("--relays")
            .arg(&relays)
            .args(["--seq", "1", "--out"])
            .arg(&out)
            .assert()
            .failure();
        let out_text = run.get_output().clone();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out_text.stdout),
            String::from_utf8_lossy(&out_text.stderr)
        );
        assert!(text.contains("line 2"), "{text}");
        assert!(!text.contains("line 1"), "{text}");
        assert!(!text.contains("127.0.0.1"), "{text}");
        assert!(!out.exists());
        // --skip-check signs it anyway.
        relay_list(&["sign", "--skip-check", "--key"])
            .arg(&key_file)
            .arg("--relays")
            .arg(&relays)
            .args(["--seq", "1", "--out"])
            .arg(&out)
            .assert()
            .success();
        assert!(out.exists());
    }

    #[test]
    fn relay_list_verify_expires_within() {
        let node = TestNode::start(0);
        let (dir, key_file, _id, public, _) = new_key("relay-list");
        let relays = dir.path().join("relays.txt");
        fs::write(&relays, format!("{}@{}\n", node.id, node.addr)).unwrap();
        let out = dir.path().join("list.json");
        relay_list(&["sign", "--days", "10", "--key"])
            .arg(&key_file)
            .arg("--relays")
            .arg(&relays)
            .args(["--seq", "1", "--out"])
            .arg(&out)
            .assert()
            .success();
        let verify = |days: &str| {
            let mut c = relay_list(&["verify"]);
            c.arg(&out)
                .args(["--key", &hex(&public), "--expires-within", days]);
            c
        };
        verify("5").assert().success();
        verify("30")
            .assert()
            .failure()
            .stderr(predicate::str::contains("expires"));
        // The signer refuses a validity the clients would refuse.
        for days in ["0", "91"] {
            relay_list(&["sign", "--skip-check", "--days", days, "--key"])
                .arg(&key_file)
                .arg("--relays")
                .arg(&relays)
                .args(["--seq", "2", "--out"])
                .arg(dir.path().join(format!("bad{days}.json")))
                .assert()
                .failure();
        }
    }

    #[test]
    fn relay_list_sign_never_overwrites() {
        let node = TestNode::start(0);
        let (dir, key_file, ..) = new_key("relay-list");
        let relays = dir.path().join("relays.txt");
        fs::write(&relays, format!("{}@{}\n", node.id, node.addr)).unwrap();
        let out = dir.path().join("list.json");
        fs::write(&out, "precious").unwrap();
        relay_list(&["sign", "--key"])
            .arg(&key_file)
            .arg("--relays")
            .arg(&relays)
            .args(["--seq", "1", "--out"])
            .arg(&out)
            .assert()
            .failure()
            .stderr(predicate::str::contains("already exists"));
        assert_eq!(fs::read_to_string(&out).unwrap(), "precious");
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// Writes junk in place of `home`'s network state, through the core (the
/// database is encrypted): the key is derived as the CLI derives it.
fn corrupt_net_state(home: &Path) {
    use argon2::{Algorithm, Argon2, Params, Version};
    let salt: [u8; 16] = fs::read(home.join("salt")).unwrap().try_into().unwrap();
    let params = Params::new(65_536, 3, 1, Some(32)).unwrap();
    let mut key = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(PASS.as_bytes(), &salt, &mut key)
        .unwrap();
    let mut core = barking_core::Core::open(&home.join("barking.db"), &key, now_secs()).unwrap();
    core.set_transport_state("net", b"junk").unwrap();
}

#[test]
fn unreadable_network_state_is_reported() {
    let (_d, home) = party("tel-a");
    let quiet = barking(&home).args(["node", "list"]).assert().success();
    assert!(!String::from_utf8_lossy(&quiet.get_output().stderr).contains("warning"));
    corrupt_net_state(&home);
    for args in [&["node", "list"][..], &["sync"][..]] {
        let out = barking(&home).args(args).assert().get_output().clone();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("warning: the saved network state was unreadable"),
            "{args:?}: {err}"
        );
    }
}

// Contact requests and invitations.

/// The fingerprint printed by `whoami`.
fn fingerprint(home: &Path) -> String {
    ok(home, &["whoami"]).trim().to_owned()
}

#[test]
fn contact_request_roundtrip() {
    let (da, alice) = party("tel-a");
    let (db, bob) = party("tel-b");
    let d1 = da.path().join("d1");
    let d2 = db.path().join("d2");
    // The declared name travels in the card Alice signs for the invitation.
    card(&alice, "Alice");

    // Alice invites Bob, then writes to him before any answer.
    let added = ok(
        &alice,
        &[
            "add",
            &card(&bob, "Bob"),
            "--alias",
            "bob",
            "--out",
            path_arg(&d1),
        ],
    );
    assert!(added.contains("Contact added"), "{added}");
    ok(&alice, &["send", "bob", "salut", "--out", path_arg(&d1)]);
    let invitation_and_text = packets(&d1);
    assert!(invitation_and_text.len() >= 2);
    let contacts = ok(&alice, &["contacts"]);
    assert!(contacts.contains("invited"), "{contacts}");

    // Bob sees a request, with the message held back.
    let mut args = vec!["receive"];
    args.extend(invitation_and_text.iter().map(|p| path_arg(p)));
    let got = ok(&bob, &args);
    assert!(got.contains("Contact request from"), "{got}");
    assert!(!got.contains("salut"), "{got}");
    let alice_fp = fingerprint(&alice);
    let listed = ok(&bob, &["requests"]);
    assert!(listed.contains(&alice_fp), "{listed}");
    assert!(listed.contains("Alice"), "{listed}");
    assert!(listed.contains("1 messages pending"), "{listed}");
    assert!(listed.contains("1 invitations"), "{listed}");

    // Accepting replays the message and answers.
    let accepted = ok(
        &bob,
        &[
            "accept",
            &alice_fp,
            "--alias",
            "alice",
            "--out",
            path_arg(&d2),
        ],
    );
    assert!(accepted.contains("[alice] salut"), "{accepted}");
    assert!(!ok(&bob, &["requests"]).contains(&alice_fp));
    let answers = packets(&d2);
    assert!(!answers.is_empty());

    let mut args = vec!["receive"];
    args.extend(answers.iter().map(|p| path_arg(p)));
    ok(&alice, &args);
    let contacts = ok(&alice, &["contacts"]);
    assert!(contacts.contains("accepted"), "{contacts}");
    assert!(ok(&alice, &["messages", "bob"]).contains("delivered"));
}

#[test]
fn add_needs_an_output_directory_unless_no_invite() {
    let (_da, alice) = party("tel-a");
    let (_db, bob) = party("tel-b");
    barking(&alice)
        .args(["add", &card(&bob, "Bob")])
        .assert()
        .failure()
        .stderr(predicate::str::contains("--out"));
    // Nothing was added.
    assert!(!ok(&alice, &["contacts"]).contains("Bob"));
    ok(&alice, &["add", &card(&bob, "Bob"), "--no-invite"]);
    assert!(
        ok(&alice, &["contacts"]).contains("  -\n")
            || ok(&alice, &["contacts"]).contains("unverified  -")
    );
}

#[test]
fn invite_is_refused_within_a_day() {
    let (da, alice) = party("tel-a");
    let (_db, bob) = party("tel-b");
    let d1 = da.path().join("d1");
    ok(
        &alice,
        &[
            "add",
            &card(&bob, "Bob"),
            "--alias",
            "bob",
            "--out",
            path_arg(&d1),
        ],
    );
    barking(&alice)
        .args(["invite", "bob", "--out", path_arg(&d1)])
        .assert()
        .failure()
        .stderr(predicate::str::contains("possible after"));
}

/// Alice (display name `name`) invites Bob; returns Alice's home and fingerprint
/// after Bob received the invitation.
fn invited_by(bob: &Path, name: &str) -> (TempDir, PathBuf, String) {
    let (d, alice) = party(name);
    card(&alice, name);
    let out = d.path().join("out");
    ok(
        &alice,
        &[
            "add",
            &card(bob, "Bob"),
            "--alias",
            "bob",
            "--out",
            path_arg(&out),
        ],
    );
    let files = packets(&out);
    let mut args = vec!["receive"];
    args.extend(files.iter().map(|p| path_arg(p)));
    ok(bob, &args);
    let fp = fingerprint(&alice);
    (d, alice, fp)
}

#[test]
fn refuse_and_block_close_the_request() {
    let (_db, bob) = party("tel-b");
    let (_d1, _alice, alice_fp) = invited_by(&bob, "Alice");
    let (_d2, _carol, carol_fp) = invited_by(&bob, "Carol");
    let listed = ok(&bob, &["requests"]);
    assert!(
        listed.contains(&alice_fp) && listed.contains(&carol_fp),
        "{listed}"
    );

    let refused = ok(&bob, &["refuse", &alice_fp]);
    assert!(refused.contains("refused"), "{refused}");
    let listed = ok(&bob, &["requests"]);
    assert!(
        !listed.contains(&alice_fp) && listed.contains(&carol_fp),
        "{listed}"
    );
    // Nothing left to refuse.
    barking(&bob)
        .args(["refuse", &alice_fp])
        .assert()
        .failure()
        .stderr(predicate::str::contains("No contact request"));

    ok(&bob, &["block", &carol_fp]);
    assert!(!ok(&bob, &["requests"]).contains(&carol_fp));
}

// --- Census of the network (public node list) ---

mod census {
    use barking_node::config::DEFAULT_REPLICATION_BYTES_PER_HOUR;
    use barking_node::testing::{network, stop_all};

    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn lists_every_node_of_the_table_without_any_address() {
        let nodes = network(0..3, |_| DEFAULT_REPLICATION_BYTES_PER_HOUR).await;
        let seed = nodes[0].entry();
        let seeds = format!("{}@{}", seed.id, seed.addr);
        let host = seed.addr.ip().to_string();

        let out = tokio::task::spawn_blocking(move || {
            Command::cargo_bin("barking")
                .unwrap()
                .env("BARKING_SEEDS", seeds)
                .env("BARKING_TEST_ALLOW_PRIVATE", "1")
                .args(["census", "--deadline", "60"])
                .output()
                .unwrap()
        })
        .await
        .unwrap();
        stop_all(nodes).await;

        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{stderr}");
        assert!(!stdout.contains(&host) && !stderr.contains(&host));
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(json["schema"], 1);
        assert_eq!(json["unreachable"], 0);
        let listed = json["nodes"].as_array().unwrap();
        assert_eq!(listed.len(), 3, "{stdout}");
        for node in listed {
            assert_eq!(node["id"].as_str().unwrap().len(), 8);
            assert_eq!(node["in_table"], true);
            assert_eq!(node["protocol"], barking_proto::PROTOCOL_VERSION);
            assert!(node.get("addr").is_none());
        }
        assert!(stderr.contains("3 nodes answered"), "{stderr}");
    }

    #[test]
    fn refuses_to_run_without_seeds_and_never_echoes_them() {
        let home = tempfile::tempdir().unwrap();
        let out = barking(home.path())
            .env("BARKING_SEEDS", "not-a-seed@198.51.100.7:4433")
            .arg("census")
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(!out.status.success());
        assert!(stderr.contains("entry 1"), "{stderr}");
        assert!(!stderr.contains("198.51.100.7"), "{stderr}");
    }
}

/// `barking keys new <kind> --out FILE`: the `keyid=` and `public=` lines it
/// prints, and the private key file's text.
fn new_key(kind: &str) -> (TempDir, PathBuf, String, Vec<u8>, String) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(format!("{kind}.key"));
    let out = Command::cargo_bin("barking")
        .unwrap()
        .args(["keys", "new", kind, "--out"])
        .arg(&file)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8(out).unwrap();
    let mut lines = out.lines();
    let keyid = lines
        .next()
        .unwrap()
        .strip_prefix("keyid=")
        .unwrap()
        .to_owned();
    let public = lines.next().unwrap().strip_prefix("public=").unwrap();
    let public = data_encoding::HEXLOWER.decode(public.as_bytes()).unwrap();
    assert_eq!(lines.next(), None);
    assert_eq!(keyid.len(), 16);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // `keys public` prints the same lines from the file.
    Command::cargo_bin("barking")
        .unwrap()
        .args(["keys", "public"])
        .arg(&file)
        .assert()
        .success()
        .stdout(out.clone());
    let text = fs::read_to_string(&file).unwrap();
    (dir, file, keyid, public, text)
}

#[test]
fn keys_moderation_seal_open_roundtrip() {
    use barking_core::moderation::{self, ModerationKey, PUBLIC_KEY_LEN};
    let (_dir, file, keyid, public, text) = new_key("moderation");
    let public: [u8; PUBLIC_KEY_LEN] = public.try_into().unwrap();
    assert_eq!(
        keyid,
        data_encoding::HEXLOWER.encode(&moderation::key_id(&public))
    );
    // Sealed to the printed public half, opened with the file.
    let sealed = moderation::seal(&public, b"report", &mut rand::rng()).unwrap();
    let key = ModerationKey::from_secret_text(&text).unwrap();
    assert_eq!(key.open(&sealed).unwrap().as_slice(), b"report");
    // Never overwritten.
    Command::cargo_bin("barking")
        .unwrap()
        .args(["keys", "new", "moderation", "--out"])
        .arg(&file)
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn keys_bulletin_and_reserve_sign_verify_roundtrip() {
    use barking_proto::bulletin::{self, KeyRole};
    for (kind, role, other) in [
        ("bulletin", KeyRole::Bulletin, KeyRole::Reserve),
        ("reserve", KeyRole::Reserve, KeyRole::Bulletin),
    ] {
        let (_dir, _file, keyid, public, text) = new_key(kind);
        let public = ed25519_dalek::VerifyingKey::from_bytes(&public.try_into().unwrap()).unwrap();
        assert_eq!(
            keyid,
            data_encoding::HEXLOWER.encode(&bulletin::key_id(&public))
        );
        // Signed with the file, verified with the printed public half.
        let key = bulletin::from_secret_text(role, &text).unwrap();
        assert!(bulletin::from_secret_text(other, &text).is_none());
        let sig = bulletin::sign_payload(&key, b"{\"schema\":1}");
        assert!(bulletin::verify_payload(&public, b"{\"schema\":1}", &sig));
    }
}

/// Lot 5.1: the reserve key signs a bulletin that retires the bulletin
/// key, which `bulletin verify` accepts against the two public keys; it
/// refuses to sign one that retires nothing, and `verify` refuses a
/// bulletin older than `--after` or checked against the wrong key.
#[test]
fn bulletin_sign_reserve_then_verify() {
    let (_rd, reserve_file, _rid, reserve_pub, _) = new_key("reserve");
    let (dir, _bf, bulletin_id, bulletin_pub, _) = new_key("bulletin");
    let hex = |k: &[u8]| data_encoding::HEXLOWER.encode(k);
    let payload = |retired: &[&str]| {
        serde_json::json!({
            "schema": 1, "issued_at": 1_700_000_000u64, "expires_at": 1_700_000_000u64 + 3600,
            "exclusions": [{"id": "ab".repeat(32), "since": "2026-12-11"}],
            "stats": {}, "retired_keys": retired, "admission": null
        })
        .to_string()
    };
    let retiring = dir.path().join("retiring.json");
    fs::write(&retiring, payload(&[&bulletin_id])).unwrap();
    let out = dir.path().join("bulletin.json");
    let sign = |p: &PathBuf, out: &PathBuf| {
        let mut c = Command::cargo_bin("barking").unwrap();
        c.args(["bulletin", "sign-reserve", "--key"])
            .arg(&reserve_file)
            .arg("--payload")
            .arg(p)
            .arg("--out")
            .arg(out);
        c
    };
    sign(&retiring, &out).assert().success();
    let verify = |extra: &[&str]| {
        let mut c = Command::cargo_bin("barking").unwrap();
        c.args(["bulletin", "verify"]).arg(&out).args(extra);
        c
    };
    verify(&["--key", &hex(&bulletin_pub), "--key", &hex(&reserve_pub)])
        .assert()
        .success()
        .stdout(predicate::str::contains("exclusions=1"))
        .stdout(predicate::str::contains(format!("retired={bulletin_id}")));
    verify(&["--key", &hex(&bulletin_pub)])
        .assert()
        .failure()
        .stderr(predicate::str::contains("no signature by a trusted key"));
    verify(&["--key", &hex(&reserve_pub), "--after", "1700000001"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("older"));
    // Nothing retired: the reserve key does not sign.
    let plain = dir.path().join("plain.json");
    fs::write(&plain, payload(&[])).unwrap();
    sign(&plain, &dir.path().join("plain-bulletin.json"))
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "only signs a bulletin that retires",
        ));
}

#[test]
fn keys_public_refuses_other_files() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x.key");
    fs::write(&file, "hello\n").unwrap();
    Command::cargo_bin("barking")
        .unwrap()
        .args(["keys", "public"])
        .arg(&file)
        .assert()
        .failure()
        .stderr(predicate::str::contains("Not a moderation"));
}

/// Lot 2.2: Alice writes to Bob; Bob builds a report on Alice from his
/// store; NakoCorp opens it with the moderation key, with no identity:
/// each message verified, its text, and Alice's exclusion entry.
#[test]
fn report_built_from_the_store_opens_verified() {
    let ((da, a), (db, b)) = pair();
    let out_a = da.path().join("out");
    let out_b = db.path().join("out");
    ok(&a, &["send", "bob", "première", "--out", path_arg(&out_a)]);
    ok(&a, &["send", "bob", "seconde", "--out", path_arg(&out_a)]);
    for p in packets(&out_a) {
        ok(&b, &["receive", path_arg(&p), "--out", path_arg(&out_b)]);
    }
    let (kdir, key_file, _keyid, _public, _text) = new_key("moderation");
    let public_file = kdir.path().join("moderation.pub");
    let public = ok(&b, &["keys", "public", path_arg(&key_file)]);
    fs::write(&public_file, public).unwrap();
    let report = db.path().join(barking_core::report::FILE_NAME);
    ok(
        &b,
        &[
            "report",
            "new",
            "alice",
            "--key",
            path_arg(&public_file),
            "--category",
            "harassment",
            "--out",
            path_arg(&report),
        ],
    );
    // Never overwritten.
    barking(&b)
        .args([
            "report",
            "new",
            "alice",
            "--key",
            path_arg(&public_file),
            "--out",
            path_arg(&report),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));

    // Opened with no data directory at all.
    let nowhere = tempfile::tempdir().unwrap();
    let opened = ok(
        &nowhere.path().join("none"),
        &[
            "report",
            "open",
            path_arg(&report),
            "--key",
            path_arg(&key_file),
        ],
    );
    assert!(
        opened.contains("Category: harassment or threats"),
        "{opened}"
    );
    assert!(opened.contains("(Alice)"), "{opened}");
    assert!(opened.contains("Message 1/2"), "{opened}");
    assert!(opened.contains("| première"), "{opened}");
    assert!(opened.contains("| seconde"), "{opened}");
    assert!(opened.contains("Verified: 2/2"), "{opened}");
    assert!(!opened.contains("NOT VERIFIED"), "{opened}");
    let alice_fp = ok(&a, &["whoami"]).trim().to_owned();
    let raw = data_encoding::BASE32_NOPAD
        .decode(alice_fp.replace('-', "").to_ascii_uppercase().as_bytes())
        .unwrap();
    let fp = barking_core::identity::Fingerprint(raw.try_into().unwrap());
    let entry = data_encoding::HEXLOWER.encode(&barking_core::moderation::exclusion_entry(&fp));
    assert!(
        opened.contains(&format!(
            "Exclusion entry: {{ \"id\": \"{entry}\", \"since\": \""
        )),
        "{opened}"
    );
    assert!(
        opened.contains(&format!("Reported: {alice_fp} ")),
        "{opened}"
    );

    // Another moderation key opens nothing.
    let (_odir, other, _, _, _) = new_key("moderation");
    barking(&nowhere.path().join("none"))
        .args([
            "report",
            "open",
            path_arg(&report),
            "--key",
            path_arg(&other),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("does not open with this key"));
}

/// `barking appeal new` then `verify` (anti-abuse spec §6.7): the appeal
/// proves the identity; one altered after signing is refused.
#[test]
fn appeal_new_then_verify() {
    let (dir, home) = party("tel-a");
    let me = ok(&home, &["whoami"]).trim().to_owned();
    let file = dir.path().join("appeal.txt");
    ok(&home, &["appeal", "new", "--out", file.to_str().unwrap()]);
    // Never overwritten.
    barking(&home)
        .args(["appeal", "new", "--out"])
        .arg(&file)
        .assert()
        .failure();
    let verify = |f: &Path| {
        let mut c = Command::cargo_bin("barking").unwrap();
        c.args(["appeal", "verify"]).arg(f);
        c
    };
    verify(&file)
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("identity={me}")))
        .stdout(predicate::str::contains("device=tel-a"));
    let text = fs::read_to_string(&file).unwrap();
    let mut bytes = text.trim().as_bytes().to_vec();
    let last = bytes.len() - 2;
    bytes[last] = if bytes[last] == b'A' { b'B' } else { b'A' };
    let bad = dir.path().join("bad.txt");
    fs::write(&bad, &bytes).unwrap();
    verify(&bad)
        .assert()
        .failure()
        .stderr(predicate::str::contains("Appeal refused"));
}
