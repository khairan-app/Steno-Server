//! The storage limits an operator may set: for a project, a person and the whole server.
#![cfg(test)]

mod common;

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Barrier;

use common::{Orbis, TempDir, at, events, file, raw};
use khairan_server_store::{
    Actor, Error, Holding, Id, Limit, Operator, Right, Role, Shared, Status, StorageLimits, Store, check_backup, restore,
};

const NONE: StorageLimits = StorageLimits { project: None, person: None, server: None };

fn only(limit: Limit, bytes: u64) -> StorageLimits {
    match limit {
        Limit::Project => StorageLimits { project: Some(bytes), ..NONE },
        Limit::Person => StorageLimits { person: Some(bytes), ..NONE },
        Limit::Server => StorageLimits { server: Some(bytes), ..NONE },
    }
}

const EACH: [Limit; 3] = [Limit::Project, Limit::Person, Limit::Server];

fn new_id() -> Id {
    Id::random().unwrap()
}

/// What a text of `bytes` bytes holds, another for each `letter`.
fn text(letter: char, bytes: usize) -> String {
    std::iter::repeat_n(letter, bytes).collect()
}

fn share_in(o: &Orbis, who: &Actor, project: Id, share_id: Id, exported_at: i64, text: &str) -> Result<Shared, Error> {
    o.store.transaction(at(3), |tx| tx.authorize(who, project, Right::Contribute)?.share(&file(share_id, exported_at, text)))
}

/// Another project of Ada's, where Bob contributes.
fn another(o: &Orbis) -> Id {
    o.store
        .transaction(at(2), |tx| {
            let project = tx.create_project(&o.ada, "Orbis web")?.project();
            tx.authorize(&o.ada, project, Right::Manage)?.grant(o.bob.person, Role::Contributor)?;
            Ok(project)
        })
        .unwrap()
}

/// The entries, the files and the events: what a refusal leaves as it was.
fn kept(o: &Orbis) -> (i64, usize, usize) {
    let rows = raw(&o.tmp.data()).query_row("SELECT count(*) FROM shared_meeting", [], |r| r.get(0)).unwrap();
    (rows, o.files().len(), events(&o.store).len())
}

fn refused(result: Result<Shared, Error>, limit: Limit) {
    match result {
        Err(Error::StorageFull(full)) => assert_eq!(full, limit),
        other => panic!("expected the {limit:?} limit, got {other:?}"),
    }
}

#[test]
fn a_share_up_to_the_limit_is_taken_and_one_byte_more_is_refused_and_leaves_nothing() {
    for limit in EACH {
        let mut o = Orbis::new();
        o.store.limit_storage(only(limit, 100));
        o.share(&o.bob, new_id(), 1, &text('a', 60)).unwrap();
        let before = kept(&o);
        refused(o.share(&o.bob, new_id(), 1, &text('b', 41)), limit);
        assert_eq!(kept(&o), before, "{limit:?}");
        o.share(&o.bob, new_id(), 1, &text('b', 40)).unwrap();
        refused(o.share(&o.bob, new_id(), 1, "c"), limit);
    }
}

#[test]
fn a_project_counts_its_own_files_a_person_theirs_everywhere_and_the_server_all() {
    for limit in EACH {
        let mut o = Orbis::new();
        let other = another(&o);
        o.store.limit_storage(only(limit, 100));
        share_in(&o, &o.bob, other, new_id(), 1, &text('a', 80)).unwrap();
        // An archived project takes nothing new, and what it holds still counts.
        o.store.transaction(at(3), |tx| tx.authorize(&o.ada, other, Right::Manage)?.archive()).unwrap();
        let by_bob = o.share(&o.bob, new_id(), 1, &text('b', 30));
        let by_ada = o.share(&o.ada, new_id(), 1, &text('c', 30));
        match limit {
            Limit::Project => assert!(by_bob.is_ok() && by_ada.is_ok()),
            Limit::Person => {
                refused(by_bob, limit);
                assert!(by_ada.is_ok());
            }
            Limit::Server => {
                refused(by_bob, limit);
                refused(by_ada, limit);
            }
        }
    }
}

#[test]
fn the_same_bytes_count_each_time_they_are_shared() {
    for limit in EACH {
        let mut o = Orbis::new();
        o.store.limit_storage(only(limit, 100));
        o.share(&o.bob, new_id(), 1, &text('a', 60)).unwrap();
        refused(o.share(&o.bob, new_id(), 1, &text('a', 60)), limit);
    }
}

#[test]
fn under_a_lowered_limit_what_is_no_larger_is_still_taken_and_nothing_is_deleted() {
    for limit in EACH {
        let mut o = Orbis::new();
        let id = new_id();
        let first = o.share(&o.bob, id, 1, &text('a', 60)).unwrap();
        o.store.limit_storage(only(limit, 10));
        refused(o.share(&o.bob, new_id(), 1, "b"), limit);
        assert_eq!(o.share(&o.bob, id, 1, &text('a', 60)).unwrap().status, Status::Unchanged);
        assert_eq!(o.share(&o.bob, id, 2, &text('c', 60)).unwrap().status, Status::Updated);
        assert_eq!(o.share(&o.bob, id, 3, &text('d', 50)).unwrap().status, Status::Updated);
        let before = kept(&o);
        refused(o.share(&o.bob, id, 4, &text('e', 51)), limit);
        assert_eq!(kept(&o), before);
        assert_eq!(o.read(&o.cleo, first.id).unwrap(), text('d', 50).into_bytes());
    }
}

#[test]
fn a_larger_update_counts_only_what_it_adds() {
    for limit in EACH {
        let mut o = Orbis::new();
        let id = new_id();
        o.store.limit_storage(only(limit, 100));
        let first = o.share(&o.bob, id, 1, &text('a', 60)).unwrap();
        assert_eq!(o.share(&o.bob, id, 2, &text('b', 100)).unwrap().id, first.id);
        refused(o.share(&o.bob, id, 3, &text('c', 101)), limit);
        // The entry now counts for its new size.
        refused(o.share(&o.bob, new_id(), 1, "n"), limit);
        // By the entry too, as the contract's `PUT` does.
        let replace = |text: &str| {
            o.store.transaction(at(3), |tx| tx.authorize_entry(&o.bob, first.id, Right::Contribute)?.replace(first.id, &file(id, 9, text)))
        };
        refused(replace(&text('d', 101)), limit);
        assert_eq!(replace(&text('d', 100)).unwrap().status, Status::Updated);
    }
}

#[test]
fn an_owner_updating_what_somebody_who_left_had_shared_is_not_held_to_a_persons_limit() {
    for limit in EACH {
        let mut o = Orbis::new();
        let id = new_id();
        let entry = o.share(&o.bob, id, 1, &text('a', 60)).unwrap().id;
        o.share(&o.ada, new_id(), 1, &text('b', 30)).unwrap();
        o.close_account(&o.bob);
        // Ada holds 30 of her own: under 35, only her own limit could stop this one.
        o.store.limit_storage(only(limit, if limit == Limit::Person { 35 } else { 95 }));
        let replaced = o
            .store
            .transaction(at(7), |tx| tx.authorize_entry(&o.ada, entry, Right::Contribute)?.replace(entry, &file(id, 2, &text('c', 90))));
        match limit {
            Limit::Person => assert_eq!(replaced.unwrap().status, Status::Updated),
            _ => refused(replaced, limit),
        }
    }
}

#[test]
fn two_shares_at_once_do_not_pass_together() {
    for limit in EACH {
        let mut o = Orbis::new();
        o.store.limit_storage(only(limit, 100));
        for round in 0..20 {
            let start = Barrier::new(2);
            let share = |letter| {
                start.wait();
                o.share(&o.bob, new_id(), 1, &text(letter, 60))
            };
            let (a, b) = std::thread::scope(|s| {
                let a = s.spawn(|| share('a'));
                let b = share('b');
                (a.join().unwrap(), b)
            });
            let (taken, other) = if a.is_ok() { (a, b) } else { (b, a) };
            refused(other, limit);
            o.withdraw(&o.bob, taken.unwrap_or_else(|e| panic!("round {round}: {e}")).id).unwrap();
        }
    }
}

#[test]
fn a_withdrawal_and_a_deleted_project_make_room_at_once() {
    for limit in EACH {
        let mut o = Orbis::new();
        let other = another(&o);
        o.store.limit_storage(only(limit, 100));
        let entry = o.share(&o.bob, new_id(), 1, &text('a', 100)).unwrap().id;
        o.withdraw(&o.bob, entry).unwrap();
        o.share(&o.bob, new_id(), 1, &text('b', 100)).unwrap();
        o.store.transaction(at(8), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.delete()).unwrap();
        share_in(&o, &o.bob, other, new_id(), 1, &text('c', 100)).unwrap();
    }
}

#[test]
fn a_restored_backup_counts_the_same() {
    let o = Orbis::new();
    o.share(&o.bob, new_id(), 1, &text('a', 60)).unwrap();
    let backup = o.tmp.0.join("backup");
    Operator::open(&o.tmp.data()).unwrap().backup(at(9), &backup).unwrap();
    check_backup(&backup).unwrap();
    let into = TempDir::new();
    std::fs::create_dir(into.data()).unwrap();
    std::fs::set_permissions(into.data(), std::fs::Permissions::from_mode(0o700)).unwrap();
    restore(at(10), &backup, &into.data()).unwrap();
    let mut restored = Store::open(&into.data()).unwrap();
    assert_eq!(restored.stored_bytes().unwrap(), 60);
    restored.limit_storage(only(Limit::Project, 100));
    // Sign-ins are in no backup: the same person signs in again.
    let actor = restored.authenticate(at(11), &common::sign_in(&restored, "bob").1.access_token).unwrap();
    let share = |bytes| {
        restored.transaction(at(11), |tx| tx.authorize(&actor, o.project, Right::Contribute)?.share(&file(new_id(), 1, &text('b', bytes))))
    };
    refused(share(41), Limit::Project);
    share(40).unwrap();
}

#[test]
fn what_is_held_is_said_only_where_a_limit_is_set() {
    let mut o = Orbis::new();
    let other = another(&o);
    o.share(&o.bob, new_id(), 1, &text('a', 60)).unwrap();
    share_in(&o, &o.bob, other, new_id(), 1, &text('b', 10)).unwrap();
    o.share(&o.ada, new_id(), 1, &text('c', 5)).unwrap();

    let project = |o: &Orbis, who: &Actor| o.store.transaction(at(4), |tx| tx.authorize(who, o.project, Right::Read)?.storage());
    let mine = |o: &Orbis, who: &Actor| o.store.transaction(at(4), |tx| tx.my_storage(who)).unwrap();
    let listed = |o: &Orbis| {
        let projects = o.store.transaction(at(4), |tx| tx.administrator(&o.zoe)?.projects()).unwrap();
        projects.into_iter().map(|p| (p.name.clone(), p.storage)).collect::<Vec<_>>()
    };
    assert_eq!(project(&o, &o.bob).unwrap(), None);
    assert_eq!(mine(&o, &o.bob), None);
    assert!(listed(&o).iter().all(|(_, held)| held.is_none()));
    assert_eq!(o.store.stored_bytes().unwrap(), 75);

    o.store.limit_storage(StorageLimits { project: Some(100), person: Some(200), server: None });
    let held = |bytes, limit| Some(Holding { bytes, limit });
    assert_eq!(project(&o, &o.bob).unwrap(), held(65, 100));
    assert_eq!(project(&o, &o.ada).unwrap(), held(65, 100));
    // Who may not share there is told nothing of it.
    assert_eq!(project(&o, &o.cleo).unwrap(), None);
    assert_eq!(mine(&o, &o.bob), held(70, 200));
    assert_eq!(mine(&o, &o.cleo), held(0, 200));
    assert_eq!(listed(&o), [("Orbis web".to_owned(), held(10, 100)), ("Tamarin API".to_owned(), held(65, 100))]);
}
