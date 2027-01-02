//! Backing up, restoring and checking (docs/design.md, section 4).
//!
//! A backup is a folder: `server.db`, a snapshot SQLite makes itself, `files/`, `token.key`, and
//! `complete`, written last. It holds every shared meeting and no token nor the hash of one.
//! `token.key` is in it because a closed account must still be told apart after a restore, and it
//! signs nobody in: a refresh token is accepted only when its hash is the one the database holds.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params_from_iter};
use sha2::{Digest, Sha256};

use crate::audit::{self, Action, Record, Verification};
use crate::files::UNFINISHED;
use crate::value::Time;
use crate::{Error, FileHash, Id, Interface, Operator, db, same_meeting};

const COMPLETE: &str = "complete";
const DATABASE: &str = "server.db";
const KEY: &str = "token.key";
/// In a data directory while a restore writes it: what a cut one leaves is never served.
pub(crate) const RESTORING: &str = "restoring";

/// The tables a copy of the database leaves empty: what they hold opens a session, here or at the
/// identity provider. A test fails for
/// a table that is in neither list, so that a new one is looked at.
const CREDENTIALS: [&str; 3] = ["token", "session", "provider_token"];
#[cfg(test)]
const KEPT: [&str; 15] = [
    "server",
    "person",
    "device",
    "project",
    "project_grant",
    "directory_group",
    "group_member",
    "group_grant",
    "shared_meeting",
    "same_meeting",
    "project_template",
    "subscription",
    "policy",
    "audit_event",
    "audit_head",
];

/// The database as it was before the last update, in the data directory.
const BEFORE_UPDATE: &str = "server.db.before-update";
const BEFORE_UPDATE_PARTIAL: &str = "server.db.before-update.partial";
/// In the data directory: when the last backup ended, for the server to say. Nothing depends on it.
const LAST_BACKUP: &str = "last-backup";

/// The backup is made: a failure to note it does not undo that.
fn mark(data: &Path, now: Time) {
    let partial = data.join("last-backup.partial");
    // The directory is the server's and the backup may be root's: what is there is removed, never
    // written through, and the new file is made or nothing is.
    let _ = fs::remove_file(&partial);
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .and_then(|mut file| {
            file.write_all(now.millis().to_string().as_bytes())?;
            // The server reads it, whoever ran the backup. The directory lets nobody else in.
            file.set_permissions(fs::Permissions::from_mode(0o644))
        })
        .and_then(|()| fs::rename(&partial, data.join(LAST_BACKUP)));
    if written.is_err() {
        let _ = fs::remove_file(&partial);
    }
}

pub(crate) fn last(data: &Path) -> Option<Time> {
    fs::read_to_string(data.join(LAST_BACKUP)).ok()?.parse().ok().map(Time::from_millis)
}

/// How long it stays. It holds what was withdrawn since, so it does not stay for ever.
const BEFORE_UPDATE_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);

/// How long a file seen beside a running server has to be named by the database before it counts as
/// nobody's: a share writes its file just before it commits.
const SETTLE: Duration = Duration::from_secs(1);

/// How many times [`SETTLE`] is waited when the file was written lately: those of a whole project all have their
/// name before the database names the first.
const SETTLE_TIMES: u32 = 30;

/// How long one that is still being written is left alone beside a running server: those of a whole project are
/// all written before the first has its name.
const WRITING: Duration = Duration::from_secs(3600);

/// What names a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileOf {
    /// A shared meeting, by its entry.
    Entry(Id),
    /// The template of this project.
    Template(Id),
}

impl fmt::Display for FileOf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entry(id) => write!(f, "entry {id}"),
            Self::Template(id) => write!(f, "template of project {id}"),
        }
    }
}

impl FileOf {
    fn id(self) -> Id {
        match self {
            Self::Entry(id) | Self::Template(id) => id,
        }
    }

    /// The table of its row, the key it has there, and what a new version of it changes: first the file.
    fn stored(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Entry(_) => {
                ("shared_meeting", "id", "file_hash, exported_at, uploaded_at, transcript, started_at, ended_at, lasted_until, size")
            }
            Self::Template(_) => ("project_template", "project_id", "file_hash"),
        }
    }

    /// Takes it out of a copy, which follows the server.
    pub(crate) fn leave(self, copy: &Connection) -> Result<(), Error> {
        let (table, key, _) = self.stored();
        copy.execute(&format!("DELETE FROM {table} WHERE {key} = ?1"), [self.id()])?;
        Ok(())
    }
}

/// One thing `check` found. It names ids and numbers, never a title, a name or a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Damage {
    MissingFile {
        of: FileOf,
    },
    AlteredFile {
        of: FileOf,
    },
    /// The name is given only when it is one the server makes.
    UnusedFile {
        hash: Option<FileHash>,
    },
    Key,
    Database,
    Audit {
        at: i64,
    },
}

impl fmt::Display for Damage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingFile { of } => write!(f, "{of}: the file is missing"),
            Self::AlteredFile { of } => write!(f, "{of}: the file does not match its hash"),
            Self::UnusedFile { hash: Some(hash) } => write!(f, "file {hash}: nothing references it"),
            Self::UnusedFile { hash: None } => f.write_str("an unfinished or unknown file: nothing references it"),
            Self::Key => f.write_str("the token key is missing or damaged"),
            Self::Database => f.write_str("the database does not hold together"),
            Self::Audit { at } => write!(f, "the audit log does not verify: event {at} does not fit"),
        }
    }
}

/// A copy taken before an update has the tables of the version before.
fn has_table(db: &Connection, table: &str) -> Result<bool, Error> {
    Ok(db.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?.exists([table])?)
}

/// Takes out of a copy of the database everything that would open a session, and leaves no trace of
/// it in the file. The devices stay, signed out: they say whose an old token was.
pub(crate) fn sign_everyone_out(db: &Connection, now: Time) -> Result<(), Error> {
    for table in CREDENTIALS {
        if has_table(db, table)? {
            db.execute(&format!("DELETE FROM {table}"), [])?;
        }
    }
    db.execute("UPDATE device SET revoked_at = ?1 WHERE revoked_at IS NULL", [now])?;
    Ok(())
}

/// A consistent copy of the database at `to`, which must not exist: SQLite's own snapshot, never a
/// copy of the file. The connection to it keeps one file, without a log beside it, and overwrites
/// what it deletes.
pub(crate) fn snapshot(from: &Connection, to: &Path) -> Result<Connection, Error> {
    // SQLite writes into an empty file, so the copy is private before its first byte.
    create(to)?;
    let name = to.to_str().ok_or(Error::InvalidInput("a path that is not UTF-8"))?;
    from.execute("VACUUM INTO ?1", [name])?;
    let copy = db::connect(to)?;
    let journal: String = copy.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
    if journal != "delete" {
        return Err(Error::Corrupt("the copy of the database cannot be changed"));
    }
    db::harden(&copy)?;
    Ok(copy)
}

/// Keeps a copy of the database before it is changed to a newer schema, over the one of the update
/// before. Signed out like a backup: put back, it brings nobody back with an old token.
pub(crate) fn keep_before_update(db: &Connection, data: &Path, now: Time) -> Result<PathBuf, Error> {
    let (copy_path, partial) = (data.join(BEFORE_UPDATE), data.join(BEFORE_UPDATE_PARTIAL));
    for stale in [&partial, &copy_path] {
        remove_if_there(stale)?;
    }
    let copy = snapshot(db, &partial)?;
    sign_everyone_out(&copy, now)?;
    copy.close().map_err(|(_, e)| e)?;
    fs::rename(&partial, &copy_path)?;
    sync_directory(data)?;
    Ok(copy_path)
}

fn remove_if_there(path: &Path) -> Result<bool, Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Removes the copy made before an update once it is old enough, and says whether it did.
pub(crate) fn drop_old_update_copy(data: &Path, now: SystemTime) -> Result<bool, Error> {
    // What a crash left of a copy that was being made.
    remove_if_there(&data.join(BEFORE_UPDATE_PARTIAL))?;
    let path = data.join(BEFORE_UPDATE);
    let made = match fs::metadata(&path) {
        Ok(metadata) => metadata.modified()?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    // A clock that went back keeps the copy.
    if now.duration_since(made).is_ok_and(|age| age > BEFORE_UPDATE_KEPT) { remove_if_there(&path) } else { Ok(false) }
}

/// A new private file.
pub(crate) fn create(path: &Path) -> Result<File, Error> {
    Ok(OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?)
}

pub(crate) fn new_folder(path: &Path) -> Result<(), Error> {
    DirBuilder::new().mode(0o700).create(path).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => Error::Exists,
        _ => e.into(),
    })
}

pub(crate) fn sync_directory(path: &Path) -> Result<(), Error> {
    Ok(File::open(path)?.sync_all()?)
}

/// The file, only when it is a plain one: a pipe in its place would hold the command for ever.
fn open_plain(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    File::open(path)
}

enum Copied {
    Whole,
    Missing,
    Altered,
}

/// Reads the file named `hash` in `from`, writing it to the new file `to` when there is one, and
/// says whether its bytes are those of its name.
fn copy_file(from: &Path, hash: FileHash, to: Option<&Path>) -> Result<Copied, Error> {
    let mut source = match open_plain(&from.join(hash.to_string())) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Copied::Missing),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(Copied::Altered),
        Err(e) => return Err(e.into()),
    };
    let mut target = match to {
        Some(path) => Some(create(path)?),
        None => None,
    };
    let (mut digest, mut piece) = (Sha256::new(), vec![0; 64 * 1024]);
    loop {
        let read = source.read(&mut piece)?;
        if read == 0 {
            break;
        }
        digest.update(&piece[..read]);
        if let Some(target) = &mut target {
            target.write_all(&piece[..read])?;
        }
    }
    if let Some(target) = target {
        target.sync_all()?;
    }
    Ok(if FileHash::from_digest(digest.finalize().into()) == hash { Copied::Whole } else { Copied::Altered })
}

/// Every file the database names, with what names it: the meetings, then the templates.
fn named(db: &Connection) -> Result<Vec<(FileOf, FileHash)>, Error> {
    let mut all = db
        .prepare("SELECT id, file_hash FROM shared_meeting ORDER BY id")?
        .query_map([], |r| Ok((FileOf::Entry(r.get(0)?), r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    if has_table(db, "project_template")? {
        let mut templates = db.prepare("SELECT project_id, file_hash FROM project_template ORDER BY project_id")?;
        for template in templates.query_map([], |r| Ok((FileOf::Template(r.get(0)?), r.get(1)?)))? {
            all.push(template?);
        }
    }
    Ok(all)
}

fn key(path: &Path) -> Result<Option<[u8; 32]>, Error> {
    let mut bytes = Vec::new();
    match open_plain(path) {
        Ok(file) => file.take(33).read_to_end(&mut bytes)?,
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    Ok(bytes.try_into().ok())
}

/// Copies a file that the snapshot names, to where `to` says for its hash, or nowhere when it says it
/// is there already. A meeting may have been withdrawn or replaced since the snapshot, a template too:
/// the live database says so, and the copy follows it. A file that is missing while something still
/// names it is a damage. Gives the hash of the version now in the copy, `None` when nothing is left.
pub(crate) fn copy_named(
    live: &Connection,
    copy: &Connection,
    from: &Path,
    (of, mut hash): (FileOf, FileHash),
    to: impl Fn(FileHash) -> Option<PathBuf>,
) -> Result<Option<FileHash>, Error> {
    while let Some(target) = to(hash) {
        match copy_file(from, hash, Some(&target))? {
            Copied::Whole => break,
            Copied::Altered => return Err(Error::Damaged(vec![Damage::AlteredFile { of }])),
            Copied::Missing => match follow(live, copy, of)? {
                None => return Ok(None),
                // Replaced since the snapshot: the copy has the row, and takes its file next.
                Some(now) if now != hash => hash = now,
                Some(_) => return Err(Error::Damaged(vec![Damage::MissingFile { of }])),
            },
        }
    }
    Ok(Some(hash))
}

/// Copies the files the snapshot names, one for each hash.
fn copy_files(live: &Connection, copy: &Connection, from: &Path, to: &Path) -> Result<(), Error> {
    let mut done = HashSet::new();
    for one in named(copy)? {
        let new = |hash: FileHash| (!done.contains(&hash)).then(|| to.join(hash.to_string()));
        if let Some(hash) = copy_named(live, copy, from, one, new)? {
            done.insert(hash);
        }
    }
    Ok(())
}

/// What names a file as the server has it now: the file, and every column that changes with it. Read in one
/// statement, so that they are of the same version.
pub(crate) fn live_row(live: &Connection, of: FileOf) -> Result<Option<(FileHash, Vec<Value>)>, Error> {
    let (table, key, version) = of.stored();
    let mut row = live.prepare(&format!("SELECT {version} FROM {table} WHERE {key} = ?1"))?;
    let columns = row.column_count();
    Ok(row.query_row([of.id()], |r| Ok((r.get(0)?, (0..columns).map(|n| r.get(n)).collect::<Result<_, _>>()?))).optional()?)
}

/// Whether it still has this file, in a database that may be of an earlier version.
fn still_named(db: &Connection, of: FileOf, hash: FileHash) -> Result<bool, Error> {
    let (table, key, _) = of.stored();
    Ok(db.prepare(&format!("SELECT 1 FROM {table} WHERE {key} = ?1 AND file_hash = ?2"))?.exists((of.id(), hash))?)
}

/// Brings a copy to what the server has now of what names a file: its version and, for a meeting, its links, or takes
/// it out. Gives its file.
pub(crate) fn follow(live: &Connection, copy: &Connection, of: FileOf) -> Result<Option<FileHash>, Error> {
    // One view of the server, so that the links are those of the version.
    let live = live.unchecked_transaction()?;
    let Some((hash, values)) = live_row(&live, of)? else {
        of.leave(copy)?;
        return Ok(None);
    };
    let (table, key, version) = of.stored();
    let places = vec!["?"; values.len()].join(", ");
    let values = values.into_iter().chain([Value::Text(of.id().to_string())]);
    let copy = copy.unchecked_transaction()?;
    copy.execute(&format!("UPDATE {table} SET ({version}) = ({places}) WHERE {key} = ?"), params_from_iter(values))?;
    if let FileOf::Entry(entry) = of {
        same_meeting::follow(&live, &copy, entry)?;
    }
    copy.commit()?;
    Ok(Some(hash))
}

impl Operator {
    /// Writes a backup into `to`, a folder that does not exist yet, while the server runs or not. The
    /// log gets its event first, so that the copy holds it: without it there is no backup (G7). No
    /// lock is held while it lasts. A backup that fails is removed, and its event stays; one that a crash cut has no
    /// `complete` file, and nothing takes it for a backup.
    pub fn backup(&self, now: Time, to: &Path) -> Result<(), Error> {
        self.backup_with(now, to, || {})
    }

    /// `between` runs after the snapshot and before the files: what a running server does meanwhile.
    pub(crate) fn backup_with(&self, now: Time, to: &Path, between: impl FnOnce()) -> Result<(), Error> {
        let data = self.directory();
        let (to, parent) = outside(data, to)?;
        let mut live = self.connect()?;
        new_folder(&to)?;
        let written = audit::append_alone(&mut live, now, Action::BackupMade).and_then(|()| write_backup(&live, data, now, &to, between));
        if written.is_err() {
            // Made by this call, a moment ago: nothing of anyone else is in it.
            let _ = fs::remove_dir_all(&to);
        }
        written?;
        sync_directory(&parent)?;
        mark(data, now);
        Ok(())
    }

    /// What is damaged in the data directory, while the server runs or not. It changes nothing.
    pub fn check(&self) -> Result<Vec<Damage>, Error> {
        inspect(self.directory(), Some(SETTLE))
    }
}

/// Where a copy of what the server keeps may be written: outside the data directory. Gives the
/// folder to make and the one it is made in.
pub(crate) fn outside(data: &Path, to: &Path) -> Result<(PathBuf, PathBuf), Error> {
    // Absolute, so that SQLite cannot read a folder's name as anything but a path.
    let to = std::path::absolute(to)?;
    let parent = to.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_owned();
    if fs::canonicalize(&parent)?.starts_with(fs::canonicalize(data)?) {
        return Err(Error::InsideDataDirectory);
    }
    Ok((to, parent))
}

fn write_backup(live: &Connection, data: &Path, now: Time, to: &Path, between: impl FnOnce()) -> Result<(), Error> {
    let files = to.join("files");
    new_folder(&files)?;
    let partial = to.join("server.db.partial");
    let copy = snapshot(live, &partial)?;
    sign_everyone_out(&copy, now)?;
    between();
    copy_files(live, &copy, &data.join("files"), &files)?;
    copy.close().map_err(|(_, e)| e)?;

    let key = key(&data.join(KEY))?.ok_or(Error::MissingKey)?;
    let mut out = create(&to.join(KEY))?;
    out.write_all(&key)?;
    out.sync_all()?;
    fs::rename(&partial, to.join(DATABASE))?;
    sync_directory(&files)?;
    sync_directory(to)?;

    // Last: what says that all the rest is there.
    let mut marker = create(&to.join(COMPLETE))?;
    write!(marker, "khairan-backup 1\n{}\n", now.millis())?;
    marker.sync_all()?;
    sync_directory(to)
}

/// When the backup in this folder was made.
fn made_at(folder: &Path) -> Result<Time, Error> {
    let mut text = String::new();
    open_plain(&folder.join(COMPLETE)).and_then(|file| file.take(64).read_to_string(&mut text)).map_err(|_unreadable| Error::NotABackup)?;
    let millis = text.strip_prefix("khairan-backup 1\n").and_then(|rest| rest.strip_suffix('\n')?.parse().ok());
    Ok(Time::from_millis(millis.ok_or(Error::NotABackup)?))
}

/// A database that is only read: of the data directory, or of a backup.
fn read_only(path: &Path) -> Result<Connection, Error> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA temp_store = MEMORY")?;
    Ok(db)
}

/// Whether the database and the files SQLite looks for beside it are plain files, or are not there.
/// A pipe would hold the command for ever, a link would have it read what is not in the folder.
fn plain_database(dir: &Path) -> io::Result<bool> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        match fs::symlink_metadata(dir.join(format!("{DATABASE}{suffix}"))) {
            Ok(metadata) if !metadata.is_file() => return Ok(false),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(true)
}

/// Whether this file was written so lately that the share it is of may not have ended.
fn written_lately(path: &Path) -> bool {
    let written = fs::symlink_metadata(path).and_then(|metadata| metadata.modified());
    // A date in the future is a clock that went back.
    written.is_ok_and(|at| at.elapsed().map_or(true, |age| age < WRITING))
}

/// Whether the server may still be writing this file beside, before it gives it its name.
fn being_written(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(UNFINISHED)) && written_lately(path)
}

/// What is damaged in a data directory or a backup, which have the same layout. `running` is for a
/// directory a server may be writing: how long to wait before a finding is believed.
fn inspect(dir: &Path, running: Option<Duration>) -> Result<Vec<Damage>, Error> {
    // A backup may come from anyone, and SQLite opens what it finds. Before it does.
    if running.is_none() && !plain_database(dir)? {
        return Ok(vec![Damage::Database]);
    }
    let db = read_only(&dir.join(DATABASE))?;
    // A newer schema says nothing about what this version may look for.
    db::version(&db)?;
    let mut damage = Vec::new();
    let sound: String = db.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    let dangling = db.prepare("PRAGMA foreign_key_check")?.exists([])?;
    if sound != "ok" || dangling {
        damage.push(Damage::Database);
    }

    let files = dir.join("files");
    let mut read = HashMap::new();
    for (of, hash) in named(&db)? {
        let found = match read.get(&hash) {
            Some(found) => found,
            None => read.entry(hash).or_insert(copy_file(&files, hash, None)?),
        };
        match found {
            Copied::Whole => {}
            Copied::Altered => damage.push(Damage::AlteredFile { of }),
            // Withdrawn or replaced since it was listed: the server removed the file.
            Copied::Missing if !still_named(&db, of, hash)? => {}
            Copied::Missing => damage.push(Damage::MissingFile { of }),
        }
    }

    let unused = |names: Vec<PathBuf>| -> Result<Vec<PathBuf>, Error> {
        let used: HashSet<String> = named(&db)?.into_iter().map(|(_, hash)| hash.to_string()).collect();
        Ok(names.into_iter().filter(|p| !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| used.contains(n))).collect())
    };
    let listed = fs::read_dir(&files)?.map(|e| e.map(|e| e.path())).collect::<Result<Vec<_>, _>>()?;
    let mut nobody = unused(listed)?;
    if let Some(settle) = running {
        for _ in 0..SETTLE_TIMES {
            if nobody.is_empty() {
                break;
            }
            std::thread::sleep(settle);
            nobody = unused(nobody)?;
            nobody.retain(|path| path.exists() && !being_written(path));
            if !nobody.iter().any(|path| written_lately(path)) {
                break;
            }
        }
    }
    nobody.sort();
    damage.extend(nobody.iter().map(|p| Damage::UnusedFile { hash: p.file_name().and_then(|n| n.to_str()).and_then(FileHash::parse) }));

    if key(&dir.join(KEY))?.is_none() {
        damage.push(Damage::Key);
    }
    if let Verification::Broken { at } = audit::verify(&dir.join(DATABASE))? {
        damage.push(Damage::Audit { at });
    }
    Ok(damage)
}

/// What is damaged in a backup. A folder that was never finished is not one.
pub fn check_backup(folder: &Path) -> Result<Vec<Damage>, Error> {
    made_at(folder)?;
    inspect(folder, None)
}

/// Fills `data`, a directory that holds nothing and that no server has, from the backup in `from`,
/// and gives when the backup was made. Everything is checked before anything is written. Every
/// device is signed out, and the audit log says that this was restored.
pub fn restore(now: Time, from: &Path, data: &Path) -> Result<Time, Error> {
    if fs::metadata(data)?.permissions().mode() & 0o077 != 0 {
        return Err(Error::UnsafeDirectory);
    }
    let _lock = crate::lock(data)?;
    for entry in fs::read_dir(data)? {
        if entry?.file_name() != "lock" {
            return Err(Error::NotEmpty);
        }
    }
    let made = made_at(from)?;
    let damage = inspect(from, None)?;
    if !damage.is_empty() {
        return Err(Error::Damaged(damage));
    }
    let written = write_restored(now, made, from, data);
    if written.is_err() {
        // The directory held nothing: all of this is from this call. The marker goes last.
        let _ = fs::remove_dir_all(data.join("files"));
        for name in [KEY, "server.db.partial", "server.db.partial-journal", DATABASE, RESTORING] {
            let _ = fs::remove_file(data.join(name));
        }
    }
    written.map(|()| made)
}

fn write_restored(now: Time, made: Time, from: &Path, data: &Path) -> Result<(), Error> {
    create(&data.join(RESTORING))?.sync_all()?;
    sync_directory(data)?;

    let files = data.join("files");
    new_folder(&files)?;
    let partial = data.join("server.db.partial");
    let mut db = snapshot(&read_only(&from.join(DATABASE))?, &partial)?;
    db::migrate(&mut db)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    sign_everyone_out(&tx, now)?;
    audit::append(&tx, now, &Record { backup_at: Some(made), ..Record::new(Action::Restored, Interface::Admin) })?;
    tx.commit()?;
    let mut copied = HashSet::new();
    for (of, hash) in named(&db)? {
        if copied.insert(hash) {
            // Checked again as it is read: the folder may have changed since it was checked.
            match copy_file(&from.join("files"), hash, Some(&files.join(hash.to_string())))? {
                Copied::Whole => {}
                Copied::Missing => return Err(Error::Damaged(vec![Damage::MissingFile { of }])),
                Copied::Altered => return Err(Error::Damaged(vec![Damage::AlteredFile { of }])),
            }
        }
    }
    db.close().map_err(|(_, e)| e)?;
    let key = key(&from.join(KEY))?.ok_or(Error::MissingKey)?;
    let mut out = create(&data.join(KEY))?;
    out.write_all(&key)?;
    out.sync_all()?;
    sync_directory(&files)?;
    fs::rename(&partial, data.join(DATABASE))?;
    sync_directory(data)?;
    fs::remove_file(data.join(RESTORING))?;
    sync_directory(data)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{CheckedMeeting, MeetingFacts, Right, SignIn, Store};

    pub(crate) struct Server {
        pub(crate) root: PathBuf,
        pub(crate) store: Store,
        pub(crate) ada: crate::Actor,
        pub(crate) project: Id,
    }

    impl Server {
        pub(crate) fn new() -> Self {
            let root = std::env::temp_dir().join(format!("khairan-backup-test-{}", Id::random().unwrap()));
            fs::create_dir(&root).unwrap();
            let store = Store::open(&root.join("data")).unwrap();
            let who = SignIn {
                issuer: "https://id.orbis.example",
                subject: "ada",
                name: "Ada",
                email: None,
                device_name: "Khairan",
                administrator_by_group: None,
                project_creator: false,
                groups: &[],
            };
            let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
            let ada = store.authenticate(Time::now(), &tokens.access_token).unwrap();
            let project = store.transaction(Time::now(), |tx| Ok(tx.create_project(&ada, "Tamarin API")?.project())).unwrap();
            Self { root, store, ada, project }
        }

        pub(crate) fn share(&self, share_id: Id, exported_at: i64, text: &str) -> Id {
            self.share_of(share_id, exported_at, text, None)
        }

        /// Two meetings of the same hour, which are linked.
        pub(crate) fn linked(&self) -> [Id; 2] {
            ["one recording", "the other recording"].map(|text| self.share_of(Id::random().unwrap(), 1, text, Some(3_600_000)))
        }

        /// From the start of time, for so many milliseconds.
        pub(crate) fn share_of(&self, share_id: Id, exported_at: i64, text: &str, lasted: Option<i64>) -> Id {
            self.share_in(self.project, share_id, exported_at, text, lasted)
        }

        pub(crate) fn share_in(&self, project: Id, share_id: Id, exported_at: i64, text: &str, lasted: Option<i64>) -> Id {
            let until = lasted.map(Time::from_millis);
            let facts = MeetingFacts {
                share_id,
                exported_at: Time::from_millis(exported_at),
                transcript: false,
                started_at: lasted.map(|_| Time::from_millis(0)),
                ended_at: until,
                lasted_until: until,
            };
            let file = CheckedMeeting::for_tests(facts, text.as_bytes().to_vec());
            self.store.transaction(Time::now(), |tx| Ok(tx.authorize(&self.ada, project, Right::Contribute)?.share(&file)?.id)).unwrap()
        }

        /// Shares a project file without a meeting, for its template.
        pub(crate) fn give_template(&self, text: &str) {
            let file = crate::CheckedProject::for_tests(text.as_bytes().to_vec(), Vec::new());
            assert!(self.store.share_project(Time::now, &self.ada, self.project, &file).unwrap().template_taken);
        }

        pub(crate) fn delete_project(&self) {
            self.store.transaction(Time::now(), |tx| tx.authorize(&self.ada, self.project, Right::Manage)?.delete()).unwrap();
        }

        fn back_up(&self, between: impl FnOnce()) -> Result<PathBuf, Error> {
            let to = self.root.join("backup");
            Operator::open(&self.root.join("data"))?.backup_with(Time::now(), &to, between)?;
            Ok(to)
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_meeting_withdrawn_between_the_snapshot_and_the_files_leaves_the_copy() {
        let server = Server::new();
        let gone = server.share(Id::random().unwrap(), 1, "to be withdrawn");
        let kept = server.share(Id::random().unwrap(), 1, "kept");
        let folder = server
            .back_up(|| {
                server.store.transaction(Time::now(), |tx| tx.authorize_entry(&server.ada, gone, Right::Read)?.withdraw(gone)).unwrap();
            })
            .unwrap();
        let listed: Vec<_> = named(&read_only(&folder.join(DATABASE)).unwrap()).unwrap().into_iter().map(|(of, _)| of).collect();
        assert_eq!(listed, [FileOf::Entry(kept)]);
        assert_eq!(check_backup(&folder).unwrap(), []);
        // Its metadata is not left in the file either.
        let bytes = fs::read(folder.join(DATABASE)).unwrap();
        let hash = FileHash::of(b"to be withdrawn").to_string();
        assert!(!bytes.windows(hash.len()).any(|w| w == hash.as_bytes()));
    }

    /// Nothing of the one withdrawn stays behind the other (#47).
    #[test]
    fn a_link_to_a_meeting_withdrawn_meanwhile_leaves_the_copy() {
        let server = Server::new();
        let [gone, kept] = server.linked();
        let links = |folder: &Path| -> i64 {
            read_only(&folder.join(DATABASE)).unwrap().query_row("SELECT count(*) FROM same_meeting", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(links(&server.root.join("data")), 1);
        let folder = server
            .back_up(|| {
                server.store.transaction(Time::now(), |tx| tx.authorize_entry(&server.ada, gone, Right::Read)?.withdraw(gone)).unwrap();
            })
            .unwrap();
        assert_eq!((links(&folder), check_backup(&folder).unwrap()), (0, vec![]));
        let rows: Vec<_> = named(&read_only(&folder.join(DATABASE)).unwrap()).unwrap().into_iter().map(|(of, _)| of).collect();
        assert_eq!(rows, [FileOf::Entry(kept)]);
    }

    /// Of a meeting that changed meanwhile: a link that no longer holds is not in the copy, one that was made is,
    /// unless the other meeting came after the snapshot (#47).
    #[test]
    fn the_links_of_a_meeting_updated_meanwhile_are_those_of_the_version_copied() {
        let server = Server::new();
        let links = |folder: &Path| -> Vec<(Id, Id, String)> {
            let db = read_only(&folder.join(DATABASE)).unwrap();
            let mut rows = db.prepare("SELECT one, other, state FROM same_meeting ORDER BY one, other").unwrap();
            rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap()
        };
        let row = |a: Id, b: Id, state: &str| (a.min(b), a.max(b), state.to_owned());
        let sorted = |mut rows: Vec<_>| {
            rows.sort();
            rows
        };
        // An hour, or no time at all.
        let (hour, none) = (Some(3_600_000), Some(0));
        let [leaves, comes] = [(); 2].map(|()| Id::random().unwrap());
        let stays = server.share_of(Id::random().unwrap(), 1, "stays", hour);
        let (left, came) = (server.share_of(leaves, 1, "leaves", hour), server.share_of(comes, 1, "comes", none));
        let told = server.share_of(Id::random().unwrap(), 1, "told apart", hour);
        server
            .store
            .transaction(Time::now(), |tx| {
                tx.authorize_entry(&server.ada, left, Right::Read)?.not_same(left, told)?;
                tx.authorize_entry(&server.ada, stays, Right::Read)?.not_same(stays, told)
            })
            .unwrap();
        let apart = [row(left, told, "undone"), row(stays, told, "undone")];
        let with = |link| sorted(apart.iter().cloned().chain([link]).collect());
        assert_eq!(links(&server.root.join("data")), with(row(left, stays, "automatic")));
        let folder = server
            .back_up(|| {
                server.share_of(leaves, 2, "has left", none);
                server.share_of(comes, 2, "has come", hour);
                server.share_of(Id::random().unwrap(), 1, "after the snapshot", hour);
            })
            .unwrap();
        // Told apart from nobody: the server linked it to both.
        let expected = sorted(apart.iter().cloned().chain([row(came, stays, "automatic"), row(came, told, "automatic")]).collect());
        assert_eq!((links(&folder), check_backup(&folder).unwrap()), (expected, vec![]));
    }

    /// Two meetings that changed together, one before its turn and the other after: the copy has one version of each,
    /// and a link only when it holds for these two (#47).
    #[test]
    fn a_link_that_does_not_hold_for_the_versions_copied_is_not_in_the_copy() {
        let server = Server::new();
        let ids = [(); 2].map(|()| Id::random().unwrap());
        let [first, second] = ids.map(|share_id| server.share_of(share_id, 1, &share_id.to_string(), Some(0)));
        let live = Operator::open(&server.root.join("data")).unwrap().connect().unwrap();
        let copy = snapshot(&live, &server.root.join("copy.db")).unwrap();
        for share_id in ids {
            server.share_of(share_id, 2, &format!("{share_id} again"), Some(3_600_000));
        }
        let links = || copy.query_row("SELECT count(*) FROM same_meeting", [], |r| r.get::<_, i64>(0)).unwrap();
        follow(&live, &copy, FileOf::Entry(second)).unwrap();
        assert_eq!(links(), 0, "the copy has the first as it was, of no length");
        follow(&live, &copy, FileOf::Entry(first)).unwrap();
        assert_eq!(links(), 1);
    }

    #[test]
    fn a_template_replaced_or_gone_between_the_snapshot_and_the_files_is_as_it_is_now() {
        for deleted in [false, true] {
            let server = Server::new();
            server.give_template("the first context");
            let folder =
                server.back_up(|| if deleted { server.delete_project() } else { server.give_template("the second context") }).unwrap();
            let found = named(&read_only(&folder.join(DATABASE)).unwrap()).unwrap();
            let second = (FileOf::Template(server.project), FileHash::of(b"the second context"));
            assert_eq!(found, if deleted { vec![] } else { vec![second] });
            assert_eq!(check_backup(&folder).unwrap(), []);
        }
    }

    /// Beside a running server, the files of a project that are being written are no damage; what an hour left
    /// there is, and so is any in a backup, which nobody writes.
    #[test]
    fn a_file_being_written_is_no_damage_beside_a_running_server() {
        let server = Server::new();
        let files = server.root.join("data").join("files");
        let unfinished = files.join(format!("{UNFINISHED}0123"));
        fs::write(&unfinished, b"half a meeting").unwrap();
        assert_eq!(inspect(&server.root.join("data"), Some(Duration::ZERO)).unwrap(), []);
        assert_eq!(inspect(&server.root.join("data"), None).unwrap(), [Damage::UnusedFile { hash: None }]);
        let old = SystemTime::now() - WRITING - Duration::from_secs(1);
        File::options().write(true).open(&unfinished).unwrap().set_modified(old).unwrap();
        assert_eq!(inspect(&server.root.join("data"), Some(Duration::ZERO)).unwrap(), [Damage::UnusedFile { hash: None }]);
    }

    /// The files of a project all have their name before the database names the first, and that can take longer
    /// than one wait.
    #[test]
    fn a_file_the_database_is_about_to_name_is_no_damage_beside_a_running_server() {
        let server = Server::new();
        let named_later = FileHash::of(b"minutes");
        let path = server.root.join("data").join("files").join(named_later.to_string());
        fs::write(&path, b"minutes").unwrap();
        let settle = Duration::from_millis(100);
        let found = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(settle * 4);
                server.share(Id::random().unwrap(), 1, "minutes");
            });
            inspect(&server.root.join("data"), Some(settle)).unwrap()
        });
        assert_eq!(found, []);

        // One that nothing ever names is said, at once when it is old.
        let lost = server.root.join("data").join("files").join(FileHash::of(b"lost").to_string());
        fs::write(&lost, b"lost").unwrap();
        let said = [Damage::UnusedFile { hash: Some(FileHash::of(b"lost")) }];
        assert_eq!(inspect(&server.root.join("data"), Some(Duration::ZERO)).unwrap(), said);
        File::options().write(true).open(&lost).unwrap().set_modified(SystemTime::now() - WRITING * 2).unwrap();
        let start = std::time::Instant::now();
        assert_eq!(inspect(&server.root.join("data"), Some(settle)).unwrap(), said);
        assert!(start.elapsed() < settle * 10, "{:?}", start.elapsed());
    }

    #[test]
    fn a_meeting_updated_between_the_snapshot_and_the_files_is_copied_as_it_is_now() {
        let server = Server::new();
        let share_id = Id::random().unwrap();
        let entry = server.share(share_id, 1, "first");
        let folder = server
            .back_up(|| {
                server.share(share_id, 2, "second");
            })
            .unwrap();
        let copy = read_only(&folder.join(DATABASE)).unwrap();
        let (hash, columns) = live_row(&copy, FileOf::Entry(entry)).unwrap().unwrap();
        // Its size too: the limits count it once the backup is restored.
        assert_eq!((hash, columns.last()), (FileHash::of(b"second"), Some(&Value::Integer(6))));
        assert_eq!(check_backup(&folder).unwrap(), []);
    }

    #[test]
    fn each_table_is_either_kept_or_emptied() {
        let server = Server::new();
        let db = read_only(&server.root.join("data").join(DATABASE)).unwrap();
        let mut tables: Vec<String> = db
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        tables.sort();
        let mut known: Vec<&str> = KEPT.iter().chain(&CREDENTIALS).copied().collect();
        known.sort_unstable();
        assert_eq!(tables, known);
    }
}
