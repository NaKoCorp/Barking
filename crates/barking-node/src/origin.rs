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
//! `ipdb.bin`), looked up once at startup (`ipdb_answer`); Cymru's country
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
//! Fallback: when Cymru does not answer the first query (its servers were
//! seen down for hours), the ASN and country come from that same IP base,
//! which holds the ASN of each range too, and the name stays empty (the app
//! then shows none). Nothing leaves the server for it. A base that has no
//! ASN for the address gives no origin.
//!
//! Each query has its own deadline (`QUERY_TIMEOUT`, tries included), so a
//! resolver that hangs on the first one still leaves time for the rest.
//!
//! Refresh: every `REFRESH_PERIOD` (24 h) after a complete lookup (Cymru's
//! ASN and name). After a failed or partial one (the fallback, or no name),
//! the next ones come after each delay of `RETRY_BACKOFF` (1, 5, then
//! 15 min), then every `RETRY_PERIOD` (1 h) until one is complete. A partial
//! origin replaces none or another partial one; it never replaces a
//! complete one. A failure keeps the last origin known, if any.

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
/// Deadline of one query, its tries included.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(30);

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

/// `lookup.txt(name)`, tried up to `QUERY_TRIES` times on a failure, all
/// within `QUERY_TIMEOUT`. An answer, even one that does not parse, is not
/// retried.
async fn txt_retry(lookup: &impl TxtLookup, name: &str) -> Result<Vec<String>, LookupError> {
    tokio::time::timeout(QUERY_TIMEOUT, txt_tries(lookup, name))
        .await
        .unwrap_or(Err(LookupError))
}

async fn txt_tries(lookup: &impl TxtLookup, name: &str) -> Result<Vec<String>, LookupError> {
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

/// What the IP base says of an address: its ASN and its country, each
/// `None` when the base does not know it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BaseAnswer {
    /// ASN of the range (the base writes 0 for an unknown one).
    pub asn: Option<u32>,
    /// Country of the range.
    pub country: Option<[u8; 2]>,
}

/// The ASN and country of `ip` in `db`.
pub fn base_answer_in(db: &IpDb, ip: IpAddr) -> BaseAnswer {
    match db.lookup(ip) {
        Some((asn, country)) => BaseAnswer {
            asn: (asn != 0).then_some(asn),
            country: (country != UNKNOWN_COUNTRY).then_some(country),
        },
        None => BaseAnswer::default(),
    }
}

/// The ASN and country of `ip` in the embedded base (`IPDB`). The base is
/// read for this one lookup and dropped: the node does not keep it in
/// memory. Nothing known when the base is unreadable.
pub fn ipdb_answer(ip: IpAddr) -> BaseAnswer {
    match IpDb::from_bytes(IPDB.to_vec()) {
        Ok(db) => base_answer_in(&db, ip),
        Err(e) => {
            tracing::warn!("origin: embedded IP base unreadable: {e}");
            BaseAnswer::default()
        }
    }
}

/// The origin of `ip`, and whether it is complete. ASN and name from
/// Cymru; country from the IP base when it knows the address, else from
/// Cymru. Without Cymru's first answer, ASN and country from the base,
/// partial. Without the name, an empty one, partial. `None` when neither
/// Cymru nor the base gives an ASN.
async fn resolve(
    lookup: &impl TxtLookup,
    ip: IpAddr,
    base: BaseAnswer,
) -> Option<(NodeOrigin, bool)> {
    let cymru = txt_retry(lookup, &cymru_origin_name(ip))
        .await
        .ok()
        .and_then(|answers| answers.iter().find_map(|t| parse_origin(t)));
    let (asn, country) = match cymru {
        Some((asn, cymru_country)) => (asn, base.country.unwrap_or(cymru_country)),
        None => (base.asn?, base.country?),
    };
    let as_name = txt_retry(lookup, &format!("AS{asn}.asn.cymru.com"))
        .await
        .ok()
        .and_then(|answers| answers.iter().find_map(|t| parse_as_name(t)));
    let complete = cymru.is_some() && as_name.is_some();
    let origin = NodeOrigin {
        asn,
        as_name: as_name.unwrap_or_default(),
        country,
        for_v6: ip.is_ipv6(),
    };
    Some((origin, complete))
}

/// Looks up the origin of `addr` at startup, then every `REFRESH_PERIOD`
/// (after a failure, `retry_delay`), until `stop`. Without an address,
/// with a non-routable one, or if `enabled` is false: no query, origin
/// `None`. `ip_base` gives the IP base's answer for the address
/// (`ipdb_answer` in production), called once.
pub async fn origin_loop(
    lookup: impl TxtLookup,
    addr: Option<IpAddr>,
    enabled: bool,
    ip_base: impl FnOnce(IpAddr) -> BaseAnswer,
    state: Arc<InfoState>,
    mut stop: watch::Receiver<bool>,
) {
    let Some(ip) = addr.filter(|ip| enabled && is_public(*ip)) else {
        state.set_origin(None);
        return;
    };
    let base = ip_base(ip);
    let mut failures = 0;
    let mut have_complete = false;
    loop {
        let wait = match resolve(&lookup, ip, base).await {
            Some((o, true)) => {
                failures = 0;
                have_complete = true;
                state.set_origin(Some(o));
                REFRESH_PERIOD
            }
            found => {
                failures += 1;
                let wait = retry_delay(failures);
                let min = wait.as_secs() / 60;
                match found {
                    Some((o, _)) => {
                        if !have_complete {
                            state.set_origin(Some(o));
                        }
                        tracing::warn!(
                            "origin: Team Cymru did not answer in full, origin from the IP base or without a name, retrying in {min} min"
                        );
                    }
                    None => tracing::warn!("origin: lookup failed, retrying in {min} min"),
                }
                wait
            }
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
        /// Never answers (a resolver that hangs).
        hang: Mutex<bool>,
    }

    impl TxtLookup for Arc<Fake> {
        async fn txt(&self, name: &str) -> Result<Vec<String>, LookupError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let hang = *self.hang.lock().unwrap();
            if hang {
                std::future::pending::<()>().await;
            }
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
                |_| BaseAnswer::default(),
                s.clone(),
                rx,
            )
            .await;
            assert_eq!(s.snapshot(None).origin, None);
        }
        // Absent address, lookup disabled.
        let (_tx, rx) = watch::channel(false);
        origin_loop(
            f.clone(),
            None,
            true,
            |_| BaseAnswer::default(),
            state(),
            rx.clone(),
        )
        .await;
        origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            false,
            |_| BaseAnswer::default(),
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
            |_| BaseAnswer::default(),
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
            |_| BaseAnswer::default(),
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
        assert_eq!(s.snapshot(None).origin, ovh());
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
        assert_eq!(
            ipdb_answer("192.0.2.1".parse().unwrap()),
            BaseAnswer::default()
        );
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
            |ip| BaseAnswer {
                asn: None,
                country: (ip == "1.2.3.4".parse::<IpAddr>().unwrap()).then_some(*b"GB"),
            },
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
            |_| BaseAnswer::default(),
            s.clone(),
            rx,
        ));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(s.snapshot(None).origin, ovh());
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    /// The IP base's answer for 1.2.3.4 in the fallback tests: OVH's ASN,
    /// located in GB.
    fn base_gb(_: IpAddr) -> BaseAnswer {
        BaseAnswer {
            asn: Some(16276),
            country: Some(*b"GB"),
        }
    }

    fn from_base() -> Option<NodeOrigin> {
        Some(NodeOrigin {
            asn: 16276,
            as_name: String::new(),
            country: *b"GB",
            for_v6: false,
        })
    }

    /// Cymru down: the node declares the ASN and country of the IP base,
    /// without a name, and keeps retrying on the failure backoff; once
    /// Cymru answers again, the name comes back.
    #[tokio::test(start_paused = true)]
    async fn cymru_down_falls_back_to_the_ip_base() {
        let f = fake_ok("1.2.3.4");
        *f.fail.lock().unwrap() = true;
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            base_gb,
            s.clone(),
            rx,
        ));
        // Both queries, every try.
        let lookup = QUERY_RETRY_DELAY * (QUERY_TRIES as u32 - 1) * 2;
        tokio::time::sleep(lookup + Duration::from_secs(1)).await;
        assert_eq!(s.snapshot(None).origin, from_base());
        assert_eq!(f.calls.load(Ordering::SeqCst), QUERY_TRIES * 2);
        // Retried after 1 min, as after a failure.
        *f.fail.lock().unwrap() = false;
        tokio::time::sleep(RETRY_BACKOFF[0] + Duration::from_secs(1)).await;
        let mut want = ovh().unwrap();
        want.country = *b"GB";
        assert_eq!(s.snapshot(None).origin, Some(want));
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    /// Without an ASN in the base, there is nothing to fall back on.
    #[tokio::test(start_paused = true)]
    async fn no_fallback_without_an_asn_in_the_ip_base() {
        let f = fake_ok("1.2.3.4");
        *f.fail.lock().unwrap() = true;
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            |_| BaseAnswer {
                asn: None,
                country: Some(*b"GB"),
            },
            s.clone(),
            rx,
        ));
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(s.snapshot(None).origin, None);
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    /// The name query alone fails: Cymru's ASN, an empty name, and a retry
    /// on the failure backoff that fills the name in.
    #[tokio::test(start_paused = true)]
    async fn missing_name_is_retried() {
        let f = fake_ok("1.2.3.4");
        f.answers.lock().unwrap().remove("AS16276.asn.cymru.com");
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            |_| BaseAnswer::default(),
            s.clone(),
            rx,
        ));
        tokio::time::sleep(Duration::from_secs(30)).await;
        let mut nameless = ovh().unwrap();
        nameless.as_name = String::new();
        assert_eq!(s.snapshot(None).origin, Some(nameless));
        f.answers
            .lock()
            .unwrap()
            .insert("AS16276.asn.cymru.com".into(), vec![NAME.to_string()]);
        tokio::time::sleep(RETRY_BACKOFF[0]).await;
        assert_eq!(s.snapshot(None).origin, ovh());
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    /// A complete origin is not replaced by the IP base's nameless one when
    /// Cymru fails at a refresh.
    #[tokio::test(start_paused = true)]
    async fn complete_origin_kept_when_cymru_fails_later() {
        let f = fake_ok("1.2.3.4");
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            base_gb,
            s.clone(),
            rx,
        ));
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut want = ovh().unwrap();
        want.country = *b"GB";
        assert_eq!(s.snapshot(None).origin, Some(want.clone()));
        *f.fail.lock().unwrap() = true;
        tokio::time::sleep(REFRESH_PERIOD + Duration::from_secs(60)).await;
        assert_eq!(s.snapshot(None).origin, Some(want));
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    /// A resolver that never answers does not hold the fallback back: each
    /// query has its own deadline.
    #[tokio::test(start_paused = true)]
    async fn hanging_resolver_still_falls_back() {
        let f = fake_ok("1.2.3.4");
        *f.hang.lock().unwrap() = true;
        let s = state();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(origin_loop(
            f.clone(),
            Some("1.2.3.4".parse().unwrap()),
            true,
            base_gb,
            s.clone(),
            rx,
        ));
        tokio::time::sleep(QUERY_TIMEOUT * 2 + Duration::from_secs(1)).await;
        assert_eq!(s.snapshot(None).origin, from_base());
        tx.send(true).unwrap();
        task.await.unwrap();
    }

    #[test]
    fn base_answer_skips_unknown_asn_and_country() {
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
                asn: 0,
                country: *b"FR",
            },
            Range {
                start: v4([8, 8, 8, 0]),
                end: v4([8, 8, 8, 255]),
                asn: 15169,
                country: UNKNOWN_COUNTRY,
            },
        ];
        let db = IpDb::from_bytes(encode("2026-11", &ranges, &[])).unwrap();
        let at = |ip: &str| base_answer_in(&db, ip.parse().unwrap());
        assert_eq!(
            at("1.2.3.4"),
            BaseAnswer {
                asn: Some(16276),
                country: Some(*b"GB")
            }
        );
        assert_eq!(
            at("5.6.7.8"),
            BaseAnswer {
                asn: None,
                country: Some(*b"FR")
            }
        );
        assert_eq!(
            at("8.8.8.8"),
            BaseAnswer {
                asn: Some(15169),
                country: None
            }
        );
        assert_eq!(at("9.9.9.9"), BaseAnswer::default());
    }
}
