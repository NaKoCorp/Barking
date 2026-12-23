//! What the agent keeps on disk: its key, the machine's identifier, since when
//! security updates wait, and the configuration the install script wrote.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::SigningKey;
use rand::Rng;
use serde::{Deserialize, Serialize};
use tracing::warn;
use zeroize::Zeroizing;

use crate::{Host, named, unexpected};

const KEY: &str = "/var/lib/barking-agent/key";
const MACHINE: &str = "/var/lib/barking-agent/machine";
const UPDATES_SINCE: &str = "/var/lib/barking-agent/updates_since";
const IDENTITY: &str = "/etc/barking/identity.json";

/// `agent.json`. No `Debug`: it holds the token.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub api_url: String,
    pub watcher_url: String,
    /// The one-use token, until the machine is enrolled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    /// Version of the Barking release.
    pub barking: String,
}

/// `identity.json`: the public identifiers of the node and the gate.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub node_id: String,
    pub gate_id: String,
}

/// Reads the identifiers of the node and the gate.
pub fn identity(host: &Host) -> io::Result<Identity> {
    parse(host, IDENTITY)
}

/// Parses a JSON file. The error does not quote the file, which may hold the
/// token.
fn parse<T: serde::de::DeserializeOwned>(host: &Host, path: &str) -> io::Result<T> {
    let text = Zeroizing::new(host.read(path)?);
    serde_json::from_str(&text).map_err(|_| unexpected(path))
}

/// Whether `id` can name a machine: it goes into a request header and into
/// what a signature covers.
pub fn is_machine_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

/// What the agent has on disk.
#[derive(Clone)]
pub struct State {
    pub config: Config,
    pub key: SigningKey,
    /// The machine's identifier on disk, `None` until it is written.
    pub machine: Option<String>,
    /// Since when security updates wait (Unix seconds).
    pub updates_since: Option<i64>,
    config_path: String,
}

impl State {
    /// Reads the configuration, the identifier and the key, which is made on
    /// the first start.
    ///
    /// # Errors
    /// A file that cannot be used, a key that an enrolled machine has lost, or
    /// neither an identifier nor a token.
    pub fn open(host: &Host, config_path: &str) -> io::Result<State> {
        let config: Config = parse(host, config_path)?;
        let machine = match host.read(MACHINE) {
            Ok(text) => {
                let id = text.trim_end();
                if !is_machine_id(id) {
                    return Err(unexpected(MACHINE));
                }
                Some(id.to_owned())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if machine.is_none() && config.token.is_none() {
            return Err(io::Error::other(format!(
                "not enrolled, and no token in {config_path}"
            )));
        }
        Ok(State {
            config,
            key: load_or_create_key(host, machine.is_some())?,
            machine,
            updates_since: updates_since(host).unwrap_or_else(|e| {
                warn!("no date for the waiting updates: {e}");
                None
            }),
            config_path: config_path.into(),
        })
    }

    /// The enrolment's token; empty once it is forgotten.
    pub fn token(&self) -> &str {
        self.config.token.as_deref().unwrap_or_default()
    }

    /// Writes the identifier, then forgets the token, unless it is done. In
    /// this order: with neither on disk, the machine could not come back
    /// after a restart.
    pub fn keep_identity(&mut self, host: &Host, machine: &str) -> io::Result<()> {
        if self.machine.is_none() {
            replace(host, MACHINE, format!("{machine}\n").as_bytes())?;
            self.machine = Some(machine.to_owned());
        }
        if self.config.token.is_some() {
            let mut config = self.config.clone();
            config.token = None;
            let mut text = serde_json::to_string_pretty(&config).map_err(io::Error::other)?;
            text.push('\n');
            replace(host, &self.config_path, text.as_bytes())?;
            self.config = config;
        }
        Ok(())
    }

    /// Writes since when security updates wait, or removes the date, unless it
    /// is done.
    pub fn keep_updates_since(&mut self, host: &Host, since: Option<i64>) -> io::Result<()> {
        if since == self.updates_since {
            return Ok(());
        }
        match since {
            Some(since) => replace(host, UPDATES_SINCE, format!("{since}\n").as_bytes())?,
            None => match fs::remove_file(host.path(UPDATES_SINCE)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(named(UPDATES_SINCE, &e));
                }
                _ => {}
            },
        }
        self.updates_since = since;
        Ok(())
    }
}

/// The stored date, `None` if there is none in the file.
fn updates_since(host: &Host) -> io::Result<Option<i64>> {
    match host.read(UPDATES_SINCE) {
        Ok(text) => Ok(text.trim_end().parse().ok().filter(|since| *since > 0)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Reads the machine's key, or makes it if there is none. A key that cannot
/// be read, or that an enrolled machine has lost, is an error: a new one
/// would be another machine.
fn load_or_create_key(host: &Host, enrolled: bool) -> io::Result<SigningKey> {
    match host.read(KEY) {
        Ok(text) => {
            let text = Zeroizing::new(text);
            let mut key = Zeroizing::new([0u8; 32]);
            let raw = BASE64URL_NOPAD
                .decode(text.trim_end().as_bytes())
                .map(Zeroizing::new)
                .map_err(|_| unexpected(KEY))?;
            if raw.len() != key.len() {
                return Err(unexpected(KEY));
            }
            key.copy_from_slice(&raw);
            Ok(SigningKey::from_bytes(&key))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && !enrolled => {
            let mut key = Zeroizing::new([0u8; 32]);
            rand::rng().fill_bytes(&mut *key);
            let text = Zeroizing::new(format!("{}\n", BASE64URL_NOPAD.encode(&*key)));
            // Linked into place, which fails if a key appeared meanwhile.
            write_beside(host, KEY, text.as_bytes(), |tmp, path| {
                fs::hard_link(tmp, path)
            })?;
            Ok(SigningKey::from_bytes(&key))
        }
        Err(e) => Err(e),
    }
}

/// Writes `path` whole or not at all, over the old one.
fn replace(host: &Host, path: &str, data: &[u8]) -> io::Result<()> {
    write_beside(host, path, data, |tmp, path| fs::rename(tmp, path))
}

/// Writes `<path>.tmp`, 0600 from its creation, then puts it in place with
/// `place`. Nothing stays of a failed write.
fn write_beside(
    host: &Host,
    path: &str,
    data: &[u8],
    place: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let target = host.path(path);
    let tmp = host.path(&format!("{path}.tmp"));
    let write = || {
        let dir = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(dir)?;
        let _ = fs::remove_file(&tmp);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(data)?;
        (host.sync)(&file)?;
        place(&tmp, &target)?;
        (host.sync)(&File::open(dir)?)
    };
    let result = write().map_err(|e| named(path, &e));
    let _ = fs::remove_file(&tmp);
    result
}
