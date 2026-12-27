//! The one way the service reaches what it keeps. A call to the store takes a lock and waits for
//! the disk, so it never runs on a thread that serves requests: handlers are given [`Data`], never
//! the store, and cannot forget.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use khairan_server_store::{Error, Store, Time, Verification};
use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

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
}

impl Data {
    pub fn new(store: Store) -> Self {
        Self { store: Arc::new(store), places: Arc::new(Semaphore::new(WAITING)) }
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
    let checked = data
        .run(move |store| {
            let checked = store.verify_audit()?;
            let pruned = store.prune_audit(Time::now(), keep);
            // Retention leaves a damaged part whole: then the damage is what there is to say.
            if matches!(checked, Verification::Intact { .. }) {
                pruned?;
            }
            Ok(checked)
        })
        .await;
    match checked {
        Ok(Verification::Intact { .. }) => metrics.audit_checked(true),
        Ok(Verification::Broken { at }) => {
            metrics.audit_checked(false);
            log(Line::error("audit_log_broken").number("seq", u64::try_from(at).unwrap_or_default()));
        }
        Err(e) => log(Line::error("audit_log_not_looked_after").said("fault", &kind_of(&e).0)),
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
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
}
