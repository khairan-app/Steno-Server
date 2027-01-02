//! The same meeting recorded by several people (#47): what links two entries, who undoes it, and what it does not
//! say to who may not read them.
#![cfg(test)]

mod common;

use common::*;
use khairan_server_store::{
    Actor, CheckedMeeting, CheckedProject, Error, Id, Link, LogEvent, MeetingFacts, Operator, Right, Role, SAME_MEETING, Shared, Status,
    Store, Verification, Wanted, restore,
};

const LINKED: &str = "meeting_linked";
const ENDED: &str = "meeting_link_ended";
const BY_HAND: &str = "meeting_linked_by_hand";
const UNLINKED: &str = "meeting_unlinked";

fn new_id() -> Id {
    Id::random().unwrap()
}

/// A meeting from a minute to another, as a file exported at `exported_at`.
fn lasting(share_id: Id, (from, until): (i64, i64), exported_at: i64) -> CheckedMeeting {
    let [started_at, ended_at] = [from, until].map(|minute| Some(at(minute * 60)));
    let facts = MeetingFacts { share_id, exported_at: at(exported_at), transcript: false, started_at, ended_at, lasted_until: ended_at };
    CheckedMeeting::for_tests(facts, format!("{share_id} {from} {until} {exported_at}").into_bytes())
}

impl Orbis {
    fn put(&self, who: &Actor, project: Id, file: &CheckedMeeting) -> Shared {
        self.store.transaction(at(3), |tx| tx.authorize(who, project, Right::Contribute)?.share(file)).unwrap()
    }

    /// A new meeting of this person, from a minute to another.
    fn record(&self, who: &Actor, span: (i64, i64)) -> Shared {
        self.put(who, self.project, &lasting(new_id(), span, 1))
    }

    fn update(&self, who: &Actor, shared: &Shared, span: (i64, i64), exported_at: i64) -> Shared {
        self.put(who, self.project, &lasting(shared.share_id, span, exported_at))
    }

    fn same(&self, who: &Actor, entry: Id, other: Id) -> Result<(), Error> {
        self.store.transaction(at(5), |tx| tx.authorize_entry(who, entry, Right::Read)?.same(entry, other))
    }

    fn not_same(&self, who: &Actor, entry: Id, other: Id) -> Result<(), Error> {
        self.store.transaction(at(5), |tx| tx.authorize_entry(who, entry, Right::Read)?.not_same(entry, other))
    }

    fn related(&self, who: &Actor, entry: Id) -> Result<Vec<(Id, Link)>, Error> {
        let found = self.store.transaction(at(5), |tx| tx.authorize_entry(who, entry, Right::Read)?.related(entry))?;
        Ok(found.iter().map(|one| (one.id, one.link)).collect())
    }

    /// What the sync says: `same_as` of this entry, for somebody who reads the project.
    fn same_as(&self, who: &Actor, entry: Id) -> Vec<Id> {
        let found = self.store.transaction(at(5), |tx| tx.authorize_entry(who, entry, Right::Read)?.same_meetings()).unwrap();
        found.get(&entry).cloned().unwrap_or_default()
    }

    fn rows(&self) -> i64 {
        raw(&self.tmp.data()).query_row("SELECT count(*) FROM same_meeting", [], |r| r.get(0)).unwrap()
    }

    /// Who did each of these actions, and the two entries it names.
    fn links(&self, action: &str) -> Vec<(String, String, String)> {
        let db = raw(&self.tmp.data());
        let mut found = db.prepare("SELECT actor, entry, other_entry FROM audit_event WHERE action = ?1 ORDER BY seq").unwrap();
        found.query_map([action], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap()
    }

    /// Another project that these people contribute to.
    fn other(&self, people: &[&Actor]) -> Id {
        self.store
            .transaction(at(2), |tx| {
                let project = tx.create_project(people[0], "Ocelot")?.project();
                for who in &people[1..] {
                    tx.authorize(people[0], project, Right::Manage)?.grant(who.person, Role::Contributor)?;
                }
                Ok(project)
            })
            .unwrap()
    }

    fn take(&self, who: &Actor, entry: Id, to: Id) {
        self.store
            .transaction(at(7), |tx| {
                let to = tx.authorize(who, to, Right::Contribute)?;
                tx.authorize_entry(who, entry, Right::Read)?.move_to(entry, &to, |_| Ok(true))
            })
            .unwrap();
    }

    fn archive(&self) {
        self.store.transaction(at(6), |tx| tx.authorize(&self.ada, self.project, Right::Manage)?.archive()).unwrap();
    }
}

fn event(by: &Actor, entry: Id, other: Id) -> (String, String, String) {
    (by.person.to_string(), entry.to_string(), other.to_string())
}

#[test]
fn two_recordings_that_overlap_by_half_of_the_shorter_one_are_linked() {
    for o in Orbis::both() {
        let adas = o.record(&o.ada, (0, 60));
        // The second half of hers, and as long after it.
        let bobs = o.record(&o.bob, (30, 90));
        assert_eq!((&adas.same_as, &bobs.same_as), (&vec![], &vec![adas.id]));
        assert_eq!((o.same_as(&o.cleo, adas.id), o.same_as(&o.cleo, bobs.id)), (vec![bobs.id], vec![adas.id]));
        assert_eq!(o.related(&o.ada, adas.id).unwrap(), [(bobs.id, Link::Linked)]);
        assert_eq!(o.links(LINKED), [event(&o.bob, bobs.id, adas.id)]);
        // Neither file changed, and nothing was merged.
        for (shared, span) in [(&adas, (0, 60)), (&bobs, (30, 90))] {
            assert_eq!(o.read(&o.cleo, shared.id).unwrap(), lasting_bytes(shared.share_id, span));
        }
        // Sharing the same again says it, and links nothing more.
        assert_eq!(o.update(&o.ada, &adas, (0, 60), 1).same_as, [bobs.id]);
        assert_eq!(o.links(LINKED).len(), 1);
        assert!(matches!(o.store.verify_audit().unwrap(), Verification::Intact { .. }));
    }
}

fn lasting_bytes(share_id: Id, (from, until): (i64, i64)) -> Vec<u8> {
    format!("{share_id} {from} {until} 1").into_bytes()
}

#[test]
fn below_half_they_are_only_suggested_to_who_shared_them() {
    let o = Orbis::new();
    let adas = o.record(&o.ada, (0, 60));
    let bobs = o.record(&o.bob, (31, 91));
    let before = o.record(&o.bob, (-60, 0));
    assert!(bobs.same_as.is_empty() && o.same_as(&o.cleo, adas.id).is_empty());
    assert_eq!(o.related(&o.ada, adas.id).unwrap(), [(bobs.id, Link::Suggested)], "the third ends when hers begins");
    assert_eq!(o.related(&o.bob, bobs.id).unwrap(), [(adas.id, Link::Suggested)]);
    assert_eq!(o.related(&o.bob, before.id).unwrap(), []);
    // To nobody else: not to who reads the project, nor to its owner for another's.
    for (who, entry) in [(&o.cleo, adas.id), (&o.bob, adas.id), (&o.ada, bobs.id), (&o.dan, adas.id), (&o.zoe, adas.id)] {
        assert!(matches!(o.related(who, entry), Err(Error::NotFound)));
    }
    assert!(o.rows() == 0 && o.links(LINKED).is_empty(), "nothing is written");
}

/// Two computers of one person may have recorded it (#111).
#[test]
fn two_recordings_of_one_person_are_linked_too() {
    let o = Orbis::new();
    let (first, second) = (o.record(&o.bob, (0, 60)), o.record(&o.bob, (1, 61)));
    assert_eq!(second.same_as, [first.id]);
    o.not_same(&o.bob, first.id, second.id).unwrap();
    assert!(o.same_as(&o.bob, first.id).is_empty());
}

/// The start and the end are what counts: without them, or with none between them, there is nothing to compare.
#[test]
fn a_meeting_that_lasted_no_time_is_neither_linked_nor_suggested() {
    let o = Orbis::new();
    let long = o.record(&o.ada, (0, 60));
    let undated = o.share(&o.bob, new_id(), 1, "no dates").unwrap();
    for none in [o.record(&o.bob, (30, 30)), o.record(&o.bob, (30, 30)), undated] {
        assert!(none.same_as.is_empty());
        assert_eq!(o.related(&o.bob, none.id).unwrap(), []);
        assert!(matches!(o.same(&o.bob, none.id, long.id), Err(Error::NotFound)));
    }
    assert_eq!(o.related(&o.ada, long.id).unwrap(), []);
}

#[test]
fn what_one_of_them_undoes_the_server_does_not_link_again() {
    for o in Orbis::both() {
        let (adas, bobs) = (o.record(&o.ada, (0, 60)), o.record(&o.bob, (0, 60)));
        // Hers is named first, and it is his that the event is about.
        o.not_same(&o.bob, adas.id, bobs.id).unwrap();
        assert_eq!(o.links(UNLINKED), [event(&o.bob, bobs.id, adas.id)]);
        o.not_same(&o.bob, bobs.id, adas.id).unwrap();
        assert_eq!(o.links(UNLINKED).len(), 1, "nothing more happens");
        for (who, shared) in [(&o.ada, &adas), (&o.bob, &bobs)] {
            for exported_at in [1, 2] {
                assert!(o.update(who, shared, (0, 60), exported_at).same_as.is_empty());
            }
            let other = if who.person == o.ada.person { bobs.id } else { adas.id };
            assert_eq!(o.related(who, shared.id).unwrap(), [(other, Link::Undone)]);
        }
        assert_eq!(o.links(LINKED).len(), 1);

        // By hand, the other one may: a new time does not undo it.
        o.same(&o.ada, adas.id, bobs.id).unwrap();
        o.same(&o.ada, adas.id, bobs.id).unwrap();
        assert_eq!(o.links(BY_HAND), [event(&o.ada, adas.id, bobs.id)]);
        assert_eq!(o.update(&o.bob, &bobs, (600, 660), 3).same_as, [adas.id]);
        assert!(o.links(ENDED).is_empty());
    }
}

#[test]
fn a_suggestion_is_answered_by_one_of_those_who_shared_them() {
    let o = Orbis::new();
    let adas = o.record(&o.ada, (0, 60));
    let [yes, no] = [(50, 110), (-50, 10)].map(|span| o.record(&o.bob, span));
    o.same(&o.bob, yes.id, adas.id).unwrap();
    o.not_same(&o.ada, adas.id, no.id).unwrap();
    assert_eq!(o.related(&o.ada, adas.id).unwrap(), [(yes.id, Link::Linked), (no.id, Link::Undone)]);
    assert_eq!(o.related(&o.bob, no.id).unwrap(), [(adas.id, Link::Undone)], "for the other one too");
    assert_eq!(o.same_as(&o.cleo, adas.id), [yes.id]);
    assert_eq!((o.links(BY_HAND), o.links(UNLINKED)), (vec![event(&o.bob, yes.id, adas.id)], vec![event(&o.ada, adas.id, no.id)]));
    // Nothing of it moves with the time of a meeting.
    assert_eq!(o.update(&o.bob, &yes, (1000, 1060), 2).same_as, [adas.id]);
    assert!(o.update(&o.bob, &no, (0, 60), 2).same_as.is_empty());
}

#[test]
fn nobody_else_says_what_two_meetings_are() {
    for o in Orbis::both() {
        let (adas, bobs) = (o.record(&o.ada, (0, 60)), o.record(&o.bob, (0, 60)));
        let far = o.record(&o.bob, (900, 960));
        for say in [Orbis::same, Orbis::not_same] {
            assert!(matches!(say(&o, &o.cleo, adas.id, bobs.id), Err(Error::NotYours)));
            for stranger in [&o.dan, &o.zoe] {
                assert!(matches!(say(&o, stranger, adas.id, bobs.id), Err(Error::NotFound)));
            }
            // Nothing says that these two are alike, nor that one of them is there.
            assert!(matches!(say(&o, &o.ada, adas.id, far.id), Err(Error::NotFound)));
            assert!(matches!(say(&o, &o.ada, adas.id, new_id()), Err(Error::NotFound)));
        }
        // The same file is the same meeting.
        let copy = o.put(&o.bob, o.project, &lasting(adas.share_id, (0, 60), 1));
        for say in [Orbis::same, Orbis::not_same] {
            assert!(matches!(say(&o, &o.ada, adas.id, copy.id), Err(Error::InvalidInput(_))));
            assert!(matches!(say(&o, &o.ada, adas.id, adas.id), Err(Error::InvalidInput(_))));
        }
        assert_eq!(o.related(&o.ada, adas.id).unwrap().iter().find(|(id, _)| *id == copy.id).unwrap().1, Link::SameFile);
        assert!(o.same_as(&o.cleo, adas.id).contains(&copy.id));
    }
}

/// An entry of a project that one may not read is as one that does not exist, for who shares the other too.
#[test]
fn an_entry_of_another_project_is_never_linked_nor_said() {
    let o = Orbis::new();
    let other = o.other(&[&o.dan]);
    let dans = o.put(&o.dan, other, &lasting(new_id(), (0, 60), 1));
    let adas = o.record(&o.ada, (0, 60));
    assert!(adas.same_as.is_empty() && o.same_as(&o.dan, dans.id).is_empty());
    assert_eq!(o.related(&o.ada, adas.id).unwrap(), []);
    for say in [Orbis::same, Orbis::not_same] {
        assert!(matches!(say(&o, &o.ada, adas.id, dans.id), Err(Error::NotFound)));
        assert!(matches!(say(&o, &o.ada, dans.id, adas.id), Err(Error::NotFound)));
    }
}

/// Whoever shared it and has since been made a reader still decides; once out of the project, no more.
#[test]
fn who_shared_one_decides_while_they_read_the_project() {
    let o = Orbis::new();
    let (adas, bobs) = (o.record(&o.ada, (0, 60)), o.record(&o.bob, (0, 60)));
    let manage = |work: &dyn Fn(khairan_server_store::Proof<'_>) -> Result<(), Error>| {
        o.store.transaction(at(6), |tx| work(tx.authorize(&o.ada, o.project, Right::Manage)?)).unwrap();
    };
    manage(&|proof| proof.grant(o.bob.person, Role::Reader));
    o.not_same(&o.bob, bobs.id, adas.id).unwrap();
    o.same(&o.bob, bobs.id, adas.id).unwrap();
    manage(&|proof| proof.remove(o.bob.person));
    for refused in [o.not_same(&o.bob, bobs.id, adas.id), o.same(&o.bob, bobs.id, adas.id), o.related(&o.bob, bobs.id).map(drop)] {
        assert!(matches!(refused, Err(Error::NotFound)));
    }
    o.not_same(&o.ada, adas.id, bobs.id).unwrap();
}

#[test]
fn an_update_that_changes_the_time_changes_the_links_the_server_made() {
    let o = Orbis::new();
    let (adas, bobs) = (o.record(&o.ada, (0, 60)), o.record(&o.bob, (0, 60)));
    // Less than half: a suggestion again.
    assert!(o.update(&o.bob, &bobs, (40, 100), 2).same_as.is_empty());
    assert_eq!(o.links(ENDED), [event(&o.bob, bobs.id, adas.id)]);
    assert_eq!(o.related(&o.ada, adas.id).unwrap(), [(bobs.id, Link::Suggested)]);
    // Nothing in common, then half again.
    assert!(o.update(&o.bob, &bobs, (60, 120), 3).same_as.is_empty());
    assert_eq!(o.related(&o.ada, adas.id).unwrap(), []);
    assert_eq!(o.update(&o.bob, &bobs, (30, 90), 4).same_as, [adas.id]);
    assert_eq!((o.links(LINKED).len(), o.links(ENDED).len()), (2, 1));
    // An update that is refused changes nothing.
    let older = lasting(bobs.share_id, (600, 660), 1);
    let refused = o.store.transaction(at(5), |tx| tx.authorize(&o.bob, o.project, Right::Contribute)?.share(&older));
    assert!(matches!(refused, Err(Error::Outdated)) && o.same_as(&o.ada, adas.id) == [bobs.id]);
}

/// A withdrawal takes everything with it, what had been undone included: shared again, it is another entry.
#[test]
fn a_withdrawn_entry_leaves_no_link_and_nothing_is_remembered_of_it() {
    let o = Orbis::new();
    let (adas, bobs) = (o.record(&o.ada, (0, 60)), o.record(&o.bob, (0, 60)));
    o.not_same(&o.ada, adas.id, bobs.id).unwrap();
    o.withdraw(&o.bob, bobs.id).unwrap();
    assert!(o.rows() == 0 && o.related(&o.ada, adas.id).unwrap().is_empty());
    let again = o.update(&o.bob, &bobs, (0, 60), 1);
    assert_eq!((again.status, &again.same_as), (Status::Created, &vec![adas.id]));
    // An owner who removes it does the same.
    o.withdraw(&o.ada, again.id).unwrap();
    assert!(o.rows() == 0 && o.same_as(&o.ada, adas.id).is_empty());
}

#[test]
fn a_moved_entry_leaves_its_links_and_finds_those_of_where_it_goes() {
    let o = Orbis::new();
    let other = o.other(&[&o.dan, &o.bob]);
    let (adas, cleos) = (o.record(&o.ada, (0, 60)), o.record(&o.ada, (0, 50)));
    let bobs = o.record(&o.bob, (0, 60));
    let dans = o.put(&o.dan, other, &lasting(new_id(), (0, 60), 1));
    o.not_same(&o.bob, bobs.id, cleos.id).unwrap();
    o.take(&o.bob, bobs.id, other);
    assert_eq!((o.same_as(&o.dan, bobs.id), o.same_as(&o.dan, dans.id)), (vec![dans.id], vec![bobs.id]));
    assert_eq!(o.same_as(&o.ada, adas.id), [cleos.id]);
    assert_eq!(o.related(&o.bob, bobs.id).unwrap(), [(dans.id, Link::Linked)], "nothing of the project it left");
    assert_eq!(o.related(&o.ada, cleos.id).unwrap(), [(adas.id, Link::Linked)]);
    // The event of the link is of the project it is in, and names nothing of the other.
    let db = raw(&o.tmp.data());
    let of = |entry: Id| -> Vec<String> {
        let mut found = db.prepare("SELECT project FROM audit_event WHERE action = 'meeting_linked' AND other_entry = ?1").unwrap();
        found.query_map([entry.to_string()], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(of(dans.id), [other.to_string()]);
    // Back: what was undone is still, and the server looks at the others again.
    o.take(&o.bob, bobs.id, o.project);
    assert_eq!(o.same_as(&o.ada, bobs.id), [adas.id]);
    assert!(o.same_as(&o.dan, dans.id).is_empty());
    assert_eq!(o.related(&o.bob, bobs.id).unwrap(), [(adas.id, Link::Linked), (cleos.id, Link::Undone)]);
}

#[test]
fn an_archived_project_undoes_links_and_takes_none() {
    let o = Orbis::new();
    let (adas, bobs) = (o.record(&o.ada, (0, 60)), o.record(&o.bob, (0, 60)));
    let near = o.record(&o.bob, (50, 110));
    o.archive();
    assert_eq!(o.same_as(&o.cleo, adas.id), [bobs.id], "still said");
    assert!(matches!(o.same(&o.bob, near.id, adas.id), Err(Error::Archived)));
    o.not_same(&o.bob, bobs.id, adas.id).unwrap();
    assert!(matches!(o.same(&o.bob, bobs.id, adas.id), Err(Error::Archived)));
    assert!(o.same_as(&o.cleo, adas.id).is_empty());
}

#[test]
fn a_deleted_project_leaves_no_link() {
    let o = Orbis::new();
    let other = o.other(&[&o.bob]);
    o.record(&o.ada, (0, 60));
    let bobs = [(); 2].map(|()| o.record(&o.bob, (0, 60)));
    // One that had been told apart from another that is now elsewhere.
    o.not_same(&o.bob, bobs[0].id, bobs[1].id).unwrap();
    o.take(&o.bob, bobs[0].id, other);
    assert_eq!(o.rows(), 2);
    o.store.transaction(at(8), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.delete()).unwrap();
    assert_eq!(o.rows(), 0);
    assert!(Operator::open(&o.tmp.data()).unwrap().check().unwrap().is_empty());
}

/// Their meetings stay, and so do the links. The others who shared one decide, and not the project's owner.
#[test]
fn who_left_keeps_their_links_until_their_meetings_go() {
    let o = Orbis::new();
    o.store.transaction(at(2), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.cleo.person, Role::Contributor)).unwrap();
    let (cleos, bobs) = (o.record(&o.cleo, (0, 60)), o.record(&o.bob, (0, 60)));
    o.close_account(&o.bob);
    for say in [Orbis::same, Orbis::not_same] {
        assert!(matches!(say(&o, &o.ada, bobs.id, cleos.id), Err(Error::NotYours)), "an owner of the project");
    }
    o.store.erase_person(at(7), &o.zoe, o.bob.person).unwrap();
    assert_eq!(o.same_as(&o.ada, cleos.id), [bobs.id]);
    let said = o.store.transaction(at(8), |tx| tx.authorize_entry(&o.cleo, cleos.id, Right::Read)?.related(cleos.id)).unwrap();
    assert_eq!((said[0].id, said[0].link, &said[0].shared_by.name), (bobs.id, Link::Linked, &None), "no name once erased");
    o.not_same(&o.cleo, cleos.id, bobs.id).unwrap();
    o.same(&o.cleo, cleos.id, bobs.id).unwrap();
    assert_eq!(o.store.withdraw_shared(at(9), &o.zoe, o.bob.person).unwrap(), 1);
    assert!(o.rows() == 0 && o.same_as(&o.ada, cleos.id).is_empty());
}

/// As many as the contract lists, the longest overlaps first; who has as many takes no more, by hand neither.
#[test]
fn an_entry_has_a_hundred_links_at_most_and_the_longest_overlaps_come_first() {
    let o = Orbis::new();
    let most = i64::try_from(SAME_MEETING).unwrap();
    // One after the other: none overlaps another. Those that come later last longer.
    let mut from = 0;
    let parts: Vec<Id> = (1..=most + 20)
        .map(|length| {
            let shared = o.record(&o.bob, (from, from + length));
            from += length;
            shared.id
        })
        .collect();
    let whole = o.record(&o.ada, (0, from));
    let mut longest = parts[20..].to_vec();
    longest.sort();
    assert_eq!(whole.same_as, longest);
    assert_eq!(o.links(LINKED).len(), SAME_MEETING);
    assert_eq!(o.links(LINKED)[0].2, parts.last().unwrap().to_string());
    assert!(o.same_as(&o.ada, parts[0]).is_empty());
    assert!(matches!(o.same(&o.bob, parts[0], whole.id), Err(Error::LimitReached)));
    // Still suggested, so that one of them may take the place of another.
    assert!(o.related(&o.bob, parts[0]).unwrap().contains(&(whole.id, Link::Suggested)));
    o.not_same(&o.ada, whole.id, parts[30]).unwrap();
    o.same(&o.bob, parts[0], whole.id).unwrap();
    assert!(o.same_as(&o.ada, whole.id).contains(&parts[0]) && o.same_as(&o.ada, whole.id).len() == SAME_MEETING);
    // Another that overlaps them all finds the first full.
    let second = o.record(&o.ada, (0, from));
    assert!(second.same_as.len() == SAME_MEETING && !second.same_as.contains(&whole.id));
}

/// Another copy of a file is never refused for the links its meeting has: the server lets go of those it made, the
/// shortest overlap first, so that two linked meetings always name each other.
#[test]
fn a_copy_of_a_meeting_that_has_a_hundred_links_takes_the_place_of_the_shortest_overlap() {
    for moved in [false, true] {
        let o = Orbis::new();
        let most = i64::try_from(SAME_MEETING).unwrap();
        let mut from = 0;
        let parts: Vec<Id> = (1..=most)
            .map(|length| {
                let shared = o.record(&o.bob, (from, from + length));
                from += length;
                shared.id
            })
            .collect();
        let whole = o.record(&o.ada, (0, from));
        assert_eq!(whole.same_as.len(), SAME_MEETING);
        // One that a person made stays, though it is the shortest.
        o.not_same(&o.bob, parts[0], whole.id).unwrap();
        o.same(&o.bob, parts[0], whole.id).unwrap();

        // Of no length, so that it is linked to its copy alone.
        let file = lasting(whole.share_id, (0, 0), 1);
        let copy = if moved {
            let other = o.other(&[&o.bob]);
            let copy = o.put(&o.bob, other, &file).id;
            o.take(&o.bob, copy, o.project);
            copy
        } else {
            o.put(&o.bob, o.project, &file).id
        };
        let mut expected: Vec<Id> = parts.iter().copied().filter(|part| *part != parts[1]).chain([copy]).collect();
        expected.sort();
        assert_eq!(o.same_as(&o.ada, whole.id), expected, "moved: {moved}");
        assert_eq!(o.links(ENDED), [event(&o.bob, whole.id, parts[1])]);
        // Each of them says it of the other.
        for other in parts.iter().chain([&copy]) {
            assert_eq!(o.same_as(&o.ada, *other).contains(&whole.id), expected.contains(other));
        }
        assert!(o.related(&o.bob, parts[1]).unwrap().contains(&(whole.id, Link::Suggested)));
        // It is full: the one that left does not come back by itself.
        assert!(!o.put(&o.bob, o.project, &lasting(new_id(), (0, from), 1)).same_as.contains(&whole.id));
        assert_eq!(o.links(ENDED).len(), 1);
    }
}

/// Made by hand, they all stay: the page still has each of them, to undo it.
#[test]
fn links_made_by_hand_are_all_on_the_page_of_a_meeting_that_has_a_copy_too() {
    let o = Orbis::new();
    let most = i64::try_from(SAME_MEETING).unwrap();
    let whole = o.record(&o.ada, (0, most));
    let others: Vec<Id> = (0..most).map(|minute| o.record(&o.bob, (minute, minute + 1)).id).collect();
    for other in &others {
        o.not_same(&o.bob, *other, whole.id).unwrap();
        o.same(&o.bob, *other, whole.id).unwrap();
    }
    let copy = o.put(&o.bob, o.project, &lasting(whole.share_id, (0, 0), 1)).id;
    assert!(o.links(ENDED).is_empty());
    let page = o.related(&o.ada, whole.id).unwrap();
    assert_eq!(page.len(), SAME_MEETING);
    assert!(others.iter().all(|other| page.contains(&(*other, Link::Linked))) && !page.contains(&(copy, Link::SameFile)));
}

#[test]
fn a_whole_project_is_linked_meeting_by_meeting() {
    let o = Orbis::new();
    let bobs = o.record(&o.bob, (0, 60));
    let files = vec![lasting(new_id(), (0, 60), 1), lasting(new_id(), (10, 60), 1), lasting(new_id(), (500, 560), 1)];
    let file = CheckedProject::for_tests(b"template".to_vec(), files);
    let shared = o.store.share_project(|| at(4), &o.ada, o.project, &file).unwrap().meetings;
    let sorted = |mut ids: Vec<Id>| {
        ids.sort();
        ids
    };
    assert_eq!(shared[0].same_as, sorted(vec![bobs.id, shared[1].id]));
    assert_eq!(shared[1].same_as, sorted(vec![bobs.id, shared[0].id]));
    assert!(shared[2].same_as.is_empty());
    assert_eq!(o.links(LINKED).len(), 3, "one event for two entries");
}

/// A and B, B and C: nothing says that A and C are the same meeting, and a wrong link stays alone.
#[test]
fn links_go_by_pairs() {
    let o = Orbis::new();
    let (first, whole, last) = (o.record(&o.ada, (0, 30)), o.record(&o.bob, (0, 60)), o.record(&o.ada, (30, 60)));
    assert_eq!(o.same_as(&o.ada, first.id), [whole.id]);
    assert_eq!(o.same_as(&o.ada, last.id), [whole.id]);
    assert_eq!(o.same_as(&o.ada, whole.id).len(), 2);
}

fn told(events: &[LogEvent]) -> Vec<(&str, Id, Option<Id>)> {
    let linked = events.iter().filter(|event| event.action.contains("link"));
    linked
        .map(|event| (event.action.as_str(), event.meeting.as_ref().unwrap().id, event.other_meeting.as_ref().map(|other| other.id)))
        .collect()
}

/// The log of a meeting says its links from both sides. To who shared it and left the project, it says nothing of
/// another's meeting.
#[test]
fn the_log_says_links_to_who_reads_the_project_only() {
    let o = Orbis::new();
    let mine = |who: &Actor, entry| o.store.transaction(at(8), |tx| tx.shared_log(who, entry, None)).unwrap().events;
    let own = |who: &Actor| o.store.transaction(at(8), |tx| tx.own_log(who, None)).unwrap().events;
    let bobs = o.record(&o.bob, (0, 60));
    let adas = o.record(&o.ada, (0, 60));
    let expected = [(LINKED, adas.id, Some(bobs.id))];
    assert_eq!(told(&mine(&o.ada, adas.id)), expected);
    let his = mine(&o.bob, bobs.id);
    assert_eq!(told(&his), expected);
    let link = his.iter().find(|event| event.action == LINKED).unwrap();
    let sharer = |entry: &Option<khairan_server_store::Entry>| entry.as_ref().unwrap().shared_by.as_ref().unwrap().id;
    assert_eq!((sharer(&link.meeting), sharer(&link.other_meeting)), (o.ada.person, o.bob.person));
    for entry in [adas.id, bobs.id] {
        let log = |tx: &khairan_server_store::Tx<'_>| tx.authorize(&o.ada, o.project, Right::Manage)?.log(Some(entry), &Wanted::default());
        assert_eq!(told(&o.store.transaction(at(8), log).unwrap().events), expected);
    }
    o.not_same(&o.bob, bobs.id, adas.id).unwrap();
    assert_eq!(told(&own(&o.bob)), [(UNLINKED, bobs.id, Some(adas.id))]);

    o.store.transaction(at(9), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.remove(o.bob.person)).unwrap();
    o.same(&o.ada, adas.id, bobs.id).unwrap();
    assert_eq!(told(&mine(&o.bob, bobs.id)), []);
    assert!(mine(&o.bob, bobs.id).iter().any(|event| event.action == "meeting_shared"));
    assert_eq!(told(&own(&o.bob)), [(UNLINKED, bobs.id, None)], "what he did, and not with what");
}

#[test]
fn a_backup_brings_back_the_links_and_what_was_undone() {
    let o = Orbis::new();
    let (adas, bobs) = (o.record(&o.ada, (0, 60)), o.record(&o.bob, (0, 60)));
    let undone = o.record(&o.bob, (0, 50));
    o.not_same(&o.ada, adas.id, undone.id).unwrap();
    let (backup, data) = (o.tmp.0.join("backup"), o.tmp.0.join("restored"));
    Operator::open(&o.tmp.data()).unwrap().backup(at(6), &backup).unwrap();
    std::fs::create_dir(&data).unwrap();
    std::fs::set_permissions(&data, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    restore(at(7), &backup, &data).unwrap();
    let store = Store::open(&data).unwrap();
    let ada = store.authenticate(at(8), &sign_in(&store, "ada").1.access_token).unwrap();
    let (found, again) = store
        .transaction(at(8), |tx| {
            let proof = tx.authorize(&ada, o.project, Right::Contribute)?;
            let again = proof.share(&lasting(adas.share_id, (0, 60), 2))?;
            Ok((proof.related(adas.id)?, again))
        })
        .unwrap();
    assert_eq!(found.iter().map(|one| (one.id, one.link)).collect::<Vec<_>>(), [(bobs.id, Link::Linked), (undone.id, Link::Undone)]);
    assert_eq!(again.same_as, [bobs.id]);
}
