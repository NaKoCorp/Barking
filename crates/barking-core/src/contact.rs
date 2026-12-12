//! Signed contact card: device list and key bundles, shareable as text.

use crate::crypto::bytes64;
use crate::crypto::labels;
use crate::handshake::VersionedBundle;
use crate::identity::device::MAX_NAME_LEN;
use crate::identity::device_list::MAX_DEVICES;
use crate::identity::{DeviceList, DevicePublic, Fingerprint, RootIdentity};
use crate::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Prefix of the text format (card v3 with its introduction secret).
pub const CARD_PREFIX: &str = "barking3:";
/// Prefixes of the text format of earlier cards: refused.
const OLD_CARD_PREFIXES: [&str; 2] = ["barking1:", "barking2:"];
/// First byte of a binary card v3. An earlier card started with the
/// postcard length of its name (at most `MAX_NAME_LEN` < 0x80, one byte),
/// never with this one.
pub const CARD_V3_MARKER: u8 = 0xB3;
/// Maximum size of a decoded card (bytes): that of an L-tier
/// packet (16 KiB). A larger card could not be sent by a card
/// update or a synchronisation. The heaviest possible one
/// (`MAX_DEVICES` devices, names at their maximum size, plus
/// `MAX_CARD_NODES` hints of `MAX_NODE_HINT_BYTES` bytes) is about
/// 14 KiB (test `max_card_text_roundtrip`).
pub const MAX_CARD_BYTES: usize = 16 * 1024;
/// Maximum size of the text (unpadded base64url of `MAX_CARD_BYTES`,
/// about 22,000 characters), specific to the card: unrelated to the
/// maximum size of a text message.
pub const MAX_TEXT_LEN: usize = CARD_PREFIX.len() + MAX_CARD_BYTES.div_ceil(3) * 4;

/// Maximum number of node hints in a card.
pub const MAX_CARD_NODES: usize = 3;
/// Maximum size of one node hint (bytes). Hints are opaque to the core.
pub const MAX_NODE_HINT_BYTES: usize = 192;

/// Maximum size of an avatar emoji, in bytes: room for a long ZWJ
/// sequence (a family, a flag), not for a sentence.
pub const MAX_AVATAR_EMOJI_LEN: usize = 64;
/// Maximum size of an avatar photo, in bytes. The photo is synchronized
/// with my other devices in a single packet (`SyncOp::Avatar`, L tier,
/// 16 KiB): 12 KiB leaves room for the envelope and the worst-case wire
/// overhead (test `max_avatar_op_fits_one_packet`).
pub const MAX_AVATAR_PHOTO_LEN: usize = 12 * 1024;

/// `Default_Ignorable_Code_Point`, Unicode 15.0 `DerivedCoreProperties.txt`
/// (inclusive ranges): 00AD, 034F, 061C, 115F..1160, 17B4..17B5,
/// 180B..180F, 200B..200F, 202A..202E, 2060..206F, 3164, FE00..FE0F, FEFF,
/// FFA0, FFF0..FFF8, 1BCA0..1BCA3, 1D173..1D17A, E0000..E0FFF.
const DEFAULT_IGNORABLE: [(u32, u32); 17] = [
    (0x00AD, 0x00AD),
    (0x034F, 0x034F),
    (0x061C, 0x061C),
    (0x115F, 0x1160),
    (0x17B4, 0x17B5),
    (0x180B, 0x180F),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x206F),
    (0x3164, 0x3164),
    (0xFE00, 0xFE0F),
    (0xFEFF, 0xFEFF),
    (0xFFA0, 0xFFA0),
    (0xFFF0, 0xFFF8),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0000, 0xE0FFF),
];

/// General category `Cf` (format), Unicode 15.0
/// `DerivedGeneralCategory.txt` (inclusive ranges): 00AD, 0600..0605, 061C,
/// 06DD, 070F, 0890..0891, 08E2, 180E, 200B..200F, 202A..202E, 2060..2064,
/// 2066..206F, FEFF, FFF9..FFFB, 110BD, 110CD, 13430..1343F, 1BCA0..1BCA3,
/// 1D173..1D17A, E0001, E0020..E007F.
const FORMAT: [(u32, u32); 21] = [
    (0x00AD, 0x00AD),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

/// Is `c` a `Default_Ignorable_Code_Point` (zero-width, joiners, variation
/// selectors, bidi marks, tags...)? Names are compared without them.
pub fn is_default_ignorable(c: char) -> bool {
    in_table(&DEFAULT_IGNORABLE, c)
}

fn in_table(table: &[(u32, u32)], c: char) -> bool {
    let c = u32::from(c);
    table.iter().any(|&(lo, hi)| (lo..=hi).contains(&c))
}

/// Allowed although `Cf` / `Default_Ignorable_Code_Point`: the zero-width
/// joiner and the text / emoji variation selectors, which build emoji
/// sequences (a family, "❤️"). The name comparison strips them.
const EMOJI_JOINERS: [char; 3] = ['\u{200D}', '\u{FE0E}', '\u{FE0F}'];

/// A display name a card may carry (spec B9, F17): no control character
/// (`Cc`, which covers `\n` and `\r`), no format character (`Cf`), no
/// `Default_Ignorable_Code_Point` except `EMOJI_JOINERS`, and no other
/// line break (U+2028, U+2029). The empty name is allowed.
pub fn display_name_ok(name: &str) -> bool {
    !name.chars().any(|c| {
        if EMOJI_JOINERS.contains(&c) {
            return false;
        }
        c.is_control()
            || c == '\u{2028}'
            || c == '\u{2029}'
            || in_table(&FORMAT, c)
            || in_table(&DEFAULT_IGNORABLE, c)
    })
}

/// The picture I gave a contact. Synchronized with my other devices
/// (`SyncOp::Avatar`, last writer wins) and copied by a link; never
/// logged nor sent to the contact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContactAvatar {
    Emoji(String),
    /// A JPEG file.
    Photo(Vec<u8>),
}

impl ContactAvatar {
    /// Refuses what the apps could not show: a blank emoji, one with a
    /// control character (a newline would break a list row), or a photo
    /// that is not a JPEG. Too long: `TooLarge`.
    pub fn check(&self) -> Result<()> {
        match self {
            ContactAvatar::Emoji(value) => {
                if value.len() > MAX_AVATAR_EMOJI_LEN {
                    return Err(CoreError::TooLarge);
                }
                if value.trim().is_empty() || value.chars().any(char::is_control) {
                    return Err(CoreError::Malformed("invalid avatar emoji"));
                }
            }
            ContactAvatar::Photo(jpeg) => {
                if jpeg.len() > MAX_AVATAR_PHOTO_LEN {
                    return Err(CoreError::TooLarge);
                }
                if !jpeg.starts_with(&[0xFF, 0xD8]) {
                    return Err(CoreError::Malformed("avatar photo is not a JPEG"));
                }
            }
        }
        Ok(())
    }
}

/// An identity's introduction secret (spec F3 §7.2): the same on all its
/// devices, carried by its card outside the root signature so that any of
/// them can renew it. Without the current one, nobody finds the
/// introduction mailboxes of its devices. `at` is when it was drawn (Unix
/// seconds): of two secrets, the one with the greater `(at, secret)` is the
/// newer, on every device that compares them, whatever the order they
/// arrived in. A secret drawn by a recovery from the phrase supersedes the
/// lost device's the same way. It tells a card holder nothing the device
/// list does not: its version and certificates are dates too.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Intro {
    pub secret: [u8; barking_packet::INTRO_SECRET_LEN],
    pub at: u64,
}

impl Intro {
    /// A secret drawn at `now`.
    pub fn generate(rng: &mut impl rand_core::CryptoRng, now: u64) -> Intro {
        let mut secret = [0u8; barking_packet::INTRO_SECRET_LEN];
        rng.fill_bytes(&mut secret);
        Intro { secret, at: now }
    }

    /// The first secret of a new or recovered identity, at `now`: derived
    /// from the secret keys of its first device (`device_secret`, which
    /// never leaves it), so that nobody else can compute it, and without
    /// drawing from the caller's generator. Renewals draw.
    pub fn first(device_secret: &[u8], now: u64) -> Intro {
        let full = blake3::derive_key(crate::crypto::labels::INTRO_FIRST, device_secret);
        let mut secret = [0u8; barking_packet::INTRO_SECRET_LEN];
        secret.copy_from_slice(&full[..barking_packet::INTRO_SECRET_LEN]);
        Intro { secret, at: now }
    }

    /// A new secret, drawn at `now`, that supersedes this one even when
    /// the clock is behind its date.
    pub fn renewed(&self, rng: &mut impl rand_core::CryptoRng, now: u64) -> Intro {
        Intro::generate(rng, now.max(self.at.saturating_add(1)))
    }

    /// True if this secret supersedes `other`.
    pub fn newer_than(&self, other: &Intro) -> bool {
        (self.at, self.secret) > (other.at, other.secret)
    }
}

/// The introduction secret of the cards the unit tests sign.
#[cfg(test)]
pub(crate) const TEST_INTRO: Intro = Intro {
    secret: [0x1A; barking_packet::INTRO_SECRET_LEN],
    at: 0,
};

/// A contact card. Serialized with serde (inside a message body or the
/// encrypted store) as the length-prefixed bytes of [`ContactCard::encode`],
/// so that every decode goes through [`ContactCard::decode`] (v3 only).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ContactCard {
    pub display_name: String,
    pub devices: DeviceList,
    pub bundles: Vec<VersionedBundle>,
    pub sig: [u8; 64],
    /// Opaque node hints (at most [`MAX_CARD_NODES`] of at most
    /// [`MAX_NODE_HINT_BYTES`] bytes), covered by the signature. The core
    /// never decodes them.
    pub nodes: Vec<Vec<u8>>,
    /// The identity's introduction secret. Not covered by the signature:
    /// any device of the identity renews it.
    pub intro: Intro,
    /// The identity's stamp (`crate::stamp`), once computed. Not covered
    /// by the signature: it is bound to the root key alone. A card without
    /// a valid one is refused (`check_card`), unless the stored card of the
    /// same contact has one.
    pub stamp: Option<u64>,
}

/// Card v3: `CARD_V3_MARKER || postcard(CardV3)`.
#[derive(Serialize, Deserialize)]
struct CardV3 {
    display_name: String,
    devices: DeviceList,
    bundles: Vec<VersionedBundle>,
    #[serde(with = "bytes64")]
    sig: [u8; 64],
    nodes: Vec<Vec<u8>>,
    intro: Intro,
    stamp: Option<u64>,
}

pub(crate) fn check_nodes(nodes: &[Vec<u8>]) -> Result<()> {
    if nodes.len() > MAX_CARD_NODES || nodes.iter().any(|n| n.len() > MAX_NODE_HINT_BYTES) {
        return Err(CoreError::TooLarge);
    }
    Ok(())
}

/// Signed bytes of a card v3: `CARD_V3_MARKER || postcard(name, devices,
/// bundles, nodes)`. The marker keeps them apart from the signed bytes of
/// earlier cards, which started with the length of the name.
fn signed_bytes_v3(
    name: &str,
    devices: &DeviceList,
    bundles: &[VersionedBundle],
    nodes: &[Vec<u8>],
) -> Result<Vec<u8>> {
    postcard::to_extend(&(name, devices, bundles, nodes), vec![CARD_V3_MARKER])
        .map_err(|_| CoreError::Malformed("card not serializable"))
}

/// Checks once the root signature holds: the device list, then exactly one
/// bundle per listed device (spec §5.4: a card carries the current
/// generation of each of its devices), without one-time key.
fn check_devices_and_bundles(devices: &DeviceList, bundles: &[VersionedBundle]) -> Result<()> {
    devices.verify()?;
    let known: HashSet<_> = devices.certs.iter().map(|c| c.device.id()).collect();
    let mut seen = HashSet::new();
    for b in bundles.iter().map(|vb| &vb.bundle) {
        let id = b.device.id();
        if !known.contains(&id) {
            return Err(CoreError::Malformed("key bundle of an unknown device"));
        }
        if !seen.insert(id) {
            return Err(CoreError::Malformed("duplicate key bundle"));
        }
        if b.opk.is_some() {
            return Err(CoreError::Malformed("one-time key forbidden"));
        }
    }
    if seen.len() != known.len() {
        return Err(CoreError::Malformed("device without key bundle"));
    }
    Ok(())
}

/// Checks that `bundles` holds a key bundle for every device of `devices`,
/// before a card is signed with them: `Malformed("device without key
/// bundle")` otherwise, rather than a card that leaves a device out.
pub(crate) fn require_bundles(devices: &DeviceList, bundles: &[VersionedBundle]) -> Result<()> {
    if devices
        .certs
        .iter()
        .all(|c| bundles.iter().any(|b| b.bundle.device == c.device))
    {
        Ok(())
    } else {
        Err(CoreError::Malformed("device without key bundle"))
    }
}

impl ContactCard {
    pub fn sign(
        root: &RootIdentity,
        name: &str,
        devices: DeviceList,
        bundles: Vec<VersionedBundle>,
        nodes: Vec<Vec<u8>>,
        intro: Intro,
    ) -> Result<Self> {
        if name.len() > MAX_NAME_LEN {
            return Err(CoreError::TooLarge);
        }
        if !display_name_ok(name) {
            return Err(CoreError::Malformed("display name"));
        }
        check_nodes(&nodes)?;
        let bytes = signed_bytes_v3(name, &devices, &bundles, &nodes)?;
        let sig = root.sign(labels::CONTACT_CARD, &bytes);
        Ok(ContactCard {
            display_name: name.to_owned(),
            devices,
            bundles,
            sig,
            nodes,
            intro,
            stamp: None,
        })
    }

    /// Binary encoding, always v3: `CARD_V3_MARKER || postcard(CardV3)`.
    pub fn encode(&self) -> Vec<u8> {
        // Serialization of a structure with no invalid state: cannot fail
        // (postcard into a `Vec`).
        postcard::to_extend(
            &CardV3 {
                display_name: self.display_name.clone(),
                devices: self.devices.clone(),
                bundles: self.bundles.clone(),
                sig: self.sig,
                nodes: self.nodes.clone(),
                intro: self.intro,
                stamp: self.stamp,
            },
            vec![CARD_V3_MARKER],
        )
        .unwrap_or_default()
    }

    /// Decodes a card (without verifying it): v3 only. An earlier card is
    /// `Malformed("old card format")`; trailing bytes are an error.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let Some((&CARD_V3_MARKER, body)) = bytes.split_first() else {
            return Err(CoreError::Malformed("old card format"));
        };
        let c = match postcard::take_from_bytes::<CardV3>(body) {
            Ok((c, [])) => c,
            Ok(_) => return Err(CoreError::Malformed("extra bytes after the card")),
            Err(_) => return Err(CoreError::Malformed("unreadable card")),
        };
        check_nodes(&c.nodes)?;
        Ok(ContactCard {
            display_name: c.display_name,
            devices: c.devices,
            bundles: c.bundles,
            sig: c.sig,
            nodes: c.nodes,
            intro: c.intro,
            stamp: c.stamp,
        })
    }

    /// Verifies a card: sizes, display name (`display_name_ok`, else
    /// `Malformed("display name")`), root signature, device list, then
    /// each versioned bundle (device signatures, one per listed device, no
    /// one-time key).
    pub fn verify(&self) -> Result<()> {
        if self.display_name.len() > MAX_NAME_LEN || self.bundles.len() > MAX_DEVICES {
            return Err(CoreError::TooLarge);
        }
        check_nodes(&self.nodes)?;
        if !display_name_ok(&self.display_name) {
            return Err(CoreError::Malformed("display name"));
        }
        let bytes = signed_bytes_v3(
            &self.display_name,
            &self.devices,
            &self.bundles,
            &self.nodes,
        )?;
        self.devices
            .root
            .verify(labels::CONTACT_CARD, &bytes, &self.sig)?;
        for vb in &self.bundles {
            vb.verify()?;
        }
        check_devices_and_bundles(&self.devices, &self.bundles)
    }

    /// The versioned bundle this card carries for `device`, if any.
    pub fn bundle_of(&self, device: &DevicePublic) -> Option<&VersionedBundle> {
        self.bundles.iter().find(|vb| vb.bundle.device == *device)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.devices.root.fingerprint()
    }

    pub fn to_text(&self) -> String {
        let bytes = self.encode();
        format!(
            "{CARD_PREFIX}{}",
            data_encoding::BASE64URL_NOPAD.encode(&bytes)
        )
    }

    /// Imports a card from its text: `barking3:` only, verified. A
    /// `barking1:` or `barking2:` card is `Malformed("old card format")`.
    pub fn from_text(s: &str) -> Result<Self> {
        let s = s.trim();
        if OLD_CARD_PREFIXES.iter().any(|p| s.starts_with(p)) {
            return Err(CoreError::Malformed("old card format"));
        }
        let body = s
            .strip_prefix(CARD_PREFIX)
            .ok_or(CoreError::Malformed("unknown card prefix"))?;
        if CARD_PREFIX.len() + body.len() > MAX_TEXT_LEN {
            return Err(CoreError::TooLarge);
        }
        let bytes = data_encoding::BASE64URL_NOPAD
            .decode(body.as_bytes())
            .map_err(|_| CoreError::Malformed("unreadable card"))?;
        let card = Self::decode(&bytes)?;
        card.verify()?;
        Ok(card)
    }
}

impl Serialize for ContactCard {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.encode())
    }
}

impl<'de> Deserialize<'de> for ContactCard {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = ContactCard;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an encoded contact card")
            }
            fn visit_bytes<E: serde::de::Error>(
                self,
                v: &[u8],
            ) -> std::result::Result<Self::Value, E> {
                if v.len() > MAX_CARD_BYTES {
                    return Err(E::custom("card too large"));
                }
                ContactCard::decode(v).map_err(E::custom)
            }
        }
        d.deserialize_bytes(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handshake::PrekeySecrets;
    use crate::identity::{DeviceCertificate, DeviceKeys};
    use proptest::prelude::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    struct Fixture {
        root: RootIdentity,
        dev: DeviceKeys,
        secrets: PrekeySecrets,
        list: DeviceList,
    }

    fn fixture() -> Fixture {
        let mut rng = StdRng::seed_from_u64(10);
        let (root, _) = RootIdentity::generate(&mut rng);
        let dev = DeviceKeys::generate(&mut rng);
        let secrets = PrekeySecrets::generate(&mut rng, 2);
        let cert = DeviceCertificate::issue(&root, &dev, "tel", 1).unwrap();
        let list = DeviceList::sign(&root, 1, vec![cert]).unwrap();
        Fixture {
            root,
            dev,
            secrets,
            list,
        }
    }

    fn vbundle(f: &Fixture, dev: &DeviceKeys, with_opk: bool) -> VersionedBundle {
        VersionedBundle::sign(dev, f.secrets.bundle(dev, with_opk), 2, 1_700_000_000)
    }

    fn card(f: &Fixture) -> ContactCard {
        let b = vbundle(f, &f.dev, false);
        ContactCard::sign(
            &f.root,
            "Alice",
            f.list.clone(),
            vec![b],
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap()
    }

    /// Text of the v3 card of `fixture()` / `card()`, frozen when the
    /// introduction secret and the stamp came in (`barking3:`).
    const CARD_V3_TEXT: &str = include_str!("../tests/data/card_v3.txt");

    #[test]
    fn card_v3_roundtrip() {
        let f = fixture();
        let c = card(&f);
        c.verify().unwrap();
        let bytes = c.encode();
        assert_eq!(bytes[0], CARD_V3_MARKER);
        assert_eq!(ContactCard::decode(&bytes).unwrap(), c);
        let t = c.to_text();
        assert!(t.starts_with("barking3:"));
        assert_eq!(ContactCard::from_text(&t).unwrap(), c);
        assert_eq!(c.fingerprint(), f.root.public().fingerprint());
        // Inside a message body (serde form, length-prefixed).
        let wire = postcard::to_allocvec(&c).unwrap();
        assert_eq!(postcard::from_bytes::<ContactCard>(&wire).unwrap(), c);
    }

    #[test]
    fn card_v3_golden_bytes() {
        let f = fixture();
        let c = card(&f);
        assert_eq!(c.to_text(), CARD_V3_TEXT.trim());
        let frozen = ContactCard::from_text(CARD_V3_TEXT).unwrap();
        assert_eq!(frozen, c);
        // Signed bytes: marker, then postcard(name, devices, bundles, nodes).
        let mut signed = vec![CARD_V3_MARKER];
        signed.extend(
            postcard::to_allocvec(&(&c.display_name, &c.devices, &c.bundles, &c.nodes)).unwrap(),
        );
        c.devices
            .root
            .verify(labels::CONTACT_CARD, &signed, &c.sig)
            .unwrap();
    }

    #[test]
    fn old_text_prefix_refused() {
        let old = Err(CoreError::Malformed("old card format"));
        assert_eq!(ContactCard::from_text("  barking1:AAAA "), old);
        // Even with v3 bytes behind the old prefix.
        for prefix in ["barking1:", "barking2:"] {
            let current = card(&fixture()).to_text().replacen("barking3:", prefix, 1);
            assert_eq!(ContactCard::from_text(&current), old, "{prefix}");
        }
        let unknown = card(&fixture())
            .to_text()
            .replacen("barking3:", "barking4:", 1);
        assert_eq!(
            ContactCard::from_text(&unknown),
            Err(CoreError::Malformed("unknown card prefix"))
        );
    }

    #[test]
    fn v3_marker_never_starts_legacy_card() {
        // An earlier card started with the one-byte postcard length of its
        // name: never the marker. Such bytes are refused.
        const { assert!(MAX_NAME_LEN < 0x80) };
        assert!(usize::from(CARD_V3_MARKER) > MAX_NAME_LEN);
        let old = Err(CoreError::Malformed("old card format"));
        let f = fixture();
        let mut bytes = card(&f).encode();
        assert_eq!(bytes[0], CARD_V3_MARKER);
        bytes[0] = 5;
        assert_eq!(ContactCard::decode(&bytes), old);
        assert_eq!(ContactCard::decode(&[]), old);
    }

    #[test]
    fn display_name_rejects_invisibles() {
        for bad in [
            "Mom\u{200B}",
            "a\u{2060}",
            "\u{FEFF}x",
            "x\u{061C}",
            "a\nb",
            "\u{202E}x",
            "a\rb",
            "a\u{2028}b",
            "a\u{0000}",
            "a\u{00AD}b",
            "a\u{E0041}",
            "a\u{200C}",
            "a\u{FE00}",
            "a\u{180B}",
        ] {
            assert!(!display_name_ok(bad), "{bad:?}");
        }
        // Emoji sequences: zero-width joiner and variation selectors.
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let heart = "\u{2764}\u{FE0F}";
        let text_style = "\u{2764}\u{FE0E}";
        for good in [
            "Zoé",
            "Léa-Marie",
            "",
            "李小龍",
            "O'Brien",
            "Ana María",
            family,
            heart,
            text_style,
            "Mom ❤️",
        ] {
            assert!(display_name_ok(good), "{good:?}");
        }
        let f = fixture();
        let refused = Err(CoreError::Malformed("display name"));
        assert_eq!(
            ContactCard::sign(
                &f.root,
                "Mom\u{200B}",
                f.list.clone(),
                vec![],
                vec![],
                crate::contact::TEST_INTRO
            )
            .map(|_| ()),
            refused
        );
        // A card signed elsewhere with such a name does not verify.
        let c = signed_anyway(&f, "Mom\u{200B}");
        assert_eq!(c.verify(), refused);
        assert_eq!(ContactCard::from_text(&c.to_text()).map(|_| ()), refused);
    }

    /// A v3 card signed by the fixture's root without the name rule.
    fn signed_anyway(f: &Fixture, name: &str) -> ContactCard {
        let bundles = vec![vbundle(f, &f.dev, false)];
        let bytes = signed_bytes_v3(name, &f.list, &bundles, &[]).unwrap();
        ContactCard {
            display_name: name.to_owned(),
            devices: f.list.clone(),
            bundles,
            sig: f.root.sign(labels::CONTACT_CARD, &bytes),
            nodes: Vec::new(),
            intro: TEST_INTRO,
            stamp: None,
        }
    }

    #[test]
    fn bundle_for_unknown_device_rejected() {
        let f = fixture();
        let mut rng = StdRng::seed_from_u64(11);
        let other = DeviceKeys::generate(&mut rng);
        let b = vbundle(&f, &other, false);
        let c = ContactCard::sign(
            &f.root,
            "Alice",
            f.list.clone(),
            vec![b],
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        assert!(c.verify().is_err());
        assert!(ContactCard::from_text(&c.to_text()).is_err());
    }

    #[test]
    fn card_with_opk_rejected() {
        let f = fixture();
        let b = vbundle(&f, &f.dev, true);
        assert!(b.bundle.opk.is_some());
        let c = ContactCard::sign(
            &f.root,
            "Alice",
            f.list.clone(),
            vec![b],
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        assert!(c.verify().is_err());
    }

    #[test]
    fn card_missing_device_bundle_fails_verify() {
        let f = fixture();
        let mut rng = StdRng::seed_from_u64(13);
        let second = DeviceKeys::generate(&mut rng);
        let mut certs = f.list.certs.clone();
        certs.push(DeviceCertificate::issue(&f.root, &second, "tab", 1).unwrap());
        let list = DeviceList::sign(&f.root, 2, certs).unwrap();
        let missing = Err(CoreError::Malformed("device without key bundle"));
        // Only the first device's bundle: refused, whoever signed it.
        let one = vec![vbundle(&f, &f.dev, false)];
        assert_eq!(require_bundles(&list, &one), missing);
        let c = ContactCard::sign(
            &f.root,
            "Alice",
            list.clone(),
            one.clone(),
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        assert_eq!(c.verify(), missing);
        assert_eq!(ContactCard::from_text(&c.to_text()).map(|_| ()), missing);
        let none = ContactCard::sign(
            &f.root,
            "Alice",
            list.clone(),
            vec![],
            vec![],
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        assert_eq!(none.verify(), missing);
        // Both: accepted.
        let mut both = one;
        both.push(vbundle(&f, &second, false));
        require_bundles(&list, &both).unwrap();
        ContactCard::sign(
            &f.root,
            "Alice",
            list,
            both,
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap()
        .verify()
        .unwrap();
    }

    #[test]
    fn duplicate_bundle_rejected() {
        let f = fixture();
        let b = vbundle(&f, &f.dev, false);
        let c = ContactCard::sign(
            &f.root,
            "A",
            f.list.clone(),
            vec![b.clone(), b],
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        assert!(c.verify().is_err());
    }

    #[test]
    fn unsigned_bundle_rejected() {
        let f = fixture();
        let b = VersionedBundle {
            bundle: f.secrets.bundle(&f.dev, false),
            r#gen: 0,
            issued_at: 0,
            sig: [0; 64],
        };
        let c = ContactCard::sign(
            &f.root,
            "Alice",
            f.list.clone(),
            vec![b],
            Vec::new(),
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        assert_eq!(c.verify(), Err(CoreError::InvalidSignature));
        assert_eq!(
            ContactCard::from_text(&c.to_text()),
            Err(CoreError::InvalidSignature)
        );
    }

    #[test]
    fn tampered_name_rejected() {
        let f = fixture();
        let mut c = card(&f);
        c.display_name = "Mallory".into();
        assert_eq!(c.verify(), Err(CoreError::InvalidSignature));
    }

    #[test]
    fn tampered_bundle_or_device_list_rejected() {
        let f = fixture();
        let mut c = card(&f);
        c.bundles[0].bundle.spk[0] ^= 1;
        assert!(c.verify().is_err());
        let mut c = card(&f);
        c.bundles[0].r#gen += 1;
        assert!(c.verify().is_err());
        // Another list validly signed by the same root, swapped in after
        // the card was signed.
        let mut c = card(&f);
        c.devices = DeviceList::sign(&f.root, 2, f.list.certs.clone()).unwrap();
        assert!(c.verify().is_err());
    }

    #[test]
    fn long_name_rejected() {
        let f = fixture();
        let long = "x".repeat(65);
        assert!(
            ContactCard::sign(
                &f.root,
                &long,
                f.list.clone(),
                vec![],
                Vec::new(),
                crate::contact::TEST_INTRO
            )
            .is_err()
        );
        let mut c = card(&f);
        c.display_name = long;
        assert!(c.verify().is_err());
    }

    /// Heaviest card: `MAX_DEVICES` devices, names at their maximum size,
    /// `MAX_CARD_NODES` hints of `MAX_NODE_HINT_BYTES` bytes.
    fn max_card() -> ContactCard {
        let mut rng = StdRng::seed_from_u64(12);
        let (root, _) = RootIdentity::generate(&mut rng);
        let mut certs = Vec::new();
        let mut bundles = Vec::new();
        for i in 0..MAX_DEVICES {
            let d = DeviceKeys::generate(&mut rng);
            let name = format!("{i:0>width$}", width = MAX_NAME_LEN);
            certs.push(DeviceCertificate::issue(&root, &d, &name, u64::MAX).unwrap());
            let b = PrekeySecrets::generate(&mut rng, 0).bundle(&d, false);
            bundles.push(VersionedBundle::sign(&d, b, u64::MAX, u64::MAX));
        }
        let list = DeviceList::sign(&root, u64::MAX, certs).unwrap();
        let nodes = (0..MAX_CARD_NODES)
            .map(|i| vec![i as u8; MAX_NODE_HINT_BYTES])
            .collect();
        ContactCard::sign(
            &root,
            &"x".repeat(MAX_NAME_LEN),
            list,
            bundles,
            nodes,
            crate::contact::TEST_INTRO,
        )
        .unwrap()
    }

    #[test]
    fn max_card_text_roundtrip() {
        let c = max_card();
        let t = c.to_text();
        assert!(c.encode().len() <= MAX_CARD_BYTES);
        assert!(t.len() <= MAX_TEXT_LEN, "{} > {MAX_TEXT_LEN}", t.len());
        // Well beyond the size of a text message (4,000 bytes).
        assert!(t.len() > crate::envelope::MAX_TEXT_LEN);
        assert_eq!(ContactCard::from_text(&t).unwrap(), c);
        // One character more than the limit: rejected before decoding.
        let over = format!(
            "{CARD_PREFIX}{}",
            "A".repeat(MAX_TEXT_LEN - CARD_PREFIX.len() + 1)
        );
        assert_eq!(ContactCard::from_text(&over), Err(CoreError::TooLarge));
    }

    #[test]
    fn max_card_still_fits() {
        let c = max_card();
        assert_eq!(c.nodes.len(), MAX_CARD_NODES);
        assert!(c.encode().len() <= MAX_CARD_BYTES);
        assert_eq!(MAX_NODE_HINT_BYTES, 192);
        assert_eq!(ContactCard::decode(&c.encode()).unwrap(), c);
        // Also inside a message body (serde form, length-prefixed).
        let bytes = postcard::to_allocvec(&c).unwrap();
        assert_eq!(postcard::from_bytes::<ContactCard>(&bytes).unwrap(), c);
    }

    #[test]
    fn card_nodes_roundtrip() {
        let f = fixture();
        let b = vbundle(&f, &f.dev, false);
        let nodes = vec![vec![1, 2, 3], vec![9; 192]];
        let c = ContactCard::sign(
            &f.root,
            "Alice",
            f.list.clone(),
            vec![b],
            nodes.clone(),
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        c.verify().unwrap();
        let back = ContactCard::from_text(&c.to_text()).unwrap();
        assert_eq!(back.nodes, nodes);
        assert_eq!(back, c);
    }

    #[test]
    fn card_nodes_are_signed() {
        let f = fixture();
        let b = vbundle(&f, &f.dev, false);
        let mut c = ContactCard::sign(
            &f.root,
            "Alice",
            f.list.clone(),
            vec![b],
            vec![vec![1, 2, 3]],
            crate::contact::TEST_INTRO,
        )
        .unwrap();
        c.nodes[0][1] ^= 1;
        assert_eq!(c.verify(), Err(CoreError::InvalidSignature));
        assert_eq!(
            ContactCard::from_text(&c.to_text()),
            Err(CoreError::InvalidSignature)
        );
        // Removing the hints changes the signed bytes too.
        c.nodes.clear();
        assert_eq!(c.verify(), Err(CoreError::InvalidSignature));
    }

    #[test]
    fn card_nodes_limits() {
        let f = fixture();
        let sign = |nodes: Vec<Vec<u8>>| {
            ContactCard::sign(
                &f.root,
                "Alice",
                f.list.clone(),
                vec![],
                nodes,
                crate::contact::TEST_INTRO,
            )
        };
        assert_eq!(sign(vec![vec![0]; 4]).map(|_| ()), Err(CoreError::TooLarge));
        assert_eq!(
            sign(vec![vec![0; 193]]).map(|_| ()),
            Err(CoreError::TooLarge)
        );
        sign(vec![vec![0; 192]; 3]).unwrap();
        // The same limits apply when decoding a card signed elsewhere.
        for nodes in [vec![vec![0u8]; 4], vec![vec![0u8; 193]]] {
            let mut c = sign(vec![vec![0]]).unwrap();
            c.nodes = nodes;
            assert_eq!(c.verify(), Err(CoreError::TooLarge));
            assert_eq!(
                ContactCard::from_text(&c.to_text()),
                Err(CoreError::TooLarge)
            );
        }
    }

    #[test]
    fn oversized_text_rejected_early() {
        let t = format!("barking3:{}", "A".repeat(200_000));
        assert_eq!(ContactCard::from_text(&t), Err(CoreError::TooLarge));
    }

    /// The introduction secret is outside the root signature (spec F3
    /// §7.2): a device without the root renews it in the stored card, and
    /// the card still verifies, carrying the new secret.
    #[test]
    fn intro_is_outside_the_signature() {
        let mut c = card(&fixture());
        let renewed = c.intro.renewed(&mut StdRng::seed_from_u64(3), 5);
        assert!(renewed.newer_than(&c.intro));
        assert!(!c.intro.newer_than(&renewed));
        c.intro = renewed;
        c.verify().unwrap();
        let back = ContactCard::from_text(&c.to_text()).unwrap();
        assert_eq!(back.intro, renewed);
    }

    /// The stamp is outside the signature too, and travels with the card.
    #[test]
    fn stamp_is_outside_the_signature() {
        let mut c = card(&fixture());
        assert_eq!(c.stamp, None);
        c.stamp = Some(0x0102_0304_0506_0708);
        c.verify().unwrap();
        let back = ContactCard::from_text(&c.to_text()).unwrap();
        assert_eq!(back.stamp, c.stamp);
    }

    /// Of two secrets, the later draw wins; the clock behind the last one
    /// still yields a newer one; equal dates fall to the secret's bytes.
    #[test]
    fn intro_order() {
        let mut rng = StdRng::seed_from_u64(4);
        let first = Intro::generate(&mut rng, 100);
        let behind = first.renewed(&mut rng, 50);
        assert_eq!(behind.at, 101);
        assert!(behind.newer_than(&first));
        let a = Intro {
            secret: [1; 16],
            at: 7,
        };
        let b = Intro {
            secret: [2; 16],
            at: 7,
        };
        assert!(b.newer_than(&a) && !a.newer_than(&b) && !a.newer_than(&a));
    }

    #[test]
    fn trailing_bytes_rejected() {
        let f = fixture();
        let mut bytes = card(&f).encode();
        bytes.push(0);
        assert_eq!(
            ContactCard::decode(&bytes),
            Err(CoreError::Malformed("extra bytes after the card"))
        );
        let t = format!("barking3:{}", data_encoding::BASE64URL_NOPAD.encode(&bytes));
        assert!(ContactCard::from_text(&t).is_err());
    }

    proptest! {
        #[test]
        fn from_text_garbage_never_panics(s in ".*") {
            let _ = ContactCard::from_text(&s);
        }

        #[test]
        fn from_text_prefixed_garbage_never_panics(s in "[A-Za-z0-9_=-]{0,400}") {
            let _ = ContactCard::from_text(&format!("barking3:{s}"));
        }

        #[test]
        fn decode_garbage_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let _ = ContactCard::decode(&bytes);
        }

        #[test]
        fn display_name_ok_never_panics(s in ".*") {
            let _ = display_name_ok(&s);
        }
    }
}
