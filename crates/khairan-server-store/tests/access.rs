//! Why a person reads a project (#129): the answer is the rows the authorization reads, so the
//! highest of the reasons is what is decided, and no reason is no access.
#![cfg(test)]

mod common;

use common::*;
use khairan_server_store::{Actor, Error, Id, Reason, Right, Role, SignIn};

fn signs_in(o: &Orbis, seconds: i64, name: &str, groups: &[&str]) -> Actor {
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
    let tokens = o.store.sign_in(at(seconds), &who, WEEK).unwrap().1;
    o.store.authenticate(at(seconds), &tokens.access_token).unwrap()
}

/// A second project, two chosen groups, and people who hold roles by name, by a group, by both or
/// by two groups; one role ends, one account is closed.
struct World {
    o: Orbis,
    second: Id,
    engineers: Id,
    support: Id,
}

fn world() -> World {
    let o = Orbis::new();
    let (engineers, support, second) = o
        .store
        .transaction(at(5), |tx| {
            let engineers = tx.administrator(&o.zoe)?.add_group("orbis-engineers", "Engineers")?;
            let support = tx.administrator(&o.zoe)?.add_group("orbis-support", "Support")?;
            let second = tx.create_project(&o.bob, "Lemur Mobile")?.project();
            tx.authorize(&o.ada, o.project, Right::Manage)?.grant_group(engineers, Role::Contributor)?;
            tx.authorize(&o.bob, second, Right::Manage)?.grant_group(support, Role::Reader)?;
            tx.authorize(&o.bob, second, Right::Manage)?.grant_group(engineers, Role::Owner)?;
            tx.authorize(&o.bob, second, Right::Manage)?.grant_until(o.cleo.person, Role::Contributor, at(100))?;
            Ok((engineers, support, second))
        })
        .unwrap();
    // Cleo reads by name and contributes through a group; Dan through two groups.
    signs_in(&o, 6, "cleo", &["orbis-engineers"]);
    signs_in(&o, 6, "dan", &["orbis-engineers", "orbis-support"]);
    World { o, second, engineers, support }
}

fn highest(reasons: &[Reason]) -> Option<Role> {
    reasons.iter().map(|r| r.role).max()
}

/// What the authorization answers, as the highest right it grants.
fn decided(o: &Orbis, seconds: i64, who: &Actor, project: Id) -> Option<Role> {
    let may = |right| o.store.transaction(at(seconds), |tx| tx.authorize(who, project, right).map(drop)).is_ok();
    [(Right::Manage, Role::Owner), (Right::Contribute, Role::Contributor), (Right::Read, Role::Reader)]
        .into_iter()
        .find_map(|(right, role)| may(right).then_some(role))
}

#[test]
fn the_highest_reason_is_what_is_decided_and_no_reason_is_no_access() {
    let w = world();
    let o = &w.o;
    for seconds in [99, 100] {
        for who in [o.ada, o.bob, o.cleo, o.dan, o.zoe] {
            let mine = o.store.transaction(at(seconds), |tx| tx.my_access(&who)).unwrap();
            let theirs = o.store.transaction(at(seconds), |tx| tx.administrator(&o.zoe)?.access_of(who.person)).unwrap();
            for project in [o.project, w.second] {
                let decided = decided(o, seconds, &who, project);
                for listed in [&mine, &theirs] {
                    let found = listed.projects.iter().find(|p| p.project == project);
                    assert_eq!(found.and_then(|p| highest(&p.reasons)), decided, "{} {seconds}", who.person);
                    assert_eq!(found.map(|p| p.role), decided);
                }
                let line = o.store.transaction(at(seconds), |tx| tx.administrator(&o.zoe)?.why(project, who.person));
                match decided {
                    Some(role) => assert_eq!(highest(&line.unwrap()), Some(role)),
                    None => assert!(matches!(line, Err(Error::NotFound))),
                }
            }
        }
    }
}

#[test]
fn each_reason_says_who_gave_it_when_until_when_and_through_what() {
    let w = world();
    let o = &w.o;
    let reasons = o.store.transaction(at(50), |tx| tx.authorize(&o.bob, w.second, Right::Manage)?.why(o.cleo.person)).unwrap();
    let [own, group] = reasons.as_slice() else { panic!("{}", reasons.len()) };
    assert!(own.group.is_none() && own.role == Role::Contributor);
    assert_eq!((own.granted_by.id, own.granted_at, own.ends_at, own.by_administrator), (o.bob.person, at(5), Some(at(100)), false));
    assert_eq!(group.group.as_ref().map(|g| (g.id, g.name.as_deref().unwrap())), Some((w.engineers, "Engineers")));
    assert_eq!((group.role, group.granted_by.id, group.ends_at), (Role::Owner, o.bob.person, None));

    let dan = o.store.transaction(at(50), |tx| tx.administrator(&o.zoe)?.why(w.second, o.dan.person)).unwrap();
    assert_eq!(dan.iter().map(|r| r.group.as_ref().map(|g| g.id)).collect::<Vec<_>>(), [Some(w.engineers), Some(w.support)]);

    o.store.transaction(at(60), |tx| tx.administrator(&o.zoe)?.grant(w.second, o.ada.person, Role::Reader, false)).unwrap();
    let ada = o.store.transaction(at(61), |tx| tx.administrator(&o.zoe)?.why(w.second, o.ada.person)).unwrap();
    assert!(ada[0].by_administrator && ada[0].granted_by.id == o.zoe.person);
}

#[test]
fn only_who_manages_the_project_or_administers_asks_about_another() {
    let w = world();
    let o = &w.o;
    let ask = |who: Actor| o.store.transaction(at(7), |tx| tx.authorize(&who, o.project, Right::Manage)?.why(o.cleo.person).map(drop));
    ask(o.ada).unwrap();
    assert!(matches!(ask(o.bob), Err(Error::Forbidden)));
    let not_admin = o.store.transaction(at(7), |tx| tx.administrator(&o.ada)?.access_of(o.cleo.person).map(drop));
    assert!(matches!(not_admin, Err(Error::Forbidden)));
    let unknown = Id::random().unwrap();
    let nobody = o.store.transaction(at(7), |tx| tx.administrator(&o.zoe)?.access_of(unknown).map(drop));
    assert!(matches!(nobody, Err(Error::NotFound)));
    // A proof about one project says nothing of another.
    let elsewhere = o.store.transaction(at(7), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.why(o.zoe.person).map(drop));
    assert!(matches!(elsewhere, Err(Error::NotFound)));
}

/// What the server last heard of somebody's groups, and that a closed account reads nothing
/// whatever it holds.
#[test]
fn the_date_of_the_groups_and_a_closed_account_are_said() {
    let w = world();
    let o = &w.o;
    let of = |who: &Actor| o.store.transaction(at(70), |tx| tx.administrator(&o.zoe)?.access_of(who.person)).unwrap();
    assert_eq!(of(&o.dan).groups_at, Some(at(6)));
    assert_eq!(of(&o.ada).groups_at, Some(at(0)));
    // Where no group was chosen, the pages say nothing of groups.
    assert!(of(&o.ada).groups_chosen);
    let none = Orbis::new();
    assert!(!none.store.transaction(at(70), |tx| tx.my_access(&none.ada)).unwrap().groups_chosen);
    // The same groups again are still news of them.
    signs_in(o, 40, "dan", &["orbis-engineers", "orbis-support"]);
    assert_eq!(of(&o.dan).groups_at, Some(at(40)));

    o.close_account(&o.cleo);
    let closed = of(&o.cleo);
    assert!(closed.closed && !closed.projects.is_empty());
    assert_eq!(decided(o, 70, &o.cleo, o.project), None);
}

#[test]
fn the_list_of_one_person_stops_at_five_hundred_projects() {
    let o = Orbis::new();
    o.store
        .transaction(at(5), |tx| {
            for n in 0..501 {
                tx.create_project(&o.dan, &format!("Project {n:03}"))?;
            }
            Ok(())
        })
        .unwrap();
    let access = o.store.transaction(at(6), |tx| tx.my_access(&o.dan)).unwrap();
    assert_eq!((access.projects.len(), access.more), (500, true));
    assert_eq!(access.projects[499].name, "Project 499");
}
