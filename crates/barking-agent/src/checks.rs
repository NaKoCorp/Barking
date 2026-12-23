//! The machine's own checks of its lock. What cannot be read is an alert.

use std::fs::{self, File};
use std::io::{self, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use barking_machine::{Check, Checks};
use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::{Host, named, unexpected};

const SSH_SERVERS: [&str; 2] = ["/usr/sbin/sshd", "/usr/sbin/dropbear"];
const FILES: &str = "/etc/barking/files.sha256";
const SEEDS: &str = "/var/lib/barking-gate/seeds";
/// The node's port and the gate's.
const OUR_PORTS: [u16; 2] = [4433, 4435];
/// DHCP clients, IPv4 and IPv6.
const DHCP_PORTS: [u16; 2] = [68, 546];
/// The kernel gives the ports from here on to clients.
const FIRST_CLIENT_PORT: u16 = 32768;
/// State of a listening TCP socket in `/proc/net/tcp`.
const LISTEN: &str = "0A";

/// All the checks, at `now` (Unix seconds). The log says why one could not be
/// made.
pub fn checks(host: &Host, now: i64) -> Checks {
    let (checks, failures) = examine(host, now);
    for failure in failures {
        warn!("{failure}");
    }
    checks
}

/// All the checks, and why some could not be made.
pub(crate) fn examine(host: &Host, now: i64) -> (Checks, Vec<String>) {
    let mut failures = Vec::new();
    let mut check = |name: &str, result: io::Result<bool>| match result {
        Ok(true) => Check::Ok,
        Ok(false) => Check::Alert,
        Err(e) => {
            failures.push(format!("{name} cannot be checked: {e}"));
            Check::Alert
        }
    };
    let checks = Checks {
        no_ssh_server: check("no_ssh_server", no_ssh_server(host)),
        no_open_account: check("no_open_account", no_open_account(host)),
        ports_as_expected: check("ports_as_expected", ports_as_expected(host)),
        files_unchanged: check("files_unchanged", files_unchanged(host)),
        gate_seed_days: gate_seed_days(host, now).unwrap_or_else(|e| {
            failures.push(format!("gate_seed_days is not known: {e}"));
            None
        }),
    };
    (checks, failures)
}

/// Whether something is at `path`, a broken link included.
fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn no_ssh_server(host: &Host) -> io::Result<bool> {
    for path in SSH_SERVERS {
        if exists(&host.path(path)).map_err(|e| named(path, &e))? {
            return Ok(false);
        }
    }
    let sockets = sockets(host, ["/proc/net/tcp", "/proc/net/tcp6"])?;
    Ok(!sockets.iter().any(|s| s.state == LISTEN && !s.loopback()))
}

fn no_open_account(host: &Host) -> io::Result<bool> {
    let shadow = zeroize::Zeroizing::new(host.read("/etc/shadow")?);
    let locked = shadow
        .lines()
        .all(|line| matches!(line.split(':').nth(1), Some(p) if p.starts_with(['!', '*'])));
    if !locked || shadow.is_empty() {
        return Ok(false);
    }
    for home in ["/root", "/home"] {
        if has_authorized_keys(&host.path(home)).map_err(|e| named(home, &e))? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether an `authorized_keys` file is anywhere under `dir`. Links are not
/// followed.
fn has_authorized_keys(dir: &Path) -> io::Result<bool> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        // `authorized_keys2` is read by OpenSSH too.
        if ["authorized_keys", "authorized_keys2"]
            .iter()
            .any(|name| entry.file_name() == *name)
            || (entry.file_type()?.is_dir() && has_authorized_keys(&entry.path())?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ports_as_expected(host: &Host) -> io::Result<bool> {
    let open: Vec<u16> = sockets(host, ["/proc/net/udp", "/proc/net/udp6"])?
        .iter()
        .filter(|s| s.unconnected && !s.loopback())
        .map(|s| s.port)
        .collect();
    Ok(OUR_PORTS.iter().all(|p| open.contains(p))
        && open
            .iter()
            .all(|p| *p >= FIRST_CLIENT_PORT || OUR_PORTS.contains(p) || DHCP_PORTS.contains(p)))
}

/// One line of `/proc/net/{tcp,udp}{,6}`.
struct Socket {
    address: IpAddr,
    port: u16,
    /// No remote address and no remote port.
    unconnected: bool,
    state: String,
}

impl Socket {
    fn loopback(&self) -> bool {
        // `::ffff:127.0.0.1` is the IPv4 loopback.
        self.address.to_canonical().is_loopback()
    }
}

/// The sockets of both files, one for each family.
fn sockets(host: &Host, paths: [&str; 2]) -> io::Result<Vec<Socket>> {
    let mut sockets = Vec::new();
    for path in paths {
        for line in host.read(path)?.lines().skip(1) {
            sockets.push(socket(line).ok_or_else(|| unexpected(path))?);
        }
    }
    Ok(sockets)
}

fn socket(line: &str) -> Option<Socket> {
    let mut fields = line.split_whitespace().skip(1);
    let (address, port) = address(fields.next()?)?;
    let (remote, remote_port) = self::address(fields.next()?)?;
    Some(Socket {
        address,
        port,
        unconnected: remote.is_unspecified() && remote_port == 0,
        state: fields.next()?.to_owned(),
    })
}

/// `<address>:<port>` in hexadecimal. The address is written as 32-bit words
/// of the machine's own byte order; the port is a plain number.
fn address(text: &str) -> Option<(IpAddr, u16)> {
    let (address, port) = text.split_once(':')?;
    if !address.is_ascii() {
        return None;
    }
    let mut bytes = Vec::with_capacity(16);
    for word in address.as_bytes().chunks(8) {
        let word = std::str::from_utf8(word).ok()?;
        bytes.extend(u32::from_str_radix(word, 16).ok()?.to_ne_bytes());
    }
    let address = match address.len() {
        8 => Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?).into(),
        32 => Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?).into(),
        _ => return None,
    };
    Some((address, u16::from_str_radix(port, 16).ok()?))
}

/// Every file of the list (`sha256sum` format) has its digest. An empty list
/// proves nothing.
fn files_unchanged(host: &Host) -> io::Result<bool> {
    let list = host.read(FILES)?;
    for line in list.lines() {
        // "<digest>  <path>", or "<digest> *<path>".
        let (digest, path) = line
            .split_once(' ')
            .and_then(|(digest, path)| Some((digest, path.strip_prefix([' ', '*'])?)))
            .ok_or_else(|| unexpected(FILES))?;
        if sha256(&host.path(path)).map_err(|e| named(path, &e))? != digest {
            return Ok(false);
        }
    }
    Ok(!list.is_empty())
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(HEXLOWER.encode(&hash.finalize())),
            n => hash.update(&buffer[..n]),
        }
    }
}

/// Days since the seed in use started, from the names only. `None` if none
/// has started.
fn gate_seed_days(host: &Host, now: i64) -> io::Result<Option<u32>> {
    let today = u32::try_from(now.div_euclid(86_400)).map_err(io::Error::other)?;
    let mut latest = None;
    for entry in fs::read_dir(host.path(SEEDS)).map_err(|e| named(SEEDS, &e))? {
        let name = entry.map_err(|e| named(SEEDS, &e))?.file_name();
        let start = seed_start(&name.to_string_lossy())?.filter(|start| *start <= today);
        latest = latest.max(start);
    }
    Ok(latest.map(|start| today - start))
}

/// The start day of a file named `<start>.key`, in plain decimal, as
/// `barking_gate::seeds` reads it: `None` for another file, an error for a
/// `.key` with another name, since the gate refuses the folder.
fn seed_start(name: &str) -> io::Result<Option<u32>> {
    let Some(stem) = name.strip_suffix(".key") else {
        return Ok(None);
    };
    match stem.parse::<u32>() {
        Ok(start) if start.to_string() == stem => Ok(Some(start)),
        _ => Err(unexpected(SEEDS)),
    }
}
