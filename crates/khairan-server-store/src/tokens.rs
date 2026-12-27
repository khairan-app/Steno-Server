//! People, their devices and the server's own tokens.
//!
//! A refresh token is `r.<device>.<secret>.<signature>`: signed with a key kept beside the
//! database, it names its device long after it was replaced (docs/design.md, section 7). An access
//! token is `a.<secret>`. Of both, only the SHA-256 is stored.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::audit::{Action, Record, Source};
use crate::directory::{CLOCK_SLACK, DIRECTORY_WORD_LASTS, Held, stale};
use crate::value::{Time, hex, random, unhex};
use crate::{Error, Id, Interface, Store, Tx, cleaned};

/// How long an access token is good for.
pub const ACCESS_LIFETIME: Duration = Duration::from_secs(15 * 60);

/// Longer than any token this server makes, so that nothing longer is even read.
const LONGEST_TOKEN: usize = 200;

/// The key that signs refresh tokens. It is never printed.
pub(crate) struct Key([u8; 32]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key")
    }
}

impl Key {
    /// Reads the key, or makes it for a database that was never used. A used database without its
    /// key is refused: a new one would silently stop telling closed accounts apart.
    pub(crate) fn open(path: &Path, new_database: bool) -> Result<Self, Error> {
        match fs::read(path) {
            Ok(bytes) => match <[u8; 32]>::try_from(bytes) {
                Ok(key) => return Ok(Self(key)),
                // A crash while the very first key was written.
                Err(_) if new_database => {}
                Err(_) => return Err(Error::MissingKey),
            },
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            Err(_) if !new_database => return Err(Error::MissingKey),
            Err(_) => {}
        }
        let key = random()?;
        // Nothing was signed yet, so a partial file is simply written again.
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        file.write_all(&key)?;
        file.sync_all()?;
        Ok(Self(key))
    }

    fn mac(&self, device: &str, secret: &str) -> Result<Hmac<Sha256>, Error> {
        let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&self.0) else { return Err(Error::MissingKey) };
        // Both parts have a fixed length, so where one ends is not ambiguous.
        mac.update(b"khairan-refresh-token");
        mac.update(device.as_bytes());
        mac.update(secret.as_bytes());
        Ok(mac)
    }

    /// What is kept of the sign-in of somebody whose name was erased: enough to know them again.
    pub(crate) fn former_member(&self, issuer: &str, subject: &str) -> Result<String, Error> {
        let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&self.0) else { return Err(Error::MissingKey) };
        mac.update(b"khairan-former-member");
        // The issuer's length first: where it ends is not ambiguous.
        mac.update(&(issuer.len() as u64).to_le_bytes());
        mac.update(issuer.as_bytes());
        mac.update(subject.as_bytes());
        Ok(hex(&mac.finalize().into_bytes()))
    }

    fn refresh_token(&self, device: Id) -> Result<String, Error> {
        let (device, secret) = (device.to_string(), hex(&random::<32>()?));
        let signature = hex(&self.mac(&device, &secret)?.finalize().into_bytes());
        Ok(format!("r.{device}.{secret}.{signature}"))
    }

    /// The device a refresh token names, when this server signed it.
    fn signed_device(&self, token: &str) -> Option<Id> {
        if token.len() > LONGEST_TOKEN {
            return None;
        }
        let ["r", device, secret, signature] = token.split('.').collect::<Vec<_>>()[..] else { return None };
        let id = Id::parse(device)?;
        let signature = unhex::<32>(signature)?;
        // `verify_slice` compares in constant time.
        self.mac(device, secret).ok()?.verify_slice(&signature).ok()?;
        Some(id)
    }
}

/// Who asks: a person, the app's device or the browser's session they use, and through what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actor {
    pub person: Id,
    pub device: Option<Id>,
    pub session: Option<Id>,
    pub interface: Interface,
}

impl Actor {
    pub(crate) fn app(person: Id, device: Id) -> Self {
        Self { person, device: Some(device), session: None, interface: Interface::App }
    }
}

impl SignIn<'_> {
    pub(crate) fn check(&self) -> Result<(), Error> {
        // OpenID Connect limits a subject to 255 characters.
        match (1..=2048).contains(&self.issuer.len()) && (1..=255).contains(&self.subject.len()) {
            true => Ok(()),
            false => Err(Error::InvalidInput("issuer or subject")),
        }
    }
}

/// What the identity provider said at a sign-in, and the name the app gave its device, which a
/// browser has none of.
#[derive(Clone, Copy)]
pub struct SignIn<'a> {
    pub issuer: &'a str,
    pub subject: &'a str,
    pub name: &'a str,
    pub email: Option<&'a str>,
    pub device_name: &'a str,
    /// Whether the person is in the group whose members administer the server. `None` when no such
    /// group is configured: the sign-in then leaves the role as it is.
    pub administrator_by_group: Option<bool>,
    /// Whether the person is in a group of those that may create projects. `false` when the
    /// company names none.
    pub project_creator: bool,
    /// Every group the provider says the person is in. Only those an administrator chose are kept.
    pub groups: &'a [String],
}

/// Names stay out: what is printed may end up in a log.
impl std::fmt::Debug for SignIn<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn").finish_non_exhaustive()
    }
}

/// A pair just made. The only time the server holds the tokens themselves.
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub device: Id,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens").field("device", &self.device).finish_non_exhaustive()
    }
}

/// The answer to a refresh token.
#[derive(Debug)]
pub enum Refresh {
    Rotated(Tokens),
    /// Not signed by this server: whoever sends it is guessing, or has another server's.
    Forged,
    /// Signed here, and expired, reused or revoked: the app signs in again and deletes nothing.
    Refused,
    /// The one refusal that makes the app delete its copies.
    AccountClosed {
        server_id: Id,
        person_id: Id,
    },
}

/// One of a person's signed-in computers.
pub struct Device {
    pub id: Id,
    pub name: String,
    pub created_at: Time,
    pub last_seen_at: Time,
    pub current: bool,
}

/// Names stay out: what is printed may end up in a log.
impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device")
            .field("id", &self.id)
            .field("created_at", &self.created_at)
            .field("last_seen_at", &self.last_seen_at)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

/// The person who asks, as they see themselves.
pub struct Account {
    pub id: Id,
    pub name: String,
    pub administrator: bool,
    /// In a group that may create projects, as their last sign-in said.
    pub in_creator_group: bool,
    /// Whether they said they had read the pages' notice on what the server keeps.
    pub notice_read: bool,
}

/// Names stay out: what is printed may end up in a log.
impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account").field("id", &self.id).field("administrator", &self.administrator).finish_non_exhaustive()
    }
}

/// Whether the computer `d` is signed in at the time bound to `$now`: not revoked, and its refresh
/// token not at its end. A closed account is the caller's to leave out.
macro_rules! signed_in_device {
    ($now:literal) => {
        concat!(
            "d.revoked_at IS NULL AND EXISTS (SELECT 1 FROM token t WHERE t.device_id = d.id AND t.kind = 'refresh' AND t.expires_at > ",
            $now,
            ")"
        )
    };
}
pub(crate) use signed_in_device;

/// The most browsers, and the most computers, one person stays signed in on. A sign-in past it is
/// not refused: the one that has not been seen for the longest is signed out.
pub const MOST_SIGNED_IN: u32 = 20;

/// Text shown to people: one clean line, cut at the 200 characters the app shows.
fn one_line(text: &str) -> String {
    cleaned(text, 200)
}

fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

/// Somebody whose name was erased has no issuer, and a digest for subject.
const PERSON_OF: &str = "SELECT id, closed_at FROM person WHERE (issuer = ?1 AND subject = ?2) OR (issuer = '' AND subject = ?3)";

impl Store {
    /// Records a sign-in the identity provider vouched for: the person, a new device, and its
    /// tokens. The refresh token and those that replace it stop `lifetime` after this moment.
    pub fn sign_in(&self, now: Time, who: &SignIn<'_>, lifetime: Duration) -> Result<(Id, Tokens), Error> {
        who.check()?;
        self.transaction(now, |tx| {
            tx.change(|| {
                let person = tx.person_signed_in(who, Interface::App)?;
                let device = Id::random()?;
                tx.db.execute(
                    "INSERT INTO device (id, person_id, name, created_at, last_seen_at, word_at, asked_at)
                     VALUES (?1, ?2, ?3, ?4, ?4, ?4, ?4)",
                    params![device, person, one_line(who.device_name), now],
                )?;
                tx.record(&Record::by(Action::SignedIn, &Actor::app(person, device)))?;
                // What can no longer be renewed has no use for the provider's token.
                tx.db.execute(
                    "DELETE FROM provider_token WHERE held_by IN (SELECT device_id FROM token WHERE kind = 'refresh' AND expires_at <= ?1)",
                    [now],
                )?;
                let tokens = tx.new_tokens(device, now.plus(lifetime), now)?;
                tx.make_room_for_device(person, device)?;
                Ok((person, tokens))
            })
        })
    }

    /// The person a sign-in of the provider's would be, when this server knows them, and whether
    /// their account is closed. It opens nothing and writes nothing.
    pub fn known_person(&self, issuer: &str, subject: &str) -> Result<Option<(Id, bool)>, Error> {
        let digest = self.key.former_member(issuer, subject)?;
        self.read(|db| {
            let known = db.query_row(PERSON_OF, [issuer, subject, &digest], |r| Ok((r.get(0)?, r.get::<_, Option<Time>>(1)?.is_some())));
            Ok(known.optional()?)
        })
    }

    /// Who an access token belongs to, if it still opens anything.
    pub fn authenticate(&self, now: Time, access_token: &str) -> Result<Actor, Error> {
        if access_token.len() > LONGEST_TOKEN {
            return Err(Error::Unauthorized);
        }
        self.transaction(now, |tx| {
            // Found by the hash of 256 random bits: how long the search takes says nothing of use.
            tx.db
                .query_row(
                    "SELECT d.person_id, d.id FROM token t JOIN device d ON d.id = t.device_id JOIN person p ON p.id = d.person_id
                     WHERE t.hash = ?1 AND t.kind = 'access' AND t.expires_at > ?2 AND d.revoked_at IS NULL AND p.closed_at IS NULL
                       AND d.asked_at <= ?3",
                    // Asked after now: the clock was put back, and the app comes to refresh.
                    params![token_hash(access_token), now, now.plus(CLOCK_SLACK)],
                    |r| Ok(Actor::app(r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or(Error::Unauthorized)
        })
    }

    /// Replaces a refresh token. A token that was replaced before revokes its device: two holders
    /// of one token cannot both go on.
    pub fn refresh(&self, now: Time, refresh_token: &str) -> Result<Refresh, Error> {
        let Some(device) = self.key.signed_device(refresh_token) else { return Ok(Refresh::Forged) };
        let hash = token_hash(refresh_token);
        // Anybody who kept an old token can send it without end: a dead one is answered from a
        // read, and takes no turn among the writers.
        if let Standing::Dead(answer) = self.read(|db| standing(db, self.server_id, device, &hash, now))? {
            return Ok(answer);
        }
        // A refusal is a value, not an error, so that the revocation it causes is committed.
        self.transaction(now, |tx| {
            tx.change(|| match standing(&tx.db, self.server_id, device, &hash, now)? {
                Standing::Dead(answer) => Ok(answer),
                Standing::Replaced { person } => {
                    tx.revoke(device)?;
                    tx.record(&Record::by(Action::TokenReused, &Actor::app(person, device)))?;
                    Ok(Refresh::Refused)
                }
                Standing::Current { person, word_at, asked_at, .. } if stale(now, word_at, asked_at) => {
                    tx.end_sign_in(person, Held::Device(device))?;
                    Ok(Refresh::Refused)
                }
                Standing::Current { ends, word_at, .. } => {
                    tx.db.execute("UPDATE device SET last_seen_at = ?2 WHERE id = ?1", params![device, now])?;
                    // The same end as the token it replaces: rotating never makes a sign-in last longer.
                    Ok(Refresh::Rotated(tx.new_tokens(device, ends, word_at)?))
                }
            })
        })
    }

    /// The device a refresh token names, when this server signed it: nothing is read to know it,
    /// and nothing says the token still opens anything.
    pub fn signed_device(&self, refresh_token: &str) -> Option<Id> {
        self.key.signed_device(refresh_token)
    }

    /// The device whose current refresh token this is, however old the provider's word: what is
    /// asked about before the token is rotated.
    pub fn refreshing(&self, now: Time, refresh_token: &str) -> Result<Option<Held>, Error> {
        let Some(device) = self.key.signed_device(refresh_token) else { return Ok(None) };
        let standing = self.read(|db| standing(db, self.server_id, device, &token_hash(refresh_token), now))?;
        Ok(matches!(standing, Standing::Current { .. }).then_some(Held::Device(device)))
    }

    fn is_signed_in(&self, device: Id) -> Result<bool, Error> {
        self.read(|db| {
            let sql = "SELECT EXISTS (SELECT 1 FROM device WHERE id = ?1 AND revoked_at IS NULL)";
            Ok(db.query_row(sql, [device], |r| r.get(0))?)
        })
    }

    /// The code a device signed in with was presented again: somebody else holds it, so what the
    /// first use gave is not to be trusted.
    pub fn code_reused(&self, now: Time, device: Id) -> Result<(), Error> {
        if !self.is_signed_in(device)? {
            return Ok(());
        }
        self.transaction(now, |tx| {
            tx.change(|| {
                if tx.revoke(device)? {
                    let person = tx.db.query_row("SELECT person_id FROM device WHERE id = ?1", [device], |r| r.get(0))?;
                    tx.record(&Record::by(Action::CodeReused, &Actor::app(person, device)))?;
                }
                Ok(())
            })
        })
    }

    /// Signs a device out (RFC 7009). A token this server did not sign changes nothing.
    pub fn revoke_token(&self, now: Time, refresh_token: &str) -> Result<(), Error> {
        let Some(device) = self.key.signed_device(refresh_token) else { return Ok(()) };
        if !self.is_signed_in(device)? {
            return Ok(());
        }
        self.transaction(now, |tx| {
            tx.change(|| {
                if tx.revoke(device)? {
                    let person = tx.db.query_row("SELECT person_id FROM device WHERE id = ?1", [device], |r| r.get(0))?;
                    tx.record(&Record::by(Action::SignedOut, &Actor::app(person, device)))?;
                }
                Ok(())
            })
        })
    }
}

/// What a signed refresh token is worth now.
enum Standing {
    /// Nothing, and nothing is to be written about it.
    Dead(Refresh),
    /// It was replaced, and its device is still signed in.
    Replaced { person: Id },
    /// The one its device may use.
    Current { person: Id, ends: Time, word_at: Time, asked_at: Time },
}

fn standing(db: &Connection, server_id: Id, device: Id, hash: &[u8; 32], now: Time) -> Result<Standing, Error> {
    let known: Option<(Id, bool, bool, Time, Time)> = db
        .query_row(
            "SELECT p.id, p.closed_at IS NOT NULL, d.revoked_at IS NOT NULL, d.word_at, d.asked_at
             FROM device d JOIN person p ON p.id = d.person_id WHERE d.id = ?1",
            [device],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((person, closed, revoked, word_at, asked_at)) = known else { return Ok(Standing::Dead(Refresh::Refused)) };
    if closed {
        return Ok(Standing::Dead(Refresh::AccountClosed { server_id, person_id: person }));
    }
    if revoked {
        return Ok(Standing::Dead(Refresh::Refused));
    }
    let (current, ends): (Vec<u8>, Time) =
        db.query_row("SELECT hash, expires_at FROM token WHERE device_id = ?1 AND kind = 'refresh'", [device], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    Ok(if !bool::from(current.ct_eq(hash)) {
        Standing::Replaced { person }
    } else if ends <= now {
        Standing::Dead(Refresh::Refused)
    } else {
        Standing::Current { person, ends, word_at, asked_at }
    })
}

impl Tx<'_> {
    /// Makes or updates the person who signed in. Run inside a change.
    pub(crate) fn person_signed_in(&self, who: &SignIn<'_>, interface: Interface) -> Result<Id, Error> {
        let digest = self.store.key.former_member(who.issuer, who.subject)?;
        let known: Option<(Id, Option<Time>)> =
            self.db.query_row(PERSON_OF, [who.issuer, who.subject, &digest], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let (name, email) = (one_line(who.name), who.email.map(one_line));
        let person = match known {
            Some((_, Some(_))) => return Err(Error::AccountClosed),
            Some((id, None)) => {
                self.db.execute(
                    "UPDATE person SET name = ?2, email = ?3, project_creator = ?4 WHERE id = ?1",
                    params![id, name, email, who.project_creator],
                )?;
                id
            }
            None => {
                let id = Id::random()?;
                self.db.execute(
                    "INSERT INTO person (id, issuer, subject, name, email, project_creator) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, who.issuer, who.subject, name, email, who.project_creator],
                )?;
                id
            }
        };
        if let Some(member) = who.administrator_by_group {
            self.follow_admin_group(person, member, interface)?;
        }
        self.follow_groups(person, who.groups, interface, Source::SignIn)?;
        Ok(person)
    }

    /// An access token does not outlive the provider's word, given at `word_at`.
    fn new_tokens(&self, device: Id, refresh_ends: Time, word_at: Time) -> Result<Tokens, Error> {
        let tokens =
            Tokens { access_token: format!("a.{}", hex(&random::<32>()?)), refresh_token: self.store.key.refresh_token(device)?, device };
        for (kind, token, ends) in [
            ("access", &tokens.access_token, self.now.plus(ACCESS_LIFETIME).min(refresh_ends).min(word_at.plus(DIRECTORY_WORD_LASTS))),
            ("refresh", &tokens.refresh_token, refresh_ends),
        ] {
            self.db.execute(
                "INSERT OR REPLACE INTO token (device_id, kind, hash, expires_at) VALUES (?1, ?2, ?3, ?4)",
                params![device, kind, token_hash(token), ends],
            )?;
        }
        Ok(tokens)
    }

    pub fn account(&self, actor: &Actor) -> Result<Account, Error> {
        self.check_actor(actor)?;
        let sql = "SELECT name, server_role <> 'member', project_creator, notice_read_at IS NOT NULL FROM person WHERE id = ?1";
        Ok(self.db.query_row(sql, [actor.person], |r| {
            let (name, administrator, in_creator_group) = (r.get(0)?, r.get(1)?, r.get(2)?);
            Ok(Account { id: actor.person, name, administrator, in_creator_group, notice_read: r.get(3)? })
        })?)
    }

    /// Keeps that the person read the notice. It reads and changes no content, and is no event of
    /// the log.
    pub fn read_notice(&self, actor: &Actor) -> Result<(), Error> {
        self.check_actor(actor)?;
        let sql = "UPDATE person SET notice_read_at = ?2 WHERE id = ?1 AND notice_read_at IS NULL";
        self.db.execute(sql, params![actor.person, self.now])?;
        Ok(())
    }

    /// The person's devices that are still signed in, the newest first, at most the 100 the app
    /// accepts. One whose refresh token reached its end is signed out, though nobody revoked it.
    pub fn devices(&self, actor: &Actor) -> Result<Vec<Device>, Error> {
        self.check_actor(actor)?;
        let sql = concat!(
            "SELECT id, name, created_at, last_seen_at FROM device d WHERE person_id = ?1 AND ",
            signed_in_device!("?2"),
            " ORDER BY created_at DESC, id LIMIT 100"
        );
        Ok(self
            .db
            .prepare(sql)?
            .query_map(params![actor.person, self.now], |r| {
                let id: Id = r.get(0)?;
                Ok(Device { id, name: r.get(1)?, created_at: r.get(2)?, last_seen_at: r.get(3)?, current: Some(id) == actor.device })
            })?
            .collect::<Result<_, _>>()?)
    }

    /// Signs one of one's own devices out.
    pub fn revoke_device(&self, actor: &Actor, device: Id) -> Result<(), Error> {
        self.check_actor(actor)?;
        let own: bool =
            self.db
                .query_row("SELECT EXISTS (SELECT 1 FROM device WHERE id = ?1 AND person_id = ?2)", [device, actor.person], |r| r.get(0))?;
        if !own {
            return Err(Error::NotFound);
        }
        self.change(|| {
            if self.revoke(device)? {
                self.record(&Record { target_device: Some(device), ..Record::by(Action::DeviceRevoked, actor) })?;
            }
            Ok(())
        })
    }

    /// Signs out the computers past [`MOST_SIGNED_IN`], `new` being one that stays. Run inside a
    /// change.
    fn make_room_for_device(&self, person: Id, new: Id) -> Result<(), Error> {
        let sql = concat!(
            "SELECT id FROM device d WHERE person_id = ?1 AND id <> ?2 AND ",
            signed_in_device!("?3"),
            " ORDER BY last_seen_at DESC, rowid DESC LIMIT -1 OFFSET ?4"
        );
        let past = self
            .db
            .prepare(sql)?
            .query_map(params![person, new, self.now, MOST_SIGNED_IN - 1], |r| r.get(0))?
            .collect::<Result<Vec<Id>, _>>()?;
        for device in past {
            self.revoke(device)?;
            let by = Record::by(Action::DeviceRevoked, &Actor::app(person, new));
            self.record(&Record { person: Some(person), target_device: Some(device), ..by })?;
        }
        Ok(())
    }

    /// Whether this call is the one that revoked the device.
    pub(crate) fn revoke(&self, device: Id) -> Result<bool, Error> {
        let revoked =
            self.db.execute("UPDATE device SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL", params![device, self.now])?;
        self.db.execute("DELETE FROM token WHERE device_id = ?1", [device])?;
        Ok(revoked == 1)
    }
}
