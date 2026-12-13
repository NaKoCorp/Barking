//! `barking appeal`: writes my appeal against an exclusion (`new`,
//! anti-abuse spec §6.7), and checks one received by NakoCorp's support
//! (`verify`, no identity needed): the device list signed by its root, the
//! signing device listed, its signature. `verify` prints the identity and
//! its exclusion entry, to find it in the bulletin's source.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use barking_core::core::Core;
use barking_core::moderation::Appeal;
use clap::Subcommand;
use data_encoding::HEXLOWER;

use crate::{CliResult, fail, format_time, now, printable};

#[derive(Subcommand)]
pub enum AppealCommand {
    /// Writes my appeal, dated now and signed by this device, to a new file
    /// (one line, to paste into the mail to support).
    New {
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
    },
    /// Checks an appeal file and prints the identity it proves.
    Verify {
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
}

pub fn new(core: &Core, out: &Path) -> CliResult<()> {
    let text = core.appeal(now())?;
    let mut f = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
    {
        Ok(f) => f,
        Err(e) => return fail(format!("{}: {e}", out.display())),
    };
    if let Err(e) = writeln!(f, "{text}") {
        return fail(format!("{}: {e}", out.display()));
    }
    println!("Appeal written: {}", out.display());
    Ok(())
}

pub fn verify(file: &Path) -> CliResult<()> {
    let text = match fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) => return fail(format!("{}: {e}", file.display())),
    };
    let check = match Appeal::verify_text(&text) {
        Ok(c) => c,
        Err(e) => return fail(format!("Appeal refused: {e}")),
    };
    println!("identity={}", check.identity);
    println!("entry={}", HEXLOWER.encode(&check.entry));
    println!("at={}", format_time(check.at));
    println!("device={}", printable(&check.device_name));
    Ok(())
}
