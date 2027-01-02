//! Moving an entry to another project: a right in each of the two.

use std::fs::File;

use crate::audit::{Action, Record};
use crate::{Error, Id, Proof, Right};

impl Proof<'_> {
    /// Whether the person may move an entry of this project at all, wherever to. [`Proof::move_to`] asks again.
    pub fn may_move(&self, entry: Id) -> Result<(), Error> {
        self.may_change(&self.entry(entry)?)
    }

    /// Puts an entry of this project in the one `to` is about, where the person contributes. It keeps its id,
    /// its file, its dates and who shared it, who alone may ask, or an owner of this project once they have left.
    /// Nothing happens when it is there already.
    ///
    /// The target takes it as it takes a new one: it is not archived and has room. `may_enter` says of the stored
    /// file whether the company still takes its title, whose rule may have changed since. It is the server that
    /// looks, and nobody is given anything of the file: that is no read, and has no event.
    ///
    /// It leaves its links behind, and the server looks for the same meeting where it goes.
    ///
    /// An event in each project says that the entry left or came, and not where: who reads the log of one may
    /// not know of the other.
    pub fn move_to(&self, entry: Id, to: &Proof<'_>, may_enter: impl FnOnce(File) -> Result<bool, Error>) -> Result<(), Error> {
        let old = self.entry(entry)?;
        self.may_change(&old)?;
        to.need(Right::Contribute)?;
        if to.project == self.project {
            return Ok(());
        }
        to.takes_new()?;
        to.has_places(1)?;
        // The person's sum and the server's do not change, and no file is written: only the project's limit can
        // refuse. The contract does not list `storage_full` for a move yet (docs/design.md, section 7).
        to.project_has_room(old.size)?;
        if !may_enter(self.tx.store.files.open_read(old.file)?)? {
            return Err(Error::ExcludedTitle);
        }
        // Whose it is, when it is somebody else's.
        let person = (old.shared_by != self.actor.person).then_some(old.shared_by);
        self.tx.change(|| {
            self.part(entry)?;
            self.tx.db.execute("UPDATE shared_meeting SET project_id = ?2 WHERE id = ?1", [entry, to.project])?;
            for (proof, action) in [(self, Action::MeetingMovedOut), (to, Action::MeetingMovedIn)] {
                self.tx.record(&Record { entry: Some(entry), share_id: Some(old.share_id), person, ..proof.record(action) })?;
            }
            to.recognise(&[entry])
        })
    }
}
