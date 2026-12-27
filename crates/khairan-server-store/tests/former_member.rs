#![cfg(test)]
//! Somebody who left (#87): their name erased, and what they shared withdrawn.

mod common;

use std::path::Path;

use common::*;
use khairan_server_store::{Actor, Error, Id, Operator, Refresh, Right, Role, ServedBy, SharedCount, SignIn, Tokens};

/// Made-up words that nothing but this person holds.
const NAME: &str = "Quillfeather Vantablume";
const ADDRESS: &str = "quillfeather.vantablume@orbis.example";
const SUBJECT: &str = "subject-of-quillfeather-000042";

fn who<'a>(subject: &'a str, name: &'a str, email: &'a str) -> SignIn<'a> {
    SignIn {
        issuer: "https://id.orbis.example",
        subject,
        name,
        email: Some(email),
        device_name: "Quillfeather's laptop",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    }
}

/// The person who leaves, a contributor of the project, with what they are signed in with.
fn leaver(o: &Orbis) -> (Actor, Tokens) {
    let (_, tokens) = o.store.sign_in(at(1), &who(SUBJECT, NAME, ADDRESS), WEEK).unwrap();
    let actor = o.store.authenticate(at(1), &tokens.access_token).unwrap();
    o.store.transaction(at(1), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(actor.person, Role::Contributor)).unwrap();
    (actor, tokens)
}

fn erase(o: &Orbis, person: Id) -> Result<(), Error> {
    o.store.erase_person(at(7), &o.zoe, person)
}

/// Every file of the data directory that could hold a row.
fn database_bytes(data: &Path) -> Vec<u8> {
    ["server.db", "server.db-wal"].iter().flat_map(|name| std::fs::read(data.join(name)).unwrap_or_default()).collect()
}

fn holds(bytes: &[u8], word: &str) -> bool {
    bytes.windows(word.len()).any(|w| w == word.as_bytes())
}

#[test]
fn nothing_keeps_the_name_the_address_or_the_subject() {
    let o = Orbis::new();
    let (bye, _) = leaver(&o);
    o.share(&bye, Id::random().unwrap(), 1, "made-up minutes").unwrap();
    o.close_account(&bye);
    // Others signed in after: what their row held is in the middle of its page, where what is freed
    // stays as it was unless it is zeroed.
    for n in 0..5 {
        let subject = format!("other-{n}");
        let other = SignIn { device_name: "Khairan", ..who(&subject, "Somebody Else", "else@orbis.example") };
        o.store.sign_in(at(2), &other, WEEK).unwrap();
    }
    assert!(holds(&database_bytes(&o.tmp.data()), NAME));

    erase(&o, bye.person).unwrap();

    let bytes = database_bytes(&o.tmp.data());
    for word in [NAME, ADDRESS, SUBJECT, "Quillfeather", "quillfeather"] {
        assert!(!holds(&bytes, word), "{word} is still in the database's files");
        assert!(events(&o.store).iter().all(|line| !line.contains(word)));
    }
    let operator = Operator::open(&o.tmp.data()).unwrap();
    let listed = operator.people().unwrap().into_iter().find(|p| p.id == bye.person).unwrap();
    assert_eq!((listed.name, listed.email, listed.closed), (None, None, true));

    let to = o.tmp.0.join("export");
    operator.export_all(at(8), &ServedBy { name: "Orbis", version: "0.0.0-test" }, &to).unwrap();
    let exported = std::fs::read_to_string(to.join("export.json")).unwrap();
    assert!(!exported.contains("uillfeather") && exported.contains("\"name\":\"former member\""), "{exported}");
}

/// `secure_delete` must also reach what a page split copied and left behind: the bundled SQLite
/// does, and an upgrade that stopped doing so would be seen here.
#[test]
fn a_name_emptied_among_thousands_leaves_no_copy() {
    let o = Orbis::new();
    let mut db = raw(&o.tmp.data());
    db.execute_batch("PRAGMA secure_delete = ON").unwrap();
    let churn = db.transaction().unwrap();
    // Lengths in no order, the same at every run.
    let mut seed = 1_u64;
    let mut name = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        format!("Vantablume-{n:05} {}", "x".repeat((seed >> 33) as usize % 190))
    };
    for n in 0..5_000 {
        let insert = "INSERT INTO person (id, issuer, subject, name) VALUES (?1, 'made-up', ?1, ?2)";
        churn.execute(insert, (format!("{n:032x}"), name(n))).unwrap();
    }
    for _ in 0..3 {
        for n in 0..5_000 {
            churn.execute("UPDATE person SET name = ?2 WHERE id = ?1", (format!("{n:032x}"), name(n))).unwrap();
        }
    }
    churn.execute("UPDATE person SET name = '' WHERE issuer = 'made-up'", []).unwrap();
    churn.commit().unwrap();
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    assert_eq!(database_bytes(&o.tmp.data()).windows(11).filter(|w| *w == b"Vantablume-").count(), 0);
}

#[test]
fn what_is_shown_of_them_has_no_name() {
    let o = Orbis::new();
    let (bye, _) = leaver(&o);
    let entry = o.share(&bye, Id::random().unwrap(), 1, "made-up minutes").unwrap().id;
    o.close_account(&bye);
    erase(&o, bye.person).unwrap();

    o.store
        .transaction(at(8), |tx| {
            let meeting = tx.authorize(&o.ada, o.project, Right::Read)?.meeting(entry)?;
            assert_eq!((meeting.shared_by, meeting.sharer_left), (None, true));
            let people = tx.administrator(&o.zoe)?.people()?;
            // Last: an empty name would come before everybody's.
            let listed = people.last().unwrap();
            assert_eq!((listed.id, &listed.name, &listed.email, listed.projects), (bye.person, &None, &None, 0));
            let history = tx.authorize(&o.ada, o.project, Right::Manage)?.history(None)?;
            let theirs: Vec<_> = history.events.iter().filter_map(|e| e.person.as_ref()).filter(|p| p.id == bye.person).collect();
            assert!(!theirs.is_empty() && theirs.iter().all(|p| p.name.is_none()), "{theirs:?}");
            let log = tx.administrator(&o.zoe)?.log(Some(o.project), None, &Default::default())?;
            let shared = log.events.iter().find(|e| e.action == "meeting_shared").unwrap();
            assert_eq!(shared.by.as_ref().unwrap().name, None);
            assert_eq!(shared.meeting.as_ref().unwrap().shared_by.as_ref().unwrap().name, None);
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_closed_account_stays_closed_under_any_name_and_address() {
    let o = Orbis::new();
    let (bye, tokens) = leaver(&o);
    o.close_account(&bye);
    erase(&o, bye.person).unwrap();

    for again in [who(SUBJECT, NAME, ADDRESS), who(SUBJECT, "Another Name", "another@orbis.example")] {
        assert!(matches!(o.store.sign_in(at(8), &again, WEEK), Err(Error::AccountClosed)));
        assert!(matches!(o.store.open_session(at(8), &again), Err(Error::AccountClosed)));
    }
    let told = o.store.refresh(at(8), &tokens.refresh_token).unwrap();
    assert!(matches!(told, Refresh::AccountClosed { person_id, .. } if person_id == bye.person), "{told:?}");
    // Another person of the same name is another person.
    let namesake = o.store.sign_in(at(8), &who("another-subject", NAME, ADDRESS), WEEK).unwrap().0;
    assert_ne!(namesake, bye.person);
    // And another issuer's subject of the same value.
    let elsewhere = SignIn { issuer: "https://other.orbis.example", ..who(SUBJECT, NAME, ADDRESS) };
    assert_ne!(o.store.sign_in(at(8), &elsewhere, WEEK).unwrap().0, bye.person);
}

#[test]
fn only_an_administrator_erases_and_only_a_closed_account_once() {
    let o = Orbis::new();
    let (bye, _) = leaver(&o);
    assert!(matches!(erase(&o, bye.person), Err(Error::AccountOpen)));
    // Their own account is open: as nobody closes it from there, nobody erases themself.
    assert!(matches!(erase(&o, o.zoe.person), Err(Error::AccountOpen)));
    o.close_account(&bye);
    for who in [&o.ada, &o.dan] {
        assert!(matches!(o.store.erase_person(at(7), who, bye.person), Err(Error::Forbidden)));
    }
    assert!(matches!(erase(&o, Id::random().unwrap()), Err(Error::NotFound)));

    erase(&o, bye.person).unwrap();
    erase(&o, bye.person).unwrap();

    let erased: Vec<String> = events(&o.store).into_iter().filter(|e| e.contains("\"person_erased\"")).collect();
    assert_eq!(erased.len(), 1);
    for part in [format!("\"person\":\"{}\"", bye.person), format!("\"actor\":\"{}\"", o.zoe.person), "\"as_administrator\":1".to_owned()] {
        assert!(erased[0].contains(&part), "{part}: {}", erased[0]);
    }
    let reopened = o.store.transaction(at(9), |tx| tx.administrator(&o.zoe)?.reopen_account(bye.person));
    assert!(matches!(reopened, Err(Error::Erased)), "{reopened:?}");
    let granted = o.store.transaction(at(9), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(bye.person, Role::Reader));
    assert!(matches!(granted, Err(Error::NotFound)), "{granted:?}");
}

#[test]
fn their_roles_groups_and_subscriptions_go_and_a_project_may_be_left_without_an_owner() {
    for alone in [true, false] {
        let o = Orbis::by_group();
        let theirs = o.store.transaction(at(2), |tx| Ok(tx.create_project(&o.ada, "Sifaka")?.project())).unwrap();
        o.store
            .transaction(at(2), |tx| {
                tx.authorize(&o.ada, theirs, Right::Read)?.subscribe()?;
                match alone {
                    true => Ok(()),
                    false => tx.authorize(&o.ada, theirs, Right::Manage)?.grant(o.bob.person, Role::Owner),
                }
            })
            .unwrap();
        o.close_account(&o.ada);

        erase(&o, o.ada.person).unwrap();

        let db = raw(&o.tmp.data());
        for table in ["project_grant", "group_member", "subscription"] {
            let sql = format!("SELECT count(*) FROM {table} WHERE person_id = ?1");
            assert_eq!(db.query_row(&sql, [o.ada.person.to_string()], |r| r.get::<_, i64>(0)).unwrap(), 0, "{table}");
        }
        let projects = o.store.transaction(at(8), |tx| tx.administrator(&o.zoe)?.projects()).unwrap();
        let found = projects.iter().find(|p| p.id == theirs).unwrap();
        assert_eq!((found.members, found.owners), if alone { (0, 0) } else { (1, 1) });
    }
}

#[test]
fn everything_they_shared_is_withdrawn_from_every_project() {
    let o = Orbis::new();
    let (bye, _) = leaver(&o);
    let archived = o.store.transaction(at(2), |tx| Ok(tx.create_project(&o.ada, "Archived")?.project())).unwrap();
    o.store
        .transaction(at(2), |tx| {
            tx.authorize(&o.ada, archived, Right::Manage)?.grant(bye.person, Role::Contributor)?;
            tx.authorize(&o.bob, o.project, Right::Read)?.subscribe()
        })
        .unwrap();
    let same = Id::random().unwrap();
    let first = o.share(&bye, same, 1, "said by both").unwrap();
    let others = o.share(&o.bob, same, 1, "said by both").unwrap();
    let second = o.share(&bye, Id::random().unwrap(), 1, "only theirs").unwrap();
    let third = o
        .store
        .transaction(at(3), |tx| {
            let shared = tx.authorize(&bye, archived, Right::Contribute)?.share(&file(Id::random().unwrap(), 1, "archived"))?;
            tx.authorize(&o.ada, archived, Right::Manage)?.archive()?;
            Ok(shared)
        })
        .unwrap();
    let listed = |o: &Orbis| -> Vec<Id> {
        let meetings = o.store.transaction(at(4), |tx| tx.authorize(&o.bob, o.project, Right::Read)?.meetings()).unwrap();
        meetings.into_iter().map(|m| m.id).collect()
    };
    assert_eq!(listed(&o).len(), 3);

    assert!(matches!(o.store.withdraw_shared(at(7), &o.zoe, bye.person), Err(Error::AccountOpen)));
    o.close_account(&bye);
    for who in [&o.ada, &o.dan] {
        assert!(matches!(o.store.withdraw_shared(at(7), who, bye.person), Err(Error::Forbidden)));
    }
    let count = |o: &Orbis| o.store.transaction(at(7), |tx| tx.administrator(&o.zoe)?.shared_count(bye.person)).unwrap();
    assert_eq!(count(&o), SharedCount { meetings: 3, projects: 2 });

    assert_eq!(o.store.withdraw_shared(at(7), &o.zoe, bye.person).unwrap(), 3);

    assert_eq!(count(&o), SharedCount { meetings: 0, projects: 0 });
    assert_eq!(listed(&o), [others.id]);
    // The file somebody else shared too stays; the two that were only theirs are gone.
    assert_eq!(o.files(), [first.file.to_string()]);
    assert_eq!(o.read(&o.bob, others.id).unwrap(), b"said by both");
    let removed: Vec<String> = events(&o.store).into_iter().filter(|e| e.contains("\"meeting_removed\"")).collect();
    assert_eq!(removed.len(), 3);
    for entry in [first.id, second.id, third.id] {
        let event = removed.iter().find(|e| e.contains(&entry.to_string())).unwrap();
        for part in
            [format!("\"person\":\"{}\"", bye.person), format!("\"actor\":\"{}\"", o.zoe.person), "\"as_administrator\":1".to_owned()]
        {
            assert!(event.contains(&part), "{part}: {event}");
        }
    }
    // The owners see it in their project's history.
    let history = o.store.transaction(at(8), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.history(None)).unwrap();
    assert_eq!(history.events.iter().filter(|e| e.action == "meeting_removed").count(), 2);
    // Again changes nothing, and it works after the name was erased.
    erase(&o, bye.person).unwrap();
    assert_eq!(o.store.withdraw_shared(at(9), &o.zoe, bye.person).unwrap(), 0);
    // The administrator reads nothing for it (G6).
    assert!(matches!(o.may(&o.zoe, Right::Read), Err(Error::NotFound)));
}

#[test]
fn many_meetings_are_withdrawn_a_part_at_a_time_and_all_of_them() {
    let o = Orbis::new();
    let (bye, _) = leaver(&o);
    for n in 0..250 {
        o.share(&bye, Id::random().unwrap(), 1, &format!("made-up minutes {n}")).unwrap();
    }
    o.close_account(&bye);

    assert_eq!(o.store.withdraw_shared(at(7), &o.zoe, bye.person).unwrap(), 250);

    assert_eq!(o.files(), Vec::<String>::new());
}

#[test]
fn a_role_they_gave_is_said_to_come_from_no_name() {
    let o = Orbis::new();
    let (bye, _) = leaver(&o);
    o.store.transaction(at(2), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(bye.person, Role::Owner)).unwrap();
    o.store.transaction(at(3), |tx| tx.authorize(&bye, o.project, Right::Manage)?.grant(o.dan.person, Role::Reader)).unwrap();
    o.close_account(&bye);

    erase(&o, bye.person).unwrap();

    o.store
        .transaction(at(8), |tx| {
            let proof = tx.authorize(&o.ada, o.project, Right::Manage)?;
            let members = proof.members()?;
            let dan = members.iter().find(|m| m.id == o.dan.person).unwrap();
            assert_eq!(dan.own.as_ref().unwrap().granted_by.name, None);
            assert_eq!(proof.why(o.dan.person)?[0].granted_by.name, None);
            Ok(())
        })
        .unwrap();
}
