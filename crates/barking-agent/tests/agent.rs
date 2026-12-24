//! The agent against fake machines (copies of `tests/root/`), fake command
//! outputs and real local HTTP servers.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use barking_agent::measure::{self, Previous, Updates};
use barking_agent::{Host, Periods, checks};
use barking_machine::{
    Check, Checks, Enrolment, Inventory, Kind, MACHINE_HEADER, Package, Report, SIGNATURE_HEADER,
    Service, Services, System, verify,
};
use ed25519_dalek::VerifyingKey;

/// Day 20833 since the Unix epoch.
const NOW: i64 = 1_800_000_000;
const CONFIG: &str = "/etc/barking/agent.json";
const SINCE: &str = "/var/lib/barking-agent/updates_since";
/// Longer than anything here should take, and less than the 10 s after which a
/// request that nobody answers ends.
const WAIT: Duration = Duration::from_secs(8);

const PACKAGES: &str = "\
installed|libssl3t64|3.5.1-1|openssl|3.5.1-1
config-files|old|1.0|old|1.0
installed|bash|5.2.37-2+b10|bash|5.2.37-2
";
const UPGRADES: &str = "\
Reading package lists...
Inst bash [5.2.37-2] (5.2.37-3 Debian:13.7/stable [amd64])
Inst libssl3t64 [3.5.1-1] (3.5.1-2 Debian-Security:13/stable-security [amd64])
Inst openssl [3.5.1-1] (3.5.1-2 Debian:13.7/stable, Debian-Security:13/stable-security [amd64])
Conf libssl3t64 (3.5.1-2 Debian-Security:13/stable-security [amd64])
";
const ADDRESSES: &str = r#"[{},
 {"ifname":"ens4","addr_info":[
  {"family":"inet","local":"10.0.0.5","scope":"global"},
  {"family":"inet6","local":"fd00::5","scope":"global"}]},
 {"ifname":"ens3","addr_info":[
  {"family":"inet","local":"192.0.2.10","scope":"global","dynamic":true},
  {"family":"inet","local":"192.0.2.11","scope":"global"},
  {"family":"inet6","local":"2001:db8::bad","scope":"global","temporary":true},
  {"family":"inet6","local":"2001:db8::10","scope":"global"}]}]"#;

// ---- A fake machine ----

/// What the commands of a fake machine answer, and which ones ran.
struct Commands {
    ran: Vec<String>,
    node_restarts: u32,
    upgrades: Option<&'static str>,
    /// How long `apt-get` takes.
    apt_takes: Duration,
    packages: String,
    addresses: &'static str,
}

struct Machine {
    dir: tempfile::TempDir,
    commands: Arc<Mutex<Commands>>,
    /// How wrong the wall clock is, in seconds.
    clock_error: Arc<AtomicI64>,
    /// The disk no longer answers.
    disk_hangs: Arc<AtomicBool>,
    /// Writes that wait for the disk.
    hanging: Arc<AtomicUsize>,
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

impl Machine {
    fn new() -> Machine {
        let machine = Machine {
            dir: tempfile::tempdir().unwrap(),
            commands: Arc::new(Mutex::new(Commands {
                ran: vec![],
                node_restarts: 0,
                upgrades: Some(UPGRADES),
                apt_takes: Duration::ZERO,
                packages: PACKAGES.into(),
                addresses: ADDRESSES,
            })),
            clock_error: Arc::default(),
            disk_hangs: Arc::default(),
            hanging: Arc::default(),
        };
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/root");
        copy_tree(&fixture, machine.dir.path());
        // The gate's names (`barking_gate::seeds`): an older seed, the one in
        // use for 30 days, a coming one, a temporary file. Made here because
        // the repository ignores `*.key`.
        for name in ["20700.key", "20803.key", "20848.key", "20810.key.12.tmp"] {
            machine.write(&format!("/var/lib/barking-gate/seeds/{name}"), "unread");
        }
        machine
    }

    fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path.trim_start_matches('/'))
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.path(path)).unwrap()
    }

    fn append(&self, path: &str, line: &str) {
        self.write(path, &format!("{}{line}\n", self.read(path)));
    }

    /// Removes the lines of `path` that contain `what`; there must be one.
    fn remove_line(&self, path: &str, what: &str) {
        let old = self.read(path);
        let kept: Vec<&str> = old.lines().filter(|l| !l.contains(what)).collect();
        assert!(kept.len() < old.lines().count(), "no {what} in {path}");
        self.write(path, &format!("{}\n", kept.join("\n")));
    }

    fn set(&self, change: impl FnOnce(&mut Commands)) {
        change(&mut self.commands.lock().unwrap());
    }

    fn host(&self) -> Host {
        let commands = self.commands.clone();
        let clock_error = self.clock_error.clone();
        let (disk_hangs, hanging) = (self.disk_hangs.clone(), self.hanging.clone());
        Host {
            sync: Box::new(move |file| {
                if disk_hangs.load(Ordering::SeqCst) {
                    hanging.fetch_add(1, Ordering::SeqCst);
                    while disk_hangs.load(Ordering::SeqCst) {
                        thread::sleep(Duration::from_millis(5));
                    }
                    hanging.fetch_sub(1, Ordering::SeqCst);
                }
                file.sync_all()
            }),
            clock: Box::new(move || barking_agent::unix_now() + clock_error.load(Ordering::SeqCst)),
            root: self.dir.path().to_owned(),
            run: Box::new(move |args| {
                let mut c = commands.lock().unwrap();
                c.ran.push(args.join(" "));
                match args[0] {
                    "systemctl" => {
                        let restarts = match args[2] {
                            "barking-node" => c.node_restarts,
                            "barking-gate" => 2,
                            other => panic!("unknown unit {other}"),
                        };
                        Ok(format!("NRestarts={restarts}\nActiveState=active\n"))
                    }
                    "apt-get" => {
                        let (answer, takes) = (c.upgrades, c.apt_takes);
                        drop(c);
                        thread::sleep(takes);
                        answer
                            .map(String::from)
                            .ok_or_else(|| io::Error::other("exit status 100"))
                    }
                    "dpkg-query" => Ok(c.packages.clone()),
                    "ip" => Ok(c.addresses.into()),
                    other => panic!("unknown command {other}"),
                }
            }),
        }
    }

    fn checks(&self) -> Checks {
        checks::checks(&self.host(), NOW)
    }

    /// Every file under the root with its content.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.insert(path.clone(), fs::read(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(self.dir.path(), &mut out);
        out
    }

    fn configure(&self, api: &str) {
        self.write(
            CONFIG,
            &format!(r#"{{"api_url":"{api}","token":"one-use-token","barking":"0.18.0"}}"#),
        );
    }
}

const ALL_OK: Checks = Checks {
    no_ssh_server: Check::Ok,
    no_open_account: Check::Ok,
    ports_as_expected: Check::Ok,
    files_unchanged: Check::Ok,
    gate_seed_days: Some(30),
};

/// What a first report leaves, with the updates read at `NOW`.
fn previous(host: &Host) -> Previous {
    let mut previous = Previous::new("0.18.0".into());
    previous.updates = Some(Updates::read(host, None, None).unwrap());
    let (report, previous) = measure::report(host, &previous, NOW);
    report.unwrap();
    previous
}

// ---- Measures ----

#[test]
fn measures_a_known_machine() {
    let m = Machine::new();
    let host = Host {
        clock: Box::new(|| NOW),
        ..m.host()
    };
    let previous = previous(&host);
    // A minute later: 40 busy ticks out of 200, and some traffic.
    m.write("/proc/stat", "cpu  1020 0 510 8150 110 0 55 5 0 0\n");
    m.write("/proc/uptime", "86460.99 170100.00\n");
    let dev = m.read("/proc/net/dev");
    m.write(
        "/proc/net/dev",
        &dev.replace(" 10000 ", " 15000 ")
            .replace(" 20000 ", " 20700 ")
            .replace("777777", "999999"),
    );
    m.write("/run/reboot-required", "");
    let (report, _) = measure::report(&host, &previous, NOW + 60);
    let report = report.unwrap();
    // The disk is the one the test runs on.
    let disk = report.disk_percent;
    assert!((1..=100).contains(&disk), "{disk}");
    assert_eq!(
        report,
        Report {
            version: 1,
            sent_at: NOW + 60,
            cpu_percent: 20,
            memory_percent: 40,
            disk_percent: disk,
            received_bytes: 5000,
            sent_bytes: 700,
            uptime_secs: 86_460,
            system: System {
                debian: "13.6".into(),
                security_updates: 2,
                security_updates_since: Some(NOW),
                restart_needed: true,
            },
            services: Services {
                barking: "0.18.0".into(),
                agent: env!("CARGO_PKG_VERSION").into(),
                node: Service {
                    running: true,
                    restarts: 0,
                    recent_restarts: 0,
                },
                gate: Service {
                    running: true,
                    restarts: 2,
                    recent_restarts: 0,
                },
            },
            checks: ALL_OK,
        }
    );
}

#[test]
fn each_interface_counts_for_itself() {
    let m = Machine::new();
    let host = m.host();
    let titles = "Inter-| Receive | Transmit\n face |bytes |bytes\n";
    let write = |interfaces: &[(&str, u64, u64)]| {
        let mut text = titles.to_string();
        for (name, received, sent) in interfaces {
            text += &format!("  {name}: {received} 0 0 0 0 0 0 0 {sent} 0 0 0 0 0 0 0\n");
        }
        m.write("/proc/net/dev", &text);
    };
    write(&[
        ("lo", 9, 9),
        ("ens3", 1000, 2000),
        ("ens4", 500_000, 500_000),
    ]);
    let mut previous = previous(&host);
    let mut traffic = || {
        let (report, next) = measure::report(&host, &previous, NOW + 60);
        previous = next;
        let report = report.unwrap();
        (report.received_bytes, report.sent_bytes)
    };
    // One disappears.
    write(&[("ens3", 1010, 2020)]);
    assert_eq!(traffic(), (10, 20));
    // It comes back: its traffic since the last report is unknown.
    write(&[("ens3", 1020, 2040), ("ens4", 600_000, 600_000)]);
    assert_eq!(traffic(), (10, 20));
    // It starts again from 0.
    write(&[("ens3", 1030, 2060), ("ens4", 5, 600_001)]);
    assert_eq!(traffic(), (10, 20));
    write(&[("ens3", 1040, 2080), ("ens4", 6, 600_002)]);
    assert_eq!(traffic(), (11, 21));
    // A list without any interface, not even `lo`, says nothing.
    for text in ["", titles] {
        m.write("/proc/net/dev", text);
        let error = measure::report(&host, &previous, NOW + 60).0.unwrap_err();
        assert!(error.to_string().contains("/proc/net/dev"), "{error}");
    }
}

#[test]
fn counters_that_go_backwards_are_a_new_baseline() {
    let m = Machine::new();
    let host = m.host();
    m.set(|c| c.node_restarts = 5);
    let previous = previous(&host);
    m.set(|c| c.node_restarts = 1);
    m.write("/proc/stat", "cpu  10 0 10 80 0 0 0 0 0 0\n");
    let dev = m.read("/proc/net/dev");
    m.write(
        "/proc/net/dev",
        &dev.replace(" 10000 ", " 7 ").replace(" 20000 ", " 7 "),
    );
    let (report, previous) = measure::report(&host, &previous, NOW + 60);
    let report = report.unwrap();
    assert_eq!((report.received_bytes, report.sent_bytes), (0, 0));
    assert_eq!(report.cpu_percent, 0);
    assert_eq!(report.services.node.restarts, 1);
    assert_eq!(report.services.node.recent_restarts, 0);
    m.set(|c| c.node_restarts = 2);
    let (report, _) = measure::report(&host, &previous, NOW + 120);
    assert_eq!(report.unwrap().services.node.recent_restarts, 1);
}

#[test]
fn a_load_without_a_baseline_is_measured_over_a_short_moment() {
    let m = Machine::new();
    let host = m.host();
    let high = previous(&host);
    let mut none = Previous::new("0.18.0".into());
    none.updates = high.updates;
    // Counters that move, half busy, below those of `high`.
    let (stat, tmp) = (m.path("/proc/stat"), m.path("/proc/stat.tmp"));
    let (stop, stopped) = mpsc::channel::<()>();
    let write = move |tick: u32| {
        fs::write(&tmp, format!("cpu  {tick} 0 0 {tick} 0 0 0 0 0 0\n")).unwrap();
        fs::rename(&tmp, &stat).unwrap();
    };
    write(1);
    let clock = thread::spawn(move || {
        for tick in 2.. {
            if stopped.recv_timeout(Duration::from_millis(5)) != Err(RecvTimeoutError::Timeout) {
                break;
            }
            write(tick);
        }
    });
    for previous in [none, high] {
        until("the load is measured", || {
            let (report, _) = measure::report(&host, &previous, NOW + 60);
            let load = report.unwrap().cpu_percent;
            // On a busy computer, the counters may not move for a moment.
            assert!([0, 50].contains(&load), "{load}");
            load == 50
        });
    }
    drop(stop);
    clock.join().unwrap();
}

#[test]
fn three_restarts_in_ten_minutes_are_recent() {
    let m = Machine::new();
    let host = m.host();
    m.set(|c| c.node_restarts = 4);
    // Restarts from before the agent's start have no date: not recent.
    let mut previous = previous(&host);
    let mut recent = |restarts: u32, minute: i64| {
        m.set(|c| c.node_restarts = restarts);
        let (report, next) = measure::report(&host, &previous, NOW + minute * 60);
        previous = next;
        report.unwrap().services.node.recent_restarts
    };
    assert_eq!(recent(5, 1), 1);
    assert_eq!(recent(7, 5), 3);
    assert_eq!(recent(7, 10), 3);
    assert_eq!(recent(7, 11), 2);
    assert_eq!(recent(7, 15), 0);
}

#[test]
fn a_figure_that_cannot_be_read_stops_the_report_and_is_named() {
    for (path, broken) in [
        ("/proc/stat", "cpu 1 2\n"),
        ("/proc/meminfo", "MemTotal: 0 kB\nMemAvailable: 0 kB\n"),
        ("/proc/net/dev", "Inter-| Receive\n face |bytes\n ens3: x\n"),
        ("/proc/uptime", "\n"),
        ("/etc/debian_version", "\n"),
    ] {
        let m = Machine::new();
        let host = m.host();
        let previous = previous(&host);
        m.write(path, broken);
        let error = measure::report(&host, &previous, NOW + 60).0.unwrap_err();
        assert!(error.to_string().contains(path), "{error}");
        fs::remove_file(m.path(path)).unwrap();
        let error = measure::report(&host, &previous, NOW + 60).0.unwrap_err();
        assert!(error.to_string().contains(path), "{error}");
    }
}

#[test]
fn traffic_during_a_failed_report_is_in_the_next_one() {
    let m = Machine::new();
    let host = m.host();
    let before = previous(&host);
    let dev = m.read("/proc/net/dev");
    m.write("/proc/net/dev", &dev.replace(" 10000 ", " 15000 "));
    m.write("/etc/debian_version", "");
    let (report, before) = measure::report(&host, &before, NOW + 60);
    report.unwrap_err();
    m.write("/etc/debian_version", "13.6\n");
    let (report, _) = measure::report(&host, &before, NOW + 120);
    assert_eq!(report.unwrap().received_bytes, 5000);
}

#[test]
fn no_count_of_the_waiting_updates_no_report() {
    let m = Machine::new();
    let host = m.host();
    let mut previous = previous(&host);
    previous.updates = None;
    let (report, _) = measure::report(&host, &previous, NOW);
    let error = report.unwrap_err().to_string();
    assert!(error.contains("apt-get"), "{error}");
}

// ---- Checks ----

#[test]
fn a_locked_machine_has_no_alert() {
    assert_eq!(Machine::new().checks(), ALL_OK);
}

#[test]
fn an_ssh_server_is_an_alert() {
    for path in ["/usr/sbin/sshd", "/usr/sbin/dropbear"] {
        let m = Machine::new();
        assert_eq!(m.checks().no_ssh_server, Check::Ok);
        m.write(path, "");
        assert_eq!(m.checks().no_ssh_server, Check::Alert, "{path}");
    }
}

#[test]
fn a_tcp_listener_is_an_alert() {
    let tail = "00000000:00000000 00:00000000 00000000 0 0 1 1 0 100 0 0 10 0";
    let zero = "0".repeat(32);
    for (file, line) in [
        ("tcp", format!("2: 00000000:0016 00000000:0000 0A {tail}")),
        ("tcp", format!("2: 0A0200C0:9C41 00000000:0000 0A {tail}")),
        ("tcp6", format!("2: {zero}:0016 {zero}:0000 0A {tail}")),
        ("tcp6", "a line of another format".into()),
    ] {
        let m = Machine::new();
        assert_eq!(m.checks().no_ssh_server, Check::Ok);
        m.append(&format!("/proc/net/{file}"), &line);
        assert_eq!(m.checks().no_ssh_server, Check::Alert, "{line}");
    }
    let m = Machine::new();
    fs::remove_file(m.path("/proc/net/tcp")).unwrap();
    assert_eq!(m.checks().no_ssh_server, Check::Alert);
}

#[test]
fn an_account_with_a_password_is_an_alert() {
    for line in [
        "admin:$y$j9T$abc$def:20800:0:99999:7:::",
        // No password at all: anyone enters.
        "admin::20800:0:99999:7:::",
        "a line of another format",
    ] {
        let m = Machine::new();
        assert_eq!(m.checks().no_open_account, Check::Ok);
        m.append("/etc/shadow", line);
        assert_eq!(m.checks().no_open_account, Check::Alert, "{line}");
    }
    let m = Machine::new();
    fs::remove_file(m.path("/etc/shadow")).unwrap();
    assert_eq!(m.checks().no_open_account, Check::Alert);
}

#[test]
fn an_authorized_key_is_an_alert() {
    for path in [
        "/root/.ssh/authorized_keys",
        "/home/debian/.ssh/authorized_keys",
    ] {
        let m = Machine::new();
        m.write("/root/.bashrc", "");
        m.write("/home/debian/.ssh/known_hosts", "");
        assert_eq!(m.checks().no_open_account, Check::Ok);
        m.write(path, "");
        assert_eq!(m.checks().no_open_account, Check::Alert, "{path}");
    }
}

#[test]
fn a_missing_gate_port_is_an_alert() {
    for port in [":1151", ":1153"] {
        let m = Machine::new();
        assert_eq!(m.checks().ports_as_expected, Check::Ok);
        m.remove_line("/proc/net/udp6", port);
        assert_eq!(m.checks().ports_as_expected, Check::Alert, "{port}");
        // On loopback only, nobody reaches it.
        let hex = port.trim_start_matches(':');
        m.append(
            "/proc/net/udp",
            &format!("9: 0100007F:{hex} 00000000:0000 07 0:0 0:0 0 0 0 1 2 0 0"),
        );
        assert_eq!(m.checks().ports_as_expected, Check::Alert, "{port}");
    }
}

#[test]
fn another_udp_port_is_an_alert() {
    let m = Machine::new();
    // 53 on every address.
    m.append(
        "/proc/net/udp",
        "9: 00000000:0035 00000000:0000 07 0:0 0:0 0 0 0 1 2 0 0",
    );
    assert_eq!(m.checks().ports_as_expected, Check::Alert);
}

#[test]
fn a_changed_file_is_an_alert() {
    let m = Machine::new();
    assert_eq!(m.checks().files_unchanged, Check::Ok);
    m.append("/usr/local/bin/barking-gate", "and more");
    assert_eq!(m.checks().files_unchanged, Check::Alert);

    let m = Machine::new();
    fs::remove_file(m.path("/usr/local/bin/barking-gate")).unwrap();
    assert_eq!(m.checks().files_unchanged, Check::Alert);

    // A list that is empty or cut short proves nothing.
    for list in ["", "9e2edfaa  /usr/local/bin/barking-gate\n"] {
        let m = Machine::new();
        m.write("/etc/barking/files.sha256", list);
        assert_eq!(m.checks().files_unchanged, Check::Alert, "{list:?}");
    }
}

#[test]
fn the_seed_in_use_gives_its_age() {
    let m = Machine::new();
    m.write("/var/lib/barking-gate/seeds/20833.key", "unread");
    assert_eq!(m.checks().gate_seed_days, Some(0));
    for name in ["20833.key", "20803.key", "20700.key"] {
        fs::remove_file(m.path(&format!("/var/lib/barking-gate/seeds/{name}"))).unwrap();
    }
    assert_eq!(m.checks().gate_seed_days, None);
    fs::remove_dir_all(m.path("/var/lib/barking-gate")).unwrap();
    assert_eq!(m.checks().gate_seed_days, None);
}

#[test]
fn a_seed_name_is_read_as_the_gate_reads_it() {
    // Not `<start day>.key` in plain decimal: the gate refuses the folder.
    for name in ["+5.key", "0100.key", "x.key", ".key"] {
        let m = Machine::new();
        assert_eq!(m.checks().gate_seed_days, Some(30));
        m.write(&format!("/var/lib/barking-gate/seeds/{name}"), "unread");
        assert_eq!(m.checks().gate_seed_days, None, "{name}");
    }
}

// ---- A real HTTP server ----

#[derive(Clone, Debug)]
struct Request {
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl Request {
    fn enrolment(&self) -> Enrolment {
        assert_eq!(self.path, "/machines/v1/enrol");
        let e: Enrolment = serde_json::from_slice(&self.body).unwrap();
        self.verify(Kind::Enrolment, "", &e.public_key);
        assert_eq!(self.headers.get(MACHINE_HEADER), None);
        e
    }

    fn report(&self, public_key: &str) -> Report {
        assert_eq!(self.path, "/machines/v1/report");
        self.verify(Kind::Report, "machine-1", public_key);
        assert_eq!(self.headers[MACHINE_HEADER], "machine-1");
        serde_json::from_slice(&self.body).unwrap()
    }

    fn inventory(&self, public_key: &str) -> Inventory {
        assert_eq!(self.path, "/machines/v1/inventory");
        self.verify(Kind::Inventory, "machine-1", public_key);
        assert_eq!(self.headers[MACHINE_HEADER], "machine-1");
        serde_json::from_slice(&self.body).unwrap()
    }

    fn verify(&self, kind: Kind, machine: &str, public_key: &str) {
        let raw = data_encoding::BASE64URL_NOPAD
            .decode(public_key.as_bytes())
            .unwrap();
        let key = VerifyingKey::from_bytes(&raw.try_into().unwrap()).unwrap();
        let signature = &self.headers[SIGNATURE_HEADER];
        verify(kind, machine, &self.body, signature, &key).unwrap();
    }
}

enum Answer {
    /// Status, extra header lines, body.
    Http(u16, String, Vec<u8>),
    /// The connection closes without an answer.
    Dropped,
    /// A success whose body never comes.
    Unfinished,
}

fn empty(status: u16) -> Answer {
    Answer::Http(status, String::new(), vec![])
}

fn enrolled() -> Answer {
    Answer::Http(200, String::new(), br#"{"machine":"machine-1"}"#.to_vec())
}

struct Server {
    url: String,
    requests: mpsc::Receiver<Request>,
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let path = line.split(' ').nth(1)?.to_string();
    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        headers.insert(name.to_ascii_lowercase(), value.to_string());
    }
    let len = headers.get("content-length")?.parse().ok()?;
    let mut body = vec![0; len];
    reader.read_exact(&mut body).ok()?;
    Some(Request {
        path,
        headers,
        body,
    })
}

impl Server {
    /// `answer` gets each request and its number on its path, from 0.
    fn start(answer: impl Fn(&Request, usize) -> Answer + Send + 'static) -> Server {
        Server::start_on(TcpListener::bind("127.0.0.1:0").unwrap(), answer)
    }

    fn start_on(
        listener: TcpListener,
        answer: impl Fn(&Request, usize) -> Answer + Send + 'static,
    ) -> Server {
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, requests) = mpsc::channel();
        thread::spawn(move || {
            let mut seen = BTreeMap::<String, usize>::new();
            let mut unfinished = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let Some(request) = read_request(&stream) else {
                    continue;
                };
                let n = seen.entry(request.path.clone()).or_default();
                let answer = answer(&request, *n);
                *n += 1;
                if tx.send(request).is_err() {
                    return;
                }
                match answer {
                    Answer::Http(status, headers, body) => {
                        // The agent may hang up before the end of a long body.
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {status} X\r\ncontent-length: {}\r\n{headers}\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(&body);
                    }
                    Answer::Dropped => {}
                    Answer::Unfinished => {
                        let _ = stream.write_all(b"HTTP/1.1 200 X\r\ncontent-length: 9\r\n\r\n");
                        unfinished.push(stream);
                    }
                }
            }
        });
        Server { url, requests }
    }

    fn next(&self) -> Request {
        self.requests.recv_timeout(WAIT).expect("a request")
    }

    /// The next request on `path`, skipping the others.
    fn next_on(&self, path: &str) -> Request {
        let start = Instant::now();
        while start.elapsed() < WAIT {
            let request = self.next();
            if request.path == path {
                return request;
            }
        }
        panic!("no request on {path}");
    }

    fn next_report(&self) -> Request {
        self.next_on("/machines/v1/report")
    }

    /// Requests that arrived and were not read yet.
    fn waiting(&self) -> Vec<Request> {
        self.requests.try_iter().collect()
    }
}

/// A port that refuses connections. The connection kept open on it holds it:
/// the system gives it to nobody else, and if a process still took it by its
/// number, `open` would fail.
struct ClosedPort {
    address: std::net::SocketAddr,
    _held: [TcpStream; 2],
}

impl ClosedPort {
    fn new() -> ClosedPort {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = TcpStream::connect(address).unwrap();
        let (server, _) = listener.accept().unwrap();
        ClosedPort {
            address,
            _held: [client, server],
        }
    }

    fn open(self) -> TcpListener {
        TcpListener::bind(self.address).unwrap()
    }
}

/// Enrols, then accepts everything.
fn accept_all() -> Server {
    Server::start(|r, _| match r.path.as_str() {
        "/machines/v1/enrol" => enrolled(),
        _ => empty(204),
    })
}

// ---- A running agent ----

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Agent {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<JoinHandle<Option<io::Error>>>,
    logs: Logs,
}

const MINUTE: Duration = Duration::from_millis(50);
const HOUR: Duration = Duration::from_secs(3600);
const PERIODS: Periods = Periods {
    report: MINUTE,
    hourly: Duration::from_millis(100),
    inventory: HOUR,
};

impl Agent {
    /// A minute lasts 50 ms and an hour 100 ms; the day never ends.
    fn start(machine: &Machine) -> Agent {
        Agent::start_with(machine, PERIODS)
    }

    fn start_with(machine: &Machine, periods: Periods) -> Agent {
        let host = machine.host();
        let logs = Logs::default();
        let writer = logs.clone();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let thread = thread::spawn(move || {
            let subscriber = tracing_subscriber::fmt()
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .finish();
            let logs = tracing::Dispatch::new(subscriber);
            let _guard = tracing::dispatcher::set_default(&logs);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                // The measures run on threads of their own.
                .on_thread_start(move || {
                    std::mem::forget(tracing::dispatcher::set_default(&logs));
                })
                .build()
                .unwrap();
            let error = runtime.block_on(async {
                tokio::select! {
                    end = barking_agent::run(host, CONFIG, periods) => match end {
                        Err(e) => Some(e),
                        Ok(never) => match never {},
                    },
                    _ = stopped => None,
                }
            });
            // A fake command may still be running.
            runtime.shutdown_background();
            error
        });
        Agent {
            stop: Some(stop),
            thread: Some(thread),
            logs,
        }
    }

    fn logs(&self) -> String {
        String::from_utf8(self.logs.0.lock().unwrap().clone()).unwrap()
    }

    /// The error of an agent that ends by itself.
    fn error(mut self) -> String {
        until("the agent ends", || {
            self.thread.as_ref().unwrap().is_finished()
        });
        let end = self.thread.take().unwrap().join().unwrap();
        end.expect("an error").to_string()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < WAIT, "{what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn has_token(m: &Machine) -> bool {
    let config: serde_json::Value = serde_json::from_str(&m.read(CONFIG)).unwrap();
    assert_eq!(config["barking"], "0.18.0");
    config.get("token").is_some()
}

/// The agent writes apart from its reports: one may come before the files.
fn until_enrolment_is_kept(m: &Machine) {
    until("the identifier is stored", || {
        m.path("/var/lib/barking-agent/machine").exists()
    });
    until("the token is removed", || !has_token(m));
}

#[test]
fn enrols_once_then_forgets_the_token() {
    let m = Machine::new();
    let api = Server::start(|r, n| match (r.path.as_str(), n) {
        ("/machines/v1/enrol", 0) => Answer::Dropped,
        ("/machines/v1/enrol", 1) => empty(503),
        ("/machines/v1/enrol", _) => enrolled(),
        _ => empty(204),
    });
    m.configure(&api.url);
    let agent = Agent::start(&m);
    let first = api.next().enrolment();
    assert_eq!(api.next().enrolment(), first);
    assert_eq!(api.next().enrolment(), first);
    assert_eq!(first.token, "one-use-token");
    assert_eq!((&*first.node_id, &*first.gate_id), ("node-id", "gate-id"));
    let expected: Vec<std::net::IpAddr> = vec![
        "192.0.2.10".parse().unwrap(),
        "2001:db8::10".parse().unwrap(),
    ];
    assert_eq!(first.addresses, expected);
    assert_eq!(first.barking, "0.18.0");
    assert_eq!(first.agent, env!("CARGO_PKG_VERSION"));

    let report = api.next_report().report(&first.public_key);
    assert_eq!(report.checks.no_ssh_server, Check::Ok);
    until_enrolment_is_kept(&m);
    let key_file = m.path("/var/lib/barking-agent/key");
    let mode = fs::metadata(&key_file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let mode = fs::metadata(m.path(CONFIG)).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let logs = agent.logs();
    assert!(logs.contains("enrol"), "{logs}");
    assert!(!logs.contains("one-use-token"), "{logs}");
    assert!(!logs.contains(m.read("/var/lib/barking-agent/key").trim()));
    drop(agent);

    // The next start keeps the key and the identifier.
    let _ = api.waiting();
    let _agent = Agent::start(&m);
    for _ in 0..3 {
        let request = api.next();
        assert_ne!(request.path, "/machines/v1/enrol");
    }
    api.next_report().report(&first.public_key);
}

#[test]
fn a_bad_answer_to_an_enrolment_is_not_an_identifier() {
    let m = Machine::new();
    let api = Server::start(|r, n| match (r.path.as_str(), n) {
        ("/machines/v1/enrol", 0) => {
            let long = format!(r#"{{"machine":"machine-1"{}}}"#, " ".repeat(5000));
            Answer::Http(200, String::new(), long.into())
        }
        ("/machines/v1/enrol", 1) => {
            Answer::Http(200, String::new(), br#"{"machine":"a\u0000b"}"#.to_vec())
        }
        ("/machines/v1/enrol", 2) => {
            Answer::Http(200, String::new(), br#"{"secret-answer":1}"#.to_vec())
        }
        ("/machines/v1/enrol", 3) => Answer::Http(307, "location: /other\r\n".into(), vec![]),
        ("/machines/v1/enrol", _) => enrolled(),
        _ => empty(204),
    });
    m.configure(&api.url);
    let agent = Agent::start(&m);
    for _ in 0..5 {
        api.next().enrolment();
    }
    api.next_report();
    assert!(!agent.logs().contains("secret-answer"));
}

#[test]
fn no_public_address_no_enrolment() {
    let m = Machine::new();
    m.set(|c| {
        c.addresses = r#"[{"addr_info":[
            {"family":"inet","local":"10.0.0.5","scope":"global"},
            {"family":"inet6","local":"fe80::1","scope":"link"}]}]"#;
    });
    let api = accept_all();
    m.configure(&api.url);
    let agent = Agent::start(&m);
    until("the log says why", || agent.logs().contains("address"));
    assert!(api.waiting().is_empty());
    m.set(|c| c.addresses = ADDRESSES);
    api.next().enrolment();
}

#[test]
fn a_malformed_key_is_never_replaced() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    m.write("/var/lib/barking-agent/key", "half a k");
    let error = Agent::start(&m).error();
    assert!(error.contains("/var/lib/barking-agent/key"), "{error}");
    assert!(!error.contains("half a k"), "{error}");
    assert_eq!(m.read("/var/lib/barking-agent/key"), "half a k");
    assert!(api.waiting().is_empty());
}

#[test]
fn a_setting_that_is_not_known_is_refused() {
    let m = Machine::new();
    m.write(
        CONFIG,
        r#"{"api_url":"https://api.example.org","watcher_url":"https://watcher.example.org","token":"one-use-token","barking":"0.18.0"}"#,
    );
    let error = Agent::start(&m).error();
    assert!(error.contains(CONFIG), "{error}");
    assert!(!error.contains("one-use-token"), "{error}");
}

#[test]
fn a_missing_key_is_not_made_again_on_an_enrolled_machine() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    m.write("/var/lib/barking-agent/machine", "machine-1\n");
    let error = Agent::start(&m).error();
    assert!(error.contains("/var/lib/barking-agent/key"), "{error}");
    assert!(!m.path("/var/lib/barking-agent/key").exists());
}

#[test]
fn the_identifier_is_stored_at_once() {
    let m = Machine::new();
    // Neither the first count of updates nor the first report comes in time.
    m.set(|c| c.apt_takes = 2 * WAIT);
    let api = accept_all();
    m.configure(&api.url);
    let periods = Periods {
        report: HOUR,
        ..PERIODS
    };
    let _agent = Agent::start_with(&m, periods);
    until("the token is removed", || !has_token(&m));
    assert_eq!(m.read("/var/lib/barking-agent/machine"), "machine-1\n");
}

#[test]
fn only_https_or_loopback() {
    for (url, accepted) in [
        ("http://192.0.2.1", false),
        ("http://api.example.org", false),
        ("http://127.0.0.1.example.org", false),
        ("ftp://127.0.0.1", false),
        ("not a url", false),
        ("https://api.example.org", true),
        ("https://api.example.org/base/", true),
        ("http://127.0.0.1:8080", true),
        ("http://[::1]:8080", true),
        ("http://localhost:8080", true),
    ] {
        let got = barking_agent::send::endpoint(url, "report");
        assert_eq!(got.is_ok(), accepted, "{url}");
    }
    let url = barking_agent::send::endpoint("https://api.example.org/base/", "report").unwrap();
    assert_eq!(
        url.as_str(),
        "https://api.example.org/base/machines/v1/report"
    );
}

#[test]
fn the_inventory_is_sent_once_until_it_changes() {
    let m = Machine::new();
    let api = Server::start(|r, n| match (r.path.as_str(), n) {
        ("/machines/v1/enrol", _) => enrolled(),
        ("/machines/v1/inventory", 0) => empty(500),
        _ => empty(204),
    });
    m.configure(&api.url);
    let _agent = Agent::start(&m);
    let key = api.next().enrolment().public_key;
    let package = |name: &str, version: &str, source: &str, source_version: &str| Package {
        name: name.into(),
        version: version.into(),
        source: source.into(),
        source_version: source_version.into(),
    };
    let refused = api.next_on("/machines/v1/inventory").inventory(&key);
    assert_eq!(refused.version, 1);
    assert_eq!(refused.running_kernel, "6.12.57+deb13-amd64");
    assert_eq!(
        refused.packages,
        [
            package("libssl3t64", "3.5.1-1", "openssl", "3.5.1-1"),
            package("bash", "5.2.37-2+b10", "bash", "5.2.37-2"),
        ]
    );
    // Refused: sent again. Accepted: not again, over several "hours".
    let accepted = api.next_on("/machines/v1/inventory").inventory(&key);
    assert_eq!(accepted.packages, refused.packages);
    for _ in 0..8 {
        assert_eq!(api.next().path, "/machines/v1/report");
    }
    m.set(|c| c.packages = PACKAGES.replace("3.5.1-1", "3.5.1-2"));
    let changed = api.next_on("/machines/v1/inventory").inventory(&key);
    assert_eq!(changed.packages[0].version, "3.5.1-2");
    m.write("/proc/sys/kernel/osrelease", "6.12.60+deb13-amd64\n");
    let changed = api.next_on("/machines/v1/inventory").inventory(&key);
    assert_eq!(changed.running_kernel, "6.12.60+deb13-amd64");
}

#[test]
fn a_package_left_half_installed_stays_in_the_inventory() {
    let m = Machine::new();
    let host = m.host();
    let on_disk = [
        "installed",
        "half-configured",
        "unpacked",
        "half-installed",
        "triggers-awaited",
        "triggers-pending",
        // One that dpkg would add.
        "half-something",
    ];
    for state in on_disk {
        m.set(|c| c.packages = PACKAGES.replacen("installed", state, 1));
        let inventory = measure::inventory(&host, NOW).unwrap();
        let first = &inventory.packages[0];
        assert_eq!(first.name, "libssl3t64", "{state}");
        assert_eq!(first.version, "3.5.1-1", "{state}");
        assert_eq!(inventory.packages.len(), 2, "{state}");
    }
    // Nothing on the disk, or nothing known of it: the others are listed.
    let gone = [
        "not-installed|libssl3t64|3.5.1-1|openssl|3.5.1-1",
        "config-files|libssl3t64|3.5.1-1|openssl|3.5.1-1",
        "half-installed|libssl3t64||libssl3t64|",
    ];
    for line in gone {
        let rest = PACKAGES.split_once('\n').unwrap().1;
        m.set(|c| c.packages = format!("{line}\n{rest}"));
        let inventory = measure::inventory(&host, NOW).unwrap();
        let names: Vec<_> = inventory.packages.iter().map(|p| &*p.name).collect();
        assert_eq!(names, ["bash"], "{line}");
    }
}

#[test]
fn the_inventory_is_sent_again_every_day() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    let periods = Periods {
        inventory: 10 * MINUTE,
        ..PERIODS
    };
    let _agent = Agent::start_with(&m, periods);
    let first = api.next_on("/machines/v1/inventory");
    let at = Instant::now();
    let second = api.next_on("/machines/v1/inventory");
    assert!(at.elapsed() > 4 * MINUTE, "{:?}", at.elapsed());
    let packages = |r: Request| {
        serde_json::from_slice::<Inventory>(&r.body)
            .unwrap()
            .packages
    };
    assert_eq!(packages(first), packages(second));
}

#[test]
fn reports_made_while_the_api_is_down_are_lost() {
    // Enrolled before the outage.
    let m = Machine::new();
    let key = data_encoding::BASE64URL_NOPAD.encode(&[7; 32]);
    m.write("/var/lib/barking-agent/key", &format!("{key}\n"));
    m.write("/var/lib/barking-agent/machine", "machine-1\n");
    let port = ClosedPort::new();
    m.configure(&format!("http://{}", port.address));
    let agent = Agent::start(&m);
    let lost = |refused: bool| {
        let logs = agent.logs();
        let lost = logs.lines().filter(|l| l.contains("report not received"));
        lost.filter(|l| l.contains("Connection refused") == refused)
            .count()
    };
    // Reports made from now on have a later date than those made before.
    let jump = |days: i64| {
        m.clock_error.store(2 * days * DAY, Ordering::SeqCst);
        barking_agent::unix_now() + (2 * days - 1) * DAY
    };
    let made_after = |api: &Server, date: i64| {
        let report: Report = serde_json::from_slice(&api.next_report().body).unwrap();
        assert!(report.sent_at >= date, "{} < {date}", report.sent_at);
    };

    // First the port is closed. The second refusal after the jump is that of
    // a report made after it.
    until("a report is refused", || lost(true) > 0);
    let date = jump(1);
    let before = lost(true);
    until("later reports are refused", || lost(true) > before + 1);

    // Then the server hangs up without an answer.
    let down = Arc::new(AtomicBool::new(true));
    let api_down = down.clone();
    let api = Server::start_on(port.open(), move |_, _| {
        if api_down.load(Ordering::SeqCst) {
            Answer::Dropped
        } else {
            empty(204)
        }
    });
    for _ in 0..3 {
        made_after(&api, date);
    }
    until("a report has no answer", || lost(false) > 0);
    let date = jump(2);
    next_after(&api, date);

    // The API is back.
    down.store(false, Ordering::SeqCst);
    for _ in 0..4 {
        made_after(&api, date);
    }
}

#[test]
fn the_body_of_an_answer_is_not_waited_for() {
    let m = Machine::new();
    let api = Server::start(|r, _| match r.path.as_str() {
        "/machines/v1/enrol" => enrolled(),
        _ => Answer::Unfinished,
    });
    m.configure(&api.url);
    let _agent = Agent::start(&m);
    for _ in 0..3 {
        api.next_report();
    }
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn reports_when_nothing_can_be_written() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    let state = m.path("/var/lib/barking-agent");
    let etc = m.path("/etc/barking");
    // Only the key could be written before the disk was full. Root writes in
    // a read-only directory all the same: there, only the reports are checked.
    let agent = Agent::start(&m);
    api.next_report();
    until_enrolment_is_kept(&m);
    // The last write: none is left to land after the agent stops.
    until("the date is stored", || m.path(SINCE).exists());
    drop(agent);
    m.configure(&api.url);
    fs::remove_file(state.join("machine")).unwrap();
    fs::remove_file(m.path(SINCE)).unwrap();
    set_mode(&state, 0o500);
    set_mode(&etc, 0o500);
    let read_only = fs::write(state.join("probe"), "").is_err();
    let _ = api.waiting();

    let agent = Agent::start(&m);
    let key = api.next().enrolment().public_key;
    for _ in 0..3 {
        api.next_report().report(&key);
    }
    if read_only {
        until("the log names the identifier", || {
            agent.logs().contains("/var/lib/barking-agent/machine")
        });
        // Without an identifier on disk, the token is still needed.
        assert!(!state.join("machine").exists());
        assert!(has_token(&m));
        until("the log names the date", || agent.logs().contains(SINCE));
    }
    // Written as soon as the disk allows it.
    set_mode(&state, 0o700);
    until("the identifier is stored", || {
        state.join("machine").exists()
    });
    api.next_report().report(&key);
    set_mode(&etc, 0o700);
    until("the token is removed", || !has_token(&m));

    // Read-only after the enrolment.
    set_mode(&state, 0o500);
    set_mode(&etc, 0o500);
    let _ = api.waiting();
    for _ in 0..3 {
        api.next_report().report(&key);
    }
    set_mode(&state, 0o700);
    set_mode(&etc, 0o700);
}

#[test]
fn a_disk_that_hangs_does_not_stop_the_reports() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    // The key is there: the first write is the identifier.
    let key = data_encoding::BASE64URL_NOPAD.encode(&[7; 32]);
    m.write("/var/lib/barking-agent/key", &format!("{key}\n"));
    m.disk_hangs.store(true, Ordering::SeqCst);
    let _agent = Agent::start(&m);
    until("a write hangs", || m.hanging.load(Ordering::SeqCst) > 0);
    let _ = api.waiting();
    let counts = || {
        let c = m.commands.lock().unwrap();
        c.ran.iter().filter(|r| r.starts_with("apt-get")).count()
    };
    let before = counts();
    for _ in 0..8 {
        api.next_report();
    }
    until("the updates are still counted", || counts() > before + 2);
    assert_eq!(m.hanging.load(Ordering::SeqCst), 1);
    // The disk is back: all is written.
    m.disk_hangs.store(false, Ordering::SeqCst);
    until("the token is removed", || !has_token(&m));
    until("the date is stored", || m.path(SINCE).exists());
    assert_eq!(m.read("/var/lib/barking-agent/machine"), "machine-1\n");
}

#[test]
fn an_answer_changes_nothing() {
    let m = Machine::new();
    let body = format!(
        r#"{{"version":"9.9.9","command":"reboot","padding":"{}"}}"#,
        "x".repeat(1 << 20)
    );
    let api = Server::start(move |r, _| match r.path.as_str() {
        "/machines/v1/enrol" => enrolled(),
        _ => Answer::Http(200, String::new(), body.clone().into()),
    });
    m.configure(&api.url);
    let _agent = Agent::start(&m);
    let key = api.next().enrolment().public_key;
    let before = api.next_report().report(&key);
    until("the last write", || m.path(SINCE).exists());
    let files = m.files();
    for _ in 0..4 {
        let after = api.next_report().report(&key);
        assert_eq!(after.services, before.services);
        assert_eq!(after.checks, before.checks);
    }
    assert_eq!(m.files(), files);
    let known = ["systemctl show ", "apt-get -s ", "dpkg-query -W ", "ip -j "];
    for command in &m.commands.lock().unwrap().ran {
        assert!(known.iter().any(|k| command.starts_with(k)), "{command}");
    }
}

#[test]
fn a_stuck_apt_does_not_delay_the_reports() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    let agent = Agent::start(&m);
    api.next_report();
    m.set(|c| {
        c.apt_takes = Duration::from_secs(3);
        c.ran.clear();
    });
    let apt_runs = || {
        let c = m.commands.lock().unwrap();
        c.ran.iter().filter(|r| r.starts_with("apt-get")).count()
    };
    until("apt-get runs", || apt_runs() == 1);
    let _ = api.waiting();
    for _ in 0..5 {
        api.next_report();
    }
    assert_eq!(apt_runs(), 1, "the reports waited for apt-get");
    drop(agent);
}

#[test]
fn a_failed_apt_is_tried_again_and_no_figure_is_made_up() {
    let m = Machine::new();
    m.set(|c| c.upgrades = None);
    let api = accept_all();
    m.configure(&api.url);
    let agent = Agent::start(&m);
    until("the log names the source", || {
        agent.logs().matches("apt-get").count() >= 3
    });
    assert!(
        api.waiting()
            .iter()
            .all(|r| r.path != "/machines/v1/report")
    );
    m.set(|c| c.upgrades = Some(UPGRADES));
    let report: Report = serde_json::from_slice(&api.next_report().body).unwrap();
    assert_eq!(report.system.security_updates, 2);
}

/// The date of the waiting updates in the next report that `accept` takes.
fn next_since(api: &Server, accept: impl Fn(&System) -> bool) -> Option<i64> {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        let report: Report = serde_json::from_slice(&api.next_report().body).unwrap();
        if accept(&report.system) {
            return report.system.security_updates_since;
        }
    }
    panic!("no such report");
}

#[test]
fn the_date_of_waiting_updates_survives_a_restart() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    let started = barking_agent::unix_now();
    let agent = Agent::start(&m);
    let since = next_since(&api, |_| true).unwrap();
    assert!(since >= started);
    until("the date is stored", || m.path(SINCE).exists());
    drop(agent);
    assert_eq!(m.read(SINCE), format!("{since}\n"));

    // Stored long ago.
    let old = started - 8 * 86_400;
    m.write(SINCE, &format!("{old}\n"));
    let _ = api.waiting();
    let _agent = Agent::start(&m);
    for _ in 0..4 {
        assert_eq!(next_since(&api, |_| true), Some(old));
    }

    // Installed, then new ones wait: another date.
    m.set(|c| c.upgrades = Some(""));
    next_since(&api, |s| s.security_updates == 0);
    until("the date is removed", || !m.path(SINCE).exists());
    m.set(|c| c.upgrades = Some(UPGRADES));
    let new = next_since(&api, |s| s.security_updates == 2).unwrap();
    assert!(new >= started);
    until("the new date is stored", || m.path(SINCE).exists());
    assert_eq!(m.read(SINCE), format!("{new}\n"));
}

#[test]
fn updates_installed_while_the_agent_was_stopped_leave_no_date() {
    let m = Machine::new();
    m.set(|c| c.upgrades = Some(""));
    m.write(SINCE, "1700000000\n");
    let api = accept_all();
    m.configure(&api.url);
    let _agent = Agent::start(&m);
    assert_eq!(next_since(&api, |_| true), None);
    until("the date is removed", || !m.path(SINCE).exists());
}

/// Counts of updates an hour apart: none comes during a test after the first.
const ONE_COUNT: Periods = Periods {
    hourly: HOUR,
    ..PERIODS
};
const DAY: i64 = 86_400;

/// The next report made after `now` by its own clock.
fn next_after(api: &Server, now: i64) -> Report {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        let report: Report = serde_json::from_slice(&api.next_report().body).unwrap();
        if report.sent_at >= now {
            return report;
        }
    }
    panic!("no report after {now}");
}

#[test]
fn a_clock_that_jumps_forward_does_not_stop_the_reports() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    let old = barking_agent::unix_now() - 8 * DAY;
    m.write(SINCE, &format!("{old}\n"));
    let agent = Agent::start_with(&m, ONE_COUNT);
    api.next_report();
    m.clock_error.store(2 * DAY, Ordering::SeqCst);
    let jumped = barking_agent::unix_now() + DAY;
    for _ in 0..4 {
        let report = next_after(&api, jumped);
        // A date from the disk was right: it does not move with the clock.
        assert_eq!(report.system.security_updates_since, Some(old));
    }
    assert!(!agent.logs().contains("no report"), "{}", agent.logs());
}

#[test]
fn a_date_given_by_a_wrong_clock_is_corrected() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    let started = barking_agent::unix_now();
    m.clock_error.store(-30 * DAY, Ordering::SeqCst);
    let _agent = Agent::start_with(&m, ONE_COUNT);
    let wrong = next_since(&api, |_| true).unwrap();
    assert!(wrong < started - 29 * DAY);
    until("the date is stored", || m.path(SINCE).exists());
    m.clock_error.store(0, Ordering::SeqCst);
    // Whole seconds are compared: one or two may be lost.
    let right = started - 2..=started + 10;
    for _ in 0..4 {
        let since = next_after(&api, started).system.security_updates_since;
        assert!(right.contains(&since.unwrap()), "{since:?}, {started}");
    }
    until("the right date is stored", || {
        right.contains(&m.read(SINCE).trim().parse().unwrap())
    });
}

#[test]
fn a_stored_date_survives_a_start_with_a_clock_in_the_past() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    let started = barking_agent::unix_now();
    let stored = started - 8 * DAY;
    m.write(SINCE, &format!("{stored}\n"));
    m.clock_error.store(-30 * DAY, Ordering::SeqCst);
    let _agent = Agent::start_with(&m, ONE_COUNT);
    for _ in 0..8 {
        let since = next_since(&api, |_| true).unwrap();
        assert!(since < started - 29 * DAY, "{since}");
        assert_eq!(m.read(SINCE), format!("{stored}\n"));
    }
    m.clock_error.store(0, Ordering::SeqCst);
    for _ in 0..8 {
        let since = next_after(&api, started).system.security_updates_since;
        assert_eq!(since, Some(stored));
    }
    assert_eq!(m.read(SINCE), format!("{stored}\n"));
}

#[test]
fn a_date_left_by_a_fast_clock_is_replaced() {
    let m = Machine::new();
    let api = accept_all();
    m.configure(&api.url);
    let started = barking_agent::unix_now();
    m.write(SINCE, &format!("{}\n", started + 30 * DAY));
    let _agent = Agent::start(&m);
    let since = next_since(&api, |_| true).unwrap();
    assert!((started..=started + 10).contains(&since), "{since}");
    until("the right date is stored", || {
        m.read(SINCE) == format!("{since}\n")
    });
}

#[test]
fn the_reason_of_a_failed_check_is_logged_once() {
    let m = Machine::new();
    fs::remove_file(m.path("/usr/local/bin/barking-gate")).unwrap();
    let api = accept_all();
    m.configure(&api.url);
    let agent = Agent::start(&m);
    for _ in 0..8 {
        api.next_report();
    }
    let logs = agent.logs();
    let reasons = logs.matches("/usr/local/bin/barking-gate").count();
    assert_eq!(reasons, 1, "{logs}");
    // Another failure is news.
    fs::remove_file(m.path("/etc/shadow")).unwrap();
    until("the log names it", || agent.logs().contains("/etc/shadow"));
    // Not one of the four checks, but its reason is not lost either.
    fs::remove_dir_all(m.path("/var/lib/barking-gate")).unwrap();
    until("the log names it", || {
        agent.logs().contains("/var/lib/barking-gate/seeds")
    });
}

#[test]
fn a_stored_date_that_makes_no_sense_counts_as_none() {
    let started = barking_agent::unix_now();
    for stored in ["".to_string(), "yesterday".into(), "-5\n".into()] {
        let m = Machine::new();
        m.write(SINCE, &stored);
        let api = accept_all();
        m.configure(&api.url);
        let _agent = Agent::start(&m);
        let since = next_since(&api, |_| true).unwrap();
        assert!(
            (started..=barking_agent::unix_now()).contains(&since),
            "{stored:?}"
        );
        until("the date is replaced", || {
            m.read(SINCE) == format!("{since}\n")
        });
    }
}

// ---- The public page ----

/// The paths of `value`'s fields, those of a list under `name[]`. An empty
/// list would hide its fields.
fn fields(prefix: &str, value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (name, value) in map {
                let dot = if prefix.is_empty() { "" } else { "." };
                fields(&format!("{prefix}{dot}{name}"), value, out);
            }
        }
        serde_json::Value::Array(list) if list.first().is_some_and(|v| v.is_object()) => {
            fields(&format!("{prefix}[]"), &list[0], out);
        }
        _ => out.push(prefix.to_owned()),
    }
}

/// The names in backticks in the first column of the tables under `heading`.
fn documented(page: &str, heading: &str) -> Vec<String> {
    let mut names: Vec<String> = page
        .lines()
        .skip_while(|l| *l != heading)
        .skip(1)
        .take_while(|l| !l.starts_with("## "))
        .filter_map(|l| l.strip_prefix('|')?.split('|').next())
        .flat_map(|cell| cell.split('`').skip(1).step_by(2))
        .map(String::from)
        .collect();
    names.sort();
    names
}

#[test]
fn the_page_lists_the_fields_of_the_report() {
    // What the agent makes, serialised: a new field is in it without a change
    // here.
    let m = Machine::new();
    let host = m.host();
    let report = measure::report(&host, &previous(&host), NOW + 60)
        .0
        .unwrap();
    let inventory = measure::inventory(&host, NOW).unwrap();
    assert!(!inventory.packages.is_empty());
    let enrolment = Enrolment {
        token: "t".into(),
        public_key: "k".into(),
        node_id: "n".into(),
        gate_id: "g".into(),
        addresses: vec!["192.0.2.1".parse().unwrap()],
        barking: "0.18.0".into(),
        agent: "0.18.0".into(),
    };
    let sent = [
        serde_json::to_value(report).unwrap(),
        serde_json::to_value(inventory).unwrap(),
        serde_json::to_value(enrolment).unwrap(),
    ];
    for (lang, headings) in [
        (
            "en",
            [
                "## What a report holds",
                "## What the inventory holds",
                "## What the machine sends once",
            ],
        ),
        (
            "fr",
            [
                "## Ce que contient un rapport",
                "## Ce que contient l'inventaire",
                "## Ce que la machine envoie une seule fois",
            ],
        ),
    ] {
        let path = format!(
            "{}/../../docs/{lang}/server/machine.md",
            env!("CARGO_MANIFEST_DIR")
        );
        let page = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        for (heading, value) in headings.into_iter().zip(&sent) {
            let mut expected = vec![];
            fields("", value, &mut expected);
            expected.sort();
            assert_eq!(documented(&page, heading), expected, "{lang}: {heading}");
        }
    }
}

// ---- The program ----

#[test]
fn check_prints_the_checks_and_exits_1_on_an_alert() {
    // The machine that runs the tests is no hosted machine. No such file:
    // `check` needs neither key, token nor network.
    let out = Command::new(env!("CARGO_BIN_EXE_barking-agent"))
        .args(["check", "--config", "/nonexistent/agent.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let checks: Checks = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(checks.files_unchanged, Check::Alert);
    let errors = String::from_utf8(out.stderr).unwrap();
    assert!(errors.contains("/etc/barking/files.sha256"), "{errors}");
}

#[cfg(not(target_os = "linux"))]
#[test]
fn run_is_for_linux_only() {
    let out = Command::new(env!("CARGO_BIN_EXE_barking-agent"))
        .args(["run", "--config", CONFIG])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "error: Linux only\n"
    );
}
