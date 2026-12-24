//! `barking relay-list`: signs the list of relays a client falls back on
//! when none of its relays answers, and checks one. Needs no identity.
//!
//! `sign` reads one `id@ip:port` per line (`#` starts a comment), pings
//! every relay and names, by line number and never by address, those that
//! do not answer: nothing is written unless `--skip-check`. The result must
//! pass the check every client runs before it is written, to a new file.
//! `verify` reads a file or an `https://` URL and trusts the public keys
//! given with `--key`, or the signers built into Barking. `verify --pinned`
//! checks, for each built-in signer, every URL of its table entry against
//! its own key (the weekly watch of `.github/workflows/relay-list.yml`).

use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use barking_net::{Dialer, QuicDialer};
use barking_proto::NodeId;
use barking_proto::bulletin::{self, KeyRole};
use barking_proto::bulletin_fetch;
use barking_proto::relay_list::{self, MAX_ENTRIES, MAX_LIST_BYTES, MAX_VALIDITY_SECS, RelayEntry};
use clap::Subcommand;
use data_encoding::HEXLOWER;
use ed25519_dalek::VerifyingKey;
use zeroize::Zeroizing;

use crate::{CliResult, fail, nodes, now};

const DAY: u64 = 86_400;

#[derive(Subcommand)]
pub enum RelayListCommand {
    /// Signs a list of relays with the relay list key and writes the list
    /// file (a new file).
    Sign {
        #[arg(long, value_name = "FILE")]
        key: PathBuf,
        /// One `id@ip:port` per line; `#` starts a comment.
        #[arg(long, value_name = "TXT")]
        relays: PathBuf,
        /// Number of the list: it only goes up.
        #[arg(long, value_name = "N")]
        seq: u64,
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
        /// Validity in days (1 to 90).
        #[arg(long, value_name = "DAYS", default_value_t = 90)]
        days: u64,
        /// Signs without asking each relay to prove it answers.
        #[arg(long)]
        skip_check: bool,
    },
    /// Checks a list file or https URL and prints what it holds.
    Verify {
        #[arg(value_name = "FILE|URL", required_unless_present = "pinned")]
        source: Option<String>,
        /// A trusted public key (64 hex), instead of the built-in signers; repeatable.
        #[arg(long = "key", value_name = "HEX", conflicts_with = "pinned")]
        keys: Vec<String>,
        /// Checks every URL of every built-in signer against that signer's
        /// key. Prints `signers=0` and succeeds when the table is empty.
        #[arg(long, conflicts_with = "source")]
        pinned: bool,
        /// Fails when the list expires within this many days.
        #[arg(long, value_name = "DAYS")]
        expires_within: Option<u64>,
    },
}

pub fn run(cmd: RelayListCommand) -> CliResult<()> {
    match cmd {
        RelayListCommand::Sign {
            key,
            relays,
            seq,
            out,
            days,
            skip_check,
        } => sign(&key, &relays, seq, &out, days, skip_check),
        RelayListCommand::Verify {
            source,
            keys,
            pinned,
            expires_within,
        } => match source {
            Some(source) => verify(&source, &keys, expires_within),
            None => {
                debug_assert!(pinned);
                verify_pinned(relay_list::SIGNERS, expires_within)
            }
        },
    }
}

fn sign(
    key: &Path,
    relays: &Path,
    seq: u64,
    out: &Path,
    days: u64,
    skip_check: bool,
) -> CliResult<()> {
    if days == 0 || days > MAX_VALIDITY_SECS / DAY {
        return fail(format!(
            "--days must be between 1 and {}",
            MAX_VALIDITY_SECS / DAY
        ));
    }
    let text = Zeroizing::new(fs::read_to_string(key)?);
    let Some(signer) = bulletin::from_secret_text(KeyRole::RelayList, &text) else {
        return fail("Not a relay list key file");
    };
    let entries = read_relays(&fs::read_to_string(relays)?)?;
    let issued_at = now();
    let file = relay_list::sign(
        &signer,
        seq,
        issued_at,
        issued_at + days * DAY,
        &entries.iter().map(|(_, e)| *e).collect::<Vec<_>>(),
    );
    // The result must pass the check every client runs.
    if let Err(e) = relay_list::verify(
        &file,
        &[signer.verifying_key()],
        None,
        issued_at,
        nodes::allow_private(),
    ) {
        return fail(format!("Relay list refused: {e}"));
    }
    if !skip_check {
        let silent = silent_lines(&entries)?;
        if !silent.is_empty() {
            let lines: Vec<String> = silent.iter().map(|n| format!("line {n}")).collect();
            return fail(format!(
                "No answer from the relay at {}: nothing was written (--skip-check signs anyway)",
                lines.join(", ")
            ));
        }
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

/// The entries of the text file, each with its line number.
fn read_relays(text: &str) -> CliResult<Vec<(usize, RelayEntry)>> {
    let mut entries = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let parsed = line.split_once('@').and_then(|(id, addr)| {
            Some(RelayEntry {
                id: id.trim().parse::<NodeId>().ok()?,
                addr: addr.trim().parse::<SocketAddr>().ok()?,
            })
        });
        let Some(entry) = parsed else {
            return fail(format!("Relay list: line {} is not id@ip:port", i + 1));
        };
        entries.push((i + 1, entry));
    }
    if entries.is_empty() || entries.len() > MAX_ENTRIES {
        return fail(format!("A relay list holds 1 to {MAX_ENTRIES} relays"));
    }
    Ok(entries)
}

/// The line numbers of the relays that did not prove their identity.
fn silent_lines(entries: &[(usize, RelayEntry)]) -> CliResult<Vec<usize>> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let silent = rt.block_on(async {
        let handles: Vec<_> = entries
            .iter()
            .map(|&(line, e)| {
                (
                    line,
                    tokio::spawn(async move { QuicDialer.ping(e.id, &[e.addr]).await.is_ok() }),
                )
            })
            .collect();
        let mut silent = Vec::new();
        for (line, h) in handles {
            if !h.await.unwrap_or(false) {
                silent.push(line);
            }
        }
        silent
    });
    rt.shutdown_timeout(std::time::Duration::from_secs(1));
    Ok(silent)
}

/// Fetches, then checks, every URL of every signer of the table. Every
/// URL is tried before the result is given.
fn verify_pinned(signers: &[relay_list::Signer], expires_within: Option<u64>) -> CliResult<()> {
    println!("signers={}", signers.len());
    let mut failed = 0usize;
    for signer in signers {
        let Ok(key) = VerifyingKey::from_bytes(&signer.key) else {
            eprintln!("{}: the pinned key is not valid", signer.name);
            failed += 1;
            continue;
        };
        for url in signer.urls {
            println!("url={url}");
            if let Err(e) = verify(url, &[HEXLOWER.encode(key.as_bytes())], expires_within) {
                eprintln!("{}: {}", signer.name, e.0);
                failed += 1;
            }
        }
    }
    if failed > 0 {
        return fail(format!("{failed} pinned list(s) failed the check"));
    }
    Ok(())
}

fn verify(source: &str, keys: &[String], expires_within: Option<u64>) -> CliResult<()> {
    let bytes = if source.starts_with("https://") || source.starts_with("http://") {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        match rt.block_on(bulletin_fetch::fetch_capped(source, MAX_LIST_BYTES)) {
            Ok(b) => b,
            Err(e) => return fail(format!("Relay list not fetched: {e}")),
        }
    } else {
        fs::read(source)?
    };
    let trusted: Vec<VerifyingKey> = if keys.is_empty() {
        relay_list::signer_keys()
    } else {
        keys.iter()
            .map(|k| crate::bulletin::parse_public(k))
            .collect::<CliResult<_>>()?
    };
    let now = now();
    let list = match relay_list::verify(&bytes, &trusted, None, now, nodes::allow_private()) {
        Ok(l) => l,
        Err(e) => return fail(format!("Relay list refused: {e}")),
    };
    println!("signer={}", HEXLOWER.encode(&list.signer));
    println!("seq={}", list.seq);
    println!("expires_at={}", list.expires_at);
    println!("relays={}", list.relays.len());
    if let Some(days) = expires_within
        && list.expires_at < now.saturating_add(days.saturating_mul(DAY))
    {
        return fail(format!("Relay list expires within {days} days"));
    }
    Ok(())
}
