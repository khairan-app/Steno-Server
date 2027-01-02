//! What the server writes: ids, rule names, counts, durations and statuses, and never what somebody
//! wrote. A made-up marker is put in every text, address, query, header and token, every route of
//! the sources is called with it, and no line may hold it.
//!
//! The panic hook belongs to the whole process: the test that sets it is the only one here that
//! makes something panic.
#![cfg(test)]

mod common;
#[path = "common/files.rs"]
mod files;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use common::Folder;
use khairan_format::{KIND_MEETING, KIND_PROJECT, Manifest, SharedMeeting, SharedSpeaker, write};
use khairan_server::config::Policy;
use khairan_server::data::maintain;
use khairan_server::http::{Info, Limits, Log, guard, panic_report, serve};
use khairan_server_store::{SignIn, Time};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use world::*;

/// Lowercase letters and `_`: it passes for a code, a name, an id and a word of an address.
const MARKER: &str = "zz_made_up_marker_zz";

/// Every route the sources declare. A route added later is called by this test without anybody
/// thinking of it, and a way of declaring one that is not read here fails it.
fn routes() -> Vec<String> {
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut code = String::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                code.push_str(&fs::read_to_string(path).unwrap());
            }
        }
    }
    for other in [".route_service(", ".nest(", ".nest_service("] {
        assert!(!code.contains(other), "{other} declares routes this test does not read");
    }
    let constant = |name: &str| {
        let declared = code.split(&format!("const {name}: &str = \"")).nth(1);
        declared.unwrap_or_else(|| panic!("a route is named by {name}, which is not a constant of text")).split('"').next().unwrap()
    };
    let routes: Vec<String> = code
        .split(".route(")
        .skip(1)
        .map(|after| {
            let first = after.trim_start();
            match first.strip_prefix('"') {
                Some(text) => text.split('"').next().unwrap().to_owned(),
                None => constant(first.split(',').next().unwrap()).to_owned(),
            }
        })
        .collect();
    assert!(routes.len() > 30, "{routes:?}");
    routes
}

/// The pattern with `value` in the place of every parameter.
fn path_of(route: &str, value: &str) -> String {
    let mut parts = route.split('{');
    let mut path = parts.next().unwrap().to_owned();
    for part in parts {
        path.push_str(value);
        path.push_str(part.split_once('}').unwrap().1);
    }
    path
}

fn person(world: &World, groups: &[&str]) {
    let email = format!("{MARKER}@{MARKER}.example");
    let who = json!({ "sub": MARKER, "name": MARKER, "email": email, "groups": groups });
    world.fake.behave(|b| b.person = who);
}

/// The session's cookie and CSRF token of a browser that signed in.
async fn browser(world: &World) -> (String, String) {
    let started = world.get(&format!("/sign-in?to=%2F{MARKER}"), &[]).await;
    let callback = world.through_provider(&started).await;
    let back = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    let cookie = back.set_cookie("__Host-khairan-session").expect("no session").split(';').next().unwrap().to_owned();
    let me = world.get("/web/api/me", &[("Cookie", &cookie)]).await;
    (cookie, me.json()["csrf_token"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn logs_hold_no_content() {
    let world = world().await;
    person(&world, &["khairan-admins", MARKER]);
    let (access, refresh) = world.sign_in().await;
    let (cookie, csrf) = browser(&world).await;
    let bearer = format!("Bearer {access}");
    let session = [("Cookie", cookie.as_str()), ("X-CSRF-Token", &csrf), ("Origin", ORIGIN), ("Content-Type", "application/json")];

    // A project with the marker for a name, its people, a search and its history.
    let named = json!({ "name": MARKER }).to_string();
    let made = world.send("POST", "/web/api/projects", &session, &named).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let project = made.json()["id"].as_str().unwrap().to_owned();
    for path in [format!("/web/api/people?project={project}&q={MARKER}"), format!("/web/api/projects/{project}/history")] {
        assert_eq!(world.get(&path, &[("Cookie", &cookie)]).await.status, 200, "{path}");
    }

    // A meeting that holds the marker everywhere, shared, and refused.
    let meeting = || SharedMeeting { title: MARKER.to_owned(), tags: vec![MARKER.to_owned()], ..files::bare(1) };
    let listed = Manifest { sender: Some(MARKER.to_owned()), ..files::manifest(KIND_MEETING, vec![files::id(1)]) };
    // The app's door reads the computer's clock, not the one of this world.
    let issuer = world.fake.issuer.clone();
    let signed_in = world.data.run(move |store| {
        let who = SignIn {
            issuer: &issuer,
            subject: MARKER,
            name: MARKER,
            email: None,
            device_name: MARKER,
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        store.sign_in(Time::now(), &who, Duration::from_secs(3600))
    });
    let app = format!("Bearer {}", signed_in.await.unwrap().1.access_token);
    let app = [("Authorization", app.as_str())];
    for (speakers, status) in [(vec![], 200), (vec![SharedSpeaker { label: MARKER.to_owned(), display_name: MARKER.to_owned() }], 422)] {
        let file = write(&listed, None, &[SharedMeeting { speakers, ..meeting() }]).unwrap();
        let target = format!("/api/v1/projects/{project}/meetings/{}", files::id(1));
        let answer = world.send_bytes("PUT", &target, &app, &file).await;
        assert_eq!((answer.status, answer.body.contains(MARKER)), (status, false), "{}", answer.body);
    }

    // The whole project in a file, its template read back, and the meeting moved to another.
    let mut template = files::project();
    (template.template.name, template.template.context) = (MARKER.to_owned(), MARKER.to_owned());
    let listed = Manifest { sender: Some(MARKER.to_owned()), ..files::manifest(KIND_PROJECT, vec![files::id(1)]) };
    let speakers = vec![SharedSpeaker { label: MARKER.to_owned(), display_name: MARKER.to_owned() }];
    let target = format!("/api/v1/projects/{project}/file");
    let mut entry = String::new();
    for (speakers, status) in [(vec![], 200), (speakers, 422)] {
        let file = write(&listed, Some(&template), &[SharedMeeting { speakers, ..meeting() }]).unwrap();
        let answer = world.send_bytes("PUT", &target, &app, &file).await;
        assert_eq!((answer.status, answer.body.contains(MARKER)), (status, false), "{}", answer.body);
        entry = answer.json()["meetings"][0]["id"].as_str().map_or(entry, str::to_owned);
    }
    assert_eq!(world.get(&target, &app).await.status, 200);
    let made = world.send("POST", "/api/v1/projects", &app, &named).await;
    let to = json!({ "project_id": made.json()["id"], MARKER: MARKER }).to_string();
    for (to, status) in [(to, 204), (json!({ "project_id": MARKER }).to_string(), 404)] {
        assert_eq!(world.send("POST", &format!("/api/v1/meetings/{entry}/move"), &app, &to).await.status, status);
    }

    // What the provider or the browser says back of a refused sign-in is theirs too.
    let started = world.authorize(&[("User-Agent", MARKER)]).await;
    let state = world.through_provider(&started).await.split("state=").nth(1).unwrap().to_owned();
    let refused = format!("/oauth/callback?state={state}&error={MARKER}");
    world.get(&refused, &[("Cookie", started.cookie().unwrap())]).await;
    person(&world, &[MARKER]);
    world.fake.behave(|b| b.claim_changes = json!({ "aud": MARKER, "iss": MARKER }));
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;

    // Every route, every method, with nothing, with what is real and with what is not.
    let query = format!("?q={MARKER}&project={MARKER}&before={MARKER}&to={MARKER}&code={MARKER}&state={MARKER}&error={MARKER}");
    let marked_bearer = format!("Bearer {MARKER}");
    let marked_cookie = format!("__Host-khairan-session={MARKER}; __Host-khairan-sign-in={MARKER}; {MARKER}={MARKER}");
    let marked = [("Authorization", marked_bearer.as_str()), ("Cookie", &marked_cookie), ("Content-Type", "application/json")];
    let extras = [("User-Agent", MARKER), ("X-Forwarded-For", MARKER), ("X-Marker", MARKER), ("Referer", MARKER)];
    let json_body = json!({ "name": MARKER, "role": MARKER, "token": MARKER, "unknown": MARKER }).to_string();
    let form_body = form(&[("grant_type", MARKER), ("client_id", MARKER), ("token", MARKER), ("refresh_token", MARKER)]);
    let routes = routes();
    for id in [project.as_str(), MARKER] {
        for route in &routes {
            let target = format!("{}{query}", path_of(route, id));
            for method in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", MARKER] {
                let authorization = [("Authorization", bearer.as_str()), ("Content-Type", "application/json")];
                for headers in [&[][..], &authorization, &session, &marked] {
                    let headers = [headers, &extras[..]].concat();
                    let body = if method == "DELETE" || method == "GET" || method == "HEAD" { "" } else { &json_body };
                    world.send(method, &target, &headers, body).await;
                }
                if method == "POST" {
                    world.send(method, &target, &[("Content-Type", "application/x-www-form-urlencoded")], &form_body).await;
                }
            }
        }
    }
    world.get(&format!("/{MARKER}/{MARKER}{query}"), &extras).await;

    // A request that cannot be read.
    let address = world.address;
    tokio::task::spawn_blocking(move || {
        for bytes in [format!("{MARKER}\r\n\r\n"), format!("GET /{MARKER} HTTP/9.9\r\n{MARKER}\r\n\r\n")] {
            let mut stream = TcpStream::connect(address).unwrap();
            stream.write_all(bytes.as_bytes()).unwrap();
            let _ = stream.read_to_end(&mut Vec::new());
        }
    })
    .await
    .unwrap();

    let lines = world.lines.lock().unwrap().clone();
    for line in &lines {
        let read: Value = serde_json::from_str(line).unwrap_or_else(|_| panic!("not a JSON object: {line}"));
        assert!(read["time"].as_str().is_some_and(|time| time.ends_with('Z')), "{line}");
        assert!(["info", "warn", "error"].contains(&read["level"].as_str().unwrap()), "{line}");
        assert!(read["event"].as_str().is_some(), "{line}");
    }
    // The metrics are held to the same rule: they leave the computer too.
    let all = lines.join("\n") + "\n" + &world.scrape("/metrics").await;
    for secret in [MARKER, &access, &refresh, &csrf, cookie.split_once('=').unwrap().1, VERIFIER, STATE, "Bearer"] {
        assert!(!all.contains(secret), "{secret} in {}", all.lines().find(|line| line.contains(secret)).unwrap());
    }
    // The scenarios did reach what writes: each route has its line.
    for route in routes.iter().filter(|route| *route != "/metrics") {
        assert!(all.contains(&format!("\"route\":\"{route}\"")), "no line for {route}");
    }
}

/// What is written beside requests: the daily upkeep and a panic.
#[tokio::test]
async fn upkeep_and_a_panic_write_no_content() {
    let world = world().await;
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: Log = Arc::new(move |line| sink.lock().unwrap().push(line.to_string()));

    let database = world._folder.0.join("data").join("server.db");
    rusqlite::Connection::open(database).unwrap().execute("UPDATE audit_head SET last_seq = 7", []).unwrap();
    maintain(&world.data, 30, &log, &Default::default()).await;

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
        server_id: "made-up".to_owned(),
        name: MARKER.to_owned(),
        public_url: ORIGIN.to_owned(),
        policy: Policy { transcripts_allowed: true, min_sync_interval_s: 1800, max_file_bytes: 1 },
        team_settings: None,
        everyone_creates_projects: true,
        old_after_days: None,
    };
    let panics = Router::new().route("/panics/{id}", get(|| async { boom() }));
    let app = guard(panics, &info, &Limits::default(), log.clone(), Default::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, app, None, Limits::default(), std::future::pending()));
    let usual = std::panic::take_hook();
    let hooked = log.clone();
    std::panic::set_hook(Box::new(move |panic| hooked(panic_report(panic))));
    tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect(address).unwrap();
        write!(stream, "GET /panics/{MARKER}?q={MARKER} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").unwrap();
        stream.read_to_end(&mut Vec::new()).unwrap();
    })
    .await
    .unwrap();
    std::panic::set_hook(usual);

    let all = lines.lock().unwrap().join("\n");
    assert!(!all.contains(MARKER), "{all}");
    for event in ["audit_log_broken", "panic", "request"] {
        assert!(all.contains(&format!("\"event\":\"{event}\"")), "no {event} in {all}");
    }
}

#[allow(clippy::panic, reason = "what is tested")]
fn boom() -> &'static str {
    panic!("{MARKER}")
}

/// A start that fails writes lines too, and they repeat nothing of the configuration's texts.
#[test]
fn a_failed_start_writes_no_content() {
    let folder = Folder::new();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let good = folder.site(&taken.local_addr().unwrap().to_string());
    let marked = fs::read_to_string(&good).unwrap().replace("\"Orbis\"", &format!("\"{MARKER}\""));
    let port_taken = folder.file("taken.toml", &marked, 0o600);
    let wrong = marked.replace("listen = \"127.0.0.1:", &format!("listen = \"{MARKER}:")).replace("\"admins\"", "[1]");
    let refused = folder.file("refused.toml", &wrong, 0o600);
    for config in [port_taken, refused] {
        let out = Command::new(env!("CARGO_BIN_EXE_khairan-server")).arg("serve").arg("--config").arg(config).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(!said.contains(MARKER), "{said}");
        for line in said.lines() {
            let read: Value = serde_json::from_str(line).unwrap_or_else(|_| panic!("not a JSON object: {line}"));
            assert_eq!(read["level"], "error", "{line}");
        }
        assert!(!said.is_empty());
    }
}
