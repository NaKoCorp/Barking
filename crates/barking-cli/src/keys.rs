//! `barking keys`: creates the moderation key pairs and the relay list key (spec §5.2,
//! §6.2) and prints their public halves. Needs no identity.
//!
//! The private half goes to a new 0600 file, one line: the moderation key
//! (`barking-moderation-key:`), the bulletin key (`barking-bulletin-key:`)
//! or the reserve key (`barking-reserve-key:`). An existing file is never
//! overwritten. The public half goes to standard output as two lines that
//! the app, the nodes and the site pin:
//!
//! ```text
//! keyid=<16 hex: first 8 bytes of SHA-256 of the public key>
//! public=<hex: 1216 bytes for the moderation key, 32 for the others>
//! ```

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use barking_core::moderation::{self, ModerationKey};
use barking_proto::bulletin::{self, KeyRole};
use clap::{Subcommand, ValueEnum};
use data_encoding::HEXLOWER;
use ed25519_dalek::SigningKey;
use zeroize::Zeroizing;

use crate::{CliResult, fail};

#[derive(Subcommand)]
pub enum KeysCommand {
    /// Creates a key pair, writes its private half to a new file (mode
    /// 0600) and prints its public half.
    New {
        #[arg(value_enum)]
        kind: KeyKind,
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
    },
    /// Prints the public half of a private key file written by `keys new`.
    Public {
        #[arg(value_name = "FILE")]
        key: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum KeyKind {
    /// Hybrid X25519 + ML-KEM-768 key that report files are sealed to.
    Moderation,
    /// Ed25519 key that signs every bulletin, from the site's deployment.
    Bulletin,
    /// Ed25519 key, kept offline, that signs a bulletin retiring the bulletin key.
    Reserve,
    /// Ed25519 key, kept offline, that signs the list of relays.
    #[value(name = "relay-list")]
    RelayList,
}

pub fn run(cmd: KeysCommand) -> CliResult<()> {
    match cmd {
        KeysCommand::New { kind, out } => {
            let mut rng = rand::rng();
            let (text, public) = match kind {
                KeyKind::Moderation => {
                    let (key, secret) = ModerationKey::generate(&mut rng);
                    (ModerationKey::secret_text(&secret), moderation_public(&key))
                }
                KeyKind::Bulletin => signing(KeyRole::Bulletin, &mut rng),
                KeyKind::Reserve => signing(KeyRole::Reserve, &mut rng),
                KeyKind::RelayList => signing(KeyRole::RelayList, &mut rng),
            };
            create_private(&out, text.as_bytes())?;
            print!("{public}");
            Ok(())
        }
        KeysCommand::Public { key } => {
            let text = Zeroizing::new(fs::read_to_string(&key)?);
            print!("{}", public_of(&text)?);
            Ok(())
        }
    }
}

fn signing(role: KeyRole, rng: &mut impl rand::CryptoRng) -> (Zeroizing<String>, String) {
    let key = bulletin::generate(rng);
    (bulletin::secret_text(role, &key), signing_public(&key))
}

/// The public lines of a private key file, whichever of the four it is.
fn public_of(text: &str) -> CliResult<String> {
    if let Ok(key) = ModerationKey::from_secret_text(text) {
        return Ok(moderation_public(&key));
    }
    for role in [KeyRole::Bulletin, KeyRole::Reserve, KeyRole::RelayList] {
        if let Some(key) = bulletin::from_secret_text(role, text) {
            return Ok(signing_public(&key));
        }
    }
    fail("Not a moderation, bulletin, reserve or relay list key file")
}

fn moderation_public(key: &ModerationKey) -> String {
    format!(
        "keyid={}\npublic={}\n",
        HEXLOWER.encode(&moderation::key_id(key.public())),
        HEXLOWER.encode(key.public())
    )
}

fn signing_public(key: &SigningKey) -> String {
    let public = key.verifying_key();
    format!(
        "keyid={}\npublic={}\n",
        HEXLOWER.encode(&bulletin::key_id(&public)),
        HEXLOWER.encode(public.as_bytes())
    )
}

/// Writes `data` to a new file readable by its owner only; an existing
/// `path` is refused, and a partial file is removed on failure.
fn create_private(path: &Path, data: &[u8]) -> CliResult<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return fail(format!("{} already exists", path.display()));
        }
        Err(e) => return Err(e.into()),
    };
    let res = f.write_all(data).and_then(|()| f.sync_all());
    if res.is_err() {
        let _ = fs::remove_file(path);
    }
    Ok(res?)
}
