#![cfg(test)]
//! The people of a project: who sees them, who changes them, and what the log says of it.

mod common;

use common::*;
use khairan_server_store::{Error, Id, Right, Role};

#[test]
fn every_member_sees_who_is_in_the_project_and_who_let_them_in() {
    let o = Orbis::new();
    for who in [o.ada, o.bob, o.cleo] {
        let members = o.store.transaction(at(2), |tx| tx.authorize(&who, o.project, Right::Read)?.members()).unwrap();
        let listed: Vec<_> = members
            .iter()
            .map(|m| (m.name.as_deref().unwrap(), m.role, m.own.as_ref().unwrap().granted_by.name.as_deref().unwrap(), m.by_administrator))
            .collect();
        assert_eq!(
            listed,
            [("ada", Role::Owner, "ada", false), ("bob", Role::Contributor, "ada", false), ("cleo", Role::Reader, "ada", false)]
        );
    }
}

#[test]
fn an_administrator_who_joined_shows_as_such_for_as_long_as_they_are_in() {
    let o = Orbis::new();
    let zoe = o.zoe.person;
    let members = || o.store.transaction(at(3), |tx| tx.administrator(&o.zoe)?.members(o.project)).unwrap();
    assert!(members().iter().all(|m| m.id != zoe));
    o.store.transaction(at(2), |tx| tx.administrator(&o.zoe)?.grant(o.project, zoe, Role::Owner, false)).unwrap();
    // Changing their own role as an owner does not wash it off.
    o.store.transaction(at(3), |tx| tx.authorize(&o.zoe, o.project, Right::Manage)?.grant(zoe, Role::Reader)).unwrap();
    let member = members().into_iter().find(|m| m.id == zoe).unwrap();
    assert!(member.by_administrator);
    assert_eq!((member.role, member.own.as_ref().unwrap().granted_by.id), (Role::Reader, zoe));
}

#[test]
fn a_person_leaves_by_themselves_whatever_their_role() {
    let o = Orbis::new();
    o.store.transaction(at(2), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.leave()).unwrap();
    assert!(matches!(o.may(&o.cleo, Right::Read), Err(Error::NotFound)));
    assert_audited(&o.store, &[("action", "role_removed"), ("actor", &o.cleo.person.to_string()), ("person", &o.cleo.person.to_string())]);
    let last = o.store.transaction(at(3), |tx| tx.authorize(&o.ada, o.project, Right::Read)?.leave());
    assert!(matches!(last, Err(Error::LastOwner)));
}

#[test]
fn owners_and_administrators_rename_a_project() {
    let o = Orbis::new();
    o.store.transaction(at(2), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.rename("  Gibbon API ")).unwrap();
    let name = || o.store.transaction(at(3), |tx| tx.authorize(&o.ada, o.project, Right::Read)?.info()).unwrap().name;
    assert_eq!(name(), "Gibbon API");
    assert_audited(&o.store, &[("action", "project_renamed")]);
    o.store.transaction(at(4), |tx| tx.administrator(&o.zoe)?.rename(o.project, "Saki API")).unwrap();
    assert_eq!(name(), "Saki API");
    assert!(events(&o.store).pop().unwrap().contains("\"as_administrator\":1"));
    assert!(!events(&o.store).join("\n").contains("API"), "a name in the log");

    let contributor = o.store.transaction(at(5), |tx| tx.authorize(&o.bob, o.project, Right::Read)?.rename("Uakari"));
    assert!(matches!(contributor, Err(Error::Forbidden)));
    let empty = o.store.transaction(at(5), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.rename(" "));
    assert!(matches!(empty, Err(Error::InvalidInput(_))));
    let missing = o.store.transaction(at(5), |tx| tx.administrator(&o.zoe)?.rename(Id::random()?, "Uakari"));
    assert!(matches!(missing, Err(Error::NotFound)));
}

#[test]
fn the_history_of_members_is_for_owners_and_administrators_newest_first_a_page_at_a_time() {
    let o = Orbis::new();
    for n in 0..60 {
        let role = if n % 2 == 0 { Role::Reader } else { Role::Contributor };
        o.store.transaction(at(10 + n), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.bob.person, role)).unwrap();
    }
    let page = |before| o.store.transaction(at(100), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.history(before)).unwrap();
    let first = page(None);
    assert_eq!(first.events.len(), 50);
    let newest = &first.events[0];
    assert_eq!((newest.action.as_str(), newest.role.as_deref(), newest.by_administrator), ("role_changed", Some("contributor"), false));
    assert_eq!(newest.by.as_ref().unwrap().name.as_deref(), Some("ada"));
    assert_eq!(newest.person.as_ref().unwrap().name.as_deref(), Some("bob"));
    assert!(first.events.windows(2).all(|two| two[0].seq > two[1].seq));
    let rest = page(first.next);
    assert_eq!((rest.events.len(), rest.next), (13, None));
    assert_eq!(rest.events.last().unwrap().action, "project_created");

    let admin = o.store.transaction(at(100), |tx| tx.administrator(&o.zoe)?.history(o.project, None)).unwrap();
    assert_eq!(admin.events.len(), 50);
    let reader = o.store.transaction(at(100), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.history(None));
    assert!(matches!(reader, Err(Error::Forbidden)));
}

#[test]
fn the_history_of_a_project_says_nothing_of_the_others_and_nothing_of_meetings() {
    let o = Orbis::new();
    o.share(&o.ada, Id::random().unwrap(), 1, "made-up minutes").unwrap();
    o.store.transaction(at(4), |tx| tx.create_project(&o.dan, "Sifaka").map(|_| ())).unwrap();
    let history = o.store.transaction(at(5), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.history(None)).unwrap();
    assert!(history.events.iter().all(|e| e.action == "project_created" || e.action.starts_with("role_")), "{history:?}");
    assert_eq!(history.events.len(), 3);
}

#[test]
fn a_search_finds_open_accounts_by_name_or_the_start_of_an_address_twenty_at_most() {
    let o = Orbis::new();
    let store = &o.store;
    let person = |subject: &str, name: &str, email: &str| {
        let who = khairan_server_store::SignIn {
            issuer: "https://id.orbis.example",
            subject,
            name,
            email: Some(email),
            device_name: "Khairan (Linux)",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        store.sign_in(at(0), &who, WEEK).unwrap().0
    };
    let lea = person("s1", "Léa Ménard", "lea.menard@orbis.example");
    for n in 0..25 {
        person(&format!("m{n}"), &format!("Marmoset {n:02}"), &format!("m{n}@orbis.example"));
    }
    let find = |q: &str| store.transaction(at(1), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.people(q));
    let found = find("MÉNA").unwrap();
    assert_eq!((found.len(), found[0].id, found[0].email.as_deref()), (1, lea, Some("lea.menard@orbis.example")));
    assert_eq!(find("lea.men").unwrap().len(), 1);
    assert_eq!(find("lea.menard@orbis.example").unwrap().len(), 1);
    assert_eq!(find("@orbis.example").unwrap().len(), 0);
    assert_eq!(find("marmoset").unwrap().len(), 20);
    // The company's domain is in every address: matching it would list everybody.
    assert_eq!(find("orbis").unwrap().len(), 0);
    for short in ["", "  ", "ab", "  ab  ", &"x".repeat(101)] {
        assert!(matches!(find(short), Err(Error::InvalidInput(_))), "{short:.20}");
    }
    store.transaction(at(2), |tx| tx.administrator(&o.zoe)?.close_account(lea)).unwrap();
    assert!(find("ména").unwrap().is_empty());
    assert!(store.transaction(at(2), |tx| tx.administrator(&o.zoe)?.find_people(o.project, "marmo")).is_ok());
    let contributor = store.transaction(at(2), |tx| tx.authorize(&o.bob, o.project, Right::Read)?.people("marmo"));
    assert!(matches!(contributor, Err(Error::Forbidden)));
}

#[test]
fn an_administrator_sees_people_and_projects_with_counts_and_no_title() {
    let o = Orbis::new();
    o.share(&o.ada, Id::random().unwrap(), 1, "made-up minutes").unwrap();
    let (people, projects) = o
        .store
        .transaction(at(4), |tx| {
            let admin = tx.administrator(&o.zoe)?;
            Ok((admin.people()?, admin.projects()?))
        })
        .unwrap();
    assert_eq!(people.iter().map(|p| p.name.as_deref().unwrap()).collect::<Vec<_>>(), ["ada", "bob", "cleo", "dan", "zoe"]);
    assert_eq!(people.iter().filter(|p| p.administrator).count(), 1);
    assert_eq!(projects.len(), 1);
    let project = &projects[0];
    assert_eq!((project.name.as_str(), project.members, project.owners, project.meetings), ("Tamarin API", 3, 1, 1));
}
