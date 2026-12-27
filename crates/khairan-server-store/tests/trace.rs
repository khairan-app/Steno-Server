#![cfg(test)]
//! A person's own part (#117): what the log says of them, and who received what they shared.

mod common;

use std::collections::HashSet;
use std::time::Duration;

use common::*;
use khairan_server_store::{Actor, Error, Id, LOG_PAGE, Log, LogEvent, Right, Role, SignIn, Wanted};

const DAY: i64 = 24 * 3600;

fn own(orbis: &Orbis, who: &Actor) -> Log {
    orbis.store.transaction(at(10), |tx| tx.own_log(who, None)).unwrap()
}

fn of(orbis: &Orbis, who: &Actor, entry: Id) -> Result<Log, Error> {
    orbis.store.transaction(at(10), |tx| tx.shared_log(who, entry, None))
}

fn shared(orbis: &Orbis, who: &Actor) -> Vec<(Id, String)> {
    let page = orbis.store.transaction(at(10), |tx| tx.shared_by_me(who, None)).unwrap();
    page.meetings.into_iter().map(|meeting| (meeting.id, meeting.project.name.unwrap())).collect()
}

fn downloaded(orbis: &Orbis, who: &Actor) -> Vec<LogEvent> {
    let mut export = orbis.store.transaction(at(10), |tx| tx.own_export(who)).unwrap();
    let mut events = Vec::new();
    while let Some(piece) = orbis.store.own_piece(at(10), &mut export).unwrap() {
        events.extend(piece);
    }
    events
}

fn actions(log: &Log) -> Vec<&str> {
    log.events.iter().map(|event| event.action.as_str()).collect()
}

fn share(orbis: &Orbis, who: &Actor) -> Id {
    orbis.share(who, Id::random().unwrap(), 1, "made-up minutes").unwrap().id
}

/// `n` events about Cleo by Ada, a role changed back and forth.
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
fn the_log_of_oneself_holds_what_one_did_and_what_is_about_one() {
    let orbis = Orbis::new();
    orbis.store.transaction(at(9), |tx| tx.administrator(&orbis.zoe)?.look_up(orbis.cleo.person, &Wanted::default())).unwrap();
    let entry = share(&orbis, &orbis.bob);
    orbis.read(&orbis.cleo, entry).unwrap();

    let cleo = own(&orbis, &orbis.cleo);
    assert_eq!(actions(&cleo)[..2], ["person_looked_up", "file_fetched"]);
    assert!(actions(&cleo).contains(&"role_granted"), "{:?}", actions(&cleo));
    assert!(!actions(&cleo).contains(&"meeting_shared"));
    let asked = &cleo.events[0];
    assert_eq!(asked.by.as_ref().unwrap().name.as_deref(), Some("zoe"));
    let given = cleo.events.iter().find(|e| e.action == "role_granted").unwrap();
    assert_eq!(given.by.as_ref().unwrap().name.as_deref(), Some("ada"));
    // Reading it says nothing to the log.
    let before = events(&orbis.store).len();
    own(&orbis, &orbis.cleo);
    downloaded(&orbis, &orbis.cleo);
    of(&orbis, &orbis.bob, entry).unwrap();
    shared(&orbis, &orbis.bob);
    assert_eq!(events(&orbis.store).len(), before);
}

#[test]
fn an_event_that_one_did_about_oneself_comes_once() {
    let orbis = Orbis::new();
    orbis.store.transaction(at(9), |tx| tx.administrator(&orbis.zoe)?.look_up(orbis.zoe.person, &Wanted::default())).unwrap();
    for log in [own(&orbis, &orbis.zoe).events, downloaded(&orbis, &orbis.zoe)] {
        assert_eq!(log.iter().filter(|e| e.action == "person_looked_up").count(), 1);
    }
}

#[test]
fn every_page_and_every_piece_of_a_download_give_each_event_once() {
    let orbis = Orbis::new();
    many_events(&orbis, 100, 1200);
    let mut pages = Vec::new();
    let mut before = None;
    loop {
        let page = orbis.store.transaction(at(10), |tx| tx.own_log(&orbis.cleo, before)).unwrap();
        assert!(page.events.len() <= LOG_PAGE);
        pages.extend(page.events.iter().map(|e| e.seq));
        let Some(next) = page.next else { break };
        before = Some(next);
    }
    assert!(pages.len() > 1200);
    assert_eq!(pages.iter().collect::<HashSet<_>>().len(), pages.len());
    assert!(pages.is_sorted_by(|a, b| a > b));
    let file: Vec<i64> = downloaded(&orbis, &orbis.cleo).iter().map(|e| e.seq).collect();
    assert_eq!(file, pages);
}

#[test]
fn a_download_that_retention_overtakes_is_cut_and_not_short() {
    let orbis = Orbis::new();
    many_events(&orbis, 100, 1200);
    let mut export = orbis.store.transaction(at(200), |tx| tx.own_export(&orbis.cleo)).unwrap();
    assert!(orbis.store.own_piece(at(200), &mut export).unwrap().is_some());
    assert!(orbis.store.prune_audit(at(100 + 2 * DAY), Duration::from_secs(DAY as u64)).unwrap() > 0);
    assert!(matches!(orbis.store.own_piece(at(200), &mut export), Err(Error::Conflict)));
}

#[test]
fn a_download_stops_when_the_session_that_asked_ends_or_the_account_is_closed() {
    for closed in [false, true] {
        let orbis = Orbis::new();
        many_events(&orbis, 100, 1200);
        let who = SignIn {
            issuer: "https://id.orbis.example",
            subject: "cleo",
            name: "cleo",
            email: None,
            device_name: "",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        let opened = orbis.store.open_session(at(200), &who).unwrap();
        let session = orbis.store.session(at(200), &opened.token).unwrap();
        assert_eq!(session.person, orbis.cleo.person);
        let mut export = orbis.store.transaction(at(200), |tx| tx.own_export(&session)).unwrap();
        assert!(orbis.store.own_piece(at(200), &mut export).unwrap().is_some());
        match closed {
            true => orbis.close_account(&orbis.cleo),
            false => orbis.store.transaction(at(200), |tx| tx.end_session(&session, opened.session)).unwrap(),
        }
        assert!(matches!(orbis.store.own_piece(at(200), &mut export), Err(Error::Unauthorized)), "{closed}");
    }
}

/// What one may no longer read keeps its id and loses its name, a new name above all.
#[test]
fn a_project_and_a_group_one_left_are_not_named() {
    for orbis in Orbis::both() {
        let entry = share(&orbis, &orbis.bob);
        orbis
            .store
            .transaction(at(8), |tx| {
                tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.rename("Renamed after they left")?;
                Ok(())
            })
            .unwrap();
        for event in own(&orbis, &orbis.bob).events.iter().filter_map(|e| e.project.as_ref()) {
            assert_eq!(event.name.as_deref(), Some("Renamed after they left"));
        }

        // Bob leaves, by name or with the group that gave them the role.
        let group = own_group(&orbis, "orbis-bobs-team");
        orbis
            .store
            .transaction(at(9), |tx| {
                let proof = tx.authorize(&orbis.ada, orbis.project, Right::Manage)?;
                match group {
                    Some(group) => proof.remove_group_role(group),
                    None => proof.remove(orbis.bob.person),
                }
            })
            .unwrap();
        let log = own(&orbis, &orbis.bob);
        let file = downloaded(&orbis, &orbis.bob);
        let about = of(&orbis, &orbis.bob, entry).unwrap();
        for events in [&log.events, &file, &about.events] {
            assert!(events.iter().any(|e| e.project.is_some()));
            for event in events {
                assert_eq!(event.project.as_ref().map_or("", |p| p.name.as_deref().unwrap_or_default()), "", "{event:?}");
                assert_eq!(event.group.as_ref().map_or("", |g| g.name.as_deref().unwrap_or_default()), "", "{event:?}");
            }
        }
        assert_eq!(shared(&orbis, &orbis.bob), [(entry, String::new())]);
        // The people are still named.
        assert_eq!(about.events.last().unwrap().by.as_ref().unwrap().name.as_deref(), Some("bob"));
    }
}

#[test]
fn a_role_that_ends_during_a_download_names_its_project_no_more() {
    let orbis = Orbis::new();
    orbis
        .store
        .transaction(at(9), |tx| {
            tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.grant_until(orbis.cleo.person, Role::Reader, at(100))
        })
        .unwrap();
    let entry = share(&orbis, &orbis.bob);
    for _ in 0..600 {
        orbis.read(&orbis.cleo, entry).unwrap();
    }
    let mut export = orbis.store.transaction(at(10), |tx| tx.own_export(&orbis.cleo)).unwrap();
    let named = |events: Vec<LogEvent>| events.iter().filter_map(|e| e.project.as_ref()).any(|p| p.name.as_deref() != Some(""));
    assert!(named(orbis.store.own_piece(at(20), &mut export).unwrap().unwrap()));
    assert!(!named(orbis.store.own_piece(at(200), &mut export).unwrap().unwrap()));
}

fn own_group(orbis: &Orbis, value: &str) -> Option<Id> {
    let db = raw(&orbis.tmp.data());
    db.query_row("SELECT id FROM directory_group WHERE value = ?1", [value], |r| r.get::<_, String>(0))
        .ok()
        .map(|id| Id::parse(&id).unwrap())
}

#[test]
fn only_who_shared_a_meeting_is_told_who_received_it() {
    let orbis = Orbis::new();
    let entry = share(&orbis, &orbis.bob);
    orbis.read(&orbis.cleo, entry).unwrap();
    let told = of(&orbis, &orbis.bob, entry).unwrap();
    assert_eq!(actions(&told), ["file_fetched", "meeting_shared"]);
    assert_eq!(told.events[0].by.as_ref().unwrap().name.as_deref(), Some("cleo"));

    // The project's owner, a reader, the administrator and nobody get what a made-up id gets.
    let unknown = Id::random().unwrap();
    for who in [&orbis.ada, &orbis.cleo, &orbis.dan, &orbis.zoe] {
        assert!(matches!(of(&orbis, who, entry), Err(Error::NotFound)));
        assert!(matches!(of(&orbis, who, unknown), Err(Error::NotFound)));
        assert_eq!(shared(&orbis, who), []);
    }
    assert!(matches!(of(&orbis, &orbis.bob, unknown), Err(Error::NotFound)));

    // Withdrawn by the one who shared it: still theirs, from the log.
    orbis.withdraw(&orbis.bob, entry).unwrap();
    assert_eq!(shared(&orbis, &orbis.bob), []);
    assert_eq!(actions(&of(&orbis, &orbis.bob, entry).unwrap()), ["meeting_withdrawn", "file_fetched", "meeting_shared"]);
    for who in [&orbis.ada, &orbis.cleo] {
        assert!(matches!(of(&orbis, who, entry), Err(Error::NotFound)));
    }
}

/// The owner who removes a meeting acts on it, and did not share it.
#[test]
fn removing_somebodys_meeting_does_not_make_it_ones_own() {
    let orbis = Orbis::new();
    let entry = share(&orbis, &orbis.bob);
    orbis.withdraw(&orbis.ada, entry).unwrap();
    assert!(matches!(of(&orbis, &orbis.ada, entry), Err(Error::NotFound)));
    assert_eq!(actions(&of(&orbis, &orbis.bob, entry).unwrap()), ["meeting_removed", "meeting_shared"]);
}

#[test]
fn a_meeting_older_than_the_log_is_still_its_sharers_until_it_is_gone() {
    let orbis = Orbis::new();
    let kept = share(&orbis, &orbis.bob);
    let gone = share(&orbis, &orbis.bob);
    orbis.withdraw(&orbis.bob, gone).unwrap();
    assert!(orbis.store.prune_audit(at(2 * DAY), Duration::from_secs(DAY as u64)).unwrap() > 0);
    assert!(of(&orbis, &orbis.bob, kept).unwrap().events.is_empty());
    assert!(matches!(of(&orbis, &orbis.ada, kept), Err(Error::NotFound)));
    assert!(matches!(of(&orbis, &orbis.bob, gone), Err(Error::NotFound)));
}

#[test]
fn what_one_shared_comes_a_page_at_a_time_by_project_the_most_recent_first() {
    let orbis = Orbis::new();
    let other = orbis.store.transaction(at(2), |tx| Ok(tx.create_project(&orbis.bob, "Refonte du site")?.project())).unwrap();
    for i in 0..LOG_PAGE + 5 {
        let project = if i % 2 == 0 { orbis.project } else { other };
        let file = file(Id::random().unwrap(), 1, &format!("made-up {i}"));
        orbis
            .store
            .transaction(at(100 + i64::try_from(i).unwrap()), |tx| tx.authorize(&orbis.bob, project, Right::Contribute)?.share(&file))
            .unwrap();
    }
    let first = orbis.store.transaction(at(500), |tx| tx.shared_by_me(&orbis.bob, None)).unwrap();
    assert_eq!(first.meetings.len(), LOG_PAGE);
    let next = orbis.store.transaction(at(500), |tx| tx.shared_by_me(&orbis.bob, first.next)).unwrap();
    assert_eq!((next.meetings.len(), next.next), (5, None));
    let all: Vec<_> = first.meetings.iter().chain(&next.meetings).map(|m| (m.project.id, m.sent_at, m.id)).collect();
    assert!(all.is_sorted_by(|a, b| (a.0.to_string(), a.1.millis(), a.2.to_string()) > (b.0.to_string(), b.1.millis(), b.2.to_string())));
    assert_eq!(all.iter().map(|m| m.2).collect::<HashSet<_>>().len(), LOG_PAGE + 5);
}
