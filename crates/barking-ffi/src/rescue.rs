//! The rescue entry (`barking_net::rescue`), its switch and its counters:
//! what the app does after a sync or a restore that reached no relay. The app
//! in the foreground only, never an extension (CI check in
//! `scripts/check.sh`).

use std::pin::pin;
use std::sync::{Mutex, TryLockError};
use std::task::Poll;
use std::time::Duration;

use barking_core::Core;
use barking_net::list_fetch::{HttpsListTransport, ListTransport, SignerUrls, signer_urls};
use barking_net::relay_lists::ListStore;
use barking_net::rescue::{self, RESCUE_DEADLINE, RescueOutcome};
use barking_net::{Dialer, QuicDialer};
use barking_proto::relay_list::signer_keys;
use ed25519_dalek::VerifyingKey;
use tokio::sync::{Semaphore, watch};

use crate::device::{Device, now};
use crate::net::runtime;
use crate::{BarkingError, guard};

/// What a rescue entry observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RescueResult {
    /// `relays` relays of the signed lists answered: worth one more sync,
    /// unless 0 (the user blocked them meanwhile).
    Reached { relays: u32 },
    /// The site of a list answered, so the internet connection works, but no
    /// relay did.
    RelaysSilent,
    /// No relay and no site answered.
    SiteUnreachable,
    /// The phone has no network at all.
    Offline,
    /// No relay answered and no site was asked (too soon after the last
    /// time, turned off, no signer), another rescue is running, or it was
    /// ended (`stop_rescue`, `cancel_rescue`): says nothing about the connection.
    NotTested,
}

impl From<RescueOutcome> for RescueResult {
    fn from(o: RescueOutcome) -> RescueResult {
        match o {
            RescueOutcome::Reached { relays } => RescueResult::Reached {
                relays: u32::try_from(relays).unwrap_or(u32::MAX),
            },
            RescueOutcome::RelaysSilent => RescueResult::RelaysSilent,
            RescueOutcome::SiteUnreachable => RescueResult::SiteUnreachable,
            RescueOutcome::Offline => RescueResult::Offline,
            RescueOutcome::NotTested => RescueResult::NotTested,
        }
    }
}

/// The rescues of one day that contacted the site of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RelayListUsage {
    /// Days since 1970-01-01, in UTC.
    pub day: u32,
    pub contacts: u32,
}

/// The rescue entry of a device: one at a time, until it is stopped.
pub(crate) struct Rescues {
    /// Held while a rescue runs.
    running: Mutex<()>,
    /// Closed by `stop_rescue`, for good; never given a permit.
    stop: Semaphore,
    /// Changed by `cancel_rescue`: ends the rescues that watch it by then.
    cancel: watch::Sender<()>,
}

impl Default for Rescues {
    fn default() -> Rescues {
        Rescues {
            running: Mutex::default(),
            stop: Semaphore::new(0),
            cancel: watch::Sender::new(()),
        }
    }
}

impl Rescues {
    fn stopped(&self) -> bool {
        self.stop.is_closed()
    }

    /// Runs `f` until its end, or `None` as soon as `stop` is closed. It
    /// waits for nothing `f` left behind: the connections go with the
    /// runtime, and a name being resolved ends on its own thread.
    fn block_on<F: Future>(&self, f: F) -> Result<Option<F::Output>, BarkingError> {
        let rt = runtime()?;
        let out = rt.block_on(async {
            let (mut stop, mut f) = (pin!(self.stop.acquire()), pin!(f));
            std::future::poll_fn(|cx| match stop.as_mut().poll(cx) {
                Poll::Ready(_) => Poll::Ready(None),
                Poll::Pending => f.as_mut().poll(cx).map(Some),
            })
            .await
        });
        rt.shutdown_background();
        Ok(out)
    }
}

fn lists(core: &Core) -> Result<ListStore, BarkingError> {
    ListStore::load(core).map_err(BarkingError::storage)
}

impl Device {
    /// `rescue_entry` through `dialer` and `transport`, with the lists of
    /// `signers` checked against `keys`. Without keys nothing happens and
    /// nothing is written.
    fn rescue_with<D: Dialer, T: ListTransport>(
        &self,
        dialer: &D,
        transport: &T,
        signers: &[SignerUrls],
        keys: &[VerifyingKey],
        manual: bool,
        deadline: Duration,
    ) -> Result<RescueResult, BarkingError> {
        if keys.is_empty() || self.rescue.stopped() {
            return Ok(RescueResult::NotTested);
        }
        let _one = match self.rescue.running.try_lock() {
            Ok(one) => one,
            Err(TryLockError::Poisoned(one)) => one.into_inner(),
            Err(TryLockError::WouldBlock) => return Ok(RescueResult::NotTested),
        };
        // Before the switch is read: a cancel from now on ends this rescue.
        let mut cancel = self.rescue.cancel.subscribe();
        let allow_private = self.allow_private();
        let input = self.with_core(|core| {
            rescue::prepare(core, now(), manual, allow_private).map_err(BarkingError::storage)
        })?;
        let Some(input) = input else {
            return Ok(RescueResult::NotTested);
        };
        let deadline = deadline.min(RESCUE_DEADLINE);
        let cancelled = async move {
            // The sender lives as long as the device.
            let _ = cancel.changed().await;
        };
        let run = rescue::run(input, dialer, transport, signers, keys, deadline, cancelled);
        let Some(out) = self.rescue.block_on(run)? else {
            return Ok(RescueResult::NotTested);
        };
        let proven = out.proven();
        let outcome = self.with_core(|core| {
            let outcome = rescue::apply(core, out, now()).map_err(BarkingError::storage)?;
            if matches!(outcome, RescueOutcome::Reached { relays } if relays > 0) {
                *self.after_silence() = proven.into();
            }
            Ok(outcome)
        })?;
        Ok(outcome.into())
    }
}

#[uniffi::export]
impl Device {
    /// After a sync or a restore that reached no relay: tries the relays of
    /// the signed lists, fetched from their site if need be, for at most
    /// `deadline_ms` (20 s at most in any case). The database is locked only
    /// to read before and to write after, never while the network is used.
    /// `manual`: the user asked for the sync; otherwise a rescue less than 5
    /// minutes after the last one answers `NotTested`. The caller syncs (or
    /// restores) once more after `Reached`.
    pub fn rescue_entry(
        &self,
        manual: bool,
        deadline_ms: u64,
    ) -> Result<RescueResult, BarkingError> {
        guard(|| {
            let signers = signer_urls();
            let urls = signers.iter().flat_map(|s| s.urls.clone()).collect();
            self.rescue_with(
                &QuicDialer,
                &HttpsListTransport::new(urls),
                &signers,
                &signer_keys(),
                manual,
                Duration::from_millis(deadline_ms),
            )
        })
    }

    /// Ends the rescue going, if any, at once, and refuses every later one:
    /// for `close()` before the account is erased. What the rescue learned
    /// is dropped. Memory only, no database lock.
    pub fn stop_rescue(&self) {
        self.rescue.stop.close();
    }

    /// Ends the rescue going, if any, at once, but not the later ones: for
    /// an app that leaves the foreground. What was contacted is recorded.
    /// Memory only, no database lock.
    pub fn cancel_rescue(&self) {
        self.rescue.cancel.send_replace(());
    }

    /// Whether a rescue may fetch the list from its site (on by default).
    /// The relays give it either way.
    pub fn relay_list_web(&self) -> Result<bool, BarkingError> {
        guard(|| self.with_core_read(|core| Ok(lists(core)?.web_enabled())))
    }

    /// Turns the fetch from the site on or off, kept across launches. Off, it
    /// ends the rescue going too: no site is contacted from then on.
    pub fn set_relay_list_web(&self, on: bool) -> Result<(), BarkingError> {
        guard(|| {
            self.with_core(|core| {
                let mut store = lists(core)?;
                store.set_web_enabled(on);
                store.save(core).map_err(BarkingError::storage)
            })?;
            if !on {
                self.cancel_rescue();
            }
            Ok(())
        })
    }

    /// Rescues that contacted a site, by day, newest first, over the last 90
    /// days (this device only).
    pub fn relay_list_usage(&self) -> Result<Vec<RelayListUsage>, BarkingError> {
        guard(|| {
            self.with_core_read(|core| {
                let days = lists(core)?.web_days().to_vec();
                Ok(days
                    .into_iter()
                    .rev()
                    .map(|(day, contacts)| RelayListUsage { day, contacts })
                    .collect())
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use barking_net::DialError;
    use barking_net::list_fetch::ListFetchError;
    use barking_node::testing::{id_of, key};
    use barking_proto::bulletin::key_id;
    use barking_proto::relay_list::{RelayEntry, sign};
    use barking_proto::{NodeId, NodeRecord};
    use ed25519_dalek::SigningKey;
    use tokio::sync::Semaphore;
    use url::Url;

    use super::*;
    use crate::device::DeviceConfig;

    const DEADLINE: Duration = Duration::from_secs(20);

    fn device(dir: &tempfile::TempDir) -> Arc<Device> {
        let config = DeviceConfig {
            db_path: dir.path().join("barking.db").display().to_string(),
            lock_path: dir.path().join("barking.lock").display().to_string(),
            db_key: vec![1; 32],
            lock_timeout_ms: 1_000,
            allow_private: true,
            attachments_dir: String::new(),
        };
        Device::create(config, "phone".into()).unwrap().device
    }

    fn signer() -> SigningKey {
        SigningKey::from_bytes(&[7; 32])
    }

    fn keys() -> [VerifyingKey; 1] {
        [signer().verifying_key()]
    }

    fn signers() -> [SignerUrls; 1] {
        [SignerUrls {
            id: key_id(&keys()[0]),
            urls: vec![Url::parse("https://site.test/list.json").unwrap()],
        }]
    }

    /// A site that answers `reply` once `open` has a permit.
    struct Site {
        reply: Result<Vec<u8>, ListFetchError>,
        open: Semaphore,
        asked: AtomicUsize,
    }

    impl Site {
        /// Gives a list of the node 0 at once.
        fn listing() -> Site {
            Site::listing_at("127.0.0.1:4433".parse().unwrap())
        }

        fn listing_at(addr: SocketAddr) -> Site {
            let relay = RelayEntry {
                id: id_of(&key(0)),
                addr,
            };
            let t = now();
            Site {
                reply: Ok(sign(&signer(), 1, t - 60, t + 86_400, &[relay])),
                open: Semaphore::new(1),
                asked: AtomicUsize::new(0),
            }
        }

        fn closed() -> Site {
            Site {
                reply: Err(ListFetchError::Unreachable),
                open: Semaphore::new(0),
                asked: AtomicUsize::new(0),
            }
        }

        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }

        fn wait_asked(&self) {
            let end = Instant::now() + Duration::from_secs(10);
            while self.asked() == 0 {
                assert!(Instant::now() < end, "the site was never asked");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl ListTransport for Site {
        async fn get(&self, _: &Url) -> Result<Vec<u8>, ListFetchError> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let _open = self.open.acquire().await.unwrap();
            self.reply.clone()
        }
    }

    /// The node 0, alive or not.
    struct Net {
        alive: bool,
    }

    impl Dialer for Net {
        async fn ping(&self, id: NodeId, addrs: &[SocketAddr]) -> Result<NodeRecord, DialError> {
            assert_eq!(id, id_of(&key(0)));
            if !self.alive {
                return Err(DialError::Unreachable);
            }
            let SocketAddr::V4(addr) = addrs[0] else {
                panic!("an IPv4 address was listed");
            };
            Ok(NodeRecord::sign(&key(0), Some(addr), None, now()))
        }

        async fn find_node(
            &self,
            _: NodeId,
            _: &[SocketAddr],
            _: [u8; 32],
        ) -> Result<Vec<NodeRecord>, DialError> {
            Ok(Vec::new())
        }
    }

    fn enter(d: &Device, alive: bool, site: &Site, manual: bool) -> RescueResult {
        let net = Net { alive };
        d.rescue_with(&net, site, &signers(), &keys(), manual, DEADLINE)
            .unwrap()
    }

    /// While the site keeps the rescue waiting, the app writes to the
    /// database, and a second rescue answers at once instead of asking the
    /// site too.
    #[test]
    fn rescue_does_not_hold_the_database_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (d, site) = (device(&dir), Site::closed());
        std::thread::scope(|s| {
            let rescue = s.spawn(|| enter(&d, false, &site, false));
            site.wait_asked();
            // Fails with `Locked` after 1 s if the rescue holds the lock.
            let wrote = d.set_display_name("Alice".into());
            let second = enter(&d, false, &site, true);
            let running = !rescue.is_finished();
            site.open.add_permits(1);
            assert_eq!(rescue.join().unwrap(), RescueResult::SiteUnreachable);
            wrote.unwrap();
            assert_eq!(second, RescueResult::NotTested);
            assert!(running, "the rescue ended before the calls beside it");
        });
        assert_eq!(site.asked(), 1);
        assert_eq!(d.display_name().unwrap(), "Alice");
    }

    /// A site whose name is being resolved: a call of the system on a thread
    /// of its own, that nothing can cut.
    struct Resolving {
        asked: AtomicUsize,
    }

    impl ListTransport for Resolving {
        async fn get(&self, _: &Url) -> Result<Vec<u8>, ListFetchError> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let lookup = tokio::task::spawn_blocking(|| {
                std::thread::sleep(Duration::from_secs(5));
            });
            lookup.await.unwrap();
            Err(ListFetchError::NotConnected)
        }
    }

    /// Runs `rescue`, stops it once `started` returns, and checks that it
    /// ends within a second.
    fn assert_stops(
        d: &Device,
        rescue: impl FnOnce() -> RescueResult + Send,
        started: impl FnOnce(),
    ) {
        std::thread::scope(|s| {
            let rescue = s.spawn(rescue);
            started();
            assert!(!rescue.is_finished(), "nothing left to stop");
            let stop = Instant::now();
            d.stop_rescue();
            assert_eq!(rescue.join().unwrap(), RescueResult::NotTested);
            let took = stop.elapsed();
            assert!(took < Duration::from_secs(1), "took {took:?}");
        });
    }

    #[test]
    fn a_stop_ends_a_rescue_waiting_for_the_site_and_refuses_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir);
        let site = Resolving {
            asked: AtomicUsize::new(0),
        };
        let net = Net { alive: false };
        let rescue = || {
            d.rescue_with(&net, &site, &signers(), &keys(), true, DEADLINE)
                .unwrap()
        };
        assert_stops(&d, rescue, || {
            let end = Instant::now() + Duration::from_secs(10);
            while site.asked.load(Ordering::SeqCst) == 0 {
                assert!(Instant::now() < end, "the site was never asked");
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        // Nothing merged: the account is being erased.
        assert!(d.relay_list_usage().unwrap().is_empty());
        let next = Site::listing();
        assert_eq!(enter(&d, true, &next, true), RescueResult::NotTested);
        assert_eq!(next.asked(), 0);
    }

    /// Runs `cancel` while the site keeps a rescue waiting.
    fn cancel_waiting(d: &Device, cancel: impl FnOnce()) {
        let site = Site::closed();
        std::thread::scope(|s| {
            let rescue = s.spawn(|| enter(d, false, &site, true));
            site.wait_asked();
            let start = Instant::now();
            cancel();
            // `run` cuts it at 13 s otherwise.
            assert_eq!(rescue.join().unwrap(), RescueResult::NotTested);
            let took = start.elapsed();
            assert!(took < Duration::from_secs(1), "took {took:?}");
        });
        // The request may have left the phone.
        assert_eq!(d.relay_list_usage().unwrap()[0].contacts, 1);
    }

    #[test]
    fn a_cancel_ends_the_rescue_going_and_not_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir);
        // Nothing to cancel: no effect on what follows either.
        d.cancel_rescue();
        cancel_waiting(&d, || d.cancel_rescue());
        d.with_core(|core| {
            let mut store = ListStore::load(core).unwrap();
            let keys = keys();
            let site = Site::listing();
            let list = site.reply.unwrap();
            store.accept(&list, &keys, now(), true).unwrap();
            store.save(core).unwrap();
            Ok(())
        })
        .unwrap();
        let next = enter(&d, true, &Site::closed(), true);
        assert_eq!(next, RescueResult::Reached { relays: 1 });
    }

    #[test]
    fn turning_the_switch_off_ends_the_rescue_going() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir);
        cancel_waiting(&d, || d.set_relay_list_web(false).unwrap());
        assert!(!d.relay_list_web().unwrap());
    }

    /// With the real dialer: its endpoint and its connection do not hold
    /// the stop back.
    #[test]
    fn a_stop_ends_a_rescue_dialling_a_silent_relay() {
        let dir = tempfile::tempdir().unwrap();
        let d = device(&dir);
        let relay = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        relay
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let site = Site::listing_at(relay.local_addr().unwrap());
        let rescue = || {
            d.rescue_with(&QuicDialer, &site, &signers(), &keys(), true, DEADLINE)
                .unwrap()
        };
        assert_stops(&d, rescue, || {
            let dialled = relay.recv_from(&mut [0; 2048]);
            dialled.expect("the relay was never dialled");
        });
    }

    #[test]
    fn a_rescue_says_what_it_reached_and_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let (d, site) = (device(&dir), Site::listing());
        assert_eq!(enter(&d, false, &site, false), RescueResult::RelaysSilent);
        let today = u32::try_from(now() / 86_400).unwrap();
        let one = RelayListUsage {
            day: today,
            contacts: 1,
        };
        assert_eq!(d.relay_list_usage().unwrap(), [one]);
        // Too soon, unless the user asks: then the list held is enough.
        assert_eq!(enter(&d, true, &site, false), RescueResult::NotTested);
        assert_eq!(
            enter(&d, true, &site, true),
            RescueResult::Reached { relays: 1 }
        );
        assert_eq!(site.asked(), 1);
        assert_eq!(d.nodes().unwrap().len(), 1);
        // The next sync starts with it.
        assert_eq!(*d.after_silence().proven(), [id_of(&key(0))].into());
    }

    #[test]
    fn with_the_switch_off_no_site_is_asked() {
        let dir = tempfile::tempdir().unwrap();
        let (d, site) = (device(&dir), Site::listing());
        d.set_relay_list_web(false).unwrap();
        assert_eq!(enter(&d, true, &site, true), RescueResult::NotTested);
        assert_eq!(site.asked(), 0);
        assert!(d.relay_list_usage().unwrap().is_empty());
    }

    #[test]
    fn without_signers_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let (d, site) = (device(&dir), Site::listing());
        let r = d.rescue_with(&Net { alive: true }, &site, &[], &[], true, DEADLINE);
        assert_eq!(r.unwrap(), RescueResult::NotTested);
        assert_eq!(site.asked(), 0);
        let store = d.with_core(|core| Ok(ListStore::load(core).unwrap()));
        assert_eq!(store.unwrap().last_rescue_at(), None);
    }
}
