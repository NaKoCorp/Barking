//! Keys of the moderation bulletin (spec §6.2): the bulletin key, which the
//! site's deployment signs with, and the reserve key, kept offline, which
//! only signs a bulletin that retires a compromised bulletin key. Both are
//! Ed25519. The app, the nodes and the gate pin their public halves.
//!
//! A signature covers `BULLETIN_SIG_CONTEXT || payload` (spec §6.3), where
//! `payload` is the exact bytes of the signed JSON. The bulletin's format
//! and its verification against the pinned keys come with Lot 5.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Signature domain of a bulletin payload.
pub const BULLETIN_SIG_CONTEXT: &[u8] = b"barking/v0/moderation-bulletin";

/// Which of the two signing keys a private key file holds. The prefix of
/// the file's single line names it, so that one is never loaded as the
/// other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRole {
    /// Signs every bulletin, online, in the site's deployment.
    Bulletin,
    /// Offline; signs a bulletin that retires the bulletin key.
    Reserve,
}

impl KeyRole {
    /// Prefix of the private key file's single line.
    pub fn secret_prefix(self) -> &'static str {
        match self {
            KeyRole::Bulletin => "barking-bulletin-key:",
            KeyRole::Reserve => "barking-reserve-key:",
        }
    }
}

/// Key identifier: the first 8 bytes of SHA-256 of the 32-byte public key,
/// written as 16 hex characters in a bulletin's `keyid` and `retired_keys`.
/// SHA-256 so that the site computes it with `node:crypto`.
pub fn key_id(public: &VerifyingKey) -> [u8; 8] {
    let h = Sha256::digest(public.as_bytes());
    h[..8].try_into().expect("8-byte prefix")
}

/// A new signing key.
pub fn generate(rng: &mut impl CryptoRng) -> SigningKey {
    let mut seed = Zeroizing::new([0u8; 32]);
    rng.fill_bytes(seed.as_mut());
    SigningKey::from_bytes(&seed)
}

/// The private key file of `key` in `role`: one line, the role's prefix
/// then the 32-byte seed in unpadded base64url (the `d` of an Ed25519 JWK,
/// which `node:crypto` imports).
pub fn secret_text(role: KeyRole, key: &SigningKey) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "{}{}\n",
        role.secret_prefix(),
        data_encoding::BASE64URL_NOPAD.encode(key.as_bytes())
    ))
}

/// Reads a private key file of `role`; `None` for another role's file or a
/// malformed one.
pub fn from_secret_text(role: KeyRole, text: &str) -> Option<SigningKey> {
    let b64 = text.trim().strip_prefix(role.secret_prefix())?;
    let raw = Zeroizing::new(data_encoding::BASE64URL_NOPAD.decode(b64.as_bytes()).ok()?);
    let seed: Zeroizing<[u8; 32]> = Zeroizing::new(raw.as_slice().try_into().ok()?);
    Some(SigningKey::from_bytes(&seed))
}

/// Signs the exact bytes of a bulletin payload.
pub fn sign_payload(key: &SigningKey, payload: &[u8]) -> Signature {
    key.sign(&signed_bytes(payload))
}

/// Does `sig` by `public` cover `payload`?
pub fn verify_payload(public: &VerifyingKey, payload: &[u8], sig: &Signature) -> bool {
    public.verify(&signed_bytes(payload), sig).is_ok()
}

fn signed_bytes(payload: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(BULLETIN_SIG_CONTEXT.len() + payload.len());
    m.extend_from_slice(BULLETIN_SIG_CONTEXT);
    m.extend_from_slice(payload);
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    #[test]
    fn sign_verify_roundtrip_through_the_file() {
        let mut rng = StdRng::seed_from_u64(1);
        for role in [KeyRole::Bulletin, KeyRole::Reserve] {
            let key = generate(&mut rng);
            let back = from_secret_text(role, &secret_text(role, &key)).unwrap();
            assert_eq!(back.verifying_key(), key.verifying_key());
            let sig = sign_payload(&back, b"{\"schema\":1}");
            assert!(verify_payload(
                &key.verifying_key(),
                b"{\"schema\":1}",
                &sig
            ));
            assert!(!verify_payload(
                &key.verifying_key(),
                b"{\"schema\":2}",
                &sig
            ));
        }
    }

    #[test]
    fn signature_is_domain_separated() {
        let key = generate(&mut StdRng::seed_from_u64(2));
        // A bare signature over the payload is not a bulletin signature.
        let bare = key.sign(b"payload");
        assert!(!verify_payload(&key.verifying_key(), b"payload", &bare));
    }

    #[test]
    fn roles_do_not_mix() {
        let key = generate(&mut StdRng::seed_from_u64(3));
        let text = secret_text(KeyRole::Reserve, &key);
        assert!(from_secret_text(KeyRole::Bulletin, &text).is_none());
        assert!(from_secret_text(KeyRole::Bulletin, "barking-bulletin-key:AAAA").is_none());
    }

    #[test]
    fn key_id_is_sha256_prefix() {
        let key = SigningKey::from_bytes(&[0; 32]);
        let id = key_id(&key.verifying_key());
        let full = Sha256::digest(key.verifying_key().as_bytes());
        assert_eq!(id, full[..8]);
    }
}
