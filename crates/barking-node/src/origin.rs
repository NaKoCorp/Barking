//! Automatic origin of the node (`NodeInfoReport::origin`): the autonomous
//! system and country of its own public address, looked up through the Team
//! Cymru IP-to-ASN mapping over DNS (TXT records, `*.asn.cymru.com`). Two
//! queries: `origin(6).asn.cymru.com` for the ASN and country, then
//! `AS<asn>.asn.cymru.com` for the name.
//!
//! The country Cymru gives is the one the block is registered in at its
//! registry, not where the address is: an OVH address in London is in a
//! block of OVH SAS, so Cymru says "FR". Clients and the census check the
//! country against the offline IP base (`barking_proto::geo`), and would
//! flag such a node as a mismatch. So the country declared is the one of
//! that same base, embedded in the binary (`IPDB`, the app's
//! `ipdb.bin`), looked up once at startup (`ipdb_country`); Cymru's country
//! is kept only when the base does not know the address. The ASN and its
//! name still come from Cymru.
//!
//! The address queried is the node's own public address, taken from its own
//! record; a node without one, or whose address is not routable, queries
//! nothing. The query names embed that address, so the resolver (and Team
//! Cymru) see it: `[info] origin_lookup = false` turns the lookup off. The
//! address and the raw answers are never logged.
//!
//! Each query is tried up to `QUERY_TRIES` times, `QUERY_RETRY_DELAY` apart:
//! a resolver whose cache is cold often fails the first query of a name
//! (SERVFAIL or timeout) and answers it a moment later. The resolver keeps
//! no cache of its own, so a retry never gets a failure served again.
//!
//! Refresh: every `REFRESH_PERIOD` (24 h) after a success. After a failed
//! lookup (either query), the next ones come after each delay of
//! `RETRY_BACKOFF` (1, 5, then 15 min), then every `RETRY_PERIOD` (1 h) until
//! one succeeds. A failure keeps the last origin known, if any.

use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use barking_proto::geo::{IpDb, UNKNOWN_COUNTRY};
use barking_proto::{MAX_AS_NAME_LEN, NodeOrigin, routable};
use hickory_resolver::TokioResolver;
use hickory_resolver::proto::rr::{RData, RecordType};
use tokio::sync::watch;

use crate::info::InfoState;

/// The offline IP base the clients check origins against (built by
/// `scripts/build-ipdb.sh`, DB-IP Lite, CC BY 4.0: see `ipdb.LICENSE.txt`
/// next to it).
static IPDB: &[u8] = include_bytes!("../../../apple/Barking/Resources/ipdb.bin");

/// Delay before the next lookup after a success.
pub const REFRESH_PERIOD: Duration = Duration::from_secs(24 * 3600);
/// Delays before the next lookup after the first failures in a row.
pub const RETRY_BACKOFF: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
];
/// Delay before the next lookup once `RETRY_BACKOFF` is used up.
pub const RETRY_PERIOD: Duration = Duration::from_secs(3600);
/// Tries of each query within one lookup.
pub const QUERY_TRIES: usize = 3;
/// Pause between two tries of a query.
pub const QUERY_RETRY_DELAY: Duration = Duration::from_secs(2);
/// Deadline of one pair of queries, tries included.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(60);

/// Delay before the next lookup after `failures` failed lookups in a row
/// (at least 1).
pub fn retry_delay(failures: usize) -> Duration {
    RETRY_BACKOFF
        .get(failures.saturating_sub(1))
        .copied()
        .unwrap_or(RETRY_PERIOD)
}

/// A DNS lookup failed (no answer, timeout, resolver error).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("DNS lookup failed")]
pub struct LookupError;

/// TXT queries, behind a trait so tests never touch the network.
pub trait TxtLookup: Send + Sync + 'static {
    /// The TXT records of `name`, each with its character strings joined.
    fn txt(&self, name: &str) -> impl Future<Output = Result<Vec<String>, LookupError>> + Send;
}

/// System resolver (`/etc/resolv.conf`) through hickory.
pub struct HickoryLookup(TokioResolver);

impl HickoryLookup {
    /// Fails when the system configuration cannot be read. No cache: two
    /// lookups a day gain nothing from one, and a cached failure would
    /// defeat the tries of `txt_retry`.
    pub fn from_system() -> Result<HickoryLookup, LookupError> {
        let mut b = TokioResolver::builder_tokio().map_err(|_| LookupError)?;
        b.options_mut().cache_size = 0;
        Ok(HickoryLookup(b.build().map_err(|_| LookupError)?))
    }
}

impl TxtLookup for HickoryLookup {
    async fn txt(&self, name: &str) -> Result<Vec<String>, LookupError> {
        let l = self
            .0
            .lookup(name, RecordType::TXT)
            .await
            .map_err(|_| LookupError)?;
        Ok(l.answers()
            .iter()
            .filter_map(|r| match &r.data {
                RData::TXT(t) => Some(
                    t.txt_data
                        .iter()
                        .map(|s| String::from_utf8_lossy(s))
                        .collect::<String>(),
                ),
                _ => None,
            })
            .collect())
    }
}

/// Name to query for the ASN and country of `ip`.
pub fn cymru_origin_name(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            format!("{}.{}.{}.{}.origin.asn.cymru.com", o[3], o[2], o[1], o[0])
        }
        IpAddr::V6(v6) => {
            let mut s = String::with_capacity(32 * 2 + 24);
            for b in v6.octets().iter().rev() {
                s.push(char::from_digit(u32::from(b & 0xf), 16).unwrap_or('0'));
                s.push('.');
                s.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
                s.push('.');
            }
            s.push_str("origin6.asn.cymru.com");
            s
        }
    }
}

/// `"16276 | 51.38.0.0/16 | FR | ripencc | 2014-04-03"`: ASN (the first one
/// when several are listed) and country (upper-cased).
pub fn parse_origin(txt: &str) -> Option<(u32, [u8; 2])> {
    let mut f = txt.split('|').map(str::trim);
    let asn = f.next()?.split_whitespace().next()?.parse::<u32>().ok()?;
    let _prefix = f.next()?;
    let cc = f.next()?.as_bytes();
    match cc {
        [a, b] if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() => {
            Some((asn, [a.to_ascii_uppercase(), b.to_ascii_uppercase()]))
        }
        _ => None,
    }
}

/// `"16276 | FR | ripencc | 2004-02-18 | OVH, FR"`: the name (fifth field),
/// reduced to printable ASCII and at most `MAX_AS_NAME_LEN` bytes.
pub fn parse_as_name(txt: &str) -> Option<String> {
    let name = txt.splitn(5, '|').nth(4)?;
    let mut out: String = name
        .chars()
        .filter(|c| (' '..='~').contains(c))
        .collect::<String>()
        .trim()
        .to_string();
    out.truncate(MAX_AS_NAME_LEN);
    let out = out.trim_end().to_string();
    (!out.is_empty()).then_some(out)
}

/// Same routability rule as the records (`barking_proto::routable`).
fn is_public(ip: IpAddr) -> bool {
    routable(&SocketAddr::new(ip, 1))
}

/// `lookup.txt(name)`, tried up to `QUERY_TRIES` times on a failure. An
/// answer, even one that does not parse, is not retried.
async fn txt_retry(lookup: &impl TxtLookup, name: &str) -> Result<Vec<String>, LookupError> {
    let mut tries = 1;
    loop {
        match lookup.txt(name).await {
            Ok(answers) => return Ok(answers),
            Err(e) if tries >= QUERY_TRIES => return Err(e),
            Err(_) => {
                tries += 1;
                tokio::time::sleep(QUERY_RETRY_DELAY).await;
            }
        }
    }
}

/// The country of `ip` in `db`, or `None` when the base does not know it.
pub fn country_in(db: &IpDb, ip: IpAddr) -> Option<[u8; 2]> {
    db.lookup(ip)
        .map(|(_, country)| country)
        .filter(|c| *c != UNKNOWN_COUNTRY)
}

/// The country of `ip` in the embedded base (`IPDB`). The base is read for
/// this one lookup and dropped: the node does not keep it in memory. `None`
/// when the base does not know the address, or is unreadable.
pub fn ipdb_country(ip: IpAddr) -> Option<[u8; 2]> {
    match IpDb::from_bytes(IPDB.to_vec()) {
        Ok(db) => country_in(&db, ip),
        Err(e) => {
            tracing::warn!("origin: embedded IP base unreadable: {e}");
            None
        }
    }
}

/// The origin of `ip`: ASN and name from Cymru, country from `ip_country`
/// (the IP base's answer) when known, else from Cymru.
async fn resolve(
    lookup: &impl TxtLookup,
    ip: IpAddr,
    ip_country: Option<[u8; 2]>,
) -> Option<NodeOrigin> {
    let answers = txt_retry(lookup, &cymru_origin_name(ip)).await.ok()?;
    let (asn, cymru_country) = answers.iter().find_map(|t| parse_origin(t))?;
    let country = ip_country.unwrap_or(cymru_country);
    let answers = txt_retry(lookup, &format!("AS{asn}.asn.cymru.com"))
        .await
        .ok()?;
    let as_name = answers.iter().find_map(|t| parse_as_name(t))?;
    Some(NodeOrigin {
        asn,
        as_name,
        country,
        for_v6: ip.is_ipv6(),
    })
}

/// Looks up the origin of `addr` at startup, then every `REFRESH_PERIOD`
/// (after a failure, `retry_delay`), until `stop`. Without an address,
/// with a non-routable one, or if `enabled` is false: no query, origin
/// `None`. `ip_country` maps the address to its country in the IP base
/// (`ipdb_country` in production), called once.
pub async fn origin_loop(
    lookup: impl TxtLookup,
    addr: Option<IpAddr>,
    enabled: bool,
    ip_country: impl FnOnce(IpAddr) -> Option<[u8; 2]>,
    state: Arc<InfoState>,
    mut stop: watch::Receiver<bool>,
) {
    let Some(ip) = addr.filter(|ip| enabled && is_public(*ip)) else {
        state.set_origin(None);
        return;
    };
    let ip_country = ip_country(ip);
    let mut failures = 0;
    loop {
        let found = tokio::time::timeout(LOOKUP_TIMEOUT, resolve(&lookup, ip, ip_country))
            .await
            .ok()
            .flatten();
        let wait = if let Some(o) = found {
            failures = 0;
            state.set_origin(Some(o));
            REFRESH_PERIOD
        } else {
            failures += 1;
            let wait = retry_delay(failures);
            tracing::warn!(
                "origin: lookup failed, retrying in {} min",
                wait.as_secs() / 60
            );
            wait
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = stop.changed() => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::wake::WakeConfig;

    const ORIGIN: &str = "16276 | 51.38.0.0/16 | FR | ripencc | 2014-04-03";
    const NAME: &str = "16276 | FR | ripencc | 2004-02-18 | OVH, FR";

    #[test]
    fn cymru_names_v4_v6() {
        assert_eq!(
            cymru_origin_name("1.2.3.4".parse().unwrap()),
            "4.3.2.1.origin.asn.cymru.com"
        );
        let n = cymru_origin_name("2001:db8::1".parse().unwrap());
        let nibbles = "1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2";
        assert_eq!(n, format!("{nibbles}.origin6.asn.cymru.com"));
    }

    #[test]
    fn parse_valid_cymru_answers() {
        assert_eq!(parse_origin(ORIGIN), Some((16276, *b"FR")));
        assert_eq!(parse_origin("1 2 | x/8 | US | arin |"), Some((1, *b"US")));
        assert_eq!(parse_as_name(NAME).as_deref(), Some("OVH, FR"));
    }

    #[test]
    fn parse_rejects_malformed_cymru_answers() {
        for bad in [
            "",
            "abc | x",
            "16276 | 51.38.0.0/16 | FRA | ripencc | 2014",
            "99999999999 | 51.38.0.0/16 | FR | ripencc | 2014",
        ] {
            assert_eq!(parse_origin(bad), None, "{bad:?}");
        }
        assert_eq!(parse_origin("1 | x | fr | y"), Some((1, *b"FR")));
        assert_eq!(parse_as_name(""), None);
        assert_eq!(parse_as_name("1 | FR | x | y"), None);
        let long = format!("1 | FR | x | y | {}", "A".repeat(500));
        assert_eq!(parse_as_name(&long).unwrap().len(), MAX_AS_NAME_LEN);
        assert_eq!(
            parse_as_name("1 | FR | x | y | OV\u{7}H").as_deref(),
            Some("OVH")
        );
    }

    #[derive(Default)]
    struct Fake {
        calls: AtomicUsize,
        answers: Mutex<HashMap<String, Vec<String>>>,
        fail: Mutex<bool>,
        /// Queries still to fail before the fake answers again.
        fail_next: AtomicUsize,
    }

    impl TxtLookup for Arc<Fake> {
        async fn txt(&self, name: &str) -> Result<Vec<String>, LookupError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if *self.fail.lock().unwrap() {
                return Err(LookupError);
            }
            if self
                .fail_next
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err(LookupError);
            }
            self.answers
                .lock()
                .unwrap()
                .get(name)
                .cloned()
                .ok_or(LookupError)
        }
    }

    fn fake_ok(ip: &str) -> Arc<Fake> {
        let f = Arc::new(Fake::default());
        let mut a = f.answers.lock().unwrap();
        a.insert(
            cymru_origin_name(ip.parse().unwrap()),
            vec![ORIGIN.to_string()],
        );
        a.insert("AS16276.asn.cymru.com".into(), vec![NAME.to_string()]);
        drop(a);
        f
    }

    fn state() -> Arc<InfoState> {
        Arc::new(InfoState::new(1000, &WakeConfig::default(), 5))
    }

    #[tokio::test]
    async fn private_address_not_looked_up() {
        let f = fake_ok("10.0.0.1");
        for addr in ["10.0.0.1", "127.0.0.1", "fd00::1"] {
            let (_tx, rx) = watch::channel(false);
            let s = state();
            origin_loop(
                f.clone(),
                Some(addr.parse().unwrap()),
                true,
                |_| None,
                s.clone(),
                rx,
            )
            .await;
            assert_eq!(s.snapshot(None).origin, None);
        }
        // Absent address, lookup disabled.
        let (_tx, rx) = watch::channel(false);
        origin_loop(f.clone(), None, true, |_| None, state(), rx.clone()).await;
        origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            false,
            |_| None,
            state(),
            rx,
        )
        .await;
        assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    }

    fn ovh() -> Option<NodeOrigin> {
        Some(NodeOrigin {
            asn: 16276,
            as_name: "OVH, FR".into(),
            country: *b"FR",
            for_v6: false,
        })
    }

    #[test]
    fn retry_delays_back_off_to_the_hour() {
        assert_eq!(retry_delay(1), Duration::from_secs(60));
        assert_eq!(retry_delay(2), Duration::from_secs(5 * 60));
        assert_eq!(retry_delay(3), Duration::from_secs(15 * 60));
        assert_eq!(retry_delay(4), RETRY_PERIOD);
        assert_eq!(retry_delay(100), RETRY_PERIOD);
        assert_eq!(retry_delay(0), RETRY_BACKOFF[0]);
    }

    /// A cold resolver fails the first query of each name, then answers:
    /// the lookup still succeeds at startup, without waiting for a retry.
    #[tokio::test(start_paused = true)]
    async fn failed_queries_are_retried_within_the_lookup() {
        let f = fake_ok("1.2.3.4");
        f.fail_next.store(QUERY_TRIES - 1, Ordering::SeqCst);
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            |_| None,
            s.clone(),
            rx,
        ));
        tokio::time::sleep(QUERY_RETRY_DELAY * QUERY_TRIES as u32 + Duration::from_secs(1)).await;
        assert_eq!(s.snapshot(None).origin, ovh());
        // Two failed tries, then the ASN answer, then the name.
        assert_eq!(f.calls.load(Ordering::SeqCst), QUERY_TRIES + 1);
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn lookup_sets_origin_then_backs_off_after_failures() {
        let f = fake_ok("1.2.3.4");
        *f.fail.lock().unwrap() = true;
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            |_| None,
            s.clone(),
            rx,
        ));
        // One failed lookup: every try of its first query.
        let lookup = QUERY_RETRY_DELAY * (QUERY_TRIES as u32 - 1);
        tokio::time::sleep(lookup + Duration::from_secs(1)).await;
        assert_eq!(s.snapshot(None).origin, None);
        assert_eq!(f.calls.load(Ordering::SeqCst), QUERY_TRIES);
        // The next lookups follow the backoff: 1 min, 5 min, 15 min.
        for (n, delay) in RETRY_BACKOFF.iter().enumerate() {
            tokio::time::sleep(*delay + lookup).await;
            assert_eq!(
                f.calls.load(Ordering::SeqCst),
                QUERY_TRIES * (n + 2),
                "retry {n}"
            );
        }
        // Then hourly: nothing until the hour is up.
        let before = f.calls.load(Ordering::SeqCst);
        tokio::time::sleep(RETRY_PERIOD - Duration::from_secs(60)).await;
        assert_eq!(f.calls.load(Ordering::SeqCst), before);
        // Back up: the hourly retry finds the origin.
        *f.fail.lock().unwrap() = false;
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(s.snapshot(None).origin, ovh());
        // Success: next lookup 24 h later; a failure then keeps the origin.
        *f.fail.lock().unwrap() = true;
        let before = f.calls.load(Ordering::SeqCst);
        tokio::time::sleep(RETRY_PERIOD * 2).await;
        assert_eq!(f.calls.load(Ordering::SeqCst), before);
        tokio::time::sleep(REFRESH_PERIOD).await;
        assert!(f.calls.load(Ordering::SeqCst) > before);
        assert!(s.snapshot(None).origin.is_some());
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    /// The embedded base is a valid one: a bad file would only show as a
    /// warning in production, and every node would fall back to Cymru.
    #[test]
    fn embedded_ipdb_is_readable() {
        let db = IpDb::from_bytes(IPDB.to_vec()).unwrap();
        let (v4, v6) = db.counts();
        assert!(v4 > 0 && v6 > 0);
        // A documentation address is in no range.
        assert_eq!(ipdb_country("192.0.2.1".parse().unwrap()), None);
    }

    #[test]
    fn country_in_skips_unknown_countries() {
        use barking_proto::geo::{Range, encode};
        let v4 = |a: [u8; 4]| u128::from(u32::from_be_bytes(a));
        let ranges = [
            Range {
                start: v4([1, 2, 3, 0]),
                end: v4([1, 2, 3, 255]),
                asn: 16276,
                country: *b"GB",
            },
            Range {
                start: v4([5, 6, 7, 0]),
                end: v4([5, 6, 7, 255]),
                asn: 16276,
                country: UNKNOWN_COUNTRY,
            },
        ];
        let db = IpDb::from_bytes(encode("2026-11", &ranges, &[])).unwrap();
        assert_eq!(country_in(&db, "1.2.3.4".parse().unwrap()), Some(*b"GB"));
        assert_eq!(country_in(&db, "5.6.7.8".parse().unwrap()), None);
        assert_eq!(country_in(&db, "9.9.9.9".parse().unwrap()), None);
    }

    /// Cymru says "FR" for an OVH block (where it is registered); the IP
    /// base says "GB" (where the address is): the node declares "GB", with
    /// Cymru's ASN and name.
    #[tokio::test(start_paused = true)]
    async fn ip_base_country_wins_over_cymru() {
        let f = fake_ok("1.2.3.4");
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            |ip| (ip == "1.2.3.4".parse::<IpAddr>().unwrap()).then_some(*b"GB"),
            s.clone(),
            rx,
        ));
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut want = ovh().unwrap();
        want.country = *b"GB";
        assert_eq!(s.snapshot(None).origin, Some(want));
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    /// An address the base does not know keeps Cymru's country.
    #[tokio::test(start_paused = true)]
    async fn cymru_country_without_ip_base_answer() {
        let f = fake_ok("1.2.3.4");
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            |_| None,
            s.clone(),
            rx,
        ));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(s.snapshot(None).origin, ovh());
        tx.send(true).unwrap();
        task.await.unwrap();
    }
}
