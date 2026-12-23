//! `barking-agent`: measures a hosted machine and sends signed reports.
//!
//! It has no listener and obeys nothing: the only answer it reads is the
//! machine's identifier, given once at the enrolment.

pub mod checks;
pub mod measure;
pub mod send;
pub mod state;

use std::convert::Infallible;
use std::fs::{self, File};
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
type Settle = dyn Fn(&File) -> io::Result<()> + Send + Sync;

/// The machine: everything the agent reads goes through it, so that tests
/// give a fake tree and fake command outputs.
pub struct Host {
    pub root: PathBuf,
    /// Runs a command (program, then arguments) and gives its output.
    pub run: Box<Run>,
    /// The wall clock, in Unix seconds. It may be wrong, and jump when it is
    /// corrected.
    pub clock: Box<dyn Fn() -> i64 + Send + Sync>,
    /// Puts a written file, or a directory, on the disk for good. It may take
    /// as long as the disk wants.
    pub sync: Box<Settle>,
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
            sync: Box::new(File::sync_all),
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

/// The most that is read of a command's output. `dpkg-query` prints a few
/// hundred kilobytes.
const MAX_OUTPUT: u64 = 16 << 20;

/// Runs a command for at most `limit`. One that takes longer or prints more
/// than [`MAX_OUTPUT`] is killed with its children.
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
    let stdout = child.stdout.take().expect("piped");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(read_output(stdout));
    });
    let output = rx
        .recv_timeout(limit)
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
    let ended = output.and_then(|output| {
        loop {
            match child.try_wait()? {
                Some(status) => return Ok((output, status)),
                None if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                None => return Err(io::ErrorKind::TimedOut.into()),
            }
        }
    });
    let (output, status) = ended.or_else(|e| {
        let group = rustix::process::Pid::from_child(&child);
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        child.wait()?;
        Err(match e.kind() {
            io::ErrorKind::TimedOut => {
                io::Error::new(e.kind(), format!("no end after {} s", limit.as_secs()))
            }
            _ => e,
        })
    })?;
    if !status.success() {
        return Err(io::Error::other(status.to_string()));
    }
    Ok(output)
}

/// All that a command prints, up to [`MAX_OUTPUT`].
fn read_output(stdout: impl Read) -> io::Result<String> {
    let mut bytes = Vec::new();
    stdout.take(MAX_OUTPUT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_OUTPUT {
        let mib = MAX_OUTPUT >> 20;
        return Err(io::Error::other(format!("more than {mib} MiB of output")));
    }
    String::from_utf8(bytes).map_err(|_| io::Error::other("the output is not text"))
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
    let state = State::open(&host, config)?;
    let sender = Sender::new(&state.config, state.key.clone())?;
    let mut machine = state.machine.clone();
    while machine.is_none() {
        match enrol(&host, &state, &sender).await {
            Ok(id) => {
                info!("enrolled");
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
    let barking = state.config.barking.clone();
    let (never, _, _, _) = tokio::join!(
        report_loop(
            &host,
            barking,
            &sender,
            &machine,
            updates_rx.clone(),
            periods
        ),
        updates_loop(&host, updates_tx, state.updates_since, periods),
        write_loop(&host, state, &machine, updates_rx, periods),
        inventory_loop(&host, &sender, &machine, periods),
    );
    match never {}
}

/// One try: the machine's identifier.
async fn enrol(host: &Arc<Host>, state: &State, sender: &Sender) -> io::Result<String> {
    let addresses = blocking(host, measure::addresses).await?;
    if addresses.is_empty() {
        return Err(io::Error::other("no public address on any interface"));
    }
    let identity = blocking(host, state::identity).await?;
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
    barking: String,
    sender: &Sender,
    machine: &str,
    mut updates: watch::Receiver<Option<Updates>>,
    periods: Periods,
) -> Infallible {
    let mut previous = Previous::new(barking);
    // The first report holds the first count of updates: a few seconds.
    let _ = timeout(periods.report, updates.changed()).await;
    let mut ticks = interval(periods.report);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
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
/// failure. `stored` is the date on disk at the agent's start.
async fn updates_loop(
    host: &Arc<Host>,
    updates: watch::Sender<Option<Updates>>,
    stored: Option<i64>,
    periods: Periods,
) -> Infallible {
    loop {
        let last = *updates.borrow();
        match blocking(host, move |host| Updates::read(host, last, stored)).await {
            Ok(counted) => {
                updates.send_replace(Some(counted));
                sleep(periods.hourly).await;
            }
            Err(e) => {
                warn!("waiting updates not counted: {e}");
                sleep(periods.report).await;
            }
        }
    }
}

/// The only writes once the machine is enrolled: the identifier (at once: the
/// token is worth nothing an hour later), the end of the token, and since
/// when updates wait. A write that fails is tried again in a minute. One that
/// hangs holds this loop alone, and no other write starts behind it.
async fn write_loop(
    host: &Arc<Host>,
    mut state: State,
    machine: &str,
    updates: watch::Receiver<Option<Updates>>,
    periods: Periods,
) -> Infallible {
    loop {
        let updates = *updates.borrow();
        let (mut next, machine) = (state.clone(), machine.to_owned());
        let written = blocking(host, move |host| {
            let identity = next.keep_identity(host, &machine);
            // Before the first count, nothing is known.
            let date = updates.map_or(Ok(()), |updates| {
                let date = updates.corrected(Moment::now(host)).to_store();
                next.keep_updates_since(host, date)
            });
            for error in [identity, date].into_iter().filter_map(Result::err) {
                warn!("kept in memory only: {error}");
            }
            Ok(next)
        })
        .await;
        match written {
            Ok(next) => state = next,
            Err(e) => warn!("nothing written: {e}"),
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
    fn a_command_that_prints_too_much_is_killed() {
        let bytes = format!("head -c {} /dev/zero", MAX_OUTPUT + 1);
        let error = run_command(&["sh", "-c", &bytes], LONG).unwrap_err();
        assert!(error.to_string().contains("MiB"), "{error}");
        let bytes = format!("head -c {MAX_OUTPUT} /dev/zero");
        let output = run_command(&["sh", "-c", &bytes], LONG).unwrap();
        assert_eq!(output.len() as u64, MAX_OUTPUT);

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        let endless = format!("echo $$ > '{}'; exec yes", file.display());
        let start = Instant::now();
        let error = run_command(&["sh", "-c", &endless], LONG).unwrap_err();
        assert!(error.to_string().contains("MiB"), "{error}");
        assert!(start.elapsed() < LONG);
        let pid = fs::read_to_string(file).unwrap().trim().parse().unwrap();
        let pid = rustix::process::Pid::from_raw(pid).unwrap();
        assert!(rustix::process::test_kill_process(pid).is_err());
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
