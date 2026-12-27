#![cfg(test)]
//! Who may read, contribute to and manage a project (guarantees G6 and G8).

mod common;

use common::*;
use khairan_server_store::{Actor, Error, Id, Interface, Operator, Right, Role};

#[test]
fn each_role_gives_its_rights_and_no_more() {
    for o in Orbis::both() {
        for (who, read, contribute, manage) in [(o.ada, true, true, true), (o.bob, true, true, false), (o.cleo, true, false, false)] {
            for (right, expected) in [(Right::Read, read), (Right::Contribute, contribute), (Right::Manage, manage)] {
                match o.may(&who, right) {
                    Ok(()) => assert!(expected, "{right:?}"),
                    Err(e) => assert!(!expected && matches!(e, Error::Forbidden), "{right:?}: {e}"),
                }
            }
        }
    }
}

#[test]
fn a_project_one_may_not_read_is_as_one_that_does_not_exist() {
    for o in Orbis::both() {
        for right in [Right::Read, Right::Contribute, Right::Manage] {
            assert!(matches!(o.may(&o.dan, right), Err(Error::NotFound)));
            assert!(matches!(o.may(&o.zoe, right), Err(Error::NotFound)));
            let missing = o.store.transaction(at(2), |tx| tx.authorize(&o.ada, Id::random()?, right).map(|_| ()));
            assert!(matches!(missing, Err(Error::NotFound)));
        }
    }
}

#[test]
fn a_closed_account_a_revoked_device_and_an_unknown_person_have_no_right() {
    for o in Orbis::both() {
        let unknown = Actor { person: Id::random().unwrap(), device: None, session: None, interface: Interface::Web };
        // Someone else's device does not lend itself.
        let borrowed = Actor { device: o.ada.device, ..o.bob };
        for who in [unknown, borrowed] {
            assert!(matches!(o.may(&who, Right::Read), Err(Error::Unauthorized)));
        }
        o.store.transaction(at(2), |tx| tx.revoke_device(&o.bob, o.bob.device.unwrap())).unwrap();
        assert!(matches!(o.may(&o.bob, Right::Read), Err(Error::Unauthorized)));
        o.close_account(&o.cleo);
        assert!(matches!(o.may(&o.cleo, Right::Read), Err(Error::Unauthorized)));
        // An answer with no project would tell the app to delete its copies: it is a refusal instead.
        for who in [o.bob, o.cleo] {
            let listed = o.store.transaction(at(2), |tx| tx.subscribed_projects(&who).map(|p| p.len()));
            assert!(matches!(listed, Err(Error::Unauthorized)));
        }
    }
}

#[test]
fn a_device_is_revoked_by_its_person_only() {
    let o = Orbis::new();
    let result = o.store.transaction(at(2), |tx| tx.revoke_device(&o.bob, o.ada.device.unwrap()));
    assert!(matches!(result, Err(Error::NotFound)));
    assert_eq!(o.store.transaction(at(2), |tx| tx.devices(&o.bob)).unwrap().len(), 1);
    o.store.transaction(at(3), |tx| tx.administrator(&o.zoe)?.revoke_devices(o.bob.person)).unwrap();
    assert!(matches!(o.may(&o.bob, Right::Read), Err(Error::Unauthorized)));
    assert_audited(&o.store, &[("action", "device_revoked"), ("person", &o.bob.person.to_string())]);
}

#[test]
fn a_removal_is_effective_at_the_very_next_call() {
    let o = Orbis::new();
    o.store.transaction(at(2), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.subscribe()).unwrap();
    o.store.transaction(at(3), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.remove(o.cleo.person)).unwrap();
    assert!(matches!(o.may(&o.cleo, Right::Read), Err(Error::NotFound)));
    assert_audited(&o.store, &[("action", "role_removed"), ("person", &o.cleo.person.to_string())]);
    let subscriptions: i64 = raw(&o.tmp.data()).query_row("SELECT count(*) FROM subscription", [], |r| r.get(0)).unwrap();
    assert_eq!(subscriptions, 0);
}

#[test]
fn a_project_keeps_an_owner_unless_an_administrator_says_otherwise() {
    let o = Orbis::new();
    let ada = o.ada.person;
    let manage = |change: &dyn Fn(khairan_server_store::Proof<'_>) -> Result<(), Error>| {
        o.store.transaction(at(2), |tx| change(tx.authorize(&o.ada, o.project, Right::Manage)?))
    };
    assert!(matches!(manage(&|p| p.remove(ada)), Err(Error::LastOwner)));
    assert!(matches!(manage(&|p| p.grant(ada, Role::Reader)), Err(Error::LastOwner)));
    let admin = o.store.transaction(at(2), |tx| tx.administrator(&o.zoe)?.remove(o.project, ada, false));
    assert!(matches!(admin, Err(Error::LastOwner)));

    // A second owner whose account is closed does not count.
    manage(&|p| p.grant(o.bob.person, Role::Owner)).unwrap();
    o.close_account(&o.bob);
    assert!(matches!(manage(&|p| p.remove(ada)), Err(Error::LastOwner)));

    o.store.transaction(at(2), |tx| tx.administrator(&o.zoe)?.remove(o.project, ada, true)).unwrap();
    assert!(matches!(o.may(&o.ada, Right::Read), Err(Error::NotFound)));
}

#[test]
fn an_administrator_may_take_a_role_and_the_log_says_so() {
    let o = Orbis::new();
    let zoe = o.zoe.person.to_string();
    o.store.transaction(at(2), |tx| tx.administrator(&o.zoe)?.grant(o.project, o.zoe.person, Role::Reader, false)).unwrap();
    o.may(&o.zoe, Right::Read).unwrap();
    assert!(events(&o.store).pop().unwrap().contains("\"as_administrator\":1"));
    assert_audited(&o.store, &[("action", "role_granted"), ("actor", &zoe), ("person", &zoe), ("role", "reader")]);
}

#[test]
fn only_an_administrator_has_the_administrator_role() {
    let o = Orbis::new();
    for who in [o.ada, o.dan] {
        let result = o.store.transaction(at(2), |tx| tx.administrator(&who).map(|_| ()));
        assert!(matches!(result, Err(Error::Forbidden)));
    }
    let second = Operator::open(&o.tmp.data()).unwrap().bootstrap_administrator(at(2), o.dan.person);
    assert!(matches!(second, Err(Error::Conflict)));
}

#[test]
fn an_unfit_project_name_or_grantee_is_refused() {
    let o = Orbis::new();
    for name in ["", "   ", &"x".repeat(121)] {
        let result = o.store.transaction(at(2), |tx| tx.create_project(&o.dan, name).map(|_| ()));
        assert!(matches!(result, Err(Error::InvalidInput(_))), "{name:.20}");
    }
    o.close_account(&o.dan);
    for who in [o.dan.person, Id::random().unwrap()] {
        let result = o.store.transaction(at(2), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(who, Role::Reader));
        assert!(matches!(result, Err(Error::NotFound)));
    }
}

#[test]
fn every_change_of_rights_is_audited() {
    let o = Orbis::new();
    let log = events(&o.store).join("\n");
    for action in ["project_created", "role_granted", "administrator_bootstrapped"] {
        assert!(log.contains(action), "{action}");
    }
    assert!(!log.contains("Tamarin"));
    o.store.transaction(at(2), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.bob.person, Role::Reader)).unwrap();
    assert_audited(&o.store, &[("action", "role_changed"), ("role", "reader")]);
    o.close_account(&o.cleo);
    assert_audited(&o.store, &[("action", "account_closed"), ("person", &o.cleo.person.to_string())]);
}

/// A name is shown to colleagues: nothing in it breaks the line or turns the text around, as for
/// the name of a person.
#[test]
fn a_name_from_outside_holds_nothing_that_changes_how_it_reads() {
    let o = Orbis::new();
    let hidden = "\u{200b}\u{202e}\u{2066}\u{61c}\u{feff}";
    let project = o.store.transaction(at(2), |tx| Ok(tx.create_project(&o.dan, "  Si\u{202e}fa\u{2069}ka\n\tAPI ")?.project())).unwrap();
    let name = || raw(&o.tmp.data()).query_row("SELECT name FROM project WHERE id = ?1", [project.to_string()], |r| r.get::<_, String>(0));
    assert_eq!(name().unwrap(), "Sifaka API");
    let rename = |to: &str| o.store.transaction(at(3), |tx| tx.authorize(&o.dan, project, Right::Manage)?.rename(to));
    for empty in [hidden, " \u{202e} "] {
        assert!(matches!(rename(empty), Err(Error::InvalidInput(_))));
        let made = o.store.transaction(at(3), |tx| tx.create_project(&o.dan, empty).map(|_| ()));
        assert!(matches!(made, Err(Error::InvalidInput(_))));
    }
    rename("Tamarin\u{202d} web").unwrap();
    assert_eq!(name().unwrap(), "Tamarin web");
}
