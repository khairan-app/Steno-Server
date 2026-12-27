#![cfg(test)]
//! What the operator does on the host, beside a server that may be running.

mod common;

use common::*;
use khairan_server_store::{Error, Id, Operator, Store, Verification};

#[test]
fn it_opens_an_existing_data_directory_only_and_creates_nothing() {
    let tmp = TempDir::new();
    assert!(matches!(Operator::open(&tmp.data()), Err(Error::Io(_))));
    assert!(!tmp.data().exists());
    std::fs::create_dir(tmp.data()).unwrap();
    private(&tmp.data(), 0o700);
    assert!(matches!(Operator::open(&tmp.data()), Err(Error::NoDatabase)));
    assert_eq!(std::fs::read_dir(tmp.data()).unwrap().count(), 0);
    private(&tmp.data(), 0o750);
    assert!(matches!(Operator::open(&tmp.data()), Err(Error::UnsafeDirectory)));
}

fn private(path: &std::path::Path, mode: u32) {
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
}

#[test]
fn another_version_of_the_schema_is_refused_and_left_as_it_is() {
    let tmp = TempDir::new();
    drop(Store::open(&tmp.data()).unwrap());
    let db = raw(&tmp.data());
    db.execute_batch("PRAGMA user_version = 999").unwrap();
    assert!(matches!(Operator::open(&tmp.data()), Err(Error::NewerDatabase)));
    db.execute_batch("PRAGMA user_version = 0").unwrap();
    assert!(matches!(Operator::open(&tmp.data()), Err(Error::OlderDatabase)));
    assert_eq!(db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn it_sweeps_nothing_while_the_server_runs() {
    let tmp = TempDir::new();
    let _server = Store::open(&tmp.data()).unwrap();
    let in_progress = tmp.data().join("files").join("tmp-being-written");
    std::fs::write(&in_progress, "made-up").unwrap();
    Operator::open(&tmp.data()).unwrap();
    assert!(in_progress.exists());
}

#[test]
fn the_first_administrator_is_one_who_signed_in() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let operator = Operator::open(&tmp.data()).unwrap();
    assert!(operator.people().unwrap().is_empty());
    let (ada, tokens) = sign_in(&store, "ada");
    let (bob, _) = sign_in(&store, "bob");
    assert!(matches!(operator.bootstrap_administrator(at(1), Id::random().unwrap()), Err(Error::NotFound)));
    let named = operator.bootstrap_administrator(at(1), ada).unwrap();
    assert_eq!((named.id, named.name.as_deref().unwrap(), named.administrator), (ada, "ada", true));
    assert!(matches!(operator.bootstrap_administrator(at(1), bob), Err(Error::Conflict)));

    let people = operator.people().unwrap();
    assert_eq!(people.len(), 2);
    assert!(people.iter().all(|p| p.administrator == (p.id == ada) && !p.closed));
    // Not a way to print a name by accident.
    assert!(!format!("{people:?}").contains("orbis"));
    // The running server sees it at once, and the log says it.
    let actor = store.authenticate(at(2), &tokens.access_token).unwrap();
    store.transaction(at(2), |tx| tx.administrator(&actor).map(|_| ())).unwrap();
    assert_audited(&store, &[("action", "administrator_bootstrapped"), ("interface", "admin"), ("person", &ada.to_string())]);
    assert!(matches!(operator.verify_audit().unwrap(), Verification::Intact { events: 3 }));
}

/// The chain's head is read and written in one transaction: two connections cannot fork it.
#[test]
fn a_bootstrap_beside_a_writing_server_leaves_the_chain_whole() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (ada, _) = sign_in(&store, "ada");
    let gate = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            gate.wait();
            for n in 0..50 {
                sign_in(&store, &format!("person-{n}"));
            }
        });
        scope.spawn(|| {
            let operator = Operator::open(&tmp.data()).unwrap();
            gate.wait();
            operator.bootstrap_administrator(at(1), ada).unwrap();
        });
    });
    assert!(matches!(Operator::open(&tmp.data()).unwrap().verify_audit().unwrap(), Verification::Intact { events: 52 }));
}
