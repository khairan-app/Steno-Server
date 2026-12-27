//! The audit log's upkeep, as the service runs it at start and every day.
#![cfg(test)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::Folder;
use khairan_server::data::{Data, maintain};
use khairan_server::http::Log;
use khairan_server_store::{SignIn, Store, Time};

const DAY: i64 = 24 * 3600 * 1000;

fn sign_in(store: &Store, at: Time) {
    let who = SignIn {
        issuer: "https://login.orbis.example",
        subject: "ada",
        name: "Ada",
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    store.sign_in(at, &who, Duration::from_secs(60)).unwrap();
}

async fn run(store: Store) -> Vec<String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: Log = Arc::new(move |line| sink.lock().unwrap().push(line.to_string()));
    maintain(&Data::new(store), 30, &log, &Default::default()).await;
    lines.lock().unwrap().split_off(0)
}

fn database(folder: &Folder) -> rusqlite::Connection {
    rusqlite::Connection::open(folder.0.join("data").join("server.db")).unwrap()
}

#[tokio::test]
async fn old_events_go_and_nothing_is_said() {
    let folder = Folder::new();
    let store = Store::open(&folder.0.join("data")).unwrap();
    sign_in(&store, Time::from_millis(Time::now().millis() - 31 * DAY));
    sign_in(&store, Time::now());
    assert_eq!(run(store).await, Vec::<String>::new());
    let actions: Vec<String> = database(&folder)
        .prepare("SELECT action FROM audit_event ORDER BY seq")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(actions, ["signed_in", "events_deleted"]);
}

#[tokio::test]
async fn a_chain_that_does_not_verify_is_said_by_the_number_of_the_event() {
    let folder = Folder::new();
    let store = Store::open(&folder.0.join("data")).unwrap();
    for _ in 0..3 {
        sign_in(&store, Time::now());
    }
    database(&folder).execute("UPDATE audit_event SET at = at + 1 WHERE seq = 2", []).unwrap();
    let lines = run(store).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].ends_with(r#""level":"error","event":"audit_log_broken","seq":2}"#), "{lines:?}");
}
