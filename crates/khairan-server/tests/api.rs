//! What the app asks with a token, against the real service on a loopback port.
#![cfg(test)]

mod common;

use std::time::SystemTime;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use common::Folder;
use khairan_server::api::app;
use khairan_server::config::Policy;
use khairan_server::data::Data;
use khairan_server::http::{Info, Limits, Log, serve};
use khairan_server::team_settings::{TeamSettings, load};
use khairan_server_store::{Actor, CheckedMeeting, Id, MeetingFacts, Operator, Right, Role, SignIn, Store, Time, Tokens, Verification};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

struct Person {
    actor: Actor,
    tokens: Tokens,
}

impl Person {
    fn token(&self) -> &str {
        &self.tokens.access_token
    }

    fn id(&self) -> String {
        self.actor.person.to_string()
    }
}

/// A signs in on one more computer.
fn sign_in(store: &Store, subject: &str) -> Person {
    sign_in_of(store, subject, &[])
}

fn sign_in_of(store: &Store, subject: &str, groups: &[String]) -> Person {
    let name = format!("{subject} Orbis");
    let who = SignIn {
        issuer: "https://login.orbis.example",
        subject,
        name: &name,
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups,
    };
    let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
    let actor = store.authenticate(Time::now(), &tokens.access_token).unwrap();
    Person { actor, tokens }
}

/// Ada owns a project; Bob contributes to it, Cleo reads it, Dan is nobody to it, and Zoe
/// administers the server without being a member. Bob shared one meeting.
struct World {
    address: SocketAddr,
    data: Data,
    lines: Arc<Mutex<Vec<String>>>,
    project: Id,
    entry: Id,
    etag: String,
    ada: Person,
    bob: Person,
    cleo: Person,
    dan: Person,
    zoe: Person,
    folder: Folder,
}

const MINUTES: &[u8] = b"made-up minutes of the made-up company";

impl World {
    async fn new() -> Self {
        Self::with_team_settings(None).await
    }

    async fn with_team_settings(text: Option<&str>) -> Self {
        let folder = Folder::new();
        let team_settings = text.map(|text| team_file(&folder, text));
        let dir = folder.0.join("data");
        let store = Store::open(&dir).unwrap();
        let [ada, bob, cleo, dan, zoe] = ["ada", "bob", "cleo", "dan", "zoe"].map(|name| sign_in(&store, name));
        Operator::open(&dir).unwrap().bootstrap_administrator(Time::now(), zoe.actor.person).unwrap();
        let (project, shared) = store
            .transaction(Time::now(), |tx| {
                let project = tx.create_project(&ada.actor, "Tamarin API")?.project();
                tx.authorize(&ada.actor, project, Right::Manage)?.grant(bob.actor.person, Role::Contributor)?;
                tx.authorize(&ada.actor, project, Right::Manage)?.grant(cleo.actor.person, Role::Reader)?;
                let facts = MeetingFacts {
                    share_id: Id::random()?,
                    exported_at: Time::from_millis(1_797_000_000_000),
                    transcript: false,
                    started_at: None,
                    ended_at: None,
                    lasted_until: None,
                };
                let shared =
                    tx.authorize(&bob.actor, project, Right::Contribute)?.share(&CheckedMeeting::for_tests(facts, MINUTES.to_vec()))?;
                Ok((project, shared))
            })
            .unwrap();

        let server_id = store.server_id().to_string();
        let data = Data::new(store);
        let lines = Arc::new(Mutex::new(Vec::new()));
        let address = listening(server_id, data.clone(), lines.clone(), team_settings).await;
        let etag = format!("\"sha256:{}\"", shared.file);
        Self { address, data, lines, project, entry: shared.id, etag, ada, bob, cleo, dan, zoe, folder }
    }

    /// The server started once more over the same store, with these team settings.
    async fn restarted(&self, team_settings: Option<&str>) -> SocketAddr {
        let server_id = self.data.run(|store| Ok(store.server_id().to_string())).await.unwrap();
        let team_settings = team_settings.map(|text| self.team_file(text));
        listening(server_id, self.data.clone(), self.lines.clone(), team_settings).await
    }

    fn team_file(&self, text: &str) -> Arc<TeamSettings> {
        team_file(&self.folder, text)
    }

    async fn send(&self, method: &str, path: &str, headers: &str, body: &str) -> Answer {
        send_to(self.address, method, path, headers, body).await
    }

    async fn call(&self, who: &Person, method: &str, path: &str) -> Answer {
        self.send(method, path, &bearer(who.token()), "").await
    }

    /// A manifest, from a computer that has not asked yet: one asks once a minute.
    async fn sync(&self, subject: &'static str) -> Value {
        let person = self.data.run(move |store| Ok(sign_in(store, subject))).await.unwrap();
        let answer = self.call(&person, "GET", "/api/v1/sync").await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        answer.json()
    }

    /// How many times the log holds this action.
    fn logged(&self, action: &str) -> i64 {
        let db = rusqlite::Connection::open(self.folder.0.join("data").join("server.db")).unwrap();
        db.query_row("SELECT count(*) FROM audit_event WHERE action = ?1", [action], |r| r.get(0)).unwrap()
    }

    /// How many events the log holds.
    fn events(&self) -> i64 {
        let db = rusqlite::Connection::open(self.folder.0.join("data").join("server.db")).unwrap();
        db.query_row("SELECT count(*) FROM audit_event", [], |r| r.get(0)).unwrap()
    }

    async fn subscribe(&self, who: &Person) {
        let answer = self.call(who, "PUT", &format!("/api/v1/subscriptions/{}", self.project)).await;
        assert_eq!(answer.status, 204, "{}", answer.body);
    }

    async fn remove(&self, who: &Person) {
        let (ada, project, gone) = (self.ada.actor, self.project, who.actor.person);
        self.data
            .run(move |store| store.transaction(Time::now(), |tx| tx.authorize(&ada, project, Right::Manage)?.remove(gone)))
            .await
            .unwrap();
    }

    /// Zoe takes a role in the project, as an administrator.
    async fn join(&self, role: Role) {
        let (zoe, project) = (self.zoe.actor, self.project);
        self.data
            .run(move |store| store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.grant(project, zoe.person, role, false)))
            .await
            .unwrap();
    }

    async fn close(&self, who: &Person) {
        let (zoe, gone) = (self.zoe.actor, who.actor.person);
        self.data.run(move |store| store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.close_account(gone))).await.unwrap();
    }

    /// As the pages do it, for Ada.
    async fn as_ada(&self, work: impl FnOnce(khairan_server_store::Proof<'_>) -> Result<(), khairan_server_store::Error> + Send + 'static) {
        let (ada, project) = (self.ada.actor, self.project);
        self.data.run(move |store| store.transaction(Time::now(), |tx| work(tx.authorize(&ada, project, Right::Manage)?))).await.unwrap();
    }

    fn file(&self) -> String {
        format!("/api/v1/meetings/{}/file", self.entry)
    }
}

fn team_file(folder: &Folder, text: &str) -> Arc<TeamSettings> {
    let file = folder.0.join("team.toml");
    std::fs::write(&file, text).unwrap();
    Arc::new(load(&file).unwrap())
}

/// The real service over this store, on a loopback port.
async fn listening(server_id: String, data: Data, lines: Arc<Mutex<Vec<String>>>, team_settings: Option<Arc<TeamSettings>>) -> SocketAddr {
    let info = Info {
        rules: khairan_server_store::Rules {
            transcripts_allowed: true,
            min_sync_interval_s: 1800,
            project_creators: khairan_server_store::Creators::Everyone,
            audit_retention_days: 365,
            sign_in_days: 7,
            max_file_bytes: 33_554_432,
            storage: Default::default(),
            allowed_groups: None,
            admin_group: None,
            team_settings: None,
        },
        everyone_creates_projects: true,
        old_after_days: None,
        server_id,
        name: "Orbis".to_owned(),
        public_url: "https://khairan.orbis.example".to_owned(),
        policy: Policy { transcripts_allowed: true, min_sync_interval_s: 3600, max_file_bytes: 33_554_432 },
        team_settings,
    };
    let log: Log = Arc::new(move |line| lines.lock().unwrap().push(line.to_string()));
    let limits = Limits::default();
    let router = app(&info, data, axum::Router::new(), Arc::new(SystemTime::now), &limits, log, Default::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, router, None, limits, std::future::pending()));
    address
}

async fn send_to(address: SocketAddr, method: &str, path: &str, headers: &str, body: &str) -> Answer {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let length = if body.is_empty() { String::new() } else { format!("Content-Length: {}\r\n", body.len()) };
    let request = format!("{method} {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n{headers}{length}\r\n{body}");
    // The server may refuse and close before everything is written.
    let _ = stream.write_all(request.as_bytes()).await;
    let mut all = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut all)).await.unwrap();
    Answer::read(&all)
}

fn bearer(token: &str) -> String {
    format!("Authorization: Bearer {token}\r\n")
}

struct Answer {
    status: u16,
    head: String,
    body: String,
}

impl Answer {
    fn read(all: &[u8]) -> Self {
        let text = String::from_utf8_lossy(all);
        let Some((head, body)) = text.split_once("\r\n\r\n") else { return Self { status: 0, head: String::new(), body: String::new() } };
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        Self { status, head: head.to_ascii_lowercase(), body: body.to_owned() }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':').map(str::trim))
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {} {}", self.status, self.body))
    }

    fn refusal(&self) -> (u16, String) {
        (self.status, self.json()["error"]["code"].as_str().unwrap().to_owned())
    }
}

fn not_found() -> (u16, String) {
    (404, "not_found".to_owned())
}

/// Each file read is an event written: a device that loops over them is held back.
#[tokio::test]
async fn a_device_asks_for_files_so_many_times_in_ten_minutes() {
    let world = World::new().await;
    let headers = bearer(world.bob.token());
    for n in 0..5_000 {
        assert_eq!(world.send("HEAD", &world.file(), &headers, "").await.status, 200, "{n}");
    }
    let limited = world.send("GET", &world.file(), &headers, "").await;
    assert_eq!(limited.refusal(), (429, "rate_limited".to_owned()));
    assert!(limited.header("retry-after").unwrap().parse::<u64>().unwrap() <= 600);
    assert_eq!(world.logged("file_fetched"), 0);
    // Another person's device reads on.
    assert_eq!(world.send("GET", &world.file(), &bearer(world.ada.token()), "").await.status, 200);
}

/// The same allowance through the app as in the browser: 50 projects a day.
#[tokio::test]
async fn an_application_creates_so_many_projects_a_day() {
    let world = World::new().await;
    let dan = bearer(world.dan.token());
    for n in 0..50 {
        let body = format!(r#"{{ "name": "Projet {n}" }}"#);
        assert_eq!(world.send("POST", "/api/v1/projects", &dan, &body).await.status, 201, "{n}");
    }
    let limited = world.send("POST", "/api/v1/projects", &dan, r#"{ "name": "Encore" }"#).await;
    assert_eq!(limited.refusal(), (429, "rate_limited".to_owned()));
    assert!(limited.header("retry-after").unwrap().parse::<u64>().unwrap() > 3600);
}

/// Every route there is, and some that are not: nothing under `/api/v1` answers without a token.
#[tokio::test]
async fn nothing_but_the_server_answer_is_given_without_a_token() {
    let world = World::new().await;
    let id = world.project;
    let paths = [
        "/api/v1/me".to_owned(),
        "/api/v1/projects".to_owned(),
        format!("/api/v1/subscriptions/{id}"),
        format!("/api/v1/meetings/{id}"),
        world.file(),
        "/api/v1/sync".to_owned(),
        "/api/v1/team-settings".to_owned(),
        "/api/v1/not-yet".to_owned(),
        "/api/v1/server/more".to_owned(),
        "/api/v1/".to_owned(),
        "/api/v1".to_owned(),
    ];
    let long = "x".repeat(100 * 1024);
    let two = format!("{}{}", bearer(world.ada.token()), bearer(world.ada.token()));
    for path in &paths {
        for method in ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
            let answer = world.send(method, path, "", "").await;
            assert_eq!(answer.status, 401, "{method} {path}");
        }
        for headers in [
            "Authorization: Bearer\r\n",
            "Authorization: Basic YWRhOmFkYQ==\r\n",
            "Authorization: Bearer a.0000\r\n",
            &bearer(&world.ada.tokens.refresh_token),
            &two,
        ] {
            let answer = world.send("GET", path, headers, "").await;
            assert_eq!(answer.refusal(), (401, "unauthorized".to_owned()), "{path} {headers:.40}");
            assert_eq!(answer.header("www-authenticate"), Some("bearer"));
        }
        let answer = world.send("GET", path, &bearer(&long), "").await;
        assert!(![200, 204, 304].contains(&answer.status), "{path}");
    }
    for path in ["/api/v1/not-yet", "/api/v1/server/more", "/api/v1/"] {
        assert_eq!(world.call(&world.ada, "GET", path).await.refusal(), not_found(), "{path}");
    }
    assert_eq!(world.send("GET", "/api/v1/server", "", "").await.status, 200);
    assert_eq!(world.send("GET", "/healthz", "", "").await.status, 200);
}

#[tokio::test]
async fn me_is_the_contract_shape() {
    let world = World::new().await;
    let me = world.call(&world.zoe, "GET", "/api/v1/me").await.json();
    let device = world.zoe.actor.device.unwrap().to_string();
    let at = me["devices"][0]["created_at"].as_str().unwrap().to_owned();
    assert!(at.len() >= 20 && at.ends_with('Z') && &at[10..11] == "T", "{at}");
    assert_eq!(
        me,
        json!({ "id": world.zoe.id(), "name": "zoe Orbis", "server_role": "admin", "can_create_projects": true, "groups": [],
                "devices": [{ "id": device, "name": "Khairan (Linux)", "created_at": at,
                              "last_seen_at": me["devices"][0]["last_seen_at"], "current": true }] })
    );
    assert_eq!(world.call(&world.ada, "GET", "/api/v1/me").await.json()["server_role"], "member");
}

/// The chosen groups the person is in, and no other of the provider's.
#[tokio::test]
async fn me_gives_the_persons_chosen_groups() {
    let world = World::new().await;
    let admin = world.zoe.actor;
    let group = world
        .data
        .run(move |store| store.transaction(Time::now(), |tx| tx.administrator(&admin)?.add_group("orbis-engineers", "Engineers")))
        .await
        .unwrap();
    let groups = ["orbis-engineers".to_owned(), "orbis-unchosen".to_owned()];
    world.data.run(move |store| Ok(sign_in_of(store, "ada", &groups))).await.unwrap();
    let me = world.call(&world.ada, "GET", "/api/v1/me").await.json();
    assert_eq!(me["groups"], json!([{ "id": group.to_string(), "name": "Engineers" }]));
}

#[tokio::test]
async fn projects_are_listed_to_members_and_created_with_their_creator_as_owner() {
    let world = World::new().await;
    let listed = world.call(&world.cleo, "GET", "/api/v1/projects").await.json();
    assert_eq!(
        listed,
        json!({ "projects": [{ "id": world.project.to_string(), "name": "Tamarin API", "role": "reader", "subscribed": false, "archived": false }] })
    );
    let dan = bearer(world.dan.token());
    let post = |body: &'static str| world.send("POST", "/api/v1/projects", &dan, body);
    let made = post(r#"{ "name": "Ocelot", "unknown": 1 }"#).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let made = made.json();
    assert_eq!((made["name"].as_str(), made["role"].as_str(), made["subscribed"].as_bool()), (Some("Ocelot"), Some("owner"), Some(false)));
    for body in ["", "{}", "[]", "\"Ocelot\"", r#"{ "name": 3 }"#, r#"{ "name": "" }"#, r#"{ "name": "\u202e\n" }"#, "{"] {
        assert_eq!(post(body).await.refusal(), (400, "invalid_request".to_owned()), "{body}");
    }
}

#[tokio::test]
async fn subscribing_and_leaving_can_be_said_twice() {
    let world = World::new().await;
    let path = format!("/api/v1/subscriptions/{}", world.project);
    for (method, subscribed) in [("PUT", true), ("DELETE", false)] {
        for _ in 0..2 {
            assert_eq!(world.call(&world.cleo, method, &path).await.status, 204, "{method}");
        }
        let listed = world.call(&world.cleo, "GET", "/api/v1/projects").await.json();
        assert_eq!(listed["projects"][0]["subscribed"], subscribed);
    }
}

/// Guarantee G6, by every route that there is.
#[tokio::test]
async fn admin_non_member_cannot_read_api() {
    let world = World::new().await;
    let zoe = &world.zoe;
    assert_eq!(world.call(zoe, "GET", "/api/v1/projects").await.json(), json!({ "projects": [] }));
    assert_eq!(world.sync("zoe").await["projects"], json!([]));
    for (method, path) in [
        ("GET", world.file()),
        ("HEAD", world.file()),
        ("DELETE", format!("/api/v1/meetings/{}", world.entry)),
        ("PUT", format!("/api/v1/subscriptions/{}", world.project)),
        ("DELETE", format!("/api/v1/subscriptions/{}", world.project)),
    ] {
        assert_eq!(world.call(zoe, method, &path).await.status, 404, "{method} {path}");
    }
    let answer = world.send("GET", &world.file(), &format!("{}If-None-Match: {}\r\n", bearer(zoe.token()), world.etag), "").await;
    assert_eq!(answer.refusal(), not_found());
    assert_eq!(world.logged("file_fetched"), 0);
}

#[tokio::test]
async fn a_project_one_may_not_read_answers_as_one_that_does_not_exist() {
    let world = World::new().await;
    let other = Id::random().unwrap();
    for (method, real, missing) in [
        ("PUT", format!("/api/v1/subscriptions/{}", world.project), format!("/api/v1/subscriptions/{other}")),
        ("DELETE", format!("/api/v1/subscriptions/{}", world.project), format!("/api/v1/subscriptions/{other}")),
        ("GET", world.file(), format!("/api/v1/meetings/{other}/file")),
        ("DELETE", format!("/api/v1/meetings/{}", world.entry), format!("/api/v1/meetings/{other}")),
    ] {
        let real = world.call(&world.dan, method, &real).await;
        let missing = world.call(&world.dan, method, &missing).await;
        assert_eq!((real.status, &real.body), (missing.status, &missing.body), "{method}");
        assert_eq!(real.refusal(), not_found());
    }
}

#[tokio::test]
async fn a_malformed_id_is_not_found() {
    let world = World::new().await;
    let upper = world.entry.to_string().to_uppercase();
    for id in ["1", "..", "%2e%2e%2f", upper.as_str(), "%00", "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c2"] {
        for path in [format!("/api/v1/meetings/{id}/file"), format!("/api/v1/meetings/{id}"), format!("/api/v1/subscriptions/{id}")] {
            let method = if path.ends_with("/file") { "GET" } else { "DELETE" };
            let answer = world.call(&world.ada, method, &path).await;
            assert!(matches!(answer.status, 400 | 404), "{path}: {}", answer.status);
        }
    }
}

/// Guarantee G7.
#[tokio::test]
async fn every_read_is_audited_api() {
    let world = World::new().await;
    let answer = world.call(&world.cleo, "GET", &world.file()).await;
    assert_eq!((answer.status, answer.body.as_bytes()), (200, MINUTES));
    assert_eq!(answer.header("etag"), Some(world.etag.as_str()));
    assert_eq!(answer.header("content-type"), Some("application/x-khairan"));
    assert_eq!(answer.header("content-length"), Some(MINUTES.len().to_string().as_str()));
    assert_eq!(world.logged("file_fetched"), 1);

    // What the app already holds, and what only asks about the file, read nothing.
    for held in [world.etag.clone(), format!("\"other\", W/{}", world.etag)] {
        let headers = format!("{}If-None-Match: {held}\r\n", bearer(world.cleo.token()));
        let answer = world.send("GET", &world.file(), &headers, "").await;
        assert_eq!((answer.status, answer.body.as_str()), (304, ""));
        assert_eq!(answer.header("etag"), Some(world.etag.as_str()));
    }
    let head = world.call(&world.cleo, "HEAD", &world.file()).await;
    assert_eq!((head.status, head.body.as_str()), (200, ""));
    assert_eq!(world.logged("file_fetched"), 1);

    let headers = format!("{}If-None-Match: \"sha256:00\"\r\n", bearer(world.cleo.token()));
    assert_eq!(world.send("GET", &world.file(), &headers, "").await.status, 200);
    assert_eq!(world.logged("file_fetched"), 2);
}

#[tokio::test]
async fn the_manifest_lists_what_one_subscribed_to_and_has_the_same_bytes_when_nothing_changed() {
    let world = World::new().await;
    assert_eq!(world.sync("cleo").await["projects"], json!([]));
    world.subscribe(&world.cleo).await;
    world.subscribe(&world.cleo).await;

    let first = world.call(&world.cleo, "GET", "/api/v1/sync").await;
    let manifest = first.json();
    let share_id = manifest["projects"][0]["meetings"][0]["share_id"].clone();
    let server_id = world.data.run(|store| Ok(store.server_id().to_string())).await.unwrap();
    assert_eq!(
        manifest,
        json!({ "server_id": server_id, "person_id": world.cleo.id(),
                "projects": [{ "id": world.project.to_string(), "name": "Tamarin API", "role": "reader", "template_etag": null,
                               "meetings": [{ "id": world.entry.to_string(), "share_id": share_id,
                                              "etag": world.etag.trim_matches('"'), "exported_at": "2026-12-11T14:40:00Z",
                                              "shared_by": "bob Orbis", "sharer_left": false, "transcript": false,
                                              "same_as": [] }] }],
                "team_settings_etag": null, "min_interval_s": 3600 })
    );
    let etag = first.header("etag").unwrap().to_owned();
    assert!(etag.starts_with("\"sha256:") && etag.len() == 73, "{etag}");

    // Another computer of the same person, so that the minute does not apply.
    let second = world.data.run(|store| Ok(sign_in(store, "cleo"))).await.unwrap();
    let headers = format!("{}If-None-Match: {etag}\r\n", bearer(second.token()));
    let answer = world.send("GET", "/api/v1/sync", &headers, "").await;
    assert_eq!((answer.status, answer.body.as_str()), (304, ""));
    assert_eq!(answer.header("etag"), Some(etag.as_str()));
    assert_eq!(world.logged("file_fetched"), 0);

    // More than once a minute, the unchanged answer included.
    for who in [&world.cleo, &second] {
        let answer = world.send("GET", "/api/v1/sync", &headers.replace(second.token(), who.token()), "").await;
        assert_eq!(answer.refusal(), (429, "rate_limited".to_owned()));
        let wait: u64 = answer.header("retry-after").unwrap().parse().unwrap();
        assert!((1..=60).contains(&wait));
    }
}

/// Guarantee G8.
#[tokio::test]
async fn removed_member_refused_at_once() {
    let world = World::new().await;
    world.subscribe(&world.cleo).await;
    assert_eq!(world.call(&world.cleo, "GET", &world.file()).await.status, 200);
    world.remove(&world.cleo).await;
    assert_eq!(world.call(&world.cleo, "GET", &world.file()).await.refusal(), not_found());
}

/// Guarantee G8.
#[tokio::test]
async fn removed_member_sync_lists_nothing() {
    let world = World::new().await;
    world.subscribe(&world.cleo).await;
    world.remove(&world.cleo).await;
    assert_eq!(world.sync("cleo").await["projects"], json!([]));
}

#[tokio::test]
async fn a_revoked_device_and_a_closed_account_are_unauthorized() {
    let world = World::new().await;
    let (cleo, bob, zoe) = (world.cleo.actor, world.bob.actor, world.zoe.actor);
    world
        .data
        .run(move |store| {
            store.transaction(Time::now(), |tx| {
                tx.revoke_device(&cleo, cleo.device.ok_or(khairan_server_store::Error::NotFound)?)?;
                tx.administrator(&zoe)?.close_account(bob.person)
            })
        })
        .await
        .unwrap();
    for who in [&world.cleo, &world.bob] {
        for path in ["/api/v1/me", "/api/v1/sync", &world.file()] {
            assert_eq!(world.call(who, "GET", path).await.refusal(), (401, "unauthorized".to_owned()));
        }
    }
    world.subscribe(&world.ada).await;
    assert_eq!(world.sync("ada").await["projects"][0]["meetings"][0]["sharer_left"], true);
}

#[tokio::test]
async fn a_meeting_is_withdrawn_by_who_shared_it() {
    let world = World::new().await;
    let path = format!("/api/v1/meetings/{}", world.entry);
    assert_eq!(world.call(&world.cleo, "DELETE", &path).await.refusal(), (403, "not_yours".to_owned()));
    assert_eq!(world.call(&world.dan, "DELETE", &path).await.refusal(), not_found());
    let answer = world.call(&world.bob, "DELETE", &path).await;
    assert_eq!((answer.status, answer.body.as_str()), (204, ""));
    assert_eq!(std::fs::read_dir(world.folder.0.join("data").join("files")).unwrap().count(), 0);
    assert_eq!(world.call(&world.bob, "DELETE", &path).await.refusal(), not_found());
    assert_eq!((world.logged("meeting_withdrawn"), world.logged("meeting_removed")), (1, 0));
}

#[tokio::test]
async fn an_owner_removes_what_another_shared_and_no_administrator_does_without_being_one() {
    let world = World::new().await;
    let path = format!("/api/v1/meetings/{}", world.entry);
    assert_eq!(world.call(&world.zoe, "DELETE", &path).await.refusal(), not_found());
    world.join(Role::Reader).await;
    assert_eq!(world.call(&world.zoe, "DELETE", &path).await.refusal(), (403, "not_yours".to_owned()));
    world.join(Role::Contributor).await;
    assert_eq!(world.call(&world.zoe, "DELETE", &path).await.refusal(), (403, "not_yours".to_owned()));
    let answer = world.call(&world.ada, "DELETE", &path).await;
    assert_eq!((answer.status, answer.body.as_str()), (204, ""));
    assert_eq!((world.logged("meeting_withdrawn"), world.logged("meeting_removed")), (0, 1));
    for who in [&world.ada, &world.bob, &world.cleo] {
        assert_eq!(world.call(who, "GET", &world.file()).await.refusal(), not_found());
    }
}

#[tokio::test]
async fn an_owner_removes_what_a_person_who_left_had_shared() {
    let world = World::new().await;
    world.close(&world.bob).await;
    let path = format!("/api/v1/meetings/{}", world.entry);
    assert_eq!(world.call(&world.cleo, "DELETE", &path).await.refusal(), (403, "not_yours".to_owned()));
    world.join(Role::Owner).await;
    assert_eq!(world.call(&world.zoe, "DELETE", &path).await.status, 204);
    assert_eq!(world.logged("meeting_removed"), 1);
}

#[tokio::test]
async fn an_archived_project_is_read_and_synced_as_before_and_still_emptied() {
    let world = World::new().await;
    world.as_ada(|project| project.archive()).await;
    let listed = world.call(&world.cleo, "GET", "/api/v1/projects").await.json();
    assert_eq!(listed["projects"][0]["archived"], true);
    world.subscribe(&world.cleo).await;
    assert_eq!(world.sync("cleo").await["projects"][0]["meetings"][0]["id"], world.entry.to_string());
    assert_eq!(world.call(&world.cleo, "GET", &world.file()).await.status, 200);
    assert_eq!(world.call(&world.cleo, "DELETE", &format!("/api/v1/subscriptions/{}", world.project)).await.status, 204);
    assert_eq!(world.call(&world.bob, "DELETE", &format!("/api/v1/meetings/{}", world.entry)).await.status, 204);
}

#[tokio::test]
async fn a_deleted_project_is_found_by_no_route() {
    let world = World::new().await;
    world.subscribe(&world.cleo).await;
    let (project, entry) = (world.project, world.entry);
    world.as_ada(|project| project.delete()).await;
    for who in [&world.ada, &world.bob, &world.cleo] {
        for (method, path) in [
            ("GET", world.file()),
            ("DELETE", format!("/api/v1/meetings/{entry}")),
            ("PUT", format!("/api/v1/subscriptions/{project}")),
            ("DELETE", format!("/api/v1/subscriptions/{project}")),
        ] {
            assert_eq!(world.call(who, method, &path).await.refusal(), not_found(), "{method} {path}");
        }
        assert_eq!(world.call(who, "GET", "/api/v1/projects").await.json(), json!({ "projects": [] }));
    }
    assert_eq!(world.sync("cleo").await["projects"], json!([]));
    assert_eq!(std::fs::read_dir(world.folder.0.join("data").join("files")).unwrap().count(), 0);
}

/// The pages end a project, never the app.
#[tokio::test]
async fn the_app_cannot_end_a_project() {
    let world = World::new().await;
    let id = world.project;
    for (method, path) in [("DELETE", format!("/api/v1/projects/{id}")), ("POST", format!("/api/v1/projects/{id}/archive"))] {
        assert_eq!(world.call(&world.ada, method, &path).await.status, 404, "{path}");
    }
    for path in [format!("/web/api/projects/{id}"), format!("/web/api/admin/projects/{id}")] {
        assert_eq!(world.call(&world.ada, "DELETE", &path).await.status, 401, "{path}");
    }
    assert_eq!((world.logged("project_deleted"), world.logged("project_archived")), (0, 0));
}

const ORBIS: &str = include_str!("team-settings.toml");

fn sha256(body: &str) -> String {
    let hash = digest(&SHA256, body.as_bytes());
    format!("sha256:{}", hash.as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

#[tokio::test]
async fn without_a_file_there_are_no_team_settings() {
    let world = World::new().await;
    for path in ["/api/v1/team-settings?format=1", "/api/v1/team-settings"] {
        assert_eq!(world.call(&world.ada, "GET", path).await.refusal(), not_found(), "{path}");
    }
    assert_eq!(world.sync("ada").await["team_settings_etag"], Value::Null);
}

#[tokio::test]
async fn anyone_signed_in_is_handed_the_team_settings_without_comments_or_retention() {
    let world = World::with_team_settings(Some(ORBIS)).await;
    let path = "/api/v1/team-settings?format=1";
    assert_eq!(world.send("GET", path, "", "").await.refusal(), (401, "unauthorized".to_owned()));
    let events = world.events();
    let answer = world.call(&world.dan, "GET", path).await;
    assert_eq!((answer.status, answer.header("content-type")), (200, Some("application/toml")));
    assert_eq!(answer.header("etag"), Some(format!("\"{}\"", sha256(&answer.body)).as_str()));
    let handed: toml::Table = answer.body.parse().unwrap();
    let mut expected: toml::Table = ORBIS.parse().unwrap();
    let privacy = expected["privacy"].as_table_mut().unwrap();
    privacy.remove("transcript_retention_days");
    privacy.remove("audio_retention_days");
    assert_eq!(handed, expected);
    assert!(!answer.body.contains('#') && !answer.body.contains("retention"), "{}", answer.body);
    assert_eq!(world.events(), events);

    for query in ["format=2", "other=a&format=1", "format=1&other"] {
        assert_eq!(world.call(&world.ada, "GET", &format!("/api/v1/team-settings?{query}")).await.body, answer.body, "{query}");
    }
    for query in [
        "",
        "?",
        "?format",
        "?format=",
        "?format=0",
        "?format=abc",
        "?format=-1",
        "?format=%2B1",
        "?format=+1",
        "?format=99999999999999999999",
        "?format=1&format=1",
        "?format=1&format=2",
        "?Format=1",
    ] {
        let refused = world.call(&world.ada, "GET", &format!("/api/v1/team-settings{query}")).await;
        assert_eq!(refused.refusal(), (400, "invalid_request".to_owned()), "{query}");
    }

    let tag = answer.header("etag").unwrap();
    let headers = format!("{}If-None-Match: {tag}\r\n", bearer(world.ada.token()));
    let unchanged = world.send("GET", path, &headers, "").await;
    assert_eq!((unchanged.status, unchanged.body.as_str(), unchanged.header("etag")), (304, "", Some(tag)));
}

#[tokio::test]
async fn the_manifest_changes_with_the_team_settings_and_a_computer_that_was_up_to_date_sees_it() {
    let manifest = async |text: Option<&str>, etag: &str| {
        let world = World::with_team_settings(text).await;
        let headers = format!("{}If-None-Match: {etag}\r\n", bearer(world.ada.token()));
        let answer = world.send("GET", "/api/v1/sync", &headers, "").await;
        (world, answer)
    };
    // One server, restarted with another file: the store is kept, what is handed out is not.
    let (world, first) = manifest(Some(ORBIS), "\"none\"").await;
    let settings = world.call(&world.ada, "GET", "/api/v1/team-settings?format=1").await;
    assert_eq!(first.json()["team_settings_etag"], sha256(&settings.body));
    let held = first.header("etag").unwrap().to_owned();
    let computer = async |text: Option<&str>| {
        let address = world.restarted(text).await;
        let another = world.data.run(|store| Ok(sign_in(store, "ada"))).await.unwrap();
        let headers = format!("{}If-None-Match: {held}\r\n", bearer(another.token()));
        send_to(address, "GET", "/api/v1/sync", &headers, "").await
    };
    assert_eq!(computer(Some(ORBIS)).await.status, 304);
    assert_eq!(computer(Some(&ORBIS.replace("ask ada", "ask bob"))).await.status, 304);
    for text in [Some(ORBIS.replace("Brindille", "Glycine")), None] {
        let answer = computer(text.as_deref()).await;
        assert_eq!(answer.status, 200);
        assert_ne!(answer.header("etag"), Some(held.as_str()));
        assert_eq!(answer.json()["team_settings_etag"] == Value::Null, text.is_none());
    }
}

/// The name of somebody who left was erased (#87), then what they shared withdrawn.
#[tokio::test]
async fn the_manifest_says_no_name_once_it_is_erased_and_drops_what_is_withdrawn() {
    let world = World::new().await;
    world.subscribe(&world.cleo).await;
    let (bob, zoe) = (world.bob.actor, world.zoe.actor);
    world
        .data
        .run(move |store| {
            store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.close_account(bob.person))?;
            store.erase_person(Time::now(), &zoe, bob.person)
        })
        .await
        .unwrap();

    let meeting = world.sync("cleo").await["projects"][0]["meetings"][0].clone();
    assert_eq!((&meeting["shared_by"], meeting["sharer_left"].as_bool()), (&Value::Null, Some(true)), "{meeting}");

    world.data.run(move |store| store.withdraw_shared(Time::now(), &zoe, bob.person)).await.unwrap();
    assert_eq!(world.sync("cleo").await["projects"][0]["meetings"], json!([]));
}

/// A project that grows after people subscribed can take a manifest past what the app accepts:
/// then there is no manifest at all, since a partial one would make the app delete.
#[tokio::test]
async fn a_manifest_past_the_contract_limits_is_an_error_and_never_a_part() {
    let world = World::new().await;
    let db = rusqlite::Connection::open(world.folder.0.join("data").join("server.db")).unwrap();
    let ada = world.ada.id();
    db.execute_batch(&format!(
        "BEGIN;
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 26)
         INSERT INTO project SELECT printf('00000000-0000-4000-8000-%012d', i), 'Made-up', '{ada}', 0, NULL FROM n;
         INSERT INTO project_grant SELECT id, '{ada}', 'owner', '{ada}', 0, 0, NULL FROM project WHERE name = 'Made-up';
         INSERT INTO subscription SELECT '{ada}', id FROM project WHERE name = 'Made-up';
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 50000)
         INSERT INTO shared_meeting SELECT printf('10000000-0000-4000-8000-%012d', i), printf('20000000-0000-4000-8000-%012d', i), '{ada}',
                printf('00000000-0000-4000-8000-%012d', i % 26 + 1), '{zeroes}', 0, 0, 0, 0, NULL, NULL, NULL FROM n;
         COMMIT;",
        zeroes = "0".repeat(64),
    ))
    .unwrap();
    let answer = world.call(&world.ada, "GET", "/api/v1/sync").await;
    assert_eq!(answer.refusal(), (409, "limit_reached".to_owned()));
    let lines = world.lines.lock().unwrap().clone();
    let said = format!("the manifest of person {ada} is past the contract's limits");
    assert!(lines.iter().any(|line| serde_json::from_str::<Value>(line).unwrap()["fault"] == said.as_str()), "{lines:#?}");
}

#[tokio::test]
async fn a_server_fault_says_nothing_to_the_client_and_one_line_to_the_log() {
    let world = World::new().await;
    std::fs::remove_dir_all(world.folder.0.join("data").join("files")).unwrap();
    let answer = world.call(&world.cleo, "GET", &world.file()).await;
    assert_eq!(answer.refusal(), (500, "server_error".to_owned()));
    assert_eq!(answer.json()["error"]["message"], "the server failed");
    let lines = world.lines.lock().unwrap().clone();
    let last: Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    let said = ["level", "method", "route", "fault"].map(|key| last[key].as_str().unwrap_or_default().to_owned());
    assert_eq!(said, ["error", "GET", "/api/v1/meetings/{entry}/file", "storage: entity not found"]);
    assert_eq!(last["status"], 500);
    for line in &lines {
        for secret in [world.cleo.token(), "Tamarin", "Orbis", "files/", &world.entry.to_string()] {
            assert!(!line.contains(secret), "{secret} in {line}");
        }
    }
    assert!(matches!(world.data.run(|store| store.verify_audit()).await.unwrap(), Verification::Intact { .. }));
    assert_eq!(world.logged("file_fetched"), 0);
}

/// Guarantee G8: an end that passed is a removal, on every route of the app, with nothing run.
#[tokio::test]
async fn a_role_whose_end_passed_is_gone_from_the_app_at_once() {
    let world = World::new().await;
    world.subscribe(&world.cleo).await;
    let ends_in = |seconds: i64| {
        let (ada, cleo, project) = (world.ada.actor, world.cleo.actor.person, world.project);
        // Given a while ago, so that it may already have passed.
        let then = Time::from_millis(Time::now().millis() - 3_600_000);
        let end = Time::from_millis(Time::now().millis() + seconds * 1000);
        world.data.run(move |store| {
            store.transaction(then, |tx| tx.authorize(&ada, project, Right::Manage)?.grant_until(cleo, Role::Reader, end))
        })
    };
    ends_in(60).await.unwrap();
    assert_eq!(world.call(&world.cleo, "GET", &world.file()).await.status, 200);
    ends_in(-1).await.unwrap();
    assert_eq!(world.call(&world.cleo, "GET", &world.file()).await.refusal(), not_found());
    let subscription = format!("/api/v1/subscriptions/{}", world.project);
    assert_eq!(world.call(&world.cleo, "PUT", &subscription).await.refusal(), not_found());
    assert_eq!(world.call(&world.cleo, "GET", "/api/v1/projects").await.json()["projects"], json!([]));
    assert_eq!(world.sync("cleo").await["projects"], json!([]));
    assert_eq!(world.logged("role_ended"), 1);
}
