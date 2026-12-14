//! `barking-gate`: `init`, `public`, `run`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use barking_core::admission::GateKey;
use barking_gate::keys::{AHEAD, write_private};
use barking_gate::{Issuer, log_filter, refresh_loop, report_loop, server};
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
    /// identity (`node.key`), both 0600; existing files are kept. Prints
    /// what `public` prints.
    Init {
        #[arg(long)]
        data: PathBuf,
        /// Host the nodes reach the gate at.
        #[arg(long)]
        host: String,
        #[arg(long, default_value_t = 7700)]
        port: u16,
    },
    /// Prints the bulletin's `gates` entry for this gate (JSON).
    Public {
        #[arg(long)]
        data: PathBuf,
        #[arg(long)]
        host: String,
        #[arg(long, default_value_t = 7700)]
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

fn init(data: &Path) -> Result<(), BoxError> {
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
    let issuer = Arc::new(Issuer::new(seal, &data.join("days"), unix_now(), AHEAD)?);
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
    let res = match Cli::parse().cmd {
        Cmd::Init { data, host, port } => init(&data).and_then(|()| public(&data, &host, port)),
        Cmd::Public { data, host, port } => public(&data, &host, port),
        Cmd::Run {
            data,
            listen,
            bulletin_url,
        } => run(&data, &listen, bulletin_url),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
