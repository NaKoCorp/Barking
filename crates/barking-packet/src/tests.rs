use super::*;
use curve25519_dalek::edwards::CompressedEdwardsY;
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use proptest::prelude::*;
use rand::SeedableRng;
use rand::rngs::StdRng;

fn sample(tier: Tier, len: usize) -> Packet {
    Packet {
        kind: Kind::Message,
        hops: DEFAULT_HOPS,
        tier,
        id: PacketId([7; 16]),
        expires_at: 1_700_000_000,
        mailbox: MailboxId([9; 16]),
        payload: (0..len).map(|i| i as u8).collect(),
    }
}

#[test]
fn roundtrip_each_tier() {
    for (t, n) in [
        (Tier::S, 203),
        (Tier::M, 500),
        (Tier::L, 16342),
        (Tier::S, 0),
    ] {
        let p = sample(t, n);
        assert_eq!(Packet::decode(&p.encode()).unwrap(), p);
    }
}

#[test]
fn encoded_len_equals_tier() {
    assert_eq!(sample(Tier::S, 10).encode().len(), 245);
    assert_eq!(sample(Tier::M, 10).encode().len(), 1024);
    assert_eq!(sample(Tier::L, 10).encode().len(), 16384);
}

#[test]
fn max_payload_s_is_203() {
    assert_eq!(Tier::fit(203).unwrap(), Tier::S);
    assert_eq!(Tier::fit(204).unwrap(), Tier::M);
    assert_eq!(Tier::fit(982).unwrap(), Tier::M);
    assert_eq!(Tier::fit(983).unwrap(), Tier::L);
}

#[test]
fn too_large_rejected() {
    assert_eq!(Tier::fit(16342).unwrap(), Tier::L);
    assert_eq!(Tier::fit(16343), Err(PacketError::TooLarge));
    assert_eq!(Tier::fit(usize::MAX), Err(PacketError::TooLarge));
}

#[test]
fn ack_verifies_only_with_secret() {
    let mut rng = StdRng::seed_from_u64(1);
    let secret = ack::new_secret(&mut rng);
    let other = ack::new_secret(&mut rng);
    assert_ne!(secret, other);
    let id = ack::packet_id_for(&secret);
    assert!(ack::verify(&id, &secret));
    assert!(!ack::verify(&id, &other));
}

#[test]
fn ack_packet_carries_id_and_secret() {
    let mut rng = StdRng::seed_from_u64(2);
    let secret = ack::new_secret(&mut rng);
    let mut acked = sample(Tier::M, 50);
    acked.id = ack::packet_id_for(&secret);
    let now = 1_000_000;
    let a = Packet::ack(&acked, secret, now, &mut rng);
    assert_eq!(a.kind, Kind::Ack);
    assert_eq!(a.tier, Tier::S);
    assert_eq!(a.mailbox, acked.mailbox);
    assert_eq!(a.hops, DEFAULT_HOPS);
    assert_eq!(a.expires_at as u64, now + DEFAULT_TTL_SECS);
    assert_ne!(a.id, acked.id);
    assert_eq!(&a.payload[..16], &acked.id.0);
    assert_eq!(&a.payload[16..], &secret);
    assert_eq!(Packet::decode(&a.encode()).unwrap(), a);
    // saturation
    let late = Packet::ack(&acked, secret, u64::MAX, &mut rng);
    assert_eq!(late.expires_at, u32::MAX);
}

#[test]
fn decode_rejects_truncated() {
    let e = sample(Tier::S, 10).encode();
    assert!(Packet::decode(&e[..244]).is_err());
    assert!(Packet::decode(&[]).is_err());
    let mut long = e.clone();
    long.push(0);
    assert!(Packet::decode(&long).is_err());
}

#[test]
fn decode_rejects_bad_version() {
    let mut e = sample(Tier::S, 10).encode();
    e[0] = 1;
    assert!(Packet::decode(&e).is_err());
}

#[test]
fn decode_rejects_unknown_tier_and_kind() {
    let mut e = sample(Tier::S, 10).encode();
    e[3] = 9;
    assert!(Packet::decode(&e).is_err());
    let mut e = sample(Tier::S, 10).encode();
    e[1] = 9;
    assert!(Packet::decode(&e).is_err());
}

#[test]
fn decode_rejects_lying_length() {
    let mut e = sample(Tier::S, 10).encode();
    e[40] = 0xFF;
    e[41] = 0xFF;
    assert!(Packet::decode(&e).is_err());
    // 204 > 203 in tier S
    e[40] = 0;
    e[41] = 204;
    assert!(Packet::decode(&e).is_err());
}

#[test]
fn decode_rejects_nonzero_padding() {
    let mut e = sample(Tier::S, 10).encode();
    *e.last_mut().unwrap() = 1;
    assert!(Packet::decode(&e).is_err());
    let mut e = sample(Tier::S, 10).encode();
    e[42 + 10] = 1;
    assert!(Packet::decode(&e).is_err());
}

#[test]
fn encode_oversized_payload_truncates_to_tier_size() {
    let p = sample(Tier::S, 500);
    let e = p.encode();
    assert_eq!(e.len(), Tier::S.size());
    let d = Packet::decode(&e).unwrap();
    assert_eq!(d.payload, p.payload[..203].to_vec());
}

proptest! {
    #[test]
    fn proptest_decode_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..20000)) {
        let _ = Packet::decode(&bytes);
    }

    #[test]
    fn proptest_decode_exact_size_never_panics(
        tier in 0u8..3,
        kind in 0u8..3,
        len in any::<u16>(),
        body in proptest::collection::vec(any::<u8>(), 0..300),
        pad_byte in any::<u8>(),
    ) {
        let size = [245usize, 1024, 16384][tier as usize];
        let mut b = vec![0u8, kind, 8, tier];
        b.extend_from_slice(&[0u8; 36]);
        b.extend_from_slice(&len.to_be_bytes());
        b.extend(body);
        b.resize(size, pad_byte % 2);
        let _ = Packet::decode(&b);
    }
}

#[test]
fn default_expiry_is_seven_days() {
    assert_eq!(DEFAULT_TTL_SECS, 7 * 86_400);
    assert_eq!(u64::from(default_expiry(1_000)), 1_000 + DEFAULT_TTL_SECS);
}

fn device(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn public(dev: &SigningKey) -> [u8; 32] {
    dev.verifying_key().to_bytes()
}

#[test]
fn intro_mailbox_depends_on_sig() {
    assert_ne!(
        intro_mailbox(&public(&device(3)), 20000, &[7; 16]),
        intro_mailbox(&public(&device(5)), 20000, &[7; 16])
    );
}

/// Without the current secret, the mailbox is another: a holder of an old
/// card writes where its owner no longer looks (spec F3 §7.2).
#[test]
fn intro_mailbox_depends_on_the_secret() {
    let a = public(&device(3));
    assert_ne!(
        intro_mailbox(&a, 20000, &[7; 16]),
        intro_mailbox(&a, 20000, &[8; 16])
    );
    // The rescue mailbox takes no secret, and is neither of them.
    let rescue = rescue_mailbox(&a, 20000);
    assert!(rescue.is_some());
    assert_ne!(rescue, intro_mailbox(&a, 20000, &[7; 16]));
}

/// The correctness invariant of the blinding: the day's public key the
/// sender derives from `A` alone (`h_d · A`) is the one of the owner's
/// blinded secret scalar (`a_d · B`, `a_d = h_d · a mod l`).
#[test]
fn blinded_public_matches_blinded_secret() {
    use curve25519_dalek::constants::ED25519_BASEPOINT_POINT as B;
    use ed25519_dalek::hazmat::ExpandedSecretKey;
    for seed in [1u8, 3, 0x21, 0xFE] {
        let dev = device(seed);
        let a = public(&dev);
        for day in [0u32, 1, 20000, u32::MAX] {
            let h = blind_factor(&a, day);
            let esk = ExpandedSecretKey::from(dev.as_bytes());
            let a_d = h * esk.scalar;
            assert_eq!(
                (a_d * B).compress().to_bytes(),
                blind_public(&a, day).unwrap(),
                "seed {seed} day {day}"
            );
        }
    }
}

#[test]
fn blinded_signature_verifies() {
    let dev = device(0x21);
    let a = public(&dev);
    let msg = b"owner message";
    let (blinded, sig) = sign_blinded(&dev, 20000, msg);
    assert_eq!(Some(blinded), blind_public(&a, 20000));
    let sig = Signature::from_bytes(&sig);
    VerifyingKey::from_bytes(&blinded)
        .unwrap()
        .verify_strict(msg, &sig)
        .unwrap();
    // Under the long-term key, another message or another day's key: no.
    assert!(
        VerifyingKey::from_bytes(&a)
            .unwrap()
            .verify_strict(msg, &sig)
            .is_err()
    );
    assert!(
        VerifyingKey::from_bytes(&blinded)
            .unwrap()
            .verify_strict(b"other message", &sig)
            .is_err()
    );
    let other_day = blind_public(&a, 20001).unwrap();
    assert!(
        VerifyingKey::from_bytes(&other_day)
            .unwrap()
            .verify_strict(msg, &sig)
            .is_err()
    );
}

#[test]
fn blinded_keys_differ_each_day() {
    let dev = device(0x21);
    let a = public(&dev);
    let keys: Vec<[u8; 32]> = (19998..20003)
        .map(|d| blind_public(&a, d).unwrap())
        .collect();
    for (i, k) in keys.iter().enumerate() {
        assert_ne!(*k, a);
        for l in &keys[i + 1..] {
            assert_ne!(k, l);
        }
    }
    // The signer's blinded key and nonce prefix change with the day too.
    let msg = b"m";
    let (k1, s1) = sign_blinded(&dev, 20000, msg);
    let (k2, s2) = sign_blinded(&dev, 20001, msg);
    assert_ne!(k1, k2);
    assert_ne!(s1[..32], s2[..32]);
    // Deterministic, like Ed25519.
    assert_eq!(sign_blinded(&dev, 20000, msg), (k1, s1));
    assert_ne!(
        intro_mailbox(&a, 20000, &[7; 16]).unwrap(),
        intro_mailbox(&a, 20001, &[7; 16]).unwrap()
    );
}

#[test]
fn blind_public_rejects_invalid_points() {
    // Not on the curve (no square root for x).
    let mut off = [0u8; 32];
    off[0] = 2;
    assert!(CompressedEdwardsY(off).decompress().is_none());
    assert_eq!(blind_public(&off, 20000), None);
    assert_eq!(intro_mailbox(&off, 20000, &[7; 16]), None);
    assert_eq!(rescue_mailbox(&off, 20000), None);
    // Small order: the identity and a point of order 8.
    let mut identity = [0u8; 32];
    identity[0] = 1;
    assert_eq!(blind_public(&identity, 20000), None);
    let order8 = curve25519_dalek::constants::EIGHT_TORSION[1]
        .compress()
        .to_bytes();
    assert_eq!(blind_public(&order8, 20000), None);
    // A non-canonical encoding (y + p) of a point of large order is
    // refused, its canonical form accepted: one key, one mailbox.
    let p = {
        let mut p = [0xFFu8; 32];
        p[0] = 0xED;
        p[31] = 0x7F;
        p
    };
    let mut seen = 0;
    for y in 2u8..19 {
        for sign in [0u8, 0x80] {
            let mut alias = p;
            alias[0] = 0xED + y;
            alias[31] |= sign;
            let Some(point) = CompressedEdwardsY(alias).decompress() else {
                continue;
            };
            if point.is_small_order() {
                continue;
            }
            seen += 1;
            assert_eq!(blind_public(&alias, 20000), None, "y {y}");
            assert!(blind_public(&point.compress().to_bytes(), 20000).is_some());
        }
    }
    assert!(seen > 0, "no non-canonical point of large order tried");
    let a = public(&device(3));
    let mut sign_flipped = a;
    sign_flipped[31] ^= 0x80;
    // The negated point is valid, and a different key.
    assert!(blind_public(&sign_flipped, 20000).is_some());
    assert_ne!(blind_public(&sign_flipped, 20000), blind_public(&a, 20000));
}

/// The day's blinded key of `device(3)` (spec B3), computed by hand.
fn blinded_vector_key(a: &[u8; 32], day: u32) -> [u8; 32] {
    use sha2::{Digest, Sha512};
    let h: [u8; 64] = Sha512::new()
        .chain_update(b"barking/v2/intro-blind")
        .chain_update(a)
        .chain_update(day.to_le_bytes())
        .finalize()
        .into();
    let h = curve25519_dalek::Scalar::from_bytes_mod_order_wide(&h);
    (h * CompressedEdwardsY(*a).decompress().unwrap())
        .compress()
        .to_bytes()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Rescue mailbox ids are on the wire: pin the derivation (spec B3).
#[test]
fn rescue_mailbox_vector() {
    let a = public(&device(3));
    let day = 20000u32;
    let a_d = blinded_vector_key(&a, day);
    assert_eq!(blind_public(&a, day), Some(a_d));
    let mut input = Vec::new();
    input.extend_from_slice(&a_d);
    input.extend_from_slice(&day.to_le_bytes());
    let full = blake3::derive_key("barking/v2/intro-mailbox", &input);
    let got = rescue_mailbox(&a, day).unwrap();
    assert_eq!(got.0, full[..16]);
    assert_eq!(
        hex(&a_d),
        "f9f268cfa9a34517fdcd37b67006af285346c1a33dcb122ec931f8ec57421b93"
    );
    assert_eq!(hex(&got.0), "521335eae237493a9311860c7cf1e3ee");
}

/// Intro mailbox ids are on the wire: pin the derivation (spec F3 §7.2):
/// `k_d = derive_key("barking/v3/intro-day", intro || day LE)`, then
/// `derive_key("barking/v3/intro-mailbox", a_d || day LE || k_d)[..16]`.
#[test]
fn intro_mailbox_vector() {
    let a = public(&device(3));
    let day = 20000u32;
    let intro: [u8; 16] = core::array::from_fn(|i| i as u8);
    let a_d = blinded_vector_key(&a, day);
    let mut day_input = intro.to_vec();
    day_input.extend_from_slice(&day.to_le_bytes());
    let k_d = blake3::derive_key("barking/v3/intro-day", &day_input);
    assert_eq!(intro_day_key(&intro, day), k_d);
    let mut input = Vec::new();
    input.extend_from_slice(&a_d);
    input.extend_from_slice(&day.to_le_bytes());
    input.extend_from_slice(&k_d);
    let full = blake3::derive_key("barking/v3/intro-mailbox", &input);
    let got = intro_mailbox(&a, day, &intro).unwrap();
    assert_eq!(got.0, full[..16]);
    assert_eq!(intro_mailbox_blinded(&a_d, day, &k_d), got);
    assert_eq!(hex(&got.0), "b8dc228494173b00490e974af0dec5b8");
}
