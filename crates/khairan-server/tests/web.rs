//! A browser signs in, and the people of a project: the real service on a loopback port, the fake
//! provider, and somebody who plays a browser, honestly or not.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::time::{SystemTime, UNIX_EPOCH};

use provider::NOW;
use serde_json::{Value, json};
use world::*;

const SESSION: &str = "__Host-khairan-session";

/// One signed-in browser.
struct Browser<'w> {
    world: &'w World,
    cookie: String,
    csrf: String,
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
        Browser { world: self, csrf: text("csrf_token"), cookie }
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
}

fn code(answer: &Answer) -> (u16, String) {
    (answer.status, answer.json()["error"]["code"].as_str().unwrap_or_default().to_owned())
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
        let back = world.web_trip(to, &[]).await;
        assert_eq!((back.status, back.header("location")), (303, Some("/")), "{to:.40}");
    }
    // Twice is no answer either.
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
    let back = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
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
    let body = "{}";
    for headers in refused {
        let answer = world.send("POST", "/web/api/sign-out", headers, body).await;
        assert_eq!(code(&answer), (403, "csrf_refused".to_owned()), "{headers:?}");
    }
    let form: &[(&str, &str)] = &[cookie, token, origin, ("Content-Type", "application/x-www-form-urlencoded")];
    let text: &[(&str, &str)] = &[cookie, token, origin, ("Content-Type", "text/plain")];
    let none: &[(&str, &str)] = &[cookie, token, origin];
    for headers in [form, text, none] {
        assert_eq!(world.send("POST", "/web/api/sign-out", headers, body).await.status, 415, "{headers:?}");
    }
    assert_eq!(ada.get("/web/api/me").await.status, 200);

    let fetch_site: &[(&str, &str)] =
        &[cookie, token, ("Sec-Fetch-Site", "same-origin"), ("Content-Type", "application/json; charset=utf-8")];
    assert_eq!(world.send("POST", "/web/api/sign-out", fetch_site, body).await.status, 204);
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
