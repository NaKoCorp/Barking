//! The figures of a report, and what is read less often: waiting updates,
//! packages, addresses.
//!
//! A figure that cannot be read is an error that names its source, never a
//! default: a missing report is an alert, a wrong figure is a lie.

use std::collections::BTreeMap;
use std::io;
use std::net::IpAddr;
use std::thread;
use std::time::{Duration, Instant};

use barking_machine::{
    INVENTORY_VERSION, Inventory, Package, REPORT_VERSION, Report, Service, Services, System,
};
use serde::Deserialize;
use tracing::warn;

use crate::{Host, VERSION, checks, named, unexpected};

const STAT: &str = "/proc/stat";
const MEMORY: &str = "/proc/meminfo";
const NETWORK: &str = "/proc/net/dev";
const UPTIME: &str = "/proc/uptime";
const DEBIAN: &str = "/etc/debian_version";
const KERNEL: &str = "/proc/sys/kernel/osrelease";
const RESTART_NEEDED: &str = "/run/reboot-required";

/// Between the two samples of the first report's processor load.
const FIRST_SAMPLE: Duration = Duration::from_millis(250);
/// "Recent" for a restart, in seconds.
const RECENT: u64 = 10 * 60;
/// After this long without a new count, the count of waiting updates is too
/// old to be reported.
const UPDATES_MAX_AGE: Duration = Duration::from_secs(24 * 3600);
/// The wall clock was corrected if it moves this many seconds away from the
/// steady one. A receiver takes a report whose clock is wrong by less.
const CLOCK_JUMP: u64 = 10 * 60;

/// What must survive between two reports.
#[derive(Debug, Clone)]
pub struct Previous {
    /// Version of the Barking release, from `agent.json`.
    barking: String,
    cpu: Option<Cpu>,
    /// Empty before the first report.
    network: Network,
    node: Restarts,
    gate: Restarts,
    /// The last count, read apart since it is slow.
    pub updates: Option<Updates>,
    /// Why some checks could not be made, already in the log.
    failures: Vec<String>,
}

impl Previous {
    /// Before the first report.
    pub fn new(barking: String) -> Previous {
        Previous {
            barking,
            cpu: None,
            network: Network::new(),
            node: Restarts::default(),
            gate: Restarts::default(),
            updates: None,
            failures: Vec::new(),
        }
    }
}

/// Measures the machine at `now` (Unix seconds). The second value is for the
/// next call, whether this report could be made or not.
pub fn report(host: &Host, previous: &Previous, now: i64) -> (io::Result<Report>, Previous) {
    let mut next = previous.clone();
    let report = measure(host, previous, &mut next, now);
    if report.is_err() {
        // The next report counts the traffic since the last one made.
        next.network = previous.network.clone();
    }
    (report, next)
}

fn measure(host: &Host, previous: &Previous, next: &mut Previous, now: i64) -> io::Result<Report> {
    // Each service's restarts are dated now, whatever fails after them.
    let node = next.node.service(host, "barking-node", now);
    let gate = next.gate.service(host, "barking-gate", now);
    let (cpu_percent, cpu) = Cpu::percent_since(host, previous.cpu)?;
    next.cpu = Some(cpu);
    let network = network(host)?;
    let (received_bytes, sent_bytes) = traffic(&previous.network, &network);
    next.network = network;
    let updates = previous
        .updates
        .filter(|updates| updates.age() <= UPDATES_MAX_AGE)
        .ok_or_else(|| io::Error::other("apt-get: no recent count of the waiting updates"))?
        .corrected(Moment {
            wall: now,
            steady: Instant::now(),
        });
    let (checks, failures) = checks::examine(host, now);
    // The same reason every minute is said once.
    for failure in failures.iter().filter(|f| !previous.failures.contains(f)) {
        warn!("{failure}");
    }
    next.failures = failures;
    Ok(Report {
        version: REPORT_VERSION,
        sent_at: now,
        cpu_percent,
        memory_percent: memory_percent(host)?,
        disk_percent: disk_percent(host)?,
        received_bytes,
        sent_bytes,
        uptime_secs: uptime(host)?,
        system: System {
            debian: line(host, DEBIAN)?,
            security_updates: updates.count,
            security_updates_since: updates.since(),
            restart_needed: host
                .path(RESTART_NEEDED)
                .try_exists()
                .map_err(|e| named(RESTART_NEEDED, &e))?,
        },
        services: Services {
            barking: previous.barking.clone(),
            agent: VERSION.into(),
            node: node?,
            gate: gate?,
        },
        checks,
    })
}

/// `part` of `whole`, 0..=100, rounded down.
fn percent(part: u64, whole: u64) -> u8 {
    let percent = u128::from(part) * 100 / u128::from(whole.max(1));
    u8::try_from(percent.min(100)).expect("at most 100")
}

/// The first line of `path`, which must not be empty.
fn line(host: &Host, path: &str) -> io::Result<String> {
    let text = host.read(path)?;
    match text.lines().next().map(str::trim) {
        Some(line) if !line.is_empty() => Ok(line.to_owned()),
        _ => Err(unexpected(path)),
    }
}

/// Processor time since the start of the machine, in ticks.
#[derive(Debug, Clone, Copy)]
struct Cpu {
    busy: u64,
    total: u64,
}

impl Cpu {
    fn read(host: &Host) -> io::Result<Cpu> {
        let text = host.read(STAT)?;
        // user nice system idle iowait irq softirq steal; the guest times
        // that follow are already in user and nice.
        let ticks: Vec<u64> = text
            .lines()
            .find_map(|l| l.strip_prefix("cpu "))
            .into_iter()
            .flat_map(|l| l.split_whitespace().take(8))
            .map_while(|n| n.parse().ok())
            .collect();
        let &[user, nice, system, idle, iowait, irq, softirq, steal] = ticks.as_slice() else {
            return Err(unexpected(STAT));
        };
        let busy = user + nice + system + irq + softirq + steal;
        Ok(Cpu {
            busy,
            total: busy + idle + iowait,
        })
    }

    /// The load since `last`, or over a short moment without a `last` that
    /// can be compared.
    fn percent_since(host: &Host, last: Option<Cpu>) -> io::Result<(u8, Cpu)> {
        let mut now = Cpu::read(host)?;
        let last = match last {
            Some(last) if last.total <= now.total => last,
            _ => {
                let first = now;
                thread::sleep(FIRST_SAMPLE);
                now = Cpu::read(host)?;
                first
            }
        };
        let busy = now.busy.saturating_sub(last.busy);
        Ok((percent(busy, now.total.saturating_sub(last.total)), now))
    }
}

/// Bytes in and out of an interface since it is there.
#[derive(Debug, Clone, Copy)]
struct Traffic {
    received: u64,
    sent: u64,
}

/// Every interface but `lo`, by name.
type Network = BTreeMap<String, Traffic>;

fn network(host: &Host) -> io::Result<Network> {
    let text = host.read(NETWORK)?;
    // Two lines of titles, then at least `lo`.
    let mut lines = text.lines().skip(2).peekable();
    if lines.peek().is_none() {
        return Err(unexpected(NETWORK));
    }
    let mut network = Network::new();
    for line in lines {
        let (name, received, sent) = interface(line).ok_or_else(|| unexpected(NETWORK))?;
        if name != "lo" {
            network.insert(name.to_owned(), Traffic { received, sent });
        }
    }
    Ok(network)
}

/// Received and sent between two readings. An interface that is new, or whose
/// counters went backwards, counts from now on only.
fn traffic(last: &Network, now: &Network) -> (u64, u64) {
    let mut sum = (0u64, 0u64);
    for (name, now) in now {
        let difference = last.get(name).and_then(|last| {
            let received = now.received.checked_sub(last.received)?;
            let sent = now.sent.checked_sub(last.sent)?;
            Some((received, sent))
        });
        let (received, sent) = difference.unwrap_or_default();
        sum = (sum.0.saturating_add(received), sum.1.saturating_add(sent));
    }
    sum
}

/// Name, bytes received, bytes sent.
fn interface(line: &str) -> Option<(&str, u64, u64)> {
    let (name, counters) = line.split_once(':')?;
    let mut counters = counters.split_whitespace();
    let received = counters.next()?.parse().ok()?;
    let sent = counters.nth(7)?.parse().ok()?;
    Some((name.trim(), received, sent))
}

fn memory_percent(host: &Host) -> io::Result<u8> {
    let text = host.read(MEMORY)?;
    let kilobytes = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    match (kilobytes("MemTotal"), kilobytes("MemAvailable")) {
        (Some(total), Some(available)) if total > 0 => {
            Ok(percent(total.saturating_sub(available), total))
        }
        _ => Err(unexpected(MEMORY)),
    }
}

/// How full the root file system is, as `df` counts it.
fn disk_percent(host: &Host) -> io::Result<u8> {
    let disk = rustix::fs::statvfs(&host.root).map_err(|e| named("statvfs /", &e.into()))?;
    if disk.f_blocks == 0 {
        return Err(unexpected("statvfs /"));
    }
    Ok(full_percent(disk.f_blocks, disk.f_bfree, disk.f_bavail))
}

/// Rounded up. The blocks kept for root (`free - available`) are not free
/// for the node: they do not count.
fn full_percent(blocks: u64, free: u64, available: u64) -> u8 {
    let used = blocks.saturating_sub(free);
    let usable = used.saturating_add(available).max(1);
    let percent = (u128::from(used) * 100).div_ceil(u128::from(usable));
    u8::try_from(percent.min(100)).expect("at most 100")
}

fn uptime(host: &Host) -> io::Result<u64> {
    line(host, UPTIME)?
        .split(['.', ' '])
        .next()
        .and_then(|secs| secs.parse().ok())
        .ok_or_else(|| unexpected(UPTIME))
}

/// The restarts of a service seen since the agent started.
#[derive(Debug, Clone, Default)]
struct Restarts {
    /// systemd's counter at the last report.
    count: Option<u32>,
    /// When restarts were seen, and how many.
    seen: Vec<(i64, u32)>,
}

impl Restarts {
    /// Reads the state of `unit` and dates its new restarts.
    fn service(&mut self, host: &Host, unit: &str, now: i64) -> io::Result<Service> {
        let args = ["systemctl", "show", unit, "-p", "ActiveState,NRestarts"];
        let output = host.output(&args)?;
        let value = |name: &str| {
            output
                .lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
        };
        let (Some(state), Some(restarts)) = (
            value("ActiveState"),
            value("NRestarts").and_then(|n| n.parse().ok()),
        ) else {
            return Err(unexpected(&args.join(" ")));
        };
        Ok(Service {
            running: state == "active",
            restarts,
            recent_restarts: self.recent(restarts, now),
        })
    }

    /// Restarts in the last 10 minutes, with systemd's counter at `count`.
    /// The counter starts again from 0 when somebody starts the service.
    fn recent(&mut self, count: u32, now: i64) -> u32 {
        let new = count.saturating_sub(self.count.unwrap_or(count));
        self.count = Some(count);
        if new > 0 {
            self.seen.push((now, new));
        }
        // Either way: a corrected clock must not keep one for ever.
        self.seen.retain(|(at, _)| at.abs_diff(now) < RECENT);
        self.seen
            .iter()
            .fold(0, |sum, (_, n)| sum.saturating_add(*n))
    }
}

/// One moment on both clocks.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    /// Unix seconds. Wrong until the clock is corrected.
    pub wall: i64,
    /// Never jumps, and says nothing of the date.
    pub steady: Instant,
}

impl Moment {
    pub fn now(host: &Host) -> Moment {
        Moment {
            wall: (host.clock)(),
            steady: Instant::now(),
        }
    }
}

/// The waiting security updates.
///
/// The rule for the date, since the wall clock may be wrong: a date given by
/// this run moves with a correction of the clock (more than
/// [`CLOCK_JUMP`] between the two clocks); a date from the disk never moves,
/// and is not used as long as it is in the future. The older one counts. A
/// clock has until the second count, an hour after the first, to be corrected:
/// a date still in the future by then is the wrong one, and the date of this
/// run takes its place on disk.
#[derive(Debug, Clone, Copy)]
pub struct Updates {
    pub count: u32,
    /// The date given by this run.
    dated: Option<i64>,
    /// The date from the disk, until no update waits.
    stored: Option<i64>,
    /// This is not the first count of this run.
    second: bool,
    /// When they were counted, by the clock as corrected since.
    read_at: Moment,
}

impl Updates {
    /// Counts them by a simulated upgrade, which installs nothing. Slow.
    /// `stored` is the date from before the agent's start, for the first count.
    pub fn read(host: &Host, last: Option<Updates>, stored: Option<i64>) -> io::Result<Updates> {
        let output = host.output(&[
            "apt-get",
            "-s",
            // No cache written: the disk may be full or read-only.
            "-o",
            "Dir::Cache::pkgcache=",
            "-o",
            "Dir::Cache::srcpkgcache=",
            "dist-upgrade",
        ])?;
        let count = output
            .lines()
            .filter(|l| l.starts_with("Inst ") && l.contains("Debian-Security"))
            .count();
        let count = u32::try_from(count).unwrap_or(u32::MAX);
        Ok(Updates::counted(count, last, stored, Moment::now(host)))
    }

    fn counted(count: u32, last: Option<Updates>, stored: Option<i64>, now: Moment) -> Updates {
        let last = last.map(|last| last.corrected(now));
        let (dated, stored) = match last {
            // The last date stays, as the report wants it.
            _ if count == 0 => (last.and_then(|l| l.since()), None),
            Some(last) if last.count > 0 => (last.dated, last.stored),
            Some(_) => (Some(now.wall), None),
            None => (Some(now.wall), stored),
        };
        Updates {
            count,
            dated,
            stored,
            second: last.is_some(),
            read_at: now,
        }
    }

    /// The same count once the wall clock says `now`: see the rule above.
    #[must_use]
    pub fn corrected(mut self, now: Moment) -> Updates {
        let elapsed = now.steady.saturating_duration_since(self.read_at.steady);
        let elapsed = i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX);
        let jump = now
            .wall
            .saturating_sub(self.read_at.wall)
            .saturating_sub(elapsed);
        if jump.unsigned_abs() > CLOCK_JUMP {
            self.read_at.wall = self.read_at.wall.saturating_add(jump);
            self.dated = self.dated.map(|date| date.saturating_add(jump));
        }
        self
    }

    /// When the count last left zero.
    pub fn since(&self) -> Option<i64> {
        self.usable().into_iter().chain(self.dated).min()
    }

    /// The date from the disk, unless it is in the future.
    fn usable(&self) -> Option<i64> {
        let now = self
            .read_at
            .wall
            .saturating_add(i64::try_from(self.age().as_secs()).unwrap_or(i64::MAX));
        self.stored.filter(|date| *date <= now)
    }

    /// The date to have on disk: none if no update waits.
    pub fn to_store(&self) -> Option<i64> {
        if self.count == 0 {
            None
        } else if self.usable().is_none() && self.stored.is_some() && !self.second {
            self.stored
        } else {
            self.since()
        }
    }

    /// Time since the count, whatever the wall clock did.
    pub fn age(&self) -> Duration {
        self.read_at.steady.elapsed()
    }
}

/// The packages whose files are on the disk, and the running kernel.
///
/// A failed update leaves a package in a state such as `half-configured`, with
/// its files in place and their version in `Version` (`Config-Version` is the
/// one last configured). So only the states without files are left out: a
/// package missing here is one whose flaws are believed fixed. A
/// `half-installed` one may have the old files or the new: dpkg gives the old
/// version until it is sure.
pub fn inventory(host: &Host, now: i64) -> io::Result<Inventory> {
    let output = host.output(&[
        "dpkg-query",
        "-W",
        "-f",
        "${db:Status-Status}|${Package}|${Version}|${source:Package}|${source:Version}\n",
    ])?;
    let mut packages = Vec::new();
    for line in output.lines() {
        let fields: Vec<&str> = line.split('|').collect();
        let &[status, name, version, source, source_version] = fields.as_slice() else {
            return Err(unexpected("dpkg-query -W"));
        };
        // The API refuses the whole inventory for one empty version.
        if !matches!(status, "not-installed" | "config-files") && !version.is_empty() {
            packages.push(Package {
                name: name.into(),
                version: version.into(),
                source: source.into(),
                source_version: source_version.into(),
            });
        }
    }
    if packages.is_empty() {
        return Err(unexpected("dpkg-query -W"));
    }
    Ok(Inventory {
        version: INVENTORY_VERSION,
        sent_at: now,
        running_kernel: line(host, KERNEL)?,
        packages,
    })
}

/// One interface in the output of `ip -j addr`.
#[derive(Deserialize)]
struct Interface {
    #[serde(default)]
    addr_info: Vec<Address>,
}

#[derive(Deserialize)]
struct Address {
    local: Option<IpAddr>,
    /// Changes with time: not the machine's address.
    #[serde(default)]
    temporary: bool,
    #[serde(default)]
    deprecated: bool,
    /// Not usable yet.
    #[serde(default)]
    tentative: bool,
}

/// The machine's public addresses, the first of each family.
pub fn addresses(host: &Host) -> io::Result<Vec<IpAddr>> {
    let output = host.output(&["ip", "-j", "addr", "show", "scope", "global"])?;
    let interfaces: Vec<Interface> =
        serde_json::from_str(&output).map_err(|_| unexpected("ip -j addr"))?;
    let public: Vec<IpAddr> = interfaces
        .into_iter()
        .flat_map(|i| i.addr_info)
        .filter(|a| !(a.temporary || a.deprecated || a.tentative))
        .filter_map(|a| a.local)
        .filter(is_public)
        .collect();
    let v4 = public.iter().find(|a| a.is_ipv4());
    let v6 = public.iter().find(|a| a.is_ipv6());
    Ok(v4.into_iter().chain(v6).copied().collect())
}

/// Not a private, shared (RFC 6598), link-local or unique local address, nor
/// one that no machine has.
fn is_public(address: &IpAddr) -> bool {
    let local = match address {
        IpAddr::V4(a) => {
            let [x, y, ..] = a.octets();
            a.is_private() || a.is_link_local() || (x == 100 && (64..128).contains(&y))
        }
        IpAddr::V6(a) => a.is_unique_local() || a.is_unicast_link_local(),
    };
    !(local || address.is_loopback() || address.is_unspecified() || address.is_multicast())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    /// `secs` after a common start, with a wall clock wrong by `error`.
    fn at(start: Instant, secs: u32, error: i64) -> Moment {
        Moment {
            wall: 1_800_000_000 + i64::from(secs) + error,
            steady: start + Duration::from_secs(secs.into()),
        }
    }

    #[test]
    fn waiting_updates_are_dated_from_the_count_that_left_zero() {
        let start = Instant::now();
        let mut updates = None;
        let mut count = |n: u32, secs: u32| {
            let counted = Updates::counted(n, updates, None, at(start, secs, 0));
            updates = Some(counted);
            (counted.since(), counted.to_store())
        };
        let date = |secs: i64| Some(1_800_000_000 + secs);
        assert_eq!(count(0, 0), (None, None));
        assert_eq!(count(2, 3600), (date(3600), date(3600)));
        assert_eq!(count(3, 7200), (date(3600), date(3600)));
        assert_eq!(count(0, 10_800), (date(3600), None));
        assert_eq!(count(1, 14_400), (date(14_400), date(14_400)));
    }

    #[test]
    fn a_date_follows_the_corrections_of_the_clock_that_gave_it() {
        let start = Instant::now();
        let updates = Updates::counted(1, None, None, at(start, 0, -30 * DAY));
        // Found by a report, then by the next count, then corrected back.
        let right = Some(1_800_000_000);
        assert_eq!(updates.corrected(at(start, 60, 0)).since(), right);
        let next = Updates::counted(1, Some(updates), None, at(start, 3600, 0));
        assert_eq!(next.since(), right);
        assert_eq!(next.corrected(at(start, 3660, 0)).since(), right);
        let wrong_again = next.corrected(at(start, 3660, 2 * DAY));
        assert_eq!(wrong_again.corrected(at(start, 3720, 0)).since(), right);
        // A small one is the daily work of NTP.
        assert_eq!(next.corrected(at(start, 3660, 500)).since(), right);
    }

    #[test]
    fn a_date_from_the_disk_never_moves_and_waits_for_the_clock() {
        let start = Instant::now();
        let stored = Some(1_800_000_000 - 8 * DAY);
        let right = Updates::counted(1, None, stored, at(start, 0, 0));
        assert_eq!(right.since(), stored);
        assert_eq!(right.corrected(at(start, 60, 2 * DAY)).since(), stored);

        let early = Updates::counted(1, None, stored, at(start, 0, -30 * DAY));
        assert_eq!(early.since(), Some(1_800_000_000 - 30 * DAY));
        assert_eq!(early.to_store(), stored);
        let late = early.corrected(at(start, 60, 0));
        assert_eq!((late.since(), late.to_store()), (stored, stored));

        // Installed: the date is worth nothing for the next ones.
        let none = Updates::counted(0, Some(early), None, at(start, 3600, 0));
        assert_eq!(none.to_store(), None);
        let new = Updates::counted(1, Some(none), None, at(start, 7200, 0));
        assert_eq!(new.since(), Some(1_800_007_200));
    }

    #[test]
    fn a_date_still_in_the_future_after_an_hour_is_the_wrong_one() {
        let start = Instant::now();
        // Written by a fast clock, before a restart with the right one.
        let wrong = Some(1_800_000_000 + 30 * DAY);
        let date = Some(1_800_000_000);
        let first = Updates::counted(1, None, wrong, at(start, 0, 0));
        assert_eq!((first.since(), first.to_store()), (date, wrong));
        let second = Updates::counted(1, Some(first), None, at(start, 3600, 0));
        assert_eq!((second.since(), second.to_store()), (date, date));
        // The next start finds the right one, and it stays when the wrong one
        // would have passed.
        let restarted = Updates::counted(1, None, second.to_store(), at(start, 7200, 0));
        assert_eq!((restarted.since(), restarted.to_store()), (date, date));

        // A clock in the past for more than an hour: the right date comes back
        // with the clock.
        let stored = Some(1_800_000_000 - 8 * DAY);
        let first = Updates::counted(1, None, stored, at(start, 0, -30 * DAY));
        let second = Updates::counted(1, Some(first), None, at(start, 3600, -30 * DAY));
        assert_ne!(second.since(), stored);
        let late = second.corrected(at(start, 3660, 0));
        assert_eq!((late.since(), late.to_store()), (stored, stored));
    }

    #[test]
    fn an_old_count_is_not_reported() {
        let mut updates = Updates::counted(2, None, None, at(Instant::now(), 0, 0));
        assert!(updates.age() <= UPDATES_MAX_AGE);
        // Some systems count from their start, maybe less than a day ago.
        let more = UPDATES_MAX_AGE + Duration::from_secs(1);
        let Some(yesterday) = Instant::now().checked_sub(more) else {
            return;
        };
        updates.read_at.steady = yesterday;
        assert!(updates.age() > UPDATES_MAX_AGE);
    }

    #[test]
    fn a_disk_is_as_full_as_the_node_sees_it() {
        assert_eq!(full_percent(1000, 1000, 950), 0);
        // Rounded up.
        assert_eq!(full_percent(1000, 999, 999), 1);
        assert_eq!(full_percent(1000, 200, 200), 80);
        // Only root's reserve is left.
        assert_eq!(full_percent(1000, 50, 0), 100);
    }

    #[test]
    fn only_public_addresses() {
        for (address, public) in [
            ("192.0.2.1", true),
            ("100.63.0.1", true),
            ("100.64.0.1", false),
            ("10.1.2.3", false),
            ("172.16.0.1", false),
            ("192.168.1.1", false),
            ("169.254.1.1", false),
            ("127.0.0.1", false),
            ("0.0.0.0", false),
            ("2001:db8::1", true),
            ("fd00::1", false),
            ("fe80::1", false),
            ("::1", false),
        ] {
            assert_eq!(is_public(&address.parse().unwrap()), public, "{address}");
        }
    }
}
