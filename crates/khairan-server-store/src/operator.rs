//! What the operator does on the host, while the server runs or not (`docker exec` on a running
//! server is the usual way).
//!
//! It therefore takes no lock on the data directory. It creates nothing in it, migrates nothing and
//! sweeps nothing: it lists who signed in, names the first administrator, reads the audit log,
//! checks the directory, copies it into a backup and exports what was shared, the two ways content
//! leaves through it. Each of its writes to the database is a single SQLite transaction, which the
//! database serialises with the server's, the head of the audit chain included. A backup and an export
//! write their event before anything leaves.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior};

use crate::audit::{self, Action, Record, Verification};
use crate::{Error, Id, Interface, Time, db};

/// Between two tries for the write lock, and how many there are: about half a minute.
const PAUSE: Duration = Duration::from_micros(500);
const TRIES: i32 = 40_000;

/// A busy server takes the lock again as soon as it lets it go. SQLite's own waiting sleeps longer
/// and longer, up to 100 ms, and keeps missing the moment in between: the command would fail on
/// the very server that is in use.
fn try_again(tries: i32) -> bool {
    std::thread::sleep(PAUSE);
    tries < TRIES
}

/// An existing data directory, at exactly the version of this code.
#[derive(Debug)]
pub struct Operator {
    directory: PathBuf,
    database: PathBuf,
}

/// Someone who signed in.
pub struct Person {
    pub id: Id,
    /// `None` once erased.
    pub name: Option<String>,
    pub email: Option<String>,
    pub administrator: bool,
    /// An administrator because of their group at the identity provider, and only while it says so.
    pub by_group: bool,
    pub closed: bool,
}

/// Names stay out: what is printed may end up in a log. The command line shows them on purpose.
impl std::fmt::Debug for Person {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Person")
            .field("id", &self.id)
            .field("administrator", &self.administrator)
            .field("by_group", &self.by_group)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

fn people(db: &Connection, filter: &str, params: impl rusqlite::Params) -> Result<Vec<Person>, Error> {
    let sql = format!(
        "SELECT id, iif(erased_at IS NULL, name, NULL), email, server_role <> 'member', server_role = 'group_admin', closed_at IS NOT NULL
         FROM person {filter} ORDER BY erased_at IS NOT NULL, name, id"
    );
    let people = db
        .prepare(&sql)?
        .query_map(params, |r| {
            Ok(Person {
                id: r.get(0)?,
                name: r.get(1)?,
                email: r.get(2)?,
                administrator: r.get(3)?,
                by_group: r.get(4)?,
                closed: r.get(5)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(people)
}

impl Operator {
    pub fn open(dir: &Path) -> Result<Self, Error> {
        if fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
            return Err(Error::UnsafeDirectory);
        }
        crate::refuse_half_restored(dir)?;
        let database = dir.join("server.db");
        if !database.is_file() {
            return Err(Error::NoDatabase);
        }
        let operator = Self { directory: dir.to_owned(), database };
        operator.connect()?;
        Ok(operator)
    }

    /// The version is checked on every connection: the server may have been upgraded meanwhile.
    pub(crate) fn connect(&self) -> Result<Connection, Error> {
        let mut db = db::connect(&self.database)?;
        db.busy_handler(Some(try_again))?;
        db::check_current(&db)?;
        db::harden(&db)?;
        Ok(db)
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn people(&self) -> Result<Vec<Person>, Error> {
        people(&self.connect()?, "", [])
    }

    /// Makes the first administrator, named by their id among those who signed in: an e-mail
    /// address is never trusted to name one. Refused once there is an administrator whose account
    /// is open.
    pub fn bootstrap_administrator(&self, now: Time, person: Id) -> Result<Person, Error> {
        let mut db = self.connect()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool =
            tx.query_row("SELECT EXISTS (SELECT 1 FROM person WHERE server_role <> 'member' AND closed_at IS NULL)", [], |r| r.get(0))?;
        if exists {
            return Err(Error::Conflict);
        }
        if tx.execute("UPDATE person SET server_role = 'admin' WHERE id = ?1 AND closed_at IS NULL", [person])? == 0 {
            return Err(Error::NotFound);
        }
        audit::append(&tx, now, &Record { person: Some(person), ..Record::new(Action::AdministratorBootstrapped, Interface::Admin) })?;
        let named = people(&tx, "WHERE id = ?1", [person])?.pop().ok_or(Error::NotFound)?;
        tx.commit()?;
        Ok(named)
    }

    pub fn verify_audit(&self) -> Result<Verification, Error> {
        audit::verify(&self.database)
    }

    pub fn export_audit(&self, out: &mut impl Write) -> Result<u64, Error> {
        audit::export(&self.database, out)
    }
}
