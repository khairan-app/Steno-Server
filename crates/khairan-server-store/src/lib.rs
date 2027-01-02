//! Everything a Khairan company server keeps: the database, the shared files, the audit log, and
//! who may read a project. It knows nothing of HTTP.

mod access;
mod audit;
mod backup;
mod db;
mod directory;
mod erasure;
mod error;
mod export;
mod files;
mod groups;
mod journal;
mod lifecycle;
mod limits;
#[cfg(test)]
mod measure;
mod meetings;
mod members;
mod moving;
mod operator;
mod policy;
mod projects;
mod queue;
mod rights;
mod same_meeting;
mod sessions;
mod state;
#[cfg(test)]
mod tests;
mod tokens;
mod trace;
mod value;

use std::cell::{Cell, RefCell};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use rusqlite::{Connection, TransactionBehavior};

pub use access::{Access, PersonAccess, Reason};
pub use audit::{DEFAULT_RETENTION, Export, Interface, Kind, Verification};
pub use backup::{Damage, FileOf, check_backup, restore};
pub use directory::{DIRECTORY_WORD_LASTS, Due, Held, Word};
pub use erasure::SharedCount;
pub use error::Error;
pub use export::{Exported, ServedBy};
pub use groups::{AdminGroup, GroupRole};
pub use journal::{Cursor, Entry, LOG_PAGE, Log, LogEvent, Period, Wanted};
pub use limits::{Holding, Limit, StorageLimits};
pub use meetings::{CheckedMeeting, MANIFEST_ENTRIES, MANIFEST_PROJECTS, Meeting, MeetingFacts, Project, SAME_MEETING, Shared, Status};
pub use members::{AdminPerson, AdminProject, Event, Found, HISTORY_PAGE, History, Member, Named, OwnRole};
pub use operator::{Operator, Person};
pub use policy::{Creators, Rules};
pub use projects::{CheckedProject, SharedProject};
pub use rights::{Administration, Proof, Right, Role};
pub use same_meeting::{Link, Related};
pub use sessions::{Opened, SESSION_IDLE, SESSION_LIFETIME, Session};
pub use state::{Usage, is_read_only};
pub use tokens::{ACCESS_LIFETIME, Account, Actor, Device, MOST_SIGNED_IN, Refresh, SignIn, Tokens};
pub use trace::{OwnExport, SharedByMe, SharedCursor, SharedPage};
pub use value::{FileHash, Id, Time, cleaned, is_unclean};

use files::Files;

/// Whether this was built with what the tests need, which lets a file in that nothing checked. `khairan-server version`
/// says it, and the CI and the release refuse a program that does.
pub const TEST_HOOKS: bool = cfg!(feature = "test-hooks");

/// Under this much free space no file is taken, so that reads and their audit events go on. A
/// shared file is at most 32 MB and an event under 1 kB: 1 GiB leaves a large company reading for
/// weeks while the operator makes room, and holds the copy of the database an update makes.
const RESERVE: u64 = 1024 * 1024 * 1024;

/// The data directory of one server, held by one process. Every operation goes through one
/// connection, one at a time: writes are small, and nothing can change between a check and what it
/// allows.
#[derive(Debug)]
pub struct Store {
    db: Mutex<Connection>,
    /// Who has the connection next.
    queue: queue::Queue,
    database: PathBuf,
    files: Files,
    key: tokens::Key,
    sealer: directory::Key,
    server_id: Id,
    /// [`RESERVE`], unless a test sets another.
    reserve: u64,
    /// The operator's limits, none unless [`Store::limit_storage`] set some.
    limits: StorageLimits,
    update_copy: Option<PathBuf>,
    _lock: Taken,
}

impl Store {
    /// Opens the data directory, creating what is missing.
    pub fn open(dir: &Path) -> Result<Self, Error> {
        Self::open_with(dir, db::MIGRATIONS)
    }

    fn open_with(dir: &Path, migrations: &[&str]) -> Result<Self, Error> {
        match DirBuilder::new().mode(0o700).create(dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        if fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
            return Err(Error::UnsafeDirectory);
        }
        let lock = lock(dir)?;
        refuse_half_restored(dir)?;

        let path = dir.join("server.db");
        // SQLite gives its log files the mode of the database: create it first.
        private_file(&path)?;
        let mut db = db::connect(&path)?;
        let version = db::version_in(&db, migrations)?;
        let files = Files::open(dir.join("files"))?;
        // A new database named no file yet: these belong to one that is gone. They are not swept.
        if version == 0 && !files.is_empty()? {
            return Err(Error::Corrupt("there are shared files and no database"));
        }
        let key = tokens::Key::open(&dir.join("token.key"), version == 0)?;
        let sealer = directory::Key::open(&dir.join("directory.key"))?;
        db::configure(&db)?;
        let update_copy =
            if version > 0 && version < migrations.len() { Some(backup::keep_before_update(&db, dir, Time::now())?) } else { None };
        db::apply(&mut db, migrations)?;
        let server_id = db.query_row("SELECT server_id FROM server", [], |row| row.get(0))?;

        files.sweep(&Self::used_files(&db)?)?;
        File::open(dir)?.sync_all()?;
        Ok(Self {
            db: Mutex::new(db),
            queue: queue::Queue::default(),
            database: path,
            files,
            key,
            sealer,
            server_id,
            reserve: RESERVE,
            limits: StorageLimits::default(),
            update_copy,
            _lock: lock,
        })
    }

    /// How much free space is kept, in the place of [`RESERVE`]: a test has no disk to fill.
    #[cfg(feature = "test-hooks")]
    pub fn keep_free_for_tests(&mut self, bytes: u64) {
        self.reserve = bytes;
    }

    /// Made with the database, and never changed: an emptied server has another one.
    pub fn server_id(&self) -> Id {
        self.server_id
    }

    /// Looks without a transaction: nothing here takes the database's write lock. What is seen may
    /// change the moment this returns, so a write looks again inside its transaction. It waits its
    /// turn like a write: one connection serves both, and a flood of reads must not go first.
    fn read<T>(&self, work: impl FnOnce(&Connection) -> Result<T, Error>) -> Result<T, Error> {
        let _turn = self.queue.wait();
        work(&self.db.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The next piece of a download of the log, `None` at its end. It takes neither the lock nor
    /// the connection the server writes with.
    pub fn export_piece(&self, export: &mut Export) -> Result<Option<String>, Error> {
        audit::export_piece(&self.database, export)
    }

    /// Where the database was copied before this opening updated its schema, if it did.
    pub fn updated_from_copy(&self) -> Option<&Path> {
        self.update_copy.as_deref()
    }

    /// Removes the copy made before an update once it is thirty days old.
    pub fn drop_old_update_copy(&self, now: SystemTime) -> Result<bool, Error> {
        match self.database.parent() {
            Some(dir) => backup::drop_old_update_copy(dir, now),
            None => Ok(false),
        }
    }

    /// Refuses another file when it would eat into [`RESERVE`].
    fn room_for(&self, bytes: usize) -> Result<(), Error> {
        if self.free_bytes()? < self.reserve.saturating_add(bytes as u64) { Err(Error::NoRoom) } else { Ok(()) }
    }

    /// Runs `work` in one transaction: all of it is kept, or none. What `work` returns reaches the
    /// caller only once the commit is on disk. `work` must not call back into the store: there is
    /// one connection, and it would wait for itself.
    pub fn transaction<T>(&self, now: Time, work: impl FnOnce(&Tx<'_>) -> Result<T, Error>) -> Result<T, Error> {
        let _turn = self.queue.wait();
        // A panic while the lock was held rolled its transaction back: the connection is sound.
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        self.end_due_roles(&mut db, now)?;
        let inner = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let tx = Tx { db: inner, store: self, now, failed: Cell::new(false), events: Cell::new(0), files: RefCell::default() };
        let result = work(&tx);
        let (result, files) = tx.end(result);
        // Committed or rolled back: a file that was written or let go, and that nothing names, goes.
        // The outcome is decided: a failure here only leaves a file for the next start.
        for hash in files {
            let used = db.query_row(meetings::FILE_USED, [hash], |r| r.get(0));
            if matches!(used, Ok(false)) {
                self.files.remove(hash);
            }
        }
        result
    }

    /// Removes the roles whose end has passed, before anything asks who is in a project: this is the
    /// one place that looks at an end, so that no query can forget it. It commits on its own, whether
    /// or not what follows is allowed; if it cannot be written, nothing is answered.
    fn end_due_roles(&self, db: &mut Connection, now: Time) -> Result<(), Error> {
        if !db.query_row(rights::DUE, [now], |r| r.get::<_, bool>(0))? {
            return Ok(());
        }
        let inner = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let tx = Tx { db: inner, store: self, now, failed: Cell::new(false), events: Cell::new(0), files: RefCell::default() };
        let result = tx.end_roles();
        tx.end(result).0
    }

    /// Empties the log beside the database into it, so that nothing erased stays there. `false`
    /// when somebody was reading it.
    pub fn truncate_log(&self) -> Result<bool, Error> {
        let _turn = self.queue.wait();
        let db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        let busy: bool = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        Ok(!busy)
    }
}

/// One open transaction. It is only reached through [`Store::transaction`].
#[derive(Debug)]
pub struct Tx<'a> {
    db: rusqlite::Transaction<'a>,
    store: &'a Store,
    now: Time,
    failed: Cell<bool>,
    events: Cell<u32>,
    /// Files this transaction wrote or stopped naming, to look at when it ends.
    files: RefCell<Vec<FileHash>>,
}

impl Tx<'_> {
    /// How many events of the log this transaction wrote so far: what it costs the disk, and those who wait.
    pub fn events(&self) -> u32 {
        self.events.get()
    }

    /// Commits when `result` is a value, rolls back otherwise. Gives back the files to look at.
    fn end<T>(self, result: Result<T, Error>) -> (Result<T, Error>, Vec<FileHash>) {
        let result = result.and_then(|value| {
            // A change that failed half way is not kept, even if the work went on.
            if self.failed.get() {
                return Err(Error::Corrupt("a change failed inside this transaction"));
            }
            self.db.commit()?;
            Ok(value)
        });
        (result, self.files.into_inner())
    }

    /// Every change runs through here, so that one that failed is never committed in part.
    fn change<T>(&self, change: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        change().inspect_err(|_| self.failed.set(true))
    }
}

/// The data directory, for this process alone until it is dropped.
#[derive(Debug)]
struct Taken(File);

impl Drop for Taken {
    /// Closing the file is not enough: a program that another thread is starting has a copy of it
    /// until it runs, and the directory would stay taken for that instant.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Takes the data directory for this process, for as long as the answer is kept.
fn lock(dir: &Path) -> Result<Taken, Error> {
    let lock = private_file(&dir.join("lock"))?;
    lock.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => Error::InUse,
        fs::TryLockError::Error(e) => e.into(),
    })?;
    Ok(Taken(lock))
}

fn refuse_half_restored(dir: &Path) -> Result<(), Error> {
    if dir.join(backup::RESTORING).try_exists()? { Err(Error::HalfRestored) } else { Ok(()) }
}

fn private_file(path: &Path) -> Result<File, Error> {
    Ok(OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(path)?)
}
