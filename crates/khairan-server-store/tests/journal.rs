#![cfg(test)]
//! The pages of the audit log (guarantee G7): who reads them, what each way in finds, and what a
//! download of it holds.

mod common;

use std::collections::HashSet;
use std::time::Duration;

use common::*;
use khairan_server_store::{Error, Export, Id, Kind, LOG_PAGE, Log, Period, Right, Role, Time, Wanted};

const DAY: i64 = 24 * 3600;

fn admin_log(orbis: &Orbis, project: Option<Id>, meeting: Option<Id>, wanted: Wanted) -> Log {
    orbis.store.transaction(at(10), |tx| tx.administrator(&orbis.zoe)?.log(project, meeting, &wanted)).unwrap()
}

fn owner_log(orbis: &Orbis, meeting: Option<Id>, wanted: Wanted) -> Log {
    orbis.store.transaction(at(10), |tx| tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.log(meeting, &wanted)).unwrap()
}

fn actions(log: &Log) -> Vec<&str> {
    log.events.iter().map(|event| event.action.as_str()).collect()
}

fn of(kind: Kind) -> Wanted {
    Wanted { kind: Some(kind), ..Wanted::default() }
}

/// Every page, one after the other.
fn all(orbis: &Orbis, project: Option<Id>, wanted: Wanted) -> Vec<i64> {
    let mut seen = Vec::new();
    let mut before = None;
    loop {
        let page = admin_log(orbis, project, None, Wanted { before, ..wanted });
        assert!(page.events.len() <= LOG_PAGE);
        seen.extend(page.events.iter().map(|event| event.seq));
        let Some(next) = page.next else { return seen };
        before = Some(next);
    }
}

/// `n` readings of one meeting by Cleo, one a second from `from`.
fn readings(orbis: &Orbis, entry: Id, from: i64, n: i64) {
    for second in 0..n {
        orbis.store.read_meeting_file(at(from + second), &orbis.cleo, entry).unwrap();
    }
}

/// `n` events at once, a role changed back and forth: one commit, where a commit each would time
/// the disk.
fn many_events(orbis: &Orbis, from: i64, n: usize) {
    orbis
        .store
        .transaction(at(from), |tx| {
            for i in 0..n {
                let role = if i % 2 == 0 { Role::Contributor } else { Role::Reader };
                tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.grant(orbis.cleo.person, role)?;
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn the_log_is_the_administrators_and_a_projects_part_its_owners() {
    let orbis = Orbis::new();
    for other in [&orbis.ada, &orbis.bob] {
        let refused = orbis.store.transaction(at(10), |tx| tx.administrator(other).map(|_| ()));
        assert!(matches!(refused, Err(Error::Forbidden)));
    }
    for member in [&orbis.bob, &orbis.cleo] {
        let refused = orbis
            .store
            .transaction(at(10), |tx| tx.authorize(member, orbis.project, Right::Read)?.log(None, &Wanted::default()).map(|_| ()));
        assert!(matches!(refused, Err(Error::Forbidden)));
    }
    assert!(!owner_log(&orbis, None, Wanted::default()).events.is_empty());
}

#[test]
fn an_event_names_who_and_what_as_they_are_called_now_and_no_title() {
    let orbis = Orbis::new();
    let entry = orbis.share(&orbis.bob, Id::random().unwrap(), 1, "made-up minutes").unwrap().id;
    orbis.read(&orbis.cleo, entry).unwrap();
    let read = &admin_log(&orbis, None, None, of(Kind::Reading)).events[0];
    assert_eq!(read.by.as_ref().unwrap().name.as_deref(), Some("cleo"));
    assert_eq!(read.project.as_ref().unwrap().name.as_deref(), Some("Tamarin API"));
    let meeting = read.meeting.as_ref().unwrap();
    assert_eq!((meeting.id, meeting.shared_by.as_ref().unwrap().name.as_deref().unwrap()), (entry, "bob"));

    // Gone: the ids are still said, without a name, and the meeting's sharer is still known.
    orbis.store.transaction(at(9), |tx| tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.delete()).unwrap();
    let read = &admin_log(&orbis, None, None, of(Kind::Reading)).events[0];
    assert_eq!(read.project.as_ref().map(|p| (p.id, p.name.as_deref().unwrap())), Some((orbis.project, "")));
    assert_eq!(read.meeting.as_ref().unwrap().shared_by.as_ref().unwrap().name.as_deref(), Some("bob"));
    // And the project is still read about.
    assert!(!admin_log(&orbis, Some(orbis.project), None, Wanted::default()).events.is_empty());
}

#[test]
fn each_way_in_finds_its_own_events_only() {
    let orbis = Orbis::new();
    let first = orbis.share(&orbis.bob, Id::random().unwrap(), 1, "one").unwrap().id;
    let second = orbis.share(&orbis.bob, Id::random().unwrap(), 1, "two").unwrap().id;
    orbis.read(&orbis.cleo, first).unwrap();
    let other = orbis.store.transaction(at(8), |tx| Ok(tx.create_project(&orbis.dan, "Refonte du site")?.project())).unwrap();

    assert_eq!(actions(&admin_log(&orbis, None, None, of(Kind::Reading))), ["file_fetched"]);
    assert_eq!(actions(&admin_log(&orbis, Some(other), None, Wanted::default())), ["project_created"]);
    let mine = admin_log(&orbis, Some(orbis.project), None, of(Kind::Sharing));
    assert_eq!(actions(&mine), ["meeting_shared", "meeting_shared"]);
    assert_eq!(actions(&admin_log(&orbis, None, Some(first), Wanted::default())), ["file_fetched", "meeting_shared"]);
    assert_eq!(actions(&admin_log(&orbis, None, Some(second), of(Kind::Reading))), Vec::<&str>::new());
    // An owner's meeting is one of their project: another project's gives nothing.
    assert_eq!(owner_log(&orbis, Some(first), Wanted::default()).events.len(), 2);
    let elsewhere =
        orbis.store.transaction(at(9), |tx| tx.authorize(&orbis.dan, other, Right::Manage)?.log(Some(first), &Wanted::default()));
    assert!(elsewhere.unwrap().events.is_empty());
    for event in &owner_log(&orbis, None, Wanted::default()).events {
        assert_eq!(event.project.as_ref().unwrap().id, orbis.project);
    }
}

#[test]
fn a_period_holds_its_start_and_not_its_end() {
    let orbis = Orbis::new();
    let entry = orbis.share(&orbis.bob, Id::random().unwrap(), 1, "one").unwrap().id;
    readings(&orbis, entry, DAY, 3);
    let period = Period { from: at(DAY + 1), until: at(DAY + 2) };
    let log = admin_log(&orbis, None, None, Wanted { period, ..Wanted::default() });
    assert_eq!(log.events.iter().map(|e| e.at).collect::<Vec<_>>(), [at(DAY + 1)]);
}

#[test]
fn pages_give_every_event_once_the_most_recent_first() {
    let orbis = Orbis::new();
    let entry = orbis.share(&orbis.bob, Id::random().unwrap(), 1, "one").unwrap().id;
    // Several at the same moment, and a clock that went back: a page is by time, then by number.
    for n in 0..130 {
        orbis.store.read_meeting_file(at(100 + n / 7), &orbis.cleo, entry).unwrap();
    }
    readings(&orbis, entry, 50, 3);
    for (project, wanted) in [(None, Wanted::default()), (Some(orbis.project), Wanted::default()), (None, of(Kind::Reading))] {
        let seen = all(&orbis, project, wanted);
        assert_eq!(seen.len(), seen.iter().collect::<HashSet<_>>().len());
        assert!(seen.len() >= 133, "{}", seen.len());
        let newest = admin_log(&orbis, project, None, wanted);
        assert!(newest.events.windows(2).all(|w| (w[0].at, w[0].seq) > (w[1].at, w[1].seq)));
    }
    assert_eq!(all(&orbis, None, of(Kind::Reading)).len(), 133);
}

#[test]
fn events_that_retention_takes_while_a_page_is_open_fail_nothing_and_skip_nothing() {
    let orbis = Orbis::new();
    let entry = orbis.share(&orbis.bob, Id::random().unwrap(), 1, "one").unwrap().id;
    readings(&orbis, entry, DAY, 60);
    readings(&orbis, entry, 400 * DAY, 60);
    let first = admin_log(&orbis, None, None, of(Kind::Reading));
    let second = admin_log(&orbis, None, None, Wanted { before: first.next, ..of(Kind::Reading) });
    // Everything older than the recent readings goes, the rest of the next page among it.
    orbis.store.prune_audit(at(500 * DAY), Duration::from_secs(150 * 24 * 3600)).unwrap();
    let after = admin_log(&orbis, None, None, Wanted { before: first.next, ..of(Kind::Reading) });
    assert_eq!(after.events.len(), 10);
    assert_eq!(after.events[0].seq, second.events[0].seq);
    let gone = admin_log(&orbis, None, None, Wanted { before: second.next, ..of(Kind::Reading) });
    assert!(gone.events.is_empty() && gone.next.is_none());
}

#[test]
fn what_one_person_did_is_asked_for_in_the_log_each_time() {
    let orbis = Orbis::new();
    let look = || {
        let looked = |tx: &khairan_server_store::Tx<'_>| tx.administrator(&orbis.zoe)?.look_up(orbis.bob.person, &Wanted::default());
        orbis.store.transaction(at(20), looked).unwrap()
    };
    assert!(look().events.iter().all(|e| e.by.as_ref().is_some_and(|by| by.id == orbis.bob.person)));
    look();
    let asked = admin_log(&orbis, None, None, of(Kind::Log));
    assert_eq!(actions(&asked), ["person_looked_up", "person_looked_up"]);
    let event = &asked.events[0];
    assert_eq!((event.by.as_ref().unwrap().id, event.person.as_ref().unwrap().id), (orbis.zoe.person, orbis.bob.person));
    let unknown = orbis.store.transaction(at(21), |tx| tx.administrator(&orbis.zoe)?.look_up(Id::random().unwrap(), &Wanted::default()));
    assert!(matches!(unknown, Err(Error::NotFound)));
}

fn export(orbis: &Orbis, period: Period) -> Export {
    orbis.store.transaction(at(30), |tx| tx.administrator(&orbis.zoe)?.export(period)).unwrap()
}

fn pieces(orbis: &Orbis, export: &mut Export) -> String {
    let mut out = String::new();
    while let Some(piece) = orbis.store.export_piece(export).unwrap() {
        assert!(!piece.is_empty());
        out.push_str(&piece);
    }
    out
}

#[test]
fn a_download_is_the_operators_export_and_ends_with_its_own_event() {
    let orbis = Orbis::new();
    let entry = orbis.share(&orbis.bob, Id::random().unwrap(), 1, "one").unwrap().id;
    many_events(&orbis, DAY, 1100);
    let mut whole = export(&orbis, Period::default());
    // Written after the download was allowed: not part of it.
    readings(&orbis, entry, 2 * DAY, 1);
    let sent = pieces(&orbis, &mut whole);
    let lines: Vec<&str> = sent.lines().collect();
    assert_eq!(lines, events(&orbis.store)[..lines.len()].iter().map(String::as_str).collect::<Vec<_>>());
    assert!(lines.last().unwrap().contains("\"action\":\"audit_exported\""));
    assert_eq!(events(&orbis.store).len(), lines.len() + 1);

    // A period's download ends with its own event too, though that is outside it: a file whose last
    // line is not one was cut.
    let mut day = export(&orbis, Period { from: at(2 * DAY), until: at(3 * DAY) });
    let day = pieces(&orbis, &mut day);
    assert_eq!(day.lines().count(), 2);
    assert!(day.lines().last().unwrap().contains("\"action\":\"audit_exported\""));
}

#[test]
fn a_download_that_retention_overtakes_fails_rather_than_leave_events_out() {
    let orbis = Orbis::new();
    many_events(&orbis, DAY, 1100);
    let mut whole = export(&orbis, Period::default());
    assert!(orbis.store.export_piece(&mut whole).unwrap().is_some());
    orbis.store.prune_audit(at(500 * DAY), Duration::from_secs(24 * 3600)).unwrap();
    assert!(matches!(orbis.store.export_piece(&mut whole), Err(Error::Conflict)));
}

#[test]
fn a_download_stops_for_an_administrator_who_is_not_one_any_more() {
    let orbis = Orbis::new();
    many_events(&orbis, DAY, 1100);
    let admin = format!("UPDATE person SET server_role = 'admin' WHERE id = '{}'", orbis.dan.person);
    raw(&orbis.tmp.data()).execute(&admin, []).unwrap();
    for (taken, given_back) in [("server_role = 'member'", "server_role = 'admin'"), ("closed_at = 1", "closed_at = NULL")] {
        let mut whole = orbis.store.transaction(at(30), |tx| tx.administrator(&orbis.dan)?.export(Period::default())).unwrap();
        assert!(orbis.store.export_piece(&mut whole).unwrap().is_some());
        let set = |what: &str| raw(&orbis.tmp.data()).execute(&format!("UPDATE person SET {what} WHERE id = '{}'", orbis.dan.person), []);
        set(taken).unwrap();
        assert!(matches!(orbis.store.export_piece(&mut whole), Err(Error::Forbidden | Error::Unauthorized)), "{taken}");
        // What was not sent is still there to send: only the right was missing.
        set(given_back).unwrap();
        assert!(orbis.store.export_piece(&mut whole).unwrap().is_some());
    }
}

#[test]
fn verifying_and_downloading_take_no_turn_on_the_connection_that_writes() {
    let orbis = Orbis::new();
    let mut whole = export(&orbis, Period::default());
    // A write holds the lock: neither waits for it, so neither makes a request wait.
    orbis
        .store
        .transaction(Time::now(), |tx| {
            tx.create_project(&orbis.ada, "Comité produit")?;
            assert!(orbis.store.export_piece(&mut whole)?.is_some());
            orbis.store.verify_audit()?;
            Ok(())
        })
        .unwrap();
}
