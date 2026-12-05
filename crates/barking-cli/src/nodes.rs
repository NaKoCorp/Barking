//! `barking node`: the nodes added by hand live in the network view
//! (`barking_net::View`), kept in the core's encrypted database. This module
//! is a thin layer around `View::add_manual` and `View::remove_manual`.

use std::net::SocketAddr;
use std::path::Path;

use barking_core::Core;
use barking_net::{DialError, Dialer, NetState, QuicDialer};
use barking_proto::{ErrorReason, NodeId, RecordPolicy};

use super::{CliError, CliResult, NodeCommand, fail, now, open_core};

/// Accept non-routable node addresses (test builds only: the test nodes
/// listen on 127.0.0.1). A release build never reads the variable.
pub fn allow_private() -> bool {
    cfg!(debug_assertions) && std::env::var("BARKING_TEST_ALLOW_PRIVATE").is_ok_and(|v| v == "1")
}

/// The first 8 characters of the identifier: what the log shows.
fn short_id(id: &NodeId) -> String {
    barking_net::sync::short_id(id)
}

/// Identifier as typed: whitespace trimmed, uppercased, base32, puzzle solved.
fn parse_id(raw: &str) -> CliResult<NodeId> {
    let id: NodeId =
        raw.trim().to_ascii_uppercase().parse().map_err(|_| {
            CliError("Invalid node identifier (52-character base32 expected)".into())
        })?;
    if !id.puzzle_ok() {
        return fail("Node identifier rejected: it does not solve the identity puzzle (20 bits)");
    }
    Ok(id)
}

/// Opens the core.
pub fn open(home: &Path) -> CliResult<Core> {
    if !home.is_dir() {
        return fail("No identity in this directory: run `barking init`");
    }
    open_core(home)
}

fn load_state(core: &mut Core, now: u64) -> CliResult<NetState> {
    let (state, reset) = NetState::load_checked(core, now, allow_private())
        .map_err(|e| CliError(format!("Cannot read the network state: {e}")))?;
    warn_state(reset, false);
    Ok(state)
}

/// Tells the user about network state trouble (the library only logs it,
/// and the CLI installs no log subscriber): an unreadable state replaced by
/// an empty one, or a state that could not be saved. No path, no address.
pub fn warn_state(reset: bool, unsaved: bool) {
    if reset {
        eprintln!(
            "warning: the saved network state was unreadable: starting from an empty one (nodes added by hand must be added again)"
        );
    }
    if unsaved {
        eprintln!("warning: the network state could not be saved: some progress will be redone");
    }
}

fn save_state(core: &mut Core, state: &NetState) -> CliResult<()> {
    state
        .save(core)
        .map_err(|e| CliError(format!("Cannot save the network state: {e}")))
}

pub fn run(home: &Path, cmd: NodeCommand) -> CliResult<()> {
    match cmd {
        NodeCommand::Add { address, id } => {
            let addr: SocketAddr = address.trim().parse().map_err(|_| {
                CliError("Invalid address (expected: IP:port, for example 203.0.113.7:4433)".into())
            })?;
            let id = parse_id(&id)?;
            let mut core = open(home)?;
            let t = now();
            let mut state = load_state(&mut core, t)?;
            // Before any dial: a blocked node is never contacted.
            if state.blocked.contains_key(&id) {
                return fail("This node is blocked: nothing was added");
            }
            if state
                .view
                .get(&id)
                .is_some_and(|e| e.manual && e.manual_addr == Some(addr))
            {
                return fail("This node is already added");
            }
            let record = ping(id, addr)?;
            match record.verify(t, &RecordPolicy::network(allow_private())) {
                Ok(rid) if rid == id => {}
                Ok(_) => {
                    return fail(
                        "The node answered with a record of another node: nothing was added",
                    );
                }
                Err(e) => {
                    return fail(format!(
                        "The node's record is invalid ({e}): nothing was added"
                    ));
                }
            }
            state.view.add_manual(id, addr, t);
            state.view.set_record(&id, record, t);
            state.view.confirm(&id, t);
            save_state(&mut core, &state)?;
            println!("Node {} added", short_id(&id));
        }
        NodeCommand::List => {
            let mut core = open(home)?;
            let t = now();
            let state = load_state(&mut core, t)?;
            let mut lines: Vec<String> = state
                .view
                .entries()
                .map(|(id, e)| {
                    let mut parts = vec![
                        short_id(id),
                        if e.confirmed {
                            "confirmed"
                        } else {
                            "candidate"
                        }
                        .to_owned(),
                        format!("score {:.2}", e.score.value()),
                    ];
                    if e.avoided(t) {
                        parts.push("avoided".to_owned());
                    }
                    // The address only for nodes the user typed in.
                    if e.manual
                        && let Some(addr) = e.manual_addr
                    {
                        parts.push(format!("manual {addr}"));
                    }
                    parts.join("  ")
                })
                .collect();
            lines.sort();
            if lines.is_empty() {
                println!("No known node");
            }
            for line in lines {
                println!("{line}");
            }
        }
        NodeCommand::Remove { id } => {
            let id: NodeId = id
                .trim()
                .to_ascii_uppercase()
                .parse()
                .map_err(|_| CliError("Unknown node".into()))?;
            let mut core = open(home)?;
            let mut state = load_state(&mut core, now())?;
            if !state.view.remove_manual(&id) {
                return fail(if state.view.get(&id).is_some() {
                    "This node was not added by hand"
                } else {
                    "Unknown node"
                });
            }
            save_state(&mut core, &state)?;
            if state.view.get(&id).is_some() {
                println!(
                    "Node {} is no longer added by hand (it stays known from the network)",
                    short_id(&id)
                );
            } else {
                println!("Node {} removed", short_id(&id));
            }
        }
    }
    Ok(())
}

/// Pings `id` at `addr`, TLS pinned on `id`: returns the record it signed.
fn ping(id: NodeId, addr: SocketAddr) -> CliResult<barking_proto::NodeRecord> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| CliError(format!("I/O error: {e}")))?;
    let r = rt.block_on(QuicDialer.ping(id, &[addr]));
    rt.shutdown_timeout(std::time::Duration::from_secs(1));
    r.map_err(|e| match e {
        // A relay-only node (no `[dht]`) answers `Ping` with `Unsupported`.
        DialError::Refused(ErrorReason::Unsupported) => CliError(format!(
            "Node {} does not take part in the network table (no public address): nothing was added",
            short_id(&id)
        )),
        e => CliError(format!(
            "Node {} could not prove its identity at this address ({e}): nothing was added",
            short_id(&id)
        )),
    })
}
