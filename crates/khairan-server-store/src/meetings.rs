//! Shared meetings, their files and subscriptions. Everything here asks for a [`Proof`].

use std::collections::HashSet;
use std::fs::File;

use rusqlite::{OptionalExtension, Row, params};

use crate::audit::{Action, Record};
use crate::files::Staged;
use crate::{Actor, Error, FileHash, Id, Proof, Right, Role, Store, Time, Tx};

/// The most entries of one project, and the most a person's manifest lists (the contract).
const PROJECT_ENTRIES: i64 = 2_000;
pub const MANIFEST_PROJECTS: i64 = 500;
pub const MANIFEST_ENTRIES: i64 = 50_000;
/// The most entries said to be of the same meeting as another (the contract).
pub const SAME_MEETING: usize = 100;

/// What the upload check read in a file it accepted.
#[derive(Clone, Copy, Debug)]
pub struct MeetingFacts {
    pub share_id: Id,
    pub exported_at: Time,
    pub transcript: bool,
    pub started_at: Option<Time>,
    pub ended_at: Option<Time>,
    /// When it was over, to compare it with others: its end or, without one, the end of its last sentence.
    pub lasted_until: Option<Time>,
}

/// A meeting file that passed the upload checks: the only thing the store takes.
///
/// The store checks nothing of a file: it takes the word of whoever makes one of these. That is
/// `khairan_file::check_meeting` of `khairan-server` and nothing else, once the file passed every rule:
/// `clippy.toml` refuses [`CheckedMeeting::new`] anywhere else.
pub struct CheckedMeeting {
    pub(crate) facts: MeetingFacts,
    pub(crate) bytes: Vec<u8>,
    /// Of the bytes: taken here, and not while a transaction makes the others wait.
    pub(crate) hash: FileHash,
}

impl CheckedMeeting {
    /// The file `bytes`, which passed every check, and what was read in it. **Nothing is checked
    /// here**: only the function that checks a file may call this.
    pub fn new(facts: MeetingFacts, bytes: Vec<u8>) -> Self {
        Self { facts, hash: FileHash::of(&bytes), bytes }
    }

    /// Nothing is checked. Not in the server that is built for use: the feature is for tests.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn for_tests(facts: MeetingFacts, bytes: Vec<u8>) -> Self {
        Self::new(facts, bytes)
    }

    /// The file the store would keep. Not in the server that is built for use: content leaves the store through what
    /// writes its event, and this is for tests.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn file_for_tests(&self) -> &[u8] {
        &self.bytes
    }

    /// What the store would write beside it. Not in the server that is built for use, as [`Self::file_for_tests`].
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn facts_for_tests(&self) -> MeetingFacts {
        self.facts
    }

    pub(crate) fn size(&self) -> u64 {
        u64::try_from(self.bytes.len()).unwrap_or(u64::MAX)
    }

    /// As the database holds it: a file is at most 32 MB.
    fn stored_size(&self) -> i64 {
        i64::try_from(self.bytes.len()).unwrap_or(i64::MAX)
    }
}

impl std::fmt::Debug for CheckedMeeting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckedMeeting").field("facts", &self.facts).finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Created,
    Updated,
    Unchanged,
}

/// The answer to a share.
#[derive(Clone, Debug)]
pub struct Shared {
    /// The contract's entry.
    pub id: Id,
    pub share_id: Id,
    pub status: Status,
    pub file: FileHash,
    /// The other entries of the same meeting in this project (`same_meeting.rs`), in the order of their ids,
    /// [`SAME_MEETING`] at most.
    pub same_as: Vec<Id>,
}

/// A project as one of its members sees it.
pub struct Project {
    pub id: Id,
    pub name: String,
    pub role: Role,
    pub subscribed: bool,
    pub archived: bool,
    /// The file of its template, `None` when no owner sent one.
    pub template: Option<FileHash>,
    /// When the person stops being a member, if nothing changes: their own role has an end, and no
    /// group gives them one here.
    pub ends_at: Option<Time>,
}

/// Names stay out: what is printed may end up in a log.
impl std::fmt::Debug for Project {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Project")
            .field("id", &self.id)
            .field("role", &self.role)
            .field("subscribed", &self.subscribed)
            .finish_non_exhaustive()
    }
}

/// One entry of a project, without its content.
pub struct Meeting {
    pub id: Id,
    pub share_id: Id,
    pub file: FileHash,
    pub exported_at: Time,
    pub transcript: bool,
    /// The name of who shared it, from their sign-in and never from the file. `None` once erased.
    pub shared_by: Option<String>,
    pub sharer_left: bool,
}

/// Names stay out: what is printed may end up in a log.
impl std::fmt::Debug for Meeting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Meeting")
            .field("id", &self.id)
            .field("share_id", &self.share_id)
            .field("file", &self.file)
            .field("exported_at", &self.exported_at)
            .finish_non_exhaustive()
    }
}

const MEETING: &str =
    "SELECT m.id, m.share_id, m.file_hash, m.exported_at, m.transcript, iif(p.erased_at IS NULL, p.name, NULL), p.closed_at IS NOT NULL
    FROM shared_meeting m JOIN person p ON p.id = m.shared_by WHERE m.project_id = ?1";

fn meeting(row: &Row<'_>) -> rusqlite::Result<Meeting> {
    Ok(Meeting {
        id: row.get(0)?,
        share_id: row.get(1)?,
        file: row.get(2)?,
        exported_at: row.get(3)?,
        transcript: row.get(4)?,
        shared_by: row.get(5)?,
        sharer_left: row.get(6)?,
    })
}

/// What an update is compared with.
pub(crate) struct Entry {
    pub(crate) id: Id,
    pub(crate) share_id: Id,
    pub(crate) shared_by: Id,
    pub(crate) project: Id,
    pub(crate) file: FileHash,
    pub(crate) size: u64,
    exported_at: Time,
}

impl Entry {
    /// What a file of this entry's meeting does to it, if it may.
    fn given(self, meeting: &CheckedMeeting) -> Result<Change, Error> {
        if meeting.hash == self.file {
            Ok(Change::Nothing(self))
        } else if meeting.facts.exported_at <= self.exported_at {
            Err(Error::Outdated)
        } else {
            Ok(Change::Update(self))
        }
    }
}

/// What a file does to the entries.
pub(crate) enum Change {
    Create,
    Update(Entry),
    /// The same bytes again.
    Nothing(Entry),
}

/// Whether something names a file: an entry, or the template of a project.
pub(crate) const FILE_USED: &str = "SELECT EXISTS (SELECT 1 FROM shared_meeting WHERE file_hash = ?1)
        OR EXISTS (SELECT 1 FROM project_template WHERE file_hash = ?1)";

impl Store {
    /// A shared file, open, for a member of its project. **The only way to its bytes**, and it
    /// writes the audit event: the file is returned once the event is on disk, or not at all.
    pub fn read_meeting_file(&self, now: Time, actor: &Actor, entry: Id) -> Result<(FileHash, File), Error> {
        self.transaction(now, |tx| tx.authorize_entry(actor, entry, Right::Read)?.fetch(entry))
    }

    /// The files the database names.
    pub(crate) fn used_files(db: &rusqlite::Connection) -> Result<HashSet<String>, Error> {
        let sql = "SELECT file_hash FROM shared_meeting UNION SELECT file_hash FROM project_template";
        Ok(db.prepare(sql)?.query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?)
    }
}

impl<'t> Tx<'t> {
    /// [`Tx::authorize`] on the project an entry is in. An entry one may not read is as one that
    /// does not exist.
    pub fn authorize_entry(&'t self, actor: &Actor, entry: Id, right: Right) -> Result<Proof<'t>, Error> {
        self.check_actor(actor)?;
        let project: Id = self
            .db
            .query_row("SELECT project_id FROM shared_meeting WHERE id = ?1", [entry], |r| r.get(0))
            .optional()?
            .ok_or(Error::NotFound)?;
        self.authorize(actor, project, right)
    }

    fn find_entry(&self, filter: &str, params: impl rusqlite::Params) -> Result<Option<Entry>, Error> {
        let sql = format!("SELECT id, share_id, shared_by, project_id, file_hash, exported_at, size FROM shared_meeting WHERE {filter}");
        Ok(self
            .db
            .query_row(&sql, params, |r| {
                Ok(Entry {
                    id: r.get(0)?,
                    share_id: r.get(1)?,
                    shared_by: r.get(2)?,
                    project: r.get(3)?,
                    file: r.get(4)?,
                    exported_at: r.get(5)?,
                    size: r.get::<_, i64>(6)?.unsigned_abs(),
                })
            })
            .optional()?)
    }

    /// Puts a file under its name, from those that were written beside when it is one of them. Whoever gives
    /// some flushes the names.
    pub(crate) fn keep_file(&self, hash: FileHash, bytes: &[u8], staged: Option<&Staged<'_>>) -> Result<(), Error> {
        // Noted first, so that what a failure leaves is looked at when the transaction ends.
        self.files.borrow_mut().push(hash);
        if let Some(staged) = staged
            && staged.name(hash)?
        {
            return Ok(());
        }
        self.store.room_for(bytes.len())?;
        self.store.files.write(bytes).map(drop)
    }

    /// A file that an entry or a template stops naming: it goes when the transaction ends, unless another
    /// names it.
    pub(crate) fn let_go(&self, file: FileHash) {
        self.files.borrow_mut().push(file);
    }
}

impl Proof<'_> {
    /// The project's name and the person's place in it.
    pub fn info(&self) -> Result<Project, Error> {
        let (name, subscribed, archived, ends_at, template) = self.tx.db.query_row(
            "SELECT name, EXISTS (SELECT 1 FROM subscription WHERE project_id = ?1 AND person_id = ?2), archived_at IS NOT NULL,
                 (SELECT g.ends_at FROM project_grant g WHERE g.project_id = ?1 AND g.person_id = ?2
                  AND NOT EXISTS (SELECT 1 FROM group_grant x JOIN group_member m ON m.group_id = x.group_id
                                  WHERE x.project_id = ?1 AND m.person_id = ?2)),
                 (SELECT file_hash FROM project_template WHERE project_id = ?1)
             FROM project WHERE id = ?1",
            [self.project, self.actor.person],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        Ok(Project { id: self.project, name, role: self.role, subscribed, archived, template, ends_at })
    }

    /// The entries of the project: ids, dates and who shared each, no content.
    pub fn meetings(&self) -> Result<Vec<Meeting>, Error> {
        let sql = format!("{MEETING} ORDER BY m.id");
        Ok(self.tx.db.prepare(&sql)?.query_map([self.project], meeting)?.collect::<Result<_, _>>()?)
    }

    /// One entry of the project, to answer a request whose `etag` still holds without a read.
    pub fn meeting(&self, entry: Id) -> Result<Meeting, Error> {
        let sql = format!("{MEETING} AND m.id = ?2");
        self.tx.db.query_row(&sql, [self.project, entry], meeting).optional()?.ok_or(Error::NotFound)
    }

    /// The entry, only when it is in the project this proof is about.
    pub(crate) fn entry(&self, entry: Id) -> Result<Entry, Error> {
        self.tx.find_entry("id = ?1 AND project_id = ?2", [entry, self.project])?.ok_or(Error::NotFound)
    }

    /// Only [`Store::read_meeting_file`] calls this, so that the file leaves after the commit.
    pub(crate) fn fetch(&self, entry: Id) -> Result<(FileHash, File), Error> {
        let found = self.entry(entry)?;
        let file = self.tx.store.files.open_read(found.file)?;
        self.tx.record(&Record { entry: Some(entry), share_id: Some(found.share_id), ..self.record(Action::FileFetched) })?;
        Ok((found.file, file))
    }

    /// Creates or replaces the person's own entry of this share id. Someone else's entry of the
    /// same share id is never touched.
    pub fn share(&self, meeting: &CheckedMeeting) -> Result<Shared, Error> {
        self.put(meeting, false)
    }

    /// As [`Proof::share`] for a person who has an entry of this share id, and nothing otherwise:
    /// an update must not put back what an owner removed (`If-Match: *`).
    pub fn share_replacing(&self, meeting: &CheckedMeeting) -> Result<Shared, Error> {
        self.put(meeting, true)
    }

    /// Whether a file of this share id would be taken, as far as that can be told without it: asked
    /// before a file is received. Sharing asks again, in the transaction that writes.
    pub fn may_share(&self, share_id: Id, replace_only: bool) -> Result<(), Error> {
        self.own_entry(share_id, replace_only).map(drop)
    }

    /// The person's entry of this share id that a share replaces, `None` when it creates one.
    fn own_entry(&self, share_id: Id, replace_only: bool) -> Result<Option<Entry>, Error> {
        self.need(Right::Contribute)?;
        self.takes_new()?;
        let mine = self.mine(share_id)?;
        if mine.is_none() {
            if replace_only {
                return Err(Error::NotShared);
            }
            self.has_places(1)?;
        }
        Ok(mine)
    }

    /// The person's entry of this share id, if there is one: in this project, or nowhere.
    pub(crate) fn mine(&self, share_id: Id) -> Result<Option<Entry>, Error> {
        match self.tx.find_entry("shared_by = ?1 AND share_id = ?2", [self.actor.person, share_id])? {
            Some(mine) if mine.project != self.project => Err(Error::Conflict),
            mine => Ok(mine),
        }
    }

    /// Refuses so many more entries when the project cannot hold them.
    pub(crate) fn has_places(&self, more: usize) -> Result<(), Error> {
        let sql = "SELECT count(*) FROM shared_meeting WHERE project_id = ?1";
        let count: i64 = self.tx.db.query_row(sql, [self.project], |r| r.get(0))?;
        let after = i64::try_from(more).map_or(i64::MAX, |more| count.saturating_add(more));
        if after > PROJECT_ENTRIES { Err(Error::LimitReached) } else { Ok(()) }
    }

    fn put(&self, meeting: &CheckedMeeting, replace_only: bool) -> Result<Shared, Error> {
        match self.own_entry(meeting.facts.share_id, replace_only)? {
            Some(mine) => self.update(mine, meeting),
            None => {
                self.within_limits(meeting.size(), None, true)?;
                self.linked(self.apply(&Change::Create, meeting, None)?)
            }
        }
    }

    fn update(&self, old: Entry, meeting: &CheckedMeeting) -> Result<Shared, Error> {
        let change = old.given(meeting)?;
        if let Change::Update(old) = &change {
            self.within_limits(meeting.size(), Some(old.size), old.shared_by == self.actor.person)?;
        }
        self.linked(self.apply(&change, meeting, None)?)
    }

    /// With the other entries of the same meeting, those the server recognises now included.
    fn linked(&self, shared: Shared) -> Result<Shared, Error> {
        self.recognise(&[shared.id])?;
        Ok(Shared { same_as: self.same_as(shared.share_id, shared.id)?, ..shared })
    }

    /// What a file does to the person's own entry of its meeting, for who may share here.
    pub(crate) fn change_of(&self, meeting: &CheckedMeeting) -> Result<Change, Error> {
        self.mine(meeting.facts.share_id)?.map_or(Ok(Change::Create), |mine| mine.given(meeting))
    }

    /// Does `change`, which was allowed, and writes its event. The answer says of no other entry yet.
    pub(crate) fn apply(&self, change: &Change, meeting: &CheckedMeeting, staged: Option<&Staged<'_>>) -> Result<Shared, Error> {
        let (facts, file) = (meeting.facts, meeting.hash);
        self.tx.change(|| {
            let (id, share_id, status, action) = match change {
                Change::Create => {
                    let id = Id::random()?;
                    self.tx.keep_file(file, &meeting.bytes, staged)?;
                    self.tx.db.execute(
                        "INSERT INTO shared_meeting
                         (id, share_id, shared_by, project_id, file_hash, exported_at, uploaded_at, transcript, started_at, ended_at, size,
                          lasted_until)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                        params![
                            id,
                            facts.share_id,
                            self.actor.person,
                            self.project,
                            file,
                            facts.exported_at,
                            self.tx.now,
                            facts.transcript,
                            facts.started_at,
                            facts.ended_at,
                            meeting.stored_size(),
                            facts.lasted_until
                        ],
                    )?;
                    (id, facts.share_id, Status::Created, Action::MeetingShared)
                }
                Change::Update(old) => {
                    self.tx.let_go(old.file);
                    self.tx.keep_file(file, &meeting.bytes, staged)?;
                    self.tx.db.execute(
                        "UPDATE shared_meeting SET file_hash = ?2, exported_at = ?3, uploaded_at = ?4, transcript = ?5,
                         started_at = ?6, ended_at = ?7, size = ?8, lasted_until = ?9 WHERE id = ?1",
                        params![
                            old.id,
                            file,
                            facts.exported_at,
                            self.tx.now,
                            facts.transcript,
                            facts.started_at,
                            facts.ended_at,
                            meeting.stored_size(),
                            facts.lasted_until
                        ],
                    )?;
                    (old.id, old.share_id, Status::Updated, Action::MeetingUpdated)
                }
                Change::Nothing(old) => {
                    // An entry of before version 3 of the database may not have it: the file says it again.
                    let sql = "UPDATE shared_meeting SET lasted_until = ?2 WHERE id = ?1 AND lasted_until IS NOT ?2";
                    self.tx.db.execute(sql, params![old.id, facts.lasted_until])?;
                    (old.id, old.share_id, Status::Unchanged, Action::MeetingUnchanged)
                }
            };
            self.tx.record(&Record { entry: Some(id), share_id: Some(share_id), ..self.record(action) })?;
            Ok(Shared { id, share_id, status, file, same_as: Vec::new() })
        })
    }

    /// Who shared an entry changes it; once their account is closed, an owner does.
    pub(crate) fn may_change(&self, entry: &Entry) -> Result<(), Error> {
        if entry.shared_by == self.actor.person {
            return Ok(());
        }
        let left: bool = self.tx.db.query_row("SELECT closed_at IS NOT NULL FROM person WHERE id = ?1", [entry.shared_by], |r| r.get(0))?;
        if left && self.role == Role::Owner { Ok(()) } else { Err(Error::NotYours) }
    }

    /// The share id a file must have to replace this entry, once it is known that the person may
    /// replace it: asked before a file is received, with [`Right::Read`], so that who reads the
    /// project is told why not. [`Proof::replace`] asks again, in the transaction that writes.
    pub fn may_replace(&self, entry: Id) -> Result<Id, Error> {
        let old = self.entry(entry)?;
        self.may_change(&old)?;
        // Who shared it and has since been made a reader.
        if self.role < Role::Contributor {
            return Err(Error::Forbidden);
        }
        self.takes_new()?;
        Ok(old.share_id)
    }

    /// Replaces the file of an entry. It stays its sharer's: `shared_by` does not change.
    pub fn replace(&self, entry: Id, meeting: &CheckedMeeting) -> Result<Shared, Error> {
        self.need(Right::Contribute)?;
        self.takes_new()?;
        let old = self.entry(entry)?;
        self.may_change(&old)?;
        if meeting.facts.share_id != old.share_id {
            return Err(Error::InvalidInput("the file is of another meeting"));
        }
        self.update(old, meeting)
    }

    /// Removes an entry. Its file goes at once when nothing else uses it. Whoever shared it takes it
    /// back even as a reader: what one may no longer add to, one may still leave. An owner removes
    /// what anybody shared, which the log tells apart, with whose it was: the entry is gone.
    pub fn withdraw(&self, entry: Id) -> Result<(), Error> {
        let old = self.entry(entry)?;
        let (action, person) = if old.shared_by == self.actor.person {
            (Action::MeetingWithdrawn, None)
        } else if self.role == Role::Owner {
            (Action::MeetingRemoved, Some(old.shared_by))
        } else {
            return Err(Error::NotYours);
        };
        self.tx.change(|| {
            self.tx.let_go(old.file);
            self.tx.db.execute("DELETE FROM shared_meeting WHERE id = ?1", [entry])?;
            self.tx.record(&Record { entry: Some(entry), share_id: Some(old.share_id), person, ..self.record(action) })
        })
    }

    /// [`Proof::withdraw`] of what the person shared themself, and of nothing else: another's entry
    /// is as one that does not exist, for an owner of the project too. The pages' « Retirer ».
    pub fn withdraw_own(&self, entry: Id) -> Result<(), Error> {
        if self.entry(entry)?.shared_by != self.actor.person {
            return Err(Error::NotFound);
        }
        self.withdraw(entry)
    }

    /// Refused when it would take the person's manifest past what the app accepts.
    pub fn subscribe(&self) -> Result<(), Error> {
        let (projects, entries): (i64, i64) = self.tx.db.query_row(
            "SELECT count(*), (SELECT count(*) FROM shared_meeting WHERE project_id = ?2 OR project_id IN
               (SELECT project_id FROM subscription WHERE person_id = ?1))
             FROM subscription WHERE person_id = ?1 AND project_id <> ?2",
            [self.actor.person, self.project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if projects >= MANIFEST_PROJECTS || entries > MANIFEST_ENTRIES {
            return Err(Error::LimitReached);
        }
        self.tx.change(|| {
            self.tx
                .db
                .execute("INSERT OR IGNORE INTO subscription (person_id, project_id) VALUES (?1, ?2)", [self.actor.person, self.project])?;
            Ok(())
        })
    }

    pub fn unsubscribe(&self) -> Result<(), Error> {
        self.tx.change(|| {
            self.tx.db.execute("DELETE FROM subscription WHERE person_id = ?1 AND project_id = ?2", [self.actor.person, self.project])?;
            Ok(())
        })
    }
}
