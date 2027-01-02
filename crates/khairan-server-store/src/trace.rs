//! A person's own part (#117): what the log says of them, and who received what they shared. Each
//! method takes the person's own [`Actor`] and nobody else's name: there is no other way to ask.
//!
//! Names are those the person may read now (journal.rs). Reading it writes no event, and **nothing
//! here counts, nor says who did not receive a meeting** (#125).

use rusqlite::{OptionalExtension, Row, params};

use crate::audit::reader;
use crate::journal::{Cursor, Log, LogEvent, Through, Wanted, about, name, newest, project_name};
use crate::members::Named;
use crate::rights::{DUE, signed_in};
use crate::value::Time;
use crate::{Actor, Error, Id, LOG_PAGE, Store, Tx};

/// How many events one piece of a download holds.
const PIECE: usize = 500;

/// One meeting the person shared and that is on the server: ids and dates, never a title.
#[derive(Debug)]
pub struct SharedByMe {
    pub id: Id,
    /// Its name is empty once the person is no member of it.
    pub project: Named,
    pub started_at: Option<Time>,
    pub ended_at: Option<Time>,
    /// When the file the server holds was sent.
    pub sent_at: Time,
}

/// Where a page of shared meetings ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedCursor {
    pub project: Id,
    pub sent_at: Time,
    pub entry: Id,
}

#[derive(Debug)]
pub struct SharedPage {
    /// Those of a project together, the most recently sent first.
    pub meetings: Vec<SharedByMe>,
    pub next: Option<SharedCursor>,
}

/// A download of one's own part that was allowed: what it still has to send. Only
/// [`Tx::own_export`] makes one.
#[derive(Debug)]
pub struct OwnExport {
    actor: Actor,
    before: Option<Cursor>,
    /// Where the chain started when the download did: retention moving it means events are gone.
    start: i64,
    whole: bool,
}

fn own(person: Id) -> [Through; 2] {
    [Through::Actor(person), Through::Person(person)]
}

/// The first page has no cursor: everything comes before this one. The parameters are the person,
/// the cursor's three and the number of rows.
const SHARED: &str = "SELECT id, project_id, started_at, ended_at, uploaded_at FROM shared_meeting INDEXED BY shared_meeting_sharer
    WHERE shared_by = ?1 AND (project_id, uploaded_at, id) < (?2, ?3, ?4)
    ORDER BY project_id DESC, uploaded_at DESC, id DESC LIMIT ?5";

/// A row of [`SHARED`]'s columns. The project's name is for the caller to put.
fn shared_row(r: &Row<'_>) -> rusqlite::Result<SharedByMe> {
    Ok(SharedByMe {
        id: r.get(0)?,
        project: Named { id: r.get(1)?, name: Some(String::new()) },
        started_at: r.get(2)?,
        ended_at: r.get(3)?,
        sent_at: r.get(4)?,
    })
}

impl Tx<'_> {
    /// What the log says the person did and what it says about them, the most recent first.
    pub fn own_log(&self, actor: &Actor, before: Option<Cursor>) -> Result<Log, Error> {
        self.check_actor(actor)?;
        let mut log = newest(&self.db, &own(actor.person), &Wanted { before, ..Wanted::default() }, LOG_PAGE)?;
        name(&self.db, &mut log.events, Some(actor.person))?;
        Ok(log)
    }

    /// The meetings the person shared that are on the server, whether or not they are still a member
    /// of their projects.
    pub fn shared_by_me(&self, actor: &Actor, before: Option<SharedCursor>) -> Result<SharedPage, Error> {
        self.check_actor(actor)?;
        // Ids are hexadecimal digits and hyphens: all come before "g".
        let (project, sent_at, entry) = match before {
            Some(before) => (before.project.to_string(), before.sent_at.millis(), before.entry.to_string()),
            None => ("g".to_owned(), 0, String::new()),
        };
        let page = LOG_PAGE;
        let mut meetings: Vec<SharedByMe> = self
            .db
            .prepare(SHARED)?
            .query_map(params![actor.person, project, sent_at, entry, i64::try_from(page + 1).unwrap_or(i64::MAX)], shared_row)?
            .collect::<Result<_, _>>()?;
        let more = meetings.len() > page;
        meetings.truncate(page);
        for meeting in &mut meetings {
            meeting.project.name = Some(project_name(&self.db, meeting.project.id, Some(actor.person))?);
        }
        let next =
            meetings.last().filter(|_| more).map(|last| SharedCursor { project: last.project.id, sent_at: last.sent_at, entry: last.id });
        Ok(SharedPage { meetings, next })
    }

    /// One of them, as [`Tx::shared_by_me`] lists it. Another's is as one that does not exist.
    pub fn one_shared_by_me(&self, actor: &Actor, entry: Id) -> Result<SharedByMe, Error> {
        self.check_actor(actor)?;
        let sql = "SELECT id, project_id, started_at, ended_at, uploaded_at FROM shared_meeting WHERE id = ?1 AND shared_by = ?2";
        let mut meeting = self.db.query_row(sql, [entry, actor.person], shared_row).optional()?.ok_or(Error::NotFound)?;
        meeting.project.name = Some(project_name(&self.db, meeting.project.id, Some(actor.person))?);
        Ok(meeting)
    }

    /// Who may ask what the log says of an entry as its sharer: the one the entry names, or, once it
    /// is gone, the one the log says shared it. Anything else is as an entry that does not exist.
    fn shared_it(&self, actor: &Actor, entry: Id) -> Result<(), Error> {
        self.check_actor(actor)?;
        let row: Option<Id> = self.db.query_row("SELECT shared_by FROM shared_meeting WHERE id = ?1", [entry], |r| r.get(0)).optional()?;
        let theirs = match row {
            Some(sharer) => sharer == actor.person,
            None => self.db.query_row(
                "SELECT EXISTS (SELECT 1 FROM audit_event INDEXED BY audit_event_entry WHERE entry = ?1 AND actor = ?2
                                AND action IN ('meeting_shared', 'meeting_withdrawn'))
                     OR EXISTS (SELECT 1 FROM audit_event INDEXED BY audit_event_entry WHERE entry = ?1 AND person = ?2
                                AND action = 'meeting_removed')",
                [entry, actor.person],
                |r| r.get(0),
            )?,
        };
        if theirs { Ok(()) } else { Err(Error::NotFound) }
    }

    /// Who received a meeting the person shared, when and through what, and what else the log says
    /// of that entry. A link to another's meeting is said only while the person is a member of the project.
    pub fn shared_log(&self, actor: &Actor, entry: Id, before: Option<Cursor>) -> Result<Log, Error> {
        self.shared_it(actor, entry)?;
        let mut log = newest(&self.db, &about(entry, None, Some(actor.person)), &Wanted { before, ..Wanted::default() }, LOG_PAGE)?;
        name(&self.db, &mut log.events, Some(actor.person))?;
        Ok(log)
    }

    /// Allows a download of one's own part.
    pub fn own_export(&self, actor: &Actor) -> Result<OwnExport, Error> {
        self.check_actor(actor)?;
        let start = self.db.query_row("SELECT start_seq FROM audit_head", [], |r| r.get(0))?;
        Ok(OwnExport { actor: *actor, before: None, start, whole: false })
    }
}

impl Store {
    /// The next events of a download of one's own part, `None` when it is whole. Like the
    /// administrator's, it reads on a connection of its own and holds nothing between two pieces.
    /// Retention deleting events meanwhile is an error, so that the download is cut rather than short;
    /// so is a person who signed out, or whose account is closed.
    pub fn own_piece(&self, now: Time, export: &mut OwnExport) -> Result<Option<Vec<LogEvent>>, Error> {
        if export.whole {
            return Ok(None);
        }
        let db = reader(&self.database)?;
        // A role that ended since the last piece names no project any more.
        if db.query_row(DUE, [now], |r| r.get::<_, bool>(0))? {
            self.transaction(now, |_| Ok(()))?;
        }
        let snapshot = db.unchecked_transaction()?;
        signed_in(&snapshot, &export.actor)?;
        let start: i64 = snapshot.query_row("SELECT start_seq FROM audit_head", [], |r| r.get(0))?;
        if start != export.start {
            return Err(Error::Conflict);
        }
        let wanted = Wanted { before: export.before, ..Wanted::default() };
        let mut log = newest(&snapshot, &own(export.actor.person), &wanted, PIECE)?;
        name(&snapshot, &mut log.events, Some(export.actor.person))?;
        export.before = log.next;
        export.whole = log.next.is_none();
        Ok((!log.events.is_empty()).then_some(log.events))
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    #[test]
    fn a_page_of_what_one_shared_does_not_depend_on_how_much_is_shared() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&mut db).unwrap();
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {SHARED}")).unwrap();
        let plan = statement.query_map(params!["a", "g", 0, "", 51], |r| r.get::<_, String>(3)).unwrap();
        let plan: Vec<String> = plan.collect::<Result<_, _>>().unwrap();
        assert!(plan.len() == 1 && plan[0].contains("shared_meeting_sharer (shared_by=? AND (project_id,uploaded_at,id)<"), "{plan:?}");
    }
}
