//! Groups of the directory that an administrator chose, and the roles they give (#38, #90).
#![cfg(test)]

mod common;

use common::*;
use khairan_server_store::{Actor, Error, Id, Period, Right, Role, SignIn, Wanted};

const MANAGERS: &str = "orbis-managers";
const ENGINEERS: &str = "orbis-engineers";

fn refused<T: std::fmt::Debug>(result: Result<T, Error>, is: fn(&Error) -> bool) {
    let why = result.expect_err("it was let through");
    assert!(is(&why), "{why:?}");
}

/// `name` signs in again, the provider saying they are in these groups.
fn comes_back(orbis: &Orbis, name: &str, groups: &[&str]) -> Actor {
    let groups: Vec<String> = groups.iter().map(|g| (*g).to_owned()).collect();
    let who = SignIn {
        issuer: "https://id.orbis.example",
        subject: name,
        name,
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups: &groups,
    };
    let tokens = orbis.store.sign_in(at(7), &who, WEEK).unwrap().1;
    orbis.store.authenticate(at(7), &tokens.access_token).unwrap()
}

fn add(orbis: &Orbis, value: &str, name: &str) -> Id {
    orbis.store.transaction(at(8), |tx| tx.administrator(&orbis.zoe)?.add_group(value, name)).unwrap()
}

/// Ada, who owns the project, gives the group a role there.
fn give(orbis: &Orbis, group: Id, role: Role) -> Result<(), Error> {
    orbis.store.transaction(at(9), |tx| tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.grant_group(group, role))
}

fn take(orbis: &Orbis, group: Id) -> Result<(), Error> {
    orbis.store.transaction(at(9), |tx| tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.remove_group_role(group))
}

/// The events of this action, as exported.
fn said(orbis: &Orbis, action: &str) -> Vec<String> {
    let action = format!("\"action\":\"{action}\"");
    events(&orbis.store).into_iter().filter(|line| line.contains(&action)).collect()
}

fn listed(orbis: &Orbis, who: &Actor) -> bool {
    let projects = orbis.store.transaction(at(10), |tx| Ok(tx.member_projects(who)?.iter().map(|p| p.project()).collect::<Vec<_>>()));
    projects.unwrap().contains(&orbis.project)
}

fn subscribed(orbis: &Orbis, who: &Actor) -> bool {
    let projects = orbis.store.transaction(at(10), |tx| Ok(tx.subscribed_projects(who)?.len()));
    projects.unwrap() == 1
}

fn subscribe(orbis: &Orbis, who: &Actor) {
    orbis.store.transaction(at(10), |tx| tx.authorize(who, orbis.project, Right::Read)?.subscribe()).unwrap();
}

#[test]
fn a_group_gives_its_members_the_role_it_is_given() {
    for (role, allowed, not) in [
        (Role::Reader, &[Right::Read][..], &[Right::Contribute, Right::Manage][..]),
        (Role::Contributor, &[Right::Read, Right::Contribute], &[Right::Manage]),
        (Role::Owner, &[Right::Read, Right::Contribute, Right::Manage], &[]),
    ] {
        let orbis = Orbis::new();
        let engineers = add(&orbis, ENGINEERS, "Engineers");
        let dan = comes_back(&orbis, "dan", &[ENGINEERS]);
        refused(orbis.may(&dan, Right::Read), |why| matches!(why, Error::NotFound));
        give(&orbis, engineers, role).unwrap();
        for right in allowed {
            orbis.may(&dan, *right).unwrap();
        }
        for right in not {
            refused(orbis.may(&dan, *right), |why| matches!(why, Error::Forbidden));
        }
        assert!(listed(&orbis, &dan));
    }
}

#[test]
fn a_person_has_the_highest_of_their_own_role_and_of_their_groups() {
    let orbis = Orbis::new();
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    let cleo = comes_back(&orbis, "cleo", &[ENGINEERS]);
    give(&orbis, engineers, Role::Contributor).unwrap();
    orbis.may(&cleo, Right::Contribute).unwrap();
    let bob = comes_back(&orbis, "bob", &[ENGINEERS]);
    orbis.may(&bob, Right::Contribute).unwrap();
    take(&orbis, engineers).unwrap();
    refused(orbis.may(&cleo, Right::Contribute), |why| matches!(why, Error::Forbidden));
    orbis.may(&cleo, Right::Read).unwrap();
}

/// G8: at the next request once the server knows.
#[test]
fn out_of_a_group_is_refused_at_once_and_the_subscription_ends_with_the_last_role() {
    let orbis = Orbis::new();
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    give(&orbis, engineers, Role::Contributor).unwrap();
    let dan = comes_back(&orbis, "dan", &[ENGINEERS]);
    let cleo = comes_back(&orbis, "cleo", &[ENGINEERS]);
    subscribe(&orbis, &dan);
    subscribe(&orbis, &cleo);
    assert!(subscribed(&orbis, &dan));

    comes_back(&orbis, "dan", &[]);
    comes_back(&orbis, "cleo", &[]);
    refused(orbis.may(&dan, Right::Read), |why| matches!(why, Error::NotFound));
    assert!(!listed(&orbis, &dan) && !subscribed(&orbis, &dan));
    // Cleo is a reader on their own: they keep the project, and their subscription.
    assert!(subscribed(&orbis, &cleo));
    // And nothing comes back by itself.
    let dan = comes_back(&orbis, "dan", &[ENGINEERS]);
    assert!(listed(&orbis, &dan) && !subscribed(&orbis, &dan));
}

#[test]
fn taking_the_role_from_a_group_or_the_group_from_the_list_ends_it_too() {
    for by_the_list in [false, true] {
        let orbis = Orbis::new();
        let engineers = add(&orbis, ENGINEERS, "Engineers");
        give(&orbis, engineers, Role::Reader).unwrap();
        let dan = comes_back(&orbis, "dan", &[ENGINEERS]);
        subscribe(&orbis, &dan);
        if by_the_list {
            orbis.store.transaction(at(10), |tx| tx.administrator(&orbis.zoe)?.remove_group(engineers, false)).unwrap();
        } else {
            take(&orbis, engineers).unwrap();
        }
        refused(orbis.may(&dan, Right::Read), |why| matches!(why, Error::NotFound));
        assert!(!subscribed(&orbis, &dan));
        assert_eq!(said(&orbis, "group_role_removed").len(), 1);
    }
}

#[test]
fn a_role_gained_changed_or_lost_through_a_group_is_an_event_of_the_project() {
    let orbis = Orbis::new();
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    let managers = add(&orbis, MANAGERS, "Managers");
    give(&orbis, engineers, Role::Reader).unwrap();
    give(&orbis, managers, Role::Owner).unwrap();
    let dan = comes_back(&orbis, "dan", &[ENGINEERS]);
    let gained = said(&orbis, "role_gained_by_group");
    assert_eq!(gained.len(), 1);
    for part in [
        format!("\"project\":\"{}\"", orbis.project),
        format!("\"person\":\"{}\"", dan.person),
        format!("\"group_id\":\"{engineers}\""),
        "\"role\":\"reader\"".to_owned(),
        "\"source\":\"sign_in\"".to_owned(),
    ] {
        assert!(gained[0].contains(&part), "no {part} in {}", gained[0]);
    }
    comes_back(&orbis, "dan", &[ENGINEERS]);
    comes_back(&orbis, "dan", &[ENGINEERS, MANAGERS]);
    comes_back(&orbis, "dan", &[ENGINEERS]);
    comes_back(&orbis, "dan", &[]);
    assert_eq!(said(&orbis, "role_gained_by_group").len(), 1);
    assert_eq!(said(&orbis, "role_changed_by_group").len(), 2);
    assert_eq!(said(&orbis, "role_lost_by_group").len(), 1);
    // Who already had as high a role makes no event.
    comes_back(&orbis, "bob", &[ENGINEERS]);
    assert_eq!(said(&orbis, "role_gained_by_group").len(), 1);

    let history = orbis.store.transaction(at(11), |tx| tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.history(None)).unwrap();
    let lost = history.events.iter().find(|e| e.action == "role_lost_by_group").expect("the owner does not see it");
    assert_eq!(lost.group.as_ref().map(|g| g.name.as_deref().unwrap()), Some("Engineers"));
}

/// An owner's gift to a group is one event, however many are in it: who is, the members show.
#[test]
fn a_role_given_to_a_group_is_one_event_and_one_more_for_who_gave_it_to_themselves() {
    let orbis = Orbis::new();
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    comes_back(&orbis, "dan", &[ENGINEERS]);
    give(&orbis, engineers, Role::Reader).unwrap();
    give(&orbis, engineers, Role::Reader).unwrap();
    assert_eq!(said(&orbis, "group_role_granted").len(), 1);
    assert_eq!(said(&orbis, "role_gained_by_group").len(), 0);

    // An administrator who is in the group reads through it: the project's owners see who.
    let managers = add(&orbis, MANAGERS, "Managers");
    let zoe = comes_back(&orbis, "zoe", &[MANAGERS]);
    orbis.store.transaction(at(9), |tx| tx.administrator(&zoe)?.grant_group(orbis.project, managers, Role::Reader, false)).unwrap();
    orbis.may(&zoe, Right::Read).unwrap();
    let gained = said(&orbis, "role_gained_by_group");
    assert_eq!(gained.len(), 1);
    assert!(gained[0].contains(&format!("\"person\":\"{}\"", zoe.person)), "{}", gained[0]);
    let members = orbis.store.transaction(at(9), |tx| tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.members()).unwrap();
    assert!(members.iter().find(|m| m.id == zoe.person).unwrap().by_administrator);
}

#[test]
fn nothing_is_kept_of_a_group_nobody_chose() {
    let orbis = Orbis::new();
    add(&orbis, ENGINEERS, "Engineers");
    comes_back(&orbis, "dan", &[ENGINEERS, "orbis-secret-merger"]);
    for entry in std::fs::read_dir(orbis.tmp.data()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            let found = bytes.windows("secret-merger".len()).any(|w| w == b"secret-merger");
            assert!(!found, "{}", path.display());
        }
    }
}

#[test]
fn the_members_show_where_a_role_comes_from() {
    let orbis = Orbis::new();
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    give(&orbis, engineers, Role::Contributor).unwrap();
    let dan = comes_back(&orbis, "dan", &[ENGINEERS]);
    let cleo = comes_back(&orbis, "cleo", &[ENGINEERS]);
    let (members, groups) = orbis
        .store
        .transaction(at(11), |tx| {
            let proof = tx.authorize(&orbis.ada, orbis.project, Right::Manage)?;
            Ok((proof.members()?, proof.groups()?))
        })
        .unwrap();
    let member = |who: &Actor| members.iter().find(|m| m.id == who.person).unwrap();
    assert_eq!((member(&dan).role, member(&dan).own.as_ref().map(|own| own.role)), (Role::Contributor, None));
    assert_eq!(member(&dan).through, [engineers]);
    assert_eq!((member(&cleo).role, member(&cleo).own.as_ref().map(|own| own.role)), (Role::Contributor, Some(Role::Reader)));
    assert_eq!(member(&orbis.bob).through, [engineers; 0]);
    assert_eq!(groups.len(), 1);
    assert_eq!((groups[0].id, groups[0].name.as_str(), groups[0].role), (engineers, "Engineers", Role::Contributor));
}

#[test]
fn a_project_keeps_an_owner_whose_account_is_open_through_a_group_or_not() {
    let orbis = Orbis::new();
    let managers = add(&orbis, MANAGERS, "Managers");
    give(&orbis, managers, Role::Owner).unwrap();
    let leave = |who: &Actor| orbis.store.transaction(at(12), |tx| tx.authorize(who, orbis.project, Right::Read)?.leave());
    // A group that nobody known here is in is no owner.
    refused(leave(&orbis.ada), |why| matches!(why, Error::LastOwner));
    let dan = comes_back(&orbis, "dan", &[MANAGERS]);
    leave(&orbis.ada).unwrap();
    // Now Dan is the only one, through the group: it cannot be taken away.
    let take = |group| orbis.store.transaction(at(12), |tx| tx.authorize(&dan, orbis.project, Right::Manage)?.remove_group_role(group));
    refused(take(managers), |why| matches!(why, Error::LastOwner));
    let remove = |ownerless| orbis.store.transaction(at(12), |tx| tx.administrator(&orbis.zoe)?.remove_group(managers, ownerless));
    refused(remove(false), |why| matches!(why, Error::LastOwner));
    let delete = || orbis.store.transaction(at(12), |tx| tx.administrator(&orbis.zoe)?.delete_project(orbis.project));
    refused(delete(), |why| matches!(why, Error::HasOwner));
    remove(true).unwrap();
    delete().unwrap();
}

#[test]
fn a_role_one_has_through_a_group_is_not_left_nor_removed_by_name() {
    let orbis = Orbis::new();
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    give(&orbis, engineers, Role::Reader).unwrap();
    let dan = comes_back(&orbis, "dan", &[ENGINEERS]);
    let left = orbis.store.transaction(at(12), |tx| tx.authorize(&dan, orbis.project, Right::Read)?.leave());
    refused(left, |why| matches!(why, Error::ThroughGroup));
    let removed = orbis.store.transaction(at(12), |tx| tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.remove(dan.person));
    refused(removed, |why| matches!(why, Error::ThroughGroup));
}

#[test]
fn only_an_administrator_chooses_the_groups_and_only_an_owner_sees_them() {
    let orbis = Orbis::new();
    refused(orbis.store.transaction(at(8), |tx| tx.administrator(&orbis.ada)?.add_group(ENGINEERS, "Engineers")), |why| {
        matches!(why, Error::Forbidden)
    });
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    let chosen = |who: &Actor| orbis.store.transaction(at(8), |tx| tx.authorize(who, orbis.project, Right::Manage)?.chosen_groups());
    let names: Vec<_> = chosen(&orbis.ada).unwrap().into_iter().map(|g| (g.id, g.name)).collect();
    assert_eq!(names, [(engineers, Some("Engineers".to_owned()))]);
    refused(chosen(&orbis.bob), |why| matches!(why, Error::Forbidden));
    refused(give(&orbis, orbis.project, Role::Reader), |why| matches!(why, Error::NotFound));
}

/// The value is the provider's: compared as it is sent, and never altered.
#[test]
fn a_group_is_added_once_with_a_value_of_one_clean_line() {
    let orbis = Orbis::new();
    let try_add = |value: &str, name: &str| orbis.store.transaction(at(8), |tx| tx.administrator(&orbis.zoe)?.add_group(value, name));
    for (value, name) in [("", "Empty"), (" engineers", "Spaced"), ("two\nlines", "Lines"), (ENGINEERS, "  ")] {
        refused(try_add(value, name), |why| matches!(why, Error::InvalidInput(_)));
    }
    refused(try_add(&"g".repeat(257), "Long"), |why| matches!(why, Error::InvalidInput(_)));
    try_add(ENGINEERS, "Engineers").unwrap();
    refused(try_add(ENGINEERS, "Again"), |why| matches!(why, Error::Conflict));
    let upper = try_add("Orbis-Engineers", "Other").unwrap();
    give(&orbis, upper, Role::Reader).unwrap();
    let dan = comes_back(&orbis, "dan", &[ENGINEERS]);
    refused(orbis.may(&dan, Right::Read), |why| matches!(why, Error::NotFound));
}

#[test]
fn the_administration_lists_the_groups_with_who_is_known_and_where() {
    let orbis = Orbis::new();
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    give(&orbis, engineers, Role::Reader).unwrap();
    comes_back(&orbis, "dan", &[ENGINEERS]);
    orbis.store.transaction(at(8), |tx| tx.administrator(&orbis.zoe)?.rename_group(engineers, "Developers")).unwrap();
    let groups = orbis.store.transaction(at(8), |tx| tx.administrator(&orbis.zoe)?.groups()).unwrap();
    let group = &groups[0];
    assert_eq!((group.value.as_str(), group.name.as_str(), group.known, group.projects), (ENGINEERS, "Developers", 1, 1));
    let projects = orbis.store.transaction(at(8), |tx| tx.administrator(&orbis.zoe)?.projects()).unwrap();
    assert_eq!((projects[0].members, projects[0].owners), (4, 1));
    let people = orbis.store.transaction(at(8), |tx| tx.administrator(&orbis.zoe)?.people()).unwrap();
    assert_eq!(people.iter().find(|p| p.name.as_deref() == Some("dan")).unwrap().projects, 1);
}

#[test]
fn the_log_names_the_group_and_says_how_the_server_learnt_it() {
    let orbis = Orbis::new();
    let engineers = add(&orbis, ENGINEERS, "Engineers");
    give(&orbis, engineers, Role::Reader).unwrap();
    comes_back(&orbis, "dan", &[ENGINEERS]);
    let wanted = Wanted { period: Period { from: at(0), until: at(100) }, kind: None, before: None };
    let log = orbis.store.transaction(at(11), |tx| tx.authorize(&orbis.ada, orbis.project, Right::Manage)?.log(None, &wanted)).unwrap();
    let gained = log.events.iter().find(|e| e.action == "role_gained_by_group").unwrap();
    assert_eq!(gained.group.as_ref().map(|g| (g.id, g.name.as_deref().unwrap())), Some((engineers, "Engineers")));
    assert_eq!(gained.source.as_deref(), Some("sign_in"));
}
