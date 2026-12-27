//! Who may read, contribute to and manage a project (guarantee G6).
//!
//! [`Tx::authorize`] is the one function that answers, from the database, on every call: nothing is
//! cached. **The administrator role is not one of its inputs**, so that no code path can turn that
//! role into access to content. An administrator who wants to read a project takes a role in it,
//! through [`Administration`], which gives no content either, and the log says so.
//!
//! What it gives back is a [`Proof`], and what gives content or changes a project is a method of it.
//! An interface cannot forget to ask: there is nothing to call without one.

use rusqlite::{Connection, OptionalExtension, params};

use crate::audit::{Action, Record};
use crate::value::Time;
use crate::{Actor, Error, Id, Interface, Tx, cleaned};

/// A person's role in a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Reader,
    Contributor,
    Owner,
}

impl Role {
    /// From the rank the view `project_role` gives.
    pub(crate) fn ranked(rank: i64) -> Result<Self, Error> {
        match rank {
            1 => Ok(Self::Reader),
            2 => Ok(Self::Contributor),
            3 => Ok(Self::Owner),
            _ => Err(Error::Corrupt("role")),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Reader => "reader",
            Self::Contributor => "contributor",
            Self::Owner => "owner",
        }
    }

    pub(crate) fn named(name: &str) -> Result<Self, Error> {
        match name {
            "reader" => Ok(Self::Reader),
            "contributor" => Ok(Self::Contributor),
            "owner" => Ok(Self::Owner),
            _ => Err(Error::Corrupt("role")),
        }
    }
}

const EFFECTIVE: &str = "SELECT max(rank) FROM project_role WHERE project_id = ?1 AND person_id = ?2";

/// Whether a role's end has passed: asked before anything else, so it reads an index alone.
pub(crate) const DUE: &str = "SELECT EXISTS (SELECT 1 FROM project_grant WHERE ends_at <= ?1)";

/// Takes the roles whose end has passed out of a copy of the database that nobody serves, so that what
/// is read from it lists nobody who has left. It writes no event: the server does, for its own data, at
/// its next transaction.
pub(crate) fn forget_ended_roles(copy: &Connection, now: Time) -> Result<(), Error> {
    copy.execute("DELETE FROM project_grant WHERE ends_at <= ?1", [now])?;
    Ok(())
}

/// The furthest end a role takes: five years, with the days and time zones around them.
const FURTHEST_END_MILLIS: i64 = (5 * 366 + 2) * 24 * 3600 * 1000;

/// What is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Right {
    Read,
    Contribute,
    Manage,
}

impl Right {
    fn needs(self) -> Role {
        match self {
            Self::Read => Role::Reader,
            Self::Contribute => Role::Contributor,
            Self::Manage => Role::Owner,
        }
    }
}

/// The answer yes: this person has this right on this project, now. Only [`Tx::authorize`] makes
/// one, and it cannot outlive the transaction that answered.
#[derive(Debug)]
pub struct Proof<'t> {
    pub(crate) tx: &'t Tx<'t>,
    pub(crate) actor: Actor,
    pub(crate) project: Id,
    pub(crate) role: Role,
    right: Right,
}

/// The administrator role, checked. It manages people and memberships: it has nothing that gives a
/// meeting, a title or a text.
#[derive(Debug)]
pub struct Administration<'t> {
    pub(crate) tx: &'t Tx<'t>,
    pub(crate) actor: Actor,
}

/// A project's name as it is kept.
pub(crate) fn project_name(name: &str) -> Result<String, Error> {
    let name = cleaned(name, usize::MAX);
    if name.is_empty() || name.chars().count() > 120 {
        return Err(Error::InvalidInput("a project name is one line of 1 to 120 characters"));
    }
    Ok(name)
}

/// Whether the actor is still signed in, on any connection: what is sent in pieces asks again at
/// each.
pub(crate) fn signed_in(db: &Connection, actor: &Actor) -> Result<(), Error> {
    let known: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM person WHERE id = ?1 AND closed_at IS NULL)
         AND (?2 IS NULL OR EXISTS (SELECT 1 FROM device WHERE id = ?2 AND person_id = ?1 AND revoked_at IS NULL))
         AND (?3 IS NULL OR EXISTS (SELECT 1 FROM session WHERE id = ?3 AND person_id = ?1))",
        params![actor.person, actor.device, actor.session],
        |r| r.get(0),
    )?;
    if known { Ok(()) } else { Err(Error::Unauthorized) }
}

/// Whether the actor is still signed in and administers the server.
pub(crate) fn administers(db: &Connection, actor: &Actor) -> Result<(), Error> {
    signed_in(db, actor)?;
    let admin: bool = db.query_row("SELECT server_role <> 'member' FROM person WHERE id = ?1", [actor.person], |r| r.get(0))?;
    if admin { Ok(()) } else { Err(Error::Forbidden) }
}

impl<'t> Tx<'t> {
    /// Refuses a closed account, an unknown person, a device that is revoked or someone else's, and
    /// a session that was ended.
    pub(crate) fn check_actor(&self, actor: &Actor) -> Result<(), Error> {
        signed_in(&self.db, actor)
    }

    /// The person's role there: the highest of their own and of their groups'.
    pub(crate) fn role(&self, person: Id, project: Id) -> Result<Option<Role>, Error> {
        // No row gives the highest of nothing, which is null.
        let rank: Option<i64> = self.db.query_row(EFFECTIVE, [project, person], |r| r.get(0))?;
        rank.map(Role::ranked).transpose()
    }

    /// The role given to the person themself, groups aside, and its end: what is changed or removed
    /// by name.
    fn own_grant(&self, person: Id, project: Id) -> Result<Option<(Role, Option<Time>)>, Error> {
        let sql = "SELECT role, ends_at FROM project_grant WHERE project_id = ?1 AND person_id = ?2";
        let found: Option<(String, Option<Time>)> = self.db.query_row(sql, [project, person], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        found.map(|(name, ends)| Ok((Role::named(&name)?, ends))).transpose()
    }

    /// Removes every role whose end has passed, with its subscription when nothing else opens the
    /// project, and writes each at the hour it ended.
    pub(crate) fn end_roles(&self) -> Result<(), Error> {
        let sql = "SELECT project_id, person_id, role, ends_at FROM project_grant WHERE ends_at <= ?1 ORDER BY ends_at";
        let due = self
            .db
            .prepare(sql)?
            .query_map([self.now], |r| Ok((r.get::<_, Id>(0)?, r.get::<_, Id>(1)?, r.get::<_, String>(2)?, r.get::<_, Time>(3)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        self.change(|| {
            for (project, person, role, ends) in due {
                self.db.execute("DELETE FROM project_grant WHERE project_id = ?1 AND person_id = ?2", [project, person])?;
                self.drop_stale_subscriptions(project)?;
                let record = Record {
                    project: Some(project),
                    person: Some(person),
                    role: Some(Role::named(&role)?),
                    ends_at: Some(ends),
                    ..Record::new(Action::RoleEnded, Interface::Admin)
                };
                self.record_at(ends, &record)?;
            }
            Ok(())
        })
    }

    /// May this person read, contribute to, or manage this project now? A project they may not
    /// read and one that does not exist give the same answer, [`Error::NotFound`].
    pub fn authorize(&'t self, actor: &Actor, project: Id, right: Right) -> Result<Proof<'t>, Error> {
        self.check_actor(actor)?;
        let role = self.role(actor.person, project)?.ok_or(Error::NotFound)?;
        if role < right.needs() {
            return Err(Error::Forbidden);
        }
        Ok(Proof { tx: self, actor: *actor, project, role, right })
    }

    fn projects(&'t self, actor: &Actor, sql: &str) -> Result<Vec<Proof<'t>>, Error> {
        // Checked first: for a refused device, an empty list would tell the app to delete.
        self.check_actor(actor)?;
        let ids = self.db.prepare(sql)?.query_map([actor.person], |r| r.get(0))?.collect::<Result<Vec<Id>, _>>()?;
        ids.into_iter().map(|id| self.authorize(actor, id, Right::Read)).collect()
    }

    /// The projects the person is a member of, at most the 500 the app accepts.
    pub fn member_projects(&'t self, actor: &Actor) -> Result<Vec<Proof<'t>>, Error> {
        self.projects(actor, "SELECT DISTINCT project_id FROM project_role WHERE person_id = ?1 ORDER BY project_id LIMIT 500")
    }

    /// The projects the person subscribed to and may read now: what the sync lists.
    pub fn subscribed_projects(&'t self, actor: &Actor) -> Result<Vec<Proof<'t>>, Error> {
        self.projects(
            actor,
            "SELECT DISTINCT s.project_id FROM subscription s JOIN project_role r USING (person_id, project_id)
             WHERE s.person_id = ?1 ORDER BY s.project_id",
        )
    }

    /// Creates a project, owned by its creator. Who may create one is the company's choice: the
    /// caller checks it.
    pub fn create_project(&'t self, actor: &Actor, name: &str) -> Result<Proof<'t>, Error> {
        self.check_actor(actor)?;
        let name = project_name(name)?;
        let project = Id::random()?;
        self.change(|| {
            self.db.execute(
                "INSERT INTO project (id, name, created_by, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![project, name, actor.person, self.now],
            )?;
            self.write_grant(project, actor.person, (Role::Owner, None), actor.person, false)?;
            self.record(&Record { project: Some(project), role: Some(Role::Owner), ..Record::by(Action::ProjectCreated, actor) })
        })?;
        self.authorize(actor, project, Right::Manage)
    }

    fn write_grant(
        &self,
        project: Id,
        person: Id,
        (role, ends): (Role, Option<Time>),
        by: Id,
        by_administrator: bool,
    ) -> Result<(), Error> {
        // That an administrator stepped in stays shown until the person is removed.
        self.db.execute(
            "INSERT INTO project_grant (project_id, person_id, role, granted_by, granted_at, by_administrator, ends_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (project_id, person_id) DO UPDATE SET role = excluded.role, granted_by = excluded.granted_by,
                 granted_at = excluded.granted_at, by_administrator = by_administrator OR excluded.by_administrator,
                 ends_at = excluded.ends_at",
            params![project, person, role.name(), by, self.now, by_administrator, ends],
        )?;
        Ok(())
    }

    /// Whether somebody with an open account owns the project, through a group or not.
    pub(crate) fn has_owner(&self, project: Id) -> Result<bool, Error> {
        let sql = "SELECT EXISTS (SELECT 1 FROM project_role r JOIN person p ON p.id = r.person_id
                                  WHERE r.project_id = ?1 AND r.rank = 3 AND p.closed_at IS NULL)";
        Ok(self.db.query_row(sql, [project], |r| r.get(0))?)
    }

    /// Refuses, once `change` is made, a project that lost its last owner with an open account.
    /// The refusal undoes the whole transaction.
    pub(crate) fn keeping_an_owner(
        &self,
        project: Id,
        may_be_ownerless: bool,
        change: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let owned = self.has_owner(project)?;
        change()?;
        if owned && !may_be_ownerless && !self.has_owner(project)? {
            return Err(Error::LastOwner);
        }
        Ok(())
    }

    /// A subscription ends with the person's last role.
    pub(crate) fn drop_stale_subscriptions(&self, project: Id) -> Result<(), Error> {
        self.db.execute(
            "DELETE FROM subscription WHERE project_id = ?1
             AND person_id NOT IN (SELECT person_id FROM project_role WHERE project_id = ?1)",
            [project],
        )?;
        Ok(())
    }

    /// Gives or changes a role and its end (`Some`), or removes it (`None`). Every refusal comes
    /// before the first change.
    pub(crate) fn set_role(
        &self,
        event: Record,
        by: Id,
        project: Id,
        person: Id,
        given: Option<(Role, Option<Time>)>,
        may_be_ownerless: bool,
    ) -> Result<(), Error> {
        if let Some((role, Some(ends))) = given {
            if role == Role::Owner {
                return Err(Error::InvalidInput("an owner's role has no end"));
            }
            if ends <= self.now || ends.millis() - self.now.millis() > FURTHEST_END_MILLIS {
                return Err(Error::InvalidInput("a role ends later than now, within five years"));
            }
        }
        let open: bool =
            self.db.query_row("SELECT EXISTS (SELECT 1 FROM person WHERE id = ?1 AND closed_at IS NULL)", [person], |r| r.get(0))?;
        let before = self.own_grant(person, project)?;
        // Removing what only a group gives would change nothing: said, rather than done for nothing.
        if given.is_none() && before.is_none() && self.role(person, project)?.is_some() {
            return Err(Error::ThroughGroup);
        }
        // A closed account is given nothing; it can still be removed.
        if given.is_some() && !open || given.is_none() && before.is_none() {
            return Err(Error::NotFound);
        }
        if given == before {
            return Ok(());
        }
        let action = match (before, given) {
            (None, _) => Action::RoleGranted,
            (Some((was, _)), Some((is, _))) if was == is => Action::RoleEndChanged,
            (Some(_), Some(_)) => Action::RoleChanged,
            (Some(_), None) => Action::RoleRemoved,
        };
        self.change(|| {
            self.keeping_an_owner(project, may_be_ownerless, || {
                match given {
                    Some(given) => self.write_grant(project, person, given, by, event.as_administrator)?,
                    None => {
                        self.db.execute("DELETE FROM project_grant WHERE project_id = ?1 AND person_id = ?2", [project, person])?;
                        self.drop_stale_subscriptions(project)?;
                    }
                }
                Ok(())
            })?;
            let role = given.or(before).map(|(role, _)| role);
            let ends_at = given.and_then(|(_, ends)| ends);
            self.record(&Record { action, project: Some(project), person: Some(person), role, ends_at, ..event })
        })
    }

    /// Checks the administrator role. It gives no right on any project.
    pub fn administrator(&'t self, actor: &Actor) -> Result<Administration<'t>, Error> {
        administers(&self.db, actor)?;
        Ok(Administration { tx: self, actor: *actor })
    }

    /// Gives or takes the administrator role as the group at the identity provider says, and logs
    /// each change. Who the operator named is not touched.
    pub(crate) fn follow_admin_group(&self, person: Id, member: bool, interface: Interface) -> Result<(), Error> {
        let (from, to, action) = if member {
            ("member", "group_admin", Action::AdministratorGrantedByGroup)
        } else {
            ("group_admin", "member", Action::AdministratorRemovedByGroup)
        };
        self.change(|| {
            let changed =
                self.db.execute("UPDATE person SET server_role = ?3 WHERE id = ?1 AND server_role = ?2", params![person, from, to])?;
            if changed == 1 {
                self.record(&Record { person: Some(person), ..Record::new(action, interface) })?;
            }
            Ok(())
        })
    }
}

impl Proof<'_> {
    /// The project the answer is about.
    pub fn project(&self) -> Id {
        self.project
    }

    pub(crate) fn need(&self, right: Right) -> Result<(), Error> {
        // A proof of a right holds for the lesser ones.
        if right.needs() <= self.right.needs() { Ok(()) } else { Err(Error::Forbidden) }
    }

    pub(crate) fn record(&self, action: Action) -> Record {
        Record { project: Some(self.project), ..Record::by(action, &self.actor) }
    }

    /// Gives or changes a role. The proof is used up: the change may be to one's own role.
    pub fn grant(self, person: Id, role: Role) -> Result<(), Error> {
        self.give(person, (role, None))
    }

    /// As [`Proof::grant`], for a role that ends by itself at `ends`.
    pub fn grant_until(self, person: Id, role: Role, ends: Time) -> Result<(), Error> {
        self.give(person, (role, Some(ends)))
    }

    fn give(self, person: Id, given: (Role, Option<Time>)) -> Result<(), Error> {
        self.need(Right::Manage)?;
        self.tx.set_role(Record::by(Action::RoleGranted, &self.actor), self.actor.person, self.project, person, Some(given), false)
    }

    /// Removes a person and their subscription. The proof is used up.
    pub fn remove(self, person: Id) -> Result<(), Error> {
        self.need(Right::Manage)?;
        self.tx.set_role(Record::by(Action::RoleRemoved, &self.actor), self.actor.person, self.project, person, None, false)
    }
}

impl Administration<'_> {
    pub(crate) fn record(&self, action: Action) -> Record {
        Record { as_administrator: true, ..Record::by(action, &self.actor) }
    }

    fn set_role(&self, project: Id, person: Id, given: Option<(Role, Option<Time>)>, may_be_ownerless: bool) -> Result<(), Error> {
        let exists: bool = self.tx.db.query_row("SELECT EXISTS (SELECT 1 FROM project WHERE id = ?1)", [project], |r| r.get(0))?;
        if !exists {
            return Err(Error::NotFound);
        }
        self.tx.set_role(self.record(Action::RoleGranted), self.actor.person, project, person, given, may_be_ownerless)
    }

    /// Gives or changes a role, one's own included. `may_be_ownerless` says explicitly that the
    /// project may be left without an owner.
    pub fn grant(&self, project: Id, person: Id, role: Role, may_be_ownerless: bool) -> Result<(), Error> {
        self.set_role(project, person, Some((role, None)), may_be_ownerless)
    }

    /// As [`Administration::grant`], for a role that ends by itself at `ends`.
    pub fn grant_until(&self, project: Id, person: Id, role: Role, ends: Time, may_be_ownerless: bool) -> Result<(), Error> {
        self.set_role(project, person, Some((role, Some(ends))), may_be_ownerless)
    }

    pub fn remove(&self, project: Id, person: Id, may_be_ownerless: bool) -> Result<(), Error> {
        self.set_role(project, person, None, may_be_ownerless)
    }

    /// Closes an account: every token and session stops working at once, and the app is told at
    /// its next refresh. What the person shared stays.
    pub fn close_account(&self, person: Id) -> Result<(), Error> {
        self.tx.change(|| {
            let db = &self.tx.db;
            let closed: Option<bool> =
                db.query_row("SELECT closed_at IS NOT NULL FROM person WHERE id = ?1", [person], |r| r.get(0)).optional()?;
            match closed {
                None => Err(Error::NotFound),
                Some(true) => Ok(()),
                Some(false) => {
                    db.execute("UPDATE person SET closed_at = ?2 WHERE id = ?1", params![person, self.tx.now])?;
                    db.execute("DELETE FROM session WHERE person_id = ?1", [person])?;
                    self.tx.record(&Record { person: Some(person), ..self.record(Action::AccountClosed) })
                }
            }
        })
    }

    /// Opens a closed account again. The person keeps the roles they had on projects, and nothing
    /// that was signed in: an app that has not asked since the closing was never told of it, and
    /// its tokens must not open anything again. The administrator role is not given back: the
    /// group says it again at the next sign-in, or the operator does.
    pub fn reopen_account(&self, person: Id) -> Result<(), Error> {
        self.tx.change(|| {
            let db = &self.tx.db;
            let sql = "SELECT closed_at IS NOT NULL, erased_at IS NOT NULL FROM person WHERE id = ?1";
            let found: Option<(bool, bool)> = db.query_row(sql, [person], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            match found {
                None => Err(Error::NotFound),
                Some((false, _)) => Ok(()),
                Some((true, true)) => Err(Error::Erased),
                Some((true, false)) => {
                    db.execute("UPDATE person SET closed_at = NULL, server_role = 'member' WHERE id = ?1", [person])?;
                    let devices = db
                        .prepare("SELECT id FROM device WHERE person_id = ?1 AND revoked_at IS NULL")?
                        .query_map([person], |r| r.get(0))?
                        .collect::<Result<Vec<Id>, _>>()?;
                    for device in devices {
                        self.tx.revoke(device)?;
                    }
                    self.tx.record(&Record { person: Some(person), ..self.record(Action::AccountReopened) })
                }
            }
        })
    }

    /// Signs a person out of all their devices and browsers.
    pub fn revoke_devices(&self, person: Id) -> Result<(), Error> {
        let sql = "SELECT EXISTS (SELECT 1 FROM person WHERE id = ?1)";
        if !self.tx.db.query_row(sql, [person], |r| r.get::<_, bool>(0))? {
            return Err(Error::NotFound);
        }
        self.tx.change(|| {
            let devices = self
                .tx
                .db
                .prepare("SELECT id FROM device WHERE person_id = ?1 AND revoked_at IS NULL")?
                .query_map([person], |r| r.get(0))?
                .collect::<Result<Vec<Id>, _>>()?;
            for device in devices {
                self.tx.revoke(device)?;
                self.tx.record(&Record { person: Some(person), target_device: Some(device), ..self.record(Action::DeviceRevoked) })?;
            }
            for session in self.tx.end_sessions_of(person)? {
                self.tx.record(&Record { person: Some(person), session: Some(session), ..self.record(Action::SignedOut) })?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, params};

    use super::*;

    /// Asked at every request: it goes to the person's own rows, through an index each time, and
    /// never walks a table.
    #[test]
    fn the_role_of_a_person_is_found_without_reading_everybody() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&mut db).unwrap();
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {EFFECTIVE}")).unwrap();
        let plan: Vec<String> = statement.query_map(params![1, 2], |r| r.get(3)).unwrap().collect::<Result<_, _>>().unwrap();
        for table in ["project_grant", "g", "m", "project_role"] {
            assert!(!plan.iter().any(|step| step == &format!("SCAN {table}")), "{plan:?}");
        }
        assert!(plan.iter().filter(|step| step.starts_with("SEARCH")).count() >= 3, "{plan:?}");
        assert!(!plan.iter().any(|step| step.contains("TEMP B-TREE")), "{plan:?}");

        // Asked before everything else: it reads the index of the ends, and no grant without one.
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {DUE}")).unwrap();
        let plan: Vec<String> = statement.query_map(params![1], |r| r.get(3)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(plan.iter().any(|step| step.contains("USING COVERING INDEX project_grant_end (ends_at<?)")), "{plan:?}");
    }

    /// The server looks at an end in one place: [`Store::transaction`] removes what is past before its
    /// work starts. So a file that newly names the tables of the roles is looked at here: it reads them
    /// inside a transaction, never through [`crate::Store::read`], or from a copy it first cleared with
    /// [`forget_ended_roles`], as the export does. Anywhere else a role that ended would still stand.
    /// `journal.rs` names projects for [`crate::Store::own_piece`] too, which removes what is due first.
    #[test]
    fn the_roles_are_read_only_where_the_past_ones_are_gone() {
        const LOOKED_AT: [&str; 9] =
            ["access.rs", "backup.rs", "erasure.rs", "export.rs", "journal.rs", "lifecycle.rs", "meetings.rs", "members.rs", "rights.rs"];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in std::fs::read_dir(src).unwrap() {
            let file = file.unwrap().path();
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let names = ["project_grant", "project_role"].iter().any(|table| text.contains(table));
            assert!(!names || LOOKED_AT.contains(&name.as_str()), "{name} reads roles: is it inside a transaction?");
            assert!(!(names && text.contains(concat!("self.", "read("))), "{name} reads roles outside a transaction");
        }
    }
}
