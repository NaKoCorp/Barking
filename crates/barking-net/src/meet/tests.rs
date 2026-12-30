use std::sync::Mutex;

use barking_proto::NodeRecord;

use super::*;
use crate::discover::DialError;
use crate::test_support::{id_of, record};

const NOW: u64 = 1_800_000_000;

/// The relays 0 to 3; the 0 names them all, the 3 never answers.
#[derive(Default)]
struct Net {
    asked: Mutex<HashSet<NodeId>>,
}

impl Dialer for Net {
    async fn ping(&self, id: NodeId, _: &[SocketAddr]) -> Result<NodeRecord, DialError> {
        assert_eq!(id, id_of(0));
        Ok(record(0, NOW))
    }

    async fn find_node(
        &self,
        id: NodeId,
        _: &[SocketAddr],
        _: [u8; 32],
    ) -> Result<Vec<NodeRecord>, DialError> {
        self.asked.lock().unwrap().insert(id);
        if id == id_of(3) {
            std::future::pending::<()>().await;
        }
        Ok((0..4).map(|n| record(n, NOW)).collect())
    }
}

#[tokio::test(start_paused = true)]
async fn a_relay_met_gives_its_record_and_names_others() {
    let net = Net::default();
    let mut state = NetState::new(true);
    let addr = record(0, NOW).addrs()[0];
    state.view.add_manual(id_of(0), addr, NOW);
    let blocked = crate::state::BlockedEntry {
        at: NOW,
        origin: None,
    };
    state.block(id_of(2), blocked);
    // The relay itself was once removed from the defaults, then added again.
    state.dismissed_defaults.insert(id_of(0));
    let skip = HashSet::from([id_of(0), id_of(2)]);
    let start = Instant::now();
    let met = meet(&net, id_of(0), vec![addr], &skip, NOW, true).await;
    assert!(start.elapsed() <= MEET_TIME);
    assert!(!net.asked.lock().unwrap().contains(&id_of(2)));

    let proven = met.keep(&mut state, NOW);
    assert!(proven.contains(&id_of(0)) && !proven.contains(&id_of(3)));
    let own = state.view.get(&id_of(0)).unwrap();
    assert!(own.record.is_some() && own.confirmed && own.manual);
    assert!(!state.view.get(&id_of(3)).unwrap().confirmed);
    assert!(state.view.get(&id_of(2)).is_none());
}
