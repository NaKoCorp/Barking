//! Durable slots through the running node's own purge loop. In a test
//! binary of its own: it moves the process-wide test clock.

use std::time::Duration;

use barking_node::store::SLOT_RETENTION_SECS;
use barking_node::testing::{
    NodeSpec, TEST_BITS, anon, local_socket, set_clock_offset, start_node,
};
use barking_proto::slot::ProofParams;
use barking_proto::{PutSlot, slot};
use ed25519_dalek::{Signer, SigningKey};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn node_purge_loop_drops_expired_slots() {
    let (socket, v4) = local_socket();
    let mut spec = NodeSpec::new(0, None);
    spec.purge_interval = Some(Duration::from_millis(100));
    spec.slot_proof = ProofParams::LIGHT;
    let node = start_node(spec, vec![socket], std::net::SocketAddr::V4(v4));
    let mut s = anon(&node).await;
    let key = SigningKey::from_bytes(&[42; 32]);
    let owner = key.verifying_key().to_bytes();
    let id = slot::slot_of(&owner);
    let data = vec![3u8; 16];
    // A Unix time, as clients write: nodes refuse a seq far in the past.
    let seq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let sig = key
        .sign(&slot::put_signed_bytes(&id, seq, 0, 1, &data))
        .to_bytes();
    s.put_slot_proved(PutSlot {
        slot: id,
        owner,
        seq,
        part: 0,
        parts: 1,
        data,
        sig,
        pow: 0,
        slot_proof: slot::solve_proof(
            ProofParams::LIGHT,
            &id,
            &owner,
            slot::proof_epoch(seq),
            0,
            None,
        ),
    })
    .await
    .unwrap();
    assert!(matches!(
        s.get_slot(id, 0).await.unwrap(),
        barking_proto::SlotRead::Part(_)
    ));
    assert_eq!(s.pow_bits(), TEST_BITS);
    // 90 days later, the node's periodic purge removes it.
    set_clock_offset(SLOT_RETENTION_SECS + 60);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while s.get_slot(id, 0).await.unwrap() != barking_proto::SlotRead::NotFound {
        assert!(tokio::time::Instant::now() < deadline, "slot not purged");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    set_clock_offset(0);
    node.stop().await;
}
