//! `barking-gate init` and `seed-new`, run as the real binary. "Today" is
//! fixed to `T` with the hidden `--today` (no failure across a UTC
//! midnight), except in `init_creates_a_first_seed`, on the real clock.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use barking_core::admission::GateKey;
use barking_gate::Issuer;
use barking_gate::keys::AHEAD;
use barking_gate::seeds::Seeds;
use barking_proto::admission::{DaySecret, day_of};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn today() -> u32 {
    day_of(now())
}

/// The fixed "today" of these tests.
const T: u32 = 20_000;
const T_STR: &str = "20000";
/// A time on day `T`.
const T_NOW: u64 = T as u64 * 86_400 + 43_200;

fn gate(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_barking-gate"))
        .args(args)
        .output()
        .unwrap()
}

fn init(data: &Path) {
    let data = data.to_str().unwrap();
    let out = gate(&["init", "--data", data, "--host", "h", "--today", T_STR]);
    assert!(out.status.success(), "{out:?}");
}

fn seed_new(data: &Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "seed-new",
        "--data",
        data.to_str().unwrap(),
        "--today",
        T_STR,
    ];
    args.extend_from_slice(extra);
    gate(&args)
}

fn seed_files(data: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(data.join("seeds"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn write_disk_keys(days: &Path, range: std::ops::RangeInclusive<u32>) {
    fs::create_dir_all(days).unwrap();
    for day in range {
        let der = DaySecret::generate(day).unwrap().to_der().unwrap();
        fs::write(days.join(format!("{day}.der")), &*der).unwrap();
    }
}

fn printed_day(out: &Output) -> u32 {
    String::from_utf8(out.stdout.clone())
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn init_creates_a_first_seed() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_str().unwrap();
    let before = today();
    let out = gate(&["init", "--data", data, "--host", "h"]);
    assert!(out.status.success(), "{out:?}");
    let names = seed_files(dir.path());
    assert!(
        [before, today()]
            .iter()
            .any(|d| names == [format!("{d}.key")]),
        "{names:?}"
    );
}

#[test]
fn init_with_a_fixed_today() {
    let dir = tempfile::tempdir().unwrap();
    init(dir.path());
    assert_eq!(seed_files(dir.path()), [format!("{T}.key")]);
}

#[test]
fn seed_new_defaults_to_fifteen_days_ahead() {
    let dir = tempfile::tempdir().unwrap();
    init(dir.path());
    let out = seed_new(dir.path(), &[]);
    assert!(out.status.success(), "{out:?}");
    let start = T + 15;
    assert_eq!(printed_day(&out), start);
    assert!(dir.path().join(format!("seeds/{start}.key")).exists());
}

#[test]
fn seed_new_on_a_gate_without_seed_follows_the_disk_keys() {
    let dir = tempfile::tempdir().unwrap();
    let days = dir.path().join("days");
    fs::create_dir_all(&days).unwrap();
    write_disk_keys(&days, T..=T + 13);
    let out = seed_new(dir.path(), &[]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(printed_day(&out), T + 14);
    let seal = GateKey::from_secret(&[8; 32]);
    let issuer = Issuer::new(seal, dir.path(), T_NOW, AHEAD).unwrap();
    issuer.slide(T_NOW + 86_400).unwrap();
}

#[test]
fn seed_new_refuses_a_near_start_without_now() {
    let dir = tempfile::tempdir().unwrap();
    init(dir.path());
    let start = (T + 3).to_string();
    let out = seed_new(dir.path(), &["--start", &start]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(seed_files(dir.path()).len(), 1);
    let out = seed_new(dir.path(), &["--start", &start, "--now"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(seed_files(dir.path()).len(), 2);
}

#[test]
fn seed_new_refuses_an_existing_start() {
    let dir = tempfile::tempdir().unwrap();
    init(dir.path());
    let start = (T + 20).to_string();
    let path = dir.path().join(format!("seeds/{start}.key"));
    assert!(seed_new(dir.path(), &["--start", &start]).status.success());
    let first = fs::read(&path).unwrap();
    let out = seed_new(dir.path(), &["--start", &start]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(fs::read(&path).unwrap(), first);
}

#[test]
fn seed_new_refuses_a_past_start_without_now() {
    let dir = tempfile::tempdir().unwrap();
    Seeds::create(&dir.path().join("seeds"), T - 10, &mut rand::rng()).unwrap();
    let start = (T - 3).to_string();
    let out = seed_new(dir.path(), &["--start", &start]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(seed_files(dir.path()).len(), 1);
    let out = seed_new(dir.path(), &["--start", &start, "--now"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(seed_files(dir.path()).len(), 2);
}

#[test]
fn init_on_a_migrated_gate_starts_its_seed_after_the_disk_keys() {
    let dir = tempfile::tempdir().unwrap();
    let days = dir.path().join("days");
    fs::create_dir_all(&days).unwrap();
    write_disk_keys(&days, T..=T + 13);
    init(dir.path());
    assert_eq!(seed_files(dir.path()), [format!("{}.key", T + 14)]);
}

#[test]
fn an_emergency_seed_is_refused_while_a_later_seed_exists() {
    let dir = tempfile::tempdir().unwrap();
    let seeds = dir.path().join("seeds");
    let t = T;
    Seeds::create(&seeds, t - 10, &mut rand::rng()).unwrap();
    Seeds::create(&seeds, t + 15, &mut rand::rng()).unwrap();
    let start = t.to_string();
    let out = seed_new(dir.path(), &["--start", &start, "--now"]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains(&(t + 15).to_string()), "{err}");
    assert_eq!(seed_files(dir.path()).len(), 2);
    fs::remove_file(seeds.join(format!("{}.key", t + 15))).unwrap();
    let out = seed_new(dir.path(), &["--start", &start, "--now"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(printed_day(&out), t);
}

#[test]
fn seed_new_refuses_a_start_whose_days_an_earlier_seed_covers() {
    // Seeds T (init) and T + 10: a seed at T + 5 takes days T + 5 .. T + 9
    // from seed T.
    let dir = tempfile::tempdir().unwrap();
    init(dir.path());
    Seeds::create(&dir.path().join("seeds"), T + 10, &mut rand::rng()).unwrap();
    let start = (T + 5).to_string();
    let out = seed_new(dir.path(), &["--start", &start]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert_eq!(seed_files(dir.path()).len(), 2);
    let out = seed_new(dir.path(), &["--start", &start, "--now"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

#[test]
fn seed_new_allows_a_start_that_changes_no_key_in_use() {
    // Only a seed at T + 10: days T .. T + 9 have no key, and a seed at
    // T + 5 leaves T + 10 .. T + 13 to the later seed.
    let dir = tempfile::tempdir().unwrap();
    Seeds::create(&dir.path().join("seeds"), T + 10, &mut rand::rng()).unwrap();
    let out = seed_new(dir.path(), &["--start", &(T + 5).to_string()]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(printed_day(&out), T + 5);
    // Not so once seed T + 5 covers T + 5 .. T + 9: a seed at T + 7 is
    // refused.
    let out = seed_new(dir.path(), &["--start", &(T + 7).to_string()]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[test]
fn seed_new_refuses_a_past_start_over_disk_keys_without_now() {
    let dir = tempfile::tempdir().unwrap();
    write_disk_keys(&dir.path().join("days"), T..=T + 3);
    let start = (T - 3).to_string();
    let out = seed_new(dir.path(), &["--start", &start]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!dir.path().join("seeds").exists() || seed_files(dir.path()).is_empty());
    let out = seed_new(dir.path(), &["--start", &start, "--now"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(seed_files(dir.path()), [format!("{}.key", T - 3)]);
}
