//! `barking-push`: `run`, `seal-keygen`, `seal-public`, `keygen-node`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use barking_proto::push::SealKey;
use barking_proto::{NodeId, generate_node_key};
use barking_push::config::{self, RelayConfig};
use barking_push::{ApnsPusher, ConnLimits, RelayStats, bind, report_loop, serve};
use clap::{Parser, Subcommand};
use rand::Rng;
use tokio::sync::watch;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{Layer, registry};
use zeroize::Zeroizing;

#[derive(Parser)]
#[command(
    name = "barking-push",
    version,
    about = "Barking push relay: wakes iOS devices through APNs"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Runs the relay.
    Run {
        #[arg(long)]
        config: PathBuf,
    },
    /// Writes a new hybrid seal key file (`BKPS3` + 32-byte secret, mode
    /// 0600); prints its public key (hex), to be published for clients.
    SealKeygen {
        #[arg(long)]
        out: PathBuf,
    },
    /// Prints the public key (hex, 1216 bytes) of a seal key file.
    SealPublic {
        #[arg(long)]
        key: PathBuf,
    },
    /// Writes a new relay identity (node key format, mode 0600); prints the
    /// NodeId.
    KeygenNode {
        #[arg(long)]
        out: PathBuf,
    },
}

type BoxError = Box<dyn std::error::Error>;

/// Creates `path` as 0600, failing if it exists, and writes `data` to it.
/// A partial file is removed on failure.
fn create_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let res = f.write_all(data).and_then(|()| f.sync_all());
    if res.is_err() {
        let _ = fs::remove_file(path);
    }
    res
}

fn seal_keygen(out: &Path) -> Result<(), BoxError> {
    let mut file = Zeroizing::new(Vec::with_capacity(config::SEAL_KEY_MAGIC.len() + 32));
    file.extend_from_slice(config::SEAL_KEY_MAGIC);
    file.resize(config::SEAL_KEY_MAGIC.len() + 32, 0);
    rand::rng().fill_bytes(&mut file[config::SEAL_KEY_MAGIC.len()..]);
    create_private(out, &file)?;
    print_seal_public(&config::load_seal_key(out)?);
    Ok(())
}

fn seal_public(key: &Path) -> Result<(), BoxError> {
    print_seal_public(&config::load_seal_key(key)?);
    Ok(())
}

fn print_seal_public(key: &SealKey) {
    println!("{}", data_encoding::HEXLOWER.encode(key.public()));
}

/// Writes the key (base32 text, like `barking-node`'s node.key) to a
/// temporary 0600 file, then links it into place: an existing `out` is
/// never overwritten, and `out` never exists half-written.
fn keygen_node(out: &Path) -> Result<(), BoxError> {
    if fs::symlink_metadata(out).is_ok() {
        return Err(format!("{} already exists", out.display()).into());
    }
    let mut tmp = out.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if fs::symlink_metadata(&tmp).is_ok() {
        return Err(format!("{} already exists", tmp.display()).into());
    }
    eprintln!("Searching for an identity (20-bit puzzle, a few seconds)...");
    let key = generate_node_key(&mut rand::rng());
    let id = NodeId::from_public_key(&key.verifying_key());
    let text = Zeroizing::new(format!(
        "{}\n",
        data_encoding::BASE32_NOPAD.encode(&key.to_bytes())
    ));
    let res = create_private(&tmp, text.as_bytes()).and_then(|()| fs::hard_link(&tmp, out));
    let _ = fs::remove_file(&tmp);
    res?;
    println!("node id : {id}");
    Ok(())
}

fn init_logging() {
    let filter = Targets::new()
        .with_default(LevelFilter::OFF)
        .with_target("barking_push", LevelFilter::INFO)
        .with_target("barking_proto", LevelFilter::WARN)
        .with_target("quinn", LevelFilter::WARN)
        .with_target("quinn_proto", LevelFilter::WARN);
    registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .without_time()
                .with_filter(filter),
        )
        .init();
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    match (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) {
        (Ok(mut t), Ok(mut i)) => {
            tokio::select! { _ = t.recv() => {}, _ = i.recv() => {} }
        }
        // No signal handling possible: run until killed.
        _ => std::future::pending::<()>().await,
    }
}

fn run(config_path: &Path) -> Result<(), BoxError> {
    let cfg = RelayConfig::load(config_path)?;
    let node_key = config::load_node_key(&cfg.node_key_file)?;
    let keys = config::load_seal_keys(&cfg.seal_keys)?;
    let apns_key = config::load_apns_key(&cfg.apns.key_file)?;
    barking_push::apns::verify_trust_store()?;
    let pusher = Arc::new(ApnsPusher::new(&cfg.apns, apns_key)?);
    let id = NodeId::from_public_key(&node_key.verifying_key());
    let limits = ConnLimits {
        max_connections: cfg.max_connections,
        max_connections_per_ip: cfg.max_connections_per_ip,
    };
    let every = Duration::from_secs(cfg.log_interval_secs);
    let served = cfg.apns_environments.clone();

    init_logging();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let endpoints = bind(&cfg.listen, &node_key)?;
        let stats = Arc::new(RelayStats::default());
        let (stop_tx, stop_rx) = watch::channel(false);
        tracing::info!("relay {id} started");
        let reporter = tokio::spawn(report_loop(stats.clone(), every, stop_rx.clone()));
        let server = tokio::spawn(serve(
            endpoints, id, keys, pusher, stats, served, limits, stop_rx,
        ));
        shutdown_signal().await;
        let _ = stop_tx.send(true);
        let _ = server.await;
        let _ = reporter.await;
        tracing::info!("relay stopped");
        Ok::<(), BoxError>(())
    })
}

fn main() -> ExitCode {
    // Fixed message: a panic payload could contain an address or a token.
    std::panic::set_hook(Box::new(|_| {
        eprintln!("internal error: panic (details omitted)");
    }));
    let cli = Cli::parse();
    let r = match cli.cmd {
        Cmd::Run { config } => run(&config),
        Cmd::SealKeygen { out } => seal_keygen(&out),
        Cmd::SealPublic { key } => seal_public(&key),
        Cmd::KeygenNode { out } => keygen_node(&out),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod docs_tests {
    //! Concordance between the binary and its documentation.
    use clap::{Command, CommandFactory};

    use super::Cli;

    const LANGS: [&str; 2] = ["en", "fr"];
    const REFERENCE: &str = "server";

    fn doc(lang: &str, rel: &str) -> String {
        let path = format!("{}/../../docs/{lang}/{rel}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
    }

    /// Text under the heading line `### <path>`, up to the next `##` or `###` heading.
    fn section(text: &str, path: &str) -> Option<String> {
        let heading = format!("### {path}");
        let mut lines = text.lines().skip_while(|l| l.trim_end() != heading);
        lines.next()?;
        let body: Vec<&str> = lines
            .take_while(|l| !l.starts_with("## ") && !l.starts_with("### "))
            .collect();
        Some(body.join("\n"))
    }

    fn long_options(cmd: &Command, globals: bool) -> Vec<String> {
        cmd.get_arguments()
            .filter(|a| a.is_global_set() == globals)
            .filter_map(|a| a.get_long())
            .filter(|l| *l != "help" && *l != "version")
            .map(str::to_owned)
            .collect()
    }

    /// `--option` as a whole word: not a prefix of a longer option name.
    fn mentions(body: &str, option: &str) -> bool {
        let flag = format!("--{option}");
        body.match_indices(&flag).any(|(i, _)| {
            !body[i + flag.len()..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
    }

    /// Every documented command: the root (for its global options) and the leaves.
    fn commands(cmd: &Command, path: &str, out: &mut Vec<(String, Vec<String>)>, root: bool) {
        let subs: Vec<&Command> = cmd
            .get_subcommands()
            .filter(|c| c.get_name() != "help")
            .collect();
        if subs.is_empty() {
            out.push((path.to_owned(), long_options(cmd, false)));
            return;
        }
        if root {
            let globals = long_options(cmd, true);
            if !globals.is_empty() {
                out.push((path.to_owned(), globals));
            }
        }
        for sub in subs {
            commands(sub, &format!("{path} {}", sub.get_name()), out, false);
        }
    }

    fn all_commands() -> Vec<(String, Vec<String>)> {
        let mut cli = Cli::command();
        cli.build();
        let mut out = Vec::new();
        commands(&cli, cli.get_name(), &mut out, true);
        out
    }

    #[test]
    fn every_command_is_documented() {
        for lang in LANGS {
            let file = format!("{REFERENCE}/reference.md");
            let text = doc(lang, &file);
            for (path, _) in all_commands() {
                assert!(
                    section(&text, &path).is_some(),
                    "undocumented in docs/{lang}/{file}: {path}"
                );
            }
        }
    }

    #[test]
    fn every_option_is_documented() {
        for lang in LANGS {
            let file = format!("{REFERENCE}/reference.md");
            let text = doc(lang, &file);
            for (path, options) in all_commands() {
                let body = section(&text, &path).unwrap_or_default();
                for option in options {
                    assert!(
                        mentions(&body, &option),
                        "undocumented in docs/{lang}/{file}: {path} --{option}"
                    );
                }
            }
        }
    }

    /// Keys and tables of the example configuration, as `(table, key)`;
    /// a table alone is `(table, "")`. Commented keys count; prose does not.
    fn config_keys(example: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut table = String::new();
        for line in example.lines() {
            let rest = line.trim_start_matches('#').trim_start();
            if let Some(name) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                    table = name.to_owned();
                    out.push((table.clone(), String::new()));
                }
                continue;
            }
            let ident: String = rest
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            if !ident.is_empty() && rest[ident.len()..].trim_start().starts_with('=') {
                out.push((table.clone(), ident));
            }
        }
        out
    }

    #[test]
    fn every_config_key_is_documented() {
        let example = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/deploy/barking-push.toml.example"
        ))
        .expect("example configuration");
        let keys = config_keys(&example);
        assert!(
            !keys.is_empty(),
            "no key found in barking-push.toml.example"
        );
        for lang in LANGS {
            let file = "server/push.md";
            let text = doc(lang, file);
            for (table, key) in &keys {
                let heading = if table.is_empty() {
                    // Keys before any table, under a heading in the page's language.
                    if lang == "fr" {
                        "## Premier niveau"
                    } else {
                        "## Top level"
                    }
                    .to_owned()
                } else {
                    format!("[{table}]")
                };
                let body: Option<String> = {
                    let mut lines = text
                        .lines()
                        .skip_while(|l| !(l.starts_with("## ") && l.contains(&heading)));
                    lines.next().map(|_| {
                        lines
                            .take_while(|l| !l.starts_with("## "))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                };
                let name = if key.is_empty() {
                    format!("[{table}]")
                } else {
                    key.clone()
                };
                let found = body.is_some_and(|b| key.is_empty() || b.contains(&format!("`{key}`")));
                assert!(found, "undocumented in docs/{lang}/{file}: {name}");
            }
        }
    }
}
