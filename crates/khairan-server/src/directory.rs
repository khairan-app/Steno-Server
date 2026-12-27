//! Asking the identity provider again about whoever uses the server (docs/design.md, section 5):
//! once in a while for each device and session, one question at a time, and nobody waiting long for
//! a provider that does not answer. What the answer changes is the store's to write.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use khairan_server_store::{Error, Held, Time, Word};

use crate::data::Data;
use crate::http::{Line, Log};
use crate::oauth::Clock;
use crate::sign_in::Provider;

/// How often a browser's session is asked about, while it is used.
pub(crate) const FOR_A_SESSION: Duration = Duration::from_secs(15 * 60);

/// The same for an app's device, at its refresh. A little under the life of an access token, so
/// that an app that comes a little early is still asked about each time.
pub(crate) const FOR_A_DEVICE: Duration = Duration::from_secs(10 * 60);

/// The longest a request waits for the provider, past which it is as silent. A sign-in that would
/// end without its word waits for as long as the outbound client lets each request take.
const PATIENCE: Duration = Duration::from_secs(3);

/// How long a provider that did not answer is left alone.
const LEFT_ALONE: Duration = Duration::from_secs(30);

pub(crate) struct Directory {
    provider: Arc<Provider>,
    data: Data,
    log: Log,
    clock: Clock,
    groups_administer: bool,
    /// One question at a time for one sign-in.
    turns: Mutex<HashMap<Held, Weak<tokio::sync::Mutex<()>>>>,
    silent_until: Mutex<Option<SystemTime>>,
}

/// The log and the clock are functions: there is nothing to show of them.
impl std::fmt::Debug for Directory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Directory").finish_non_exhaustive()
    }
}

impl Directory {
    pub(crate) fn new(provider: Arc<Provider>, data: Data, log: Log, clock: Clock, groups_administer: bool) -> Arc<Self> {
        Arc::new(Self { provider, data, log, clock, groups_administer, turns: Mutex::default(), silent_until: Mutex::default() })
    }

    /// Asks about `held` when `every` passed since it last was, and says whether that was so. The
    /// caller then reads the store, which says whether the sign-in still holds.
    pub(crate) async fn refresh(self: &Arc<Self>, held: Held, every: Duration) -> Result<bool, Error> {
        let now = self.now();
        let Some(due) = self.data.run(move |store| store.directory_due(now, held, every)).await? else { return Ok(false) };
        let directory = self.clone();
        // On its own: a client that goes away must not cut it between the provider's answer, which
        // may replace the token, and the store.
        let asking = tokio::spawn(async move { directory.ask(held, every).await });
        let waited = match due.last_chance {
            true => Ok(asking.await),
            false => tokio::time::timeout(PATIENCE, asking).await,
        };
        match waited {
            Ok(Ok(done)) => done.map(|()| true),
            Ok(Err(_panicked)) => Err(Error::Corrupt("asking the provider did not end")),
            Err(_waited) => {
                self.leave_alone();
                Ok(true)
            }
        }
    }

    async fn ask(&self, held: Held, every: Duration) -> Result<(), Error> {
        let turn = self.turn(held);
        let _turn = turn.lock().await;
        let now = self.now();
        let Some(due) = self.data.run(move |store| store.directory_due(now, held, every)).await? else { return Ok(()) };
        let word = match due.token {
            // Asked even of a provider that just failed, when the sign-in ends otherwise.
            Some(token) if due.last_chance || !self.left_alone() => self.word(held, &token, &due.subject).await?,
            _ => Word::Silent,
        };
        let now = self.now();
        let holds = self.data.run(move |store| store.directory_answered(now, held, word)).await?;
        if !holds {
            (self.log)(Line::info("sign_in_ended"));
        }
        Ok(())
    }

    async fn word(&self, held: Held, token: &str, subject: &str) -> Result<Word, Error> {
        let renewed = match self.provider.renew(token, (self.clock)()).await {
            Ok(renewed) => renewed,
            Err(why) => return Ok(self.failed(&why)),
        };
        // Kept before anything else can fail: the one that was used may work no more.
        if let Some(token) = renewed.refresh_token {
            self.data.run(move |store| store.keep_provider_token(held, token.expose())).await?;
        }
        let Some(token) = renewed.id_token else { return Ok(Word::Silent) };
        Ok(match self.provider.word(token.expose(), subject, (self.clock)()).await {
            Ok(identity) => Word::Says {
                administrator_by_group: self.groups_administer.then_some(identity.may_administer_server),
                project_creator: identity.in_creator_group,
                groups: identity.groups,
            },
            // The provider answered: it is this token that says nothing, so it is not left alone.
            Err(why) => {
                self.say(&why);
                if why.is_temporary() { Word::Silent } else { Word::Refused }
            }
        })
    }

    fn say(&self, why: &crate::sign_in::Failure) {
        (self.log)(Line::warn("directory_not_asked").said("why", why.for_log()));
    }

    fn failed(&self, why: &crate::sign_in::Failure) -> Word {
        self.say(why);
        if why.is_temporary() {
            self.leave_alone();
            Word::Silent
        } else {
            Word::Refused
        }
    }

    fn turn(&self, held: Held) -> Arc<tokio::sync::Mutex<()>> {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(turn) = turns.get(&held).and_then(Weak::upgrade) {
            return turn;
        }
        turns.retain(|_, turn| turn.strong_count() > 0);
        let turn = Arc::default();
        turns.insert(held, Arc::downgrade(&turn));
        turn
    }

    fn left_alone(&self) -> bool {
        let until = *self.silent_until.lock().unwrap_or_else(PoisonError::into_inner);
        // A clock put back does not leave it alone for longer.
        until.is_some_and(|until| until.duration_since((self.clock)()).is_ok_and(|left| left <= LEFT_ALONE))
    }

    fn leave_alone(&self) {
        *self.silent_until.lock().unwrap_or_else(PoisonError::into_inner) = Some((self.clock)() + LEFT_ALONE);
    }

    fn now(&self) -> Time {
        let since = (self.clock)().duration_since(UNIX_EPOCH).unwrap_or_default();
        Time::from_millis(i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
    }
}
