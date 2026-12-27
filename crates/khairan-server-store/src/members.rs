//! The people of a project, their history, and the company's people and projects. As everywhere,
//! what reads or changes a project is a method of a [`Proof`], or of the [`Administration`], which
//! has nothing that gives a meeting.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Row, params};

use crate::audit::{Action, Record};
use crate::db::history_actions;
use crate::rights::project_name;
use crate::sessions::{SESSION_IDLE, open_session};
use crate::tokens::signed_in_device;
use crate::value::Time;
use crate::{Administration, Error, Id, Proof, Right, Role, Tx};

/// Events of the history on one page.
pub const HISTORY_PAGE: u16 = 50;

/// People one search gives at most.
const FOUND: usize = 20;

/// One page of a project's history.
const HISTORY: &str = concat!(
    "SELECT e.seq, e.at, e.action, a.id, iif(a.erased_at IS NULL, a.name, NULL), p.id, iif(p.erased_at IS NULL, p.name, NULL), e.role, e.as_administrator, e.group_id, d.name, e.source, e.ends_at
     FROM audit_event e LEFT JOIN person a ON a.id = e.actor LEFT JOIN person p ON p.id = e.person
     LEFT JOIN directory_group d ON d.id = e.group_id
     WHERE e.project = ?1 AND e.seq < ?2 AND e.action IN ",
    history_actions!(),
    " ORDER BY e.seq DESC LIMIT ?3"
);

/// A person, a project or a group, by id and name. A person's name is `None` once erased: what
/// shows it chooses the words.
#[derive(Clone)]
pub struct Named {
    pub id: Id,
    pub name: Option<String>,
}

/// Names stay out: what is printed may end up in a log.
impl std::fmt::Debug for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Named").field("id", &self.id).finish_non_exhaustive()
    }
}

/// One member of a project.
pub struct Member {
    pub id: Id,
    /// `None` once erased.
    pub name: Option<String>,
    /// The highest of their own and of their groups'.
    pub role: Role,
    /// Their account is closed: they cannot sign in any more.
    pub closed: bool,
    /// The role given to them by name, when one was.
    pub own: Option<OwnRole>,
    /// The groups that give them a role here.
    pub through: Vec<Id>,
    /// An administrator gave them, or one of those groups, a role here at some time since.
    pub by_administrator: bool,
}

/// A role given to a person by name.
#[derive(Debug)]
pub struct OwnRole {
    pub role: Role,
    pub granted_by: Named,
    pub granted_at: Time,
    pub ends_at: Option<Time>,
}

/// What a search says of a person: enough to choose the right one.
pub struct Found {
    pub id: Id,
    pub name: String,
    pub email: Option<String>,
}

/// One event of the log about a project's members, with names in place of ids.
#[derive(Debug)]
pub struct Event {
    pub seq: i64,
    pub at: Time,
    pub action: String,
    pub by: Option<Named>,
    pub person: Option<Named>,
    pub role: Option<String>,
    pub by_administrator: bool,
    /// The group of the directory it is about. Its name is empty once it left the list.
    pub group: Option<Named>,
    /// `sign_in` or `directory`: what told the server who is in a group.
    pub source: Option<String>,
    /// When the role the event is about ends, or ended.
    pub ends_at: Option<Time>,
}

#[derive(Debug)]
pub struct History {
    /// The newest first.
    pub events: Vec<Event>,
    /// What to ask before, for the next page; `None` at the end.
    pub next: Option<i64>,
}

/// Everybody, with what is signed in and the day of the last sign-in, in one query: each of those
/// is an index's work for one person. `?1` is now, `?2` the time before which a session is idle.
/// A closed account has nothing signed in, whatever its computers' rows say, and an erased name
/// has no sign-in shown.
const PEOPLE: &str = concat!(
    "SELECT p.id, iif(p.erased_at IS NULL, p.name, NULL), p.email, p.server_role <> 'member', p.closed_at IS NOT NULL,
       (SELECT count(DISTINCT r.project_id) FROM project_role r WHERE r.person_id = p.id),
       CASE WHEN p.closed_at IS NULL THEN (SELECT count(*) FROM device d WHERE d.person_id = p.id AND ",
    signed_in_device!("?1"),
    ") ELSE 0 END,
       CASE WHEN p.closed_at IS NULL THEN (SELECT count(*) FROM session s WHERE s.person_id = p.id AND ",
    open_session!("?1", "?2"),
    ") ELSE 0 END,
       CASE WHEN p.erased_at IS NULL THEN
         (SELECT max(e.at) FROM audit_event e WHERE e.actor = p.id AND e.action = 'signed_in') END
     FROM person p ORDER BY p.erased_at IS NOT NULL, p.name, p.id"
);

/// A person, as an administrator lists them.
pub struct AdminPerson {
    pub id: Id,
    /// `None` once erased.
    pub name: Option<String>,
    pub email: Option<String>,
    pub administrator: bool,
    pub closed: bool,
    /// How many projects they have a role on, closed or not.
    pub projects: u32,
    /// Computers and browsers signed in now.
    pub computers: u32,
    pub browsers: u32,
    /// The day of their last sign-in, in UTC, as `2026-03-03`: never an hour. `None` when the log
    /// holds none.
    pub last_sign_in: Option<String>,
    /// The names of the chosen groups they are in. None for a closed account.
    pub groups: Vec<String>,
}

/// A project, as an administrator lists it: its name and counts.
pub struct AdminProject {
    pub id: Id,
    pub name: String,
    pub members: i64,
    pub owners: i64,
    /// What it holds of the project's limit, when one is set.
    pub storage: Option<crate::Holding>,
    pub meetings: i64,
    pub archived: bool,
}

// Names stay out: what is printed may end up in a log.
impl std::fmt::Debug for Member {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Member").field("id", &self.id).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Found").field("id", &self.id).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for AdminPerson {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminPerson").field("id", &self.id).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for AdminProject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminProject").field("id", &self.id).finish_non_exhaustive()
    }
}

fn named(row: &Row<'_>, id: usize) -> rusqlite::Result<Option<Named>> {
    let Some(person) = row.get::<_, Option<Id>>(id)? else { return Ok(None) };
    Ok(Some(Named { id: person, name: Some(row.get::<_, Option<String>>(id + 1)?.unwrap_or_default()) }))
}

/// As [`named`], for a person: theirs is never gone, and no name says it was erased.
fn person_named(row: &Row<'_>, id: usize) -> rusqlite::Result<Option<Named>> {
    let Some(person) = row.get::<_, Option<Id>>(id)? else { return Ok(None) };
    Ok(Some(Named { id: person, name: row.get(id + 1)? }))
}

impl Tx<'_> {
    fn rename(&self, event: Record, project: Id, name: &str) -> Result<(), Error> {
        let name = project_name(name)?;
        self.change(|| {
            if self.db.execute("UPDATE project SET name = ?2 WHERE id = ?1 AND name <> ?2", params![project, name])? == 1 {
                self.record(&event)?;
            }
            Ok(())
        })
    }

    fn members(&self, project: Id) -> Result<Vec<Member>, Error> {
        let mut through: HashMap<Id, Vec<(Id, bool)>> = HashMap::new();
        let sql = "SELECT m.person_id, g.group_id, g.by_administrator
                   FROM group_grant g JOIN group_member m ON m.group_id = g.group_id JOIN directory_group d ON d.id = g.group_id
                   WHERE g.project_id = ?1 ORDER BY d.name, d.id";
        let mut statement = self.db.prepare(sql)?;
        for row in statement.query_map([project], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
            let (person, group, by_administrator) = row?;
            through.entry(person).or_default().push((group, by_administrator));
        }
        let sql = "SELECT p.id, iif(p.erased_at IS NULL, p.name, NULL), r.rank, p.closed_at IS NOT NULL,
                          g.role, b.id, iif(b.erased_at IS NULL, b.name, NULL), g.granted_at, g.by_administrator, g.ends_at
                   FROM (SELECT person_id, project_id, max(rank) AS rank FROM project_role WHERE project_id = ?1 GROUP BY person_id) r
                   JOIN person p ON p.id = r.person_id
                   LEFT JOIN project_grant g ON g.project_id = r.project_id AND g.person_id = r.person_id
                   LEFT JOIN person b ON b.id = g.granted_by
                   ORDER BY p.name, p.id";
        let mut statement = self.db.prepare(sql)?;
        let mut rows = statement.query([project])?;
        let mut members = Vec::new();
        while let Some(r) = rows.next()? {
            let id: Id = r.get(0)?;
            let own = match r.get::<_, Option<String>>(4)? {
                Some(role) => {
                    let by = Named { id: r.get(5)?, name: r.get(6)? };
                    Some(OwnRole { role: Role::named(&role)?, granted_by: by, granted_at: r.get(7)?, ends_at: r.get(9)? })
                }
                None => None,
            };
            let groups = through.remove(&id).unwrap_or_default();
            members.push(Member {
                id,
                name: r.get(1)?,
                role: Role::ranked(r.get(2)?)?,
                closed: r.get(3)?,
                own,
                by_administrator: r.get::<_, Option<bool>>(8)? == Some(true) || groups.iter().any(|(_, by)| *by),
                through: groups.into_iter().map(|(group, _)| group).collect(),
            });
        }
        Ok(members)
    }

    fn history(&self, project: Id, before: Option<i64>) -> Result<History, Error> {
        let mut events: Vec<Event> = self
            .db
            .prepare(HISTORY)?
            .query_map(params![project, before.unwrap_or(i64::MAX), i64::from(HISTORY_PAGE) + 1], |r| {
                Ok(Event {
                    seq: r.get(0)?,
                    at: r.get(1)?,
                    action: r.get(2)?,
                    by: person_named(r, 3)?,
                    person: person_named(r, 5)?,
                    role: r.get(7)?,
                    by_administrator: r.get(8)?,
                    group: named(r, 9)?,
                    source: r.get(11)?,
                    ends_at: r.get(12)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let page = usize::from(HISTORY_PAGE);
        let more = events.len() > page;
        events.truncate(page);
        let next = events.last().filter(|_| more).map(|event| event.seq);
        Ok(History { events, next })
    }

    /// People whose account is open and whose name, or address before the `@`, holds `query`; or
    /// whose whole address it is. The domain is in every address: matching it would list everybody.
    fn find_people(&self, query: &str) -> Result<Vec<Found>, Error> {
        let query = query.trim().to_lowercase();
        if !(3..=100).contains(&query.chars().count()) {
            return Err(Error::InvalidInput("a search is 3 to 100 characters"));
        }
        let matches = |person: &Found| {
            let email = person.email.as_deref().unwrap_or_default().to_lowercase();
            let local = email.split('@').next().unwrap_or_default();
            person.name.to_lowercase().contains(&query) || local.contains(&query) || email == query
        };
        // Compared here: SQLite only knows the case of ASCII letters, and names have others.
        let mut statement = self.db.prepare("SELECT id, name, email FROM person WHERE closed_at IS NULL ORDER BY name, id")?;
        let people = statement.query_map([], |r| Ok(Found { id: r.get(0)?, name: r.get(1)?, email: r.get(2)? }))?;
        let mut found = Vec::new();
        for person in people {
            let person = person?;
            if matches(&person) {
                found.push(person);
                if found.len() == FOUND {
                    break;
                }
            }
        }
        Ok(found)
    }

    fn project_exists(&self, project: Id) -> Result<(), Error> {
        let found: Option<i64> = self.db.query_row("SELECT 1 FROM project WHERE id = ?1", [project], |r| r.get(0)).optional()?;
        found.map(drop).ok_or(Error::NotFound)
    }
}

impl Proof<'_> {
    pub fn members(&self) -> Result<Vec<Member>, Error> {
        self.tx.members(self.project)
    }

    pub fn rename(&self, name: &str) -> Result<(), Error> {
        self.need(Right::Manage)?;
        self.tx.rename(self.record(Action::ProjectRenamed), self.project, name)
    }

    /// Removes oneself, whatever one's role. The proof is used up.
    pub fn leave(self) -> Result<(), Error> {
        let person = self.actor.person;
        self.tx.set_role(self.record(Action::RoleRemoved), person, self.project, person, None, false)
    }

    pub fn history(&self, before: Option<i64>) -> Result<History, Error> {
        self.need(Right::Manage)?;
        self.tx.history(self.project, before)
    }

    /// Who could be added: only for who may add them.
    pub fn people(&self, query: &str) -> Result<Vec<Found>, Error> {
        self.need(Right::Manage)?;
        self.tx.find_people(query)
    }
}

impl Administration<'_> {
    pub fn members(&self, project: Id) -> Result<Vec<Member>, Error> {
        self.tx.project_exists(project)?;
        self.tx.members(project)
    }

    pub fn rename(&self, project: Id, name: &str) -> Result<(), Error> {
        self.tx.project_exists(project)?;
        let event = Record { project: Some(project), ..self.record(Action::ProjectRenamed) };
        self.tx.rename(event, project, name)
    }

    pub fn history(&self, project: Id, before: Option<i64>) -> Result<History, Error> {
        self.tx.project_exists(project)?;
        self.tx.history(project, before)
    }

    pub fn find_people(&self, project: Id, query: &str) -> Result<Vec<Found>, Error> {
        self.tx.project_exists(project)?;
        self.tx.find_people(query)
    }

    /// The project's name, and whether it is archived, for an administrator who is not a member.
    pub fn project_summary(&self, project: Id) -> Result<(String, bool), Error> {
        let sql = "SELECT name, archived_at IS NOT NULL FROM project WHERE id = ?1";
        self.tx.db.query_row(sql, [project], |r| Ok((r.get(0)?, r.get(1)?))).optional()?.ok_or(Error::NotFound)
    }

    /// Everybody who ever signed in, those without a name any more last.
    pub fn people(&self) -> Result<Vec<AdminPerson>, Error> {
        let mut groups: HashMap<Id, Vec<String>> = HashMap::new();
        // An erased name has no membership left; a closed account keeps its own, not shown.
        let sql = "SELECT m.person_id, d.name FROM group_member m JOIN directory_group d ON d.id = m.group_id
                   JOIN person p ON p.id = m.person_id WHERE p.closed_at IS NULL ORDER BY d.name, d.id";
        let mut statement = self.tx.db.prepare(sql)?;
        for row in statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (person, group) = row?;
            groups.entry(person).or_default().push(group);
        }
        let mut statement = self.tx.db.prepare(PEOPLE)?;
        let people = statement.query_map(params![self.tx.now, self.tx.now.minus(SESSION_IDLE)], |r| {
            let id: Id = r.get(0)?;
            Ok(AdminPerson {
                id,
                name: r.get(1)?,
                email: r.get(2)?,
                administrator: r.get(3)?,
                closed: r.get(4)?,
                projects: r.get(5)?,
                computers: r.get(6)?,
                browsers: r.get(7)?,
                last_sign_in: r.get::<_, Option<Time>>(8)?.map(Time::day),
                groups: groups.remove(&id).unwrap_or_default(),
            })
        })?;
        Ok(people.collect::<Result<_, _>>()?)
    }

    pub fn projects(&self) -> Result<Vec<AdminProject>, Error> {
        let sql = "SELECT p.id, p.name,
                     (SELECT count(DISTINCT r.person_id) FROM project_role r WHERE r.project_id = p.id),
                     (SELECT count(DISTINCT r.person_id) FROM project_role r JOIN person o ON o.id = r.person_id
                      WHERE r.project_id = p.id AND r.rank = 3 AND o.closed_at IS NULL),
                     (SELECT count(*) FROM shared_meeting m WHERE m.project_id = p.id),
                     p.archived_at IS NOT NULL
                   FROM project p ORDER BY p.name, p.id";
        let projects = self
            .tx
            .db
            .prepare(sql)?
            .query_map([], |r| {
                Ok(AdminProject {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    members: r.get(2)?,
                    owners: r.get(3)?,
                    meetings: r.get(4)?,
                    archived: r.get(5)?,
                    storage: None,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        projects.into_iter().map(|p| Ok(AdminProject { storage: self.tx.project_holding(p.id)?, ..p })).collect()
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    /// The list holds the only connection while it is made, for everybody at once: what is signed in
    /// and the last sign-in cost each person a look in an index, never a table or the log read through.
    #[test]
    fn the_list_of_people_goes_to_each_persons_own_rows() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&mut db).unwrap();
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {PEOPLE}")).unwrap();
        let plan: Vec<String> = statement.query_map(params![1, 2], |r| r.get(3)).unwrap().collect::<Result<_, _>>().unwrap();
        for index in ["device_person", "session_person", "audit_event_actor (actor=? AND action=?)"] {
            assert!(plan.iter().any(|step| step.contains(index)), "{plan:?}");
        }
        // The count of projects builds the view of roles once for everybody; no sign-in is read through.
        for table in ["d", "t", "s", "e"] {
            assert!(!plan.iter().any(|step| step.starts_with(&format!("SCAN {table}"))), "{plan:?}");
        }
    }

    /// The log grows with every file fetched, and a page is read while holding the only connection:
    /// it goes through the index of the history's own actions. SQLite uses a partial index only when
    /// the query's list is the index's, so an action added on one side is seen here.
    #[test]
    fn a_page_of_history_does_not_depend_on_the_length_of_the_log() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&mut db).unwrap();
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {HISTORY}")).unwrap();
        let plan: Vec<String> = statement.query_map(params![1, 2, 3], |r| r.get(3)).unwrap().collect::<Result<_, _>>().unwrap();
        let log = "SEARCH e USING INDEX audit_event_history (project=? AND seq<?)";
        assert!(plan.iter().any(|step| step == log), "{plan:?}");
        assert!(!plan.iter().any(|step| step.contains("SCAN") || step.contains("TEMP B-TREE")), "{plan:?}");
    }
}
