//! Opening the database and bringing it to the version of this code.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::Error;
use crate::value::Id;

/// The actions a project's history shows, as SQL: the query and its partial index are built from
/// this one list, without which a page would walk every event of the project. SQLite uses the
/// index only for that exact list: a new action takes a migration that makes the index again.
macro_rules! history_actions {
    () => {
        "('project_created', 'project_renamed', 'project_archived', 'project_reopened', 'role_granted', \
          'role_changed', 'role_removed', 'role_end_changed', 'role_ended', 'meeting_removed', \
          'group_role_granted', 'group_role_changed', 'group_role_removed', 'role_gained_by_group', \
          'role_changed_by_group', 'role_lost_by_group', 'template_taken')"
    };
}
pub(crate) use history_actions;

/// The index of a project's history, for the list as it is now. The last migration that says it counts.
macro_rules! history_index {
    () => {
        concat!("CREATE INDEX audit_event_history ON audit_event (project, seq) WHERE action IN ", history_actions!(), ";")
    };
}

pub(crate) const MIGRATIONS: &[&str] = &[
    concat!(include_str!("migrations/0001_first_slice.sql"), history_index!()),
    concat!(include_str!("migrations/0002_project_template.sql"), history_index!()),
    include_str!("migrations/0003_same_meeting.sql"),
];

/// The version the database is at. Read before anything is changed: a database of a newer version
/// is left as it is.
pub(crate) fn version(db: &Connection) -> Result<usize, Error> {
    version_among(db, MIGRATIONS.len())
}

fn version_among(db: &Connection, known: usize) -> Result<usize, Error> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    usize::try_from(version).ok().filter(|v| *v <= known).ok_or(Error::NewerDatabase)
}

pub(crate) fn connect(path: &Path) -> Result<Connection, Error> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_secs(5))?;
    Ok(db)
}

/// For a connection that must change nothing about the database it was given: exactly the version
/// of this code.
pub(crate) fn check_current(db: &Connection) -> Result<(), Error> {
    if version(db)? < MIGRATIONS.len() {
        return Err(Error::OlderDatabase);
    }
    Ok(())
}

/// A removal that was answered must survive a power cut: every commit reaches the disk. `fullfsync`
/// is what that takes on macOS, and does nothing elsewhere.
pub(crate) fn configure(db: &Connection) -> Result<(), Error> {
    let journal: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if journal != "wal" {
        return Err(Error::Corrupt("the database cannot use a write-ahead log"));
    }
    harden(db)
}

/// What every connection that writes is set to. Temporary data stays in memory: a read-only
/// container has no folder for it.
pub(crate) fn harden(db: &Connection) -> Result<(), Error> {
    db.execute_batch(
        "PRAGMA synchronous = FULL; PRAGMA fullfsync = ON; PRAGMA checkpoint_fullfsync = ON;
         PRAGMA foreign_keys = ON; PRAGMA trusted_schema = OFF; PRAGMA temp_store = MEMORY;
         PRAGMA secure_delete = ON;",
    )?;
    Ok(())
}

/// Applies what is missing, all or nothing.
pub(crate) fn migrate(db: &mut Connection) -> Result<(), Error> {
    apply(db, MIGRATIONS)
}

/// Where the database is among `migrations`: the ones of this code, unless a test gives others.
pub(crate) fn version_in(db: &Connection, migrations: &[&str]) -> Result<usize, Error> {
    version_among(db, migrations.len())
}

pub(crate) fn apply(db: &mut Connection, migrations: &[&str]) -> Result<(), Error> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let from = version_in(&tx, migrations)?;
    for (number, sql) in (1..).zip(migrations).skip(from) {
        tx.execute_batch(sql)?;
        if number == 1 {
            tx.execute("INSERT INTO server (one, server_id) VALUES (1, ?1)", [Id::random()?])?;
        }
        tx.pragma_update(None, "user_version", number)?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pattern for every later version: a database made as that version made it opens, and
    /// keeps what it held. Add the rows a new version's tables need here.
    #[test]
    fn a_database_of_each_earlier_version_is_brought_up_to_date() {
        for earlier in 1..=MIGRATIONS.len() {
            let mut db = Connection::open_in_memory().unwrap();
            apply(&mut db, &MIGRATIONS[..earlier]).unwrap();
            let id = Id::random().unwrap();
            db.execute("INSERT INTO person (id, issuer, subject, name) VALUES (?1, 'https://id.orbis.example', 'ada', 'Ada')", [id])
                .unwrap();
            let server: String = db.query_row("SELECT server_id FROM server", [], |r| r.get(0)).unwrap();

            migrate(&mut db).unwrap();

            assert_eq!(version(&db).unwrap(), MIGRATIONS.len());
            assert_eq!(db.query_row("SELECT id FROM person", [], |r| r.get::<_, Id>(0)).unwrap(), id);
            assert_eq!(db.query_row("SELECT server_id FROM server", [], |r| r.get::<_, String>(0)).unwrap(), server);
        }
    }
}
