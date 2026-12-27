#![cfg(test)]
//! Who administers because of their group at the identity provider: the role follows the group
//! from one sign-in to the next, and never touches the one the operator named.

mod common;

use common::{TempDir, WEEK, at, events};
use khairan_server_store::{Error, Id, Operator, SignIn, Store};

/// A sign-in, then whether the person may administer.
fn sign_in(store: &Store, subject: &str, by_group: Option<bool>) -> (Id, bool) {
    let who = SignIn {
        issuer: "https://id.orbis.example",
        subject,
        name: "Lea",
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: by_group,
        project_creator: false,
        groups: &[],
    };
    let (person, tokens) = store.sign_in(at(0), &who, WEEK).unwrap();
    let actor = store.authenticate(at(1), &tokens.access_token).unwrap();
    let administers = store.transaction(at(1), |tx| match tx.administrator(&actor) {
        Ok(_) => Ok(true),
        Err(Error::Forbidden) => Ok(false),
        Err(e) => Err(e),
    });
    (person, administers.unwrap())
}

fn changes(store: &Store) -> Vec<String> {
    events(store).into_iter().filter(|event| event.contains("_by_group")).collect()
}

#[test]
fn the_role_follows_the_group_and_each_change_is_in_the_log() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();

    assert!(!sign_in(&store, "lea", Some(false)).1);
    assert!(changes(&store).is_empty());

    let (lea, administers) = sign_in(&store, "lea", Some(true));
    assert!(administers);
    assert!(sign_in(&store, "lea", Some(true)).1);
    assert_eq!(changes(&store).len(), 1, "once for one change");
    assert!(changes(&store)[0].contains("\"action\":\"administrator_granted_by_group\""));
    assert!(changes(&store)[0].contains(&format!("\"person\":\"{lea}\"")));

    assert!(!sign_in(&store, "lea", Some(false)).1);
    assert_eq!(changes(&store).len(), 2);
    assert!(changes(&store)[1].contains("\"action\":\"administrator_removed_by_group\""));
}

#[test]
fn without_a_group_in_the_configuration_a_sign_in_changes_nothing() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    assert!(!sign_in(&store, "lea", None).1);
    assert!(sign_in(&store, "max", Some(true)).1);
    assert!(sign_in(&store, "max", None).1);
    assert_eq!(changes(&store).len(), 1);
}

#[test]
fn whom_the_operator_named_stays_an_administrator_whatever_the_groups_say() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (lea, _) = sign_in(&store, "lea", Some(false));
    Operator::open(&tmp.data()).unwrap().bootstrap_administrator(at(1), lea).unwrap();

    assert!(sign_in(&store, "lea", Some(false)).1);
    assert!(sign_in(&store, "lea", Some(true)).1);
    assert!(sign_in(&store, "lea", Some(false)).1);
    assert!(changes(&store).is_empty());
}

#[test]
fn the_operator_sees_who_administers_and_why() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (max, _) = sign_in(&store, "max", Some(true));
    let (lea, _) = sign_in(&store, "lea", Some(false));
    let operator = Operator::open(&tmp.data()).unwrap();
    let why = |id: Id| operator.people().unwrap().into_iter().find(|p| p.id == id).map(|p| (p.administrator, p.by_group));
    assert_eq!(why(max), Some((true, true)));
    assert_eq!(why(lea), Some((false, false)));
    sign_in(&store, "max", Some(false));
    operator.bootstrap_administrator(at(2), lea).unwrap();
    assert_eq!(why(max), Some((false, false)));
    assert_eq!(why(lea), Some((true, false)));
}

#[test]
fn the_operator_does_not_name_a_second_first_administrator() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    sign_in(&store, "max", Some(true));
    let (lea, _) = sign_in(&store, "lea", Some(false));
    let named = Operator::open(&tmp.data()).unwrap().bootstrap_administrator(at(1), lea);
    assert!(matches!(named, Err(Error::Conflict)));
}
