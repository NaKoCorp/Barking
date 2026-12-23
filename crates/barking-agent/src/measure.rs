//! The figures of a report, and what is read less often: waiting updates,
//! packages, addresses.
//!
//! A figure that cannot be read is an error that names its source, never a
//! default: a missing report is an alert, a wrong figure is a lie.

use std::io;
use std::net::IpAddr;
use std::thread;
use std::time::Duration;

use barking_machine::{
    INVENTORY_VERSION, Inventory, Package, REPORT_VERSION, Report, Service, Services, System,
};
use serde::Deserialize;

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
/// After this many seconds without a new count, the count of waiting updates
/// is too old to be reported.
const UPDATES_MAX_AGE: i64 = 24 * 3600;

/// What must survive between two reports.
#[derive(Debug, Clone)]
pub struct Previous {
    /// Version of the Barking release, from `agent.json`.
    barking: String,
    cpu: Option<Cpu>,
    network: Option<Traffic>,
    node: Restarts,
    gate: Restarts,
    /// The last count, read apart since it is slow.
    pub updates: Option<Updates>,
}

impl Previous {
    /// Before the first report.
    pub fn new(barking: String) -> Previous {
        Previous {
            barking,
            cpu: None,
            network: None,
            node: Restarts::default(),
            gate: Restarts::default(),
            updates: None,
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
        next.network = previous.network;
    }
    (report, next)
}

fn measure(host: &Host, previous: &Previous, next: &mut Previous, now: i64) -> io::Result<Report> {
    // Each service's restarts are dated now, whatever fails after them.
    let node = next.node.service(host, "barking-node", now);
    let gate = next.gate.service(host, "barking-gate", now);
    let (cpu_percent, cpu) = Cpu::percent_since(host, previous.cpu)?;
    next.cpu = Some(cpu);
    let traffic = Traffic::read(host)?;
    let (received_bytes, sent_bytes) = traffic.since(previous.network);
    next.network = Some(traffic);
    let updates = previous
        .updates
        .filter(|u| now - u.read_at <= UPDATES_MAX_AGE)
        .ok_or_else(|| io::Error::other("apt-get: no recent count of the waiting updates"))?;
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
            security_updates_since: updates.since,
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
        checks: checks::checks(host, now),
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

/// Bytes in and out of every interface but `lo` since the start of the
/// machine.
#[derive(Debug, Clone, Copy)]
struct Traffic {
    received: u64,
    sent: u64,
}

impl Traffic {
    fn read(host: &Host) -> io::Result<Traffic> {
        let mut traffic = Traffic {
            received: 0,
            sent: 0,
        };
        // Two lines of titles.
        for line in host.read(NETWORK)?.lines().skip(2) {
            let (name, received, sent) = interface(line).ok_or_else(|| unexpected(NETWORK))?;
            if name != "lo" {
                traffic.received = traffic.received.saturating_add(received);
                traffic.sent = traffic.sent.saturating_add(sent);
            }
        }
        Ok(traffic)
    }

    /// Received and sent since `last`: nothing without a `last` that can be
    /// compared.
    fn since(self, last: Option<Traffic>) -> (u64, u64) {
        let last = last.unwrap_or(self);
        (
            self.received.saturating_sub(last.received),
            self.sent.saturating_sub(last.sent),
        )
    }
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

/// The waiting security updates.
#[derive(Debug, Clone, Copy)]
pub struct Updates {
    pub count: u32,
    /// When the count last left zero.
    pub since: Option<i64>,
    pub read_at: i64,
}

impl Updates {
    /// Counts them by a simulated upgrade, which installs nothing. Slow.
    /// `stored` is the date kept from before the agent's start: it serves the
    /// first count only, unless it is in the future.
    pub fn read(
        host: &Host,
        last: Option<Updates>,
        stored: Option<i64>,
        now: i64,
    ) -> io::Result<Updates> {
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
        let since = match last {
            None if count > 0 => stored.filter(|since| *since <= now).or(Some(now)),
            Some(last) if count > 0 && last.count == 0 => Some(now),
            _ => last.and_then(|l| l.since),
        };
        Ok(Updates {
            count,
            since,
            read_at: now,
        })
    }
}

/// The installed packages and the running kernel.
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
        if status == "installed" {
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
