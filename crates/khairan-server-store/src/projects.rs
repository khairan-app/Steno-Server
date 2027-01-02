//! A whole project shared in one file, and the template it brings. Everything here asks for a [`Proof`].

use std::collections::HashMap;
use std::fs::File;

use rusqlite::{OptionalExtension, params};

use crate::audit::Action;
use crate::files::Staged;
use crate::meetings::Change;
use crate::{Actor, CheckedMeeting, Error, FileHash, Id, Proof, Right, Role, SAME_MEETING, Shared, Store, Time, Tx};

/// A project file that passed the upload checks, as the files the server keeps of it: the template, a project
/// file without a meeting, and each meeting as if it had been sent alone.
///
/// As for a [`CheckedMeeting`], the store checks nothing of it: `khairan_file::check_project` of
/// `khairan-server` makes one and nothing else, which `clippy.toml` sees to.
pub struct CheckedProject {
    template: Vec<u8>,
    template_hash: FileHash,
    meetings: Vec<CheckedMeeting>,
}

impl CheckedProject {
    /// The files of a project, which passed every check. **Nothing is checked here**: only the function that
    /// checks a file may call this.
    pub fn new(template: Vec<u8>, meetings: Vec<CheckedMeeting>) -> Self {
        Self { template_hash: FileHash::of(&template), template, meetings }
    }

    /// Nothing is checked. Not in the server that is built for use: the feature is for tests.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn for_tests(template: Vec<u8>, meetings: Vec<CheckedMeeting>) -> Self {
        Self::new(template, meetings)
    }
}

impl std::fmt::Debug for CheckedProject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckedProject").field("meetings", &self.meetings.len()).finish_non_exhaustive()
    }
}

/// The answer to a project shared whole.
#[derive(Clone, Debug)]
pub struct SharedProject {
    /// Whether its template is now the project's: only an owner sets it.
    pub template_taken: bool,
    /// In the order of the file.
    pub meetings: Vec<Shared>,
}

impl Store {
    /// Shares every meeting of the file as if the person had sent them one by one, and takes its template from
    /// an owner: all of it, or nothing.
    ///
    /// The files are written and flushed between two transactions, under names that nothing knows: thousands of
    /// them would make everybody wait. The first transaction refuses what can be before the disk is touched; the
    /// second asks everything again, rights included, and is the one that decides. What a refusal leaves on the
    /// disk is removed before this returns. `clock` is asked at each.
    pub fn share_project(
        &self,
        clock: impl Fn() -> Time,
        actor: &Actor,
        project: Id,
        file: &CheckedProject,
    ) -> Result<SharedProject, Error> {
        let missing = self.transaction(clock(), |tx| {
            let proof = tx.authorize(actor, project, Right::Contribute)?;
            let changes = proof.changes_of(file)?;
            let template = (proof.role == Role::Owner && proof.template()? != Some(file.template_hash)).then_some(None);
            let meetings = (0..).zip(&changes).filter(|(_, change)| !matches!(change, Change::Nothing(_))).map(|(n, _)| Some(n));
            Ok(template.into_iter().chain(meetings).collect::<Vec<Option<usize>>>())
        })?;
        let files = missing.into_iter().map(|which| match which {
            Some(n) => (file.meetings[n].hash, file.meetings[n].bytes.as_slice()),
            None => (file.template_hash, file.template.as_slice()),
        });
        let staged = self.files.stage(files.map(|(hash, bytes)| self.room_for(bytes.len()).map(|()| (hash, bytes))))?;
        self.transaction(clock(), |tx| tx.authorize(actor, project, Right::Contribute)?.share_whole(file, &staged))
    }

    /// The template of a project, open, for one of its members. **The only way to its bytes**, which hold the
    /// project's base context: as for a meeting, the file is returned once its audit event is on disk.
    pub fn read_template_file(&self, now: Time, actor: &Actor, project: Id) -> Result<(FileHash, File), Error> {
        self.transaction(now, |tx| tx.authorize(actor, project, Right::Read)?.fetch_template())
    }
}

impl Tx<'_> {
    pub(crate) fn template_of(&self, project: Id) -> Result<Option<FileHash>, Error> {
        let sql = "SELECT file_hash FROM project_template WHERE project_id = ?1";
        Ok(self.db.query_row(sql, [project], |r| r.get(0)).optional()?)
    }
}

impl Proof<'_> {
    /// Whether a project file would be taken, as far as that can be told without it: asked before a file is
    /// received. Sharing asks again, in the transaction that writes.
    pub fn may_share_project(&self) -> Result<(), Error> {
        self.need(Right::Contribute)?;
        self.takes_new()
    }

    /// The file of the project's template, to answer a request whose `etag` still holds without a read; `None`
    /// when no owner sent one.
    pub fn template(&self) -> Result<Option<FileHash>, Error> {
        self.tx.template_of(self.project)
    }

    /// Only [`Store::read_template_file`] calls this, so that the file leaves after the commit.
    fn fetch_template(&self) -> Result<(FileHash, File), Error> {
        let hash = self.template()?.ok_or(Error::NotFound)?;
        let file = self.tx.store.files.open_read(hash)?;
        self.tx.record(&self.record(Action::TemplateFetched))?;
        Ok((hash, file))
    }

    /// What the file does to each of the person's entries, once it is known that all of it may be done. What
    /// the file adds and replaces counts as a whole, so that the order of its meetings decides nothing.
    fn changes_of(&self, file: &CheckedProject) -> Result<Vec<Change>, Error> {
        self.may_share_project()?;
        let (mut changes, mut created, mut added, mut replaced) = (Vec::with_capacity(file.meetings.len()), 0, 0_u64, 0_u64);
        for meeting in &file.meetings {
            let change = self.change_of(meeting)?;
            match &change {
                Change::Create => (created, added) = (created + 1, added.saturating_add(meeting.size())),
                Change::Update(old) => {
                    (added, replaced) = (added.saturating_add(meeting.size()), replaced.saturating_add(old.size));
                }
                Change::Nothing(_) => {}
            }
            changes.push(change);
        }
        if created > 0 {
            self.has_places(created)?;
        }
        self.within_limits(added, Some(replaced), true)?;
        Ok(changes)
    }

    fn share_whole(&self, file: &CheckedProject, staged: &Staged<'_>) -> Result<SharedProject, Error> {
        let changes = self.changes_of(file)?;
        let template_taken = self.role == Role::Owner;
        self.tx.change(|| {
            if template_taken {
                self.take_template(file, staged)?;
            }
            let mut meetings = Vec::with_capacity(changes.len());
            for (change, meeting) in changes.iter().zip(&file.meetings) {
                meetings.push(self.apply(change, meeting, Some(staged))?);
            }
            self.tx.store.files.flush()?;
            self.link(&mut meetings)?;
            Ok(SharedProject { template_taken, meetings })
        })
    }

    /// Sets or replaces the template, with its event each time an owner sends one.
    fn take_template(&self, file: &CheckedProject, staged: &Staged<'_>) -> Result<(), Error> {
        let before = self.template()?;
        if before != Some(file.template_hash) {
            before.inspect(|file| self.tx.let_go(*file));
            self.tx.keep_file(file.template_hash, &file.template, Some(staged))?;
            self.tx.db.execute(
                "INSERT INTO project_template (project_id, file_hash) VALUES (?1, ?2)
                 ON CONFLICT (project_id) DO UPDATE SET file_hash = excluded.file_hash",
                params![self.project, file.template_hash],
            )?;
        }
        self.tx.record(&self.record(Action::TemplateTaken))
    }

    /// Says with each of these the other entries of the same meeting in this project. All are read at once: one
    /// query each would walk the project as many times.
    fn link(&self, shared: &mut [Shared]) -> Result<(), Error> {
        if shared.is_empty() {
            return Ok(());
        }
        let mut same: HashMap<Id, Vec<Id>> = HashMap::new();
        let sql = "SELECT share_id, id FROM shared_meeting WHERE project_id = ?1 ORDER BY id";
        for row in self.tx.db.prepare(sql)?.query_map([self.project], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (share_id, id): (Id, Id) = row?;
            same.entry(share_id).or_default().push(id);
        }
        for one in shared {
            let others = same.get(&one.share_id).into_iter().flatten().filter(|id| **id != one.id);
            one.same_as = others.take(SAME_MEETING).copied().collect();
        }
        Ok(())
    }
}
