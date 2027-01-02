//! Every route of both doors, asked by somebody who may not. The routes are read from the routers'
//! sources: a new one is asked too.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::time::Duration;

use khairan_server_store::{Id, SignIn, Time};
use serde_json::json;
use world::*;

const METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];

/// Ada owns a project. Dan has a session and a token, and is nobody to it.
struct Doors {
    world: World,
    ada: Member,
    dan: Member,
    /// What the app of Dan sends.
    bearer: String,
    project: String,
}

impl Doors {
    async fn new() -> Self {
        let world = world().await;
        let ada = member(&world, "s-ada", "Ada").await;
        let made = ada.send(&world, "POST", "/web/api/projects", r#"{"name":"Tamarin API"}"#).await;
        let project = made.json()["id"].as_str().unwrap().to_owned();
        let dan = member(&world, "s-dan", "Dan").await;
        // The app's door reads the computer's clock, not the one of this world.
        let signed_in = world.data.run(|store| {
            let who = SignIn {
                issuer: "https://login.orbis.example",
                subject: "s-eve",
                name: "Eve",
                email: None,
                device_name: "Khairan (Linux)",
                administrator_by_group: None,
                project_creator: false,
                groups: &[],
            };
            store.sign_in(Time::now(), &who, Duration::from_secs(3600))
        });
        let bearer = format!("Bearer {}", signed_in.await.unwrap().1.access_token);
        assert_eq!(world.get("/api/v1/me", &[("Authorization", &bearer)]).await.status, 200);
        Self { world, ada, dan, bearer, project }
    }

    fn filled(&self, path: &str, project: &str) -> String {
        let nobody = Id::random().unwrap().to_string();
        let path = path.replace("{person}", &self.ada.id).replace("{group}", &nobody);
        path.replace("{id}", project).replace("{project_id}", project).replace("{entry}", &nobody).replace("{share_id}", &nobody)
    }
}

/// The routes under one of the two doors.
fn behind(prefix: &str) -> Vec<String> {
    let found: Vec<_> = routes().into_iter().filter(|path| path.starts_with(prefix)).collect();
    assert!(found.len() >= 7, "{prefix}: {found:?}");
    found
}

#[tokio::test]
async fn no_route_of_a_door_opens_without_its_own_credential() {
    let doors = Doors::new().await;
    let world = &doors.world;
    for (prefix, other) in [("/web/api/", ("Authorization", &doors.bearer)), ("/api/v1/", ("Cookie", &doors.dan.cookie))] {
        for path in behind(prefix).iter().filter(|path| *path != "/api/v1/server") {
            let target = doors.filled(path, &doors.project);
            for method in METHODS {
                for headers in [&[][..], &[(other.0, other.1.as_str())][..]] {
                    let answer = world.send(method, &target, headers, "").await;
                    assert_eq!(answer.status, 401, "{method} {path} {headers:?}: {}", answer.body);
                }
            }
        }
    }
}

#[tokio::test]
async fn no_change_is_made_for_a_session_without_its_token_or_from_elsewhere() {
    let doors = Doors::new().await;
    let (world, ada) = (&doors.world, &doors.ada);
    let cookie = ("Cookie", ada.cookie.as_str());
    let token = ("X-CSRF-Token", ada.csrf.as_str());
    let json = ("Content-Type", "application/json");
    for path in behind("/web/api/") {
        let target = doors.filled(&path, &doors.project);
        // A person's share of changes comes back.
        world.pass(60);
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            for headers in [
                vec![cookie, json, ("Origin", ORIGIN)],
                vec![cookie, json, ("Origin", ORIGIN), ("X-CSRF-Token", doors.dan.csrf.as_str())],
                vec![cookie, json, token, ("Origin", "https://elsewhere.orbis.example")],
                vec![cookie, json, token, ("Origin", "null")],
                vec![cookie, json, token, ("Origin", ORIGIN), ("Sec-Fetch-Site", "same-site")],
            ] {
                let answer = world.send(method, &target, &headers, r#"{"name":"Sapajou","role":"owner"}"#).await;
                assert!([403, 405].contains(&answer.status), "{method} {path} {headers:?}: {} {}", answer.status, answer.body);
            }
        }
    }
    let kept = ada.send(world, "GET", &doors.filled("/web/api/projects/{id}", &doors.project), "").await;
    assert_eq!((kept.status, kept.json()["name"].as_str()), (200, Some("Tamarin API")), "{}", kept.body);
}

#[tokio::test]
async fn somebody_outside_a_project_cannot_tell_it_from_one_that_is_not_there() {
    let doors = Doors::new().await;
    let world = &doors.world;
    let nothing = Id::random().unwrap().to_string();
    let mut asked = 0;
    for path in routes().into_iter().filter(|path| path.contains("{id}") || path.contains("{project_id}")) {
        for method in METHODS {
            let body = if method == "GET" { "" } else { r#"{"name":"Sapajou","role":"owner"}"# };
            let mut answers = Vec::new();
            for project in [&doors.project, &nothing] {
                let target = doors.filled(&path, project);
                let answer = if path.starts_with("/api/") {
                    let headers = [("Authorization", doors.bearer.as_str()), ("Content-Type", "application/json")];
                    world.send(method, &target, &headers, body).await
                } else {
                    doors.dan.send(world, method, &target, body).await
                };
                assert!(answer.status >= 400, "{method} {path}: {} {}", answer.status, answer.body);
                let head: Vec<_> = answer.head.lines().filter(|line| !line.to_ascii_lowercase().starts_with("date:")).collect();
                answers.push((answer.status, head.join("\n"), answer.body));
            }
            assert_eq!(answers[0], answers[1], "{method} {path}");
            asked += 1;
        }
    }
    assert!(asked > 50, "{asked}");
}

#[tokio::test]
async fn an_application_makes_so_many_changes_a_minute() {
    let doors = Doors::new().await;
    let world = &doors.world;
    let headers = [("Authorization", doors.bearer.as_str())];
    // Refused one by one, as not theirs: counted all the same.
    let target = doors.filled("/api/v1/subscriptions/{project_id}", &doors.project);
    for n in 0..120 {
        assert_eq!(world.send("PUT", &target, &headers, "").await.status, 404, "{n}");
    }
    let limited = world.send("PUT", &target, &headers, "").await;
    assert_eq!((limited.status, limited.json()["error"]["code"].as_str()), (429, Some("rate_limited")), "{}", limited.body);
    // Reading is not a change.
    assert_eq!(world.get("/api/v1/me", &headers).await.status, 200);
}

#[tokio::test]
async fn a_code_presented_twice_at_once_leaves_no_computer_that_is_not_answered_for() {
    let world = world().await;
    let (mut signed_in, mut given, mut revoked) = (0, 0, 0);
    for _ in 0..20 {
        let code = world.code().await;
        let (first, second) = tokio::join!(world.exchange(&code), world.exchange(&code));
        given += [&first, &second].iter().filter(|answer| answer.status == 200).count();
        assert!(first.status != 200 || second.status != 200);
        let log = world.data.run(|store| {
            let mut out = Vec::new();
            store.export_audit(&mut out)?;
            Ok(String::from_utf8_lossy(&out).into_owned())
        });
        let log = log.await.unwrap();
        (signed_in, revoked) = (log.matches("\"signed_in\"").count(), log.matches("\"code_reused\"").count());
        world.pass(60);
    }
    // Twice presented, so whatever was signed in was signed out again, and the log says so.
    assert_eq!((signed_in, revoked), (20, 20), "{given} answered");
}

struct Member {
    cookie: String,
    csrf: String,
    id: String,
}

impl Member {
    async fn send(&self, world: &World, method: &str, path: &str, body: &str) -> Answer {
        let mut headers = vec![("Cookie", self.cookie.as_str()), ("X-CSRF-Token", &self.csrf), ("Origin", ORIGIN)];
        if method != "GET" {
            headers.push(("Content-Type", "application/json"));
        }
        world.send(method, path, &headers, body).await
    }
}

async fn member(world: &World, subject: &str, name: &str) -> Member {
    world.fake.behave(|b| b.person = json!({ "sub": subject, "name": name }));
    let started = world.get("/sign-in", &[]).await;
    let callback = world.through_provider(&started).await;
    let back = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    let cookie = back.set_cookie("__Host-khairan-session").expect("no session").split(';').next().unwrap().to_owned();
    let me = world.get("/web/api/me", &[("Cookie", &cookie)]).await.json();
    let text = |key: &str| me[key].as_str().unwrap().to_owned();
    Member { csrf: text("csrf_token"), id: text("id"), cookie }
}

/// The paths the three routers declare.
fn routes() -> Vec<String> {
    let mut paths = Vec::new();
    for source in [include_str!("../src/api.rs"), include_str!("../src/api/web.rs"), include_str!("../src/oauth.rs")] {
        for after in source.split(".route(").skip(1) {
            let named = after.trim_start().split(',').next().unwrap();
            let path = match named.strip_prefix('"') {
                Some(literal) => literal.trim_end_matches('"').to_owned(),
                None => {
                    let declared = format!("const {named}: &str = \"");
                    let consent = include_str!("../src/oauth/consent.rs");
                    let at =
                        [include_str!("../src/api/web.rs"), include_str!("../src/oauth.rs"), consent, include_str!("../src/sign_in.rs")]
                            .iter()
                            .find_map(|s| s.split_once(&declared))
                            .unwrap_or_else(|| panic!("{named}"));
                    at.1.split('"').next().unwrap().to_owned()
                }
            };
            paths.push(path);
        }
    }
    paths
}
