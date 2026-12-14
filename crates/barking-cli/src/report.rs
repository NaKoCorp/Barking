//! `barking report`: builds a report file from my store (`new`), and opens
//! one with the moderation key (`open`, anti-abuse spec §5.3), printing a
//! verdict per message and the reported identity's exclusion entry, ready
//! for the bulletin's source (§6.4). `open` needs no identity.

use std::fs;
use std::path::{Path, PathBuf};

use barking_core::core::Core;
use barking_core::identity::Fingerprint;
use barking_core::moderation::{ModerationKey, PUBLIC_KEY_LEN};
use barking_core::report::{self, Category, OpenedItem, ShownMedia};
use clap::{Subcommand, ValueEnum};
use data_encoding::HEXLOWER;
use zeroize::Zeroizing;

use crate::{CliResult, fail, format_time, now, printable};

#[derive(Subcommand)]
pub enum ReportCommand {
    /// Writes a report file on a contact with every message of theirs I
    /// can report (the latest 100), or with `--request` on a contact
    /// request with its invitation, sealed to the moderation key.
    New {
        /// The contact (alias or fingerprint), or the requester's
        /// fingerprint with `--request`.
        contact: String,
        /// The moderation key's public lines (`barking keys public`).
        #[arg(long, value_name = "FILE")]
        key: PathBuf,
        #[arg(long, value_enum, default_value_t = Cat::Other)]
        category: Cat,
        /// Reports a contact request instead of a contact.
        #[arg(long)]
        request: bool,
        /// The report file to write (never overwritten).
        #[arg(long, value_name = "FILE")]
        out: PathBuf,
    },
    /// Opens a report file with the moderation key's private file and
    /// checks each message.
    Open {
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// The moderation key's private file (`barking keys new moderation`).
        #[arg(long, value_name = "FILE")]
        key: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Cat {
    Illegal,
    Harassment,
    IntimateImages,
    Spam,
    Other,
}

impl From<Cat> for Category {
    fn from(c: Cat) -> Category {
        match c {
            Cat::Illegal => Category::Illegal,
            Cat::Harassment => Category::Harassment,
            Cat::IntimateImages => Category::IntimateImages,
            Cat::Spam => Category::Spam,
            Cat::Other => Category::Other,
        }
    }
}

fn category_name(c: Category) -> &'static str {
    match c {
        Category::Illegal => "illegal content",
        Category::Harassment => "harassment or threats",
        Category::IntimateImages => "intimate images without consent",
        Category::Spam => "spam",
        Category::Other => "other",
    }
}

/// The public key of a file of `keys public` lines (`public=<hex>`).
fn read_public(path: &Path) -> CliResult<Box<[u8; PUBLIC_KEY_LEN]>> {
    let text = fs::read_to_string(path)?;
    let hex = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("public="))
        .map(str::to_owned);
    let bytes = hex.and_then(|h| HEXLOWER.decode(h.as_bytes()).ok());
    match bytes.and_then(|b| <[u8; PUBLIC_KEY_LEN]>::try_from(b).ok()) {
        Some(k) if barking_core::moderation::public_ok(&k) => Ok(Box::new(k)),
        _ => fail("Not a moderation public key (barking keys public)"),
    }
}

/// `report new`, in an opened store.
pub fn new(
    core: &Core,
    fp: Fingerprint,
    key: &Path,
    category: Cat,
    request: bool,
    out: &Path,
) -> CliResult<()> {
    let public = read_public(key)?;
    let mut rng = rand::rng();
    let file = if request {
        core.build_request_report(&fp, category.into(), &public, now(), &mut rng)?
    } else {
        let all = core.reportable_messages(&fp)?;
        let ids: Vec<_> = all
            .iter()
            .rev()
            .take(report::MAX_ITEMS)
            .map(|r| r.message_id)
            .collect();
        core.build_report(&fp, &ids, category.into(), &public, now(), &mut rng)?
    };
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    match opts.open(out) {
        Ok(mut f) => {
            use std::io::Write;
            f.write_all(&file)?;
            f.sync_all()?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return fail(format!("{} already exists", out.display()));
        }
        Err(e) => return Err(e.into()),
    }
    println!("{}", out.display());
    Ok(())
}

/// `report open`.
pub fn open(file: &Path, key: &Path) -> CliResult<()> {
    let text = Zeroizing::new(fs::read_to_string(key)?);
    let Ok(key) = ModerationKey::from_secret_text(&text) else {
        return fail("Not a moderation key file (barking keys new moderation)");
    };
    let bytes = fs::read(file)?;
    let opened = match report::open(&bytes, &key) {
        Ok(o) => o,
        Err(barking_core::CoreError::TooLarge) => return fail("Report file too large"),
        Err(barking_core::CoreError::Crypto) => {
            return fail("The report does not open with this key (wrong key or altered file)");
        }
        Err(e) => return fail(format!("Unreadable report: {e}")),
    };
    let reported = opened.reported_fingerprint();
    println!("Report of {}", format_time(opened.created_at));
    println!("Category: {}", category_name(opened.category));
    println!("Reporter: {}", opened.reporter);
    println!(
        "Reported: {} ({})",
        reported,
        printable(&opened.reported.display_name)
    );
    for c in &opened.reported.devices.certs {
        println!(
            "  device {} {}",
            HEXLOWER.encode(&c.device.id().0),
            printable(&c.name)
        );
    }
    let total = opened.items.len();
    let mut verified = 0;
    for (i, item) in opened.items.iter().enumerate() {
        verified += usize::from(item.verdict.is_ok());
        print_item(&format!("Message {}/{total}", i + 1), item);
    }
    if let Some(inv) = &opened.invitation {
        print_item("Invitation", inv);
    }
    println!("Verified: {verified}/{total}");
    let since = format_time(now());
    println!(
        "Exclusion entry: {{ \"id\": \"{}\", \"since\": \"{}\" }}",
        HEXLOWER.encode(&opened.exclusion_entry),
        &since[..10]
    );
    Ok(())
}

fn print_item(label: &str, item: &OpenedItem) {
    let verdict = match item.verdict {
        Ok(()) => "verified".to_owned(),
        Err(why) => format!("NOT VERIFIED: {}", why.reason()),
    };
    let device = item
        .device_name
        .as_deref()
        .map_or_else(|| HEXLOWER.encode(&item.device_id.0), printable);
    println!(
        "{label}  {}  {}  {verdict}",
        format_time(item.sent_at),
        device
    );
    let Some(shown) = &item.shown else {
        println!("  (content unreadable)");
        return;
    };
    if let Some(t) = &shown.text {
        for line in t.lines() {
            println!("  | {}", printable(line));
        }
    }
    if !shown.emojis.is_empty() {
        println!("  reaction: {}", printable(&shown.emojis.join(" ")));
    }
    for m in &shown.media {
        match m {
            ShownMedia::Attachment {
                mime,
                size,
                duration_ms,
                file_name,
                ..
            } => {
                let mut line = format!(
                    "  attachment (not joined): {}, {size} bytes",
                    printable(mime)
                );
                if let Some(d) = duration_ms {
                    line.push_str(&format!(", {} s", d / 1000));
                }
                if let Some(n) = file_name {
                    line.push_str(&format!(", \"{}\"", printable(n)));
                }
                println!("{line}");
            }
            ShownMedia::Provider { provider, id, .. } => {
                println!("  media at provider {provider}: {}", printable(id));
            }
            ShownMedia::Unknown { kind } => println!("  media of unknown kind {kind}"),
        }
    }
    if shown.request {
        println!("  contact request");
    }
    if let Some(k) = shown.other_kind {
        println!("  content of kind {k}");
    }
}
