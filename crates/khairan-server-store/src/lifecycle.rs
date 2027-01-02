//! A project's end: archived, reopened, deleted. Its owners decide; an administrator only deletes
//! one that no owner is left to decide about, and sees nothing of it on the way.

use rusqlite::params;

use crate::audit::{Action, Record};
use crate::{Administration, Error, FileHash, Id, Proof, Right, Tx};

impl Tx<'_> {
    /// The project and all that belongs to it, at once. The log keeps the ids. The files go after
    /// the commit, as after a withdrawal, unless another entry holds the same bytes: a crash in
    /// between leaves unused files, which the next start removes.
    fn delete_project(&self, project: Id, event: Record) -> Result<(), Error> {
        self.change(|| {
            let files = self
                .db
                .prepare(
                    "SELECT file_hash FROM shared_meeting WHERE project_id = ?1
                     UNION SELECT file_hash FROM project_template WHERE project_id = ?1",
                )?
                .query_map([project], |r| r.get(0))?
                .collect::<Result<Vec<FileHash>, _>>()?;
            self.files.borrow_mut().extend(files);
            for sql in [
                "DELETE FROM shared_meeting WHERE project_id = ?1",
                "DELETE FROM project_template WHERE project_id = ?1",
                "DELETE FROM subscription WHERE project_id = ?1",
                "DELETE FROM project_grant WHERE project_id = ?1",
                "DELETE FROM group_grant WHERE project_id = ?1",
                "DELETE FROM project WHERE id = ?1",
            ] {
                self.db.execute(sql, [project])?;
            }
            self.record(&event)
        })
    }
}

impl Proof<'_> {
    /// Refuses what would add to an archived project. Asked in the transaction that writes.
    pub(crate) fn takes_new(&self) -> Result<(), Error> {
        let sql = "SELECT archived_at IS NOT NULL FROM project WHERE id = ?1";
        let archived: bool = self.tx.db.query_row(sql, [self.project], |r| r.get(0))?;
        if archived { Err(Error::Archived) } else { Ok(()) }
    }

    fn set_archived(&self, archived: bool) -> Result<(), Error> {
        self.need(Right::Manage)?;
        let action = if archived { Action::ProjectArchived } else { Action::ProjectReopened };
        let at = archived.then_some(self.tx.now);
        // Only what changes is written, and logged.
        let sql = "UPDATE project SET archived_at = ?2 WHERE id = ?1 AND (archived_at IS NULL) = (?2 IS NOT NULL)";
        self.tx.change(|| {
            if self.tx.db.execute(sql, params![self.project, at])? == 1 {
                self.tx.record(&self.record(action))?;
            }
            Ok(())
        })
    }

    /// Read, subscribed to and synced as before, and takes nothing new.
    pub fn archive(&self) -> Result<(), Error> {
        self.set_archived(true)
    }

    pub fn reopen(&self) -> Result<(), Error> {
        self.set_archived(false)
    }

    /// Deletes the project. The proof is used up.
    pub fn delete(self) -> Result<(), Error> {
        self.need(Right::Manage)?;
        self.tx.delete_project(self.project, self.record(Action::ProjectDeleted))
    }
}

impl Administration<'_> {
    /// Deletes a project that no owner with an open account is left to delete. An owner who has not
    /// signed in for long still has an open account.
    pub fn delete_project(&self, project: Id) -> Result<(), Error> {
        let sql = "SELECT EXISTS (SELECT 1 FROM project WHERE id = ?1)";
        let exists: bool = self.tx.db.query_row(sql, [project], |r| r.get(0))?;
        let owned = self.tx.has_owner(project)?;
        if !exists {
            return Err(Error::NotFound);
        }
        if owned {
            return Err(Error::HasOwner);
        }
        self.tx.delete_project(project, Record { project: Some(project), ..self.record(Action::ProjectDeleted) })
    }
}
