//! The groups of the directory that an administrator chose, and the roles they give (#38, #90).
//!
//! The server knows no other group: of what the provider says a person is in, only these are kept.
//! A role given to a group is one event, however many are in it. A person who joins or leaves a
//! group that holds a role makes one event in each project where their own role changes, so that
//! its owners see who the directory let in (#90).

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, params};

use crate::audit::{Action, Record, Source};
use crate::value::Time;
use crate::{Actor, Administration, Error, Id, Interface, Named, Proof, Right, Role, Store, Tx, cleaned};

/// Groups an administrator can choose.
const MOST_CHOSEN: i64 = 500;

/// The longest value of a group: what a sign-in reads of one.
const VALUE_CHARS: usize = 256;

/// A group, as an administrator lists it.
pub struct AdminGroup {
    pub id: Id,
    /// What the provider sends for it.
    pub value: String,
    /// What people read.
    pub name: String,
    /// How many of those who signed in here are in it.
    pub known: u32,
    /// In how many projects it has a role.
    pub projects: u32,
}

/// The role a group has in a project.
pub struct GroupRole {
    pub id: Id,
    pub name: String,
    pub role: Role,
    pub granted_by: Named,
    pub granted_at: Time,
    pub by_administrator: bool,
}

// Names and values stay out: what is printed may end up in a log.
impl std::fmt::Debug for AdminGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminGroup").field("id", &self.id).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for GroupRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupRole").field("id", &self.id).finish_non_exhaustive()
    }
}

/// A group's name as it is kept.
fn group_name(name: &str) -> Result<String, Error> {
    let name = cleaned(name, usize::MAX);
    if name.is_empty() || name.chars().count() > 120 {
        return Err(Error::InvalidInput("a group name is one line of 1 to 120 characters"));
    }
    Ok(name)
}

impl Tx<'_> {
    /// Keeps which of the chosen groups the person is in, of all those the provider says, and logs
    /// each role that changes by it.
    pub(crate) fn follow_groups(&self, person: Id, said: &[String], interface: Interface, source: Source) -> Result<(), Error> {
        // Kept even when nothing changes: what is shown of somebody's groups is as old as this.
        self.change(|| {
            self.db.execute("UPDATE person SET groups_at = ?2 WHERE id = ?1", params![person, self.now])?;
            Ok(())
        })?;
        let chosen: Vec<(Id, String)> = self
            .db
            .prepare("SELECT id, value FROM directory_group")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let now: BTreeSet<Id> = chosen.into_iter().filter(|(_, value)| said.contains(value)).map(|(id, _)| id).collect();
        let before: BTreeSet<Id> = self
            .db
            .prepare("SELECT group_id FROM group_member WHERE person_id = ?1")?
            .query_map([person], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        if now == before {
            return Ok(());
        }
        // In each project where a group that changed has a role, the highest role such a group has
        // there, joined and left apart, with the person's role before.
        let mut touched = std::collections::BTreeMap::new();
        let mut granted = self.db.prepare("SELECT project_id, role FROM group_grant WHERE group_id = ?1")?;
        for (group, joined) in now.difference(&before).map(|g| (*g, true)).chain(before.difference(&now).map(|g| (*g, false))) {
            let rows = granted.query_map([group], |r| Ok((r.get::<_, Id>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (project, role) = row?;
                let role = Role::named(&role)?;
                let changed: &mut [Option<(Role, Id)>; 2] = touched.entry(project).or_default();
                let side = &mut changed[usize::from(joined)];
                if side.is_none_or(|(highest, _)| highest < role) {
                    *side = Some((role, group));
                }
            }
        }
        let mut roles = Vec::with_capacity(touched.len());
        for (project, changed) in touched {
            roles.push((project, self.role(person, project)?, changed));
        }
        self.change(|| {
            for group in before.difference(&now) {
                self.db.execute("DELETE FROM group_member WHERE person_id = ?1 AND group_id = ?2", [person, *group])?;
            }
            for group in now.difference(&before) {
                self.db.execute("INSERT INTO group_member (person_id, group_id) VALUES (?1, ?2)", [person, *group])?;
            }
            for (project, was, [left, joined]) in roles {
                let is = self.role(person, project)?;
                if is == was {
                    continue;
                }
                let (action, role) = match (was, is) {
                    (None, is) => (Action::RoleGainedByGroup, is),
                    (was, None) => (Action::RoleLostByGroup, was),
                    (_, is) => (Action::RoleChangedByGroup, is),
                };
                let by = if is > was { joined } else { left };
                if is < was {
                    self.drop_stale_subscriptions(project)?;
                }
                self.record(&Record {
                    project: Some(project),
                    person: Some(person),
                    role,
                    group: by.map(|(_, group)| group),
                    source: Some(source),
                    ..Record::new(action, interface)
                })?;
            }
            Ok(())
        })
    }

    /// Gives a group a role (`Some`), or removes it (`None`).
    fn set_group_role(&self, event: Record, project: Id, group: Id, role: Option<Role>, may_be_ownerless: bool) -> Result<(), Error> {
        let Some(by) = event.actor else { return Err(Error::Corrupt("a role given by nobody")) };
        let exists: bool = self.db.query_row("SELECT EXISTS (SELECT 1 FROM directory_group WHERE id = ?1)", [group], |r| r.get(0))?;
        let before: Option<String> = self
            .db
            .query_row("SELECT role FROM group_grant WHERE project_id = ?1 AND group_id = ?2", [project, group], |r| r.get(0))
            .optional()?;
        let before = before.map(|name| Role::named(&name)).transpose()?;
        if !exists || role.is_none() && before.is_none() {
            return Err(Error::NotFound);
        }
        if role == before {
            return Ok(());
        }
        let action = match (before, role) {
            (None, _) => Action::GroupRoleGranted,
            (Some(_), Some(_)) => Action::GroupRoleChanged,
            (Some(_), None) => Action::GroupRoleRemoved,
        };
        let own_before = self.role(by, project)?;
        self.change(|| {
            self.keeping_an_owner(project, may_be_ownerless, || {
                match role {
                    Some(role) => {
                        self.db.execute(
                            "INSERT INTO group_grant (project_id, group_id, role, granted_by, granted_at, by_administrator)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                             ON CONFLICT (project_id, group_id) DO UPDATE SET role = excluded.role, granted_by = excluded.granted_by,
                                 granted_at = excluded.granted_at, by_administrator = by_administrator OR excluded.by_administrator",
                            params![project, group, role.name(), by, self.now, event.as_administrator],
                        )?;
                    }
                    None => {
                        self.db.execute("DELETE FROM group_grant WHERE project_id = ?1 AND group_id = ?2", [project, group])?;
                    }
                }
                self.drop_stale_subscriptions(project)
            })?;
            let event = Record { action, project: Some(project), group: Some(group), role: role.or(before), ..event };
            self.record(&event)?;
            // Who lets themselves in through a group is shown by name, as one who names themselves.
            let own = self.role(by, project)?;
            if own > own_before {
                let action = if own_before.is_none() { Action::RoleGainedByGroup } else { Action::RoleChangedByGroup };
                self.record(&Record { action, person: Some(by), role: own, ..event })?;
            }
            Ok(())
        })
    }

    fn group_roles(&self, project: Id) -> Result<Vec<GroupRole>, Error> {
        let sql = "SELECT d.id, d.name, g.role, b.id, iif(b.erased_at IS NULL, b.name, NULL), g.granted_at, g.by_administrator
                   FROM group_grant g JOIN directory_group d ON d.id = g.group_id JOIN person b ON b.id = g.granted_by
                   WHERE g.project_id = ?1 ORDER BY d.name, d.id";
        let mut statement = self.db.prepare(sql)?;
        let rows = statement.query_map([project], |r| {
            let by = Named { id: r.get(3)?, name: r.get(4)? };
            Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?, by, r.get(5)?, r.get(6)?))
        })?;
        rows.map(|row| {
            let (id, name, role, granted_by, granted_at, by_administrator) = row?;
            Ok(GroupRole { id, name, role: Role::named(&role)?, granted_by, granted_at, by_administrator })
        })
        .collect()
    }

    /// The chosen groups the person is in, at most the 100 the app accepts.
    pub fn my_groups(&self, actor: &Actor) -> Result<Vec<Named>, Error> {
        self.check_actor(actor)?;
        self.named_groups(
            "SELECT d.id, d.name FROM group_member m JOIN directory_group d ON d.id = m.group_id
             WHERE m.person_id = ?1 ORDER BY d.name, d.id LIMIT 100",
            [actor.person],
        )
    }

    fn named_groups(&self, sql: &str, values: impl rusqlite::Params) -> Result<Vec<Named>, Error> {
        let mut statement = self.db.prepare(sql)?;
        let groups = statement.query_map(values, |r| Ok(Named { id: r.get(0)?, name: r.get(1)? }))?;
        Ok(groups.collect::<Result<_, _>>()?)
    }
}

impl Store {
    /// Which of these values are a chosen group's: what a sign-in may hold on to until it ends.
    pub fn chosen_among(&self, mut said: Vec<String>) -> Result<Vec<String>, Error> {
        let chosen: Vec<String> = self.read(|db| {
            let values = db.prepare("SELECT value FROM directory_group")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
            Ok(values)
        })?;
        said.retain(|value| chosen.contains(value));
        Ok(said)
    }
}

impl Proof<'_> {
    /// The groups that have a role here.
    pub fn groups(&self) -> Result<Vec<GroupRole>, Error> {
        self.tx.group_roles(self.project)
    }

    /// The groups that can be given a role: only for who may give one.
    pub fn chosen_groups(&self) -> Result<Vec<Named>, Error> {
        self.need(Right::Manage)?;
        self.tx.named_groups("SELECT id, name FROM directory_group ORDER BY name, id", [])
    }

    /// Gives a group a role, or changes it. The proof is used up.
    pub fn grant_group(self, group: Id, role: Role) -> Result<(), Error> {
        self.need(Right::Manage)?;
        let event = Record::by(Action::GroupRoleGranted, &self.actor);
        self.tx.set_group_role(event, self.project, group, Some(role), false)
    }

    pub fn remove_group_role(self, group: Id) -> Result<(), Error> {
        self.need(Right::Manage)?;
        let event = Record::by(Action::GroupRoleRemoved, &self.actor);
        self.tx.set_group_role(event, self.project, group, None, false)
    }
}

impl Administration<'_> {
    /// Chooses a group of the directory, by the value the provider sends for it, compared as it is.
    /// Who is in it is learnt at their next sign-in, or when the directory is next asked.
    pub fn add_group(&self, value: &str, name: &str) -> Result<Id, Error> {
        let name = group_name(name)?;
        if value.is_empty() || value.chars().count() > VALUE_CHARS || cleaned(value, usize::MAX) != value {
            return Err(Error::InvalidInput("a group's value is one line of 1 to 256 characters"));
        }
        let (chosen, taken): (i64, bool) =
            self.tx.db.query_row("SELECT count(*), count(*) FILTER (WHERE value = ?1) > 0 FROM directory_group", [value], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        if taken {
            return Err(Error::Conflict);
        }
        if chosen >= MOST_CHOSEN {
            return Err(Error::LimitReached);
        }
        let id = Id::random()?;
        self.tx.change(|| {
            self.tx.db.execute("INSERT INTO directory_group (id, value, name) VALUES (?1, ?2, ?3)", params![id, value, name])?;
            self.tx.record(&Record { group: Some(id), ..self.record(Action::GroupAdded) })
        })?;
        Ok(id)
    }

    pub fn rename_group(&self, group: Id, name: &str) -> Result<(), Error> {
        let name = group_name(name)?;
        let was: Option<String> =
            self.tx.db.query_row("SELECT name FROM directory_group WHERE id = ?1", [group], |r| r.get(0)).optional()?;
        if was.ok_or(Error::NotFound)? == name {
            return Ok(());
        }
        self.tx.change(|| {
            self.tx.db.execute("UPDATE directory_group SET name = ?2 WHERE id = ?1", params![group, name])?;
            self.tx.record(&Record { group: Some(group), ..self.record(Action::GroupRenamed) })
        })
    }

    /// Takes a group off the list, with the roles it gave. `may_be_ownerless` says explicitly that
    /// a project may be left without an owner.
    pub fn remove_group(&self, group: Id, may_be_ownerless: bool) -> Result<(), Error> {
        let exists: bool = self.tx.db.query_row("SELECT EXISTS (SELECT 1 FROM directory_group WHERE id = ?1)", [group], |r| r.get(0))?;
        if !exists {
            return Err(Error::NotFound);
        }
        let projects = self
            .tx
            .db
            .prepare("SELECT project_id FROM group_grant WHERE group_id = ?1")?
            .query_map([group], |r| r.get(0))?
            .collect::<Result<Vec<Id>, _>>()?;
        self.tx.change(|| {
            for project in projects {
                let event = self.record(Action::GroupRoleRemoved);
                self.tx.set_group_role(event, project, group, None, may_be_ownerless)?;
            }
            self.tx.db.execute("DELETE FROM group_member WHERE group_id = ?1", [group])?;
            self.tx.db.execute("DELETE FROM directory_group WHERE id = ?1", [group])?;
            self.tx.record(&Record { group: Some(group), ..self.record(Action::GroupRemoved) })
        })
    }

    pub fn groups(&self) -> Result<Vec<AdminGroup>, Error> {
        let sql = "SELECT d.id, d.value, d.name,
                     (SELECT count(*) FROM group_member m WHERE m.group_id = d.id),
                     (SELECT count(*) FROM group_grant g WHERE g.group_id = d.id)
                   FROM directory_group d ORDER BY d.name, d.id";
        let mut statement = self.tx.db.prepare(sql)?;
        let groups = statement.query_map([], |r| {
            Ok(AdminGroup { id: r.get(0)?, value: r.get(1)?, name: r.get(2)?, known: r.get(3)?, projects: r.get(4)? })
        })?;
        Ok(groups.collect::<Result<_, _>>()?)
    }

    fn project_is_there(&self, project: Id) -> Result<(), Error> {
        let sql = "SELECT EXISTS (SELECT 1 FROM project WHERE id = ?1)";
        let exists: bool = self.tx.db.query_row(sql, [project], |r| r.get(0))?;
        if exists { Ok(()) } else { Err(Error::NotFound) }
    }

    pub fn grant_group(&self, project: Id, group: Id, role: Role, may_be_ownerless: bool) -> Result<(), Error> {
        self.project_is_there(project)?;
        self.tx.set_group_role(self.record(Action::GroupRoleGranted), project, group, Some(role), may_be_ownerless)
    }

    pub fn remove_group_role(&self, project: Id, group: Id, may_be_ownerless: bool) -> Result<(), Error> {
        self.project_is_there(project)?;
        self.tx.set_group_role(self.record(Action::GroupRoleRemoved), project, group, None, may_be_ownerless)
    }

    pub fn group_roles(&self, project: Id) -> Result<Vec<GroupRole>, Error> {
        self.project_is_there(project)?;
        self.tx.group_roles(project)
    }
}
