//! The signed list of relays a client falls back on when none of the relays
//! it knows answers. The operator signs it offline; the relays keep and
//! serve it, and the site holds a copy. The app, the nodes and the CLI share
//! [`verify`].
//!
//! The file:
//!
//! ```text
//! { "payload": "<base64url of the signed JSON>",
//!   "keyid": "<16 hex>", "sig": "<base64url>" }
//! ```
//!
//! The payload is `{"schema":1,"seq":…,"issued_at":…,"expires_at":…,
//! "relays":["<id>@<ip:port>",…]}`. A signature covers
//! [`LIST_SIG_CONTEXT`] followed by the exact payload bytes, so that a
//! bulletin signature, made by a key that may be the same, is never read as
//! a list signature.

use std::net::SocketAddr;

use ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier as _, VerifyingKey};

use crate::bulletin::key_id;
use crate::node_id::NodeId;
use crate::record::routable;

/// Signature domain of a list payload.
pub const LIST_SIG_CONTEXT: &[u8] = b"barking/v0/relay-list";
/// Largest list file accepted. 32 entries take about 2 KiB: the rest is room
/// for the signature and for later fields.
pub const MAX_LIST_BYTES: usize = 16 * 1024;
/// Most relays a list holds.
pub const MAX_ENTRIES: usize = 32;
/// Longest validity a list may claim: a stolen old list stops working.
pub const MAX_VALIDITY_SECS: u64 = 90 * 86_400;
/// How far in the future an `issued_at` may lie (clock skew).
const MAX_FUTURE_SECS: u64 = 3600;
/// Schema of the signed JSON this code reads.
const SCHEMA: u32 = 1;

/// Key identifier of a signer: [`key_id`] of its public key.
pub type SignerId = [u8; 8];

/// A key that may sign a list, and the only URLs its list is fetched from.
#[derive(Clone, Copy, Debug)]
pub struct Signer {
    pub name: &'static str,
    pub key: [u8; 32],
    pub urls: &'static [&'static str],
}

/// The signers a client trusts. A test key never belongs here: a version that
/// is out keeps its signers for ever.
pub const SIGNERS: &[Signer] = &[Signer {
    name: "NakoCorp",
    // Key identifier 2dcec682b77b38f3.
    key: [
        0x5e, 0x86, 0x60, 0x83, 0x4b, 0xda, 0xaf, 0x54, 0x4f, 0x61, 0xbd, 0xe2, 0x1f, 0xe2, 0x07,
        0xa6, 0xa4, 0xab, 0xa5, 0x89, 0x44, 0xe0, 0xb0, 0x5f, 0xc5, 0x01, 0x0e, 0x8d, 0x69, 0x43,
        0xfb, 0xb2,
    ],
    urls: &["https://www.nakocorp.com/relays/list.json"],
}];

/// The keys of [`SIGNERS`], those a list is checked against.
pub fn signer_keys() -> Vec<VerifyingKey> {
    keys_of(SIGNERS)
}

fn keys_of(signers: &[Signer]) -> Vec<VerifyingKey> {
    signers
        .iter()
        .filter_map(|s| VerifyingKey::from_bytes(&s.key).ok())
        .collect()
}

/// One relay of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RelayEntry {
    pub id: NodeId,
    pub addr: SocketAddr,
}

/// An accepted list. Its serde form is that of the client's own store
/// (`barking-net`, `relay_lists`), not of the signed file.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RelayList {
    pub signer: SignerId,
    pub seq: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub relays: Vec<RelayEntry>,
    /// The file's exact bytes, to keep and serve again.
    pub bytes: Vec<u8>,
}

/// Why a list was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ListRefusal {
    #[error("relay list too large")]
    TooLarge,
    #[error("relay list malformed")]
    Malformed,
    #[error("unknown relay list schema")]
    Schema,
    #[error("signed by an unknown key")]
    UnknownSigner,
    #[error("bad signature")]
    BadSignature,
    #[error("issued in the future")]
    FutureDated,
    #[error("expired")]
    Expired,
    #[error("older than the last accepted list of this signer")]
    Older,
    #[error("an entry is unreadable, duplicated or not routable, or there are too few or too many")]
    BadEntry,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct FileJson {
    payload: String,
    keyid: String,
    sig: String,
}

/// The schema alone of a signed payload, whatever else it holds.
#[derive(serde::Deserialize)]
struct SchemaJson {
    schema: u32,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct PayloadJson {
    schema: u32,
    seq: u64,
    issued_at: u64,
    expires_at: u64,
    relays: Vec<String>,
}

/// The list file of these relays, signed by `key`. The operator's CLI and
/// the tests make lists with it; it does not check what it signs, [`verify`]
/// does.
pub fn sign(
    key: &SigningKey,
    seq: u64,
    issued_at: u64,
    expires_at: u64,
    relays: &[RelayEntry],
) -> Vec<u8> {
    let payload = PayloadJson {
        schema: SCHEMA,
        seq,
        issued_at,
        expires_at,
        relays: relays
            .iter()
            .map(|r| format!("{}@{}", r.id, r.addr))
            .collect(),
    };
    let payload = serde_json::to_vec(&payload).expect("list payload serializes");
    signed_file(key, &payload)
}

fn signed_file(key: &SigningKey, payload: &[u8]) -> Vec<u8> {
    let file = FileJson {
        payload: data_encoding::BASE64URL_NOPAD.encode(payload),
        keyid: data_encoding::HEXLOWER.encode(&key_id(&key.verifying_key())),
        sig: data_encoding::BASE64URL_NOPAD.encode(&key.sign(&signed_bytes(payload)).to_bytes()),
    };
    serde_json::to_vec(&file).expect("list file serializes")
}

fn signed_bytes(payload: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(LIST_SIG_CONTEXT.len() + payload.len());
    m.extend_from_slice(LIST_SIG_CONTEXT);
    m.extend_from_slice(payload);
    m
}

/// The signer and `seq` of the list file `bytes`, whatever its dates and
/// entries: its size, its signature by one of `keys` and its form are
/// checked. For a saved list that expired: its `seq` stays the last accepted
/// one, but only [`verify`] says that a list may be used.
pub fn signed_seq(bytes: &[u8], keys: &[VerifyingKey]) -> Result<(SignerId, u64), ListRefusal> {
    open(bytes, keys).map(|(signer, p)| (signer, p.seq))
}

/// The signed content of the list file `bytes`: size, signature, schema.
fn open(bytes: &[u8], keys: &[VerifyingKey]) -> Result<(SignerId, PayloadJson), ListRefusal> {
    if bytes.len() > MAX_LIST_BYTES {
        return Err(ListRefusal::TooLarge);
    }
    let file: FileJson = serde_json::from_slice(bytes).map_err(|_| ListRefusal::Malformed)?;
    let payload = data_encoding::BASE64URL_NOPAD
        .decode(file.payload.as_bytes())
        .map_err(|_| ListRefusal::Malformed)?;
    let signer: SignerId = parse_hex(&file.keyid).ok_or(ListRefusal::Malformed)?;
    let sig = data_encoding::BASE64URL_NOPAD
        .decode(file.sig.as_bytes())
        .ok()
        .and_then(|b| Signature::from_slice(&b).ok())
        .ok_or(ListRefusal::Malformed)?;
    let key = keys
        .iter()
        .find(|k| key_id(k) == signer)
        .ok_or(ListRefusal::UnknownSigner)?;
    key.verify(&signed_bytes(&payload), &sig)
        .map_err(|_| ListRefusal::BadSignature)?;

    // First, whatever the other fields: a later schema is no malformed list,
    // and a relay that serves one does not lie.
    let SchemaJson { schema } =
        serde_json::from_slice(&payload).map_err(|_| ListRefusal::Malformed)?;
    if schema != SCHEMA {
        return Err(ListRefusal::Schema);
    }
    let p = serde_json::from_slice(&payload).map_err(|_| ListRefusal::Malformed)?;
    Ok((signer, p))
}

/// Checks the list file `bytes` at `now`: its size, a signature by one of
/// `keys`, then its content: schema, validity, date, `seq` not below
/// `last_seq` (the last accepted for this signer; equal is fine, so the same
/// list may be fetched twice) and 1 to [`MAX_ENTRIES`] distinct, readable
/// entries. One bad entry refuses the whole list: half a list is not what
/// the operator signed. A private address is refused unless `allow_private`
/// (tests, a local network).
pub fn verify(
    bytes: &[u8],
    keys: &[VerifyingKey],
    last_seq: Option<u64>,
    now: u64,
    allow_private: bool,
) -> Result<RelayList, ListRefusal> {
    let (signer, p) = open(bytes, keys)?;
    if p.expires_at <= p.issued_at || p.expires_at - p.issued_at > MAX_VALIDITY_SECS {
        return Err(ListRefusal::Malformed);
    }
    if p.issued_at > now.saturating_add(MAX_FUTURE_SECS) {
        return Err(ListRefusal::FutureDated);
    }
    if now >= p.expires_at {
        return Err(ListRefusal::Expired);
    }
    if last_seq.is_some_and(|last| p.seq < last) {
        return Err(ListRefusal::Older);
    }
    if p.relays.is_empty() || p.relays.len() > MAX_ENTRIES {
        return Err(ListRefusal::BadEntry);
    }
    let relays = p
        .relays
        .iter()
        .map(|e| parse_entry(e, allow_private))
        .collect::<Option<Vec<_>>>()
        .ok_or(ListRefusal::BadEntry)?;
    let mut ids: Vec<_> = relays.iter().map(|r| r.id).collect();
    ids.sort_unstable();
    if ids.windows(2).any(|w| w[0] == w[1]) {
        return Err(ListRefusal::BadEntry);
    }
    Ok(RelayList {
        signer,
        seq: p.seq,
        issued_at: p.issued_at,
        expires_at: p.expires_at,
        relays,
        bytes: bytes.to_vec(),
    })
}

/// `<base32 id>@<ip:port>`: the text form of the bootstrap list
/// (`barking-dht` reads it too, but depends on this crate, not the reverse).
fn parse_entry(s: &str, allow_private: bool) -> Option<RelayEntry> {
    let (id, addr) = s.split_once('@')?;
    let id: NodeId = id.parse().ok()?;
    let addr: SocketAddr = addr.parse().ok()?;
    let ok = if allow_private {
        addr.port() != 0
    } else {
        routable(&addr)
    };
    ok.then_some(RelayEntry { id, addr })
}

/// Lowercase hex of exactly `N` bytes.
fn parse_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || s.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    data_encoding::HEXLOWER
        .decode(s.as_bytes())
        .ok()?
        .try_into()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bulletin;

    const NOW: u64 = 1_700_000_000;

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[9; 32])
    }

    fn keys() -> Vec<VerifyingKey> {
        vec![key().verifying_key()]
    }

    fn entry(n: u8) -> RelayEntry {
        RelayEntry {
            id: NodeId([n; 32]),
            addr: SocketAddr::from(([93, 184, 216, n], 4433)),
        }
    }

    fn list_of(entries: &[RelayEntry]) -> Vec<u8> {
        sign(&key(), 5, NOW - 100, NOW + 86_400, entries)
    }

    fn good() -> Vec<u8> {
        list_of(&[entry(1), entry(2)])
    }

    /// A file around a hand-made payload, signed by `key()`.
    fn file_with(payload: &str) -> Vec<u8> {
        signed_file(&key(), payload.as_bytes())
    }

    fn payload(schema: u32, seq: u64, issued: u64, expires: u64, relays: &[String]) -> String {
        serde_json::to_string(&PayloadJson {
            schema,
            seq,
            issued_at: issued,
            expires_at: expires,
            relays: relays.to_vec(),
        })
        .unwrap()
    }

    fn text(n: u8) -> String {
        let e = entry(n);
        format!("{}@{}", e.id, e.addr)
    }

    fn check(bytes: &[u8]) -> Result<RelayList, ListRefusal> {
        verify(bytes, &keys(), None, NOW, false)
    }

    #[test]
    fn a_signed_list_round_trips() {
        let bytes = good();
        let list = verify(&bytes, &keys(), None, NOW, false).unwrap();
        assert_eq!(list.relays, vec![entry(1), entry(2)]);
        assert_eq!(list.seq, 5);
        assert_eq!(list.issued_at, NOW - 100);
        assert_eq!(list.expires_at, NOW + 86_400);
        assert_eq!(list.signer, key_id(&key().verifying_key()));
        assert_eq!(list.bytes, bytes);
    }

    #[test]
    fn signed_seq_ignores_the_dates() {
        let signer = key_id(&key().verifying_key());
        let old = sign(&key(), 6, 1, 2, &[entry(1)]);
        assert_eq!(check(&old), Err(ListRefusal::Expired));
        assert_eq!(signed_seq(&old, &keys()), Ok((signer, 6)));
        assert_eq!(signed_seq(&old, &[]), Err(ListRefusal::UnknownSigner));
        let mut forged: FileJson = serde_json::from_slice(&old).unwrap();
        let other: FileJson = serde_json::from_slice(&good()).unwrap();
        forged.sig = other.sig;
        let forged = serde_json::to_vec(&forged).unwrap();
        assert_eq!(signed_seq(&forged, &keys()), Err(ListRefusal::BadSignature));
        assert_eq!(signed_seq(b"{}", &keys()), Err(ListRefusal::Malformed));
        assert_eq!(
            signed_seq(&file_with(&payload(2, 6, 1, 2, &[text(1)])), &keys()),
            Err(ListRefusal::Schema)
        );
        assert_eq!(
            signed_seq(&vec![b' '; MAX_LIST_BYTES + 1], &keys()),
            Err(ListRefusal::TooLarge)
        );
    }

    #[test]
    fn signer_keys_are_those_of_the_table() {
        let signer = Signer {
            name: "test",
            key: key().verifying_key().to_bytes(),
            urls: &[],
        };
        assert_eq!(keys_of(&[signer]), keys());
        assert_eq!(signer_keys().len(), SIGNERS.len());
    }

    /// What the table must be: keys that parse and differ, 1 to 3 `https`
    /// URLs per signer, none repeated.
    fn table_problem(table: &[Signer]) -> Option<String> {
        let mut keys = Vec::new();
        let mut urls = Vec::new();
        for s in table {
            if VerifyingKey::from_bytes(&s.key).is_err() {
                return Some(format!("{}: the key is not a valid public key", s.name));
            }
            if keys.contains(&s.key) {
                return Some(format!("{}: the key is already in the table", s.name));
            }
            keys.push(s.key);
            if s.urls.is_empty() || s.urls.len() > 3 {
                return Some(format!("{}: needs 1 to 3 URLs", s.name));
            }
            for url in s.urls {
                let host = url.strip_prefix("https://").unwrap_or_default();
                if host.is_empty()
                    || host.starts_with('/')
                    || url.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    return Some(format!("{}: not an https URL", s.name));
                }
                if urls.contains(url) {
                    return Some(format!("{}: a URL is repeated", s.name));
                }
                urls.push(*url);
            }
        }
        None
    }

    #[test]
    fn the_signer_table_is_sound() {
        assert_eq!(table_problem(SIGNERS), None);
        // The check itself refuses what it must.
        let good = |name, key: [u8; 32], urls| Signer { name, key, urls };
        let k1 = key().verifying_key().to_bytes();
        let k2 = SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes();
        const A: &str = "https://a.example/list.json";
        assert_eq!(table_problem(&[good("a", k1, &[A])]), None);
        assert_eq!(
            table_problem(&[good("a", k1, &[A]), good("b", k2, &["https://b.example/l"])]),
            None
        );
        let bad: Vec<Vec<Signer>> = vec![
            vec![good("no url", k1, &[])],
            vec![good(
                "four",
                k1,
                &[
                    A,
                    "https://b.example/1",
                    "https://b.example/2",
                    "https://b.example/3",
                ],
            )],
            vec![good("http", k1, &["http://a.example/list.json"])],
            vec![good("bare", k1, &["https://"])],
            vec![good("blank", k1, &["https://a.example/ list"])],
            vec![
                good("same key", k1, &[A]),
                good("twice", k1, &["https://b.example/l"]),
            ],
            vec![good("same url", k1, &[A]), good("again", k2, &[A])],
            vec![good("repeat", k1, &[A, A])],
            vec![good("bad key", [2; 32], &[A])],
        ];
        for table in &bad {
            assert!(table_problem(table).is_some(), "{table:?}");
        }
    }

    #[test]
    fn frozen_vector() {
        // The format is a contract with the site and with every relay: a
        // change that moves a byte here breaks lists already signed.
        let bytes = sign(&key(), 7, NOW, NOW + 86_400, &[entry(1), entry(2)]);
        assert_eq!(String::from_utf8(bytes.clone()).unwrap(), FROZEN);
        let list = verify(&bytes, &keys(), None, NOW, false).unwrap();
        assert_eq!(list.relays, vec![entry(1), entry(2)]);
    }

    const FROZEN: &str = r#"{"payload":"eyJzY2hlbWEiOjEsInNlcSI6NywiaXNzdWVkX2F0IjoxNzAwMDAwMDAwLCJleHBpcmVzX2F0IjoxNzAwMDg2NDAwLCJyZWxheXMiOlsiQUVBUUNBSUJBRUFRQ0FJQkFFQVFDQUlCQUVBUUNBSUJBRUFRQ0FJQkFFQVFDQUlCQUVBUUA5My4xODQuMjE2LjE6NDQzMyIsIkFJQkFFQVFDQUlCQUVBUUNBSUJBRUFRQ0FJQkFFQVFDQUlCQUVBUUNBSUJBRUFRQ0FJQkFAOTMuMTg0LjIxNi4yOjQ0MzMiXX0","keyid":"dbc298251c51321b","sig":"hGthJYuph_BxOtkBJlZs7GsnKz2G57ayZXps9L_aPUvhtYpsKeKW_JwWQCeKFmal1fYynU86A6PuX_8NT_mjCw"}"#;

    #[test]
    fn refusals() {
        assert_eq!(
            check(&vec![b'x'; MAX_LIST_BYTES + 1]),
            Err(ListRefusal::TooLarge)
        );
        assert_eq!(check(b"garbage"), Err(ListRefusal::Malformed));

        let relays = [text(1)];
        let p = |schema, seq, issued, expires| payload(schema, seq, issued, expires, &relays);
        assert_eq!(
            check(&file_with(&p(2, 1, NOW - 100, NOW + 100))),
            Err(ListRefusal::Schema)
        );

        let other = SigningKey::from_bytes(&[10; 32]);
        assert_eq!(
            check(&sign(&other, 1, NOW - 100, NOW + 100, &[entry(1)])),
            Err(ListRefusal::UnknownSigner)
        );

        // One changed payload byte: the signature no longer covers it.
        let mut file: FileJson = serde_json::from_slice(&good()).unwrap();
        let mut raw = data_encoding::BASE64URL_NOPAD
            .decode(file.payload.as_bytes())
            .unwrap();
        let at = raw.iter().position(|b| *b == b'5').unwrap();
        raw[at] = b'6';
        file.payload = data_encoding::BASE64URL_NOPAD.encode(&raw);
        assert_eq!(
            check(&serde_json::to_vec(&file).unwrap()),
            Err(ListRefusal::BadSignature)
        );

        assert_eq!(
            check(&file_with(&p(1, 1, NOW + 3601, NOW + 86_400))),
            Err(ListRefusal::FutureDated)
        );
        assert!(check(&file_with(&p(1, 1, NOW + 3600, NOW + 86_400))).is_ok());
        assert_eq!(
            check(&file_with(&p(1, 1, NOW - 100, NOW))),
            Err(ListRefusal::Expired)
        );
        assert_eq!(
            check(&file_with(&p(
                1,
                1,
                NOW - 100,
                NOW - 100 + MAX_VALIDITY_SECS + 1
            ))),
            Err(ListRefusal::Malformed)
        );
        assert!(
            check(&file_with(&p(
                1,
                1,
                NOW - 100,
                NOW - 100 + MAX_VALIDITY_SECS
            )))
            .is_ok()
        );

        let bytes = good();
        assert_eq!(
            verify(&bytes, &keys(), Some(6), NOW, false),
            Err(ListRefusal::Older)
        );
        assert!(verify(&bytes, &keys(), Some(5), NOW, false).is_ok());
    }

    /// Signed by the operator for later versions: an honest relay may serve
    /// it to this one, so it must not read as a lie.
    #[test]
    fn a_later_schema_is_said_as_such_whatever_it_holds() {
        let more = r#"{"schema":2,"seq":8,"issued_at":1,"expires_at":2,"relays":[],"region":"eu"}"#;
        let other = r#"{"schema":2,"seq":8,"relays":{"eu":["a"]}}"#;
        for payload in [more, other] {
            let file = file_with(payload);
            assert_eq!(check(&file), Err(ListRefusal::Schema), "{payload}");
            assert_eq!(signed_seq(&file, &keys()), Err(ListRefusal::Schema));
        }
        // In the schema of today, or without one, nothing unknown passes.
        for payload in [
            more.replace("\"schema\":2", "\"schema\":1"),
            other.replace("\"schema\":2", "\"schema\":1"),
            r#"{"seq":8}"#.to_string(),
            r#"{"schema":"2"}"#.to_string(),
        ] {
            assert_eq!(
                check(&file_with(&payload)),
                Err(ListRefusal::Malformed),
                "{payload}"
            );
        }
        // Not signed by the key it names: a lie, whatever its schema says.
        let mut file: FileJson = serde_json::from_slice(&file_with(more)).unwrap();
        file.sig = serde_json::from_slice::<FileJson>(&good()).unwrap().sig;
        assert_eq!(
            check(&serde_json::to_vec(&file).unwrap()),
            Err(ListRefusal::BadSignature)
        );
    }

    #[test]
    fn bad_entries() {
        let p = |relays: &[String]| file_with(&payload(1, 1, NOW - 100, NOW + 100, relays));
        let id = entry(1).id;

        assert_eq!(check(&p(&[])), Err(ListRefusal::BadEntry));
        let many: Vec<String> = (0..=MAX_ENTRIES as u8).map(text).collect();
        assert_eq!(many.len(), 33);
        assert_eq!(check(&p(&many)), Err(ListRefusal::BadEntry));
        assert!(check(&p(&many[..MAX_ENTRIES])).is_ok());

        let private = format!("{id}@10.0.0.1:4433");
        assert_eq!(
            check(&p(std::slice::from_ref(&private))),
            Err(ListRefusal::BadEntry)
        );
        assert!(verify(&p(std::slice::from_ref(&private)), &keys(), None, NOW, true).is_ok());
        assert_eq!(
            check(&p(&[format!("{id}@93.184.216.1:0")])),
            Err(ListRefusal::BadEntry)
        );
        assert_eq!(
            verify(&p(&[format!("{id}@10.0.0.1:0")]), &keys(), None, NOW, true),
            Err(ListRefusal::BadEntry)
        );
        assert_eq!(
            check(&p(&["not base32!@93.184.216.1:4433".to_string()])),
            Err(ListRefusal::BadEntry)
        );
        assert_eq!(
            check(&p(&[format!("{id}93.184.216.1:4433")])),
            Err(ListRefusal::BadEntry)
        );
        assert_eq!(check(&p(&[text(1), text(1)])), Err(ListRefusal::BadEntry));
        // One bad entry among good ones refuses the whole list.
        assert_eq!(
            check(&p(&[text(1), "x@y".to_string(), text(2)])),
            Err(ListRefusal::BadEntry)
        );
    }

    #[test]
    fn a_bulletin_signature_is_not_a_list_signature() {
        let payload = payload(1, 1, NOW - 100, NOW + 100, &[text(1)]);
        let file = FileJson {
            payload: data_encoding::BASE64URL_NOPAD.encode(payload.as_bytes()),
            keyid: data_encoding::HEXLOWER.encode(&key_id(&key().verifying_key())),
            sig: data_encoding::BASE64URL_NOPAD
                .encode(&bulletin::sign_payload(&key(), payload.as_bytes()).to_bytes()),
        };
        assert_eq!(
            check(&serde_json::to_vec(&file).unwrap()),
            Err(ListRefusal::BadSignature)
        );
    }
}
