//! A browser signs in, and the people of a project: the real service on a loopback port, the fake
//! provider, and somebody who plays a browser, honestly or not.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use khairan_server_store::{Actor, CheckedMeeting, Id, MeetingFacts, Right, Role, SignIn, Time};
use provider::NOW;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpSocket, TcpStream};
use world::*;

const SESSION: &str = "__Host-khairan-session";
const ADMINS: &str = "admin_group = \"khairan-admins\"";

/// One signed-in browser.
struct Browser<'w> {
    world: &'w World,
    cookie: String,
    csrf: String,
    id: String,
}

fn form_encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            true => char::from(b).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect()
}

impl World {
    /// The next sign-ins at the provider are this person's.
    fn who(&self, subject: &str, name: &str, groups: &[&str]) {
        let email = format!("{}@orbis.example", name.to_lowercase());
        self.fake.behave(|b| b.person = json!({ "sub": subject, "name": name, "email": email, "groups": groups }));
    }

    /// From `/sign-in` through the provider: the answer of the callback.
    async fn web_trip(&self, to: &str, cookies: &[&str]) -> Answer {
        let started = self.get(&format!("/sign-in?to={}", form_encoded(to)), &[]).await;
        assert_eq!(started.status, 303, "{}", started.body);
        let callback = self.through_provider(&started).await;
        let mut sent = vec![started.cookie().unwrap()];
        sent.extend(cookies);
        self.get(&callback, &[("Cookie", &sent.join("; "))]).await
    }

    async fn browser(&self, subject: &str, name: &str, groups: &[&str]) -> Browser<'_> {
        self.who(subject, name, groups);
        let back = self.web_trip("/", &[]).await;
        assert_eq!(back.status, 303, "{}", back.body);
        let cookie = back.set_cookie(SESSION).expect("no session").split(';').next().unwrap().to_owned();
        let me = self.get("/web/api/me", &[("Cookie", &cookie)]).await;
        assert_eq!(me.status, 200, "{}", me.body);
        let text = |key: &str| me.json()[key].as_str().unwrap().to_owned();
        Browser { world: self, csrf: text("csrf_token"), id: text("id"), cookie }
    }
}

impl Browser<'_> {
    async fn get(&self, path: &str) -> Answer {
        self.world.get(path, &[("Cookie", &self.cookie)]).await
    }

    /// A change, as the server's own page makes it.
    async fn send(&self, method: &str, path: &str, body: Value) -> Answer {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let mut headers = vec![("Cookie", self.cookie.as_str()), ("X-CSRF-Token", &self.csrf), ("Origin", ORIGIN)];
        if !body.is_empty() || method != "DELETE" {
            headers.push(("Content-Type", "application/json"));
        }
        self.world.send(method, path, &headers, &body).await
    }

    async fn post(&self, path: &str, body: Value) -> Answer {
        self.send("POST", path, body).await
    }

    async fn delete(&self, path: &str) -> Answer {
        self.send("DELETE", path, Value::Null).await
    }

    async fn project(&self, name: &str) -> String {
        let made = self.post("/web/api/projects", json!({ "name": name })).await;
        assert_eq!(made.status, 201, "{}", made.body);
        made.json()["id"].as_str().unwrap().to_owned()
    }

    async fn give(&self, project: &str, person: &Browser<'_>, role: &str) -> Answer {
        self.send("PUT", &format!("/web/api/projects/{project}/members/{}", person.id), json!({ "role": role })).await
    }

    /// The members' names and roles, as this browser is told.
    async fn members(&self, project: &str) -> Vec<(String, String)> {
        let answer = self.get(&format!("/web/api/projects/{project}")).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let text = |v: &Value, key: &str| v[key].as_str().unwrap().to_owned();
        answer.json()["members"].as_array().unwrap().iter().map(|m| (text(m, "name"), text(m, "role"))).collect()
    }
}

fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
    of.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

fn code(answer: &Answer) -> (u16, String) {
    (answer.status, answer.json()["error"]["code"].as_str().unwrap_or_default().to_owned())
}

/// A company with an owner, a contributor, a reader, somebody outside and an administrator.
async fn people(world: &World) -> (Browser<'_>, Browser<'_>, Browser<'_>, Browser<'_>, Browser<'_>, String) {
    let ada = world.browser("s-ada", "Ada", &["staff"]).await;
    let bob = world.browser("s-bob", "Bob", &["staff"]).await;
    let cleo = world.browser("s-cleo", "Cleo", &["staff"]).await;
    let dan = world.browser("s-dan", "Dan", &["staff"]).await;
    let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
    let project = ada.project("Tamarin API").await;
    assert_eq!(ada.give(&project, &bob, "contributor").await.status, 204);
    assert_eq!(ada.give(&project, &cleo, "reader").await.status, 204);
    (ada, bob, cleo, dan, zoe, project)
}

#[tokio::test]
async fn a_browser_signs_in_and_lands_where_it_asked() {
    let world = world().await;
    world.who("s-ada", "Ada", &[]);
    let back = world.web_trip("/projects?tab=mine", &[]).await;
    assert_eq!(back.status, 303, "{}", back.body);
    assert_eq!(back.header("location"), Some("/projects?tab=mine"));
    let cookie = back.set_cookie(SESSION).expect("no session");
    for attribute in ["; Path=/", "; Secure", "; HttpOnly", "; SameSite=Lax"] {
        assert!(cookie.contains(attribute), "{cookie}");
    }
    assert!(!cookie.contains("Domain") && !cookie.contains("Max-Age"), "{cookie}");
    let value = cookie.split(';').next().unwrap().to_owned();
    assert_eq!(value.len(), SESSION.len() + 1 + 64);

    let me = world.get("/web/api/me", &[("Cookie", &value)]).await;
    assert_eq!(me.header("cache-control"), Some("no-store"));
    let me = me.json();
    assert_eq!((me["name"].as_str(), me["role"].as_str(), me["can_create_projects"].as_bool()), (Some("Ada"), Some("member"), Some(true)));
    assert_eq!(me["csrf_token"].as_str().unwrap().len(), 64);
    assert!(!value.ends_with(me["csrf_token"].as_str().unwrap()));

    // A new session at every sign-in, never the one the browser brought, which ends.
    let again = world.web_trip("/", &[&value]).await;
    let new = again.set_cookie(SESSION).unwrap().split(';').next().unwrap().to_owned();
    assert_ne!(new, value);
    assert_eq!(world.get("/web/api/me", &[("Cookie", &value)]).await.status, 401);
    assert_eq!(world.get("/web/api/me", &[("Cookie", &new)]).await.status, 200);
    // Nor one that somebody else chose for it.
    let planted = format!("{SESSION}={}", "a".repeat(64));
    let after = world.web_trip("/", &[&planted]).await;
    assert!(!after.set_cookie(SESSION).unwrap().contains(&"a".repeat(64)));
    let lines = world.lines.lock().unwrap().join("\n");
    assert!(!lines.contains("Ada") && !lines.contains(&new[SESSION.len() + 1..]) && !lines.contains("tab=mine"), "{lines}");
}

#[tokio::test]
async fn only_a_path_of_this_server_is_followed_after_a_sign_in() {
    let world = world().await;
    let long = format!("/{}", "a".repeat(2000));
    let elsewhere = [
        "//elsewhere.example",
        "/\\elsewhere.example",
        "\\/elsewhere.example",
        "https://elsewhere.example",
        "javascript:alert(1)",
        "elsewhere.example",
        "/a\r\nSet-Cookie: x=1",
        "/\telsewhere.example",
        "/é",
        "",
        &long,
    ];
    for to in elsewhere {
        // Past the person's share of sign-ins a minute: each in a minute of its own.
        world.pass(60);
        let back = world.web_trip(to, &[]).await;
        assert_eq!((back.status, back.header("location")), (303, Some("/")), "{to:.40}");
    }
    // Twice is no answer either.
    world.pass(60);
    let started = world.get("/sign-in?to=%2Fa&to=%2Fb", &[]).await;
    let callback = world.through_provider(&started).await;
    let back = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    assert_eq!(back.header("location"), Some("/"));
}

#[tokio::test]
async fn a_browsers_trip_and_an_apps_never_mix() {
    let world = world().await;
    // The app's trip ends in a code and no session, whatever the browser holds.
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    let back = world.finish(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    assert!(back.sent("code").is_some());
    assert_eq!(back.set_cookie(SESSION), None);
    // A browser's ends in a session and no code.
    let back = world.web_trip("/", &[]).await;
    assert!(back.set_cookie(SESSION).is_some());
    assert_eq!((back.sent("code"), back.header("location")), (None, Some("/")));
    // Another browser cannot finish it, and nothing is opened.
    let started = world.get("/sign-in", &[]).await;
    let callback = world.through_provider(&started).await;
    let stolen = world.get(&callback, &[]).await;
    stolen.assert_page(400);
    assert_eq!(stolen.set_cookie(SESSION), None);
    // Refused by the provider: a page, no session.
    world.fake.behave(|b| b.claim_changes = json!({ "aud": "somebody-else" }));
    let refused = world.web_trip("/", &[]).await;
    refused.assert_page(403);
    assert_eq!(refused.set_cookie(SESSION), None);
}

#[tokio::test]
async fn the_apps_door_and_the_browsers_do_not_open_each_other() {
    let world = world().await;
    // The app's API reads the system's clock: its tokens must be good by it.
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    let (access, _) = world.sign_in().await;
    let browser = world.browser("s-ada", "Ada", &[]).await;
    let bearer = format!("Bearer {access}");

    assert_eq!(browser.get("/web/api/me").await.status, 200);
    assert_eq!(world.get("/api/v1/me", &[("Authorization", &bearer)]).await.status, 200);
    for path in ["/web/api/me", "/web/api/projects", "/web/api/admin/people"] {
        let answer = world.get(path, &[("Authorization", &bearer)]).await;
        assert_eq!(code(&answer), (401, "unauthorized".to_owned()), "{path}");
        assert_eq!(answer.header("www-authenticate"), None);
    }
    for path in ["/api/v1/me", "/api/v1/projects", "/api/v1/sync"] {
        assert_eq!(world.get(path, &[("Cookie", &browser.cookie)]).await.status, 401, "{path}");
    }
    // The session's token is not an access token either, nor the other way round.
    let token = &browser.cookie[SESSION.len() + 1..];
    assert_eq!(world.get("/api/v1/me", &[("Authorization", &format!("Bearer {token}"))]).await.status, 401);
    let as_cookie = format!("{SESSION}={access}");
    assert_eq!(world.get("/web/api/me", &[("Cookie", &as_cookie)]).await.status, 401);

    // The whole prefix is behind the cookie, what does not exist included.
    for path in ["/web/api", "/web/api/", "/web/api/nothing", "/web/api/me/", "/web/api/projects/x/y/z"] {
        assert_eq!(world.get(path, &[]).await.status, 401, "{path}");
        assert_eq!(browser.get(path).await.status, 404, "{path}");
    }
    assert_eq!(world.send("POST", "/web/api/nothing", &[("Content-Type", "application/json")], "{}").await.status, 401);
    // Two cookies of the name say nothing of which to believe.
    let twice = format!("{}; {}", browser.cookie, browser.cookie);
    assert_eq!(world.get("/web/api/me", &[("Cookie", &twice)]).await.status, 401);
}

#[tokio::test]
async fn a_change_needs_the_cookie_the_token_and_our_own_origin() {
    let world = world().await;
    let ada = world.browser("s-ada", "Ada", &[]).await;
    let other = world.browser("s-ada", "Ada", &[]).await;
    let json_type = ("Content-Type", "application/json");
    let cookie = ("Cookie", ada.cookie.as_str());
    let token = ("X-CSRF-Token", ada.csrf.as_str());
    let origin = ("Origin", ORIGIN);
    let wrong = "0".repeat(64);
    let refused: [&[(&str, &str)]; 11] = [
        &[cookie, origin, json_type],
        &[cookie, ("X-CSRF-Token", &wrong), origin, json_type],
        &[cookie, ("X-CSRF-Token", &other.csrf), origin, json_type],
        &[cookie, token, token, origin, json_type],
        // Nothing says where the request comes from.
        &[cookie, token, json_type],
        &[cookie, token, ("Origin", "https://wiki.orbis.example"), json_type],
        &[cookie, token, ("Origin", "https://khairan.orbis.example:8443"), json_type],
        &[cookie, token, ("Origin", "null"), json_type],
        &[cookie, token, ("Sec-Fetch-Site", "same-site"), json_type],
        &[cookie, token, ("Sec-Fetch-Site", "cross-site"), origin, json_type],
        &[cookie, token, ("Sec-Fetch-Site", "same-origin"), ("Origin", "https://elsewhere.example"), json_type],
    ];
    let body = r#"{"name":"Sifaka"}"#;
    for headers in refused {
        let answer = world.send("POST", "/web/api/projects", headers, body).await;
        assert_eq!(code(&answer), (403, "csrf_refused".to_owned()), "{headers:?}");
    }
    let form: &[(&str, &str)] = &[cookie, token, origin, ("Content-Type", "application/x-www-form-urlencoded")];
    let text: &[(&str, &str)] = &[cookie, token, origin, ("Content-Type", "text/plain")];
    let none: &[(&str, &str)] = &[cookie, token, origin];
    for headers in [form, text, none] {
        assert_eq!(world.send("POST", "/web/api/projects", headers, body).await.status, 415, "{headers:?}");
    }
    assert_eq!(world.send("POST", "/web/api/sign-out", &[cookie, json_type, origin], "{}").await.status, 403);
    assert_eq!(ada.get("/web/api/projects").await.json()["projects"], json!([]));

    let fetch_site: &[(&str, &str)] =
        &[cookie, token, ("Sec-Fetch-Site", "same-origin"), ("Content-Type", "application/json; charset=utf-8")];
    assert_eq!(world.send("POST", "/web/api/projects", fetch_site, body).await.status, 201);
}

#[tokio::test]
async fn a_session_ends_when_idle_at_the_end_of_the_day_and_on_sign_out() {
    let world = world().await;
    let idle = world.browser("s-ada", "Ada", &[]).await;
    world.pass(2 * 3600);
    assert_eq!(idle.get("/web/api/me").await.status, 401);

    let busy = world.browser("s-ada", "Ada", &[]).await;
    for _ in 0..11 {
        world.pass(3600);
        assert_eq!(busy.get("/web/api/me").await.status, 200);
    }
    world.pass(3600);
    assert_eq!(busy.get("/web/api/me").await.status, 401);

    let leaving = world.browser("s-ada", "Ada", &[]).await;
    let out = leaving.post("/web/api/sign-out", json!({})).await;
    assert_eq!(out.status, 204, "{}", out.body);
    assert!(out.set_cookie(SESSION).unwrap().contains("Max-Age=0"));
    assert_eq!(leaving.get("/web/api/me").await.status, 401);
}

#[tokio::test]
async fn a_person_sees_their_browsers_and_computers_and_ends_each() {
    let world = world().await;
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    let (access, _) = world.sign_in().await;
    let here = world.browser("7f3a", "Léa", &["staff"]).await;
    let there = world.browser("7f3a", "Léa", &["staff"]).await;
    let stranger = world.browser("s-dan", "Dan", &[]).await;

    let listed = here.get("/web/api/sessions").await.json();
    let sessions = listed["sessions"].as_array().unwrap();
    let devices = listed["devices"].as_array().unwrap();
    assert_eq!((sessions.len(), devices.len()), (2, 1), "{listed}");
    assert_eq!(devices[0]["name"], "Khairan (Linux)");
    let other = sessions.iter().find(|s| s["current"] == false).unwrap()["id"].as_str().unwrap();
    let device = devices[0]["id"].as_str().unwrap();

    for path in [format!("/web/api/sessions/{other}"), format!("/web/api/devices/{device}")] {
        assert_eq!(code(&stranger.delete(&path).await), (404, "not_found".to_owned()), "{path}");
        assert_eq!(here.delete(&path).await.status, 204, "{path}");
    }
    assert_eq!(there.get("/web/api/me").await.status, 401);
    assert_eq!(world.get("/api/v1/me", &[("Authorization", &format!("Bearer {access}"))]).await.status, 401);
    assert_eq!(here.get("/web/api/me").await.status, 200);
}

#[tokio::test]
async fn the_table_of_rights_holds_on_every_route_of_a_project() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let base = format!("/web/api/projects/{project}");
    let spare = world.browser("s-eve", "Eve", &["staff"]).await;
    let search = format!("/web/api/people?project={project}&q=eve");

    // Seeing the name and the members.
    for who in [&ada, &bob, &cleo, &zoe] {
        let answer = who.get(&base).await;
        assert_eq!((answer.status, answer.json()["name"].as_str()), (200, Some("Tamarin API")));
    }
    let seen = ada.get(&base).await.json();
    assert_eq!((seen["role"].as_str(), seen["may_manage"].as_bool()), (Some("owner"), Some(true)));
    let seen = zoe.get(&base).await.json();
    assert_eq!((seen["role"].as_str(), seen["may_manage"].as_bool()), (None, Some(true)));
    let seen = cleo.get(&base).await.json();
    assert_eq!((seen["role"].as_str(), seen["may_manage"].as_bool()), (Some("reader"), Some(false)));
    assert_eq!(ada.members(&project).await, pairs(&[("Ada", "owner"), ("Bob", "contributor"), ("Cleo", "reader")]));

    // Somebody outside is told nothing, whether the project exists or not.
    let unknown = "00000000-0000-4000-8000-000000000000";
    for path in [base.clone(), format!("{base}/history"), search.clone(), format!("/web/api/projects/{unknown}")] {
        assert_eq!(code(&dan.get(&path).await), (404, "not_found".to_owned()), "{path}");
    }
    for answer in [
        dan.send("PATCH", &base, json!({ "name": "Mine" })).await,
        dan.give(&project, &dan, "owner").await,
        dan.delete(&format!("{base}/members/{}", ada.id)).await,
        dan.delete(&format!("{base}/members/{}", dan.id)).await,
    ] {
        assert_eq!(code(&answer), (404, "not_found".to_owned()));
    }

    // A member who is no owner manages nothing.
    for who in [&bob, &cleo] {
        assert_eq!(code(&who.send("PATCH", &base, json!({ "name": "Mine" })).await), (403, "forbidden".to_owned()));
        assert_eq!(code(&who.give(&project, &spare, "reader").await), (403, "forbidden".to_owned()));
        assert_eq!(code(&who.give(&project, who, "owner").await), (403, "forbidden".to_owned()));
        assert_eq!(code(&who.delete(&format!("{base}/members/{}", ada.id)).await), (403, "forbidden".to_owned()));
        assert_eq!(code(&who.get(&format!("{base}/history")).await), (403, "forbidden".to_owned()));
        assert_eq!(code(&who.get(&search).await), (403, "forbidden".to_owned()));
    }
    assert_eq!(dan.get("/web/api/projects").await.json()["projects"], json!([]));
    assert_eq!(zoe.get("/web/api/projects").await.json()["projects"], json!([]));

    // An owner, and an administrator who is not a member.
    for (who, name) in [(&ada, "Gibbon API"), (&zoe, "Saki API")] {
        assert_eq!(who.send("PATCH", &base, json!({ "name": name })).await.status, 204);
        assert_eq!(who.give(&project, &spare, "reader").await.status, 204);
        assert_eq!(who.delete(&format!("{base}/members/{}", spare.id)).await.status, 204);
        assert_eq!(who.get(&format!("{base}/history")).await.status, 200);
        assert_eq!(who.get(&search).await.json()["people"][0]["email"], "eve@orbis.example");
    }
    assert_eq!(cleo.get(&base).await.json()["name"], "Saki API");

    // Ids that are not ids, roles that are not roles.
    for path in ["/web/api/projects/..%2f..".to_owned(), format!("{base}x")] {
        assert_eq!(ada.get(&path).await.status, 404, "{path}");
    }
    assert_eq!(ada.delete(&format!("{base}/members/nobody")).await.status, 404);
    for body in [json!({ "role": "administrator" }), json!({}), json!("owner")] {
        let answer = ada.send("PUT", &format!("{base}/members/{}", spare.id), body).await;
        assert_eq!(code(&answer), (400, "invalid_request".to_owned()));
    }
    let nobody = ada.send("PUT", &format!("{base}/members/{unknown}"), json!({ "role": "reader" })).await;
    assert_eq!(code(&nobody), (404, "not_found".to_owned()));

    // Anybody may leave.
    assert_eq!(cleo.delete(&format!("{base}/members/{}", cleo.id)).await.status, 204);
    assert_eq!(cleo.get(&base).await.status, 404);
}

#[tokio::test]
async fn an_owner_removed_in_another_tab_is_refused_at_once() {
    let world = world().await;
    let (ada, bob, cleo, _dan, _zoe, project) = people(&world).await;
    assert_eq!(ada.give(&project, &bob, "owner").await.status, 204);
    assert_eq!(bob.get(&format!("/web/api/projects/{project}/history")).await.status, 200);
    assert_eq!(ada.delete(&format!("/web/api/projects/{project}/members/{}", bob.id)).await.status, 204);
    assert_eq!(bob.give(&project, &cleo, "owner").await.status, 404);
    assert_eq!(bob.get(&format!("/web/api/projects/{project}/history")).await.status, 404);
    assert_eq!(bob.get(&format!("/web/api/people?project={project}&q=cleo")).await.status, 404);
}

#[tokio::test]
async fn the_last_owner_stays_unless_an_administrator_says_it_in_so_many_words() {
    let world = world().await;
    let (ada, bob, _cleo, _dan, zoe, project) = people(&world).await;
    let own = format!("/web/api/projects/{project}/members/{}", ada.id);
    let plainly = format!("{own}?leave_without_owner=true");
    let last = (409, "last_owner".to_owned());
    assert_eq!(code(&ada.delete(&own).await), last);
    assert_eq!(code(&ada.give(&project, &ada, "reader").await), last);
    assert_eq!(code(&zoe.delete(&own).await), last);
    for who in [&ada, &bob] {
        assert_eq!(code(&who.delete(&plainly).await), (403, "forbidden".to_owned()));
    }
    for odd in ["?leave_without_owner=false", "?leave_without_owner", "?leave_without_owner=true&leave_without_owner=true"] {
        assert_eq!(code(&zoe.delete(&format!("{own}{odd}")).await), (400, "invalid_request".to_owned()), "{odd}");
    }
    assert_eq!(zoe.delete(&plainly).await.status, 204);
    assert_eq!(zoe.members(&project).await, pairs(&[("Bob", "contributor"), ("Cleo", "reader")]));
}

#[tokio::test]
async fn an_administrator_cannot_join_a_project_without_its_owners_seeing_it() {
    let world = world().await;
    let (ada, _bob, _cleo, _dan, zoe, project) = people(&world).await;
    let base = format!("/web/api/projects/{project}");
    assert_eq!(zoe.give(&project, &zoe, "owner").await.status, 204);
    // Changing their own role afterwards, now as an owner, hides nothing.
    assert_eq!(zoe.give(&project, &zoe, "reader").await.status, 204);
    let seen = ada.get(&base).await.json();
    let member = seen["members"].as_array().unwrap().iter().find(|m| m["id"] == zoe.id.as_str()).unwrap().clone();
    assert_eq!((member["name"].as_str(), member["by_administrator"].as_bool()), (Some("Zoe"), Some(true)));
    assert_eq!(member["granted_by"]["name"], "Zoe");
    // Leaving takes them out of the list, not out of the history.
    assert_eq!(zoe.delete(&format!("{base}/members/{}", zoe.id)).await.status, 204);
    let events = ada.get(&format!("{base}/history")).await.json()["events"].clone();
    let joined: Vec<_> = events.as_array().unwrap().iter().filter(|e| e["person"]["name"] == "Zoe").collect();
    assert_eq!(joined.len(), 3, "{events}");
    let first = joined.last().unwrap();
    assert_eq!((first["action"].as_str(), first["by"]["name"].as_str()), (Some("role_granted"), Some("Zoe")));
    assert_eq!(first["by_administrator"], true);
}

#[tokio::test]
async fn the_history_is_read_a_page_at_a_time() {
    let world = world().await;
    let (ada, bob, _cleo, _dan, _zoe, project) = people(&world).await;
    for n in 0..50 {
        let role = if n % 2 == 0 { "reader" } else { "contributor" };
        assert_eq!(ada.give(&project, &bob, role).await.status, 204);
    }
    let history = format!("/web/api/projects/{project}/history");
    let first = ada.get(&history).await.json();
    assert_eq!(first["events"].as_array().unwrap().len(), 50);
    assert!(first["events"][0]["at"].as_str().unwrap().ends_with('Z'));
    let rest = ada.get(&format!("{history}?before={}", first["next"])).await.json();
    assert_eq!((rest["events"].as_array().unwrap().len(), rest["next"].is_null()), (3, true));
    for odd in ["?before=x", "?before=-1", "?before=1&before=2", "?before=99999999999999999999"] {
        assert_eq!(ada.get(&format!("{history}{odd}")).await.status, 400, "{odd}");
    }
}

fn refused(status: u16, code: &str) -> (u16, String) {
    (status, code.to_owned())
}

#[tokio::test]
async fn only_owners_archive_reopen_and_delete_and_the_administrator_only_when_no_owner_is_left() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let base = format!("/web/api/projects/{project}");
    let admin = format!("/web/api/admin/projects/{project}");
    for who in [&bob, &cleo] {
        for change in ["archive", "reopen"] {
            assert_eq!(code(&who.post(&format!("{base}/{change}"), json!({})).await), refused(403, "forbidden"));
        }
        assert_eq!(code(&who.delete(&base).await), refused(403, "forbidden"));
        assert_eq!(code(&who.delete(&admin).await), refused(403, "forbidden"));
    }
    for who in [&dan, &zoe] {
        for change in ["archive", "reopen"] {
            assert_eq!(code(&who.post(&format!("{base}/{change}"), json!({})).await), refused(404, "not_found"));
        }
        assert_eq!(code(&who.delete(&base).await), refused(404, "not_found"));
    }
    assert_eq!(code(&dan.delete(&admin).await), refused(403, "forbidden"));
    assert_eq!(code(&zoe.delete(&admin).await), refused(409, "has_owner"));
    // An administrator who reads or contributes is a member like another.
    for role in ["reader", "contributor"] {
        assert_eq!(zoe.give(&project, &zoe, role).await.status, 204);
        assert_eq!(code(&zoe.post(&format!("{base}/archive"), json!({})).await), refused(403, "forbidden"));
        assert_eq!(code(&zoe.delete(&base).await), refused(403, "forbidden"));
        assert_eq!(code(&zoe.delete(&admin).await), refused(409, "has_owner"));
    }
    // The owner does, and one who is an administrator and an owner does what an owner does.
    assert_eq!(ada.post(&format!("{base}/archive"), json!({})).await.status, 204);
    assert_eq!(ada.post(&format!("{base}/reopen"), json!({})).await.status, 204);
    assert_eq!(zoe.give(&project, &zoe, "owner").await.status, 204);
    assert_eq!(zoe.post(&format!("{base}/archive"), json!({})).await.status, 204);
    assert_eq!(zoe.post(&format!("{base}/reopen"), json!({})).await.status, 204);
    assert_eq!(zoe.delete(&base).await.status, 204);
}

#[tokio::test]
async fn a_page_says_that_a_project_is_archived_and_its_members_are_still_managed() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let base = format!("/web/api/projects/{project}");
    assert_eq!(ada.get(&base).await.json()["archived"], false);
    assert_eq!(ada.post(&format!("{base}/archive"), json!({})).await.status, 204);
    for who in [&ada, &cleo, &zoe] {
        assert_eq!(who.get(&base).await.json()["archived"], true);
    }
    assert_eq!(cleo.get("/web/api/projects").await.json()["projects"][0]["archived"], true);
    assert_eq!(zoe.get("/web/api/admin/projects").await.json()["projects"][0]["archived"], true);
    assert_eq!(ada.give(&project, &dan, "reader").await.status, 204);
    assert_eq!(ada.delete(&format!("{base}/members/{}", bob.id)).await.status, 204);
    assert_eq!(ada.send("PATCH", &base, json!({ "name": "Saki API" })).await.status, 204);
    assert_eq!(ada.post(&format!("{base}/reopen"), json!({})).await.status, 204);
    assert_eq!(ada.get(&base).await.json()["archived"], false);
    let events = ada.get(&format!("{base}/history")).await.json()["events"].clone();
    let actions: Vec<&str> = events.as_array().unwrap().iter().filter_map(|e| e["action"].as_str()).collect();
    let since = ["project_reopened", "project_renamed", "role_removed", "role_granted", "project_archived"];
    assert_eq!(&actions[..since.len()], since, "{events}");
}

#[tokio::test]
async fn a_deletion_is_asked_in_one_way_only() {
    let world = world().await;
    let (ada, _bob, _cleo, _dan, zoe, project) = people(&world).await;
    let base = format!("/web/api/projects/{project}");
    let admin = format!("/web/api/admin/projects/{project}");
    for (who, path) in [(&ada, &base), (&zoe, &admin)] {
        for odd in ["?leave_without_owner=true", "?confirm=Tamarin", "?"] {
            assert_eq!(code(&who.delete(&format!("{path}{odd}")).await), refused(400, "invalid_request"), "{path}{odd}");
        }
        assert_eq!(code(&who.send("DELETE", path, json!({ "name": "Tamarin API" })).await), refused(400, "invalid_request"));
        let bare = world.send("DELETE", path, &[("Cookie", &who.cookie), ("Origin", ORIGIN)], "").await;
        assert_eq!(code(&bare), refused(403, "csrf_refused"));
    }
    assert_eq!(ada.get(&base).await.status, 200);
}

#[tokio::test]
async fn a_page_left_open_on_a_deleted_project_is_told_that_it_is_not_there() {
    let world = world().await;
    let (ada, bob, _cleo, dan, zoe, project) = people(&world).await;
    let base = format!("/web/api/projects/{project}");
    let admin = format!("/web/api/admin/projects/{project}");
    assert_eq!(ada.give(&project, &zoe, "owner").await.status, 204);
    assert_eq!(ada.delete(&base).await.status, 204);
    let gone = refused(404, "not_found");
    for who in [&ada, &bob, &zoe] {
        for path in [base.clone(), format!("{base}/history"), format!("/web/api/people?project={project}&q=dan")] {
            assert_eq!(code(&who.get(&path).await), gone, "{path}");
        }
        for answer in [
            who.send("PATCH", &base, json!({ "name": "Saki API" })).await,
            who.give(&project, &dan, "reader").await,
            who.delete(&format!("{base}/members/{}", bob.id)).await,
            who.delete(&format!("{base}/members/{}", who.id)).await,
            who.post(&format!("{base}/archive"), json!({})).await,
            who.post(&format!("{base}/reopen"), json!({})).await,
            who.delete(&base).await,
        ] {
            assert_eq!(code(&answer), gone);
        }
        assert_eq!(who.get("/web/api/projects").await.json()["projects"], json!([]));
    }
    assert_eq!(code(&zoe.delete(&admin).await), gone);
    assert_eq!(zoe.get("/web/api/admin/projects").await.json()["projects"], json!([]));
}

#[tokio::test]
async fn an_administrator_deletes_a_project_after_taking_its_owners_away_in_so_many_words() {
    let world = world().await;
    let (ada, _bob, _cleo, _dan, zoe, project) = people(&world).await;
    let admin = format!("/web/api/admin/projects/{project}");
    assert_eq!(code(&zoe.delete(&admin).await), refused(409, "has_owner"));
    let own = format!("/web/api/projects/{project}/members/{}?leave_without_owner=true", ada.id);
    assert_eq!(zoe.delete(&own).await.status, 204);
    assert_eq!(zoe.delete(&admin).await.status, 204);
    assert_eq!(code(&zoe.delete(&admin).await), refused(404, "not_found"));
}

#[tokio::test]
async fn the_directory_cannot_be_copied() {
    let world = world().await;
    let ada = world.browser("s-ada", "Ada", &[]).await;
    let bob = world.browser("s-bob", "Bob", &[]).await;
    let project = ada.project("Tamarin API").await;
    let other = bob.project("Sifaka").await;
    let search = |project: &str, q: &str| format!("/web/api/people?project={project}&q={}", form_encoded(q));
    let cleo = world.browser("s-cleo", "Cleo", &[]).await;
    let own = cleo.project("Uakari").await;
    for q in ["", "a", "ad", "  a  "] {
        assert_eq!(code(&cleo.get(&search(&own, q)).await), (400, "invalid_request".to_owned()), "{q:?}");
    }
    // Only for a project one manages.
    assert_eq!(cleo.get("/web/api/people?q=bob").await.status, 400);
    assert_eq!(cleo.get(&search(&other, "bob")).await.status, 404);
    for _ in 0..30 {
        assert_eq!(ada.get(&search(&project, "bob")).await.status, 200);
    }
    let limited = ada.get(&search(&project, "bob")).await;
    assert_eq!(code(&limited), (429, "rate_limited".to_owned()));
    assert!(limited.header("retry-after").unwrap().parse::<u64>().unwrap() >= 1);
    // Their other sessions share the count, other people do not.
    let again = world.browser("s-ada", "Ada", &[]).await;
    assert_eq!(again.get(&search(&project, "bob")).await.status, 429);
    assert_eq!(bob.get(&search(&other, "ada")).await.status, 200);
    world.pass(60);
    assert_eq!(ada.get(&search(&project, "bob")).await.status, 200);
    // And only so many a day.
    let mut answered = 31;
    while answered <= 200 {
        world.pass(60);
        let session = world.browser("s-ada", "Ada", &[]).await;
        for _ in 0..30 {
            match session.get(&search(&project, "bob")).await.status {
                200 => answered += 1,
                status => {
                    assert_eq!((status, answered), (429, 200));
                    return;
                }
            }
        }
    }
    panic!("{answered} searches in a day");
}

#[tokio::test]
async fn administrators_alone_see_everybody_and_close_accounts() {
    let world = world().await;
    let (ada, bob, _cleo, dan, zoe, project) = people(&world).await;
    let close = format!("/web/api/admin/people/{}/close", bob.id);
    let revoke = format!("/web/api/admin/people/{}/revoke-devices", bob.id);
    for who in [&ada, &dan] {
        for path in ["/web/api/admin/people", "/web/api/admin/projects"] {
            assert_eq!(code(&who.get(path).await), (403, "forbidden".to_owned()), "{path}");
        }
        for path in [&close, &revoke] {
            assert_eq!(code(&who.post(path, json!({})).await), (403, "forbidden".to_owned()), "{path}");
        }
    }
    let listed = zoe.get("/web/api/admin/people").await.json();
    assert_eq!(listed["people"].as_array().unwrap().len(), 5);
    assert_eq!(
        listed["people"][4],
        json!({ "id": zoe.id, "name": "Zoe", "email": "zoe@orbis.example", "role": "admin", "closed": false, "projects": 0,
                "computers": 0, "browsers": 1, "groups": [], "last_sign_in": today(&world) })
    );
    let projects = zoe.get("/web/api/admin/projects").await.json();
    assert_eq!(
        projects["projects"],
        json!([{ "id": project, "name": "Tamarin API", "members": 3, "owners": 1, "meetings": 0, "archived": false, "storage": null }])
    );
    assert_eq!(zoe.get("/web/api/me").await.json()["role"], "admin");

    assert_eq!(zoe.post(&revoke, json!({})).await.status, 204);
    assert_eq!(bob.get("/web/api/me").await.status, 401);

    let bob = world.browser("s-bob", "Bob", &["staff"]).await;
    assert_eq!(zoe.post(&close, json!({})).await.status, 204);
    // Stopped at the very next request, and no way back in.
    assert_eq!(bob.get("/web/api/me").await.status, 401);
    world.who("s-bob", "Bob", &["staff"]);
    let back = world.web_trip("/", &[]).await;
    back.assert_page(403);
    assert_eq!(back.set_cookie(SESSION), None);
    let unknown = "/web/api/admin/people/00000000-0000-4000-8000-000000000000/close";
    assert_eq!(zoe.post(unknown, json!({})).await.status, 404);
}

#[tokio::test]
async fn the_company_says_who_may_create_a_project() {
    for (access, staff, leads, admin) in [
        (ADMINS, true, true, true),
        ("admin_group = \"khairan-admins\"\nproject_creators = [\"leads\"]", false, true, true),
        ("admin_group = \"khairan-admins\"\nproject_creators = []", false, false, true),
    ] {
        let world = world_with(Setup { access, ..USUAL }).await;
        for (group, may) in [("staff", staff), ("leads", leads), ("khairan-admins", admin)] {
            let person = world.browser(&format!("s-{group}"), "Ada", &[group]).await;
            let me = person.get("/web/api/me").await.json();
            assert_eq!(me["can_create_projects"], may, "{group} with {access}");
            let made = person.post("/web/api/projects", json!({ "name": "Sifaka" })).await;
            assert_eq!(made.status, if may { 201 } else { 403 }, "{group} with {access}");
        }
    }
}

#[tokio::test]
async fn the_app_is_told_and_held_to_the_same_rule() {
    let world = world_with(Setup { access: "project_creators = [\"leads\"]", ..USUAL }).await;
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    for (group, may) in [("staff", false), ("leads", true)] {
        world.who(&format!("s-{group}"), "Ada", &[group]);
        let (access, _) = world.sign_in().await;
        let bearer = format!("Bearer {access}");
        let me = world.get("/api/v1/me", &[("Authorization", &bearer)]).await.json();
        assert_eq!(me["can_create_projects"], may, "{group}");
        let made = world.send("POST", "/api/v1/projects", &[("Authorization", &bearer)], r#"{"name":"Sifaka"}"#).await;
        assert_eq!(made.status, if may { 201 } else { 403 }, "{group}");
    }
}

/// How many events of the audit log are `action`.
async fn logged(world: &World, action: &str) -> usize {
    let log = world.data.run(|store| {
        let mut out = Vec::new();
        store.export_audit(&mut out)?;
        Ok(String::from_utf8(out).unwrap())
    });
    log.await.unwrap().matches(&format!("\"action\":\"{action}\"")).count()
}

#[tokio::test]
async fn an_administrator_opens_a_closed_account_again() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let other = ada.project("Sifaka").await;
    assert_eq!(ada.give(&other, &bob, "reader").await.status, 204);
    let close = format!("/web/api/admin/people/{}/close", bob.id);
    let reopen = format!("/web/api/admin/people/{}/reopen", bob.id);
    assert_eq!(zoe.post(&close, json!({})).await.status, 204);
    // A role taken away while closed stays taken away.
    assert_eq!(ada.delete(&format!("/web/api/projects/{other}/members/{}", bob.id)).await.status, 204);

    for who in [&ada, &cleo, &dan] {
        assert_eq!(code(&who.post(&reopen, json!({})).await), (403, "forbidden".to_owned()));
    }
    // The dialog says how many projects come back with the account.
    let listed = zoe.get("/web/api/admin/people").await.json();
    let of_bob = listed["people"].as_array().unwrap().iter().find(|p| p["id"] == bob.id.as_str()).unwrap();
    assert_eq!((of_bob["closed"].as_bool(), of_bob["projects"].as_u64()), (Some(true), Some(1)));

    for _ in 0..2 {
        assert_eq!(zoe.post(&reopen, json!({})).await.status, 204);
    }
    assert_eq!(logged(&world, "account_reopened").await, 1);
    // Nothing that was signed in before comes back: the person signs in again.
    assert_eq!(bob.get("/web/api/me").await.status, 401);
    let bob = world.browser("s-bob", "Bob", &["staff"]).await;
    assert_eq!(bob.get(&format!("/web/api/projects/{project}")).await.status, 200);
    assert_eq!(bob.get(&format!("/web/api/projects/{other}")).await.status, 404);

    let unknown = "/web/api/admin/people/00000000-0000-4000-8000-000000000000/reopen";
    assert_eq!(zoe.post(unknown, json!({})).await.status, 404);
    // On an open account, nothing: nobody is signed out.
    assert_eq!(zoe.post(&reopen, json!({})).await.status, 204);
    assert_eq!(bob.get("/web/api/me").await.status, 200);
}

#[tokio::test]
async fn an_administrator_erases_the_name_of_somebody_who_left_and_withdraws_what_they_shared() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    assert_eq!(ada.give(&project, &bob, "contributor").await.status, 204);
    world.shared(&bob, &project).await;
    let of = |what: &str| format!("/web/api/admin/people/{}/{what}", bob.id);

    // An open account is neither erased nor emptied.
    for what in ["erase", "withdraw"] {
        assert_eq!(code(&zoe.post(&of(what), json!({})).await), (409, "account_open".to_owned()), "{what}");
    }
    assert_eq!(code(&zoe.get(&of("shared")).await), (409, "account_open".to_owned()));
    assert_eq!(zoe.post(&of("close"), json!({})).await.status, 204);
    for who in [&ada, &cleo, &dan] {
        for what in ["erase", "withdraw"] {
            assert_eq!(code(&who.post(&of(what), json!({})).await), (403, "forbidden".to_owned()), "{what}");
        }
        assert_eq!(code(&who.get(&of("shared")).await), (403, "forbidden".to_owned()));
    }
    for what in ["erase", "withdraw"] {
        let bare = world.send("POST", &of(what), &[("Cookie", &zoe.cookie), ("Origin", ORIGIN)], "").await;
        assert_eq!(code(&bare), (403, "csrf_refused".to_owned()), "{what}");
    }

    assert_eq!(zoe.get(&of("shared")).await.json(), json!({ "meetings": 1, "projects": 1 }));
    for _ in 0..2 {
        assert_eq!(zoe.post(&of("erase"), json!({})).await.status, 204);
    }
    assert_eq!(logged(&world, "person_erased").await, 1);
    assert_eq!(code(&zoe.post(&of("reopen"), json!({})).await), (409, "erased".to_owned()));
    let listed = zoe.get("/web/api/admin/people").await.json();
    let of_bob = listed["people"].as_array().unwrap().iter().find(|p| p["id"] == bob.id.as_str()).unwrap().clone();
    assert_eq!((&of_bob["name"], &of_bob["email"], of_bob["closed"].as_bool()), (&Value::Null, &Value::Null, Some(true)));
    let history = ada.get(&format!("/web/api/projects/{project}/history")).await;
    let log = zoe.get("/web/api/admin/log").await;
    for answer in [&history, &log] {
        assert_eq!(answer.status, 200);
        assert!(!answer.body.contains("Bob") && answer.body.contains("\"name\":null"), "{}", answer.body);
    }

    // A file they download says the words itself.
    let mine = ada.get("/web/api/me/log/export").await;
    assert_eq!(mine.status, 200, "{}", mine.body);
    assert!(!mine.body.contains("Bob") && mine.body.contains("\"name\":\"former member\""), "{}", mine.body);

    assert_eq!(zoe.post(&of("withdraw"), json!({})).await.json(), json!({ "meetings": 1 }));
    assert_eq!(zoe.get(&of("shared")).await.json(), json!({ "meetings": 0, "projects": 0 }));
    // The same person at the provider is still turned away, and is no new person.
    world.who("s-bob", "Robert", &["staff"]);
    let back = world.web_trip("/", &[]).await;
    assert!(back.set_cookie(SESSION).is_none(), "{}", back.body);
    assert_eq!(zoe.get("/web/api/admin/people").await.json()["people"].as_array().unwrap().len(), 5);
}

/// The app that has not asked since the closing was never told of it: its tokens stay dead.
#[tokio::test]
async fn a_reopened_account_gets_no_device_back() {
    let world = world().await;
    let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
    world.who("s-bob", "Bob", &["staff"]);
    let (access, refresh) = world.sign_in().await;
    let bob = world.browser("s-bob", "Bob", &["staff"]).await;
    for action in ["close", "reopen"] {
        assert_eq!(zoe.post(&format!("/web/api/admin/people/{}/{action}", bob.id), json!({})).await.status, 204);
    }
    let bearer = format!("Bearer {access}");
    assert_eq!(world.get("/api/v1/me", &[("Authorization", &bearer)]).await.status, 401);
    world.refresh(&refresh, &[]).await.assert_oauth(400, "invalid_grant");
}

/// An administrator who was closed comes back as a member: the role is the directory's to give, or
/// the operator's.
#[tokio::test]
async fn a_reopened_administrator_is_one_again_only_if_the_directory_says_so() {
    let world = world().await;
    let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
    let yan = world.browser("s-yan", "Yan", &["khairan-admins"]).await;
    let act = |action: &'static str| format!("/web/api/admin/people/{}/{action}", yan.id);
    assert_eq!(zoe.post(&act("close"), json!({})).await.status, 204);
    assert_eq!(yan.post(&act("reopen"), json!({})).await.status, 401);
    assert_eq!(zoe.post(&act("reopen"), json!({})).await.status, 204);
    let listed = zoe.get("/web/api/admin/people").await.json();
    let of_yan = listed["people"].as_array().unwrap().iter().find(|p| p["id"] == yan.id.as_str()).unwrap();
    assert_eq!(of_yan["role"], "member");
    let yan = world.browser("s-yan", "Yan", &["khairan-admins"]).await;
    assert_eq!(yan.get("/web/api/me").await.json()["role"], "admin");
}

/// The name an application gives its computer is shown in a list: the same rule as any name.
#[tokio::test]
async fn a_devices_name_is_cleaned_and_one_with_nothing_left_is_refused() {
    let world = world().await;
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    let exchange = |code: String, name: &'static str| {
        let world = &world;
        async move { world.post("/oauth/token", &changed(exchange_of(&code), "device_name", name), &[]).await }
    };
    let code = world.code().await;
    exchange(code.clone(), "\u{202e}\u{200b}").await.assert_oauth(400, "invalid_request");
    // Refused before the code was looked at: it still opens.
    assert_eq!(exchange(code, "Khairan \u{202e}(Linux)").await.status, 200);
    let browser = world.browser("7f3a", "Léa", &["staff"]).await;
    let listed = browser.get("/web/api/sessions").await.json();
    assert_eq!(listed["devices"][0]["name"], "Khairan (Linux)", "{listed}");
}

/// What Bob shares in the tests of the log: nothing of it is in the log, nor in what reads it.
const SAID: &[u8] = b"made-up minutes about the made-up launch";

impl World {
    /// Who a browser is to the store.
    async fn web_actor(&self, browser: &Browser<'_>) -> Actor {
        let (now, token) = (self.now(), browser.cookie.split_once('=').unwrap().1.to_owned());
        self.data.run(move |store| store.session(now, &token)).await.unwrap()
    }

    /// Shares a meeting into the project, as the app will: there is no upload route yet.
    async fn shared(&self, by: &Browser<'_>, project: &str) -> String {
        self.recorded(by, project, None).await
    }

    /// The same, for a meeting from a minute to another.
    async fn recorded(&self, by: &Browser<'_>, project: &str, minutes: Option<(i64, i64)>) -> String {
        let [started_at, ended_at] = [minutes.map(|m| m.0), minutes.map(|m| m.1)].map(|m| m.map(|m| Time::from_millis(m * 60_000)));
        let (actor, now, project) = (self.web_actor(by).await, self.now(), Id::parse(project).unwrap());
        let shared = self.data.run(move |store| {
            store.transaction(now, |tx| {
                let facts = MeetingFacts {
                    share_id: Id::random()?,
                    exported_at: now,
                    transcript: false,
                    started_at,
                    ended_at,
                    lasted_until: ended_at,
                };
                tx.authorize(&actor, project, Right::Contribute)?.share(&CheckedMeeting::for_tests(facts, SAID.to_vec()))
            })
        });
        shared.await.unwrap().id.to_string()
    }

    /// A long log: `events` changes of one member's role, in one transaction.
    async fn long_log(&self, owner: &Browser<'_>, member: &Browser<'_>, project: &str, events: usize) {
        let (owner, member) = (self.web_actor(owner).await, self.web_actor(member).await.person);
        let (now, project) = (self.now(), Id::parse(project).unwrap());
        let written = self.data.run(move |store| {
            store.transaction(now, |tx| {
                for n in 0..events {
                    tx.authorize(&owner, project, Right::Manage)?
                        .grant(member, if n % 2 == 0 { Role::Reader } else { Role::Contributor })?;
                }
                Ok(())
            })
        });
        written.await.unwrap();
    }
}

impl Browser<'_> {
    /// What the form of the page sends to download the log.
    async fn download(&self, fields: &str, headers: &[(&str, &str)]) -> Answer {
        let mut all = vec![("Cookie", self.cookie.as_str()), ("Content-Type", "application/x-www-form-urlencoded")];
        all.extend_from_slice(headers);
        self.world.send("POST", "/web/api/admin/log/export", &all, fields).await
    }

    fn form(&self) -> String {
        format!("csrf={}&from=&until=", self.csrf)
    }

    /// The actions of a page of the log.
    async fn actions(&self, path: &str) -> Vec<String> {
        let answer = self.get(path).await;
        assert_eq!(answer.status, 200, "{path}: {}", answer.body);
        answer.json()["events"].as_array().unwrap().iter().map(|e| e["action"].as_str().unwrap().to_owned()).collect()
    }
}

/// As a browser says it of a form of these pages, which send no referrer.
const OUR_FORM: [(&str, &str); 2] = [("Origin", "null"), ("Sec-Fetch-Site", "same-origin")];

/// The same form, as the browser that is about to show the answer in place of the pages.
const NAVIGATING: [(&str, &str); 3] = [OUR_FORM[0], OUR_FORM[1], ("Sec-Fetch-Mode", "navigate")];

/// Where a refused form sends its browser back, to read why.
fn sent_back(answer: &Answer) -> &str {
    assert_eq!(answer.status, 303, "{}", answer.body);
    answer.header("location").unwrap()
}

#[tokio::test]
async fn a_download_refused_to_a_browser_sends_it_back_to_the_pages() {
    let world = world().await;
    let (ada, _, _, _, zoe, _) = people(&world).await;

    assert_eq!(zoe.download(&zoe.form(), &NAVIGATING).await.status, 200);
    assert_eq!(sent_back(&zoe.download("csrf=", &NAVIGATING).await), "/admin/log?download=failed");
    assert_eq!(sent_back(&zoe.download(&format!("{}x", zoe.form()), &NAVIGATING).await), "/admin/log?download=failed");
    assert_eq!(sent_back(&ada.download(&ada.form(), &NAVIGATING).await), "/admin/log?download=failed");
    // Only the download is sent back: another request keeps its answer.
    let other = world.send("POST", "/web/api/projects", &[("Cookie", &zoe.cookie), NAVIGATING[1], NAVIGATING[2]], "{}").await;
    assert_eq!(code(&other), (403, "csrf_refused".to_owned()));

    let project = format!("/web/api/projects/{}", zoe.project("Tamarin API").await);
    while zoe.send("PATCH", &project, json!({ "name": "Sifaka" })).await.status == 204 {}
    assert_eq!(sent_back(&zoe.download(&zoe.form(), &NAVIGATING).await), "/admin/log?download=limit");
    assert_eq!(told(&world, "changes").len(), 1);

    assert_eq!(ada.post("/web/api/sign-out", json!({})).await.status, 204);
    assert_eq!(sent_back(&ada.download(&ada.form(), &NAVIGATING).await), "/admin/log?download=signed-out");
}

/// What a chunked body holds, and whether it came to its end.
fn unchunked(mut body: &str) -> (String, bool) {
    let mut whole = String::new();
    while let Some((size, rest)) = body.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size, 16) else { break };
        if size == 0 {
            return (whole, true);
        }
        let Some(chunk) = rest.get(..size) else { break };
        whole.push_str(chunk);
        body = rest.get(size + 2..).unwrap_or_default();
    }
    (whole, false)
}

#[tokio::test]
async fn the_log_is_for_administrators_and_for_an_owner_their_projects() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let theirs = format!("/web/api/projects/{project}/log");

    let owner = ada.get(&theirs).await;
    assert_eq!(owner.status, 200, "{}", owner.body);
    let first = &owner.json()["events"][0];
    assert_eq!(
        (first["action"].as_str(), first["by"]["name"].as_str(), first["person"]["name"].as_str()),
        (Some("role_granted"), Some("Ada"), Some("Cleo"))
    );
    // An owner is told nothing of anybody's computers.
    assert!(first.get("device").is_none() && first.get("target_device").is_none(), "{first}");
    assert!(zoe.get(&theirs).await.json()["events"][0].get("device").is_some());

    assert_eq!(code(&bob.get(&theirs).await), (403, "forbidden".to_owned()));
    assert_eq!(code(&cleo.get(&theirs).await), (403, "forbidden".to_owned()));
    assert_eq!(code(&dan.get(&theirs).await), (404, "not_found".to_owned()));

    let person = json!({ "person": bob.id });
    for who in [&ada, &bob, &dan] {
        for path in ["/web/api/admin/log", "/web/api/admin/log/verification"] {
            assert_eq!(code(&who.get(path).await), (403, "forbidden".to_owned()), "{path}");
        }
        assert_eq!(who.post("/web/api/admin/log/person", person.clone()).await.status, 403);
        assert_eq!(who.post("/web/api/admin/log/verification", json!({})).await.status, 403);
        assert_eq!(who.download(&who.form(), &OUR_FORM).await.status, 403);
    }
    // What was refused wrote nothing.
    let of_the_log = zoe.actions("/web/api/admin/log?kind=log").await;
    assert!(of_the_log.is_empty(), "{of_the_log:?}");
    assert_eq!(world.get("/web/api/admin/log", &[]).await.status, 401);
}

#[tokio::test]
async fn what_an_administrator_reads_in_the_log_opens_nothing() {
    let world = world().await;
    let (_, bob, _, _, zoe, project) = people(&world).await;
    let entry = world.shared(&bob, &project).await;

    let shared = zoe.get("/web/api/admin/log?kind=sharing").await;
    let meeting = &shared.json()["events"][0]["meeting"];
    assert_eq!((meeting["id"].as_str(), meeting["shared_by"]["name"].as_str()), (Some(entry.as_str()), Some("Bob")));
    assert!(!shared.body.contains("launch"), "{}", shared.body);
    assert_eq!(zoe.actions(&format!("/web/api/admin/log?meeting={entry}")).await, ["meeting_shared"]);

    // The app's door, with a token of the same administrator. Its layer reads the real time, not the
    // world's: the token is made at it.
    let issuer = world.fake.issuer.clone();
    let signed_in = world.data.run(move |store| {
        let who = SignIn {
            issuer: &issuer,
            subject: "s-zoe",
            name: "Zoe",
            email: None,
            device_name: "Khairan (Linux)",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        store.sign_in(Time::now(), &who, Duration::from_secs(3600))
    });
    let token = signed_in.await.unwrap().1.access_token;
    assert!(zoe.get("/web/api/me").await.body.contains("\"admin\""));
    let actor = world.data.run({
        let token = token.clone();
        move |store| store.authenticate(Time::now(), &token)
    });
    assert_eq!(actor.await.unwrap().person.to_string(), zoe.id);
    let bearer = format!("Bearer {token}");
    for (method, path) in [
        ("GET", format!("/api/v1/meetings/{entry}/file")),
        ("HEAD", format!("/api/v1/meetings/{entry}/file")),
        ("DELETE", format!("/api/v1/meetings/{entry}")),
    ] {
        let answer = world.send(method, &path, &[("Authorization", &bearer)], "").await;
        assert_eq!(answer.status, 404, "{method} {path}");
    }
    // The browser's door has no way to a file or to a meeting.
    for path in
        [format!("/web/api/meetings/{entry}"), format!("/web/api/meetings/{entry}/file"), format!("/web/api/admin/meetings/{entry}/file")]
    {
        assert_eq!(zoe.get(&path).await.status, 404, "{path}");
    }
}

#[tokio::test]
async fn the_words_of_a_request_of_the_log_are_checked() {
    let world = world().await;
    let (ada, bob, _, _, zoe, project) = people(&world).await;
    for query in
        ["kind=everything", "from=-1", "until=2026-12-27", "before=1", "before=1.x", "project=1", "meeting=..", "kind=log&kind=log"]
    {
        let answer = zoe.get(&format!("/web/api/admin/log?{query}")).await;
        assert!(matches!(answer.status, 400 | 404), "{query}: {}", answer.status);
    }
    for body in [json!({}), json!({ "person": 1 }), json!([bob.id]), json!({ "person": bob.id, "from": 5 })] {
        assert_eq!(zoe.post("/web/api/admin/log/person", body).await.status, 400);
    }
    let nobody = json!({ "person": "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21" });
    assert_eq!(zoe.post("/web/api/admin/log/person", nobody).await.status, 404);

    // Fifty at a time, and the rest after.
    world.long_log(&ada, &bob, &project, 60).await;
    let path = format!("/web/api/admin/log?project={project}&kind=projects");
    let first = zoe.get(&path).await.json();
    assert_eq!(first["events"].as_array().unwrap().len(), 50);
    let rest = zoe.actions(&format!("{path}&before={}", first["next"].as_str().unwrap())).await;
    assert_eq!(rest.len(), 60 + 3 - 50);

    // One person's: every page of it asked is written.
    for _ in 0..2 {
        let found = zoe.post("/web/api/admin/log/person", json!({ "person": bob.id, "kind": "sign_ins" })).await;
        assert_eq!(found.status, 200, "{}", found.body);
        assert_eq!(found.json()["events"][0]["action"].as_str(), Some("signed_in"));
    }
    assert_eq!(zoe.actions("/web/api/admin/log?kind=log").await, ["person_looked_up", "person_looked_up"]);
}

#[tokio::test]
async fn only_a_form_of_these_pages_starts_a_download() {
    let world = world().await;
    let (_, _, _, _, zoe, _) = people(&world).await;
    let form = zoe.form();
    // A link cannot: it is a GET.
    assert_eq!(zoe.get("/web/api/admin/log/export").await.status, 405);
    let token = |token: &str| format!("csrf={token}");
    for (fields, headers) in [
        (token(""), &OUR_FORM[..]),
        (token(&"0".repeat(64)), &OUR_FORM[..]),
        (String::new(), &OUR_FORM[..]),
        // Another site's form, even with the token.
        (form.clone(), &[("Sec-Fetch-Site", "cross-site"), ("Origin", ORIGIN)][..]),
        (form.clone(), &[("Sec-Fetch-Site", "same-site")][..]),
        (form.clone(), &[("Origin", "null")][..]),
        (form.clone(), &[("Origin", "https://elsewhere.example")][..]),
        (form.clone(), &[("Sec-Fetch-Site", "same-origin"), ("Origin", "https://elsewhere.example")][..]),
        (form.clone(), &[][..]),
    ] {
        assert_eq!(code(&zoe.download(&fields, headers).await), (403, "csrf_refused".to_owned()), "{headers:?}");
    }
    // The token in a form's field opens no other change.
    let other = world
        .send(
            "POST",
            "/web/api/projects",
            &[("Cookie", &zoe.cookie), ("Content-Type", "application/x-www-form-urlencoded"), ("Sec-Fetch-Site", "same-origin")],
            &form,
        )
        .await;
    assert_eq!(code(&other), (403, "csrf_refused".to_owned()));
    assert_eq!(zoe.download(&format!("{form}x"), &OUR_FORM).await.status, 400);
    assert!(zoe.actions("/web/api/admin/log?kind=log").await.is_empty());

    for headers in [&OUR_FORM[..], &[("Origin", ORIGIN)][..]] {
        let answer = zoe.download(&form, headers).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        assert_eq!(answer.header("content-type"), Some("application/x-ndjson"));
        assert_eq!(answer.header("content-disposition"), Some("attachment; filename=\"khairan-audit.jsonl\""));
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        let (lines, whole) = unchunked(&answer.body);
        assert!(whole && lines.lines().last().unwrap().contains("\"audit_exported\""), "{lines}");
        assert!(!lines.contains("Ada"), "{lines}");
    }
    assert_eq!(zoe.actions("/web/api/admin/log?kind=log").await, ["audit_exported", "audit_exported"]);
}

/// A download whose client takes nothing: the request is sent and nothing is read.
async fn unread_download(world: &World, admin: &Browser<'_>) -> TcpStream {
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let mut stream = socket.connect(world.address).await.unwrap();
    let form = admin.form();
    let request = format!(
        "POST /web/api/admin/log/export HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\nCookie: {}\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{form}",
        admin.cookie,
        form.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut first = [0; 15];
    stream.read_exact(&mut first).await.unwrap();
    assert_eq!(&first, b"HTTP/1.1 200 OK");
    stream
}

#[tokio::test]
async fn a_download_that_waits_holds_up_nobody_and_one_that_is_cut_shows_it() {
    let world = world().await;
    let (ada, bob, _, _, zoe, project) = people(&world).await;
    // More than the buffers between the two hold, so that the server has not read it all.
    world.long_log(&ada, &bob, &project, 12_000).await;
    let mut slow = unread_download(&world, &zoe).await;
    let _other = unread_download(&world, &zoe).await;

    let started = std::time::Instant::now();
    assert_eq!(zoe.get("/web/api/me").await.status, 200);
    ada.project("Comité produit").await;
    assert_eq!(zoe.post("/web/api/admin/log/verification", json!({})).await.status, 200);
    assert!(started.elapsed().as_secs() < 5);
    // Somebody without the role is told so, not that downloads are running.
    assert_eq!(code(&ada.download(&ada.form(), &OUR_FORM).await), (403, "forbidden".to_owned()));
    // No third one, and it leaves no trace of a download.
    assert!(retry_after(&zoe.download(&zoe.form(), &OUR_FORM).await) <= 60);
    assert_eq!(sent_back(&zoe.download(&zoe.form(), &NAVIGATING).await), "/admin/log?download=busy");
    assert_eq!(told(&world, "audit_download").len(), 1);
    assert_eq!(zoe.actions("/web/api/admin/log?kind=log").await, ["audit_exported", "audit_exported"]);

    // Retention passes what was not sent yet: the download ends, and not as a whole one does.
    let later = Time::from_millis(world.now().millis() + 500 * 24 * 3600 * 1000);
    world.data.run(move |store| store.prune_audit(later, Duration::from_secs(24 * 3600))).await.unwrap();
    let mut rest = Vec::new();
    let _ = slow.read_to_end(&mut rest).await;
    let rest = String::from_utf8_lossy(&rest);
    let (_, body) = rest.split_once("\r\n\r\n").unwrap();
    let (lines, whole) = unchunked(body);
    assert!(!whole, "a cut download ended as a whole one");
    assert!(!lines.lines().last().unwrap().contains("\"audit_exported\""));
}

/// The names of an object's members, in order.
fn keys(of: &Value) -> Vec<&str> {
    of.as_object().unwrap().keys().map(String::as_str).collect()
}

/// What an event of one's own part holds: no computer, and nothing that counts.
const OWN_EVENT: [&str; 18] = [
    "action",
    "at",
    "backup_at",
    "by",
    "by_administrator",
    "deleted_up_to",
    "ends_at",
    "group",
    "interface",
    "meeting",
    "other_meeting",
    "person",
    "policy",
    "policy_now",
    "policy_was",
    "project",
    "role",
    "source",
];

/// Every answer of « Ma trace » has these members and no other (#125): a count, a title or somebody
/// who did not receive a meeting could not come in unseen.
#[tokio::test]
async fn what_one_is_told_of_oneself_holds_these_members_and_no_other() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let entry = world.shared(&bob, &project).await;
    let received = format!("/web/api/me/meetings/{entry}/log");

    let mine = bob.get("/web/api/me/log").await;
    assert_eq!(mine.status, 200, "{}", mine.body);
    let mine = mine.json();
    assert_eq!(keys(&mine), ["events", "next"]);
    for event in mine["events"].as_array().unwrap() {
        assert_eq!(keys(event), OWN_EVENT);
    }

    let shared = bob.get("/web/api/me/meetings").await;
    let shared = shared.json();
    assert_eq!(keys(&shared), ["meetings", "next"]);
    let meeting = &shared["meetings"][0];
    assert_eq!(keys(meeting), ["ended_at", "id", "project", "sent_at", "started_at"]);
    assert_eq!(keys(&meeting["project"]), ["id", "name"]);
    assert_eq!((meeting["id"].as_str(), meeting["project"]["name"].as_str()), (Some(entry.as_str()), Some("Tamarin API")));

    let to = bob.get(&received).await;
    assert_eq!(to.status, 200, "{}", to.body);
    assert_eq!(keys(&to.json()), ["events", "next"]);
    let first = &to.json()["events"][0];
    assert_eq!(keys(first), OWN_EVENT);
    assert_eq!(keys(&first["meeting"]), ["id", "shared_by"]);

    // Somebody else's meeting and one that does not exist are one answer, whoever asks.
    let none = bob.get("/web/api/me/meetings/6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21/log").await;
    assert_eq!(code(&none), (404, "not_found".to_owned()));
    for who in [&ada, &cleo, &dan, &zoe] {
        let refused = who.get(&received).await;
        assert_eq!((refused.status, &refused.body), (none.status, &none.body));
        assert_eq!(who.get("/web/api/me/meetings").await.json(), json!({ "meetings": [], "next": null }));
    }
    for query in ["before=1", "before=1.x", "before=a.1.b", "before=1.2&before=1.2"] {
        for path in ["/web/api/me/log", "/web/api/me/meetings", &received] {
            assert_eq!(bob.get(&format!("{path}?{query}")).await.status, 400, "{path}?{query}");
        }
    }
    for path in ["/web/api/me/log", "/web/api/me/log/export", "/web/api/me/meetings", &received] {
        assert_eq!(world.get(path, &[]).await.status, 401, "{path}");
    }
}

/// As a browser asks for what the form of « Mon compte » sends.
const OWN_FORM: [(&str, &str); 2] = [("Sec-Fetch-Site", "same-origin"), ("Sec-Fetch-Mode", "navigate")];

impl Browser<'_> {
    async fn download_own(&self, headers: &[(&str, &str)]) -> Answer {
        let mut all = vec![("Cookie", self.cookie.as_str())];
        all.extend_from_slice(headers);
        self.world.send("GET", "/web/api/me/log/export", &all, "").await
    }
}

#[tokio::test]
async fn one_downloads_ones_own_part_as_lines() {
    let world = world().await;
    let (ada, bob, _, _, zoe, project) = people(&world).await;
    world.shared(&bob, &project).await;

    let answer = bob.download_own(&OWN_FORM).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.header("content-type"), Some("application/x-ndjson"));
    assert_eq!(answer.header("content-disposition"), Some("attachment; filename=\"khairan-my-log.jsonl\""));
    assert_eq!(answer.header("cache-control"), Some("no-store"));
    let (lines, whole) = unchunked(&answer.body);
    assert!(whole, "{lines}");
    let lines: Vec<Value> = lines.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    for line in &lines {
        // Neither `prev` nor `hash`, which say nothing without the lines between.
        assert_eq!(keys(line), OWN_EVENT);
    }
    assert_eq!(Value::Array(lines), bob.get("/web/api/me/log").await.json()["events"]);

    // Another site's page starts none, and the download wrote nothing.
    for site in ["cross-site", "same-site"] {
        assert_eq!(code(&bob.download_own(&[("Sec-Fetch-Site", site)]).await), (403, "csrf_refused".to_owned()));
    }
    assert_eq!(sent_back(&bob.download_own(&[("Sec-Fetch-Site", "cross-site"), OWN_FORM[1]]).await), "/account?download=failed");
    assert!(zoe.actions("/web/api/admin/log?kind=log").await.is_empty());

    assert_eq!(ada.post("/web/api/sign-out", json!({})).await.status, 204);
    assert_eq!(sent_back(&ada.download_own(&OWN_FORM).await), "/account?download=signed-out");
}

/// A download of one's own part whose client takes nothing.
async fn unread_own_download(world: &World, who: &Browser<'_>) -> TcpStream {
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let mut stream = socket.connect(world.address).await.unwrap();
    let request = format!(
        "GET /web/api/me/log/export HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\nCookie: {}\r\n\r\n",
        who.cookie
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut first = [0; 15];
    stream.read_exact(&mut first).await.unwrap();
    assert_eq!(&first, b"HTTP/1.1 200 OK");
    stream
}

#[tokio::test]
async fn one_persons_download_does_not_take_the_administrators_place() {
    let world = world().await;
    let (ada, bob, _, _, zoe, project) = people(&world).await;
    // More than the buffers between the two hold.
    world.long_log(&ada, &bob, &project, 12_000).await;
    let _held = unread_own_download(&world, &bob).await;

    // One a person.
    assert!(retry_after(&bob.download_own(&[]).await) <= 60);
    assert_eq!(sent_back(&bob.download_own(&OWN_FORM).await), "/account?download=busy");
    assert_eq!(told(&world, "own_download").len(), 1);
    // Another person's, and the administrator's both, still start.
    let _other = unread_own_download(&world, &ada).await;
    let _first = unread_download(&world, &zoe).await;
    let _second = unread_download(&world, &zoe).await;
}

fn told(world: &World, limit: &str) -> Vec<String> {
    let said = format!(r#""event":"limit_reached","limit":"{limit}""#);
    world.lines.lock().unwrap().iter().filter(|line| line.contains(&said)).cloned().collect()
}

fn retry_after(answer: &Answer) -> u64 {
    assert_eq!(code(answer), (429, "rate_limited".to_owned()), "{}", answer.body);
    answer.header("retry-after").unwrap().parse().unwrap()
}

#[tokio::test]
async fn a_person_makes_so_many_changes_a_minute() {
    let world = world().await;
    let ada = world.browser("s-ada", "Ada", &["staff"]).await;
    let bob = world.browser("s-bob", "Bob", &["staff"]).await;
    let project = format!("/web/api/projects/{}", ada.project("Tamarin API").await);
    // The creation was the first.
    for n in 1..120 {
        assert_eq!(ada.send("PATCH", &project, json!({ "name": format!("Tamarin {n}") })).await.status, 204, "{n}");
    }
    for _ in 0..3 {
        assert!(retry_after(&ada.send("PATCH", &project, json!({ "name": "Sifaka" })).await) <= 60);
    }
    let said = told(&world, "changes");
    assert!(said.len() == 1 && said[0].contains(&format!(r#""person":"{}""#, ada.id)), "{said:?}");
    // Reading is not a change, and somebody else is not held back.
    assert_eq!(ada.get(&project).await.status, 200);
    bob.project("Sifaka").await;
    world.pass(60);
    assert_eq!(ada.send("PATCH", &project, json!({ "name": "Sifaka" })).await.status, 204);
}

#[tokio::test]
async fn a_person_creates_so_many_projects_a_day() {
    let world = world().await;
    let ada = world.browser("s-ada", "Ada", &["staff"]).await;
    for n in 0..50 {
        ada.project(&format!("Projet {n}")).await;
    }
    let limited = ada.post("/web/api/projects", json!({ "name": "Encore" })).await;
    assert!(retry_after(&limited) > 3600);
    assert_eq!(told(&world, "projects_created").len(), 1);
    world.pass(24 * 3600);
    let ada = world.browser("s-ada", "Ada", &["staff"]).await;
    ada.project("Encore").await;
}

/// Past the limit of the searches, the log says so once.
#[tokio::test]
async fn a_limit_reached_is_said_once_in_the_log() {
    let world = world().await;
    let (ada, .., project) = people(&world).await;
    for _ in 0..35 {
        ada.get(&format!("/web/api/people?project={project}&q=bob")).await;
    }
    assert_eq!(told(&world, "people_search").len(), 1);
}

#[tokio::test]
async fn a_download_of_the_log_counts_as_a_change_of_the_person() {
    let world = world().await;
    let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
    let project = format!("/web/api/projects/{}", zoe.project("Tamarin API").await);
    for n in 1..119 {
        assert_eq!(zoe.send("PATCH", &project, json!({ "name": format!("Tamarin {n}") })).await.status, 204, "{n}");
    }
    assert_eq!(zoe.download(&zoe.form(), &OUR_FORM).await.status, 200);
    retry_after(&zoe.send("PATCH", &project, json!({ "name": "Sifaka" })).await);
    retry_after(&zoe.download(&zoe.form(), &OUR_FORM).await);
}

/// The build date comes with the binary, never from the clock: how old it is needs no outbound
/// call (#97).
#[tokio::test]
async fn an_administrator_sees_the_version_and_whether_it_is_older_than_was_set() {
    let server = |days| async move {
        let access = match days {
            Some(days) => format!("admin_group = \"khairan-admins\"\n[version]\nold_after_days = {days}").leak(),
            None => "admin_group = \"khairan-admins\"",
        };
        world_with(Setup { access, ..USUAL }).await
    };
    for (days, years_later, old) in [(Some(180), 0, false), (Some(180), 10, true), (None, 10, false)] {
        let world = server(days).await;
        // The provider of the tests lives at `NOW`, after every build.
        world.pass(years_later * 365 * 24 * 3600);
        let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
        let shown = zoe.get("/web/api/admin/server").await;
        assert_eq!(shown.status, 200, "{}", shown.body);
        let shown = shown.json();
        assert_eq!(shown["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(shown["built_at"], khairan_server::version::built_at().unwrap().rfc3339());
        assert_eq!(shown["old_after_days"], serde_json::json!(days));
        if years_later > 0 {
            assert_eq!(shown["older_than_set"], old, "{days:?}");
        }
    }
    let world = world().await;
    let ada = world.browser("s-ada", "Ada", &["staff"]).await;
    assert_ne!(ada.get("/web/api/admin/server").await.status, 200);
}

#[tokio::test]
async fn the_notice_is_shown_to_a_person_until_they_say_they_read_it() {
    let world = world().await;
    let ada = world.browser("s-ada", "Ada", &[]).await;
    let bob = world.browser("s-bob", "Bob", &[]).await;
    let read = |answer: &Answer| answer.json()["notice_read"].as_bool();
    assert_eq!(read(&ada.get("/web/api/me").await), Some(false));
    for _ in 0..2 {
        assert_eq!(ada.post("/web/api/me/notice", json!({})).await.status, 204);
    }
    // For the person, whichever browser they read it in; for nobody else.
    let elsewhere = world.browser("s-ada", "Ada", &[]).await;
    assert_eq!(read(&elsewhere.get("/web/api/me").await), Some(true));
    assert_eq!(read(&bob.get("/web/api/me").await), Some(false));
}

/// The group an administrator chose, by its value and the name people read.
async fn chosen(zoe: &Browser<'_>, value: &str, name: &str) -> String {
    let made = zoe.post("/web/api/admin/groups", json!({ "value": value, "name": name })).await;
    assert_eq!(made.status, 201, "{}", made.body);
    made.json()["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn an_owner_gives_a_chosen_group_a_role_and_its_members_read() {
    let world = world_with(Setup { access: ADMINS, ..USUAL }).await;
    let (ada, bob, _, _, zoe, project) = people(&world).await;
    let engineers = chosen(&zoe, "orbis-engineers", "Engineers").await;
    assert_eq!(code(&ada.post("/web/api/admin/groups", json!({ "value": "x", "name": "X" })).await), (403, "forbidden".to_owned()));
    assert_eq!(code(&zoe.post("/web/api/admin/groups", json!({ "value": "orbis-engineers", "name": "Twice" })).await).0, 409);

    let pickable = ada.get(&format!("/web/api/projects/{project}/groups")).await;
    assert_eq!(pickable.json()["groups"], json!([{ "id": engineers, "name": "Engineers" }]), "{}", pickable.body);
    assert_eq!(bob.get(&format!("/web/api/projects/{project}/groups")).await.status, 403);

    let at = format!("/web/api/projects/{project}/groups/{engineers}");
    assert_eq!(bob.send("PUT", &at, json!({ "role": "reader" })).await.status, 403);
    assert_eq!(ada.send("PUT", &at, json!({ "role": "reader" })).await.status, 204);
    let eve = world.browser("s-eve", "Eve", &["staff", "orbis-engineers", "orbis-unchosen"]).await;
    let seen = eve.get(&format!("/web/api/projects/{project}")).await;
    assert_eq!(seen.status, 200, "{}", seen.body);
    let seen = seen.json();
    assert_eq!(seen["role"], "reader");
    assert_eq!((&seen["groups"][0]["name"], &seen["groups"][0]["role"]), (&json!("Engineers"), &json!("reader")));
    let listed = seen["members"].as_array().unwrap().iter().find(|m| m["name"] == "Eve").unwrap();
    assert_eq!((&listed["own_role"], &listed["through"]), (&Value::Null, &json!([engineers])), "{listed}");
    assert_eq!(code(&eve.delete(&format!("/web/api/projects/{project}/members/{}", eve.id)).await), (409, "through_group".to_owned()));

    let history = ada.get(&format!("/web/api/projects/{project}/history")).await.json();
    let gave = history["events"].as_array().unwrap().iter().find(|e| e["action"] == "group_role_granted").unwrap();
    assert_eq!(gave["group"]["name"], "Engineers", "{gave}");

    let groups = zoe.get("/web/api/admin/groups").await.json();
    assert_eq!(groups["groups"], json!([{ "id": engineers, "value": "orbis-engineers", "name": "Engineers", "known": 1, "projects": 1 }]));
    let renamed = zoe.send("PATCH", &format!("/web/api/admin/groups/{engineers}"), json!({ "name": "Developers" })).await;
    assert_eq!(renamed.status, 204, "{}", renamed.body);
    assert_eq!(zoe.delete(&format!("/web/api/admin/groups/{engineers}")).await.status, 204);
    assert_eq!(eve.get(&format!("/web/api/projects/{project}")).await.status, 404);
}

/// The app's sign-in keeps the chosen groups only, and one without the group takes the role away.
#[tokio::test]
async fn a_sign_in_of_the_app_follows_the_chosen_groups() {
    let world = world_with(Setup { access: ADMINS, ..USUAL }).await;
    let (ada, _, _, _, zoe, project) = people(&world).await;
    let engineers = chosen(&zoe, "orbis-engineers", "Engineers").await;
    let at = format!("/web/api/projects/{project}/groups/{engineers}");
    assert_eq!(ada.send("PUT", &at, json!({ "role": "contributor" })).await.status, 204);

    for (groups, known, roles) in
        [(&["orbis-engineers", "orbis-unchosen"][..], vec!["Engineers"], vec![Role::Contributor]), (&[], vec![], vec![])]
    {
        world.who("s-eve", "Eve", groups);
        let (access, _) = world.sign_in().await;
        let (me, now) = (world.actor(&access).await.unwrap(), world.now());
        let (names, mine) = world
            .data
            .run(move |store| {
                store.transaction(now, |tx| {
                    let names: Vec<String> = tx.my_groups(&me)?.into_iter().map(|g| g.name.unwrap()).collect();
                    let mine = tx.member_projects(&me)?.iter().map(|p| p.info().map(|i| i.role)).collect::<Result<Vec<_>, _>>()?;
                    Ok((names, mine))
                })
            })
            .await
            .unwrap();
        assert_eq!((names, mine), (known.iter().map(|g| (*g).to_owned()).collect(), roles));
    }
}

#[tokio::test]
async fn a_role_with_an_end_is_given_said_and_gone_from_every_page_once_it_passed() {
    let world = world().await;
    let (ada, _bob, cleo, _dan, zoe, project) = people(&world).await;
    let members = format!("/web/api/projects/{project}/members");
    let end = world.now().millis() + 60_000;
    let give = |role: &str, ends: String| {
        let (path, body) = (format!("{members}/{}", cleo.id), json!({ "role": role, "ends_at": ends }));
        let ada = &ada;
        async move { ada.send("PUT", &path, body).await }
    };
    for (role, ends) in [("owner", end.to_string()), ("reader", "1".to_owned()), ("reader", "soon".to_owned())] {
        assert_eq!(code(&give(role, ends.clone()).await), (400, "invalid_request".to_owned()), "{role} {ends}");
    }
    assert_eq!(give("reader", end.to_string()).await.status, 204);

    let ends_at = |v: &Value| v["ends_at"].as_str().map(str::to_owned);
    let page = ada.get(&format!("/web/api/projects/{project}")).await.json();
    let of_cleo = page["members"].as_array().unwrap().iter().find(|m| m["name"] == "Cleo").unwrap().clone();
    let said = ends_at(&of_cleo).expect("no end on the members");
    assert_eq!(ends_at(&cleo.get("/web/api/projects").await.json()["projects"][0]), Some(said.clone()));
    let history = ada.get(&format!("/web/api/projects/{project}/history")).await.json();
    assert_eq!((history["events"][0]["action"].as_str(), ends_at(&history["events"][0])), (Some("role_end_changed"), Some(said.clone())));

    world.pass(59);
    assert_eq!(cleo.get(&format!("/web/api/projects/{project}")).await.status, 200);
    world.pass(1);
    assert_eq!(cleo.get(&format!("/web/api/projects/{project}")).await.status, 404);
    assert_eq!(cleo.get("/web/api/projects").await.json()["projects"], json!([]));
    assert_eq!(ada.members(&project).await, pairs(&[("Ada", "owner"), ("Bob", "contributor")]));
    let history = ada.get(&format!("/web/api/projects/{project}/history")).await.json();
    let ended = &history["events"][0];
    assert_eq!((ended["action"].as_str(), ended["by"].is_null(), ends_at(ended)), (Some("role_ended"), true, Some(said.clone())));
    let projects = zoe.get("/web/api/admin/projects").await.json();
    assert_eq!(projects["projects"][0]["members"], 2);
    let log = zoe.get("/web/api/admin/log?kind=projects").await.json();
    assert_eq!((log["events"][0]["action"].as_str(), ends_at(&log["events"][0])), (Some("role_ended"), Some(said)));
}

#[tokio::test(flavor = "multi_thread")]
async fn why_somebody_reads_is_said_to_who_may_ask_and_holds_nothing_of_a_meeting() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let why = format!("/web/api/projects/{project}/members/{}/why", cleo.id);
    let theirs = format!("/web/api/admin/people/{}/access", cleo.id);

    for asks in [&ada, &zoe] {
        let answer = asks.get(&why).await;
        assert_eq!(answer.status, 200);
        let reasons = answer.json()["reasons"].clone();
        assert_eq!(reasons.as_array().unwrap().len(), 1);
        assert_eq!(
            (reasons[0]["role"].as_str(), reasons[0]["by"]["name"].as_str(), reasons[0]["by_administrator"].as_bool()),
            (Some("reader"), Some("Ada"), Some(false))
        );
        assert!(reasons[0]["group"].is_null() && reasons[0]["ends_at"].is_null() && reasons[0]["at"].is_string());
    }
    // A plain member sees roles, not the reasons of others, nor by this door their own.
    for (asks, status, reason) in [(&bob, 403, "forbidden"), (&cleo, 403, "forbidden"), (&dan, 404, "not_found")] {
        assert_eq!(code(&asks.get(&why).await), (status, reason.to_owned()));
    }
    let nobody = format!("/web/api/projects/{project}/members/{}/why", dan.id);
    assert_eq!(code(&ada.get(&nobody).await), (404, "not_found".to_owned()));

    for asks in [&ada, &cleo, &dan] {
        assert_eq!(code(&asks.get(&theirs).await), (403, "forbidden".to_owned()));
    }
    let listed = zoe.get(&theirs).await.json();
    let mine = cleo.get("/web/api/me/access").await.json();
    assert_eq!(listed, mine);
    assert_eq!((mine["closed"].as_bool(), mine["more"].as_bool()), (Some(false), Some(false)));
    assert!(mine["groups_at"].is_string());
    assert_eq!(mine["groups_chosen"], false);
    // Names, roles, groups and dates: an administrator who is not a member learns nothing else.
    let mut keys: Vec<&String> = mine["projects"][0].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["archived", "id", "name", "reasons", "role"]);
    assert_eq!(dan.get("/web/api/me/access").await.json()["projects"], json!([]));
}

#[tokio::test]
async fn an_administrator_reads_the_rules_the_server_runs_with_and_nothing_else() {
    // A group's name, a secret's file, a retention and a comment: none of them may be in the answer.
    let access = "admin_group = \"khairan-admins\"\nallowed_groups = [\"khairan-admins\", \"staff\"]\n\
                  project_creators = [\"leads\"]\nsign_in_days = 3\n\n[audit_log]\nretention_days = 90\n\n\
                  [version]\nold_after_days = 120";
    let team_settings = "# a note of the operator\n[team]\nname = \"Orbis\"\n[privacy]\naudio_retention_days = 7\n";
    let world = world_with(Setup { access, team_settings: Some(team_settings), ..USUAL }).await;
    let admin = world.browser("zoe", "Zoe", &["khairan-admins"]).await;
    let member = world.browser("ada", "Ada", &["staff"]).await;
    let logged = world.data.run(|store| {
        let mut out = Vec::new();
        store.export_audit(&mut out)?;
        Ok(out.len())
    });
    let logged = logged.await.unwrap();

    assert_eq!(code(&member.get("/web/api/admin/rules").await), (403, "forbidden".to_owned()));
    let answer = admin.get("/web/api/admin/rules").await;
    assert_eq!(answer.status, 200);
    assert_eq!(
        answer.json(),
        json!({
            "transcripts_allowed": true,
            "project_creators": "some_groups",
            "allowed_groups": "some_groups",
            "admin_group": "one_group",
            "sign_in_days": 3,
            "audit_retention_days": 90,
            "min_sync_interval_s": 1800,
            "max_file_bytes": 33_554_432,
            "max_project_bytes": null,
            "max_person_bytes": null,
            "max_server_bytes": null,
            "old_after_days": 120,
            "team_settings": { "text": "steno_format = 1\n\n[privacy]\n\n[team]\nname = \"Orbis\"\n", "left_out": ["privacy.audio_retention_days"] },
        })
    );
    for hidden in ["staff", "leads", "khairan-admins", "a note of the operator", "audio_retention_days = ", "/", "-----BEGIN"] {
        assert!(!answer.body.contains(hidden), "{hidden} in {}", answer.body);
    }
    // Reading the rules is no event.
    let after = world.data.run(|store| {
        let mut out = Vec::new();
        store.export_audit(&mut out)?;
        Ok(out.len())
    });
    assert_eq!(after.await.unwrap(), logged);
}

#[tokio::test]
async fn a_server_with_the_usual_rules_says_them_and_that_it_hands_out_no_settings() {
    let world = world().await;
    let admin = world.browser("zoe", "Zoe", &["khairan-admins"]).await;
    let rules = admin.get("/web/api/admin/rules").await.json();
    assert_eq!(
        (&rules["project_creators"], &rules["allowed_groups"], &rules["old_after_days"], &rules["team_settings"]),
        (&json!("everyone"), &json!("everyone"), &Value::Null, &Value::Null)
    );
}

fn stored_files(world: &World) -> usize {
    std::fs::read_dir(world.folder().join("data").join("files")).unwrap().count()
}

/// The entries the app of the person with this access token is told to have.
async fn listed_to_the_app(world: &World, bearer: &str) -> Vec<String> {
    // Once a minute for a device.
    world.pass(61);
    let manifest = world.get("/api/v1/sync", &[("Authorization", bearer)]).await;
    assert_eq!(manifest.status, 200, "{}", manifest.body);
    let projects = manifest.json()["projects"].as_array().unwrap().clone();
    let meetings = projects.iter().flat_map(|p| p["meetings"].as_array().unwrap().clone());
    meetings.map(|m| m["id"].as_str().unwrap().to_owned()).collect()
}

fn own_entry(entry: &str) -> String {
    format!("/web/api/me/meetings/{entry}")
}

#[tokio::test]
async fn one_withdraws_from_the_pages_what_one_shared_and_those_who_received_it_lose_it() {
    let world = world().await;
    // The app's API reads the system's clock: its tokens must be good by it.
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    let (ada, bob, cleo, _, _, project) = people(&world).await;
    let entry = world.shared(&bob, &project).await;
    world.who("s-cleo", "Cleo", &["staff"]);
    let (access, _) = world.sign_in().await;
    let bearer = format!("Bearer {access}");
    let subscription = format!("/api/v1/subscriptions/{project}");
    assert_eq!(world.send("PUT", &subscription, &[("Authorization", &bearer)], "").await.status, 204);
    assert_eq!(listed_to_the_app(&world, &bearer).await, std::slice::from_ref(&entry));
    let file = world.get(&format!("/api/v1/meetings/{entry}/file"), &[("Authorization", &bearer)]).await;
    assert_eq!(file.status, 200, "{}", file.body);
    assert_eq!(stored_files(&world), 1);

    // As a reader, and of an archived project: what one may no longer add to, one may still leave.
    assert_eq!(ada.give(&project, &bob, "reader").await.status, 204);
    assert_eq!(ada.post(&format!("/web/api/projects/{project}/archive"), json!({})).await.status, 204);
    let one = bob.get(&own_entry(&entry)).await;
    assert_eq!(one.status, 200, "{}", one.body);
    assert_eq!(keys(&one.json()), ["ended_at", "id", "project", "sent_at", "started_at"]);
    assert_eq!(one.json()["project"]["name"], "Tamarin API");

    let done = bob.delete(&own_entry(&entry)).await;
    assert_eq!(done.status, 204, "{}", done.body);
    assert_eq!(code(&bob.get(&own_entry(&entry)).await), (404, "not_found".to_owned()));
    assert_eq!(bob.get("/web/api/me/meetings").await.json()["meetings"], json!([]));
    assert_eq!(stored_files(&world), 0);
    assert!(listed_to_the_app(&world, &bearer).await.is_empty());
    assert_eq!(logged(&world, "meeting_withdrawn").await, 1);
    assert_eq!(logged(&world, "meeting_removed").await, 0);
    let log = cleo.get("/web/api/me/log").await.json();
    assert!(log["events"].as_array().unwrap().iter().any(|e| e["action"] == "file_fetched"));
    let told = bob.get(&format!("{}/log", own_entry(&entry))).await.json();
    let event = &told["events"][0];
    assert_eq!((event["action"].as_str(), event["interface"].as_str()), (Some("meeting_withdrawn"), Some("web")), "{told}");

    // Twice in a row.
    assert_eq!(code(&bob.delete(&own_entry(&entry)).await), (404, "not_found".to_owned()));
    assert_eq!(logged(&world, "meeting_withdrawn").await, 1);
}

#[tokio::test]
async fn the_pages_withdraw_nothing_that_somebody_else_shared() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let entry = world.shared(&bob, &project).await;
    let nothing = ada.delete("/web/api/me/meetings/6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21").await;
    assert_eq!(code(&nothing), (404, "not_found".to_owned()));
    // The project's owner, a reader of it, somebody outside and an administrator.
    for who in [&ada, &cleo, &dan, &zoe] {
        for refused in [who.delete(&own_entry(&entry)).await, who.get(&own_entry(&entry)).await] {
            assert_eq!((refused.status, &refused.body), (nothing.status, &nothing.body));
        }
    }
    assert_eq!(bob.get(&own_entry(&entry)).await.status, 200);
    assert_eq!(stored_files(&world), 1);
    assert_eq!(logged(&world, "meeting_withdrawn").await + logged(&world, "meeting_removed").await, 0);
}

#[tokio::test]
async fn a_withdrawal_from_the_pages_asks_for_the_session_the_token_and_a_place_in_the_project() {
    let world = world().await;
    let (ada, bob, _, _, zoe, project) = people(&world).await;
    let entry = world.shared(&bob, &project).await;
    let path = own_entry(&entry);

    assert_eq!(world.send("DELETE", &path, &[("Origin", ORIGIN)], "").await.status, 401);
    let bare = world.send("DELETE", &path, &[("Cookie", &bob.cookie), ("Origin", ORIGIN)], "").await;
    assert_eq!(code(&bare), (403, "csrf_refused".to_owned()));

    assert_eq!(ada.delete(&format!("/web/api/projects/{project}/members/{}", bob.id)).await.status, 204);
    assert_eq!(code(&bob.delete(&path).await), (404, "not_found".to_owned()));
    // Still theirs to ask about, in a project that is no longer named to them.
    let one = bob.get(&path).await;
    assert_eq!(one.status, 200, "{}", one.body);
    assert_eq!(one.json()["project"]["name"], "");

    assert_eq!(ada.give(&project, &bob, "reader").await.status, 204);
    assert_eq!(zoe.post(&format!("/web/api/admin/people/{}/close", bob.id), json!({})).await.status, 204);
    assert_eq!(bob.delete(&path).await.status, 401);
    assert_eq!(stored_files(&world), 1);
    assert_eq!(logged(&world, "meeting_withdrawn").await, 0);
}

fn same(entry: &str, other: &str) -> String {
    format!("{}/same/{other}", own_entry(entry))
}

/// The other meetings that one's own may be the same as, and what links them.
async fn links(who: &Browser<'_>, entry: &str) -> Vec<(String, String)> {
    let answer = who.get(&format!("{}/same", own_entry(entry))).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let text = |v: &Value, key: &str| v[key].as_str().unwrap().to_owned();
    answer.json()["meetings"].as_array().unwrap().iter().map(|one| (text(one, "id"), text(one, "link"))).collect()
}

/// « C'est la même réunion » and « Ce n'est pas la même » (#47): one of those who shared is enough, for all.
#[tokio::test]
async fn who_shared_one_of_two_meetings_says_whether_they_are_the_same() {
    let world = world().await;
    let (ada, bob, _, _, _, project) = people(&world).await;
    let adas = world.recorded(&ada, &project, Some((0, 60))).await;
    let bobs = world.recorded(&bob, &project, Some((31, 91))).await;
    let now = |link: &str| vec![(bobs.clone(), link.to_owned())];
    assert_eq!(links(&ada, &adas).await, now("suggested"));

    let answer = ada.get(&format!("{}/same", own_entry(&adas))).await.json();
    assert_eq!((keys(&answer), &answer["archived"]), (vec!["archived", "meetings"], &json!(false)));
    let one = &answer["meetings"][0];
    assert_eq!(keys(one), ["ended_at", "id", "link", "shared_by", "started_at"]);
    assert_eq!(one["shared_by"], json!({ "id": bob.id, "name": "Bob" }));
    assert_eq!((&one["started_at"], &one["ended_at"]), (&json!("1970-01-01T00:31:00Z"), &json!("1970-01-01T01:31:00Z")));

    // Bob says yes, Ada says no, then yes again.
    for (who, entry, other, yes, link) in
        [(&bob, &bobs, &adas, true, "linked"), (&ada, &adas, &bobs, false, "undone"), (&ada, &adas, &bobs, true, "linked")]
    {
        let path = same(entry, other);
        let said = if yes { who.send("PUT", &path, Value::Null).await } else { who.delete(&path).await };
        assert_eq!(said.status, 204, "{}", said.body);
        assert_eq!(links(&ada, &adas).await, now(link));
    }
    assert_eq!((logged(&world, "meeting_linked_by_hand").await, logged(&world, "meeting_unlinked").await), (2, 1));

    // His log names both, and who shared each.
    let log = bob.get("/web/api/me/log").await.json();
    let event = log["events"].as_array().unwrap().iter().find(|e| e["action"] == "meeting_linked_by_hand" && e["by"]["id"] == *bob.id);
    let event = event.unwrap();
    assert_eq!(event["meeting"], json!({ "id": bobs, "shared_by": { "id": bob.id, "name": "Bob" } }));
    assert_eq!(event["other_meeting"], json!({ "id": adas, "shared_by": { "id": ada.id, "name": "Ada" } }));
    let about = bob.actions(&format!("{}/log", own_entry(&bobs))).await;
    assert_eq!(about, ["meeting_linked_by_hand", "meeting_unlinked", "meeting_linked_by_hand", "meeting_shared"]);

    // An archived project takes no link, and lets go of one.
    assert_eq!(ada.post(&format!("/web/api/projects/{project}/archive"), json!({})).await.status, 204);
    assert_eq!(ada.get(&format!("{}/same", own_entry(&adas))).await.json()["archived"], true);
    assert_eq!(bob.delete(&same(&bobs, &adas)).await.status, 204);
    assert_eq!(code(&bob.send("PUT", &same(&bobs, &adas), Value::Null).await), (409, "archived".to_owned()));
}

#[tokio::test]
async fn nobody_else_sees_or_says_what_two_meetings_are() {
    let world = world().await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let adas = world.recorded(&ada, &project, Some((0, 60))).await;
    let bobs = world.recorded(&bob, &project, Some((31, 91))).await;
    let apart = world.recorded(&bob, &project, Some((500, 560))).await;
    let secret = world.recorded(&dan, &dan.project("Ocelot").await, Some((0, 60))).await;
    let nothing = "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21";

    // Who shared none of the two: as a reader, outside the project, and as an administrator.
    let none = zoe.get(&format!("{}/same", own_entry(nothing))).await;
    assert_eq!(code(&none), (404, "not_found".to_owned()));
    for who in [&cleo, &dan, &zoe, &ada] {
        let refused = who.get(&format!("{}/same", own_entry(&bobs))).await;
        assert_eq!((refused.status, &refused.body), (none.status, &none.body));
    }
    for (who, status) in [(&cleo, 403), (&dan, 404), (&zoe, 404)] {
        assert_eq!(who.send("PUT", &same(&bobs, &adas), Value::Null).await.status, status);
        assert_eq!(who.delete(&same(&bobs, &adas)).await.status, status);
    }
    // A meeting of a project one does not read, one that took place apart and none are one answer.
    for other in [secret.as_str(), &apart, nothing] {
        for refused in [ada.send("PUT", &same(&adas, other), Value::Null).await, ada.delete(&same(&adas, other)).await] {
            assert_eq!((refused.status, &refused.body), (none.status, &none.body));
        }
    }
    assert_eq!(ada.delete(&same(&adas, &adas)).await.status, 400);

    // The session, the page's token, and a place in the project.
    let path = same(&adas, &bobs);
    for method in ["PUT", "DELETE"] {
        assert_eq!(world.send(method, &path, &[("Origin", ORIGIN)], "").await.status, 401);
        let bare = world.send(method, &path, &[("Cookie", &ada.cookie), ("Origin", ORIGIN)], "").await;
        assert_eq!(code(&bare), (403, "csrf_refused".to_owned()));
    }
    assert_eq!(world.get(&format!("{}/same", own_entry(&adas)), &[]).await.status, 401);
    assert_eq!(ada.delete(&format!("/web/api/projects/{project}/members/{}", bob.id)).await.status, 204);
    assert_eq!(bob.get(&format!("{}/same", own_entry(&bobs))).await.body, none.body);
    assert_eq!(bob.send("PUT", &same(&bobs, &adas), Value::Null).await.body, none.body);
    assert_eq!(links(&ada, &adas).await, [(bobs, "suggested".to_owned())]);
    for action in ["meeting_linked", "meeting_linked_by_hand", "meeting_unlinked"] {
        assert_eq!(logged(&world, action).await, 0);
    }
}

/// What « Personnes » says of each person by their id, and no more: an hour anywhere fails here.
async fn listed(by: &Browser<'_>, person: &str) -> Value {
    let answer = by.get("/web/api/admin/people").await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let people = answer.json()["people"].as_array().unwrap().clone();
    for one in &people {
        let mut keys: Vec<&str> = one.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        let known = ["browsers", "closed", "computers", "email", "groups", "id", "last_sign_in", "name", "projects", "role"];
        assert_eq!(keys, known, "{one}");
        if let Some(day) = one["last_sign_in"].as_str() {
            assert!(day.len() == 10 && !day.contains(['T', ':']), "{one}");
        }
    }
    people.into_iter().find(|p| p["id"] == person).unwrap()
}

/// Computers, browsers, and the day of the last sign-in.
async fn signed(by: &Browser<'_>, person: &str) -> (u64, u64, Value) {
    let one = listed(by, person).await;
    (one["computers"].as_u64().unwrap(), one["browsers"].as_u64().unwrap(), one["last_sign_in"].clone())
}

fn today(world: &World) -> Value {
    json!(world.now().rfc3339()[..10])
}

/// A world whose clock is the system's, which the app's sign-in reads.
async fn todays_world() -> World {
    let world = world_with(Setup { access: ADMINS, ..USUAL }).await;
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    world
}

#[tokio::test]
async fn the_people_show_what_is_signed_in_now_and_the_day_of_the_last_sign_in() {
    let world = todays_world().await;
    world.who("s-ada", "Ada", &[]);
    let (access, _) = world.sign_in().await;
    let signed_in_on = today(&world);
    let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
    let ada = world.browser("s-ada", "Ada", &[]).await;
    let again = world.browser("s-ada", "Ada", &[]).await;
    assert_eq!(signed(&zoe, &ada.id).await, (1, 2, signed_in_on.clone()));
    assert_eq!(signed(&zoe, &zoe.id).await, (0, 1, signed_in_on.clone()));
    assert_eq!(code(&ada.get("/web/api/admin/people").await), (403, "forbidden".to_owned()));

    // A sign-out, then the other browser left for two hours. The computer stays.
    assert_eq!(again.post("/web/api/sign-out", json!({})).await.status, 204);
    assert_eq!(signed(&zoe, &ada.id).await, (1, 1, signed_in_on.clone()));
    // Zoe stays busy and nobody signs in, which would delete the idle session.
    world.pass(3600);
    assert_eq!(zoe.get("/web/api/me").await.status, 200);
    world.pass(3600);
    assert_eq!(signed(&zoe, &ada.id).await, (1, 0, signed_in_on.clone()));

    // A computer's sign-in ends after seven days, and no day passes for it.
    world.pass(8 * 86_400);
    let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
    assert_eq!(signed(&zoe, &ada.id).await, (0, 0, signed_in_on));
    let ada = world.browser("s-ada", "Ada", &[]).await;
    assert_eq!(signed(&zoe, &ada.id).await, (0, 1, today(&world)));
    assert!(!world.opens(&access).await);

    // What somebody does is no sign-in: signed in before midnight, working after it, the day stays.
    let to_midnight = 86_400 - u64::try_from(world.now().millis() / 1000 % 86_400).unwrap();
    world.pass(to_midnight + 86_400 - 1800);
    let ada = world.browser("s-ada", "Ada", &[]).await;
    let signed_in_on = today(&world);
    world.pass(3600);
    ada.project("Sifaka").await;
    let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
    assert_ne!(today(&world), signed_in_on);
    assert_eq!(signed(&zoe, &ada.id).await, (0, 1, signed_in_on));

    // Older than the log: no date, rather than a wrong one.
    let later = Time::from_millis(world.now().millis() + 2 * 86_400_000);
    world.data.run(move |store| store.prune_audit(later, Duration::from_secs(86_400))).await.unwrap();
    assert_eq!(signed(&zoe, &ada.id).await, (0, 1, Value::Null));
}

#[tokio::test]
async fn signing_devices_out_and_closing_leave_nothing_connected() {
    let world = todays_world().await;
    let zoe = world.browser("s-zoe", "Zoe", &["khairan-admins"]).await;
    let engineers = chosen(&zoe, "orbis-engineers", "Engineers").await;
    assert!(!engineers.is_empty());
    chosen(&zoe, "orbis-design", "Design").await;
    world.who("s-ada", "Ada", &["orbis-engineers"]);
    world.sign_in().await;
    let ada = world.browser("s-ada", "Ada", &["orbis-design", "orbis-engineers", "orbis-unchosen"]).await;
    // By the administrator's names, and only the groups they chose.
    assert_eq!(listed(&zoe, &ada.id).await["groups"], json!(["Design", "Engineers"]));
    assert_eq!(listed(&zoe, &zoe.id).await["groups"], json!([]));

    let of = |what: &str| format!("/web/api/admin/people/{}/{what}", ada.id);
    assert_eq!(signed(&zoe, &ada.id).await, (1, 1, today(&world)));
    assert_eq!(zoe.post(&of("revoke-devices"), json!({})).await.status, 204);
    assert_eq!(signed(&zoe, &ada.id).await, (0, 0, today(&world)));

    // Closed: nothing connected, though no computer was revoked, and no group. The day stays.
    world.sign_in().await;
    assert_eq!(signed(&zoe, &ada.id).await, (1, 0, today(&world)));
    assert_eq!(zoe.post(&of("close"), json!({})).await.status, 204);
    assert_eq!(signed(&zoe, &ada.id).await, (0, 0, today(&world)));
    assert_eq!(listed(&zoe, &ada.id).await["groups"], json!([]));

    // Erased: what the page showed before this, and nothing new.
    assert_eq!(zoe.post(&of("erase"), json!({})).await.status, 204);
    let erased = listed(&zoe, &ada.id).await;
    assert_eq!(signed(&zoe, &ada.id).await, (0, 0, Value::Null));
    assert_eq!((&erased["name"], &erased["groups"]), (&Value::Null, &json!([])), "{erased}");
}

/// Each person is told what they hold themselves, who may share what the project holds, and an
/// administrator what each project holds. What another person holds is told to nobody, and nothing
/// is said of a limit that is not set.
#[tokio::test]
async fn what_is_held_of_a_limit_is_said_to_those_it_concerns_and_only_of_a_limit_that_is_set() {
    let access = "admin_group = \"khairan-admins\"\n[policy]\nmax_project_mb = 64\nmax_person_mb = 32";
    let world = world_with(Setup { access, ..USUAL }).await;
    let (ada, bob, cleo, dan, zoe, project) = people(&world).await;
    let (at, author, issuer) = (world.now(), bob.id.clone(), world.fake.issuer.clone());
    let minutes = world.data.run(move |store| {
        let who = SignIn {
            issuer: &issuer,
            subject: "s-bob",
            name: "Bob",
            email: Some("bob@orbis.example"),
            device_name: "Khairan",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600))?;
        let actor = store.authenticate(Time::now(), &tokens.access_token)?;
        assert_eq!(actor.person.to_string(), author);
        let facts = MeetingFacts {
            share_id: Id::random()?,
            exported_at: at,
            transcript: false,
            started_at: None,
            ended_at: None,
            lasted_until: None,
        };
        let file = CheckedMeeting::for_tests(facts, vec![b'm'; 1000]);
        store.transaction(Time::now(), |tx| {
            let project = tx.member_projects(&actor)?.remove(0).info()?.id;
            tx.authorize(&actor, project, Right::Contribute)?.share(&file)
        })
    });
    minutes.await.unwrap();

    let path = format!("/web/api/projects/{project}");
    let of_project = json!({ "bytes": 1000, "limit": 67_108_864 });
    assert_eq!(ada.get(&path).await.json()["storage"], of_project);
    assert_eq!(bob.get(&path).await.json()["storage"], of_project);
    assert_eq!(cleo.get(&path).await.json()["storage"], Value::Null, "a reader");
    assert_eq!(zoe.get(&path).await.json()["storage"], Value::Null, "an administrator who is no member");
    assert_eq!(zoe.get("/web/api/admin/projects").await.json()["projects"][0]["storage"], of_project);

    let limit = 33_554_432;
    assert_eq!(bob.get("/web/api/me/storage").await.json(), json!({ "storage": { "bytes": 1000, "limit": limit } }));
    for other in [&ada, &cleo, &dan, &zoe] {
        assert_eq!(other.get("/web/api/me/storage").await.json(), json!({ "storage": { "bytes": 0, "limit": limit } }));
    }
    let people = zoe.get("/web/api/admin/people").await.body;
    assert!(!people.contains("storage") && !people.contains("bytes"), "{people}");
}

#[tokio::test]
async fn without_a_limit_nothing_is_said_of_what_is_held() {
    let world = world().await;
    let (ada, _, _, _, zoe, project) = people(&world).await;
    assert_eq!(ada.get(&format!("/web/api/projects/{project}")).await.json()["storage"], Value::Null);
    assert_eq!(ada.get("/web/api/me/storage").await.json(), json!({ "storage": null }));
    assert_eq!(zoe.get("/web/api/admin/projects").await.json()["projects"][0]["storage"], Value::Null);
}
