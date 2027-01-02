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
//! - What one person shares never undoes a link between the meetings of two others, nor takes all the places of a
//!   meeting: each has a bound on those of one person.
//!
//! Links go by pairs: that A is linked to B, and B to C, says nothing of A and C. A wrong link stays alone.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::collections::hash_map::Entry::{Occupied, Vacant};

use rusqlite::{Connection, OptionalExtension, Row, Statement};

use crate::audit::{Action, Record};
use crate::members::Named;
use crate::{Error, Id, Proof, SAME_MEETING, Time};

/// How many links the server makes for one entry: more people than record one meeting. Each is an event, so this
/// bounds what one file writes. The other entries that overlap it stay suggested.
const AUTOMATIC_LINKS: usize = 20;

/// How many of them with the entries of one person, who would otherwise take the places of everybody else's with
/// meetings of made-up times.
const AUTOMATIC_OF_ONE_PERSON: usize = 5;

/// How many links of one entry, made by hand included, with the entries of one person.
const LINKS_OF_ONE_PERSON: usize = 20;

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

/// The entries that have a row with this one, and its state.
const KNOWN: &str = "SELECT other, state FROM same_meeting WHERE one = ?1 UNION ALL SELECT one, state FROM same_meeting WHERE other = ?1";

/// For each entry of the project that has some, the others of the same meeting in the order of their ids,
/// [`SAME_MEETING`] at most: every link, and as many copies of its file as there is room for. Read at once: one
/// query for each would walk the project as many times.
pub(crate) fn of_project(db: &Connection, project: Id) -> Result<HashMap<Id, Vec<Id>>, Error> {
    let mut found: HashMap<Id, Vec<Id>> = HashMap::new();
    let mut same_file: HashMap<Id, Vec<Id>> = HashMap::new();
    let sql = "SELECT share_id, id FROM shared_meeting WHERE project_id = ?1 ORDER BY id";
    for row in db.prepare(sql)?.query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (share_id, id): (Id, Id) = row?;
        same_file.entry(share_id).or_default().push(id);
    }
    let sql = "SELECT s.one, s.other FROM shared_meeting m JOIN same_meeting s ON s.one = m.id
               WHERE m.project_id = ?1 AND s.state <> 'undone'";
    for row in db.prepare(sql)?.query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))? {
        let (one, other): (Id, Id) = row?;
        found.entry(one).or_default().push(other);
        found.entry(other).or_default().push(one);
    }
    for ids in same_file.values().filter(|ids| ids.len() > 1) {
        for id in ids {
            let others = found.entry(*id).or_default();
            let room = SAME_MEETING.saturating_sub(others.len());
            others.extend(ids.iter().filter(|other| *other != id).take(room));
        }
    }
    found.values_mut().for_each(|others| others.sort_unstable());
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
            "SELECT 0, other FROM same_meeting WHERE one = ?3 AND state <> 'undone'
             UNION ALL SELECT 0, one FROM same_meeting WHERE other = ?3 AND state <> 'undone'
             UNION ALL SELECT 1, id FROM shared_meeting WHERE project_id = ?1 AND share_id = ?2 AND id <> ?3
             ORDER BY 1, 2 LIMIT {SAME_MEETING}"
        );
        let mut others: Vec<Id> =
            self.tx.db.prepare(&sql)?.query_map([self.project, share_id, entry], |r| r.get(1))?.collect::<Result<_, _>>()?;
        others.sort_unstable();
        Ok(others)
    }

    fn recorded(&self) -> Result<Vec<Recorded>, Error> {
        let sql = format!("SELECT {RECORDED} FROM shared_meeting WHERE project_id = ?1");
        Ok(self.tx.db.prepare(&sql)?.query_map([self.project], Recorded::of)?.collect::<Result<_, _>>()?)
    }

    /// The entries that have a row with this one, and its state.
    fn known(&self, entry: Id) -> Result<HashMap<Id, String>, Error> {
        Ok(self.tx.db.prepare(KNOWN)?.query_map([entry], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
    }

    /// Links these entries, which were just shared, updated or moved here, to the others of the project that took
    /// place at the same time, and lets go of the links the server had made that no longer hold: an event for each.
    /// What somebody said of two entries is left as it is.
    ///
    /// The longest overlaps come first, as far as both have room ([`Places`]). None is undone to make some: whoever
    /// shares would undo links between the meetings of others.
    pub(crate) fn recognise(&self, entries: &[Id]) -> Result<(), Error> {
        let all = self.recorded()?;
        let by_id: HashMap<Id, &Recorded> = all.iter().map(|one| (one.id, one)).collect();
        let entries: Vec<&Recorded> = entries.iter().filter_map(|id| by_id.get(id).copied()).collect();
        for one in &entries {
            for (other, state) in self.known(one.id)? {
                let holds = by_id.get(&other).is_some_and(|other| one.mostly(other));
                if state == AUTOMATIC && !holds {
                    let sql = "DELETE FROM same_meeting WHERE one = ?1 AND other = ?2";
                    self.write(sql, one, other, Action::MeetingLinkEnded)?;
                }
            }
        }
        let mut places = self.places(&by_id)?;
        for one in entries {
            let mut found: Vec<&Recorded> = all.iter().filter(|other| other.share_id != one.share_id && one.mostly(other)).collect();
            if found.is_empty() {
                continue;
            }
            let known = self.known(one.id)?;
            found.retain(|other| !known.contains_key(&other.id));
            found.sort_by_cached_key(|other| (one.rank(other), other.id));
            for other in found {
                if places.full(one, true)? {
                    break;
                }
                if places.have_room(one, other, true)? {
                    self.link(one, other.id, AUTOMATIC, Action::MeetingLinked)?;
                    places.taken(one, other)?;
                }
            }
        }
        Ok(())
    }

    fn places<'s>(&'s self, all: &'s HashMap<Id, &'s Recorded>) -> Result<Places<'s>, Error> {
        let mut same_file: HashMap<Id, usize> = HashMap::new();
        for one in all.values() {
            *same_file.entry(one.share_id).or_default() += 1;
        }
        let rows = self.tx.db.prepare(KNOWN)?;
        Ok(Places { all, same_file, held: HashMap::new(), rows })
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
        let by_id = all.iter().map(|one| (one.id, one)).collect();
        if !self.places(&by_id)?.have_room(mine, with, false)? {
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
        // What `same_as` has, in its order. A link that somebody may undo is always there: there are never more.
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

/// What each entry is linked to, read once.
struct Places<'a> {
    all: &'a HashMap<Id, &'a Recorded>,
    /// The entries of each share id.
    same_file: HashMap<Id, usize>,
    held: HashMap<Id, Held>,
    rows: Statement<'a>,
}

/// The links of one entry, beyond the copies of its file.
#[derive(Default)]
struct Held {
    links: usize,
    automatic: usize,
    /// Of them, those with the entries of each person: how many, and how many the server made.
    of: HashMap<Id, (usize, usize)>,
}

impl Held {
    fn add(&mut self, with: Id, automatic: bool) {
        let of = self.of.entry(with).or_default();
        *of = (of.0 + 1, of.1 + usize::from(automatic));
        (self.links, self.automatic) = (self.links + 1, self.automatic + usize::from(automatic));
    }
}

impl Places<'_> {
    fn held(&mut self, one: &Recorded) -> Result<&mut Held, Error> {
        match self.held.entry(one.id) {
            Occupied(held) => Ok(held.into_mut()),
            Vacant(none) => {
                let mut held = Held::default();
                for row in self.rows.query_map([one.id], |r| Ok((r.get(0)?, r.get(1)?)))? {
                    let (other, state): (Id, String) = row?;
                    if let Some(other) = self.all.get(&other).filter(|_| state != UNDONE) {
                        held.add(other.shared_by, state == AUTOMATIC);
                    }
                }
                Ok(none.insert(held))
            }
        }
    }

    /// Whether this entry takes no more links, of the server or at all.
    fn full(&mut self, one: &Recorded, automatic: bool) -> Result<bool, Error> {
        let copies = self.same_file.get(&one.share_id).map_or(0, |all| all - 1);
        let held = self.held(one)?;
        Ok(copies.saturating_add(held.links) >= SAME_MEETING || (automatic && held.automatic >= AUTOMATIC_LINKS))
    }

    /// Whether these two may be linked, for what each has already.
    fn have_room(&mut self, one: &Recorded, other: &Recorded, automatic: bool) -> Result<bool, Error> {
        for (one, other) in [(one, other), (other, one)] {
            if self.full(one, automatic)? {
                return Ok(false);
            }
            let (links, made) = self.held(one)?.of.get(&other.shared_by).copied().unwrap_or_default();
            if links >= LINKS_OF_ONE_PERSON || (automatic && made >= AUTOMATIC_OF_ONE_PERSON) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The server linked these two.
    fn taken(&mut self, one: &Recorded, other: &Recorded) -> Result<(), Error> {
        self.held(one)?.add(other.shared_by, true);
        self.held(other)?.add(one.shared_by, true);
        Ok(())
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
