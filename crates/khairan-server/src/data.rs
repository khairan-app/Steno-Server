//! The one way the service reaches what it keeps. A call to the store takes a lock and waits for
//! the disk, so it never runs on a thread that serves requests: handlers are given [`Data`], never
//! the store, and cannot forget.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use khairan_server_store::{Error, Store, Time, Verification};
use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use crate::api::kind_of;
use crate::http::{Line, Log};
use crate::metrics::Metrics;

/// The most calls waiting for the store at once. Past it, a request waits before anything is queued
/// for it, so that clients that send and leave cannot pile up work.
const WAITING: usize = 64;

#[derive(Debug, Clone)]
pub struct Data {
    store: Arc<Store>,
    places: Arc<Semaphore>,
    /// Held by the verification that runs, so that there is one at a time whoever asks.
    verifying: Arc<tokio::sync::Mutex<()>>,
    verified: Arc<Mutex<Option<(Instant, Checked)>>>,
}

/// What a verification of the audit log found, and when.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Checked {
    pub(crate) at: Time,
    pub(crate) found: Verification,
}

impl Checked {
    /// Tells the metrics, and the log when the chain does not hold.
    pub(crate) fn said(&self, log: &Log, metrics: &Metrics) {
        match self.found {
            Verification::Intact { .. } => metrics.audit_checked(true),
            Verification::Broken { at } => {
                metrics.audit_checked(false);
                log(Line::error("audit_log_broken").number("seq", u64::try_from(at).unwrap_or_default()));
            }
        }
    }
}

impl Data {
    pub fn new(store: Store) -> Self {
        Self { store: Arc::new(store), places: Arc::new(Semaphore::new(WAITING)), verifying: Arc::default(), verified: Arc::default() }
    }

    /// Runs `work` off the async threads. Once started it runs to its end, whether or not anyone
    /// still waits for the answer: a client that goes away changes nothing to what is written.
    pub async fn run<T: Send + 'static>(&self, work: impl FnOnce(&Store) -> Result<T, Error> + Send + 'static) -> Result<T, Error> {
        let failed = Error::Corrupt("a call to the store did not end");
        let Ok(place) = self.places.clone().acquire_owned().await else { return Err(failed) };
        let store = self.store.clone();
        let done = spawn_blocking(move || {
            let answer = work(&store);
            drop(place);
            answer
        });
        // A panic was already reported by its place, by the panic hook.
        done.await.unwrap_or(Err(failed))
    }

    pub(crate) fn last_verification(&self) -> Option<Checked> {
        self.verified.lock().unwrap_or_else(PoisonError::into_inner).map(|(_, checked)| checked)
    }

    /// Walks the whole log. One at a time: who asks while one runs gets what that one finds.
    pub(crate) async fn verify_audit(&self) -> Result<Checked, Error> {
        let asked = Instant::now();
        let turn = self.verifying.clone().lock_owned().await;
        let last = *self.verified.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, checked)) = last.filter(|(ended, _)| *ended >= asked) {
            return Ok(checked);
        }
        let verified = self.verified.clone();
        // The turn goes with the work: a caller that leaves does not let a second one start.
        self.run(move |store| {
            let checked = Checked { found: store.verify_audit()?, at: Time::now() };
            *verified.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), checked));
            drop(turn);
            Ok(checked)
        })
        .await
    }
}

/// Removes the copy made before an update once it is old, checks the audit log, and deletes what is
/// older than the retention. A chain that does not verify is said, by the number of the first event
/// that does not fit, and stops nothing.
pub async fn maintain(data: &Data, retention_days: u32, log: &Log, metrics: &Metrics) {
    let keep = Duration::from_secs(u64::from(retention_days) * 24 * 3600);
    match data.run(|store| store.drop_old_update_copy(SystemTime::now())).await {
        Ok(true) => log(Line::info("update_copy_removed")),
        Ok(false) => {}
        Err(e) => log(Line::error("update_copy_not_removed").said("fault", &kind_of(&e).0)),
    }
    // What an erasure could not take out of the log beside the database, a reader being on it.
    if let Err(e) = data.run(Store::truncate_log).await {
        log(Line::error("database_log_not_emptied").said("fault", &kind_of(&e).0));
    }
    let checked = data.verify_audit().await;
    let pruned = data.run(move |store| store.prune_audit(Time::now(), keep)).await;
    let fault = match checked {
        Ok(checked) => {
            checked.said(log, metrics);
            // Retention leaves a damaged part whole: then the damage is what there is to say.
            pruned.err().filter(|_| matches!(checked.found, Verification::Intact { .. }))
        }
        Err(e) => Some(e),
    };
    if let Some(e) = fault {
        log(Line::error("audit_log_not_looked_after").said("fault", &kind_of(&e).0));
    }
}

/// [`maintain`], now and then once a day, for as long as the server runs.
pub async fn maintain_daily(data: Data, retention_days: u32, log: Log, metrics: Arc<Metrics>) {
    loop {
        maintain(&data, retention_days, &log, &metrics).await;
        sleep(Duration::from_secs(24 * 3600)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, mpsc};
    use std::time::Duration;

    use khairan_server_store::Id;
    use tokio::time::{sleep, timeout};

    use super::*;

    fn data() -> (Data, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("khairan-data-test-{}", Id::random().unwrap()));
        (Data::new(Store::open(&dir).unwrap()), dir)
    }

    /// The test runtime has one thread: work done on it would wait here for ever.
    #[tokio::test]
    async fn the_store_is_called_off_the_async_thread() {
        let (data, dir) = data();
        let (send, receive) = mpsc::channel();
        let call = data.run(move |_| Ok(receive.recv_timeout(Duration::from_secs(5)).is_ok()));
        let (answered, ()) = tokio::join!(call, async { send.send(()).unwrap() });
        assert!(answered.unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_verification_waits_for_no_write() {
        let (data, dir) = data();
        let (held, holding) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let write = data.run(move |store| {
            store.transaction(Time::now(), |_| {
                held.send(()).unwrap();
                Ok(released.recv_timeout(Duration::from_secs(5)).is_ok())
            })
        });
        let (written, ()) = tokio::join!(write, async {
            while holding.try_recv().is_err() {
                sleep(Duration::from_millis(1)).await;
            }
            assert!(matches!(data.verify_audit().await.unwrap().found, Verification::Intact { .. }));
            release.send(()).unwrap();
        });
        assert!(written.unwrap(), "the write ended before the verification");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn who_asks_while_one_verifies_gets_what_that_one_finds() {
        let (data, dir) = data();
        // As a verification that runs: it holds the turn, and then says what it found.
        let turn = data.verifying.clone().lock_owned().await;
        let found = Checked { at: Time::from_millis(7), found: Verification::Broken { at: 3 } };
        let (waited, ()) = tokio::join!(data.verify_audit(), async {
            *data.verified.lock().unwrap() = Some((Instant::now(), found));
            drop(turn);
        });
        assert_eq!(waited.unwrap().at, found.at);
        // Asked afterwards, it is done again.
        assert!(matches!(data.verify_audit().await.unwrap().found, Verification::Intact { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_caller_that_goes_away_does_not_stop_the_work() {
        let (data, dir) = data();
        let done = Arc::new(AtomicBool::new(false));
        let mark = done.clone();
        let call = data.run(move |_| {
            std::thread::sleep(Duration::from_millis(100));
            mark.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert!(timeout(Duration::from_millis(20), call).await.is_err());
        sleep(Duration::from_millis(300)).await;
        assert!(done.load(Ordering::SeqCst));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn past_the_bound_nothing_more_is_queued_for_the_store() {
        let (data, dir) = data();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let ran = Arc::new(AtomicUsize::new(0));
        let calls: Vec<_> = (0..=WAITING)
            .map(|_| {
                let (data, gate, ran) = (data.clone(), gate.clone(), ran.clone());
                tokio::spawn(async move {
                    data.run(move |_| {
                        ran.fetch_add(1, Ordering::SeqCst);
                        let (open, opened) = &*gate;
                        drop(opened.wait_while(open.lock().unwrap(), |open| !*open).unwrap());
                        Ok(())
                    })
                    .await
                })
            })
            .collect();
        let taken = async {
            while ran.load(Ordering::SeqCst) < WAITING {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(20), taken).await.unwrap();
        // Long enough for the one that waits to run, were it let through.
        sleep(Duration::from_millis(200)).await;
        assert_eq!(ran.load(Ordering::SeqCst), WAITING, "one call too many was taken");
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        for call in calls {
            timeout(Duration::from_secs(20), call).await.unwrap().unwrap().unwrap();
        }
        assert_eq!(ran.load(Ordering::SeqCst), WAITING + 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
