//! TOML configuration and key files of the relay.
//!
//! Key files follow the conventions of `barking-node`: a regular file (no
//! symbolic link, no other type) with no permission for group or others.
//! The node key is the Ed25519 secret, in the node's text format (unpadded
//! base32 of the 32 bytes, one line).
//! Seal key files (v3) are `b"BKPS3"` followed by a 32-byte secret, from
//! which the hybrid sealing key derives one-way (`SealKey::from_secret`).
//! A raw 32-byte file is a v2 X25519 key, whose public key was published:
//! it is refused, never reused.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use barking_proto::push::{ApnsEnv, SealKey};
use ed25519_dalek::SigningKey;
use serde::Deserialize;
use zeroize::Zeroizing;

/// Header of a v3 seal key file.
pub const SEAL_KEY_MAGIC: &[u8; 5] = b"BKPS3";

pub const DEFAULT_APNS_PRODUCTION_URL: &str = "https://api.push.apple.com";
pub const DEFAULT_APNS_SANDBOX_URL: &str = "https://api.sandbox.push.apple.com";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("configuration: {0}")]
    Config(String),
    #[error("{0}")]
    Key(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayConfig {
    /// QUIC listen addresses (`host:port`).
    #[serde(default = "default_listen")]
    pub listen: Vec<String>,
    /// Ed25519 identity of the relay (satisfies the node puzzle).
    pub node_key_file: PathBuf,
    /// Hybrid keys clients seal tokens to; two allow rotation.
    pub seal_keys: Vec<SealKeyFile>,
    pub apns: ApnsConfig,
    /// APNs environments this relay pushes to (`"Production"`, `"Sandbox"`).
    /// A token of another environment is refused without calling Apple.
    #[serde(default = "default_apns_environments")]
    pub apns_environments: Vec<ApnsEnv>,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    #[serde(default = "default_max_connections_per_ip")]
    pub max_connections_per_ip: u32,
    #[serde(default = "default_log_interval_secs")]
    pub log_interval_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealKeyFile {
    pub id: u8,
    pub file: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApnsConfig {
    pub team_id: String,
    pub key_id: String,
    /// Bundle identifier (`apns-topic`).
    pub topic: String,
    /// APNs authentication key (`.p8`).
    pub key_file: PathBuf,
    #[serde(default = "default_production_url")]
    pub production_url: String,
    #[serde(default = "default_sandbox_url")]
    pub sandbox_url: String,
}

fn default_listen() -> Vec<String> {
    vec!["[::]:4433".to_string()]
}
fn default_apns_environments() -> Vec<ApnsEnv> {
    vec![ApnsEnv::Production]
}
fn default_max_connections() -> u32 {
    10_000
}
fn default_max_connections_per_ip() -> u32 {
    16
}
fn default_log_interval_secs() -> u64 {
    60
}
fn default_production_url() -> String {
    DEFAULT_APNS_PRODUCTION_URL.to_string()
}
fn default_sandbox_url() -> String {
    DEFAULT_APNS_SANDBOX_URL.to_string()
}

impl RelayConfig {
    pub fn parse(text: &str) -> Result<RelayConfig> {
        let cfg: RelayConfig = toml::from_str(text).map_err(|e| Error::Config(e.to_string()))?;
        if cfg.listen.is_empty() {
            return Err(Error::Config("listen is empty".into()));
        }
        // Current key plus, during a rotation, the previous one.
        if cfg.seal_keys.is_empty() || cfg.seal_keys.len() > 2 {
            return Err(Error::Config("seal_keys must hold 1 or 2 keys".into()));
        }
        if cfg.seal_keys.len() == 2 && cfg.seal_keys[0].id == cfg.seal_keys[1].id {
            return Err(Error::Config("duplicate seal key id".into()));
        }
        if cfg.apns_environments.is_empty() {
            return Err(Error::Config("apns_environments is empty".into()));
        }
        if cfg.apns_environments.len() == 2 && cfg.apns_environments[0] == cfg.apns_environments[1]
        {
            return Err(Error::Config("duplicate apns_environments entry".into()));
        }
        if cfg.max_connections == 0 || cfg.max_connections_per_ip == 0 {
            return Err(Error::Config("connection limits must be positive".into()));
        }
        if cfg.log_interval_secs == 0 {
            return Err(Error::Config("log_interval_secs must be positive".into()));
        }
        Ok(cfg)
    }

    pub fn load(path: &Path) -> Result<RelayConfig> {
        let text = fs::read_to_string(path)
            .map_err(|e| Error::Config(format!("{}: {e}", path.display())))?;
        Self::parse(&text)
    }
}

/// Reads a secret file after the checks of the node: regular file, mode
/// without group or other bits.
fn read_secret(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let meta =
        fs::symlink_metadata(path).map_err(|e| Error::Key(format!("{}: {e}", path.display())))?;
    if !meta.file_type().is_file() {
        return Err(Error::Key(format!(
            "{} must be a regular file (neither a symbolic link nor another type)",
            path.display()
        )));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Key(format!(
            "{} must have mode 0600 (readable by other users)",
            path.display()
        )));
    }
    Ok(Zeroizing::new(fs::read(path)?))
}

/// Loads the node identity key.
pub fn load_node_key(path: &Path) -> Result<SigningKey> {
    let bytes = read_secret(path)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| Error::Key("node key unreadable".into()))?;
    let decoded = Zeroizing::new(
        data_encoding::BASE32_NOPAD
            .decode(text.trim().as_bytes())
            .map_err(|_| Error::Key("node key unreadable".into()))?,
    );
    let seed: Zeroizing<[u8; 32]> = Zeroizing::new(
        decoded
            .as_slice()
            .try_into()
            .map_err(|_| Error::Key("node key has the wrong size".into()))?,
    );
    Ok(SigningKey::from_bytes(&seed))
}

/// Loads the APNs authentication key (`.p8`, PKCS#8 PEM, ES256).
pub fn load_apns_key(path: &Path) -> Result<p256::ecdsa::SigningKey> {
    use p256::pkcs8::DecodePrivateKey;
    let bytes = read_secret(path)?;
    let pem = std::str::from_utf8(&bytes).map_err(|_| Error::Key("APNs key unreadable".into()))?;
    p256::ecdsa::SigningKey::from_pkcs8_pem(pem)
        .map_err(|_| Error::Key("APNs key unreadable".into()))
}

/// Loads one v3 seal key file (`SEAL_KEY_MAGIC || secret (32)`).
pub fn load_seal_key(path: &Path) -> Result<SealKey> {
    let bytes = read_secret(path)?;
    if bytes.len() == 32 {
        return Err(Error::Key(
            "seal key v2 refused: generate a new v3 key".into(),
        ));
    }
    let secret: Zeroizing<[u8; 32]> = Zeroizing::new(
        bytes
            .strip_prefix(SEAL_KEY_MAGIC.as_slice())
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| {
                Error::Key(format!(
                    "{}: seal key must be BKPS3 followed by 32 bytes",
                    path.display()
                ))
            })?,
    );
    Ok(SealKey::from_secret(&secret))
}

/// Loads the seal keys; ids must be distinct.
pub fn load_seal_keys(files: &[SealKeyFile]) -> Result<Vec<(u8, SealKey)>> {
    let mut out: Vec<(u8, SealKey)> = Vec::with_capacity(files.len());
    for f in files {
        if out.iter().any(|(id, _)| *id == f.id) {
            return Err(Error::Config(format!("duplicate seal key id {}", f.id)));
        }
        out.push((f.id, load_seal_key(&f.file)?));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{OpenOptionsExt, symlink};

    use super::*;

    const MINIMAL: &str = r#"
node_key_file = "/etc/barking-push/node.key"
seal_keys = [{ id = 1, file = "/etc/barking-push/seal1.key" }]

[apns]
team_id = "TEAM"
key_id = "KEY"
topic = "fr.example.barking"
key_file = "/etc/barking-push/apns.p8"
"#;

    #[test]
    fn config_parses_and_rejects_unknown_fields() {
        let cfg = RelayConfig::parse(MINIMAL).unwrap();
        assert_eq!(cfg.listen, vec!["[::]:4433".to_string()]);
        assert_eq!(cfg.max_connections, 10_000);
        assert_eq!(cfg.max_connections_per_ip, 16);
        assert_eq!(cfg.log_interval_secs, 60);
        assert_eq!(cfg.apns_environments, vec![ApnsEnv::Production]);
        assert_eq!(
            cfg.seal_keys,
            vec![SealKeyFile {
                id: 1,
                file: "/etc/barking-push/seal1.key".into()
            }]
        );
        assert_eq!(cfg.apns.production_url, "https://api.push.apple.com");
        assert_eq!(cfg.apns.sandbox_url, "https://api.sandbox.push.apple.com");

        assert!(RelayConfig::parse(&format!("bogus = 1\n{MINIMAL}")).is_err());
        let nested = MINIMAL.replace("topic =", "extra = 1\ntopic =");
        assert!(RelayConfig::parse(&nested).is_err());
        let seal = MINIMAL.replace("id = 1,", "id = 1, mode = 2,");
        assert!(RelayConfig::parse(&seal).is_err());
        assert!(RelayConfig::parse("listen = []\n").is_err());
        let none = MINIMAL.replace(
            "seal_keys = [{ id = 1, file = \"/etc/barking-push/seal1.key\" }]",
            "seal_keys = []",
        );
        assert!(RelayConfig::parse(&none).is_err());
        let two = MINIMAL.replace("}]", "}, { id = 2, file = \"/b\" }]");
        assert!(RelayConfig::parse(&two).is_ok());
        let dup = MINIMAL.replace("}]", "}, { id = 1, file = \"/b\" }]");
        assert!(RelayConfig::parse(&dup).is_err());
        let three = MINIMAL.replace(
            "}]",
            "}, { id = 2, file = \"/b\" }, { id = 3, file = \"/c\" }]",
        );
        assert!(RelayConfig::parse(&three).is_err());
    }

    #[test]
    fn apns_environments_are_validated() {
        let with = |v: &str| format!("apns_environments = {v}\n{MINIMAL}");
        let both = RelayConfig::parse(&with("[\"Production\", \"Sandbox\"]")).unwrap();
        assert_eq!(
            both.apns_environments,
            vec![ApnsEnv::Production, ApnsEnv::Sandbox]
        );
        assert!(RelayConfig::parse(&with("[]")).is_err());
        assert!(RelayConfig::parse(&with("[\"Sandbox\", \"Sandbox\"]")).is_err());
        assert!(RelayConfig::parse(&with("[\"Staging\"]")).is_err());
    }

    fn write(path: &Path, bytes: &[u8], mode: u32) {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(path)
            .unwrap();
        f.write_all(bytes).unwrap();
    }

    #[test]
    fn key_files_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let seed = [9u8; 32];
        let expected = SigningKey::from_bytes(&seed).to_bytes();

        let b32 = dir.path().join("b32.key");
        write(
            &b32,
            format!("{}\n", data_encoding::BASE32_NOPAD.encode(&seed)).as_bytes(),
            0o600,
        );
        assert_eq!(load_node_key(&b32).unwrap().to_bytes(), expected);

        // Raw bytes are not the node format.
        let raw = dir.path().join("raw.key");
        write(&raw, &seed, 0o600);
        assert!(load_node_key(&raw).is_err());

        let open = dir.path().join("open.key");
        write(&open, &seed, 0o644);
        assert!(load_node_key(&open).is_err());

        let link = dir.path().join("link.key");
        symlink(&raw, &link).unwrap();
        assert!(load_node_key(&link).is_err());

        let short = dir.path().join("short.key");
        write(&short, &[1u8; 5], 0o600);
        assert!(load_node_key(&short).is_err());
        assert!(load_seal_keys(&[SealKeyFile { id: 1, file: short }]).is_err());

        let v3 = dir.path().join("seal.key");
        write(&v3, &seal_key_bytes(&seed), 0o600);
        let files = [
            SealKeyFile {
                id: 1,
                file: v3.clone(),
            },
            SealKeyFile {
                id: 1,
                file: v3.clone(),
            },
        ];
        assert!(load_seal_keys(&files).is_err());
        let keys = load_seal_keys(&files[..1]).unwrap();
        assert_eq!(keys[0].0, 1);

        let open_seal = dir.path().join("open-seal.key");
        write(&open_seal, &seal_key_bytes(&seed), 0o640);
        assert!(
            load_seal_keys(&[SealKeyFile {
                id: 1,
                file: open_seal
            }])
            .is_err()
        );
        let link_seal = dir.path().join("link-seal.key");
        symlink(&v3, &link_seal).unwrap();
        assert!(
            load_seal_keys(&[SealKeyFile {
                id: 1,
                file: link_seal
            }])
            .is_err()
        );
    }

    fn seal_key_bytes(secret: &[u8; 32]) -> Vec<u8> {
        let mut bytes = b"BKPS3".to_vec();
        bytes.extend_from_slice(secret);
        bytes
    }

    #[test]
    fn load_seal_keys_v3_header() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.key");
        let b = dir.path().join("b.key");
        write(&a, &seal_key_bytes(&[3; 32]), 0o600);
        write(&b, &seal_key_bytes(&[4; 32]), 0o600);
        assert_eq!(SEAL_KEY_MAGIC, b"BKPS3");
        let keys = load_seal_keys(&[
            SealKeyFile {
                id: 7,
                file: a.clone(),
            },
            SealKeyFile { id: 8, file: b },
        ])
        .unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].0, 7);
        assert_eq!(keys[0].1.public(), SealKey::from_secret(&[3; 32]).public());
        assert_eq!(keys[1].0, 8);
        assert_eq!(keys[1].1.public(), SealKey::from_secret(&[4; 32]).public());
        assert_eq!(
            load_seal_key(&a).unwrap().public(),
            SealKey::from_secret(&[3; 32]).public()
        );

        let mut wrong_magic = seal_key_bytes(&[3; 32]);
        wrong_magic[4] = b'2';
        let mut trailing = seal_key_bytes(&[3; 32]);
        trailing.push(0);
        let short = seal_key_bytes(&[3; 32])[..36].to_vec();
        for (name, bytes) in [
            ("magic", wrong_magic),
            ("trailing", trailing),
            ("short", short),
        ] {
            let path = dir.path().join(name);
            write(&path, &bytes, 0o600);
            assert!(
                matches!(
                    load_seal_keys(&[SealKeyFile { id: 1, file: path }]),
                    Err(Error::Key(_))
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn load_seal_keys_rejects_raw_32_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("v2.key");
        write(&raw, &[9u8; 32], 0o600);
        match load_seal_keys(&[SealKeyFile {
            id: 1,
            file: raw.clone(),
        }]) {
            Err(Error::Key(m)) => assert_eq!(m, "seal key v2 refused: generate a new v3 key"),
            other => panic!("{:?}", other.map(|k| k.len())),
        }
        assert!(matches!(load_seal_key(&raw), Err(Error::Key(_))));
    }
}
