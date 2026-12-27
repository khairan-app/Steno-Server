//! A browser's sign-in: a random token in a cookie, of which only the SHA-256 is kept.

use std::time::Duration;

use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::audit::{Action, Record};
use crate::value::{Time, hex, random};
use crate::{Actor, Error, Id, Interface, MOST_SIGNED_IN, SignIn, Store, Tx};

/// Without a request for this long, a session ends: a computer left open is not one signed in for
/// the day. The identity provider usually signs the person in again without a question.
pub const SESSION_IDLE: Duration = Duration::from_secs(2 * 3600);

/// However busy, a session ends after a working day: what the provider says about the person,
/// their groups included, is asked again at least that often.
pub const SESSION_LIFETIME: Duration = Duration::from_secs(12 * 3600);

/// Last seen is written this often at most: a page asks many things at once.
const SEEN_EVERY: Duration = Duration::from_secs(60);

/// A session just opened. The only time the server holds its token.
pub struct Opened {
    pub person: Id,
    pub session: Id,
    pub token: String,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened").field("person", &self.person).field("session", &self.session).finish_non_exhaustive()
    }
}

/// One of a person's signed-in browsers.
#[derive(Clone, Copy, Debug)]
pub struct Session {
    pub id: Id,
    pub created_at: Time,
    pub last_seen_at: Time,
    /// When it ends however busy it is.
    pub ends_at: Time,
    pub current: bool,
}

impl Actor {
    pub(crate) fn web(person: Id, session: Id) -> Self {
        Self { person, device: None, session: Some(session), interface: Interface::Web }
    }
}

/// Whether a browser's session is open: it has not reached its end, at the time bound to `$now`,
/// and was seen since the one bound to `$idle`.
macro_rules! open_session {
    ($now:literal, $idle:literal) => {
        concat!("ends_at > ", $now, " AND last_seen_at > ", $idle)
    };
}
pub(crate) use open_session;

fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl Store {
    /// Records a browser's sign-in that the identity provider vouched for, and opens a session.
    pub fn open_session(&self, now: Time, who: &SignIn<'_>) -> Result<Opened, Error> {
        who.check()?;
        self.transaction(now, |tx| {
            tx.change(|| {
                let person = tx.person_signed_in(who, Interface::Web)?;
                tx.db.execute("DELETE FROM session WHERE ends_at <= ?1 OR last_seen_at <= ?2", [now, now.minus(SESSION_IDLE)])?;
                let (session, token) = (Id::random()?, hex(&random::<32>()?));
                tx.db.execute(
                    "INSERT INTO session (id, person_id, hash, created_at, last_seen_at, ends_at, word_at, asked_at)
                     VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?4, ?4)",
                    params![session, person, token_hash(&token), now, now.plus(SESSION_LIFETIME)],
                )?;
                tx.record(&Record::by(Action::SignedIn, &Actor::web(person, session)))?;
                let past = tx
                    .db
                    .prepare(
                        "DELETE FROM session WHERE id IN (SELECT id FROM session WHERE person_id = ?1 AND id <> ?2
                                                          ORDER BY last_seen_at DESC, rowid DESC LIMIT -1 OFFSET ?3)
                         RETURNING id",
                    )?
                    .query_map(params![person, session, MOST_SIGNED_IN - 1], |r| r.get(0))?
                    .collect::<Result<Vec<Id>, _>>()?;
                for ended in past {
                    let by = Record::by(Action::SignedOut, &Actor::web(person, session));
                    tx.record(&Record { session: Some(ended), ..by })?;
                }
                Ok(Opened { person, session, token })
            })
        })
    }

    /// Who a session's token belongs to, if it still opens anything.
    pub fn session(&self, now: Time, token: &str) -> Result<Actor, Error> {
        // Longer than any this server makes is not even hashed.
        if token.len() > 64 {
            return Err(Error::Unauthorized);
        }
        // Anybody can send a cookie: it is looked up with a read, and only a session that has not
        // been seen for a while takes a turn among the writers.
        let found: Option<(Id, Id, Time)> = self.read(|db| {
            let sql = "SELECT s.id, s.person_id, s.last_seen_at FROM session s JOIN person p ON p.id = s.person_id
                       WHERE s.hash = ?1 AND s.ends_at > ?2 AND s.last_seen_at > ?3 AND p.closed_at IS NULL";
            let row = params![token_hash(token), now, now.minus(SESSION_IDLE)];
            Ok(db.query_row(sql, row, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?)
        })?;
        let (session, person, seen) = found.ok_or(Error::Unauthorized)?;
        if seen <= now.minus(SEEN_EVERY) {
            self.transaction(now, |tx| {
                tx.change(|| Ok(tx.db.execute("UPDATE session SET last_seen_at = ?2 WHERE id = ?1", params![session, now])?))
            })?;
        }
        Ok(Actor::web(person, session))
    }
}

impl Tx<'_> {
    /// The person's sessions that are still open, the newest first, at most 100.
    pub fn sessions(&self, actor: &Actor) -> Result<Vec<Session>, Error> {
        self.check_actor(actor)?;
        let sql = concat!(
            "SELECT id, created_at, last_seen_at, ends_at FROM session WHERE person_id = ?1 AND ",
            open_session!("?2", "?3"),
            " ORDER BY created_at DESC, id LIMIT 100"
        );
        Ok(self
            .db
            .prepare(sql)?
            .query_map(params![actor.person, self.now, self.now.minus(SESSION_IDLE)], |r| {
                let id: Id = r.get(0)?;
                let current = Some(id) == actor.session;
                Ok(Session { id, created_at: r.get(1)?, last_seen_at: r.get(2)?, ends_at: r.get(3)?, current })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Ends one of one's own sessions, the current one included.
    pub fn end_session(&self, actor: &Actor, session: Id) -> Result<(), Error> {
        self.check_actor(actor)?;
        self.change(|| match self.db.execute("DELETE FROM session WHERE id = ?1 AND person_id = ?2", [session, actor.person])? {
            0 => Ok(false),
            _ => {
                self.record(&Record { session: Some(session), ..Record::by(Action::SignedOut, actor) })?;
                Ok(true)
            }
        })?
        .then_some(())
        .ok_or(Error::NotFound)
    }

    /// Ends every session of a person, and says which there were. Run inside a change.
    pub(crate) fn end_sessions_of(&self, person: Id) -> Result<Vec<Id>, Error> {
        let sessions = self
            .db
            .prepare("DELETE FROM session WHERE person_id = ?1 RETURNING id")?
            .query_map([person], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(sessions)
    }
}
