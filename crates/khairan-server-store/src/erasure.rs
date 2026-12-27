//! Somebody who left (#87): their name erased, and what they shared withdrawn. Both are an
//! administrator's, on a closed account only, and neither can be undone.

use rusqlite::{OptionalExtension, params};

use crate::audit::{Action, Record};
use crate::{Actor, Administration, Error, FileHash, Id, Store, Time};

/// The meetings one transaction withdraws: whoever waits for the store gets in between two.
const WITHDRAWN_AT_ONCE: u32 = 50;

/// What somebody shared, in numbers: an administrator sees no title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedCount {
    pub meetings: u32,
    pub projects: u32,
}

impl Store {
    /// Takes the name, the address and the subject of a closed account out of the database, with
    /// its roles, groups and subscriptions. `secure_delete` zeroes what that frees. Asked again, it
    /// changes nothing.
    pub fn erase_person(&self, now: Time, actor: &Actor, person: Id) -> Result<(), Error> {
        self.transaction(now, |tx| tx.administrator(actor)?.erase(person))?;
        // The log beside the database still holds the pages as they were. A reader may be on them:
        // the daily maintenance asks again.
        self.truncate_log()?;
        Ok(())
    }

    /// Withdraws everything a closed account shared, a part at a time, and says how many meetings.
    /// Cut short, what was not reached stays, and asking again finishes.
    pub fn withdraw_shared(&self, now: Time, actor: &Actor, person: Id) -> Result<u32, Error> {
        let mut all = 0;
        loop {
            let some = self.transaction(now, |tx| tx.administrator(actor)?.withdraw_some(person))?;
            all += some;
            if some < WITHDRAWN_AT_ONCE {
                return Ok(all);
            }
        }
    }
}

impl Administration<'_> {
    /// Whether the account, which must be closed, is already erased.
    fn erased(&self, person: Id) -> Result<bool, Error> {
        let sql = "SELECT closed_at IS NOT NULL, erased_at IS NOT NULL FROM person WHERE id = ?1";
        match self.tx.db.query_row(sql, [person], |r| Ok((r.get(0)?, r.get(1)?))).optional()? {
            None => Err(Error::NotFound),
            Some((false, _)) => Err(Error::AccountOpen),
            Some((true, erased)) => Ok(erased),
        }
    }

    fn erase(&self, person: Id) -> Result<(), Error> {
        if self.erased(person)? {
            return Ok(());
        }
        self.tx.change(|| {
            let db = &self.tx.db;
            let (issuer, subject): (String, String) =
                db.query_row("SELECT issuer, subject FROM person WHERE id = ?1", [person], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for sql in [
                "DELETE FROM project_grant WHERE person_id = ?1",
                "DELETE FROM group_member WHERE person_id = ?1",
                "DELETE FROM subscription WHERE person_id = ?1",
                // What a computer is called is the app's to choose: nothing here says it holds no name.
                "UPDATE device SET name = '' WHERE person_id = ?1",
            ] {
                db.execute(sql, [person])?;
            }
            db.execute(
                "UPDATE person SET name = '', email = NULL, issuer = '', subject = ?2, erased_at = ?3,
                   server_role = 'member', project_creator = 0, notice_read_at = NULL, groups_at = NULL WHERE id = ?1",
                params![person, self.tx.store.key.former_member(&issuer, &subject)?, self.tx.now],
            )?;
            self.tx.record(&Record { person: Some(person), ..self.record(Action::PersonErased) })?;
            Ok(())
        })
    }

    pub fn shared_count(&self, person: Id) -> Result<SharedCount, Error> {
        self.erased(person)?;
        let sql = "SELECT count(*), count(DISTINCT project_id) FROM shared_meeting WHERE shared_by = ?1";
        Ok(self.tx.db.query_row(sql, [person], |r| Ok(SharedCount { meetings: r.get(0)?, projects: r.get(1)? }))?)
    }

    fn withdraw_some(&self, person: Id) -> Result<u32, Error> {
        self.erased(person)?;
        let sql = "SELECT id, share_id, project_id, file_hash FROM shared_meeting WHERE shared_by = ?1 LIMIT ?2";
        let entries: Vec<(Id, Id, Id, FileHash)> = self
            .tx
            .db
            .prepare(sql)?
            .query_map(params![person, WITHDRAWN_AT_ONCE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        let mut withdrawn = 0;
        for (entry, share_id, project, file) in entries {
            self.tx.change(|| {
                self.tx.files.borrow_mut().push(file);
                self.tx.db.execute("DELETE FROM shared_meeting WHERE id = ?1", [entry])?;
                let event = self.record(Action::MeetingRemoved);
                self.tx.record(&Record {
                    project: Some(project),
                    entry: Some(entry),
                    share_id: Some(share_id),
                    person: Some(person),
                    ..event
                })
            })?;
            withdrawn += 1;
        }
        Ok(withdrawn)
    }
}
