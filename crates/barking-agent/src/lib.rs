//! `barking-agent`: measures a hosted machine and sends signed reports.
//!
//! It has no listener and obeys nothing: the only answer it reads is the
//! machine's identifier, given once at the enrolment.

pub mod checks;
pub mod measure;
pub mod send;
pub mod state;

use std::convert::Infallible;
use std::fs;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use barking_machine::Enrolment;
use tokio::sync::watch;
use tokio::task::spawn_blocking;
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};
use tracing::{info, warn};

use measure::{Moment, Previous, Updates};
use send::Sender;
use state::State;

/// The version of this program.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

type Run = dyn Fn(&[&str]) -> io::Result<String> + Send + Sync;

/// The machine: everything the agent reads goes through it, so that tests
/// give a fake tree and fake command outputs.
pub struct Host {
    pub root: PathBuf,
    /// Runs a command (program, then arguments) and gives its output.
    pub run: Box<Run>,
    /// The wall clock, in Unix seconds. It may be wrong, and jump when it is
    /// corrected.
    pub clock: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl Host {
    /// The machine the program runs on.
    pub fn system() -> Host {
        Host {
            root: "/".into(),
            run: Box::new(|args| {
                // The minute's report waits for `systemctl`, not for the others.
                let limit = match args.first() {
                    Some(&"systemctl") => Duration::from_secs(10),
                    _ => Duration::from_secs(300),
                };
                run_command(args, limit)
            }),
            clock: Box::new(unix_now),
        }
    }

    /// Where `path`, absolute on the machine, is.
    pub fn path(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    /// The text of `path`. An error names it.
    pub fn read(&self, path: &str) -> io::Result<String> {
        fs::read_to_string(self.path(path)).map_err(|e| named(path, &e))
    }

    /// The output of a command. An error names it.
    pub fn output(&self, args: &[&str]) -> io::Result<String> {
        (self.run)(args).map_err(|e| named(&args.join(" "), &e))
    }
}

/// `error` with the file or command it comes from.
fn named(source: &str, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{source}: {error}"))
}

/// The error of a file or command whose content is not the expected one. The
/// content itself is never in it.
fn unexpected(source: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{source}: unexpected content"),
    )
}

/// Runs a command for at most `limit`, then kills it with its children.
fn run_command(args: &[&str], limit: Duration) -> io::Result<String> {
    let (program, args) = args
        .split_first()
        .ok_or_else(|| io::Error::other("no command"))?;
    let deadline = Instant::now() + limit;
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        // `apt-get` needs a temporary file even to simulate: in memory, so
        // that a full disk or a read-only `/tmp` does not matter.
        .env("TMPDIR", "/dev/shm")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        let _ = tx.send(stdout.read_to_string(&mut text).map(|_| text));
    });
    let output = rx.recv_timeout(limit);
    let status = loop {
        match child.try_wait()? {
            Some(status) if output.is_ok() => break status,
            None if output.is_ok() && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let group = rustix::process::Pid::from_child(&child);
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                child.wait()?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("no end after {} s", limit.as_secs()),
                ));
            }
        }
    };
    if !status.success() {
        return Err(io::Error::other(status.to_string()));
    }
    output.expect("checked above")
}

/// Unix seconds.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

/// How often the agent works. Tests make them short.
#[derive(Debug, Clone, Copy)]
pub struct Periods {
    /// Between two reports, and before a failed enrolment or count of
    /// updates is tried again.
    pub report: Duration,
    /// Between two reads of the waiting updates and of the packages.
    pub hourly: Duration,
    /// The longest time without sending the inventory.
    pub inventory: Duration,
}

impl Default for Periods {
    fn default() -> Periods {
        Periods {
            report: Duration::from_secs(60),
            hourly: Duration::from_secs(3600),
            inventory: Duration::from_secs(24 * 3600),
        }
    }
}

/// Enrols the machine if needed, then reports for ever. `config` is the path
/// of `agent.json` on the machine.
///
/// # Errors
/// What a new try does not repair: a configuration or a key that cannot be
/// used, or neither an identifier nor a token.
pub async fn run(host: Host, config: &str, periods: Periods) -> io::Result<Infallible> {
    let host = Arc::new(host);
    let mut state = State::open(&host, config)?;
    let sender = Sender::new(&state.config, state.key.clone())?;
    let mut machine = state.machine.clone();
    while machine.is_none() {
        match enrol(&host, &state, &sender).await {
            Ok(id) => {
                info!("enrolled");
                // At once: the token is worth nothing an hour later.
                keep(&mut state, &host, &id);
                machine = Some(id);
            }
            Err(e) => {
                warn!("not enrolled: {e}");
                sleep(periods.report).await;
            }
        }
    }
    let machine = machine.expect("enrolled above");
    let (updates_tx, updates_rx) = watch::channel(None);
    let (never, _, _) = tokio::join!(
        report_loop(&host, &mut state, &sender, &machine, updates_rx, periods),
        updates_loop(&host, updates_tx, periods),
        inventory_loop(&host, &sender, &machine, periods),
    );
    match never {}
}

/// Writes the identifier, if it is not done.
fn keep(state: &mut State, host: &Host, machine: &str) {
    if let Err(e) = state.keep(host, machine) {
        warn!("kept in memory only: {e}");
    }
}

/// One try: the machine's identifier.
async fn enrol(host: &Arc<Host>, state: &State, sender: &Sender) -> io::Result<String> {
    let addresses = blocking(host, measure::addresses).await?;
    if addresses.is_empty() {
        return Err(io::Error::other("no public address on any interface"));
    }
    let identity = state::identity(host)?;
    sender
        .enrol(&Enrolment {
            token: state.token().to_owned(),
            public_key: sender.public_key(),
            node_id: identity.node_id,
            gate_id: identity.gate_id,
            addresses,
            barking: state.config.barking.clone(),
            agent: VERSION.into(),
        })
        .await
}

/// Runs work that blocks (files, commands) outside the async thread.
async fn blocking<T: Send + 'static>(
    host: &Arc<Host>,
    work: impl FnOnce(&Host) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let host = host.clone();
    spawn_blocking(move || work(&host))
        .await
        .map_err(io::Error::other)?
}

/// The report of every minute, to the API and to the watcher.
async fn report_loop(
    host: &Arc<Host>,
    state: &mut State,
    sender: &Sender,
    machine: &str,
    mut updates: watch::Receiver<Option<Updates>>,
    periods: Periods,
) -> Infallible {
    let mut previous = Previous::new(state.config.barking.clone());
    // The first report holds the first count of updates: a few seconds.
    let _ = timeout(periods.report, updates.changed()).await;
    let mut ticks = interval(periods.report);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        // Done at the enrolment, unless nothing could be written.
        keep(state, host, machine);
        previous.updates = *updates.borrow();
        let last = previous.clone();
        let measured = blocking(host, move |host| {
            Ok(measure::report(host, &last, (host.clock)()))
        })
        .await;
        match measured {
            Ok((report, next)) => {
                previous = next;
                match report {
                    Ok(report) => sender.report(machine, &report).await,
                    Err(e) => warn!("no report: {e}"),
                }
            }
            Err(e) => warn!("no report: {e}"),
        }
    }
}

/// Counts the waiting security updates every hour, and every minute after a
/// failure. In between, follows the corrections of the wall clock. Since when
/// updates wait is stored for the next start of the agent, at best: a failed
/// write is tried again in a minute, and delays nothing.
async fn updates_loop(
    host: &Arc<Host>,
    updates: watch::Sender<Option<Updates>>,
    periods: Periods,
) -> Infallible {
    let before = blocking(host, state::updates_since)
        .await
        .unwrap_or_else(|e| {
            warn!("no date for the waiting updates: {e}");
            None
        });
    let mut stored = before;
    loop {
        let last = *updates.borrow();
        let known = match last {
            Some(last) if last.age() < periods.hourly => Ok(last.corrected(Moment::now(host))),
            _ => {
                let count = move |host: &Host| Updates::read(host, last, before);
                blocking(host, count).await
            }
        };
        match known {
            Ok(known) => {
                updates.send_replace(Some(known));
                let since = known.to_store();
                if since != stored {
                    match blocking(host, move |host| state::store_updates_since(host, since)).await
                    {
                        Ok(()) => stored = since,
                        Err(e) => warn!("date of the waiting updates not stored: {e}"),
                    }
                }
            }
            Err(e) => warn!("waiting updates not counted: {e}"),
        }
        sleep(periods.report).await;
    }
}

/// Reads the inventory every hour. Sends it, to the API only, when it is not
/// the one accepted last, or when that one would get too old before the next
/// read.
async fn inventory_loop(
    host: &Arc<Host>,
    sender: &Sender,
    machine: &str,
    periods: Periods,
) -> Infallible {
    let mut accepted = None;
    let mut ticks = interval(periods.hourly);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        let inventory = match blocking(host, |host| measure::inventory(host, (host.clock)())).await
        {
            Ok(inventory) => inventory,
            Err(e) => {
                warn!("no inventory: {e}");
                continue;
            }
        };
        let body = send::json(&inventory);
        let content = (inventory.running_kernel, inventory.packages);
        let known = accepted.as_ref().is_some_and(|(last, at): &(_, Instant)| {
            *last == content && at.elapsed() + periods.hourly < periods.inventory
        });
        if !known && sender.inventory(machine, body).await {
            accepted = Some((content, Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn a_command_gives_its_output_in_the_c_locale() {
        let out = run_command(&["sh", "-c", "echo $LC_ALL; echo no >&2"], LONG);
        assert_eq!(out.unwrap(), "C\n");
    }

    #[test]
    fn a_failed_command_is_an_error() {
        assert!(run_command(&["sh", "-c", "echo x; exit 3"], LONG).is_err());
        assert!(run_command(&["/nonexistent"], LONG).is_err());
        assert!(run_command(&[], LONG).is_err());
    }

    #[test]
    fn a_stuck_command_is_killed_with_its_children() {
        let limit = Duration::from_millis(200);
        for script in [
            "sleep 60",
            // A child that keeps the output open.
            "sleep 60 & exit 0",
            // A program that closes its output and stays.
            "exec >&-; sleep 60",
        ] {
            let start = Instant::now();
            let error = run_command(&["sh", "-c", script], limit).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{script}");
            assert!(start.elapsed() < LONG, "{script}");
        }
    }
}
