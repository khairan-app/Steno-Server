//! The people of a project, their history, and the company's people and projects. As everywhere,
//! what reads or changes a project is a method of a [`Proof`], or of the [`Administration`], which
//! has nothing that gives a meeting.

use rusqlite::{OptionalExtension, Row, params};

use crate::audit::{Action, Record};
use crate::db::history_actions;
use crate::rights::project_name;
use crate::value::Time;
use crate::{Administration, Error, Id, Proof, Right, Role, Tx};

/// Events of the history on one page.
pub const HISTORY_PAGE: u16 = 50;

/// People one search gives at most.
const FOUND: usize = 20;

/// One page of a project's history.
const HISTORY: &str = concat!(
    "SELECT e.seq, e.at, e.action, a.id, a.name, p.id, p.name, e.role, e.as_administrator
     FROM audit_event e LEFT JOIN person a ON a.id = e.actor LEFT JOIN person p ON p.id = e.person
     WHERE e.project = ?1 AND e.seq < ?2 AND e.action IN ",
    history_actions!(),
    " ORDER BY e.seq DESC LIMIT ?3"
);

/// A person, by id and name.
#[derive(Clone)]
pub struct Named {
    pub id: Id,
    pub name: String,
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
    pub name: String,
    pub role: Role,
    /// Their account is closed: they cannot sign in any more.
    pub closed: bool,
    pub granted_by: Named,
    pub granted_at: Time,
    /// An administrator gave them a role here at some time since they joined, themselves included.
    pub by_administrator: bool,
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
}

#[derive(Debug)]
pub struct History {
    /// The newest first.
    pub events: Vec<Event>,
    /// What to ask before, for the next page; `None` at the end.
    pub next: Option<i64>,
}

/// A person, as an administrator lists them.
pub struct AdminPerson {
    pub id: Id,
    pub name: String,
    pub email: Option<String>,
    pub administrator: bool,
    pub closed: bool,
    /// How many projects they have a role on, closed or not.
    pub projects: u32,
}

/// A project, as an administrator lists it: its name and counts.
pub struct AdminProject {
    pub id: Id,
    pub name: String,
    pub members: i64,
    pub owners: i64,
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
    Ok(Some(Named { id: person, name: row.get::<_, Option<String>>(id + 1)?.unwrap_or_default() }))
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
        let sql = "SELECT p.id, p.name, g.role, p.closed_at IS NOT NULL, b.id, b.name, g.granted_at, g.by_administrator
                   FROM project_grant g JOIN person p ON p.id = g.person_id JOIN person b ON b.id = g.granted_by
                   WHERE g.project_id = ?1 ORDER BY p.name, p.id";
        let mut statement = self.db.prepare(sql)?;
        let rows = statement.query_map([project], |r| {
            let by = Named { id: r.get(4)?, name: r.get(5)? };
            Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?, r.get(3)?, by, r.get(6)?, r.get(7)?))
        })?;
        rows.map(|row| {
            let (id, name, role, closed, granted_by, granted_at, by_administrator) = row?;
            Ok(Member { id, name, role: Role::named(&role)?, closed, granted_by, granted_at, by_administrator })
        })
        .collect()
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
                    by: named(r, 3)?,
                    person: named(r, 5)?,
                    role: r.get(7)?,
                    by_administrator: r.get(8)?,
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

    /// Everybody who ever signed in.
    pub fn people(&self) -> Result<Vec<AdminPerson>, Error> {
        let sql = "SELECT p.id, p.name, p.email, p.server_role <> 'member', p.closed_at IS NOT NULL,
                     (SELECT count(*) FROM project_grant g WHERE g.person_id = p.id)
                   FROM person p ORDER BY p.name, p.id";
        let mut statement = self.tx.db.prepare(sql)?;
        let people = statement.query_map([], |r| {
            let (id, name, email) = (r.get(0)?, r.get(1)?, r.get(2)?);
            Ok(AdminPerson { id, name, email, administrator: r.get(3)?, closed: r.get(4)?, projects: r.get(5)? })
        })?;
        Ok(people.collect::<Result<_, _>>()?)
    }

    pub fn projects(&self) -> Result<Vec<AdminProject>, Error> {
        let sql = "SELECT p.id, p.name,
                     (SELECT count(*) FROM project_grant g WHERE g.project_id = p.id),
                     (SELECT count(*) FROM project_grant g JOIN person o ON o.id = g.person_id
                      WHERE g.project_id = p.id AND g.role = 'owner' AND o.closed_at IS NULL),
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
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(projects)
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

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
