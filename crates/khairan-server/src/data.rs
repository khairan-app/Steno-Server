//! The one way the service reaches what it keeps. A call to the store takes a lock and waits for
//! the disk, so it never runs on a thread that serves requests: handlers are given [`Data`], never
//! the store, and cannot forget.

use std::sync::Arc;

use khairan_server_store::{Error, Store};
use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;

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
