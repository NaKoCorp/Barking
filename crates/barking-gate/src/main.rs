//! `barking-gate`: `init`, `seed-new`, `public`, `run`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use barking_core::admission::GateKey;
use barking_gate::keys::{AHEAD, write_private};
use barking_gate::seeds::Seeds;
use barking_gate::{Issuer, log_filter, refresh_loop, report_loop, server};
use barking_proto::admission::day_of;
use barking_proto::{NodeId, generate_node_key};
use clap::{Parser, Subcommand};
use ed25519_dalek::SigningKey;
use tokio::sync::watch;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{Layer, registry};
use zeroize::Zeroizing;

/// Where the site publishes the bulletin.
const DEFAULT_BULLETIN_URL: &str = "https://www.nakocorp.com/moderation/bulletin.json";

#[derive(Parser)]
#[command(
    name = "barking-gate",
    about = "Barking admission gate: issues blind-signed tokens through the nodes"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Creates the data directory: the seal key (`gate.key`) and the gate's
    /// identity (`node.key`), both 0600, and the first key seed if there is
    /// none (starting the day after the last key in `days/`, or today);
    /// existing files are kept. Prints what `public` prints. Not for a copy
    /// that will receive these files from another copy.
    Init {
        #[arg(long)]
        data: PathBuf,
        /// Host the nodes reach the gate at.
        #[arg(long)]
        host: String,
        #[arg(long, default_value_t = 4435)]
        port: u16,
        /// Tests only: the day taken for today.
        #[arg(long, hide = true)]
        today: Option<u32>,
    },
    /// Draws a new key seed into `seeds/<start>.key` and prints its start
    /// day. Copy the file to every gate copy well before that day.
    SeedNew {
        #[arg(long)]
        data: PathBuf,
        /// First day (days since the Unix epoch) the seed serves. Default:
        /// today + 15 if a seed exists; else the day after the last key in
        /// `days/`, or today if there is none.
        #[arg(long)]
        start: Option<u32>,
        /// Allow a start day that would replace a key already in use
        /// (today .. today + 13). A start of today or earlier is still
        /// refused while a seed starts after it: delete those first.
        #[arg(long)]
        now: bool,
        /// Tests only: the day taken for today.
        #[arg(long, hide = true)]
        today: Option<u32>,
    },
    /// Prints the bulletin's `gates` entry for this gate (JSON).
    Public {
        #[arg(long)]
        data: PathBuf,
        #[arg(long)]
        host: String,
        #[arg(long, default_value_t = 4435)]
        port: u16,
    },
    /// Runs the gate.
    Run {
        #[arg(long)]
        data: PathBuf,
        /// `host:port`, repeatable.
        #[arg(long, required = true)]
        listen: Vec<String>,
        #[arg(long, default_value = DEFAULT_BULLETIN_URL)]
        bulletin_url: String,
    },
}

type BoxError = Box<dyn std::error::Error>;

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn read_private(path: &Path) -> Result<Zeroizing<String>, BoxError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)?.permissions().mode();
    if mode & 0o077 != 0 {
        return Err(format!(
            "{} must not be readable by others (chmod 600)",
            path.display()
        )
        .into());
    }
    Ok(Zeroizing::new(fs::read_to_string(path)?))
}

fn load_seal(data: &Path) -> Result<GateKey, BoxError> {
    Ok(GateKey::from_secret_text(&read_private(
        &data.join("gate.key"),
    )?)?)
}

fn load_node_key(data: &Path) -> Result<SigningKey, BoxError> {
    let text = read_private(&data.join("node.key"))?;
    let seed = Zeroizing::new(data_encoding::BASE32_NOPAD.decode(text.trim().as_bytes())?);
    let seed: [u8; 32] = seed.as_slice().try_into().map_err(|_| "node key size")?;
    Ok(SigningKey::from_bytes(&seed))
}

fn init(data: &Path, today: u32) -> Result<(), BoxError> {
    fs::create_dir_all(data)?;
    let seal = data.join("gate.key");
    if !seal.exists() {
        let (_, secret) = GateKey::generate(&mut rand::rng());
        write_private(&seal, GateKey::secret_text(&secret).as_bytes())?;
    }
    let node = data.join("node.key");
    if !node.exists() {
        eprintln!("Searching for an identity (20-bit puzzle, a few seconds)...");
        let key = generate_node_key(&mut rand::rng());
        let text = Zeroizing::new(format!(
            "{}\n",
            data_encoding::BASE32_NOPAD.encode(&key.to_bytes())
        ));
        write_private(&node, text.as_bytes())?;
    }
    let seeds_dir = data.join("seeds");
    let seeds = Seeds::open(&seeds_dir)?;
    if seeds.starts().is_empty() {
        let start = default_start(data, &seeds, today)?;
        Seeds::create(&seeds_dir, start, &mut rand::rng())?;
    }
    Ok(())
}

/// The start day of a new seed when none is given: today + 15 if a seed
/// exists (no key of the window changes); else the day after the last key
/// in `days/`, or today if there is none.
fn default_start(data: &Path, seeds: &Seeds, today: u32) -> Result<u32, BoxError> {
    if seeds.starts().is_empty() {
        Ok(last_disk_day(&data.join("days"))?.map_or(today, |d| d.saturating_add(1)))
    } else {
        Ok(today.saturating_add(15))
    }
}

/// The last day with a key file in `days/`, if any.
fn last_disk_day(days: &Path) -> Result<Option<u32>, BoxError> {
    let mut last = None;
    let Ok(entries) = fs::read_dir(days) else {
        return Ok(None);
    };
    for entry in entries {
        let name = entry?.file_name();
        let day = name
            .to_str()
            .and_then(|n| n.strip_suffix(".der"))
            .and_then(|n| n.parse::<u32>().ok());
        last = last.max(day);
    }
    Ok(last)
}

/// A failure with its own exit code.
struct Refused(u8, String);

impl From<BoxError> for Refused {
    fn from(e: BoxError) -> Refused {
        Refused(1, e.to_string())
    }
}

impl From<std::io::Error> for Refused {
    fn from(e: std::io::Error) -> Refused {
        Refused(1, e.to_string())
    }
}

fn seed_new(data: &Path, start: Option<u32>, now: bool, today: u32) -> Result<(), Refused> {
    let seeds_dir = data.join("seeds");
    let seeds = Seeds::open(&seeds_dir)?;
    let start = match start {
        Some(start) => start,
        None => default_start(data, &seeds, today)?,
    };
    if seeds.starts().contains(&start) {
        return Err(Refused(1, format!("a seed already starts on day {start}")));
    }
    // A seed starting today or earlier is an emergency rotation: a seed
    // that starts later was on the lost disk too, and would take over again
    // from its start day.
    let later: Vec<String> = seeds
        .starts()
        .into_iter()
        .filter(|s| *s > start)
        .map(|s| s.to_string())
        .collect();
    if start <= today && !later.is_empty() {
        return Err(Refused(
            2,
            format!(
                "seeds start after day {start} (days {}); delete them from every copy first",
                later.join(", ")
            ),
        ));
    }
    // A window day from `max(start, today)` on changes if an earlier seed
    // covers it (the new seed becomes the latest one not after it). A day
    // with a `days/` file counts too, though that file would win: kept
    // conservative. A day a later seed covers does not change, nor does a
    // day without a key.
    let last = today.saturating_add(AHEAD - 1);
    let replaces = start <= last
        && (start.max(today)..=last).any(|d| {
            data.join("days").join(format!("{d}.der")).exists()
                || seeds.entry_for(d).is_some_and(|(s, _, _)| s < start)
        });
    if !now && replaces {
        return Err(Refused(
            2,
            format!("day {start} would replace keys in use; pass --now to allow it"),
        ));
    }
    Seeds::create(&seeds_dir, start, &mut rand::rng())?;
    println!("{start}");
    Ok(())
}

fn public(data: &Path, host: &str, port: u16) -> Result<(), BoxError> {
    let seal = load_seal(data)?;
    let id = NodeId::from_public_key(&load_node_key(data)?.verifying_key());
    let entry = serde_json::json!({
        "id": id.to_string(), "host": host, "port": port,
        "seal": data_encoding::BASE64URL_NOPAD.encode(seal.public()),
    });
    println!("{}", serde_json::to_string_pretty(&entry)?);
    Ok(())
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

fn run(data: &Path, listen: &[String], url: String) -> Result<(), BoxError> {
    let _ = tracing::subscriber::set_global_default(
        registry().with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .without_time()
                .with_filter(log_filter()),
        ),
    );
    let seal = load_seal(data)?;
    let key = load_node_key(data)?;
    let node_id = NodeId::from_public_key(&key.verifying_key());
    let issuer = Arc::new(Issuer::new(seal, data, unix_now(), AHEAD)?);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let endpoints = server::bind(listen, &key)?;
        let (tx, rx) = watch::channel(false);
        tokio::spawn(refresh_loop(
            issuer.clone(),
            Some(url),
            barking_proto::bulletin::pinned_keys(),
            rx.clone(),
        ));
        tokio::spawn(report_loop(issuer.clone(), rx.clone()));
        tracing::info!("gate running");
        let serving = tokio::spawn(server::serve(endpoints, node_id, issuer, rx));
        shutdown_signal().await;
        let _ = tx.send(true);
        let _ = serving.await;
        Ok::<(), BoxError>(())
    })
}

fn main() -> ExitCode {
    match run_cmd(Cli::parse().cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Refused(code, msg)) => {
            eprintln!("error: {msg}");
            ExitCode::from(code)
        }
    }
}

fn run_cmd(cmd: Cmd) -> Result<(), Refused> {
    let today = |fixed: Option<u32>| fixed.unwrap_or_else(|| day_of(unix_now()));
    match cmd {
        Cmd::Init {
            data,
            host,
            port,
            today: fixed,
        } => init(&data, today(fixed)).and_then(|()| public(&data, &host, port)),
        Cmd::SeedNew {
            data,
            start,
            now,
            today: fixed,
        } => return seed_new(&data, start, now, today(fixed)),
        Cmd::Public { data, host, port } => public(&data, &host, port),
        Cmd::Run {
            data,
            listen,
            bulletin_url,
        } => run(&data, &listen, bulletin_url),
    }
    .map_err(Refused::from)
}
