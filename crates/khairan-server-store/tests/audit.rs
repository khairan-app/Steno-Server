#![cfg(test)]
//! The audit log (guarantee G7): what it holds, and what tampering it shows.

mod common;

use std::time::Duration;

use common::*;
use khairan_server_store::{DEFAULT_RETENTION, Error, Store, Verification};

const DAY: i64 = 24 * 3600;

/// Five sign-ins, a hundred days apart.
fn five_events(store: &Store) {
    for n in 0..5 {
        let who = khairan_server_store::SignIn {
            issuer: "https://id.orbis.example",
            subject: "ada@id",
            name: "Ada Orbis",
            email: Some("ada@orbis.example"),
            device_name: "Ada's laptop",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        store.sign_in(at(n * 100 * DAY), &who, WEEK).unwrap();
    }
}

fn intact(store: &Store) -> u64 {
    match store.verify_audit().unwrap() {
        Verification::Intact { events } => events,
        broken @ Verification::Broken { .. } => panic!("{broken:?}"),
    }
}

fn broken_at(store: &Store) -> i64 {
    match store.verify_audit().unwrap() {
        Verification::Broken { at } => at,
        intact @ Verification::Intact { .. } => panic!("{intact:?}"),
    }
}

#[test]
fn events_are_numbered_chained_and_exported_in_order() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    assert_eq!(intact(&store), 0);
    five_events(&store);
    assert_eq!(intact(&store), 5);
    let lines = events(&store);
    for (number, line) in lines.iter().enumerate() {
        assert!(line.starts_with(&format!("{{\"seq\":{},", number + 1)) && line.ends_with('}'), "{line}");
    }
    let hash = |line: &str, key: &str| line.split(&format!("\"{key}\":\"")).nth(1).unwrap()[..64].to_owned();
    assert_eq!(hash(&lines[1], "prev"), hash(&lines[0], "hash"));
    assert_audited(&store, &[("action", "signed_in"), ("interface", "app")]);
}

#[test]
fn the_log_holds_ids_only() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    five_events(&store);
    let log = events(&store).join("\n");
    // Not "ada" alone: the ids and hashes of the log are hexadecimal digits, and could spell it.
    for text in ["Ada", "ada@", "laptop", "orbis.example", "127.0.0.1"] {
        assert!(!log.contains(text), "{text} is in the log");
    }
}

#[test]
fn a_changed_event_is_named() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    five_events(&store);
    for change in ["at = at + 1", "actor = NULL", "as_administrator = 1", "project = actor", "action = 'signed_out'"] {
        let db = raw(&tmp.data());
        db.execute_batch("CREATE TEMP TABLE kept AS SELECT * FROM audit_event WHERE seq = 3").unwrap();
        db.execute(&format!("UPDATE audit_event SET {change} WHERE seq = 3"), []).unwrap();
        assert_eq!(broken_at(&store), 3, "{change}");
        db.execute_batch("DELETE FROM audit_event WHERE seq = 3; INSERT INTO audit_event SELECT * FROM kept").unwrap();
        intact(&store);
    }
}

#[test]
fn a_missing_event_is_named_in_the_middle_and_at_the_end() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    five_events(&store);
    raw(&tmp.data()).execute("DELETE FROM audit_event WHERE seq = 5", []).unwrap();
    assert_eq!(broken_at(&store), 5);
    raw(&tmp.data()).execute("DELETE FROM audit_event WHERE seq = 2", []).unwrap();
    assert_eq!(broken_at(&store), 2);
}

#[test]
fn a_last_event_that_is_not_the_one_the_head_names_is_said() {
    // Written again with a hash that fits what it says, the chain before it holds: the head does not.
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    five_events(&store);
    raw(&tmp.data()).execute("UPDATE audit_head SET last_hash = zeroblob(32)", []).unwrap();
    assert_eq!(broken_at(&store), 5);
}

#[test]
fn retention_deletes_the_oldest_and_the_chain_still_holds() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    five_events(&store);
    // At day 500, one year back is day 135: the events of days 0 and 100 go.
    assert_eq!(store.prune_audit(at(500 * DAY), DEFAULT_RETENTION).unwrap(), 2);
    assert_eq!(intact(&store), 4);
    assert!(events(&store)[0].starts_with("{\"seq\":3,"));
    assert_audited(&store, &[("action", "events_deleted"), ("interface", "admin")]);
    assert!(events(&store).pop().unwrap().contains("\"deleted_up_to\":2,"));

    assert_eq!(store.prune_audit(at(500 * DAY), DEFAULT_RETENTION).unwrap(), 0);
    // Everything is old, the last deletion's event included.
    assert_eq!(store.prune_audit(at(5_000 * DAY), DEFAULT_RETENTION).unwrap(), 4);
    assert_eq!(intact(&store), 1);

    // The new start is checked too.
    raw(&tmp.data()).execute("UPDATE audit_head SET start_hash = zeroblob(32)", []).unwrap();
    assert_eq!(broken_at(&store), 7);
}

#[test]
fn retention_does_not_erase_a_tampered_log() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    five_events(&store);
    raw(&tmp.data()).execute("UPDATE audit_event SET actor = NULL WHERE seq = 1", []).unwrap();
    assert!(matches!(store.prune_audit(at(500 * DAY), DEFAULT_RETENTION), Err(Error::Corrupt(_))));
    assert_eq!(events(&store).len(), 5);
    assert!(matches!(store.prune_audit(at(500 * DAY), Duration::from_secs(60)), Err(Error::InvalidInput(_))));
}

#[test]
fn a_change_whose_event_cannot_be_written_does_not_happen() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, tokens) = sign_in(&store, "ada");
    raw(&tmp.data()).execute_batch("CREATE TRIGGER deny BEFORE INSERT ON audit_event BEGIN SELECT RAISE(ABORT, 'no'); END").unwrap();
    assert!(store.revoke_token(at(1), &tokens.refresh_token).is_err());
    store.authenticate(at(1), &tokens.access_token).unwrap();
}
