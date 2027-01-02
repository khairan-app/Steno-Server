//! What one person or one device may ask in a window of time, in memory only. What is past it is
//! answered `429` with `Retry-After`, and the log says so once for a window, whatever follows.
//!
//! None of these counts a client address: behind a gateway a whole company has one.

use std::hash::Hash;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use khairan_server_store::Id;

use crate::http;
use crate::oauth::waiting::Rate;

/// Set on an answer that a limit refused, for the log and the metrics.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reached {
    pub(crate) limit: &'static str,
    /// The first refusal of a window: the one the log is told of.
    pub(crate) first: bool,
    /// Who was refused, `person` or `device` and which. Never an address.
    pub(crate) by: Option<(&'static str, Id)>,
}

impl Reached {
    pub(crate) fn new(limit: &'static str) -> Self {
        Self { limit, first: false, by: None }
    }
}

/// Why something is refused for now, and for how many seconds.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Over {
    pub(crate) reached: Reached,
    pub(crate) wait: u64,
}

impl Over {
    /// The contract's `429`.
    pub(crate) fn answer(self) -> Response {
        self.on(http::error(StatusCode::TOO_MANY_REQUESTS))
    }

    /// `response`, which says in its own shape that this is too many, with when to come back.
    pub(crate) fn on(self, mut response: Response) -> Response {
        response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(self.wait));
        response.extensions_mut().insert(self.reached);
        response
    }
}

/// So many of one thing in a window, for each person or device.
pub(crate) struct Allowance<K = Id> {
    name: &'static str,
    /// What the key is, as the log names it.
    who: &'static str,
    rates: Mutex<Vec<Rate<K>>>,
}

impl<K: Copy + Eq + Hash + Into<Option<Id>>> Allowance<K> {
    /// Each window holds its own count: all of them must have room.
    pub(crate) fn new(name: &'static str, who: &'static str, windows: &[(Duration, u32)]) -> Self {
        let rates = windows.iter().map(|&(window, most)| Rate::per(window, most)).collect();
        Self { name, who, rates: Mutex::new(rates) }
    }

    /// Counts one, or says what to answer instead. Under one lock: of requests that arrive together,
    /// no more than the share is let in.
    pub(crate) fn take(&self, key: K, now: SystemTime) -> Result<(), Over> {
        let mut rates = self.rates();
        self.refusal(&mut rates, key, now)?;
        rates.iter_mut().for_each(|rate| rate.count(key, now));
        Ok(())
    }

    /// Says what to answer when the share is used up, and counts nothing: for what is only counted
    /// once it succeeded.
    pub(crate) fn over(&self, key: K, now: SystemTime) -> Result<(), Over> {
        self.refusal(&mut self.rates(), key, now)
    }

    fn refusal(&self, rates: &mut [Rate<K>], key: K, now: SystemTime) -> Result<(), Over> {
        let full = rates.iter_mut().filter_map(|rate| rate.over(key, now).map(|wait| (wait, rate))).max_by_key(|(wait, _)| *wait);
        match full {
            Some((wait, rate)) => {
                let reached = Reached { limit: self.name, first: rate.tell(key), by: key.into().map(|id| (self.who, id)) };
                Err(Over { reached, wait })
            }
            None => Ok(()),
        }
    }

    pub(crate) fn count(&self, key: K, now: SystemTime) {
        self.rates().iter_mut().for_each(|rate| rate.count(key, now));
    }

    fn rates(&self) -> MutexGuard<'_, Vec<Rate<K>>> {
        self.rates.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The limits that the app's door and the browser's share, or that need no state of their own.
pub(crate) struct Limited {
    /// Anything that changes something writes to the disk, and to the audit log that grows.
    pub(crate) changes: Allowance,
    pub(crate) projects: Allowance,
    /// The people of the company are listed by searching them.
    pub(crate) searches: Allowance,
    pub(crate) syncs: Allowance,
    /// Each file read is an event written.
    pub(crate) files: Allowance,
    /// Each file sent is read, which is what costs the most here. Only who may share is counted.
    pub(crate) uploads: Allowance,
}

/// A person at the identity provider, before this server may know them: the SHA-256 of who they
/// are there. It names nobody in the log: whoever refuses them says which person it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Subject(pub(crate) [u8; 32]);

impl From<Subject> for Option<Id> {
    fn from(_: Subject) -> Self {
        None
    }
}

/// Completed sign-ins of one person, the app's and the browser's together: each writes to the disk
/// and to the audit log. Only one the provider accepted for them is counted, so nobody else can use
/// up their share.
pub(crate) fn sign_ins() -> Allowance<Subject> {
    Allowance::new("sign_ins", "person", &[(MINUTE, 10), (DAY, 100)])
}

/// A rotation of tokens is a write: ten a minute, where the app makes one in a quarter of an hour.
/// Only rotations count: a token that opens nothing is answered from a read, as often as it comes.
pub(crate) fn refreshes() -> Allowance {
    Allowance::new("token_refresh", "device", &[(MINUTE, 10)])
}

const MINUTE: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(24 * 3600);

impl Default for Limited {
    fn default() -> Self {
        Self {
            changes: Allowance::new("changes", "person", &[(MINUTE, 120)]),
            projects: Allowance::new("projects_created", "person", &[(DAY, 50)]),
            searches: Allowance::new("people_search", "person", &[(MINUTE, 30), (DAY, 200)]),
            syncs: Allowance::new("sync_interval", "device", &[(MINUTE, 1)]),
            // Room for the first sync of a large project at the speed of the company's network.
            files: Allowance::new("files", "device", &[(10 * MINUTE, 5_000)]),
            uploads: Allowance::new("uploads", "person", &[(MINUTE, 30), (DAY, 500)]),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::UNIX_EPOCH;

    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_798_000_000 + seconds)
    }

    #[test]
    fn every_window_must_have_room_and_each_says_so_once() {
        let allowance: Allowance = Allowance::new("made_up", "person", &[(MINUTE, 2), (DAY, 3)]);
        let person = Id::random().unwrap();
        let said = |seconds| allowance.take(person, at(seconds)).err().map(|over| (over.wait, over.reached.first));
        assert_eq!([said(0), said(0), said(15), said(20)], [None, None, Some((45, true)), Some((40, false))]);
        assert_eq!(said(60), None);
        assert_eq!(said(61), Some((86_339, true)));
        // Somebody else has their own.
        assert!(allowance.take(Id::random().unwrap(), at(61)).is_ok());
    }

    #[test]
    fn requests_that_arrive_together_get_no_more_than_the_share() {
        for round in 0..2_000 {
            let allowance: Allowance = Allowance::new("made_up", "person", &[(MINUTE, 1)]);
            let (person, together, taken) = (Id::random().unwrap(), Barrier::new(8), AtomicUsize::new(0));
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        together.wait();
                        if allowance.take(person, at(0)).is_ok() {
                            taken.fetch_add(1, Ordering::Relaxed);
                        }
                    });
                }
            });
            assert_eq!(taken.load(Ordering::Relaxed), 1, "round {round}");
        }
    }
}
