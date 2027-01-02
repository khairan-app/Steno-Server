//! What an operator can graph: a few counts, on their own port, that name no person, project,
//! meeting nor address.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::time::Duration;

use khairan_server::data::maintain;
use khairan_server::http::Log;
use khairan_server_store::{CheckedMeeting, Id, MeetingFacts, Operator, Right, SignIn, Time};
use world::{Setup, USUAL, world, world_with};

/// The value of the one sample whose name and labels are `sample`.
fn value<'a>(text: &'a str, sample: &str) -> Option<&'a str> {
    let mut found = text.lines().filter_map(|line| line.strip_prefix(sample)?.strip_prefix(' '));
    let first = found.next();
    assert_eq!(found.next(), None, "{sample} is there twice:\n{text}");
    first
}

#[tokio::test]
async fn what_is_asked_and_refused_is_counted() {
    let world = world().await;
    // A token of the store's own clock, which is the one the app's door looks at.
    let signed_in = world.data.run(|store| {
        let who = SignIn {
            issuer: "https://login.orbis.example",
            subject: "noe",
            name: "Noé",
            email: None,
            device_name: "Khairan",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        store.sign_in(Time::now(), &who, Duration::from_secs(3600))
    });
    let access = signed_in.await.unwrap().1.access_token;
    let bearer = format!("Bearer {access}");
    let token = [("Authorization", bearer.as_str())];
    for _ in 0..2 {
        world.get("/healthz", &[]).await;
    }
    world.get("/api/v1/me", &[]).await;
    world.get("/api/v1/nothing/zz-made-up", &token).await;
    world.get("/oauth/callback?state=zz-made-up", &[]).await;
    world.get("/api/v1/sync", &token).await;
    assert_eq!(world.get("/api/v1/sync", &token).await.status, 429);

    let answer = world.scrape("/metrics").await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("content-type: text/plain; version=0.0.4"), "{answer}");
    let text = answer.split_once("\r\n\r\n").unwrap().1;
    for (sample, expected) in [
        (r#"khairan_requests_total{route="/healthz",status="200"}"#, "2"),
        (r#"khairan_requests_total{route="/api/v1/me",status="401"}"#, "1"),
        (r#"khairan_requests_total{route="unmatched",status="404"}"#, "1"),
        (r#"khairan_requests_total{route="/api/v1/sync",status="429"}"#, "1"),
        (r#"khairan_request_duration_seconds_count{route="/healthz"}"#, "2"),
        (r#"khairan_request_duration_seconds_bucket{route="/healthz",le="+Inf"}"#, "2"),
        ("khairan_sign_ins_refused_total", "1"),
        (r#"khairan_limits_reached_total{limit="sync_interval"}"#, "1"),
        ("khairan_files_bytes", "0"),
    ] {
        assert_eq!(value(text, sample), Some(expected), "{sample} in\n{text}");
    }
    for sample in ["khairan_database_bytes", "khairan_free_bytes", r#"khairan_request_duration_seconds_sum{route="/healthz"}"#] {
        let number: f64 = value(text, sample).unwrap_or_else(|| panic!("no {sample} in\n{text}")).parse().unwrap();
        assert!(number > 0.0, "{sample} {number}");
    }
    assert!(!text.contains("zz-made-up") && !text.contains("lea.martin"), "{text}");
    // Nothing is said of what has not happened.
    assert_eq!(value(text, "khairan_last_backup_timestamp_seconds"), None, "{text}");
    assert_eq!(value(text, "khairan_audit_chain_intact"), None, "{text}");
}

#[tokio::test]
async fn the_audit_chain_and_the_last_backup_are_said_once_they_are_known() {
    let world = world().await;
    let log: Log = std::sync::Arc::new(|_| {});
    maintain(&world.data, 30, &log, &world.metrics).await;
    let data = world.folder().join("data");
    let before = Time::now().millis() / 1000;
    Operator::open(&data).unwrap().backup(Time::now(), &world.folder().join("backup")).unwrap();

    let text = world.scrape("/metrics").await;
    assert_eq!(value(&text, "khairan_audit_chain_intact"), Some("1"), "{text}");
    for sample in ["khairan_audit_chain_checked_timestamp_seconds", "khairan_last_backup_timestamp_seconds"] {
        let at: i64 = value(&text, sample).unwrap_or_else(|| panic!("no {sample} in\n{text}")).parse().unwrap();
        assert!(at >= before - 5 && at <= Time::now().millis() / 1000, "{sample} {at}");
    }
}

#[tokio::test]
async fn the_metrics_port_has_one_path_and_the_server_port_has_not_it() {
    let world = world().await;
    assert!(world.scrape("/healthz").await.starts_with("HTTP/1.1 404"));
    assert!(world.scrape("/api/v1/server").await.starts_with("HTTP/1.1 404"));
    let there = world.get("/metrics", &[]).await;
    assert_eq!((there.status, there.json()["error"]["code"].as_str()), (404, Some("not_found")), "{}", there.body);
}

/// A backup may be run as root, and the data directory is the server's: whatever was left there
/// under the note's names leads nowhere else.
#[tokio::test]
async fn a_backup_writes_its_note_through_no_link() {
    let world = world().await;
    let data = world.folder().join("data");
    let other = world.folder().join("other");
    std::fs::write(&other, "untouched").unwrap();
    for name in ["last-backup.partial", "last-backup"] {
        std::os::unix::fs::symlink(&other, data.join(name)).unwrap();
    }
    Operator::open(&data).unwrap().backup(Time::now(), &world.folder().join("backup")).unwrap();
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "untouched");
    assert!(value(&world.scrape("/metrics").await, "khairan_last_backup_timestamp_seconds").is_some());
}

/// What the storage limits count, and the server's own limit when there is one: nothing per person
/// or per project.
#[tokio::test]
async fn what_is_stored_is_said_and_the_limit_of_the_server_only_when_set() {
    let without = world().await;
    let text = without.scrape("/metrics").await;
    assert_eq!(value(&text, "khairan_stored_bytes"), Some("0"), "{text}");
    assert!(!text.contains("khairan_stored_limit_bytes"), "{text}");

    let access = "admin_group = \"khairan-admins\"\n[policy]\nmax_server_mb = 100\nmax_project_mb = 50";
    let world = world_with(Setup { access, ..USUAL }).await;
    world
        .data
        .run(|store| {
            let who = SignIn {
                issuer: "https://login.orbis.example",
                subject: "noe",
                name: "Noé",
                email: None,
                device_name: "Khairan",
                administrator_by_group: None,
                project_creator: false,
                groups: &[],
            };
            let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600))?;
            let noe = store.authenticate(Time::now(), &tokens.access_token)?;
            let facts = MeetingFacts {
                share_id: Id::random()?,
                exported_at: Time::now(),
                transcript: false,
                started_at: None,
                ended_at: None,
                lasted_until: None,
            };
            let file = CheckedMeeting::for_tests(facts, b"made-up minutes of Orbis".to_vec());
            store.transaction(Time::now(), |tx| {
                let project = tx.create_project(&noe, "Tamarin API")?.project();
                tx.authorize(&noe, project, Right::Contribute)?.share(&file)
            })
        })
        .await
        .unwrap();
    let text = world.scrape("/metrics").await;
    assert_eq!(value(&text, "khairan_stored_bytes"), Some("24"), "{text}");
    assert_eq!(value(&text, "khairan_stored_limit_bytes"), Some("104857600"), "{text}");
    assert!(!text.contains("Tamarin") && !text.contains("Noé"), "{text}");
}
