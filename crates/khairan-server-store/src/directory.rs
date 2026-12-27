//! What the identity provider last said of who is signed in (docs/design.md, section 5): when to
//! ask it again, how long its last word holds, and the refresh token it gave to ask with.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::time::Duration;

use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use rusqlite::{OptionalExtension as _, params};

use crate::audit::{Action, Record, Source};
use crate::value::{Time, random};
use crate::{Actor, Error, Id, Store, Tx};

/// The longest the provider's word holds, however silent it stays, and whatever the sign-in's own
/// lifetime.
pub const DIRECTORY_WORD_LASTS: Duration = Duration::from_secs(24 * 3600);

/// How far the clock may go back before what it dated is not trusted any more.
pub(crate) const CLOCK_SLACK: Duration = Duration::from_secs(5 * 60);

/// Longer than any provider's token, so that a provider cannot fill the database.
const LONGEST_TOKEN: usize = 16 * 1024;

/// Whether a word given at `word_at`, last asked about at `asked_at`, holds no more. A question
/// dated after now says that the clock was put back: then nothing tells how old the word is.
pub(crate) fn stale(now: Time, word_at: Time, asked_at: Time) -> bool {
    word_at.plus(DIRECTORY_WORD_LASTS) <= now || asked_at > now.plus(CLOCK_SLACK)
}

/// A sign-in that the provider is asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Held {
    Device(Id),
    Session(Id),
}

impl Held {
    fn id(self) -> Id {
        match self {
            Self::Device(id) | Self::Session(id) => id,
        }
    }
}

impl Actor {
    /// The sign-in this request came with.
    pub fn held(&self) -> Option<Held> {
        self.device.map(Held::Device).or(self.session.map(Held::Session))
    }
}

/// Whom to ask about, and with what.
pub struct Due {
    pub subject: String,
    /// `None` when the provider gave none, or what is kept cannot be read any more.
    pub token: Option<String>,
    /// The last word holds no more: without a new one, the sign-in ends.
    pub last_chance: bool,
}

impl std::fmt::Debug for Due {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Due(hidden)")
    }
}

/// What came of asking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Word {
    /// The provider vouched again: what it says of the groups.
    Says { administrator_by_group: Option<bool>, project_creator: bool, groups: Vec<String> },
    /// No answer, an answer that says nothing of the person, or nothing to ask with.
    Silent,
    /// The provider, or what this server checks, says no.
    Refused,
}

/// The key that encrypts the provider's tokens. It is in no backup: losing it only means that
/// people sign in again.
pub(crate) struct Key(RandomizedNonceKey);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key")
    }
}

impl Key {
    /// Reads the key, or makes one: a new one opens nothing of what an old one sealed.
    pub(crate) fn open(path: &Path) -> Result<Self, Error> {
        let read = match fs::read(path) {
            Ok(bytes) => <[u8; 32]>::try_from(bytes).ok(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let key = match read {
            Some(key) => key,
            None => {
                let key = random()?;
                let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
                file.write_all(&key)?;
                file.sync_all()?;
                key
            }
        };
        RandomizedNonceKey::new(&AES_256_GCM, &key).map(Self).map_err(|_error| Error::MissingKey)
    }

    /// The nonce, then the ciphertext and its tag. `held` is authenticated with them, so that what
    /// is sealed for one sign-in opens for no other.
    fn seal(&self, held: Id, token: &str) -> Result<Vec<u8>, Error> {
        let mut sealed = token.as_bytes().to_vec();
        let nonce = self
            .0
            .seal_in_place_append_tag(Aad::from(held.to_string()), &mut sealed)
            .map_err(|_error| Error::Corrupt("a token cannot be encrypted"))?;
        Ok([nonce.as_ref().as_slice(), &sealed].concat())
    }

    fn unseal(&self, held: Id, sealed: &[u8]) -> Option<String> {
        let (nonce, sealed) = sealed.split_at_checked(NONCE_LEN)?;
        let mut sealed = sealed.to_vec();
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let token = self.0.open_in_place(nonce, Aad::from(held.to_string()), &mut sealed).ok()?;
        String::from_utf8(token.to_vec()).ok()
    }
}

/// The sign-in's row, while it is one: who it is of, and when the provider spoke and was asked.
fn row(db: &rusqlite::Connection, held: Held) -> Result<Option<(Id, String, Time, Time)>, Error> {
    let sql = match held {
        Held::Device(_) => {
            "SELECT p.id, p.subject, h.word_at, h.asked_at FROM device h JOIN person p ON p.id = h.person_id
             WHERE h.id = ?1 AND h.revoked_at IS NULL AND p.closed_at IS NULL"
        }
        Held::Session(_) => {
            "SELECT p.id, p.subject, h.word_at, h.asked_at FROM session h JOIN person p ON p.id = h.person_id
             WHERE h.id = ?1 AND p.closed_at IS NULL"
        }
    };
    Ok(db.query_row(sql, [held.id()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?)
}

impl Store {
    /// Whom to ask the provider about, when `every` passed since the last question, or the last
    /// word holds no more.
    pub fn directory_due(&self, now: Time, held: Held, every: Duration) -> Result<Option<Due>, Error> {
        let found = self.read(|db| {
            let Some((_, subject, word_at, asked_at)) = row(db, held)? else { return Ok(None) };
            let last_chance = stale(now, word_at, asked_at);
            if asked_at.plus(every) > now && !last_chance {
                return Ok(None);
            }
            let sealed: Option<Vec<u8>> =
                db.query_row("SELECT sealed FROM provider_token WHERE held_by = ?1", [held.id()], |r| r.get(0)).optional()?;
            Ok(Some((subject, sealed, last_chance)))
        })?;
        Ok(found.map(|(subject, sealed, last_chance)| {
            let token = sealed.and_then(|sealed| self.sealer.unseal(held.id(), &sealed));
            Due { subject, token, last_chance }
        }))
    }

    /// Keeps the token the provider gave for a sign-in, in place of the one before. Nothing is kept
    /// for one that has ended, nor of one too long to be a token: there is then nothing to ask with.
    pub fn keep_provider_token(&self, held: Held, token: &str) -> Result<(), Error> {
        if token.len() > LONGEST_TOKEN {
            return Ok(());
        }
        let sealed = self.sealer.seal(held.id(), token)?;
        self.transaction(Time::now(), |tx| {
            tx.change(|| {
                if row(&tx.db, held)?.is_some() {
                    tx.db.execute("INSERT OR REPLACE INTO provider_token (held_by, sealed) VALUES (?1, ?2)", params![held.id(), sealed])?;
                }
                Ok(())
            })
        })
    }

    /// Writes what came of asking, with what it changes and the event of it. `false` when the
    /// sign-in has ended, by this word or before it.
    pub fn directory_answered(&self, now: Time, held: Held, word: Word) -> Result<bool, Error> {
        self.transaction(now, |tx| {
            tx.change(|| {
                let Some((person, _, word_at, asked_at)) = row(&tx.db, held)? else { return Ok(false) };
                let table = match held {
                    Held::Device(_) => "device",
                    Held::Session(_) => "session",
                };
                match word {
                    Word::Says { administrator_by_group, project_creator, groups } => {
                        tx.db.execute(&format!("UPDATE {table} SET word_at = ?2, asked_at = ?2 WHERE id = ?1"), params![held.id(), now])?;
                        tx.db.execute("UPDATE person SET project_creator = ?2 WHERE id = ?1", params![person, project_creator])?;
                        if let Some(member) = administrator_by_group {
                            tx.follow_admin_group(person, member, held.actor(person).interface)?;
                        }
                        tx.follow_groups(person, &groups, held.actor(person).interface, Source::Directory)?;
                        Ok(true)
                    }
                    Word::Silent if !stale(now, word_at, asked_at) => {
                        tx.db.execute(&format!("UPDATE {table} SET asked_at = ?2 WHERE id = ?1"), params![held.id(), now])?;
                        Ok(true)
                    }
                    Word::Silent | Word::Refused => {
                        tx.end_sign_in(person, held)?;
                        Ok(false)
                    }
                }
            })
        })
    }
}

impl Held {
    fn actor(self, person: Id) -> Actor {
        match self {
            Self::Device(device) => Actor::app(person, device),
            Self::Session(session) => Actor::web(person, session),
        }
    }
}

impl Tx<'_> {
    /// Ends a device or a session because of the directory. Run inside a change.
    pub(crate) fn end_sign_in(&self, person: Id, held: Held) -> Result<(), Error> {
        let ended = match held {
            Held::Device(device) => self.revoke(device)?,
            Held::Session(session) => self.db.execute("DELETE FROM session WHERE id = ?1", [session])? == 1,
        };
        if ended {
            self.record(&Record::by(Action::SignInEnded, &held.actor(person)))?;
        }
        Ok(())
    }
}
