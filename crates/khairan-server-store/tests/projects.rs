#![cfg(test)]
//! What an owner removes, and a project's end: archived, reopened, deleted.

mod common;

use common::*;
use khairan_server_store::{Actor, Error, HISTORY_PAGE, Id, Right, Role, Status, Store};

fn new_id() -> Id {
    Id::random().unwrap()
}

/// Gives a role in Ada's project, as Ada.
fn give(o: &Orbis, who: &Actor, role: Role) {
    o.store.transaction(at(2), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(who.person, role)).unwrap();
}

fn archive(o: &Orbis, who: &Actor) -> Result<(), Error> {
    o.store.transaction(at(5), |tx| tx.authorize(who, o.project, Right::Manage)?.archive())
}

fn reopen(o: &Orbis, who: &Actor) -> Result<(), Error> {
    o.store.transaction(at(6), |tx| tx.authorize(who, o.project, Right::Manage)?.reopen())
}

fn delete(o: &Orbis, who: &Actor) -> Result<(), Error> {
    o.store.transaction(at(7), |tx| tx.authorize(who, o.project, Right::Manage)?.delete())
}

fn delete_as_administrator(o: &Orbis, who: &Actor) -> Result<(), Error> {
    o.store.transaction(at(7), |tx| tx.administrator(who)?.delete_project(o.project))
}

fn count(o: &Orbis, table: &str) -> i64 {
    raw(&o.tmp.data()).query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[test]
fn an_owner_removes_what_another_shared_and_the_log_says_whose_it_was() {
    for o in Orbis::both() {
        let share_id = new_id();
        let entry = o.share(&o.bob, share_id, 1, "bob's minutes").unwrap().id;
        o.withdraw(&o.ada, entry).unwrap();
        assert!(o.files().is_empty());
        assert_audited(
            &o.store,
            &[
                ("action", "meeting_removed"),
                ("actor", &o.ada.person.to_string()),
                ("project", &o.project.to_string()),
                ("entry", &entry.to_string()),
                ("share_id", &share_id.to_string()),
                ("person", &o.bob.person.to_string()),
            ],
        );
        // Who shared it still has their meeting, and may share it again.
        assert_eq!(o.share(&o.bob, share_id, 1, "bob's minutes").unwrap().status, Status::Created);
    }
}

#[test]
fn an_owner_who_withdraws_their_own_entry_withdraws_it() {
    let o = Orbis::new();
    let entry = o.share(&o.ada, new_id(), 1, "minutes").unwrap().id;
    o.withdraw(&o.ada, entry).unwrap();
    assert_audited(&o.store, &[("action", "meeting_withdrawn")]);
    assert!(!events(&o.store).pop().unwrap().contains("\"person\""));
}

#[test]
fn an_owner_does_not_change_what_another_shared() {
    for o in Orbis::both() {
        let share_id = new_id();
        let entry = o.share(&o.bob, share_id, 1, "bob's minutes").unwrap().id;
        let replaced =
            o.store.transaction(at(3), |tx| tx.authorize_entry(&o.ada, entry, Right::Manage)?.replace(entry, &file(share_id, 2, "ada's")));
        assert!(matches!(replaced, Err(Error::NotYours)));
        assert_eq!(o.read(&o.cleo, entry).unwrap(), b"bob's minutes");
    }
}

#[test]
fn only_an_owner_removes_what_another_shared() {
    for o in Orbis::both() {
        let entry = o.share(&o.ada, new_id(), 1, "ada's minutes").unwrap().id;
        assert!(matches!(o.withdraw(&o.bob, entry), Err(Error::NotYours)));
        assert!(matches!(o.withdraw(&o.cleo, entry), Err(Error::NotYours)));
        assert!(matches!(o.withdraw(&o.zoe, entry), Err(Error::NotFound)));
        assert!(matches!(o.withdraw(&o.dan, entry), Err(Error::NotFound)));
        // An administrator who reads the project is a reader like another.
        give(&o, &o.zoe, Role::Reader);
        assert!(matches!(o.withdraw(&o.zoe, entry), Err(Error::NotYours)));
        assert_eq!(o.files().len(), 1);
    }
}

#[test]
fn an_archived_project_takes_nothing_new() {
    for o in Orbis::both() {
        let (share_id, gone) = (new_id(), new_id());
        let entry = o.share(&o.bob, share_id, 1, "minutes").unwrap().id;
        let left = o.share(&o.bob, gone, 1, "left behind").unwrap().id;
        archive(&o, &o.ada).unwrap();
        assert_audited(&o.store, &[("action", "project_archived"), ("actor", &o.ada.person.to_string())]);

        let files = o.files();
        // A new meeting, a later version, and the very same one.
        for refused in [o.share(&o.bob, new_id(), 1, "new"), o.share(&o.bob, share_id, 2, "later"), o.share(&o.bob, share_id, 1, "minutes")]
        {
            assert!(matches!(refused, Err(Error::Archived)), "{refused:?}");
        }
        let replace = o
            .store
            .transaction(at(5), |tx| tx.authorize_entry(&o.bob, entry, Right::Contribute)?.replace(entry, &file(share_id, 2, "later")));
        assert!(matches!(replace, Err(Error::Archived)));
        assert_eq!(o.files(), files);

        // Read, subscribed to and synced as before; withdrawn, removed, and the members managed.
        assert_eq!(o.read(&o.cleo, entry).unwrap(), b"minutes");
        let listed = o
            .store
            .transaction(at(5), |tx| {
                tx.authorize(&o.cleo, o.project, Right::Read)?.subscribe()?;
                let proofs = tx.subscribed_projects(&o.cleo)?;
                Ok((proofs[0].info()?.archived, proofs[0].meetings()?.len()))
            })
            .unwrap();
        assert_eq!(listed, (true, 2));
        o.withdraw(&o.bob, entry).unwrap();
        o.withdraw(&o.ada, left).unwrap();
        give(&o, &o.dan, Role::Contributor);
        o.store.transaction(at(5), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.remove(o.dan.person)).unwrap();

        reopen(&o, &o.ada).unwrap();
        assert_audited(&o.store, &[("action", "project_reopened")]);
        assert_eq!(o.share(&o.bob, new_id(), 1, "new").unwrap().status, Status::Created);
    }
}

#[test]
fn a_role_is_said_before_that_a_project_is_archived() {
    for o in Orbis::both() {
        archive(&o, &o.ada).unwrap();
        assert!(matches!(o.share(&o.cleo, new_id(), 1, "minutes"), Err(Error::Forbidden)));
        assert!(matches!(o.share(&o.dan, new_id(), 1, "minutes"), Err(Error::NotFound)));
    }
}

#[test]
fn only_an_owner_archives_reopens_and_deletes() {
    for o in Orbis::both() {
        for refused in [archive(&o, &o.bob), archive(&o, &o.cleo), delete(&o, &o.bob), delete(&o, &o.cleo)] {
            assert!(matches!(refused, Err(Error::Forbidden)), "{refused:?}");
        }
        assert!(matches!(archive(&o, &o.zoe), Err(Error::NotFound)));
        assert!(matches!(delete(&o, &o.zoe), Err(Error::NotFound)));
        assert_eq!(count(&o, "project"), 1);
    }
}

#[test]
fn archiving_twice_is_one_event() {
    let o = Orbis::new();
    reopen(&o, &o.ada).unwrap();
    archive(&o, &o.ada).unwrap();
    let before = events(&o.store).len();
    archive(&o, &o.ada).unwrap();
    assert_eq!(events(&o.store).len(), before);
}

#[test]
fn a_deleted_project_leaves_nothing_but_its_ids_in_the_log() {
    let o = Orbis::new();
    let kept = o.share(&o.bob, new_id(), 1, "shared twice").unwrap();
    let share_id = new_id();
    let entry = o.share(&o.bob, share_id, 1, "only here").unwrap().id;
    let elsewhere =
        o.store.transaction(at(3), |tx| tx.create_project(&o.ada, "Ocelot")?.share(&file(new_id(), 1, "shared twice"))).unwrap();
    o.store.transaction(at(3), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.subscribe()).unwrap();
    delete(&o, &o.ada).unwrap();

    assert_audited(&o.store, &[("action", "project_deleted"), ("actor", &o.ada.person.to_string()), ("project", &o.project.to_string())]);
    assert_eq!(o.files(), [kept.file.to_string()]);
    assert_eq!(o.read(&o.ada, elsewhere.id).unwrap(), b"shared twice");
    assert_eq!((count(&o, "project"), count(&o, "project_grant"), count(&o, "shared_meeting"), count(&o, "subscription")), (1, 1, 1, 0));
    assert!(o.store.transaction(at(8), |tx| tx.subscribed_projects(&o.cleo).map(|p| p.len())).unwrap() == 0);
    for person in [&o.ada, &o.bob, &o.cleo] {
        assert!(matches!(o.read(person, entry), Err(Error::NotFound)));
        let asked = o.store.transaction(at(8), |tx| tx.authorize(person, o.project, Right::Read).map(|_| ()));
        assert!(matches!(asked, Err(Error::NotFound)));
    }
    let log = events(&o.store).join("\n");
    assert!(log.contains(&entry.to_string()) && log.contains(&share_id.to_string()));
    assert!(!log.contains("Tamarin"));
    assert!(matches!(o.store.verify_audit().unwrap(), khairan_server_store::Verification::Intact { .. }));
}

#[test]
fn an_archived_project_is_deleted_too() {
    let o = Orbis::new();
    archive(&o, &o.ada).unwrap();
    delete(&o, &o.ada).unwrap();
    assert_eq!(count(&o, "project"), 0);
}

#[test]
fn a_deletion_that_is_rolled_back_keeps_every_file() {
    let o = Orbis::new();
    let entry = o.share(&o.bob, new_id(), 1, "minutes").unwrap().id;
    let rolled_back: Result<(), Error> = o.store.transaction(at(7), |tx| {
        tx.authorize(&o.ada, o.project, Right::Manage)?.delete()?;
        Err(Error::Conflict)
    });
    assert!(rolled_back.is_err());
    assert_eq!(o.read(&o.cleo, entry).unwrap(), b"minutes");
}

#[test]
fn an_administrator_deletes_only_a_project_with_no_owner_whose_account_is_open() {
    let o = Orbis::new();
    o.share(&o.bob, new_id(), 1, "minutes").unwrap();
    // Ada has not signed in for long: their account is still open.
    let later = o.store.transaction(at(1_000_000), |tx| tx.administrator(&o.zoe)?.delete_project(o.project));
    assert!(matches!(later, Err(Error::HasOwner)), "{later:?}");
    // One who reads the project, or who is nobody to the server, is asked nothing about its owners.
    assert!(matches!(delete_as_administrator(&o, &o.bob), Err(Error::Forbidden)));
    o.close_account(&o.ada);
    delete_as_administrator(&o, &o.zoe).unwrap();
    assert_audited(&o.store, &[("action", "project_deleted"), ("actor", &o.zoe.person.to_string()), ("project", &o.project.to_string())]);
    assert!(events(&o.store).pop().unwrap().contains("\"as_administrator\":1"));
    assert!(o.files().is_empty());
    // The second of two administrators finds nothing, and writes nothing.
    let before = events(&o.store).len();
    assert!(matches!(delete_as_administrator(&o, &o.zoe), Err(Error::NotFound)));
    assert_eq!(events(&o.store).len(), before);
}

#[test]
fn an_owner_named_meanwhile_stops_the_administrator() {
    let o = Orbis::new();
    o.close_account(&o.ada);
    o.store.transaction(at(6), |tx| tx.administrator(&o.zoe)?.grant(o.project, o.bob.person, Role::Owner, false)).unwrap();
    assert!(matches!(delete_as_administrator(&o, &o.zoe), Err(Error::HasOwner)));
    assert_eq!(count(&o, "project"), 1);
}

/// The path exists on purpose, and leaves a trace at each step.
#[test]
fn an_administrator_who_takes_the_owners_away_first_is_logged_at_each_step() {
    let o = Orbis::new();
    o.store.transaction(at(6), |tx| tx.administrator(&o.zoe)?.remove(o.project, o.ada.person, true)).unwrap();
    delete_as_administrator(&o, &o.zoe).unwrap();
    let log = events(&o.store);
    let [.., removed, deleted] = log.as_slice() else { panic!("{log:?}") };
    for (event, action) in [(removed, "role_removed"), (deleted, "project_deleted")] {
        assert!(event.contains(action) && event.contains("\"as_administrator\":1"), "{event}");
    }
}

#[test]
fn the_history_shows_what_was_archived_reopened_and_removed() {
    let o = Orbis::new();
    let mine = o.share(&o.ada, new_id(), 1, "ada's").unwrap().id;
    let bobs = o.share(&o.bob, new_id(), 1, "bob's").unwrap().id;
    o.withdraw(&o.ada, mine).unwrap();
    o.withdraw(&o.ada, bobs).unwrap();
    archive(&o, &o.ada).unwrap();
    reopen(&o, &o.ada).unwrap();
    let history = o.store.transaction(at(7), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.history(None)).unwrap();
    assert!(history.events.len() < usize::from(HISTORY_PAGE));
    let seen: Vec<&str> = history.events.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(&seen[..3], ["project_reopened", "project_archived", "meeting_removed"]);
    assert_eq!(seen.iter().filter(|action| action.starts_with("meeting")).count(), 1);
    assert_eq!(history.events[2].person.as_ref().unwrap().name.as_deref(), Some("bob"));
}

#[test]
fn a_share_that_replaces_only_puts_back_nothing_that_is_gone() {
    let o = Orbis::new();
    let share_id = new_id();
    let replace = |exported: i64, text: &str| {
        o.store
            .transaction(at(4), |tx| tx.authorize(&o.bob, o.project, Right::Contribute)?.share_replacing(&file(share_id, exported, text)))
    };
    assert!(matches!(replace(1, "never shared"), Err(Error::NotShared)));
    let entry = o.share(&o.bob, share_id, 1, "minutes").unwrap().id;
    assert_eq!(replace(2, "corrected").unwrap().status, Status::Updated);
    assert_eq!(replace(2, "corrected").unwrap().status, Status::Unchanged);
    o.withdraw(&o.ada, entry).unwrap();
    let before = events(&o.store).len();
    assert!(matches!(replace(3, "put back"), Err(Error::NotShared)));
    assert!(o.files().is_empty());
    assert_eq!((count(&o, "shared_meeting"), events(&o.store).len()), (0, before));
    // Another's entry of the same share id is not the caller's.
    o.share(&o.ada, share_id, 1, "ada's").unwrap();
    assert!(matches!(replace(3, "put back"), Err(Error::NotShared)));
    let store: &Store = &o.store;
    assert!(matches!(
        store.transaction(at(4), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.share_replacing(&file(share_id, 3, "x"))),
        Err(Error::Forbidden)
    ));
}
