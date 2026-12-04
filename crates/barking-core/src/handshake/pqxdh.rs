//! Hybrid PQXDH handshake (X25519 + ML-KEM-768).

use super::prekeys::{PQ_CT_LEN, PrekeyBundle, PrekeySecrets};
use crate::crypto::{kdf::hkdf_sha256, labels};
use crate::identity::{DeviceKeys, DevicePublic};
use crate::{CoreError, Result};
use core::fmt;
use ml_kem::{Ciphertext, Decapsulate, Encapsulate, EncapsulationKey, MlKem768, TryKeyInit};
use rand_core::CryptoRng;
use serde::{Deserialize, Serialize};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Key material prefix (PQXDH spec: 32 bytes of 0xFF for X25519).
const KM_PREFIX: [u8; 32] = [0xFF; 32];
/// Maximum size of the key material: prefix, 4 DH, ML-KEM secret.
const KM_MAX: usize = 32 * 6;

/// First message from the initiator: what the responder needs to
/// reproduce the computation.
///
/// Not serde: the wire form is written and read by [`InitialMessage::encode`]
/// and [`InitialMessage::decode`] only (0.6.0 form followed by `sig`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct InitialMessage {
    /// X25519 identity key of the initiating device (`DevicePublic.dh`).
    pub ik: [u8; 32],
    /// Initiator's X25519 ephemeral key.
    pub ek: [u8; 32],
    pub spk_id: u32,
    pub pq_id: u32,
    pub opk_id: Option<u32>,
    /// ML-KEM-768 ciphertext (1088 bytes).
    pub kem_ct: Vec<u8>,
    /// Ed25519 signing key of the initiating device (`DevicePublic.sig`):
    /// with `ik`, the responder knows the initiator's `DeviceId` without its
    /// card. `None` only for a message written by 0.6.0 (which did not carry it).
    pub sig: Option<[u8; 32]>,
}

/// 0.6.0 wire form of [`InitialMessage`] (without `sig`).
#[derive(Serialize, Deserialize)]
struct InitialV1 {
    ik: [u8; 32],
    ek: [u8; 32],
    spk_id: u32,
    pq_id: u32,
    opk_id: Option<u32>,
    kem_ct: Vec<u8>,
}

/// Current wire form: the 0.6.0 bytes followed by the 32 bytes of `sig`
/// (postcard concatenates struct fields: no tag, no length).
#[derive(Serialize, Deserialize)]
struct InitialV2 {
    v1: InitialV1,
    sig: [u8; 32],
}

impl InitialMessage {
    /// The initiating device, when the message names its signing key.
    pub fn initiator(&self) -> Option<DevicePublic> {
        self.sig.map(|sig| DevicePublic { sig, dh: self.ik })
    }

    /// Wire bytes: [`InitialV2`] with `sig`, the 0.6.0 form without
    /// (a `pending_initial` stored by 0.6.0 is written back unchanged).
    pub fn encode(&self) -> Result<Vec<u8>> {
        let v1 = InitialV1 {
            ik: self.ik,
            ek: self.ek,
            spk_id: self.spk_id,
            pq_id: self.pq_id,
            opk_id: self.opk_id,
            kem_ct: self.kem_ct.clone(),
        };
        let bytes = match self.sig {
            Some(sig) => postcard::to_allocvec(&InitialV2 { v1, sig }),
            None => postcard::to_allocvec(&v1),
        };
        bytes.map_err(|_| CoreError::Malformed("initial message"))
    }

    /// Reads [`InitialV2`], else the 0.6.0 form (`sig: None`). Any other
    /// remainder is refused. The two forms cannot be confused: `kem_ct` is
    /// length-prefixed, so they differ by exactly 32 bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if let Ok((v2, rest)) = postcard::take_from_bytes::<InitialV2>(bytes)
            && rest.is_empty()
        {
            return Ok(Self::from_v1(v2.v1, Some(v2.sig)));
        }
        let (v1, rest) = postcard::take_from_bytes::<InitialV1>(bytes)
            .map_err(|_| CoreError::Malformed("initial message"))?;
        if !rest.is_empty() {
            return Err(CoreError::Malformed("extra bytes in the initial message"));
        }
        Ok(Self::from_v1(v1, None))
    }

    fn from_v1(v1: InitialV1, sig: Option<[u8; 32]>) -> Self {
        Self {
            ik: v1.ik,
            ek: v1.ek,
            spk_id: v1.spk_id,
            pq_id: v1.pq_id,
            opk_id: v1.opk_id,
            kem_ct: v1.kem_ct,
            sig,
        }
    }
}

/// Secrets resulting from the handshake, shared by both sides.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SessionSecrets {
    pub sk: [u8; 32],
    pub mailbox_secret: [u8; 32],
    /// Associated data: `IK_A_pub || IK_B_pub`.
    pub ad: Vec<u8>,
}

impl fmt::Debug for SessionSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionSecrets(<secret>)")
    }
}

/// Initiator side: verifies the key bundle and derives the session secrets.
///
/// The bundle must in addition belong to an expected device (certificate, device
/// list): it is up to the caller to verify this.
pub fn initiate(
    me: &DeviceKeys,
    bundle: &PrekeyBundle,
    rng: &mut impl CryptoRng,
) -> Result<(SessionSecrets, InitialMessage)> {
    bundle.verify()?;
    let pq_ek = EncapsulationKey::<MlKem768>::new_from_slice(&bundle.pq_ek)
        .map_err(|_| CoreError::Crypto)?;
    let ik_b = PublicKey::from(bundle.device.dh);
    let spk_b = PublicKey::from(bundle.spk);

    let mut ek_bytes = Zeroizing::new([0u8; 32]);
    rng.fill_bytes(ek_bytes.as_mut());
    let ek = StaticSecret::from(*ek_bytes);

    let mut km = new_km();
    push_dh(&mut km, me.dh(&spk_b))?;
    push_dh(&mut km, ek.diffie_hellman(&ik_b).to_bytes())?;
    push_dh(&mut km, ek.diffie_hellman(&spk_b).to_bytes())?;
    if let Some((_, opk)) = &bundle.opk {
        push_dh(
            &mut km,
            ek.diffie_hellman(&PublicKey::from(*opk)).to_bytes(),
        )?;
    }
    let (ct, mut ss) = pq_ek.encapsulate_with_rng(rng);
    km.extend_from_slice(&ss);
    ss.zeroize();

    let me_pub = me.public();
    let secrets = derive(&km, &me_pub.dh, &bundle.device.dh)?;
    let init = InitialMessage {
        ik: me_pub.dh,
        ek: PublicKey::from(&ek).to_bytes(),
        spk_id: bundle.spk_id,
        pq_id: bundle.pq_id,
        opk_id: bundle.opk.map(|(id, _)| id),
        kem_ct: ct.to_vec(),
        sig: Some(me_pub.sig),
    };
    Ok((secrets, init))
}

/// Responder side: reproduces the computation and consumes the one-time key used.
///
/// `secrets` is the generation the Initial names: the caller picks it in its
/// ring by `init.spk_id` and `init.pq_id` together (`PrekeyRing::find_mut`),
/// and starts the responder ratchet from that generation's signed key.
/// Unknown key identifier (signed, ML-KEM or one-time): `NoSession`.
/// On failure, the one-time key is not consumed.
pub fn respond(
    me: &DeviceKeys,
    secrets: &mut PrekeySecrets,
    init: &InitialMessage,
) -> Result<SessionSecrets> {
    if init.spk_id != secrets.spk_id() || init.pq_id != secrets.pq_id() {
        return Err(CoreError::NoSession);
    }
    if init.kem_ct.len() != PQ_CT_LEN {
        return Err(CoreError::Malformed("ML-KEM ciphertext size"));
    }
    let ct = Ciphertext::<MlKem768>::try_from(init.kem_ct.as_slice())
        .map_err(|_| CoreError::Malformed("ML-KEM ciphertext size"))?;
    let opk = match init.opk_id {
        Some(id) => Some(secrets.opk(id).ok_or(CoreError::NoSession)?),
        None => None,
    };
    let ik_a = PublicKey::from(init.ik);
    let ek_a = PublicKey::from(init.ek);
    let spk = secrets.spk();

    let mut km = new_km();
    push_dh(&mut km, spk.diffie_hellman(&ik_a).to_bytes())?;
    push_dh(&mut km, me.dh(&ek_a))?;
    push_dh(&mut km, spk.diffie_hellman(&ek_a).to_bytes())?;
    if let Some(opk) = opk {
        push_dh(&mut km, opk.diffie_hellman(&ek_a).to_bytes())?;
    }
    let mut ss = secrets.pq_dk().decapsulate(&ct);
    km.extend_from_slice(&ss);
    ss.zeroize();

    let session = derive(&km, &init.ik, &me.public().dh)?;
    if let Some(id) = init.opk_id {
        secrets.remove_opk(id);
    }
    Ok(session)
}

fn new_km() -> Zeroizing<Vec<u8>> {
    // Capacity fixed in advance: no reallocation leaves an unerased copy behind.
    let mut km = Zeroizing::new(Vec::with_capacity(KM_MAX));
    km.extend_from_slice(&KM_PREFIX);
    km
}

/// Appends an X25519 output to the key material, rejecting the all-zero output
/// (weak-order point: the exchange would not be contributory).
fn push_dh(km: &mut Zeroizing<Vec<u8>>, mut dh: [u8; 32]) -> Result<()> {
    let acc = dh.iter().fold(0u8, |acc, b| acc | b);
    if acc == 0 {
        return Err(CoreError::Crypto);
    }
    km.extend_from_slice(&dh);
    dh.zeroize();
    Ok(())
}

fn derive(km: &[u8], ik_a: &[u8; 32], ik_b: &[u8; 32]) -> Result<SessionSecrets> {
    let salt = [0u8; 32];
    let mut ad = Vec::with_capacity(64);
    ad.extend_from_slice(ik_a);
    ad.extend_from_slice(ik_b);
    let mut s = SessionSecrets {
        sk: [0u8; 32],
        mailbox_secret: [0u8; 32],
        ad,
    };
    hkdf_sha256(Some(&salt), km, labels::PQXDH_SK, &mut s.sk)?;
    hkdf_sha256(
        Some(&salt),
        km,
        labels::PQXDH_MAILBOX,
        &mut s.mailbox_secret,
    )?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CoreError;
    use crate::crypto::labels;
    use crate::handshake::prekeys::PQ_CT_LEN;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    struct Bob {
        dev: DeviceKeys,
        pre: PrekeySecrets,
    }

    fn bob(rng: &mut StdRng) -> Bob {
        let dev = DeviceKeys::generate(rng);
        let pre = PrekeySecrets::generate(rng, 2);
        Bob { dev, pre }
    }

    fn assert_agree(a: &SessionSecrets, b: &SessionSecrets) {
        assert_eq!(a.sk, b.sk);
        assert_eq!(a.mailbox_secret, b.mailbox_secret);
        assert_eq!(a.ad, b.ad);
        assert_ne!(a.sk, a.mailbox_secret);
        assert_ne!(a.sk, [0u8; 32]);
    }

    #[test]
    fn both_sides_agree() {
        let mut rng = StdRng::seed_from_u64(1);
        let alice = DeviceKeys::generate(&mut rng);
        let mut b = bob(&mut rng);
        for with_opk in [false, true] {
            let bundle = b.pre.bundle(&b.dev, with_opk);
            let (sa, init) = initiate(&alice, &bundle, &mut rng).unwrap();
            assert_eq!(init.ik, alice.public().dh);
            assert_eq!(init.opk_id.is_some(), with_opk);
            let sb = respond(&b.dev, &mut b.pre, &init).unwrap();
            assert_agree(&sa, &sb);
            let mut ad = alice.public().dh.to_vec();
            ad.extend_from_slice(&b.dev.public().dh);
            assert_eq!(sa.ad, ad);
        }
    }

    #[test]
    fn opk_changes_secret() {
        // Same randomness on the initiator side: only the presence of the one-time key differs.
        let mut rng = StdRng::seed_from_u64(2);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let (s1, _) = initiate(
            &alice,
            &b.pre.bundle(&b.dev, false),
            &mut StdRng::seed_from_u64(7),
        )
        .unwrap();
        let (s2, _) = initiate(
            &alice,
            &b.pre.bundle(&b.dev, true),
            &mut StdRng::seed_from_u64(7),
        )
        .unwrap();
        assert_ne!(s1.sk, s2.sk);
    }

    #[test]
    fn tampered_bundle_rejected() {
        let mut rng = StdRng::seed_from_u64(3);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let mut bundle = b.pre.bundle(&b.dev, true);
        bundle.spk[5] ^= 0x40;
        assert_eq!(bundle.verify(), Err(CoreError::InvalidSignature));
        assert_eq!(
            initiate(&alice, &bundle, &mut rng).err(),
            Some(CoreError::InvalidSignature)
        );
    }

    #[test]
    fn opk_consumed_once() {
        let mut rng = StdRng::seed_from_u64(4);
        let alice = DeviceKeys::generate(&mut rng);
        let mut b = bob(&mut rng);
        let bundle = b.pre.bundle(&b.dev, true);
        let (_, init) = initiate(&alice, &bundle, &mut rng).unwrap();
        assert_eq!(b.pre.opk_count(), 2);
        respond(&b.dev, &mut b.pre, &init).unwrap();
        assert_eq!(b.pre.opk_count(), 1);
        assert_eq!(
            respond(&b.dev, &mut b.pre, &init).err(),
            Some(CoreError::NoSession)
        );
        // The next bundle offers another one-time key.
        assert_ne!(b.pre.bundle(&b.dev, true).opk, bundle.opk);
    }

    #[test]
    fn unknown_opk_id_is_no_session() {
        let mut rng = StdRng::seed_from_u64(5);
        let alice = DeviceKeys::generate(&mut rng);
        let mut b = bob(&mut rng);
        let (_, mut init) = initiate(&alice, &b.pre.bundle(&b.dev, true), &mut rng).unwrap();
        // The first identifier after the offered one that Bob does not hold.
        let mut id = init.opk_id.unwrap().wrapping_add(1);
        while b.pre.opk(id).is_some() {
            id = id.wrapping_add(1);
        }
        init.opk_id = Some(id);
        assert_eq!(
            respond(&b.dev, &mut b.pre, &init).err(),
            Some(CoreError::NoSession)
        );
    }

    #[test]
    fn unknown_spk_or_pq_id_is_no_session() {
        let mut rng = StdRng::seed_from_u64(6);
        let alice = DeviceKeys::generate(&mut rng);
        let mut b = bob(&mut rng);
        let (_, init) = initiate(&alice, &b.pre.bundle(&b.dev, false), &mut rng).unwrap();
        let mut i = init.clone();
        i.spk_id ^= 1;
        assert_eq!(
            respond(&b.dev, &mut b.pre, &i).err(),
            Some(CoreError::NoSession)
        );
        let mut i = init.clone();
        i.pq_id ^= 1;
        assert_eq!(
            respond(&b.dev, &mut b.pre, &i).err(),
            Some(CoreError::NoSession)
        );
    }

    #[test]
    fn bundle_without_opk_reusable() {
        let mut rng = StdRng::seed_from_u64(8);
        let a1 = DeviceKeys::generate(&mut rng);
        let a2 = DeviceKeys::generate(&mut rng);
        let mut b = bob(&mut rng);
        let bundle = b.pre.bundle(&b.dev, false);
        let (s1, i1) = initiate(&a1, &bundle, &mut rng).unwrap();
        let (s2, i2) = initiate(&a2, &bundle, &mut rng).unwrap();
        let r1 = respond(&b.dev, &mut b.pre, &i1).unwrap();
        let r2 = respond(&b.dev, &mut b.pre, &i2).unwrap();
        assert_agree(&s1, &r1);
        assert_agree(&s2, &r2);
        assert_ne!(s1.sk, s2.sk);
        assert_ne!(s1.mailbox_secret, s2.mailbox_secret);
        assert_ne!(s1.ad, s2.ad);
        assert_eq!(b.pre.opk_count(), 2);
    }

    #[test]
    fn initial_message_size() {
        let mut rng = StdRng::seed_from_u64(9);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let (_, init) = initiate(&alice, &b.pre.bundle(&b.dev, true), &mut rng).unwrap();
        assert_eq!(init.kem_ct.len(), PQ_CT_LEN);
        let len = init.encode().unwrap().len();
        assert!((1100..=1300).contains(&len), "size {len}");
        assert!(len > 1024, "beyond the M tier: goes in L");
    }

    /// Re-signs a modified bundle, to reach the checks after the signature.
    fn resign(bundle: &mut PrekeyBundle, dev: &DeviceKeys) {
        bundle.sig = dev.sign(labels::PREKEYS, &bundle.signed_bytes());
    }

    #[test]
    fn zero_spk_rejected() {
        let mut rng = StdRng::seed_from_u64(10);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let mut bundle = b.pre.bundle(&b.dev, false);
        bundle.spk = [0u8; 32];
        resign(&mut bundle, &b.dev);
        assert!(bundle.verify().is_ok());
        assert_eq!(
            initiate(&alice, &bundle, &mut rng).err(),
            Some(CoreError::Crypto)
        );
    }

    #[test]
    fn zero_opk_rejected() {
        let mut rng = StdRng::seed_from_u64(11);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let mut bundle = b.pre.bundle(&b.dev, true);
        bundle.opk = bundle.opk.map(|(id, _)| (id, [0u8; 32]));
        resign(&mut bundle, &b.dev);
        assert_eq!(
            initiate(&alice, &bundle, &mut rng).err(),
            Some(CoreError::Crypto)
        );
    }

    #[test]
    fn zero_identity_dh_rejected() {
        // Identity key of the remote device = weak-order point (0): DH2 is zero.
        let mut rng = StdRng::seed_from_u64(12);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let mut bundle = b.pre.bundle(&b.dev, false);
        bundle.device.dh = [0u8; 32];
        resign(&mut bundle, &b.dev);
        assert_eq!(
            initiate(&alice, &bundle, &mut rng).err(),
            Some(CoreError::Crypto)
        );
    }

    #[test]
    fn responder_rejects_zero_points() {
        let mut rng = StdRng::seed_from_u64(13);
        let alice = DeviceKeys::generate(&mut rng);
        let mut b = bob(&mut rng);
        let (_, init) = initiate(&alice, &b.pre.bundle(&b.dev, true), &mut rng).unwrap();
        let mut i = init.clone();
        i.ik = [0u8; 32];
        assert_eq!(
            respond(&b.dev, &mut b.pre, &i).err(),
            Some(CoreError::Crypto)
        );
        let mut i = init.clone();
        i.ek = [0u8; 32];
        assert_eq!(
            respond(&b.dev, &mut b.pre, &i).err(),
            Some(CoreError::Crypto)
        );
        // A failure does not consume the one-time key.
        assert_eq!(b.pre.opk_count(), 2);
        assert!(respond(&b.dev, &mut b.pre, &init).is_ok());
    }

    #[test]
    fn bad_kem_ct_size_rejected() {
        let mut rng = StdRng::seed_from_u64(14);
        let alice = DeviceKeys::generate(&mut rng);
        let mut b = bob(&mut rng);
        let (_, mut init) = initiate(&alice, &b.pre.bundle(&b.dev, false), &mut rng).unwrap();
        init.kem_ct.push(0);
        assert!(matches!(
            respond(&b.dev, &mut b.pre, &init),
            Err(CoreError::Malformed(_))
        ));
        init.kem_ct.truncate(10);
        assert!(matches!(
            respond(&b.dev, &mut b.pre, &init),
            Err(CoreError::Malformed(_))
        ));
    }

    #[test]
    fn tampered_kem_ct_gives_different_secret() {
        // ML-KEM rejects implicitly: the responder derives a different secret.
        let mut rng = StdRng::seed_from_u64(15);
        let alice = DeviceKeys::generate(&mut rng);
        let mut b = bob(&mut rng);
        let (sa, mut init) = initiate(&alice, &b.pre.bundle(&b.dev, false), &mut rng).unwrap();
        init.kem_ct[0] ^= 1;
        let sb = respond(&b.dev, &mut b.pre, &init).unwrap();
        assert_ne!(sa.sk, sb.sk);
    }

    #[test]
    fn debug_hides_session_secrets() {
        let mut rng = StdRng::seed_from_u64(16);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let (sa, _) = initiate(&alice, &b.pre.bundle(&b.dev, false), &mut rng).unwrap();
        assert_eq!(format!("{sa:?}"), "SessionSecrets(<secret>)");
    }

    /// The 0.6.0 wire form, copied here so that the test does not depend
    /// on the production helper.
    #[derive(Serialize)]
    struct Legacy<'a> {
        ik: [u8; 32],
        ek: [u8; 32],
        spk_id: u32,
        pq_id: u32,
        opk_id: Option<u32>,
        kem_ct: &'a [u8],
    }

    fn legacy_bytes(init: &InitialMessage) -> Vec<u8> {
        postcard::to_allocvec(&Legacy {
            ik: init.ik,
            ek: init.ek,
            spk_id: init.spk_id,
            pq_id: init.pq_id,
            opk_id: init.opk_id,
            kem_ct: &init.kem_ct,
        })
        .unwrap()
    }

    #[test]
    fn initial_roundtrips_with_sig() {
        let mut rng = StdRng::seed_from_u64(17);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        for with_opk in [false, true] {
            let (_, init) = initiate(&alice, &b.pre.bundle(&b.dev, with_opk), &mut rng).unwrap();
            assert_eq!(init.sig, Some(alice.public().sig));
            assert_eq!(init.initiator(), Some(alice.public()));
            let bytes = init.encode().unwrap();
            // The 0.6.0 bytes followed by the 32 bytes of `sig`, no Option tag.
            let mut expected = legacy_bytes(&init);
            expected.extend_from_slice(&alice.public().sig);
            assert_eq!(bytes, expected);
            assert_eq!(InitialMessage::decode(&bytes).unwrap(), init);
        }
    }

    #[test]
    fn initial_without_sig_still_decodes() {
        let mut rng = StdRng::seed_from_u64(18);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let (_, init) = initiate(&alice, &b.pre.bundle(&b.dev, true), &mut rng).unwrap();
        let old = InitialMessage::decode(&legacy_bytes(&init)).unwrap();
        assert_eq!(old.sig, None);
        assert_eq!(old.initiator(), None);
        assert_eq!(InitialMessage { sig: None, ..init }, old);
        // Without `sig`, the 0.6.0 form is written back unchanged.
        assert_eq!(old.encode().unwrap(), legacy_bytes(&old));
    }

    #[test]
    fn initial_with_extra_bytes_refused() {
        let mut rng = StdRng::seed_from_u64(19);
        let alice = DeviceKeys::generate(&mut rng);
        let b = bob(&mut rng);
        let (_, init) = initiate(&alice, &b.pre.bundle(&b.dev, false), &mut rng).unwrap();
        let mut bytes = init.encode().unwrap();
        bytes.push(0);
        assert_eq!(
            InitialMessage::decode(&bytes),
            Err(CoreError::Malformed("extra bytes in the initial message"))
        );
        // A partial `sig` (V1 + 1..31 bytes) is refused too.
        let mut partial = legacy_bytes(&init);
        partial.extend_from_slice(&[7; 31]);
        assert_eq!(
            InitialMessage::decode(&partial),
            Err(CoreError::Malformed("extra bytes in the initial message"))
        );
        assert_eq!(
            InitialMessage::decode(&bytes[..10]),
            Err(CoreError::Malformed("initial message"))
        );
    }
}
