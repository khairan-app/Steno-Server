//! The pages of the audit log: who did what, fifty events at a time, the most recent first. Ids
//! only, as the log holds them, with the names read now.
//!
//! An administrator reads it, and an owner what is about their project: as everywhere, each is a
//! method of an [`Administration`] or of a [`Proof`]. What each person reads of their own part is in
//! `trace.rs`. **Nothing here counts, ranks or compares
//! people** (#125), and what one person did is asked for in one way only,
//! [`Administration::look_up`], which writes in the log that it was asked.
//!
//! Every page is found by an index, whatever the length of the log: it is read on the one
//! connection the server writes with. Each action walks its own run of the index, and a page is the
//! newest of them all: a kind of which there is little costs nothing, however much else there is.

use std::cmp::Reverse;
use std::collections::HashMap;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use crate::audit::{Action, Export, Kind, Record};
use crate::members::Named;
use crate::value::Time;
use crate::{Administration, Error, Id, Proof, Right, Tx};

/// Events on one page.
pub const LOG_PAGE: usize = 50;

/// From `from`, included, to `until`, excluded.
#[derive(Clone, Copy, Debug)]
pub struct Period {
    pub from: Time,
    pub until: Time,
}

impl Default for Period {
    fn default() -> Self {
        Self { from: Time::from_millis(i64::MIN), until: Time::from_millis(i64::MAX) }
    }
}

/// Where a page ends: the next one is what comes before this event. It names an event by its time
/// and number, so that events deleted since make no page fail nor skip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub at: Time,
    pub seq: i64,
}

/// What is asked for, whatever the way in.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wanted {
    pub period: Period,
    pub kind: Option<Kind>,
    pub before: Option<Cursor>,
}

/// The meeting of an event: its entry, never its title.
#[derive(Debug)]
pub struct Entry {
    pub id: Id,
    /// Who shared it, when the log still says.
    pub shared_by: Option<Named>,
}

/// One event. A name is empty when what it named is gone.
#[derive(Debug)]
pub struct LogEvent {
    pub seq: i64,
    pub at: Time,
    pub action: String,
    pub interface: String,
    pub by_administrator: bool,
    pub by: Option<Named>,
    pub person: Option<Named>,
    pub role: Option<String>,
    pub project: Option<Named>,
    pub meeting: Option<Entry>,
    /// The other meeting of a link. Not said to who is no member of the project any more.
    pub other_meeting: Option<Entry>,
    pub device: Option<Id>,
    pub target_device: Option<Id>,
    pub deleted_up_to: Option<i64>,
    pub backup_at: Option<Time>,
    /// The group of the directory it is about. Its name is empty once it left the list.
    pub group: Option<Named>,
    /// `sign_in` or `directory`: what told the server who is in a group.
    pub source: Option<String>,
    /// The rule that changed (`policy_changed`), what it was and what it is.
    pub policy: Option<String>,
    pub policy_was: Option<String>,
    pub policy_now: Option<String>,
    /// When the role the event is about ends, or ended.
    pub ends_at: Option<Time>,
}

#[derive(Debug)]
pub struct Log {
    /// The most recent first.
    pub events: Vec<LogEvent>,
    /// What to ask before, for the next page; `None` at the end.
    pub next: Option<Cursor>,
}

/// The index a page goes through, and what it is asked for with.
pub(crate) enum Through {
    All,
    Project(Id),
    Meeting {
        entry: Id,
        project: Option<Id>,
        /// Who asks as its sharer: a link, which tells of another meeting, only while they are a member of the project.
        sharer: Option<Id>,
    },
    /// The links whose second entry it is. The rest as [`Through::Meeting`].
    OtherMeeting {
        entry: Id,
        project: Option<Id>,
        sharer: Option<Id>,
    },
    Actor(Id),
    /// The events about a person, whoever did them.
    Person(Id),
}

const COLUMNS: &str = "seq, at, action, interface, as_administrator, actor, person, role, project, entry, device, \
                       target_device, deleted_up_to, backup_at, group_id, source, \
                       policy, policy_was, policy_now, ends_at, other_entry";

/// The query of one walk, and its arguments but the last, the number of rows.
fn walk(through: &Through, action: Action, wanted: &Wanted) -> (String, Vec<Value>) {
    let text = |id: Id| Value::Text(id.to_string());
    let (index, mut wheres, mut values) = match *through {
        Through::All => ("audit_event_action", Vec::new(), Vec::new()),
        Through::Project(project) => ("audit_event_project", vec!["project = ?".to_owned()], vec![text(project)]),
        Through::Meeting { entry, project, sharer } | Through::OtherMeeting { entry, project, sharer } => {
            let (index, column) = match through {
                Through::OtherMeeting { .. } => ("audit_event_other_entry", "other_entry"),
                _ => ("audit_event_entry", "entry"),
            };
            let mut wheres = vec![format!("{column} = ?")];
            let mut values = vec![text(entry)];
            if let Some(project) = project {
                wheres.push("project = ?".to_owned());
                values.push(text(project));
            }
            if let Some(sharer) = sharer.filter(|_| action.names_two()) {
                wheres
                    .push("EXISTS (SELECT 1 FROM project_role r WHERE r.project_id = audit_event.project AND r.person_id = ?)".to_owned());
                values.push(text(sharer));
            }
            (index, wheres, values)
        }
        Through::Actor(person) => ("audit_event_actor", vec!["actor = ?".to_owned()], vec![text(person)]),
        Through::Person(person) => ("audit_event_person", vec!["person = ?".to_owned()], vec![text(person)]),
    };
    wheres.push("action = ?".to_owned());
    values.push(Value::Text(action.name().into()));
    // The newest time to look at: the end of the period, or where the page before ended.
    let last = wanted.period.until.millis().saturating_sub(1);
    let top = wanted.before.map_or(last, |before| before.at.millis().min(last));
    wheres.push("at >= ? AND at <= ?".to_owned());
    values.extend([Value::Integer(wanted.period.from.millis()), Value::Integer(top)]);
    if let Some(before) = wanted.before {
        wheres.push("(at < ? OR seq < ?)".to_owned());
        values.extend([Value::Integer(before.at.millis()), Value::Integer(before.seq)]);
    }
    let sql =
        format!("SELECT {COLUMNS} FROM audit_event INDEXED BY {index} WHERE {} ORDER BY at DESC, seq DESC LIMIT ?", wheres.join(" AND "));
    (sql, values)
}

/// The newest `page` events that any of these ways finds, an event two of them find once, with ids
/// only.
pub(crate) fn newest(db: &Connection, ways: &[Through], wanted: &Wanted, page: usize) -> Result<Log, Error> {
    let mut events = Vec::new();
    for through in ways {
        for &action in Action::ALL.iter().filter(|a| wanted.kind.is_none_or(|kind| a.kind() == kind)) {
            if matches!(through, Through::OtherMeeting { .. }) && !action.names_two() {
                continue;
            }
            let (sql, mut values) = walk(through, action, wanted);
            values.push(Value::Integer(i64::try_from(page + 1).unwrap_or(i64::MAX)));
            let mut statement = db.prepare(&sql)?;
            let mut rows = statement.query(params_from_iter(values))?;
            while let Some(row) = rows.next()? {
                let named = |id: Option<Id>| id.map(|id| Named { id, name: Some(String::new()) });
                events.push(LogEvent {
                    seq: row.get(0)?,
                    at: row.get(1)?,
                    action: row.get(2)?,
                    interface: row.get(3)?,
                    by_administrator: row.get(4)?,
                    by: named(row.get(5)?),
                    person: named(row.get(6)?),
                    role: row.get(7)?,
                    project: named(row.get(8)?),
                    meeting: row.get::<_, Option<Id>>(9)?.map(|id| Entry { id, shared_by: None }),
                    device: row.get(10)?,
                    target_device: row.get(11)?,
                    deleted_up_to: row.get(12)?,
                    backup_at: row.get(13)?,
                    group: named(row.get(14)?),
                    source: row.get(15)?,
                    policy: row.get(16)?,
                    policy_was: row.get(17)?,
                    policy_now: row.get(18)?,
                    ends_at: row.get(19)?,
                    other_meeting: row.get::<_, Option<Id>>(20)?.map(|id| Entry { id, shared_by: None }),
                });
            }
        }
    }
    events.sort_unstable_by_key(|event| Reverse((event.at, event.seq)));
    events.dedup_by_key(|event| event.seq);
    let more = events.len() > page;
    events.truncate(page);
    let next = events.last().filter(|_| more).map(|event| Cursor { at: event.at, seq: event.seq });
    Ok(Log { events, next })
}

/// A person's name, none once erased. The one place that says it for the log.
const PERSON_NAME: &str = "SELECT iif(erased_at IS NULL, name, NULL) FROM person WHERE id = ?1";

/// A project's name, for a `reader` only while they are one of its members.
pub(crate) fn project_name(db: &Connection, project: Id, reader: Option<Id>) -> Result<String, Error> {
    let sql = "SELECT name FROM project WHERE id = ?1
               AND (?2 IS NULL OR EXISTS (SELECT 1 FROM project_role WHERE project_id = ?1 AND person_id = ?2))";
    Ok(db.prepare(sql)?.query_row(params![project, reader], |r| r.get(0)).optional()?.unwrap_or_default())
}

/// A group's name, for a `reader` only while it has a role in one of their projects.
fn group_name(db: &Connection, group: Id, reader: Option<Id>) -> Result<String, Error> {
    let sql = "SELECT name FROM directory_group WHERE id = ?1
               AND (?2 IS NULL OR EXISTS (SELECT 1 FROM group_grant g JOIN project_role r ON r.project_id = g.project_id
                                          WHERE g.group_id = ?1 AND r.person_id = ?2))";
    Ok(db.prepare(sql)?.query_row(params![group, reader], |r| r.get(0)).optional()?.unwrap_or_default())
}

/// Puts the names of today in place of the ids, each looked up once. With a `reader`, only those
/// they may read now: a project or a group they lost says nothing of what it is called since.
pub(crate) fn name(db: &Connection, events: &mut [LogEvent], reader: Option<Id>) -> Result<(), Error> {
    let mut people: HashMap<Id, Option<String>> = HashMap::new();
    let mut projects: HashMap<Id, Option<String>> = HashMap::new();
    let mut groups: HashMap<Id, Option<String>> = HashMap::new();
    let mut sharers: HashMap<Id, Option<Id>> = HashMap::new();
    // Empty once gone from the list, or not for this reader; `None` for an erased person.
    type Read<'a> = &'a dyn Fn() -> Result<Option<String>, Error>;
    let found = |cache: &mut HashMap<Id, Option<String>>, id: Id, read: Read<'_>| -> Result<Option<String>, Error> {
        if let Some(name) = cache.get(&id) {
            return Ok(name.clone());
        }
        let name = read()?;
        cache.insert(id, name.clone());
        Ok(name)
    };
    let person = |id: Id| -> Result<Option<String>, Error> {
        Ok(db.prepare(PERSON_NAME)?.query_row([id], |r| r.get(0)).optional()?.unwrap_or_else(|| Some(String::new())))
    };
    for event in events {
        for named in [&mut event.by, &mut event.person].into_iter().flatten() {
            named.name = found(&mut people, named.id, &|| person(named.id))?;
        }
        if let Some(project) = &mut event.project {
            project.name = found(&mut projects, project.id, &|| project_name(db, project.id, reader).map(Some))?;
        }
        if let Some(group) = &mut event.group {
            group.name = found(&mut groups, group.id, &|| group_name(db, group.id, reader).map(Some))?;
        }
        // Of two meetings, who left the project reads of the first only, as in the events that name one: theirs, or
        // one they did something to while they could.
        if reader.is_some() && event.project.as_ref().is_none_or(|project| project.name.as_deref() == Some("")) {
            event.other_meeting = None;
        }
        for meeting in [&mut event.meeting, &mut event.other_meeting].into_iter().flatten() {
            let sharer = match sharers.get(&meeting.id) {
                Some(sharer) => *sharer,
                // The log rather than the meeting: it says it of a meeting that is gone too.
                None => {
                    let sql = "SELECT actor FROM audit_event INDEXED BY audit_event_entry
                               WHERE entry = ?1 AND action = 'meeting_shared' LIMIT 1";
                    let sharer: Option<Id> = db.prepare(sql)?.query_row([meeting.id], |r| r.get(0)).optional()?;
                    sharers.insert(meeting.id, sharer);
                    sharer
                }
            };
            if let Some(id) = sharer {
                meeting.shared_by = Some(Named { id, name: found(&mut people, id, &|| person(id))? });
            }
        }
    }
    Ok(())
}

impl Tx<'_> {
    fn log(&self, ways: &[Through], wanted: &Wanted) -> Result<Log, Error> {
        let mut log = newest(&self.db, ways, wanted, LOG_PAGE)?;
        name(&self.db, &mut log.events, None)?;
        Ok(log)
    }
}

impl Proof<'_> {
    /// What the log says about this project, or about one of its meetings: who read what, among it.
    pub fn log(&self, meeting: Option<Id>, wanted: &Wanted) -> Result<Log, Error> {
        self.need(Right::Manage)?;
        self.tx.log(&within(Some(self.project), meeting), wanted)
    }
}

fn within(project: Option<Id>, meeting: Option<Id>) -> Vec<Through> {
    match (project, meeting) {
        (project, Some(entry)) => about(entry, project, None).into(),
        (Some(project), None) => vec![Through::Project(project)],
        (None, None) => vec![Through::All],
    }
}

/// What is about an entry, whichever of the two it is in a link.
pub(crate) fn about(entry: Id, project: Option<Id>, sharer: Option<Id>) -> [Through; 2] {
    [Through::Meeting { entry, project, sharer }, Through::OtherMeeting { entry, project, sharer }]
}

impl Administration<'_> {
    /// The log, or what it says about a project or a meeting. A project or a meeting that is gone is
    /// still read about.
    pub fn log(&self, project: Option<Id>, meeting: Option<Id>, wanted: &Wanted) -> Result<Log, Error> {
        self.tx.log(&within(project, meeting), wanted)
    }

    /// Everything one person did, for an account thought compromised. That it was asked is written
    /// in the log, for each page: nobody reads one without leaving that trace.
    pub fn look_up(&self, person: Id, wanted: &Wanted) -> Result<Log, Error> {
        let known: bool = self.tx.db.query_row("SELECT EXISTS (SELECT 1 FROM person WHERE id = ?1)", [person], |r| r.get(0))?;
        if !known {
            return Err(Error::NotFound);
        }
        self.tx.record(&Record { person: Some(person), ..self.record(Action::PersonLookedUp) })?;
        self.tx.log(&[Through::Actor(person)], wanted)
    }

    /// Allows a download of the log, whole or for a period, and writes in it that it was made. The
    /// last event it sends is that one.
    pub fn export(&self, period: Period) -> Result<Export, Error> {
        self.tx.record(&self.record(Action::AuditExported))?;
        let (after, upto) =
            self.tx.db.query_row("SELECT start_seq, last_seq FROM audit_head", params![], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(Export { actor: self.actor, after, upto, from: period.from, until: period.until })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page is read on the one connection, however long the log: every way in searches its index,
    /// in the order of a page, so that it stops at the fifty-first event.
    #[test]
    fn a_page_of_the_log_does_not_depend_on_its_length() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&mut db).unwrap();
        let id = Id::random().unwrap();
        let ways = [
            (Through::All, "audit_event_action"),
            (Through::Project(id), "audit_event_project"),
            (Through::Meeting { entry: id, project: None, sharer: Some(id) }, "audit_event_entry"),
            (Through::Meeting { entry: id, project: Some(id), sharer: None }, "audit_event_entry"),
            (Through::OtherMeeting { entry: id, project: None, sharer: Some(id) }, "audit_event_other_entry"),
            (Through::Actor(id), "audit_event_actor"),
            (Through::Person(id), "audit_event_person"),
        ];
        let before = Some(Cursor { at: Time::from_millis(5), seq: 5 });
        for (through, index) in &ways {
            for before in [None, before] {
                let wanted = Wanted { before, ..Wanted::default() };
                let (sql, mut values) = walk(through, Action::FileFetched, &wanted);
                values.push(Value::Integer(51));
                let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
                let plan = statement.query_map(params_from_iter(values), |r| r.get::<_, String>(3)).unwrap();
                let plan: Vec<String> = plan.collect::<Result<_, _>>().unwrap();
                let searched =
                    plan[0].starts_with(&format!("SEARCH audit_event USING INDEX {index} (")) && plan[0].contains("at>? AND at<?");
                assert!(searched && plan.len() == 1, "{sql}: {plan:?}");
            }
        }
    }
}
