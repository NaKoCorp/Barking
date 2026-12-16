//! `barking-gate`: the admission gate (spec §8). It issues blind-signed
//! admission tokens to identities that are not excluded, within a daily
//! quota per root identity, through the nodes that relay sealed requests,
//! and serves its public day keys to the site's build. On disk it keeps its
//! keys and seeds only (the day keys are derived from the seeds and held in
//! memory); it logs totals only, never an identity, a device or an address.

pub mod issue;
pub mod keys;
pub mod seeds;
pub mod server;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use barking_proto::bulletin::{self, Trust};
use ed25519_dalek::VerifyingKey;
use tokio::sync::watch;
use tracing::level_filters::LevelFilter;

pub use issue::Issuer;

/// Period of the bulletin fetch and of the day-key slide.
pub const REFRESH: Duration = Duration::from_secs(15 * 60);

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Fetches the bulletin from `url` now and every `REFRESH`, keeps its
/// exclusions, and slides the day keys, until `stop`. A bad fetch keeps the
/// previous exclusions and is tried again sooner
/// (`bulletin_fetch::next_wait`): the day keys slide on that rhythm too.
pub async fn refresh_loop(
    issuer: Arc<Issuer>,
    url: Option<String>,
    keys: Vec<VerifyingKey>,
    mut stop: watch::Receiver<bool>,
) {
    let mut last: Option<u64> = None;
    let mut retired: Vec<[u8; 8]> = Vec::new();
    let mut failures = 0u32;
    loop {
        if let Some(url) = &url {
            failures = failures.saturating_add(1);
            match barking_proto::bulletin_fetch::fetch(url).await {
                Ok(bytes) => {
                    let trust = Trust {
                        keys: &keys,
                        retired: &retired,
                        last_issued_at: last,
                    };
                    match bulletin::verify(&bytes, trust, unix_now()) {
                        Ok(b) => {
                            failures = 0;
                            last = Some(b.issued_at);
                            retired.extend(b.retired_keys.iter().copied());
                            issuer.set_exclusions(b.exclusions.iter().map(|e| e.entry));
                        }
                        Err(bulletin::Refusal::Older) => failures = 0,
                        Err(e) => tracing::warn!("bulletin refused ({e}), previous one kept"),
                    }
                }
                Err(e) => tracing::warn!("bulletin not fetched ({e}), previous one kept"),
            }
        }
        let issuer2 = issuer.clone();
        match tokio::task::spawn_blocking(move || issuer2.slide(unix_now())).await {
            Ok(Ok(n)) if n > 0 => tracing::info!("day keys: {n} derived"),
            Ok(Err(e)) => tracing::error!("day keys not derived: {e}"),
            _ => {}
        }
        let wait = barking_proto::bulletin_fetch::next_wait(failures, REFRESH);
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = stop.changed() => return,
        }
    }
}

/// Logs the totals every hour, until `stop`.
pub async fn report_loop(issuer: Arc<Issuer>, mut stop: watch::Receiver<bool>) {
    use std::sync::atomic::Ordering::Relaxed;
    loop {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(3600)) => {}
            _ = stop.changed() => return,
        }
        let s = &issuer.stats;
        tracing::info!(
            "batches issued: {}, refused: {}, unreadable: {}",
            s.issued.load(Relaxed),
            s.refused.load(Relaxed),
            s.unreadable.load(Relaxed)
        );
    }
}

/// The log filter: this crate at `INFO`, the transport as for the node.
pub fn log_filter() -> tracing_subscriber::filter::Targets {
    barking_proto::logging::transport_log_filter().with_target("barking_gate", LevelFilter::INFO)
}

#[cfg(test)]
mod silence {
    use super::*;
    use crate::issue::tests::{NOW, issuer, request, who};
    use std::sync::Mutex;
    use tracing_subscriber::layer::SubscriberExt;

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// An issuance writes nothing that names the identity, the device or an
    /// address, at any level, from any target.
    #[test]
    fn an_issuance_logs_no_identity_device_or_address() {
        let buf = Buf::default();
        let w2 = buf.clone();
        let sub = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .with_writer(move || w2.clone())
                .with_ansi(false)
                .with_filter(LevelFilter::TRACE),
        );
        let dir = tempfile::tempdir().unwrap();
        let w = who(11);
        tracing::subscriber::with_default(sub, || {
            let g = issuer(dir.path());
            let (s, _r) = request(&g, &w, barking_proto::admission::day_of(NOW), 2, w.stamp);
            assert!(g.answer(&s, NOW).is_some());
            tracing::info!("marker");
        });
        let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(out.contains("marker"), "the capture works");
        let fp = w.root.public().fingerprint().to_string();
        let hex = |b: &[u8]| data_encoding::HEXLOWER.encode(b);
        for needle in [
            fp.clone(),
            fp.replace('-', ""),
            hex(&w.root.public().0),
            hex(&w.device.public().sig),
            "127.0.0.1".to_owned(),
        ] {
            assert!(!out.contains(&needle), "log holds {needle}");
        }
    }

    use tracing_subscriber::Layer;
}
