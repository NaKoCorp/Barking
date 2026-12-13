//! `barking bulletin`: checks a moderation bulletin (spec §6.3), and signs
//! one by hand with the reserve key (spec §6.2). Needs no identity.
//!
//! `verify` reads a file or an `https://` URL and checks it against the
//! pinned keys, or the `--key` public keys given (hex, as `barking keys`
//! prints them). `sign-reserve` signs a payload that retires at least one
//! key, and nothing else: the reserve key never signs an ordinary bulletin.

use std::fs;
use std::io::Write;
use std::path::Path;

use barking_proto::bulletin::{self, KeyRole, Trust};
use barking_proto::bulletin_fetch;
use clap::Subcommand;
use data_encoding::HEXLOWER;
use ed25519_dalek::VerifyingKey;
use zeroize::Zeroizing;

use crate::{CliResult, fail, now};

#[derive(Subcommand)]
pub enum BulletinCommand {
    /// Checks a bulletin file or https URL and prints what it holds.
    Verify {
        #[arg(value_name = "FILE|URL")]
        source: String,
        /// A trusted public key (64 hex), instead of the pinned ones; repeatable.
        #[arg(long = "key", value_name = "HEX")]
        keys: Vec<String>,
        /// `issued_at` of the last accepted bulletin: an older one is refused.
        #[arg(long, value_name = "SECS")]
        after: Option<u64>,
    },
    /// Signs a payload that retires a key with the reserve key and writes
    /// the bulletin file (a new file).
    SignReserve {
        #[arg(long, value_name = "FILE")]
        key: std::path::PathBuf,
        #[arg(long, value_name = "FILE")]
        payload: std::path::PathBuf,
        #[arg(long, value_name = "FILE")]
        out: std::path::PathBuf,
    },
}

pub fn run(cmd: BulletinCommand) -> CliResult<()> {
    match cmd {
        BulletinCommand::Verify {
            source,
            keys,
            after,
        } => verify(&source, &keys, after),
        BulletinCommand::SignReserve { key, payload, out } => sign_reserve(&key, &payload, &out),
    }
}

fn verify(source: &str, keys: &[String], after: Option<u64>) -> CliResult<()> {
    let bytes = if source.starts_with("https://") || source.starts_with("http://") {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        match rt.block_on(bulletin_fetch::fetch(source)) {
            Ok(b) => b,
            Err(e) => return fail(format!("Bulletin not fetched: {e}")),
        }
    } else {
        fs::read(source)?
    };
    let trusted = if keys.is_empty() {
        bulletin::pinned_keys()
    } else {
        keys.iter()
            .map(|k| parse_public(k))
            .collect::<CliResult<_>>()?
    };
    let trust = Trust {
        keys: &trusted,
        retired: &[],
        last_issued_at: after,
    };
    let now = now();
    let b = match bulletin::verify(&bytes, trust, now) {
        Ok(b) => b,
        Err(e) => return fail(format!("Bulletin refused: {e}")),
    };
    println!("issued_at={}", b.issued_at);
    println!("expires_at={}", b.expires_at);
    println!("exclusions={}", b.exclusions.len());
    for id in &b.retired_keys {
        println!("retired={}", HEXLOWER.encode(id));
    }
    println!("stale={}", b.is_stale(now));
    Ok(())
}

fn sign_reserve(key: &Path, payload: &Path, out: &Path) -> CliResult<()> {
    let text = Zeroizing::new(fs::read_to_string(key)?);
    let Some(reserve) = bulletin::from_secret_text(KeyRole::Reserve, &text) else {
        return fail("Not a reserve key file");
    };
    let payload = fs::read(payload)?;
    match bulletin::payload_retires(&payload) {
        None => return fail("Payload malformed"),
        Some(r) if r.is_empty() => {
            return fail("The reserve key only signs a bulletin that retires a key");
        }
        Some(_) => {}
    }
    let file = bulletin::sign_file(&payload, &[&reserve]);
    // The result must pass the check every client runs.
    let trusted = [reserve.verifying_key()];
    let trust = Trust {
        keys: &trusted,
        retired: &[],
        last_issued_at: None,
    };
    if let Err(e) = bulletin::verify(&file, trust, now()) {
        return fail(format!("Bulletin refused: {e}"));
    }
    let mut f = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return fail(format!("{} already exists", out.display()));
        }
        Err(e) => return Err(e.into()),
    };
    f.write_all(&file)?;
    Ok(())
}

fn parse_public(hex: &str) -> CliResult<VerifyingKey> {
    let raw = HEXLOWER
        .decode(hex.trim().as_bytes())
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b).ok());
    match raw.and_then(|b| VerifyingKey::from_bytes(&b).ok()) {
        Some(k) => Ok(k),
        None => fail("Not an Ed25519 public key (64 hex)"),
    }
}
