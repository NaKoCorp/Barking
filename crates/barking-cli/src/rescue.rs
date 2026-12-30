//! What `barking sync` does when no relay answered: the rescue entry
//! (`barking_net::rescue`) and the line that tells its outcome.

use std::collections::HashSet;

use barking_core::Core;
use barking_net::QuicDialer;
use barking_net::list_fetch::{ListTransport, SignerUrls};
use barking_net::rescue::{self, RESCUE_DEADLINE, RescueOutcome};
use barking_proto::NodeId;
use ed25519_dalek::VerifyingKey;

use super::{CliError, CliResult, block_on, now};

/// The signed lists a rescue may use.
pub struct Lists<'a, T> {
    pub transport: &'a T,
    pub signers: &'a [SignerUrls],
    /// Without any, nothing is tried and nothing is said.
    pub keys: &'a [VerifyingKey],
    /// Fetch the lists from the sites of `signers` too: false for this run
    /// only (`--no-web-list`), the store keeps its own switch.
    pub web: bool,
}

/// Runs a rescue and prints its outcome. The relays that answered: if any,
/// sync again, starting with them.
pub fn enter<T: ListTransport>(
    core: &mut Core,
    allow_private: bool,
    lists: &Lists<'_, T>,
) -> CliResult<HashSet<NodeId>> {
    if lists.keys.is_empty() {
        return Ok(HashSet::new());
    }
    let state = |e| CliError(format!("Cannot read or save the relay lists: {e}"));
    // The user asked for this sync: no delay since the last rescue. The
    // sites keep theirs.
    let manual = true;
    let input = rescue::prepare(core, now(), manual, allow_private).map_err(state)?;
    let Some(input) = input else {
        return Ok(HashSet::new());
    };
    let signers = if lists.web { lists.signers } else { &[] };
    let out = block_on(rescue::run(
        input,
        &QuicDialer,
        lists.transport,
        signers,
        lists.keys,
        RESCUE_DEADLINE,
        std::future::pending(),
    ))?;
    let proven = out.proven();
    let outcome = rescue::apply(core, out, now()).map_err(state)?;
    println!("relay lists: {}", line(outcome));
    Ok(match outcome {
        RescueOutcome::Reached { relays } if relays > 0 => proven,
        _ => HashSet::new(),
    })
}

/// The outcome of a rescue. No address, no URL.
fn line(outcome: RescueOutcome) -> String {
    match outcome {
        RescueOutcome::Reached { relays } if relays > 0 => {
            format!("{relays} relay(s) answered, syncing again")
        }
        // Reached, but blocked meanwhile: as good as none.
        RescueOutcome::Reached { .. } | RescueOutcome::NotTested => "no relay answered".into(),
        RescueOutcome::RelaysSilent => {
            "the internet connection works, but no relay answered".into()
        }
        RescueOutcome::SiteUnreachable => {
            "neither a relay nor the website of a list answered, check your connection".into()
        }
        RescueOutcome::Offline => "no internet connection".into(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use barking_net::list_fetch::ListFetchError;
    use barking_net::relay_lists::ListStore;
    use barking_node::testing::{TestNode, network, stop_all};
    use barking_proto::bulletin::key_id;
    use barking_proto::relay_list::{RelayEntry, sign};
    use clap::Parser;
    use ed25519_dalek::SigningKey;
    use url::Url;

    use super::*;
    use crate::{Cli, Command, sync_rounds};

    /// Gives its list to every request.
    struct Site {
        list: Vec<u8>,
        asked: AtomicUsize,
    }

    impl ListTransport for Site {
        async fn get(&self, _: &Url) -> Result<Vec<u8>, ListFetchError> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(self.list.clone())
        }
    }

    fn signer() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn site(nodes: &[TestNode]) -> Site {
        let entry = |n: &TestNode| RelayEntry {
            id: n.id,
            addr: n.addr,
        };
        let relays: Vec<RelayEntry> = nodes.iter().map(entry).collect();
        let t = now();
        Site {
            list: sign(&signer(), 1, t - 60, t + 86_400, &relays),
            asked: AtomicUsize::new(0),
        }
    }

    /// `barking sync` by a new client that knows no relay, the site being
    /// `site`: whether a relay answered in the end, and its list store.
    fn sync(site: &Site, web: bool) -> (bool, ListStore) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let (mut core, _) = Core::create(&path, &[1; 32], "tel", now(), &mut rand::rng()).unwrap();
        let key = signer().verifying_key();
        let lists = Lists {
            transport: site,
            signers: &[SignerUrls {
                id: key_id(&key),
                urls: vec![Url::parse("https://site.test/list.json").unwrap()],
            }],
            keys: &[key],
            web,
        };
        let report = sync_rounds(&mut core, true, &lists).unwrap_or_else(|e| panic!("{}", e.0));
        (report.network_up, ListStore::load(&core).unwrap())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sync_enters_through_the_list() {
        let nodes = network(0..3, |_| 0).await;
        let site = site(&nodes);
        let (up, asked) = tokio::task::spawn_blocking(move || {
            let (up, _) = sync(&site, true);
            (up, site.asked.into_inner())
        })
        .await
        .unwrap();
        stop_all(nodes).await;
        assert_eq!(asked, 1);
        assert!(up, "the sync after the rescue reached no relay");
    }

    #[test]
    fn sync_no_web_list_contacts_no_site() {
        let site = site(&[]);
        let (up, store) = sync(&site, false);
        assert!(!up);
        assert_eq!(site.asked.load(Ordering::SeqCst), 0);
        // A rescue ran all the same, and the option is not remembered.
        assert!(store.last_rescue_at().is_some());
        assert!(store.web_enabled() && store.web_days().is_empty());
        let args = ["barking", "sync", "--no-web-list"];
        assert!(matches!(
            Cli::try_parse_from(args).map(|c| c.command),
            Ok(Command::Sync { no_web_list: true })
        ));
    }

    #[test]
    fn a_line_per_outcome() {
        let lines = [
            RescueOutcome::Reached { relays: 1 },
            RescueOutcome::Reached { relays: 0 },
            RescueOutcome::RelaysSilent,
            RescueOutcome::SiteUnreachable,
            RescueOutcome::Offline,
            RescueOutcome::NotTested,
        ]
        .map(line);
        assert_eq!(
            lines,
            [
                "1 relay(s) answered, syncing again",
                "no relay answered",
                "the internet connection works, but no relay answered",
                "neither a relay nor the website of a list answered, check your connection",
                "no internet connection",
                "no relay answered",
            ]
        );
    }
}
