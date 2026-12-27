//! Why a person reads a project (#129). The reasons are the rows of the view the authorization
//! takes the highest of, so what is shown cannot disagree with what is decided. They hold names,
//! roles, groups and dates, nothing of a meeting.

use rusqlite::{OptionalExtension, Params, Row};

use crate::value::Time;
use crate::{Actor, Administration, Error, Id, Named, Proof, Right, Role, Tx};

/// Projects one person's list gives at most: what the app accepts of them.
const MOST: usize = 500;

macro_rules! reasons {
    ($rest:literal) => {
        concat!(
            "SELECT r.project_id, p.name, p.archived_at IS NOT NULL, r.rank, d.id, d.name, b.id, iif(b.erased_at IS NULL, b.name, NULL),
                    r.granted_at, r.by_administrator, r.ends_at
             FROM project_role r JOIN project p ON p.id = r.project_id JOIN person b ON b.id = r.granted_by
             LEFT JOIN directory_group d ON d.id = r.group_id
             WHERE r.person_id = ?1",
            $rest
        )
    };
}

/// The role given by name first, then the groups'.
const OF_PERSON: &str = reasons!(" ORDER BY p.name, p.id, d.id IS NOT NULL, d.name, d.id");
const OF_PERSON_THERE: &str = reasons!(" AND r.project_id = ?2 ORDER BY d.id IS NOT NULL, d.name, d.id");

/// One thing that gives a person a role in a project.
pub struct Reason {
    pub role: Role,
    /// The group of the directory that holds the role; none when it was given by name.
    pub group: Option<Named>,
    pub granted_by: Named,
    pub granted_at: Time,
    /// An administrator gave it at some time since.
    pub by_administrator: bool,
    pub ends_at: Option<Time>,
}

/// One project a person has a role in, and why.
pub struct Access {
    pub project: Id,
    pub name: String,
    pub archived: bool,
    /// The highest of the reasons.
    pub role: Role,
    pub reasons: Vec<Reason>,
}

/// What a person has a role in, by name of project.
pub struct PersonAccess {
    pub projects: Vec<Access>,
    /// There are more projects than one list gives.
    pub more: bool,
    /// When the server was last told which groups the person is in.
    pub groups_at: Option<Time>,
    /// Whether an administrator chose any group: with none, the server keeps nothing of them.
    pub groups_chosen: bool,
    /// A closed account opens nothing, whatever it holds.
    pub closed: bool,
}

// Names stay out: what is printed may end up in a log.
impl std::fmt::Debug for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reason").field("role", &self.role).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Access").field("project", &self.project).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PersonAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersonAccess").field("projects", &self.projects.len()).finish_non_exhaustive()
    }
}

fn reason(r: &Row<'_>) -> Result<Reason, Error> {
    let group = match r.get::<_, Option<Id>>(4)? {
        Some(id) => Some(Named { id, name: r.get(5)? }),
        None => None,
    };
    Ok(Reason {
        role: Role::ranked(r.get(3)?)?,
        group,
        granted_by: Named { id: r.get(6)?, name: r.get(7)? },
        granted_at: r.get(8)?,
        by_administrator: r.get(9)?,
        ends_at: r.get(10)?,
    })
}

impl Tx<'_> {
    /// The projects the rows of `sql` are about, and whether more were left.
    fn reasons(&self, sql: &str, values: impl Params) -> Result<(Vec<Access>, bool), Error> {
        let mut statement = self.db.prepare(sql)?;
        let mut rows = statement.query(values)?;
        let mut projects: Vec<Access> = Vec::new();
        while let Some(r) = rows.next()? {
            let project: Id = r.get(0)?;
            let given = reason(r)?;
            if let Some(last) = projects.last_mut().filter(|last| last.project == project) {
                last.role = last.role.max(given.role);
                last.reasons.push(given);
            } else if projects.len() == MOST {
                return Ok((projects, true));
            } else {
                let (name, archived) = (r.get(1)?, r.get(2)?);
                projects.push(Access { project, name, archived, role: given.role, reasons: vec![given] });
            }
        }
        Ok((projects, false))
    }

    fn why(&self, project: Id, person: Id) -> Result<Vec<Reason>, Error> {
        let (mut found, _) = self.reasons(OF_PERSON_THERE, [person, project])?;
        found.pop().map(|access| access.reasons).ok_or(Error::NotFound)
    }

    fn access_of(&self, person: Id) -> Result<PersonAccess, Error> {
        let sql = "SELECT groups_at, closed_at IS NOT NULL FROM person WHERE id = ?1";
        let known: Option<(Option<Time>, bool)> = self.db.query_row(sql, [person], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let (groups_at, closed) = known.ok_or(Error::NotFound)?;
        let (projects, more) = self.reasons(OF_PERSON, [person])?;
        let groups_chosen = self.db.query_row("SELECT EXISTS (SELECT 1 FROM directory_group)", [], |r| r.get(0))?;
        Ok(PersonAccess { projects, more, groups_at, groups_chosen, closed })
    }

    /// What the person asking has a role in, and why.
    pub fn my_access(&self, actor: &Actor) -> Result<PersonAccess, Error> {
        self.check_actor(actor)?;
        self.access_of(actor.person)
    }
}

impl Proof<'_> {
    /// Why somebody has a role here: only for who may manage the project.
    pub fn why(&self, person: Id) -> Result<Vec<Reason>, Error> {
        self.need(Right::Manage)?;
        self.tx.why(self.project, person)
    }
}

impl Administration<'_> {
    pub fn why(&self, project: Id, person: Id) -> Result<Vec<Reason>, Error> {
        self.tx.why(project, person)
    }

    /// Nothing is written in the log: the members of each project already say this to an
    /// administrator.
    pub fn access_of(&self, person: Id) -> Result<PersonAccess, Error> {
        self.tx.access_of(person)
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    /// A page is read while holding the only connection: one person's reasons are found through the
    /// indexes, however many roles others hold.
    #[test]
    fn one_persons_reasons_are_found_without_reading_everybody() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&mut db).unwrap();
        for sql in [OF_PERSON, OF_PERSON_THERE] {
            let plan: Vec<String> = db
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(rusqlite::params_from_iter(std::iter::repeat_n("x", sql.matches('?').count())), |r| r.get(3))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            // `r` is the rows of the view already found for this person: no table is read whole.
            assert!(plan.iter().all(|step| !step.starts_with("SCAN") || step == "SCAN r"), "{plan:?}");
        }
    }
}
