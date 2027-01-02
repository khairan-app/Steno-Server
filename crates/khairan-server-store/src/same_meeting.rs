//! The same meeting recorded by several people (#47): entries of one project that are linked. Nothing is merged,
//! and no file changes.
//!
//! - Two entries with the same share id are always linked. Nothing is stored for it, and nobody undoes it.
//! - Two others are linked when they overlap by at least half of the shorter one. The server looks when one of
//!   them is shared or moved, and writes the link down.
//! - Below half, they are only suggested to who shared one of them, who says whether they are. Nothing is stored
//!   until then.
//! - Who shared one of them may undo a link, or make it again. The server makes none that somebody undid, and undoes
//!   none that somebody made.
//!
//! Links go by pairs: that A is linked to B, and B to C, says nothing of A and C. A wrong link stays alone.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Row, Statement};

use crate::audit::{Action, Record};
use crate::members::Named;
use crate::{Error, Id, Proof, SAME_MEETING, Time};

/// When a meeting took place, in milliseconds.
#[derive(Clone, Copy, Debug)]
struct Span {
    from: i64,
    until: i64,
}

impl Span {
    /// Whole seconds during which both took place: the app's rule for the meetings that a file may be merged
    /// into (`overlap`, in `share/merge.rs` of `khairan-core`).
    fn overlap(self, with: Self) -> i64 {
        self.until.min(with.until).saturating_sub(self.from.max(with.from)).max(0) / 1000
    }

    /// Whether they overlap by at least half of the shorter one, which is measured the same way. A meeting of no
    /// whole second overlaps nothing.
    fn mostly(self, with: Self) -> bool {
        let overlap = self.overlap(with);
        overlap > 0 && overlap.saturating_mul(2) >= self.overlap(self).min(with.overlap(with))
    }

    /// The longest overlap first, then the closest start, as the app orders them.
    fn rank(self, with: Self) -> (Reverse<i64>, u64) {
        (Reverse(self.overlap(with)), self.from.abs_diff(with.from))
    }
}

/// An entry, to compare with the others of its project.
struct Recorded {
    id: Id,
    share_id: Id,
    shared_by: Id,
    span: Option<Span>,
}

/// The columns of a [`Recorded`], in its order.
const RECORDED: &str = "id, share_id, shared_by, started_at, lasted_until";

impl Recorded {
    fn of(r: &Row<'_>) -> rusqlite::Result<Self> {
        let (from, until): (Option<Time>, Option<Time>) = (r.get(3)?, r.get(4)?);
        let span = from.zip(until).map(|(from, until)| Span { from: from.millis(), until: until.millis() });
        Ok(Self { id: r.get(0)?, share_id: r.get(1)?, shared_by: r.get(2)?, span })
    }

    fn spans(&self, other: &Self) -> Option<(Span, Span)> {
        self.span.zip(other.span)
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.spans(other).is_some_and(|(one, other)| one.overlap(other) > 0)
    }

    fn mostly(&self, other: &Self) -> bool {
        self.spans(other).is_some_and(|(one, other)| one.mostly(other))
    }

    fn rank(&self, other: &Self) -> Option<(Reverse<i64>, u64)> {
        self.spans(other).map(|(one, other)| one.rank(other))
    }
}

/// What links two entries, or might.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// The same share id: nobody undoes it.
    SameFile,
    /// By the server or by somebody: who shared one of them may undo it.
    Linked,
    /// They overlap, and nobody said anything of them.
    Suggested,
    /// Somebody said that they are not the same meeting.
    Undone,
}

/// The states of a row.
const AUTOMATIC: &str = "automatic";
const PERSON: &str = "person";
const UNDONE: &str = "undone";

/// An entry that is, or may be, of the same meeting as one the person shared: ids, names and dates, never a title.
#[derive(Debug)]
pub struct Related {
    pub id: Id,
    pub link: Link,
    /// Who shared it: no name once erased.
    pub shared_by: Named,
    pub started_at: Option<Time>,
    pub ended_at: Option<Time>,
}

/// The two ids in the order of a row. They compare as their text does.
fn pair(a: Id, b: Id) -> [Id; 2] {
    if a < b { [a, b] } else { [b, a] }
}

/// For each entry of the project that has some, the others of the same meeting in the order of their ids,
/// [`SAME_MEETING`] at most. Read at once: one query for each would walk the project as many times.
pub(crate) fn of_project(db: &Connection, project: Id) -> Result<HashMap<Id, Vec<Id>>, Error> {
    let mut found: HashMap<Id, Vec<Id>> = HashMap::new();
    let mut same_file: HashMap<Id, Vec<Id>> = HashMap::new();
    let sql = "SELECT share_id, id FROM shared_meeting WHERE project_id = ?1 ORDER BY id";
    for row in db.prepare(sql)?.query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (share_id, id): (Id, Id) = row?;
        same_file.entry(share_id).or_default().push(id);
    }
    for ids in same_file.values().filter(|ids| ids.len() > 1) {
        for id in ids {
            found.insert(*id, ids.iter().filter(|other| *other != id).take(SAME_MEETING).copied().collect());
        }
    }
    let sql = "SELECT s.one, s.other FROM shared_meeting m JOIN same_meeting s ON s.one = m.id
               WHERE m.project_id = ?1 AND s.state <> 'undone'";
    for row in db.prepare(sql)?.query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (one, other): (Id, Id) = row?;
        found.entry(one).or_default().push(other);
        found.entry(other).or_default().push(one);
    }
    for others in found.values_mut() {
        others.sort_unstable();
        others.dedup();
        others.truncate(SAME_MEETING);
    }
    Ok(found)
}

/// Gives an entry of a copy of the database the links it has on the server now. The copy may lack the other entry, or
/// have the two in different projects: one that was moved meanwhile stays where it was. It may also have an earlier
/// version of the other: a link the server made is taken only when it holds for the two as the copy has them.
pub(crate) fn follow(live: &Connection, copy: &Connection, entry: Id) -> Result<(), Error> {
    copy.execute("DELETE FROM same_meeting WHERE one = ?1 OR other = ?1", [entry])?;
    let mut rows = live.prepare("SELECT one, other, state FROM same_meeting WHERE one = ?1 OR other = ?1")?;
    let mut copied = copy.prepare(&format!("SELECT {RECORDED}, project_id FROM shared_meeting WHERE id = ?1"))?;
    let mut copied = |id: Id| copied.query_row([id], |r| Ok((Recorded::of(r)?, r.get::<_, Id>(5)?))).optional();
    let mut keep = copy.prepare("INSERT INTO same_meeting (one, other, state) VALUES (?1, ?2, ?3)")?;
    for row in rows.query_map([entry], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))? {
        let (one, other, state): (Id, Id, String) = row?;
        let Some(((a, a_project), (b, b_project))) = copied(one)?.zip(copied(other)?) else { continue };
        if state == UNDONE || (a_project == b_project && (state != AUTOMATIC || a.mostly(&b))) {
            keep.execute((one, other, state))?;
        }
    }
    Ok(())
}

impl Proof<'_> {
    /// For each entry of the project that has some, the others of the same meeting: what the contract calls
    /// `same_as`. Who reads one of them reads the others.
    pub fn same_meetings(&self) -> Result<HashMap<Id, Vec<Id>>, Error> {
        of_project(&self.tx.db, self.project)
    }

    /// The others of the same meeting as this entry, as [`Proof::same_meetings`] says them.
    pub(crate) fn same_as(&self, share_id: Id, entry: Id) -> Result<Vec<Id>, Error> {
        let sql = format!(
            "SELECT id FROM shared_meeting WHERE project_id = ?1 AND share_id = ?2 AND id <> ?3
             UNION SELECT other FROM same_meeting WHERE one = ?3 AND state <> 'undone'
             UNION SELECT one FROM same_meeting WHERE other = ?3 AND state <> 'undone'
             ORDER BY 1 LIMIT {SAME_MEETING}"
        );
        Ok(self.tx.db.prepare(&sql)?.query_map([self.project, share_id, entry], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    fn recorded(&self) -> Result<Vec<Recorded>, Error> {
        let sql = format!("SELECT {RECORDED} FROM shared_meeting WHERE project_id = ?1");
        Ok(self.tx.db.prepare(&sql)?.query_map([self.project], Recorded::of)?.collect::<Result<_, _>>()?)
    }

    /// The entries that have a row with this one, and its state.
    fn known(&self, entry: Id) -> Result<HashMap<Id, String>, Error> {
        let sql = "SELECT other, state FROM same_meeting WHERE one = ?1 UNION ALL SELECT one, state FROM same_meeting WHERE other = ?1";
        Ok(self.tx.db.prepare(sql)?.query_map([entry], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
    }

    /// Links these entries, which were just shared, updated or moved here, to the others of the project that took
    /// place at the same time, and lets go of the links the server had made that no longer hold: an event for each.
    /// What somebody said of two entries is left as it is.
    ///
    /// An entry has at most [`SAME_MEETING`] others, so the longest overlaps come first, and one that has as many
    /// already takes no more, except a copy of its own file.
    pub(crate) fn recognise(&self, entries: &[Id]) -> Result<(), Error> {
        let all = self.recorded()?;
        let by_id: HashMap<Id, &Recorded> = all.iter().map(|one| (one.id, one)).collect();
        let entries: Vec<&Recorded> = entries.iter().filter_map(|id| by_id.get(id).copied()).collect();
        for one in &entries {
            for (other, state) in self.known(one.id)? {
                let holds = by_id.get(&other).is_some_and(|other| one.mostly(other));
                if state == AUTOMATIC && !holds {
                    self.end(one, other)?;
                }
            }
        }
        let mut places = self.places(&all)?;
        self.make_room(&all, &entries, &mut places)?;
        for one in entries {
            let mut found: Vec<&Recorded> = all.iter().filter(|other| other.share_id != one.share_id && one.mostly(other)).collect();
            if found.is_empty() {
                continue;
            }
            let known = self.known(one.id)?;
            found.retain(|other| !known.contains_key(&other.id));
            found.sort_by_cached_key(|other| (one.rank(other), other.id));
            for other in found {
                if places.full(one)? {
                    break;
                }
                if !places.full(other)? {
                    self.link(one, other.id, AUTOMATIC, Action::MeetingLinked)?;
                    places.taken(one);
                    places.taken(other);
                }
            }
        }
        Ok(())
    }

    /// A copy of a file is never refused, and takes a place among the others of each entry with its share id. One that
    /// has too many then loses links the server had made, the shortest overlap first: cut at [`SAME_MEETING`], it
    /// would not name an entry that names it. What somebody linked stays.
    fn make_room(&self, all: &[Recorded], entries: &[&Recorded], places: &mut Places<'_>) -> Result<(), Error> {
        let shared: HashSet<Id> = entries.iter().map(|one| one.share_id).collect();
        for one in all.iter().filter(|one| shared.contains(&one.share_id)) {
            // Links alone are never too many.
            if places.copies(one) == 0 {
                continue;
            }
            let over = places.others(one)?.saturating_sub(SAME_MEETING);
            if over == 0 {
                continue;
            }
            let known = self.known(one.id)?;
            let mut made: Vec<&Recorded> =
                all.iter().filter(|other| known.get(&other.id).is_some_and(|state| state == AUTOMATIC)).collect();
            made.sort_by_cached_key(|other| Reverse((one.rank(other), other.id)));
            for other in made.into_iter().take(over) {
                self.end(one, other.id)?;
                places.freed(one);
                places.freed(other);
            }
        }
        Ok(())
    }

    /// Lets go of a link the server had made.
    fn end(&self, one: &Recorded, other: Id) -> Result<(), Error> {
        self.write("DELETE FROM same_meeting WHERE one = ?1 AND other = ?2", one, other, Action::MeetingLinkEnded)
    }

    fn places(&self, all: &[Recorded]) -> Result<Places<'_>, Error> {
        let mut same_file: HashMap<Id, usize> = HashMap::new();
        for one in all {
            *same_file.entry(one.share_id).or_default() += 1;
        }
        let sql = "SELECT (SELECT count(*) FROM same_meeting WHERE one = ?1 AND state <> 'undone')
                        + (SELECT count(*) FROM same_meeting WHERE other = ?1 AND state <> 'undone')";
        Ok(Places { same_file, linked: HashMap::new(), count: self.tx.db.prepare(sql)? })
    }

    /// Changes the row of two entries, and writes the event.
    fn write(&self, sql: &str, one: &Recorded, other: Id, action: Action) -> Result<(), Error> {
        self.tx.change(|| {
            self.tx.db.execute(sql, pair(one.id, other))?;
            self.tx.record(&Record { entry: Some(one.id), share_id: Some(one.share_id), other_entry: Some(other), ..self.record(action) })
        })
    }

    /// Sets the state of two entries, which have a row or not.
    fn link(&self, one: &Recorded, other: Id, state: &str, action: Action) -> Result<(), Error> {
        let sql = format!(
            "INSERT INTO same_meeting (one, other, state) VALUES (?1, ?2, '{state}')
             ON CONFLICT (one, other) DO UPDATE SET state = excluded.state"
        );
        self.write(&sql, one, other, action)
    }

    /// Lets go of the links of an entry that leaves the project, whose own event says that it left. What was
    /// undone stays so, should the two meet again.
    pub(crate) fn part(&self, entry: Id) -> Result<(), Error> {
        self.tx.db.execute("DELETE FROM same_meeting WHERE (one = ?1 OR other = ?1) AND state <> 'undone'", [entry])?;
        Ok(())
    }

    /// Two entries of this project that the person may say something of: they shared one of them, which comes
    /// first, and the two are not the same file.
    fn told<'a>(&self, all: &'a [Recorded], entry: Id, other: Id) -> Result<(&'a Recorded, &'a Recorded), Error> {
        let find = |id| all.iter().find(|one| one.id == id).ok_or(Error::NotFound);
        let (one, two) = (find(entry)?, find(other)?);
        let me = self.actor.person;
        let (mine, with) = match (one.shared_by == me, two.shared_by == me) {
            (true, _) => (one, two),
            (false, true) => (two, one),
            (false, false) => return Err(Error::NotYours),
        };
        if one.share_id == two.share_id {
            return Err(Error::InvalidInput("the same file is always the same meeting"));
        }
        Ok((mine, with))
    }

    /// Says that two entries are of the same meeting, for who shared one of them, as a reader included: one of
    /// them is enough. They overlap, or had been told apart; any two others are as one that does not exist. Linked
    /// already, nothing happens. An archived project takes no link.
    pub fn same(&self, entry: Id, other: Id) -> Result<(), Error> {
        let all = self.recorded()?;
        let (mine, with) = self.told(&all, entry, other)?;
        match self.known(mine.id)?.get(&with.id) {
            None if !mine.overlaps(with) => return Err(Error::NotFound),
            Some(state) if state != UNDONE => return Ok(()),
            _ => {}
        }
        self.takes_new()?;
        let mut places = self.places(&all)?;
        if places.full(mine)? || places.full(with)? {
            return Err(Error::LimitReached);
        }
        self.link(mine, with.id, PERSON, Action::MeetingLinkedByHand)
    }

    /// Says that two entries are not of the same meeting: undoes their link, or answers the suggestion, for
    /// everybody. Who may is who [`Proof::same`] says, in an archived project too: it adds nothing to it.
    pub fn not_same(&self, entry: Id, other: Id) -> Result<(), Error> {
        let all = self.recorded()?;
        let (mine, with) = self.told(&all, entry, other)?;
        match self.known(mine.id)?.get(&with.id) {
            None if !mine.overlaps(with) => Err(Error::NotFound),
            Some(state) if state == UNDONE => Ok(()),
            _ => self.link(mine, with.id, UNDONE, Action::MeetingUnlinked),
        }
    }

    /// The other entries of the project that are of the same meeting as one the person shared, those that only
    /// overlap it, the longest overlap first, and those it was told apart from: [`SAME_MEETING`] of each at most.
    /// Another's entry is as one that does not exist.
    pub fn related(&self, entry: Id) -> Result<Vec<Related>, Error> {
        let all = self.recorded()?;
        let mine = all.iter().find(|one| one.id == entry && one.shared_by == self.actor.person).ok_or(Error::NotFound)?;
        let known = self.known(entry)?;
        let (mut linked, mut copies, mut suggested, mut undone) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for other in all.iter().filter(|other| other.id != entry) {
            match known.get(&other.id) {
                _ if other.share_id == mine.share_id => copies.push((other.id, Link::SameFile)),
                Some(state) if state == UNDONE => undone.push((other.id, Link::Undone)),
                Some(_) => linked.push((other.id, Link::Linked)),
                None if mine.overlaps(other) => suggested.push(other),
                None => {}
            }
        }
        // As many as `same_as`, in its order. A link that somebody may undo is always there: there are never more.
        copies.sort_unstable_by_key(|(id, _)| *id);
        linked.extend(copies);
        linked.truncate(SAME_MEETING);
        linked.sort_unstable_by_key(|(id, _)| *id);
        suggested.sort_by_cached_key(|other| (mine.rank(other), other.id));
        undone.sort_unstable_by_key(|(id, _)| *id);
        let suggested = suggested.into_iter().map(|other| (other.id, Link::Suggested));
        let found = linked.into_iter().chain(suggested.take(SAME_MEETING)).chain(undone.into_iter().take(SAME_MEETING));
        let mut said = self.tx.db.prepare(
            "SELECT m.started_at, m.ended_at, p.id, iif(p.erased_at IS NULL, p.name, NULL)
             FROM shared_meeting m JOIN person p ON p.id = m.shared_by WHERE m.id = ?1",
        )?;
        found
            .map(|(id, link)| {
                Ok(said.query_row([id], |r| {
                    let shared_by = Named { id: r.get(2)?, name: r.get(3)? };
                    Ok(Related { id, link, shared_by, started_at: r.get(0)?, ended_at: r.get(1)? })
                })?)
            })
            .collect()
    }
}

/// How many others each entry has, counted once.
struct Places<'a> {
    /// The entries of each share id.
    same_file: HashMap<Id, usize>,
    linked: HashMap<Id, usize>,
    count: Statement<'a>,
}

impl Places<'_> {
    /// The other entries with its share id.
    fn copies(&self, one: &Recorded) -> usize {
        self.same_file.get(&one.share_id).map_or(0, |all| all - 1)
    }

    fn full(&mut self, one: &Recorded) -> Result<bool, Error> {
        Ok(self.others(one)? >= SAME_MEETING)
    }

    fn others(&mut self, one: &Recorded) -> Result<usize, Error> {
        let linked = match self.linked.get(&one.id) {
            Some(linked) => *linked,
            None => {
                let linked = self.count.query_row([one.id], |r| r.get::<_, i64>(0))?;
                let linked = usize::try_from(linked).unwrap_or(usize::MAX);
                self.linked.insert(one.id, linked);
                linked
            }
        };
        Ok(self.copies(one).saturating_add(linked))
    }

    /// One more, for an entry that was looked at.
    fn taken(&mut self, one: &Recorded) {
        self.linked.entry(one.id).and_modify(|linked| *linked += 1);
    }

    /// One less, for an entry that was looked at or will be.
    fn freed(&mut self, one: &Recorded) {
        self.linked.entry(one.id).and_modify(|linked| *linked -= 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;

    fn span(from: i64, until: i64) -> Span {
        Span { from, until }
    }

    #[test]
    fn the_overlap_is_in_whole_seconds_as_in_the_app() {
        // The app's own cases, then parts of a second.
        assert_eq!(span(0, 100_000).overlap(span(40_000, 200_000)), 60);
        assert_eq!(span(0, 100_000).overlap(span(100_000, 200_000)), 0);
        assert_eq!(span(0, 100_000).overlap(span(150_000, 200_000)), 0);
        assert_eq!(span(0, 2_999).overlap(span(1_000, 9_000)), 1);
        assert_eq!(span(0, 999).overlap(span(0, 999)), 0);
    }

    #[test]
    fn half_of_the_shorter_one_is_enough_and_less_is_not() {
        let hour = span(0, HOUR);
        for (with, linked) in [
            (span(0, HOUR), true),
            // Half of both, then a second less.
            (span(HOUR / 2, HOUR * 3 / 2), true),
            (span(HOUR / 2 + 1_000, HOUR * 3 / 2 + 1_000), false),
            // The shorter one decides: a quarter of an hour, half of it in the hour, then less.
            (span(HOUR - 450_000, HOUR + 450_000), true),
            (span(HOUR - 449_000, HOUR + 451_000), false),
            // Within the other, however short.
            (span(HOUR / 2, HOUR / 2 + 1_000), true),
            (span(HOUR, HOUR * 2), false),
            // No length, within the other.
            (span(HOUR / 2, HOUR / 2), false),
            (span(HOUR / 2, HOUR / 2 + 999), false),
        ] {
            assert_eq!((hour.mostly(with), with.mostly(hour)), (linked, linked), "{with:?}");
        }
    }

    #[test]
    fn dates_at_the_ends_of_time_are_compared_too() {
        let all = span(i64::MIN, i64::MAX);
        assert!(all.mostly(all) && all.mostly(span(0, HOUR)) && !all.mostly(span(5, 5)));
    }
}
