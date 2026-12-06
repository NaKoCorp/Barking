//! `X25519MLKEM768` key exchange for TLS 1.3 (draft-ietf-tls-ecdhe-mlkem,
//! code point `0x11EC`).
//!
//! - Client share: `ek_mlkem (1184) || x25519_pub (32)`.
//! - Server share: `ct_mlkem (1088) || x25519_pub (32)`.
//! - Shared secret: `ss_mlkem (32) || ss_x25519 (32)`.
//!
//! The ML-KEM half comes first in shares and secret (unlike
//! `SecP256r1MLKEM768`). The server encapsulates to the client's key, so it
//! implements `start_and_complete`. A share of the wrong length, an ML-KEM
//! key that does not decode, or an all-zero X25519 output is refused with
//! `PeerMisbehaved::InvalidKeyShare`.
//!
//! Randomness comes from the `ring` provider's system generator.

use std::sync::LazyLock;

use barking_hybrid::ml_kem::{
    B32, Ciphertext, Decapsulate, EncapsulationKey, MlKem768, TryKeyInit,
};
use barking_hybrid::x25519_dalek::{PublicKey, StaticSecret};
use barking_hybrid::{DecapsulationKey, MLKEM_CT_LEN, MLKEM_EK_LEN, X25519_LEN, kem_from_seed};
use rustls::crypto::{
    ActiveKeyExchange, CompletedKeyExchange, SecureRandom, SharedSecret, SupportedKxGroup,
};
use rustls::ffdhe_groups::FfdheGroup;
use rustls::{Error, NamedGroup, PeerMisbehaved, ProtocolVersion};
use zeroize::{Zeroize, Zeroizing};

/// Client key share length: `ek_mlkem || x25519_pub`.
pub(crate) const CLIENT_SHARE_LEN: usize = MLKEM_EK_LEN + X25519_LEN;
/// Server key share length: `ct_mlkem || x25519_pub`.
pub(crate) const SERVER_SHARE_LEN: usize = MLKEM_CT_LEN + X25519_LEN;
/// Shared secret length: `ss_mlkem || ss_x25519`.
const SECRET_LEN: usize = 64;

/// The `X25519MLKEM768` hybrid group.
pub static X25519MLKEM768: &dyn SupportedKxGroup = &X25519MlKem768;

/// System generator of the `ring` provider.
static RANDOM: LazyLock<&'static dyn SecureRandom> =
    LazyLock::new(|| rustls::crypto::ring::default_provider().secure_random);

const INVALID_KEY_SHARE: Error = Error::PeerMisbehaved(PeerMisbehaved::InvalidKeyShare);

#[derive(Debug)]
struct X25519MlKem768;

impl SupportedKxGroup for X25519MlKem768 {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let mut seed = Zeroizing::new([0u8; 64]);
        let mut x = Zeroizing::new([0u8; 32]);
        RANDOM.fill(seed.as_mut())?;
        RANDOM.fill(x.as_mut())?;
        Ok(Box::new(client_start(&seed, &x)))
    }

    fn start_and_complete(&self, client_share: &[u8]) -> Result<CompletedKeyExchange, Error> {
        let mut x = Zeroizing::new([0u8; 32]);
        let mut m = Zeroizing::new([0u8; 32]);
        RANDOM.fill(x.as_mut())?;
        RANDOM.fill(m.as_mut())?;
        server_complete(client_share, &x, &m)
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }

    fn usable_for_version(&self, version: ProtocolVersion) -> bool {
        version == ProtocolVersion::TLSv1_3
    }
}

/// Client side, between `ClientHello` and `ServerHello`.
struct ClientKx {
    dk: DecapsulationKey,
    x: StaticSecret,
    share: Vec<u8>,
}

/// Client key pair from a 64-byte ML-KEM seed (`d || z`) and an X25519
/// secret.
fn client_start(kem_seed: &[u8; 64], x: &[u8; 32]) -> ClientKx {
    let (dk, ek) = kem_from_seed(kem_seed);
    let x = StaticSecret::from(*x);
    let mut share = Vec::with_capacity(CLIENT_SHARE_LEN);
    share.extend_from_slice(&ek);
    share.extend_from_slice(PublicKey::from(&x).as_bytes());
    ClientKx { dk, x, share }
}

/// Server side: encapsulates to the client's ML-KEM key with randomness `m`
/// and answers with the X25519 secret `x`.
fn server_complete(
    client_share: &[u8],
    x: &[u8; 32],
    m: &[u8; 32],
) -> Result<CompletedKeyExchange, Error> {
    if client_share.len() != CLIENT_SHARE_LEN {
        return Err(INVALID_KEY_SHARE);
    }
    let (ek, peer_x) = client_share.split_at(MLKEM_EK_LEN);
    let ek = EncapsulationKey::<MlKem768>::new_from_slice(ek).map_err(|_| INVALID_KEY_SHARE)?;
    let x = StaticSecret::from(*x);
    let ss_x = x25519(&x, peer_x)?;
    let (ct, mut ss_kem) = ek.encapsulate_deterministic(&B32::from(*m));

    let mut pub_key = Vec::with_capacity(SERVER_SHARE_LEN);
    pub_key.extend_from_slice(&ct);
    pub_key.extend_from_slice(PublicKey::from(&x).as_bytes());
    let secret = concat_secret(&ss_kem, &ss_x);
    ss_kem.zeroize();
    Ok(CompletedKeyExchange {
        group: NamedGroup::X25519MLKEM768,
        pub_key,
        secret,
    })
}

impl ActiveKeyExchange for ClientKx {
    fn complete(self: Box<Self>, server_share: &[u8]) -> Result<SharedSecret, Error> {
        if server_share.len() != SERVER_SHARE_LEN {
            return Err(INVALID_KEY_SHARE);
        }
        let (ct, peer_x) = server_share.split_at(MLKEM_CT_LEN);
        let ct = Ciphertext::<MlKem768>::try_from(ct).map_err(|_| INVALID_KEY_SHARE)?;
        let ss_x = x25519(&self.x, peer_x)?;
        let mut ss_kem = self.dk.decapsulate(&ct);
        let secret = concat_secret(&ss_kem, &ss_x);
        ss_kem.zeroize();
        Ok(secret)
    }

    /// The X25519 half, offered on its own as well when the configuration
    /// also lists `X25519` (APNs): no `HelloRetryRequest` if the server only
    /// speaks X25519. The QUIC configuration lists only the hybrid group, so
    /// rustls sends nothing more there.
    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        Some((NamedGroup::X25519, &self.share[MLKEM_EK_LEN..]))
    }

    fn complete_hybrid_component(
        self: Box<Self>,
        server_share: &[u8],
    ) -> Result<SharedSecret, Error> {
        Ok(SharedSecret::from(x25519(&self.x, server_share)?.to_vec()))
    }

    fn pub_key(&self) -> &[u8] {
        &self.share
    }

    fn ffdhe_group(&self) -> Option<FfdheGroup<'static>> {
        None
    }

    fn group(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }
}

/// X25519 with a 32-byte peer key; an all-zero output is refused.
fn x25519(secret: &StaticSecret, peer: &[u8]) -> Result<Zeroizing<[u8; 32]>, Error> {
    let peer: [u8; 32] = peer.try_into().map_err(|_| INVALID_KEY_SHARE)?;
    let shared = secret.diffie_hellman(&PublicKey::from(peer));
    if !shared.was_contributory() {
        return Err(INVALID_KEY_SHARE);
    }
    Ok(Zeroizing::new(shared.to_bytes()))
}

/// `ss_mlkem || ss_x25519`; rustls erases the buffer when the secret drops.
fn concat_secret(ss_kem: &[u8], ss_x: &[u8; 32]) -> SharedSecret {
    let mut secret = Vec::with_capacity(SECRET_LEN);
    secret.extend_from_slice(ss_kem);
    secret.extend_from_slice(ss_x);
    SharedSecret::from(secret)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hex_literal::hex;
    use sha2::{Digest, Sha256};

    /// RFC 7748 §6.1 private keys, used as fixed X25519 secrets.
    const ALICE: [u8; 32] =
        hex!("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    const BOB: [u8; 32] = hex!("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
    /// RFC 7748 §6.1 shared secret of ALICE and BOB.
    const ALICE_BOB: [u8; 32] =
        hex!("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");

    fn kem_seed() -> [u8; 64] {
        core::array::from_fn(|i| i as u8)
    }

    fn kem_m() -> [u8; 32] {
        core::array::from_fn(|i| 0x80 + i as u8)
    }

    fn x25519_public(secret: &[u8; 32]) -> [u8; 32] {
        PublicKey::from(&StaticSecret::from(*secret)).to_bytes()
    }

    fn invalid_share() -> rustls::Error {
        rustls::Error::PeerMisbehaved(rustls::PeerMisbehaved::InvalidKeyShare)
    }

    #[test]
    fn kx_roundtrip() {
        let client = X25519MLKEM768.start().unwrap();
        assert_eq!(client.group(), NamedGroup::X25519MLKEM768);
        assert_eq!(client.pub_key().len(), CLIENT_SHARE_LEN);
        assert_eq!(CLIENT_SHARE_LEN, 1216);
        let server = X25519MLKEM768.start_and_complete(client.pub_key()).unwrap();
        assert_eq!(server.group, NamedGroup::X25519MLKEM768);
        assert_eq!(server.pub_key.len(), SERVER_SHARE_LEN);
        assert_eq!(SERVER_SHARE_LEN, 1120);
        let secret = client.complete(&server.pub_key).unwrap();
        assert_eq!(secret.secret_bytes().len(), 64);
        assert_eq!(secret.secret_bytes(), server.secret.secret_bytes());
        // Fresh randomness on each side.
        let other = X25519MLKEM768.start().unwrap();
        assert_ne!(other.pub_key(), X25519MLKEM768.start().unwrap().pub_key());
    }

    #[test]
    fn kx_secret_is_mlkem_then_x25519() {
        let client = client_start(&kem_seed(), &ALICE);
        let server = server_complete(client.pub_key(), &BOB, &kem_m()).unwrap();
        // X25519 half last, and equal to the RFC 7748 shared secret.
        assert_eq!(server.secret.secret_bytes()[32..], ALICE_BOB);
        assert_eq!(server.pub_key[MLKEM_CT_LEN..], x25519_public(&BOB));
        assert_eq!(client.pub_key()[MLKEM_EK_LEN..], x25519_public(&ALICE));
        let secret = Box::new(client).complete(&server.pub_key).unwrap();
        assert_eq!(secret.secret_bytes(), server.secret.secret_bytes());
    }

    #[test]
    fn kx_rejects_bad_lengths() {
        let client = X25519MLKEM768.start().unwrap();
        let share = client.pub_key().to_vec();
        for bad in [
            &share[..1215],
            &[share.as_slice(), &[0]].concat()[..],
            &[][..],
        ] {
            assert_eq!(
                X25519MLKEM768.start_and_complete(bad).err(),
                Some(invalid_share())
            );
        }
        let server = X25519MLKEM768.start_and_complete(&share).unwrap();
        assert_eq!(
            client.complete(&server.pub_key[..1119]).err(),
            Some(invalid_share())
        );
        let client = X25519MLKEM768.start().unwrap();
        let long = [server.pub_key.as_slice(), &[0]].concat();
        assert_eq!(client.complete(&long).err(), Some(invalid_share()));
    }

    #[test]
    fn kx_rejects_zero_x25519() {
        // Low-order X25519 public key (u = 0): all-zero shared secret.
        let client = client_start(&kem_seed(), &ALICE);
        let mut share = client.pub_key().to_vec();
        share[MLKEM_EK_LEN..].fill(0);
        assert_eq!(
            server_complete(&share, &BOB, &kem_m()).err(),
            Some(invalid_share())
        );
        let server = server_complete(client.pub_key(), &BOB, &kem_m()).unwrap();
        let mut reply = server.pub_key.clone();
        reply[MLKEM_CT_LEN..].fill(0);
        assert_eq!(
            Box::new(client).complete(&reply).err(),
            Some(invalid_share())
        );
        let client = client_start(&kem_seed(), &ALICE);
        assert_eq!(
            Box::new(client).complete_hybrid_component(&[0; 32]).err(),
            Some(invalid_share())
        );
    }

    #[test]
    fn kx_rejects_invalid_encapsulation_key() {
        // ML-KEM encapsulation key with coefficients >= q (FIPS 203 §7.2).
        let mut share = client_start(&kem_seed(), &ALICE).pub_key().to_vec();
        share[..MLKEM_EK_LEN - 32].fill(0xff);
        assert_eq!(
            server_complete(&share, &BOB, &kem_m()).err(),
            Some(invalid_share())
        );
    }

    #[test]
    fn hybrid_component_is_the_x25519_half() {
        let client = client_start(&kem_seed(), &ALICE);
        let (group, share) = client.hybrid_component().unwrap();
        assert_eq!(group, NamedGroup::X25519);
        assert_eq!(share, x25519_public(&ALICE));
        let secret = Box::new(client)
            .complete_hybrid_component(&x25519_public(&BOB))
            .unwrap();
        assert_eq!(secret.secret_bytes(), ALICE_BOB);
    }

    /// Frozen vectors checked against a reference implementation: rustls
    /// 0.23.46 `crypto::aws_lc_rs::kx_group::X25519MLKEM768` (AWS-LC, see
    /// `rustls-0.23.46/src/crypto/aws_lc_rs/pq/{mod,hybrid}.rs`). No published
    /// X25519MLKEM768 byte vector exists in the local crate sources, so on
    /// 2026-12-04 a throwaway program (in the task 2 report) ran both
    /// directions once and printed the bytes below:
    /// 1. our client (ML-KEM seed 00..3f, X25519 secret ALICE) → reference
    ///    server `start_and_complete`: its share (ct || x25519) and secret;
    /// 2. reference client `start` → our server (X25519 secret BOB, ML-KEM
    ///    m = 80..9f): the reference client's share, and the secret its
    ///    `complete` agreed on.
    #[test]
    fn kx_vector() {
        // Direction 1: our client against the reference server.
        let client = client_start(&kem_seed(), &ALICE);
        assert_eq!(
            Sha256::digest(client.pub_key())[..],
            hex!("86861a628e1a44bde5a2a295155e2a83fe7159d6080d59796e7a6dc50674d2a7")
        );
        let reference_server_share = hex!(
                "07a63d6a02af97e9fc663375c4ead664db75aa3915508593f6dcccf1ab0617df6aae6890e13ed748c71a15b1efe2bcf7"
                "fa7964c8fcd27d46c10a0ca08851cbc70ad663b93c588a24c2c44cf7d0f73c2165f04e23d38e09b289d5ad82b6292159"
                "b7d7b1d3ac13473f8616bab352592f6a017aab64783cf3173776deb6a12f67c47eb9deabc140159289d6ccb4de4c47e7"
                "1cdd5f3602fda5d680228b17c25b7119eb8665924e29a4c5f247d6ee5f5bea0f5dc471bd8e55c496cbf0073455e3584f"
                "f0ce4ef5038a82c2f60890dbfce3db4beadd43fd1171891c098a179674718534b3970a200e1bd4e3bd83033a3c186c0b"
                "0135a1b1ef1e2677615173fa8020fdf822ae9790dcf71cd3a8370ed96d660641398002fe952bb69ede7f7bf8dda52eec"
                "a414352021beb59686a2ab22b5bc4544487c875f7413a4d7fdbd01f978ba7c438b9c561e08200c299a3e0d9c2416f7f9"
                "1a3494d0d12c2e4e36dc1e064669a9e042781cf106153ae6139f05e23533cf46c9e61aaddcd889ecb7464945567ce754"
                "b66203faaf005a397e24434dd6146098197e7ba30f81ba30dddd67f7ebc761bb57a230387f3aee91f31ee5dfd0153198"
                "fc15a86e5afd6dcd98648846113b2bf7959bf863e912a90733ecbaa790fe79a45a0cb8c153c0df5624464335bfd9a211"
                "3da1dcf09bfa8517735134e5653d613f65fba8e25aa2a6203a3306fb6cb2777cbba0365f74132a7a1a47d8705a13f011"
                "375bca592dd302607688fdac6a305c5957580bb172e5dd2e0010486d78ce00710eab3ff5a82394ef7871be76b2b5985c"
                "17a245a5bb723f8fa65c880ff0106bea624bde8ec7b1563779ff21c223ca0f7e3d68e50784bb308990b83a93879259a3"
                "01ab05b0e4ed392a9a2d541275b70e26621c4f53f74b9feff8280347cb3a657da934ddd7495f60cc3caedf7344a3de88"
                "b7e475ad5232890494b441a64851a055d9c63c01c48173c25efddfbac3c02e5cd079bc0a6797cabfe6264dff83ed83e7"
                "e78742a1f5c4e91658807eeda8a8fd64eee0137395d872eaaf20d89a41e203734b383550fd2f1f687434f6f35befbf55"
                "4f073c364d8813d32014b1794332939946f19cde968442ea91976137e1bd6425b5c066fe29c1288b2c83ce941cb3dad8"
                "a582aa5476494f73284fa3fb70176f6b12c232f7a6b46dd3b0e03f3d54881512ac8200e80fb1be7049e88c27a138edbd"
                "6eb052d978235a61884ff35a80dfe31ed0c56f60ad7ea90e1904047799d20018c18231ca7e9a414ca28a9f159fe89e69"
                "519b99d3cf76ca7cdba4f3a25ede52482ce0b3c5d54beba993f6eef140a3a5c6652e0ff929e4f1426b695457679167d7"
                "379d428883b64548296b0b3b05a9bccc300b404db2be7bb6b51c5b5a1ec783a8e087eb58318aee106ff9f8f1ea221ee4"
                "b935e0f881a4d0aaa3eb9a0025e0200808d298cd02358f32e5ab75ff940828cab5ca013f067960d4068492436442740c"
                "3fe3a4bfc8659d864db256a9eee12460d3a24ee6f1441f843e6f3fdf35a0f6eb087bd2d579bc0cde543d600000345886"
                "7c757a09cb5a2cb2caf0256dbb614861"
        );
        let secret = Box::new(client).complete(&reference_server_share).unwrap();
        assert_eq!(
            secret.secret_bytes(),
            hex!(
                "c7f0cae01cc0de79a89fb3b3bc54fc10d0ed62de0442ab21b483a77ac8e445be"
                "bff1eef96a05a9f8cb4a90e9a7b28afd96b5f4f6a540993f6904124a6c877314"
            )
        );

        // Direction 2: the reference client against our server.
        let reference_client_share = hex!(
                "7a3c5adc9ac77407a4d14b2583e459f78745b0039bc9d7164b04ad53b29e4e0940dc64c5ddb53e40a51f6eb74845f0ce"
                "fd48849f9a233d821d3ff10a1f235d06a5c6e0a59fd0226686a36723268f8d80b35a21b33cc64792eace34665e822073"
                "64033dc699c2cf33a6889b5eea16825f6b0e15fcb38aa28c8916395ee7529212501b134e8e8c22da18bb6f49076a889c"
                "2c459688f32096c81a4973665bf394ae5acc25ac2045256f97cb03d3722c67936c8754195f1324ed6332fa7645bc392e"
                "47b34dee3cc5177999ca63482f1b649b067ccb1c82e1592719862452d6c658402b70d95d3ac522c7237837d0b379f72e"
                "091c35d1b3a6225a0400bb01e2a4b1effc46c2f37c2fc965c307ca6e30025efa582ff396f037bfa82a3fde0187a3a094"
                "29c9c881e05c35207c1901b1397a25ce956b1b136c95d658a99620dffb5868a616c9407157808104190fdb34ca15ec32"
                "000324404abbcdd94a5f30288ec318788c4c676077aa481b8348ba8edb0126b54c98772277f3608a0c2411fac5acb84a"
                "082600b1e07650dc964ad4544cdc25b22b18f8c33c31d54a5e5228b277af4e8416a80932db25a2db34ca525946563178"
                "e55c2ab1d065f885991f95935d31267843a7249517decbccb1305068c87b5bc4c5fff69955f6013bea412af029cd127a"
                "fd8171a59a1fb0e364001bc0c2c8567d53ca37001324f98f93774bcda01760dc5178104f3a7c9884970f27cbad019146"
                "3b906108ba3b0953ae5697c32e33cdbf35c9e8fb70b6e838ca6490172b4b7392afb96abc10d083879a874bf86f1176c3"
                "a1e349901bc3b580c6dec81ce2f0c3a498720cbb477e813ae6e05f9a32c98e047108c88a18aba0fb084be3b92282c601"
                "97fb008784792bd57ed6b694ec6960614a7686569e0ee7c66de151ffc39f87915d8ea05e2ec6859b504a26aab4c49059"
                "03838e8c0c8faa373651abc03357a40757b3c5b47b8aba91d7344aad013877616486773779135406ec5cbaa970b0165c"
                "26518a3cf62f2187bba484980ef584dbf05891148d514300f41829cc064cd32836ddb0c783482c98a63d85dbc38368bf"
                "ae9960ec536d754937c0aa2130b81a37285ccaf40381d3babdb119445b34fb0504d2caaff6679561985e6203c9a4733d"
                "5d85cb28ab4412acadd0cabf7306a196e7c3cc854aeb79c0ea3135216551f5cc8a42b0a8b65c28aeaa404b44312dbacd"
                "98412b7d9b07ea33b1827868b94a7ffc056146ca3295c8c4e5e83fdc379459f1a076f71f53a277c07c8a45b2a6280cb2"
                "57eac2a89c77d0427446654da5b8b3310a2e1c5610e5d1ac70575993e5b8c956b459d45d39928d9fe51a62b07b38f523"
                "e226227e46878b912ac5d67078253c1f92562ba13ebaa67c1ba57ff27cb631c368bfb92f7a3551481c4eab07ace5dbb2"
                "2943862b53b352e445c52b7e3fe2a90f50319af35813e48c02683bb1314898a4cae1272465c381bdf8bc6953b5db3487"
                "a8767b7b242ec61c104f39697d4547aa674f02a83f34291959d0c4ef5bb63ed92abf750205f84dcee7851a80310ba192"
                "2bbac28a41af4f46b57d1b941f9c7107685a29101c35422865d0c6869cb6149b08fd1920ab0cb367401e14d84285d44d"
                "0aeca5188847339efac5842fbae38a497d7864eaaac0080159a2dbc912e6ec879ab4760012940835445a40bb86309fcb"
                "7f96e2b0382be20460478f58c536934e"
        );
        let server = server_complete(&reference_client_share, &BOB, &kem_m()).unwrap();
        assert_eq!(
            Sha256::digest(&server.pub_key)[..],
            hex!("cea0201675ac0509b60c8c2d1669f28042ba8e7939cea92f4fb45402cf185ac5")
        );
        assert_eq!(
            server.secret.secret_bytes(),
            hex!(
                "62b6e7f7b92e9b0b7a37b5f0d7ea827c5dbe6470eccc23817dcb77c14c00a57e"
                "49fbd19128338ac437db19d46acc3b679b3331d921da62b3ca23d476f4953b79"
            )
        );
    }
}
