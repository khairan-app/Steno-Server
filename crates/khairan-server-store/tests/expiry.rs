//! A role given to a person may end by itself (#128): from that moment everything is as after a
//! removal (G8), whatever is asked first, and a role through a group goes on.
#![cfg(test)]

mod common;

use common::*;
use khairan_server_store::{Actor, Error, Id, Operator, Right, Role, Store, restore};

const END: i64 = 1_000;

fn until(o: &Orbis, who: &Actor, role: Role, end: i64) -> Result<(), Error> {
    o.store.transaction(at(10), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant_until(who.person, role, at(end)))
}

fn may_at(o: &Orbis, seconds: i64, who: &Actor, right: Right) -> Result<(), Error> {
    o.store.transaction(at(seconds), |tx| tx.authorize(who, o.project, right).map(drop))
}

fn listed(o: &Orbis, seconds: i64, who: &Actor) -> (usize, usize) {
    o.store.transaction(at(seconds), |tx| Ok((tx.member_projects(who)?.len(), tx.subscribed_projects(who)?.len()))).unwrap()
}

fn subscribe(o: &Orbis, who: &Actor) {
    o.store.transaction(at(11), |tx| tx.authorize(who, o.project, Right::Read)?.subscribe()).unwrap();
}

/// The events of this action, as the export writes them.
fn of(store: &Store, action: &str) -> Vec<String> {
    events(store).into_iter().filter(|line| line.contains(&format!("\"action\":\"{action}\""))).collect()
}

fn ms(seconds: i64) -> String {
    at(seconds).millis().to_string()
}

#[test]
fn a_second_before_it_reads_and_a_second_after_it_is_as_after_a_removal() {
    let o = Orbis::new();
    let shared = o.share(&o.bob, Id::random().unwrap(), 1, "made-up minutes").unwrap();
    let entry = shared.id;
    until(&o, &o.cleo, Role::Reader, END).unwrap();
    subscribe(&o, &o.cleo);
    assert!(may_at(&o, END - 1, &o.cleo, Right::Read).is_ok());
    assert!(o.store.read_meeting_file(at(END - 1), &o.cleo, entry).is_ok());
    assert_eq!(listed(&o, END - 1, &o.cleo), (1, 1));
    assert!(of(&o.store, "role_ended").is_empty());

    assert!(matches!(o.store.read_meeting_file(at(END), &o.cleo, entry), Err(Error::NotFound)));
    assert!(matches!(may_at(&o, END + 1, &o.cleo, Right::Read), Err(Error::NotFound)));
    assert_eq!(listed(&o, END + 1, &o.cleo), (0, 0));
    let members = o.store.transaction(at(END + 1), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.members()).unwrap();
    assert_eq!(members.len(), 2);
    let projects = o.store.transaction(at(END + 1), |tx| tx.administrator(&o.zoe)?.projects()).unwrap();
    assert_eq!(projects[0].members, 2);

    // Written once, at the hour of the end, whatever asked first and however often.
    let ended = of(&o.store, "role_ended");
    assert_eq!(ended.len(), 1, "{ended:?}");
    let person = format!("\"person\":\"{}\"", o.cleo.person);
    assert!(ended[0].contains(&person) && ended[0].contains("\"role\":\"reader\""), "{}", ended[0]);
    assert!(
        ended[0].contains(&format!("\"at_ms\":{}", ms(END))) && ended[0].contains(&format!("\"ends_at_ms\":{}", ms(END))),
        "{}",
        ended[0]
    );
    assert!(matches!(o.store.verify_audit().unwrap(), khairan_server_store::Verification::Intact { .. }));
}

/// A contributor whose role ended is nobody there, as one who was removed: the same answers.
#[test]
fn what_a_contributor_shared_is_treated_as_after_a_removal() {
    let answers = |ends: bool| {
        let o = Orbis::new();
        let share = Id::random().unwrap();
        let entry = o.share(&o.bob, share, 1, "made-up minutes").unwrap().id;
        if ends {
            until(&o, &o.bob, Role::Contributor, END).unwrap();
        } else {
            o.store.transaction(at(10), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.remove(o.bob.person)).unwrap();
        }
        let update = o.store.transaction(at(END), |tx| {
            tx.authorize(&o.bob, o.project, Right::Contribute)?.share(&file(share, 2, "made-up minutes, again")).map(drop)
        });
        let withdraw = o.store.transaction(at(END), |tx| tx.authorize_entry(&o.bob, entry, Right::Read)?.withdraw(entry));
        format!("{update:?} {withdraw:?}")
    };
    assert_eq!(answers(true), answers(false));
}

#[test]
fn a_role_through_a_group_goes_on() {
    let o = Orbis::by_group();
    until(&o, &o.cleo, Role::Contributor, END).unwrap();
    subscribe(&o, &o.cleo);
    assert!(may_at(&o, END - 1, &o.cleo, Right::Contribute).is_ok());
    assert!(matches!(may_at(&o, END, &o.cleo, Right::Contribute), Err(Error::Forbidden)));
    assert!(may_at(&o, END, &o.cleo, Right::Read).is_ok());
    assert_eq!(listed(&o, END, &o.cleo), (1, 1));
}

#[test]
fn a_role_given_again_brings_no_old_subscription_and_the_end_is_still_said() {
    let o = Orbis::new();
    until(&o, &o.cleo, Role::Reader, END).unwrap();
    subscribe(&o, &o.cleo);
    // Nothing asked anything since the end: the new role is the first to.
    o.store.transaction(at(END + 5), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.cleo.person, Role::Reader)).unwrap();
    assert_eq!(listed(&o, END + 6, &o.cleo), (1, 0));
    assert_eq!(of(&o.store, "role_ended").len(), 1);
    assert_audited(&o.store, &[("action", "role_granted")]);
}

#[test]
fn the_end_is_given_moved_and_removed_and_each_is_an_event() {
    let o = Orbis::new();
    until(&o, &o.cleo, Role::Reader, END).unwrap();
    assert_audited(&o.store, &[("action", "role_end_changed"), ("role", "reader")]);
    assert!(may_at(&o, 500, &o.cleo, Right::Read).is_ok());
    // Moved by an owner while the person reads.
    until(&o, &o.cleo, Role::Reader, 2 * END).unwrap();
    assert!(may_at(&o, END + 500, &o.cleo, Right::Read).is_ok());
    until(&o, &o.cleo, Role::Reader, 2 * END).unwrap();
    assert_eq!(of(&o.store, "role_end_changed").len(), 2, "the same end again is nothing");
    until(&o, &o.cleo, Role::Contributor, 2 * END).unwrap();
    assert!(events(&o.store).pop().unwrap().contains(&format!("\"ends_at_ms\":{}", ms(2 * END))));
    o.store.transaction(at(11), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.cleo.person, Role::Contributor)).unwrap();
    assert_audited(&o.store, &[("action", "role_end_changed")]);
    assert!(!events(&o.store).pop().unwrap().contains("ends_at_ms"));
    assert!(may_at(&o, 3 * END, &o.cleo, Right::Read).is_ok());

    // A new person, with an end from the start.
    until(&o, &o.dan, Role::Reader, END).unwrap();
    assert_audited(&o.store, &[("action", "role_granted")]);
    assert!(events(&o.store).pop().unwrap().contains(&format!("\"ends_at_ms\":{}", ms(END))));
}

#[test]
fn an_owner_has_no_end_and_an_end_is_from_now_to_five_years() {
    let o = Orbis::new();
    for (role, end) in [(Role::Owner, END), (Role::Reader, 10), (Role::Reader, 5 * 367 * 86_400)] {
        assert!(matches!(until(&o, &o.cleo, role, end), Err(Error::InvalidInput(_))), "{role:?} {end}");
    }
    until(&o, &o.cleo, Role::Reader, END).unwrap();
    // Made an owner, the date goes.
    o.store.transaction(at(11), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.cleo.person, Role::Owner)).unwrap();
    assert!(may_at(&o, 2 * END, &o.cleo, Right::Manage).is_ok());
    // The last owner cannot be given an end by way of another role.
    let alone = Orbis::new();
    assert!(matches!(until(&alone, &alone.ada, Role::Reader, END), Err(Error::LastOwner)));
}

#[test]
fn the_upkeep_pass_writes_the_end_that_nobody_asked_about() {
    let o = Orbis::new();
    until(&o, &o.cleo, Role::Reader, END).unwrap();
    o.store.prune_audit(at(END + 60), std::time::Duration::from_secs(365 * 86_400)).unwrap();
    assert_eq!(of(&o.store, "role_ended").len(), 1);
}

#[test]
fn a_restored_server_ends_what_passed_meanwhile() {
    let o = Orbis::new();
    until(&o, &o.cleo, Role::Reader, END).unwrap();
    let folder = o.tmp.0.join("backup");
    Operator::open(&o.tmp.data()).unwrap().backup(at(20), &folder).unwrap();
    let restored = o.tmp.0.join("restored");
    std::fs::create_dir(&restored).unwrap();
    std::fs::set_permissions(&restored, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    restore(at(END + 100), &folder, &restored).unwrap();
    let store = Store::open(&restored).unwrap();
    // Every computer is signed out by the restore: the first thing asked of the store is enough.
    store.transaction(at(END + 200), |_| Ok(())).unwrap();
    assert_eq!(of(&store, "role_ended").len(), 1);
}
