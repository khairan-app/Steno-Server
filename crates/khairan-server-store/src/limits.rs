//! How much the operator lets a project, a person and the whole server hold (#108). A limit counts
//! the size of the shared files, one entry at a time: two of the same bytes count twice, so that
//! what one person reads of it does not depend on the others. The template of a project counts in none:
//! there is one at most, of some 250 kB at worst (docs/design.md, section 4).
//!
//! With no limit set, nothing here is computed for a share.

use rusqlite::Connection;

use crate::{Actor, Error, Id, Proof, Role, Store, Tx};

/// In bytes; `None`, the default, sets none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageLimits {
    pub project: Option<u64>,
    pub person: Option<u64>,
    pub server: Option<u64>,
}

/// Which of the three refused a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Project,
    Person,
    Server,
}

/// How much is held, of a limit that is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holding {
    pub bytes: u64,
    pub limit: u64,
}

impl Store {
    /// Sets the limits, before the store serves anybody.
    pub fn limit_storage(&mut self, limits: StorageLimits) {
        self.limits = limits;
    }

    pub fn storage_limits(&self) -> StorageLimits {
        self.limits
    }

    /// What all the entries of the server hold, for the metrics: a number, and no content.
    pub fn stored_bytes(&self) -> Result<u64, Error> {
        self.read(|db| Of::Server.counted(db))
    }
}

/// Whose entries are added up.
#[derive(Clone, Copy)]
enum Of {
    Project(Id),
    Person(Id),
    Server,
}

impl Of {
    /// **The one statement that counts.** Each is answered from an index alone.
    fn counted(self, db: &Connection) -> Result<u64, Error> {
        #[cfg(test)]
        COUNTED.with(|counted| counted.set(counted.get() + 1));
        let sum = "SELECT coalesce(sum(size), 0) FROM shared_meeting";
        let held: i64 = match self {
            Self::Project(id) => db.query_row(&format!("{sum} WHERE project_id = ?1"), [id], |r| r.get(0))?,
            Self::Person(id) => db.query_row(&format!("{sum} WHERE shared_by = ?1"), [id], |r| r.get(0))?,
            Self::Server => db.query_row(sum, [], |r| r.get(0))?,
        };
        u64::try_from(held).map_err(|_negative| Error::Corrupt("the size of a shared file"))
    }
}

#[cfg(test)]
thread_local! {
    /// How many times something was added up on this thread.
    pub(crate) static COUNTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

impl Tx<'_> {
    fn holding(&self, of: Of, limit: Option<u64>) -> Result<Option<Holding>, Error> {
        limit.map(|limit| Ok(Holding { bytes: of.counted(&self.db)?, limit })).transpose()
    }

    fn fits(&self, which: Limit, of: Of, limit: Option<u64>, less: u64, more: u64) -> Result<(), Error> {
        let Some(holding) = self.holding(of, limit)? else { return Ok(()) };
        let after = holding.bytes.saturating_sub(less).saturating_add(more);
        if after > holding.limit { Err(Error::StorageFull(which)) } else { Ok(()) }
    }

    pub(crate) fn project_holding(&self, project: Id) -> Result<Option<Holding>, Error> {
        self.holding(Of::Project(project), self.store.limits.project)
    }

    /// What the person shared in every project, of their limit. It takes the person themselves:
    /// nobody is told how much another holds.
    pub fn my_storage(&self, actor: &Actor) -> Result<Option<Holding>, Error> {
        self.check_actor(actor)?;
        self.holding(Of::Person(actor.person), self.store.limits.person)
    }
}

impl Proof<'_> {
    /// What the project holds of its limit, for who may share in it.
    pub fn storage(&self) -> Result<Option<Holding>, Error> {
        // The role, not the right the proof was asked for: a page reads with `Read`.
        if self.role < Role::Contributor {
            return Ok(None);
        }
        self.tx.project_holding(self.project)
    }

    /// Refuses a file of `size` bytes, in the place of one of `replaced` bytes if any, that would
    /// pass a limit; a file no larger than the one it replaces passes none. `own` is whether the
    /// entry is the person's: an owner who updates what somebody who left had shared is not held to
    /// their own limit. Asked in the transaction that stores, before anything is written.
    pub(crate) fn within_limits(&self, size: u64, replaced: Option<u64>, own: bool) -> Result<(), Error> {
        if replaced.is_some_and(|replaced| size <= replaced) {
            return Ok(());
        }
        let limits = self.tx.store.limits;
        for (which, of, limit) in [
            (Limit::Project, Of::Project(self.project), limits.project),
            (Limit::Person, Of::Person(self.actor.person), limits.person.filter(|_| own)),
            (Limit::Server, Of::Server, limits.server),
        ] {
            self.tx.fits(which, of, limit, replaced.unwrap_or(0), size)?;
        }
        Ok(())
    }

    /// Refuses an entry of `size` bytes that is on the server already and would pass this project's limit.
    pub(crate) fn project_has_room(&self, size: u64) -> Result<(), Error> {
        self.tx.fits(Limit::Project, Of::Project(self.project), self.tx.store.limits.project, 0, size)
    }
}
