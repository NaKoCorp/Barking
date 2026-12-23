//! `barking-agent`: `run`, `check`.

use std::process::ExitCode;

use barking_agent::{Host, Periods, checks, unix_now};
use barking_machine::Check;
use clap::{Parser, Subcommand};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{Layer, registry};

#[derive(Parser)]
#[command(
    name = "barking-agent",
    about = "Reports the state of a hosted Barking machine; obeys nothing"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Enrols the machine if needed, then reports every minute.
    Run {
        #[arg(long, default_value = "/etc/barking/agent.json")]
        config: String,
    },
    /// Prints the checks of the machine's lock (JSON); exits 1 on an alert.
    /// What could not be checked is on stderr.
    Check {
        /// Taken as `run` takes it, but not read: the checks need nothing
        /// from it.
        #[arg(long, default_value = "/etc/barking/agent.json")]
        config: String,
    },
}

type BoxError = Box<dyn std::error::Error>;

/// Text logs on stderr (no timestamp: journald handles it).
fn init_logs() {
    let filter = Targets::new().with_target("barking_agent", LevelFilter::INFO);
    let _ = tracing::subscriber::set_global_default(
        registry().with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .without_time()
                .with_filter(filter),
        ),
    );
}

fn run(config: &str) -> Result<ExitCode, BoxError> {
    if !cfg!(target_os = "linux") {
        return Err("Linux only".into());
    }
    init_logs();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    match runtime.block_on(barking_agent::run(
        Host::system(),
        config,
        Periods::default(),
    ))? {}
}

fn check() -> Result<ExitCode, BoxError> {
    init_logs();
    let checks = checks::checks(&Host::system(), unix_now());
    println!("{}", serde_json::to_string(&checks)?);
    let alert = [
        checks.no_ssh_server,
        checks.no_open_account,
        checks.ports_as_expected,
        checks.files_unchanged,
    ]
    .contains(&Check::Alert);
    Ok(ExitCode::from(u8::from(alert)))
}

fn main() -> ExitCode {
    let result = match Cli::parse().cmd {
        Cmd::Run { config } => run(&config),
        Cmd::Check { config: _ } => check(),
    };
    result.unwrap_or_else(|e| {
        eprintln!("error: {e}");
        ExitCode::FAILURE
    })
}
