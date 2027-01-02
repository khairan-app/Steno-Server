//! The files of `fixtures/contract/` are the contract between the app and the server, case by case
//! (section 13 of the app's `docs/contracts.md`): each is played against the real service and the
//! whole exchange compared. The app repository replays the same files against its client.
//!
//! `KHAIRAN_WRITE_FIXTURES=1 cargo test -p khairan-server --test contract` writes them again. A
//! change of a file is a change of the contract: read the diff, and see that the contract says it.
#![cfg(test)]

mod common;
#[path = "common/files.rs"]
mod files;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use khairan_format::{KIND_MEETING, KIND_PROJECT, Manifest, SharedMeeting, VERSION};
use khairan_server_store::{Actor, CheckedMeeting, Id, MeetingFacts, Operator, Refresh, Right, Role, SignIn, Store, Time};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use world::*;

/// The error table of the contract.
const CODES: &[(&str, u16)] = &[
    ("invalid_request", 400),
    ("unauthorized", 401),
    ("forbidden", 403),
    ("not_yours", 403),
    ("not_found", 404),
    ("conflict", 409),
    ("outdated", 409),
    ("limit_reached", 409),
    ("storage_full", 409),
    ("archived", 409),
    ("not_shared", 412),
    ("too_large", 413),
    ("invalid_file", 422),
    ("unsupported_format", 422),
    ("protected_file", 422),
    ("confidential", 422),
    ("excluded_title", 422),
    ("transcript_forbidden", 422),
    ("clock_ahead", 422),
    ("rate_limited", 429),
    ("server_error", 500),
    ("unavailable", 503),
];

/// Codes that `api.rs` maps for the pages only.
const PAGES_ONLY: &[&str] = &["account_open", "erased", "has_owner"];

const MINUTES: &[u8] = b"made-up minutes of the made-up company";
const TEAM_SETTINGS: &str = include_str!("team-settings.toml");

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/contract")
}

/// A request as a fixture holds it.
struct Request {
    method: &'static str,
    target: String,
    headers: Vec<(&'static str, String)>,
    body: Body,
}

enum Body {
    None,
    Json(Value),
    /// As the token and revocation endpoints take it.
    Form(Vec<(String, String)>),
    /// A `.khairan` file.
    File(Vec<u8>),
}

fn request(method: &'static str, target: impl Into<String>) -> Request {
    Request { method, target: target.into(), headers: Vec::new(), body: Body::None }
}

impl Request {
    fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    fn token(self, token: &str) -> Self {
        self.header("authorization", format!("Bearer {token}"))
    }

    fn json(mut self, body: Value) -> Self {
        self.body = Body::Json(body);
        self.header("content-type", "application/json")
    }

    fn form(mut self, fields: &[(&str, &str)]) -> Self {
        self.body = Body::Form(fields.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect());
        self.header("content-type", "application/x-www-form-urlencoded")
    }

    fn file(mut self, file: &[u8]) -> Self {
        self.body = Body::File(file.to_owned());
        self.header("content-type", "application/x-khairan")
    }
}

/// The answer. A file that is not text, as a real `.khairan` file, has its base64 for a body.
async fn send(world: &World, request: &Request) -> Answer {
    let body = match &request.body {
        Body::None => Vec::new(),
        Body::Json(body) => body.to_string().into_bytes(),
        Body::Form(fields) => form(&fields.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect::<Vec<_>>()).into_bytes(),
        Body::File(file) => file.clone(),
    };
    let mut text = format!("{} {} HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n", request.method, request.target);
    for (name, value) in &request.headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() {
        text.push_str(&format!("content-length: {}\r\n", body.len()));
    }
    text.push_str("\r\n");
    let mut stream = TcpStream::connect(world.address).await.unwrap();
    // A server that refuses early may close before everything is written.
    let _ = stream.write_all(&[text.as_bytes(), &body].concat()).await;
    let mut all = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut all)).await.unwrap();
    let at = all.windows(4).position(|four| four == b"\r\n\r\n").expect("no answer");
    let (head, body) = (String::from_utf8(all[..at].to_vec()).unwrap(), all.split_off(at + 4));
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Answer { status, head, body: String::from_utf8(body).unwrap_or_else(|file| STANDARD.encode(file.as_bytes())) }
}

/// The headers of an answer that the app may read. The others are the same on every answer and
/// tested elsewhere.
fn headers_of(request: &Request, answer: &Answer) -> Value {
    let mut names = vec!["content-type", "etag", "location", "retry-after", "www-authenticate"];
    if request.target.starts_with("/oauth/token") {
        names.push("cache-control");
    }
    if answer.header("content-type") == Some("application/x-khairan") {
        names.push("content-length");
    }
    let held = names.into_iter().filter_map(|name| Some((name.to_owned(), json!(answer.header(name)?))));
    Value::Object(held.collect())
}

/// Whether `value` looks as what `name` promises to whoever reads the file.
fn shaped(name: &str, value: &str) -> bool {
    let hex = |text: &str| text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let visible = !value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic());
    if name.ends_with("_id") {
        let parts: Vec<&str> = value.split('-').collect();
        parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(|part| hex(part))
    } else if name.ends_with("_at") {
        // RFC 3339 in UTC, with milliseconds or without.
        let digits: String = value.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        ["0000-00-00T00:00:00Z", "0000-00-00T00:00:00.000Z"].contains(&digits.as_str())
    } else if name.ends_with("_etag") {
        let digest = value.strip_prefix("\"sha256:").and_then(|rest| rest.strip_suffix('"'));
        digest.is_some_and(|digest| digest.len() == 64 && hex(digest))
    } else {
        visible
    }
}

/// Every string of `value` with the known values replaced by their names.
fn named(value: &Value, names: &[(String, &'static str)]) -> Value {
    match value {
        Value::String(text) => {
            let replaced = names.iter().fold(text.clone(), |text, (value, name)| text.replace(value, &format!("{{{name}}}")));
            Value::String(replaced)
        }
        Value::Array(all) => Value::Array(all.iter().map(|one| named(one, names)).collect()),
        Value::Object(all) => Value::Object(all.iter().map(|(key, one)| (key.clone(), named(one, names))).collect()),
        other => other.clone(),
    }
}

/// The fixtures played so far, compared with their files or written over them.
struct Fixtures {
    write: bool,
    played: BTreeSet<String>,
    wrong: Vec<String>,
}

impl Fixtures {
    /// Plays `request` and holds the exchange to the file `name`. `values` are what changes at each
    /// run, under the names the file gives them; `learn` says where the answer holds new ones.
    async fn case(
        &mut self,
        world: &World,
        name: &str,
        about: &str,
        request: Request,
        values: &[(&'static str, &str)],
        learn: &[(&'static str, &str)],
    ) -> Answer {
        let answer = send(world, &request).await;
        let body = match answer.header("content-type") {
            _ if answer.body.is_empty() => Value::Null,
            Some("application/json") => serde_json::from_str(&answer.body).unwrap(),
            _ => Value::String(answer.body.clone()),
        };
        let mut names: Vec<(String, &'static str)> = values.iter().map(|(name, value)| ((*value).to_owned(), *name)).collect();
        for (learnt, at) in learn {
            let found = match at.strip_prefix("header:") {
                Some(header) => answer.header(header).map(str::to_owned),
                None => match at.strip_prefix("sent:") {
                    Some(parameter) => answer.sent(parameter),
                    None => body.pointer(at).and_then(Value::as_str).map(str::to_owned),
                },
            };
            // A member that is gone shows in the comparison.
            names.extend(found.map(|value| (value, *learnt)));
        }
        for (value, placeholder) in &names {
            assert!(shaped(placeholder, value), "{name}: {{{placeholder}}} is not shaped as its name says: {value}");
        }
        // The longest first: one value may hold another.
        names.sort_by_key(|(value, _)| std::cmp::Reverse(value.len()));

        let mut asked = Map::new();
        asked.insert("method".into(), json!(request.method));
        asked.insert("path".into(), json!(request.target));
        asked.insert("headers".into(), request.headers.iter().map(|(name, value)| ((*name).to_owned(), json!(value))).collect());
        match &request.body {
            Body::None => {}
            Body::Json(body) => drop(asked.insert("body".into(), body.clone())),
            Body::File(file) => drop(asked.insert("file".into(), json!(STANDARD.encode(file)))),
            Body::Form(fields) => drop(asked.insert("body".into(), fields.iter().map(|(n, v)| (n.clone(), json!(v))).collect())),
        }
        let mut answered = json!({ "status": answer.status, "headers": headers_of(&request, &answer), "body": body });
        let real = answer.header("content-type") == Some("application/x-khairan") && STANDARD.decode(&answer.body).is_ok();
        if real {
            let file = answered["body"].take();
            answered.as_object_mut().unwrap().remove("body");
            answered["file"] = file;
        }
        let exchange = named(&json!({ "about": about, "request": asked, "answer": answered }), &names);

        assert!(self.played.insert(format!("{name}.json")), "two cases are named {name}");
        let file = folder().join(format!("{name}.json"));
        let written = serde_json::to_string_pretty(&exchange).unwrap() + "\n";
        if self.write {
            fs::write(&file, written).unwrap();
        } else {
            let held = fs::read_to_string(&file).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
            if held.as_ref() != Some(&exchange) {
                let held = held.map_or_else(|| "no readable file".to_owned(), |held| serde_json::to_string_pretty(&held).unwrap());
                self.wrong.push(format!("{name}.json differs.\n--- the file\n{held}\n--- the server\n{written}"));
            }
        }
        answer
    }
}

// The made-up world: Ada owns a project, Bob contributes to it and shared one meeting, Cleo reads
// it, Dan is nobody to it, and Zoe administers the server.

struct Person {
    actor: Actor,
    token: String,
}

impl Person {
    fn id(&self) -> String {
        self.actor.person.to_string()
    }
}

fn who<'a>(subject: &'a str, name: &'a str) -> SignIn<'a> {
    SignIn {
        issuer: "https://login.orbis.example",
        subject,
        name,
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    }
}

/// The app's door reads the machine's clock, not the test's.
fn sign_in(store: &Store, subject: &str) -> Person {
    let name = format!("{subject} Orbis");
    let (_, tokens) = store.sign_in(Time::now(), &who(subject, &name), Duration::from_secs(3600)).unwrap();
    let actor = store.authenticate(Time::now(), &tokens.access_token).unwrap();
    Person { actor, token: tokens.access_token }
}

struct Shared {
    world: World,
    server: String,
    project: String,
    entry: String,
    share: String,
    ada: Person,
    bob: Person,
    cleo: Person,
    dan: Person,
}

async fn shared_with(setup: Setup) -> Shared {
    let world = world_with(setup).await;
    let server = world.server_id.clone();
    let (ada, bob, cleo, dan, project, entry, share) = world
        .data
        .run(|store| {
            let [ada, bob, cleo, dan] = ["Ada", "Bob", "Cleo", "Dan"].map(|name| sign_in(store, name));
            store.transaction(Time::now(), |tx| {
                let project = tx.create_project(&ada.actor, "Tamarin API")?.project();
                tx.authorize(&ada.actor, project, Right::Manage)?.grant(bob.actor.person, Role::Contributor)?;
                tx.authorize(&ada.actor, project, Right::Manage)?.grant(cleo.actor.person, Role::Reader)?;
                let share_id = Id::random()?;
                let facts = MeetingFacts {
                    share_id,
                    exported_at: Time::from_millis(1_797_000_000_000),
                    transcript: false,
                    started_at: None,
                    ended_at: None,
                    lasted_until: None,
                };
                let meeting = CheckedMeeting::for_tests(facts, MINUTES.to_vec());
                let entry = tx.authorize(&bob.actor, project, Right::Contribute)?.share(&meeting)?.id;
                Ok((ada, bob, cleo, dan, project.to_string(), entry.to_string(), share_id.to_string()))
            })
        })
        .await
        .unwrap();
    Shared { world, server, project, entry, share, ada, bob, cleo, dan }
}

async fn shared() -> Shared {
    shared_with(USUAL).await
}

/// Zoe, who administers the server without being in any project.
async fn administrator(world: &World) -> Actor {
    let zoe = world.data.run(|store| Ok(sign_in(store, "Zoe"))).await.unwrap();
    Operator::open(&world.folder().join("data")).unwrap().bootstrap_administrator(Time::now(), zoe.actor.person).unwrap();
    zoe.actor
}

const UNKNOWN_CODE: &str = "a-code-this-server-never-made";

async fn finding_the_server(fixtures: &mut Fixtures) {
    let world = world().await;
    let version = env!("CARGO_PKG_VERSION");
    let values = [("server_id", world.server_id.as_str()), ("server_version", version)];
    let ask = request("GET", "/api/v1/server");
    fixtures.case(&world, "server", "What the app asks before it signs in.", ask, &values, &[]).await;
}

async fn the_sign_in(fixtures: &mut Fixtures) {
    let authorize = |fields: &[(&str, &str)]| request("GET", format!("/oauth/authorize?{}", form(fields)));
    let world = world().await;
    let about = "The browser the app opened is sent to the company's identity provider.";
    let learn = [("provider_authorization_url", "header:location")];
    fixtures.case(&world, "authorize", about, authorize(&asked()), &[], &learn).await;
    let about = "A mistake in the request goes back to the app, on its loopback address.";
    let plain = changed(asked(), "code_challenge_method", "plain");
    fixtures.case(&world, "authorize-invalid-request", about, authorize(&plain), &[], &[]).await;

    for (name, refused) in [("callback", false), ("callback-access-denied", true)] {
        let started = world.authorize(&[]).await;
        let mut target = world.through_provider(&started).await;
        let parameter = |target: &str, name: &str| {
            let after = target.split_once(&format!("{name}=")).unwrap().1;
            after.split('&').next().unwrap().to_owned()
        };
        let (code, state) = (parameter(&target, "code"), parameter(&target, "state"));
        if refused {
            target = format!("/oauth/callback?state={state}&error=access_denied");
        }
        let cookie = started.cookie().unwrap();
        let value = cookie.split_once('=').unwrap().1;
        if refused {
            let about = "The provider refused the person: the app is told, and gets no code.";
            let values = [("provider_state", state.as_str()), ("browser_cookie", value)];
            let ask = request("GET", target).header("cookie", cookie);
            fixtures.case(&world, name, about, ask, &values, &[("code", "sent:code")]).await;
            continue;
        }
        assert_ne!(code, "");
        // The provider vouched for the person: the server's own page asks them, and the app gets its
        // code from their press.
        let asked = Consent::of(&world.get(&target, &[("Cookie", cookie)]).await);
        let about = "The person let the app sign in, on the server's page: the app gets its code.";
        let values = [("consent", asked.request.as_str()), ("consent_cookie", asked.cookie.split_once('=').unwrap().1)];
        let ask = request("POST", "/oauth/consent")
            .header("cookie", asked.cookie.clone())
            .header("origin", ORIGIN)
            .header("sec-fetch-site", "same-origin")
            .form(&[("request", &asked.request), ("answer", "allow")]);
        fixtures.case(&world, name, about, ask, &values, &[("code", "sent:code")]).await;
    }
}

fn token(fields: &[(&str, &str)]) -> Request {
    request("POST", "/oauth/token").form(fields)
}

async fn the_tokens(fixtures: &mut Fixtures) {
    const TOKENS: [(&str, &str); 3] =
        [("new_access_token", "/access_token"), ("new_refresh_token", "/refresh_token"), ("device_id", "/device_id")];
    let refreshing = |refresh: &str| token(&[("grant_type", "refresh_token"), ("refresh_token", refresh)]);

    // Nobody who signs in here administers the server: Zoe does, to close an account.
    let world = world_with(Setup { access: "admin_group = \"a-group-nobody-is-in\"", ..USUAL }).await;
    let code = world.code().await;
    let values = [("code", code.as_str())];
    let exchange = || token(&exchange_of(&code));
    fixtures.case(&world, "token-code", "The app exchanges its code for its tokens.", exchange(), &values, &TOKENS).await;
    let about = "A code serves once: presented again, it is refused and what it gave is revoked.";
    fixtures.case(&world, "token-code-invalid-grant", about, exchange(), &values, &[]).await;

    let about = "A field is missing: here the device's name.";
    let mut incomplete = exchange_of(UNKNOWN_CODE);
    incomplete.retain(|(name, _)| *name != "device_name");
    fixtures.case(&world, "token-invalid-request", about, token(&incomplete), &[], &[]).await;
    let other = changed(exchange_of(UNKNOWN_CODE), "client_id", "another-client");
    fixtures.case(&world, "token-invalid-client", "Only khairan-app is a client.", token(&other), &[], &[]).await;
    let about = "Only a code or a refresh token gives tokens.";
    let grant = token(&[("grant_type", "password")]);
    fixtures.case(&world, "token-unsupported-grant-type", about, grant, &[], &[]).await;

    let (_, refresh) = world.sign_in().await;
    let values = [("refresh_token", refresh.as_str())];
    let about = "The refresh token rotates: the answer holds the next one.";
    fixtures.case(&world, "token-refresh", about, refreshing(&refresh), &values, &TOKENS).await;
    let about = "A refresh refused, here a token used twice: the app forgets its tokens and deletes nothing.";
    fixtures.case(&world, "token-refresh-invalid-grant", about, refreshing(&refresh), &values, &[]).await;

    let forged = "a-token-this-server-never-made";
    for _ in 0..20 {
        world.refresh(forged, &[]).await;
    }
    let about = "Too many tokens that this server never made: the app keeps its own and tries later.";
    fixtures.case(&world, "token-rate-limited", about, refreshing(forged), &[], &[]).await;

    let (_, refresh) = world.sign_in().await;
    let values = [("refresh_token", refresh.as_str())];
    let revoking = request("POST", "/oauth/revoke").form(&[("token", &refresh)]);
    fixtures.case(&world, "revoke", "Sign-out.", revoking, &values, &[]).await;
    let nothing = request("POST", "/oauth/revoke").form(&[]);
    fixtures.case(&world, "revoke-invalid-request", "A sign-out that names no token.", nothing, &[], &[]).await;

    // Last: the account it closes cannot sign in again.
    let (access, refresh) = world.sign_in().await;
    let person = world.actor(&access).await.unwrap().person;
    let zoe = administrator(&world).await;
    world.data.run(move |store| store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.close_account(person))).await.unwrap();
    let person = person.to_string();
    let values = [("refresh_token", refresh.as_str()), ("server_id", &world.server_id), ("person_id", &person)];
    let about = "The account is closed: the one refusal on which the app deletes its copies.";
    fixtures.case(&world, "token-refresh-account-closed", about, refreshing(&refresh), &values, &[]).await;
}

async fn the_person(fixtures: &mut Fixtures) {
    let shared = shared().await;
    let world = &shared.world;
    let zoe = administrator(world).await;
    let (group, eve) = world
        .data
        .run(move |store| {
            let group = store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.add_group("orbis-engineers", "Engineers"))?;
            let groups = ["orbis-engineers".to_owned()];
            let who = SignIn { groups: &groups, ..who("Eve", "Eve Orbis") };
            let (_, first) = store.sign_in(Time::now(), &who, Duration::from_secs(3600))?;
            // A computer is seen at each refresh: the two dates of the answer then differ.
            std::thread::sleep(Duration::from_millis(5));
            let Refresh::Rotated(tokens) = store.refresh(Time::now(), &first.refresh_token)? else { panic!("not refreshed") };
            let actor = store.authenticate(Time::now(), &tokens.access_token)?;
            Ok((group.to_string(), Person { actor, token: tokens.access_token }))
        })
        .await
        .unwrap();
    let (person, device) = (eve.id(), eve.actor.device.unwrap().to_string());
    let values = [("access_token", eve.token.as_str()), ("person_id", &person), ("device_id", &device), ("group_id", &group)];
    let learn = [("created_at", "/devices/0/created_at"), ("last_seen_at", "/devices/0/last_seen_at")];
    let ask = request("GET", "/api/v1/me").token(&eve.token);
    fixtures.case(world, "me", "Who the app is signed in as.", ask, &values, &learn).await;

    let about = "Without a valid token, every path under /api/v1 but /server answers this.";
    fixtures.case(world, "unauthorized", about, request("GET", "/api/v1/me"), &[], &[]).await;
    let about = "An endpoint this server does not have, as an older server answers a newer app.";
    let ask = request("GET", "/api/v1/not-yet").token(&eve.token);
    fixtures.case(world, "unknown-endpoint", about, ask, &[("access_token", &eve.token)], &[]).await;
}

async fn the_projects(fixtures: &mut Fixtures) {
    let shared = shared().await;
    let world = &shared.world;
    let cleo = &shared.cleo.token;
    let values = [("access_token", cleo.as_str()), ("project_id", &shared.project)];
    let ask = request("GET", "/api/v1/projects").token(cleo);
    fixtures.case(world, "projects", "The projects the person is a member of.", ask, &values, &[]).await;

    let dan = &shared.dan.token;
    let values = [("access_token", dan.as_str())];
    let create = |name: &str| request("POST", "/api/v1/projects").token(dan).json(json!({ "name": name }));
    let learn = [("project_id", "/id")];
    fixtures.case(world, "project-create", "Whoever creates a project owns it.", create("Ocelot"), &values, &learn).await;
    fixtures.case(world, "project-create-invalid-request", "A name is not empty.", create(""), &values, &[]).await;
    let ask = request("POST", "/api/v1/projects").token(dan).header("content-length", "10000000");
    let about = "A request past the server's size, refused before it is read.";
    fixtures.case(world, "too-large", about, ask, &values, &[]).await;

    let closed = Setup { access: "admin_group = \"khairan-admins\"\nproject_creators = []", ..USUAL };
    let restricted = shared_with(closed).await;
    let dan = &restricted.dan.token;
    let ask = request("POST", "/api/v1/projects").token(dan).json(json!({ "name": "Ocelot" }));
    let about = "The company lets administrators only create projects.";
    fixtures.case(&restricted.world, "project-create-forbidden", about, ask, &[("access_token", dan)], &[]).await;
}

async fn the_subscriptions(fixtures: &mut Fixtures) {
    let shared = shared().await;
    let world = &shared.world;
    for (method, verb, about) in [
        ("PUT", "subscribe", "Subscribing, or being subscribed already."),
        ("DELETE", "unsubscribe", "Unsubscribing, or not being subscribed."),
    ] {
        for (name, person, about) in [
            (verb.to_owned(), &shared.cleo, about),
            (format!("{verb}-not-found"), &shared.dan, "A project the person may not read is as one that does not exist."),
        ] {
            let values = [("access_token", person.token.as_str()), ("project_id", &shared.project)];
            let ask = request(method, format!("/api/v1/subscriptions/{}", shared.project)).token(&person.token);
            fixtures.case(world, &name, about, ask, &values, &[]).await;
        }
    }

    // As many subscriptions as a manifest can list, and one more.
    let ada = shared.ada.actor;
    let last = world
        .data
        .run(move |store| {
            store.transaction(Time::now(), |tx| {
                for n in 0..500 {
                    tx.create_project(&ada, &format!("Projet {n}"))?.subscribe()?;
                }
                Ok(tx.create_project(&ada, "Ocelot")?.project().to_string())
            })
        })
        .await
        .unwrap();
    let values = [("access_token", shared.ada.token.as_str()), ("project_id", &last)];
    let ask = request("PUT", format!("/api/v1/subscriptions/{last}")).token(&shared.ada.token);
    let about = "One subscription more than a manifest can list.";
    fixtures.case(world, "subscribe-limit-reached", about, ask, &values, &[]).await;
}

async fn the_files(fixtures: &mut Fixtures) {
    let shared = shared().await;
    let world = &shared.world;
    let file = format!("/api/v1/meetings/{}/file", shared.entry);
    let (cleo, dan) = (&shared.cleo.token, &shared.dan.token);
    let values = [("access_token", cleo.as_str()), ("entry_id", &shared.entry)];
    let about = "The stored file, as it was shared. Its content here stands for a .khairan file.";
    let answer = fixtures.case(world, "meeting-file", about, request("GET", &file).token(cleo), &values, &[]).await;
    let etag = answer.header("etag").unwrap().to_owned();
    let ask = request("GET", &file).token(cleo).header("if-none-match", &etag);
    let about = "The app holds this version already.";
    fixtures.case(world, "meeting-file-not-modified", about, ask, &values, &[]).await;
    let values_of_dan = [("access_token", dan.as_str()), ("entry_id", &shared.entry)];
    let about = "A meeting the person may not read is as one that does not exist.";
    fixtures.case(world, "meeting-file-not-found", about, request("GET", &file).token(dan), &values_of_dan, &[]).await;
    for stored in fs::read_dir(world.folder().join("data").join("files")).unwrap() {
        fs::remove_file(stored.unwrap().path()).unwrap();
    }
    let about = "The server failed: the app keeps the copy it has and asks again later.";
    fixtures.case(world, "server-error", about, request("GET", &file).token(cleo), &values, &[]).await;

    let entry = format!("/api/v1/meetings/{}", shared.entry);
    for (name, about, person) in [
        ("withdraw-not-yours", "A reader of the project did not share this meeting.", &shared.cleo),
        ("withdraw-not-found", "A meeting the person may not read is as one that does not exist.", &shared.dan),
        ("withdraw", "Who shared a meeting withdraws it.", &shared.bob),
    ] {
        let values = [("access_token", person.token.as_str()), ("entry_id", &shared.entry)];
        fixtures.case(world, name, about, request("DELETE", &entry).token(&person.token), &values, &[]).await;
    }
}

/// What the files of the fixtures are dated of, unless they say otherwise.
const WRITTEN: &str = "2026-12-22T09:00:00Z";

/// A file of this meeting. The same bytes at each run: nothing in it is random.
fn meeting_file(exported_at: &str, meeting: SharedMeeting) -> Vec<u8> {
    let listed = files::manifest(KIND_MEETING, vec![meeting.share_id.clone()]);
    let listed = Manifest { transcript: !meeting.segments.is_empty(), exported_at: exported_at.to_owned(), ..listed };
    khairan_format::write(&listed, None, &[meeting]).unwrap()
}

async fn the_shares(fixtures: &mut Fixtures) {
    let shared = shared_with(Setup { team_settings: Some(TEAM_SETTINGS), ..USUAL }).await;
    let world = &shared.world;
    let (ada, bob, cleo, dan) = (&shared.ada, &shared.bob, &shared.cleo, &shared.dan);
    let path = |n| format!("/api/v1/projects/{}/meetings/{}", shared.project, files::id(n));
    let put = |who: &Person, n, file: &[u8]| request("PUT", path(n)).token(&who.token).file(file);
    let values = |who: &'static str| {
        let person = [ada, bob, cleo, dan][["ada", "bob", "cleo", "dan"].iter().position(|name| *name == who).unwrap()];
        [("access_token", person.token.as_str()), ("project_id", &shared.project)]
    };
    let (first, entry) = (meeting_file(WRITTEN, files::full(1)), [("entry_id", "/id")]);

    let about = "A meeting is shared. The etag is of the file as the server wrote it again, which is what it gives back.";
    let created = fixtures.case(world, "share", about, put(bob, 1, &first), &values("bob"), &entry).await;
    let bobs = created.json()["id"].as_str().unwrap().to_owned();
    let about = "The same content again changes nothing.";
    fixtures.case(world, "share-unchanged", about, put(bob, 1, &first), &values("bob"), &entry).await;
    let corrected = SharedMeeting { title: "Corrected review".to_owned(), ..files::full(1) };
    let later = meeting_file("2026-12-22T10:00:00Z", corrected.clone());
    let about = "A later version replaces the person's own entry, and only replaces it: If-Match says so.";
    fixtures.case(world, "share-updated", about, put(bob, 1, &later).header("if-match", "*"), &values("bob"), &entry).await;
    let about = "A version that is not later than the one the server holds.";
    fixtures.case(world, "share-outdated", about, put(bob, 1, &first), &values("bob"), &[]).await;
    let about = "Somebody else shares the same meeting: an entry of their own, and the others are named.";
    let [token, project] = values("ada");
    fixtures.case(world, "share-same-meeting", about, put(ada, 1, &first), &[token, project, ("other_entry_id", &bobs)], &entry).await;

    let about = "An owner had removed it, or it was never shared: an update asked with If-Match does not put it back.";
    let ask = put(bob, 2, &meeting_file(WRITTEN, files::bare(2))).header("if-match", "*");
    fixtures.case(world, "share-not-shared", about, ask, &values("bob"), &[]).await;
    let about = "If-Match takes * alone.";
    let ask = put(bob, 1, &later).header("if-match", "\"sha256:00\"");
    fixtures.case(world, "share-invalid-request", about, ask, &values("bob"), &[]).await;
    let about = "A reader of the project shares nothing in it.";
    fixtures.case(world, "share-forbidden", about, put(cleo, 1, &first), &values("cleo"), &[]).await;
    let about = "A project the person may not read is as one that does not exist.";
    fixtures.case(world, "share-not-found", about, put(dan, 1, &first), &values("dan"), &[]).await;
    let about = "A file past the server's limit, refused before it is read.";
    let ask = request("PUT", path(2)).token(&bob.token).header("content-length", "33554433");
    fixtures.case(world, "share-too-large", about, ask, &values("bob"), &[]).await;

    let listed = files::manifest(KIND_MEETING, vec![files::id(2)]);
    let newer = Manifest { version: VERSION + 1, ..listed.clone() };
    let newer = files::Archive::of(&khairan_format::write(&newer, None, &[files::bare(2)]).unwrap());
    // Its header alone is looked at: what follows need not open.
    let mut protected = khairan_format::protect(&meeting_file(WRITTEN, files::bare(2)), "an invented password").unwrap();
    protected[21..].fill(b'-');
    let mut template = files::project();
    template.template.confidential = true;
    let confidential = files::manifest(KIND_PROJECT, vec![]);
    let titled = SharedMeeting { title: "Annual review of Bob".to_owned(), ..files::bare(2) };
    let ahead = Time::from_millis(i64::try_from((provider::NOW + 301) * 1000).unwrap()).rfc3339();
    for (name, about, file) in [
        (
            "share-invalid-file",
            "The file holds something a Khairan file does not: here sound. Any other fault of a file is answered this too.",
            files::Archive::of(&meeting_file(WRITTEN, files::bare(2))).with("recording.ogg", b"OggS, made up").bytes(),
        ),
        (
            "share-unsupported-format",
            "A file of a newer Khairan than the server reads, which may hold what this one does not know.",
            newer.with("drawings/1.svg", b"<svg/>").bytes(),
        ),
        ("share-protected-file", "A file protected by a password.", protected),
        (
            "share-confidential",
            "A confidential project is never shared, whatever route its file is sent to.",
            khairan_format::write(&confidential, Some(&template), &[]).unwrap(),
        ),
        (
            "share-excluded-title",
            "The title holds a word of the team settings' excluded_titles. The answer does not say which.",
            khairan_format::write(&listed, None, &[titled]).unwrap(),
        ),
        ("share-clock-ahead", "The file is dated more than five minutes after the server's clock.", meeting_file(&ahead, files::bare(2))),
    ] {
        fixtures.case(world, name, about, put(bob, 2, &file), &values("bob"), &[]).await;
    }

    the_entry_of_another(fixtures, &shared, &bobs, corrected).await;

    let (ada_actor, project) = (ada.actor, Id::parse(&shared.project).unwrap());
    let archive = move |tx: &khairan_server_store::Tx<'_>| tx.authorize(&ada_actor, project, Right::Manage)?.archive();
    world.data.run(move |store| store.transaction(Time::now(), archive)).await.unwrap();
    let about = "The project is archived: it takes nothing new.";
    fixtures.case(world, "share-archived", about, put(ada, 2, &first), &values("ada"), &[]).await;
    let about = "The person shared this meeting in another project: they move it, or withdraw it first.";
    let moved =
        move |store: &Store| store.transaction(Time::now(), |tx| Ok(tx.create_project(&ada_actor, "Ocelot")?.project().to_string()));
    let other = world.data.run(moved).await.unwrap();
    let ask = request("PUT", format!("/api/v1/projects/{other}/meetings/{}", files::id(1))).token(&ada.token).file(&later);
    let values = [("access_token", ada.token.as_str()), ("project_id", &other)];
    fixtures.case(world, "share-conflict", about, ask, &values, &[]).await;

    the_shares_a_server_cannot_take(fixtures).await;
}

/// A file of the project of two meetings and what it is about, or of its template alone.
fn project_file(exported_at: &str, meetings: &[SharedMeeting]) -> Vec<u8> {
    files::project_file(exported_at, &files::project(), meetings)
}

async fn the_project_files(fixtures: &mut Fixtures) {
    let shared = shared().await;
    let world = &shared.world;
    let (ada, bob, cleo, dan) = (&shared.ada, &shared.bob, &shared.cleo, &shared.dan);
    let path = format!("/api/v1/projects/{}/file", shared.project);
    let values = |person: &Person| [("access_token", person.token.clone()), ("project_id", shared.project.clone())];
    let put = |who: &Person, file: &[u8]| request("PUT", &path).token(&who.token).file(file);
    let get = |who: &Person| request("GET", &path).token(&who.token);
    async fn case(
        fixtures: &mut Fixtures,
        world: &World,
        name: &str,
        about: &str,
        ask: Request,
        values: [(&'static str, String); 2],
        learn: &[(&'static str, &str)],
    ) -> Answer {
        let values = values.each_ref().map(|(name, value)| (*name, value.as_str()));
        fixtures.case(world, name, about, ask, &values, learn).await
    }
    let learn = [("first_entry_id", "/meetings/0/id"), ("second_entry_id", "/meetings/1/id")];
    let whole = project_file(WRITTEN, &[files::full(1), files::full(2)]);

    let about = "The project has no template: no owner sent its file.";
    case(fixtures, world, "project-file-not-found", about, get(cleo), values(cleo), &[]).await;
    let about = "A contributor shares a whole project: its meetings are theirs, and the template is left aside.";
    let bobs = case(fixtures, world, "project-share-kept", about, put(bob, &whole), values(bob), &learn).await;
    let bobs = bobs.json()["meetings"][0]["id"].as_str().unwrap().to_owned();
    let about = "An owner shares it: the template is the project's now. Each meeting is answered as if sent alone.";
    let of_others = [learn[0], learn[1], ("other_entry_id", "/meetings/0/same_as/0"), ("another_entry_id", "/meetings/1/same_as/0")];
    let taken = case(fixtures, world, "project-share", about, put(ada, &whole), values(ada), &of_others).await;
    assert_eq!(taken.json()["meetings"][0]["same_as"], json!([bobs]));
    let about = "A project without a meeting: its template alone.";
    case(fixtures, world, "project-share-empty", about, put(ada, &project_file(WRITTEN, &[])), values(ada), &[]).await;
    let about = "One meeting is not later than the one the server holds: nothing of the project is shared.";
    let older = project_file("2026-12-22T08:00:00Z", &[files::full(3), files::full(1)]);
    case(fixtures, world, "project-share-outdated", about, put(ada, &older), values(ada), &[]).await;
    let about = "A meeting file where a project is shared.";
    let meeting = meeting_file(WRITTEN, files::bare(3));
    case(fixtures, world, "project-share-invalid-file", about, put(ada, &meeting), values(ada), &[]).await;
    let about = "A reader of the project shares nothing in it.";
    case(fixtures, world, "project-share-forbidden", about, put(cleo, &whole), values(cleo), &[]).await;

    let about = "The template, in the last project file that an owner sent, without its meetings.";
    let given = case(fixtures, world, "project-file", about, get(cleo), values(cleo), &[]).await;
    let etag = given.header("etag").unwrap().to_owned();
    let about = "The app holds this template already.";
    case(fixtures, world, "project-file-not-modified", about, get(cleo).header("if-none-match", etag), values(cleo), &[]).await;
    let about = "A project the person may not read is as one that does not exist.";
    case(fixtures, world, "project-file-not-found-to-others", about, get(dan), values(dan), &[]).await;

    // What the sync says of a template, once nothing else is in the project.
    let shared = self::shared().await;
    let (world, cleo) = (&shared.world, &shared.cleo);
    let file = request("PUT", format!("/api/v1/projects/{}/file", shared.project)).token(&shared.ada.token);
    let withdrawn = request("DELETE", format!("/api/v1/meetings/{}", shared.entry)).token(&shared.bob.token);
    let subscribed = request("PUT", format!("/api/v1/subscriptions/{}", shared.project)).token(&cleo.token);
    for (ask, status) in [(file.file(&project_file(WRITTEN, &[])), 200), (withdrawn, 204), (subscribed, 204)] {
        assert_eq!(send(world, &ask).await.status, status);
    }
    let person = cleo.id();
    let values =
        [("access_token", cleo.token.as_str()), ("server_id", &shared.server), ("person_id", &person), ("project_id", &shared.project)];
    let about = "A project with a template, whose etag is that of its file, and no meeting.";
    let ask = request("GET", "/api/v1/sync").token(&cleo.token);
    fixtures.case(world, "sync-template", about, ask, &values, &[("manifest_etag", "header:etag")]).await;
}

async fn the_moves(fixtures: &mut Fixtures) {
    let shared = shared_with(Setup { team_settings: Some(TEAM_SETTINGS), ..USUAL }).await;
    let world = &shared.world;
    let (ada, bob) = (shared.ada.actor, shared.bob.actor);
    let project = Id::parse(&shared.project).unwrap();
    let others = move |store: &Store| {
        store.transaction(Time::now(), |tx| {
            let projects = ["Ocelot", "Capybara", "Margay", "Pangolin"].map(|name| Ok(tx.create_project(&ada, name)?.project()));
            let [open, read, archived, full] = projects.map(|made: Result<Id, khairan_server_store::Error>| made.unwrap());
            for (project, role) in
                [(open, Role::Contributor), (read, Role::Reader), (archived, Role::Contributor), (full, Role::Contributor)]
            {
                tx.authorize(&ada, project, Right::Manage)?.grant(bob.person, role)?;
            }
            tx.authorize(&ada, archived, Right::Manage)?.archive()?;
            // Shared before the company excluded its title.
            let facts = MeetingFacts {
                share_id: Id::random()?,
                exported_at: Time::from_millis(1_797_000_000_000),
                transcript: false,
                started_at: None,
                ended_at: None,
                lasted_until: None,
            };
            let titled = SharedMeeting { title: "Annual review of Bob".to_owned(), ..files::bare(2) };
            let excluded = CheckedMeeting::for_tests(facts, meeting_file(WRITTEN, titled));
            let excluded = tx.authorize(&bob, project, Right::Contribute)?.share(&excluded)?.id;
            Ok([open, read, archived, full, excluded].map(|id| id.to_string()))
        })
    };
    let [open, read, archived, full, excluded] = world.data.run(others).await.unwrap();
    let good = request("PUT", format!("/api/v1/projects/{}/meetings/{}", shared.project, files::id(1)));
    let good = send(world, &good.token(&shared.bob.token).file(&meeting_file(WRITTEN, files::full(1)))).await;
    let entry = good.json()["id"].as_str().unwrap().to_owned();
    let database = rusqlite::Connection::open(world.folder().join("data").join("server.db")).unwrap();
    database
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
             INSERT INTO shared_meeting SELECT printf('10000000-0000-4000-8000-%012d', i), printf('20000000-0000-4000-8000-%012d', i), '{}',
                    '{full}', '{}', 0, 0, 0, 0, NULL, NULL, NULL FROM n;",
            shared.ada.id(),
            "0".repeat(64),
        ))
        .unwrap();
    for (name, about, who, entry, to) in [
        ("meeting-move-not-found", "A target the person may not read is as one that does not exist.", &shared.bob, &entry, files::id(404)),
        ("meeting-move-not-yours", "An owner moves what another shared only once they have left.", &shared.ada, &entry, open.clone()),
        ("meeting-move-forbidden", "The person only reads the project it would go to.", &shared.bob, &entry, read),
        ("meeting-move-archived", "The project it would go to is archived: it takes nothing new.", &shared.bob, &entry, archived),
        ("meeting-move-limit-reached", "The project it would go to has 2,000 meetings.", &shared.bob, &entry, full),
        (
            "meeting-move-excluded-title",
            "The company excluded a word of its title since it was shared: it enters no other project.",
            &shared.bob,
            &excluded,
            open.clone(),
        ),
        (
            "meeting-move",
            "Who shared the meeting moves it: it keeps its id, its file and who shared it.",
            &shared.bob,
            &entry,
            open.clone(),
        ),
        ("meeting-move-already-there", "It is in this project already.", &shared.bob, &entry, open),
    ] {
        let ask = request("POST", format!("/api/v1/meetings/{entry}/move")).token(&who.token).json(json!({ "project_id": to }));
        let values = [("access_token", who.token.as_str()), ("entry_id", entry), ("target_project_id", &to)];
        fixtures.case(world, name, about, ask, &values, &[]).await;
    }
}

/// `PUT /meetings/{entry}/file`, on what Bob shared.
async fn the_entry_of_another(fixtures: &mut Fixtures, shared: &Shared, entry: &str, meeting: SharedMeeting) {
    let (world, file) = (&shared.world, meeting_file("2026-12-22T11:00:00Z", meeting));
    let replace = |who: &Person| request("PUT", format!("/api/v1/meetings/{entry}/file")).token(&who.token).file(&file);
    let about = "A meeting the person may not read is as one that does not exist.";
    let values = [("access_token", shared.dan.token.as_str()), ("entry_id", entry)];
    fixtures.case(world, "meeting-replace-not-found", about, replace(&shared.dan), &values, &[]).await;
    let about = "An owner replaces what another shared only once they have left.";
    let values = [("access_token", shared.ada.token.as_str()), ("entry_id", entry)];
    fixtures.case(world, "meeting-replace-not-yours", about, replace(&shared.ada), &values, &[]).await;
    let (zoe, bob) = (administrator(world).await, shared.bob.actor.person);
    world.data.run(move |store| store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.close_account(bob))).await.unwrap();
    let about = "Who shared the meeting has left: an owner of the project updates it.";
    let learn = [("other_entry_id", "/same_as/0")];
    fixtures.case(world, "meeting-replace", about, replace(&shared.ada), &values, &learn).await;
}

async fn the_shares_a_server_cannot_take(fixtures: &mut Fixtures) {
    let share = |shared: &Shared, file: &[u8]| {
        request("PUT", format!("/api/v1/projects/{}/meetings/{}", shared.project, files::id(1))).token(&shared.bob.token).file(file)
    };
    fn values(shared: &Shared) -> [(&'static str, &str); 2] {
        [("access_token", &shared.bob.token), ("project_id", &shared.project)]
    }
    let (bare, full) = (meeting_file(WRITTEN, files::bare(1)), meeting_file(WRITTEN, files::full(1)));

    let without = shared_with(Setup { policy: "transcripts_allowed = false", ..USUAL }).await;
    let about = "The file holds a transcript, and this server takes none.";
    fixtures.case(&without.world, "share-transcript-forbidden", about, share(&without, &full), &values(&without), &[]).await;

    let small = shared_with(Setup { policy: "max_file_bytes = 1048576\nmax_person_mb = 1", ..USUAL }).await;
    let database = rusqlite::Connection::open(small.world.folder().join("data").join("server.db")).unwrap();
    database.execute("UPDATE shared_meeting SET size = 1048576", []).unwrap();
    let about = "What this person shares has reached the limit the company set. `limit` is person, project or server.";
    fixtures.case(&small.world, "share-storage-full", about, share(&small, &bare), &values(&small), &[]).await;

    let busy = shared_with(Setup { upload_turn: Duration::from_millis(200), ..USUAL }).await;
    let (ada, dan, project) = (busy.ada.actor, busy.dan.actor.person, Id::parse(&busy.project).unwrap());
    let joined = move |store: &Store| {
        let senders: Vec<Person> = (0..16).map(|n| sign_in(store, &format!("Sender {n}"))).collect();
        store.transaction(Time::now(), |tx| {
            for person in senders.iter().map(|sender| sender.actor.person).chain([dan]) {
                tx.authorize(&ada, project, Right::Manage)?.grant(person, Role::Contributor)?;
            }
            Ok(senders)
        })
    };
    let senders = busy.world.data.run(joined).await.unwrap();
    // Sixteen people with two files each, announced and never sent: all the room there is for ordinary files.
    let mut sending = Vec::new();
    for (who, n) in senders.iter().flat_map(|who| [(who, 1), (who, 2)]) {
        let (project, token) = (&busy.project, &who.token);
        let mut stream = TcpStream::connect(busy.world.address).await.unwrap();
        let head = format!(
            "PUT /api/v1/projects/{project}/meetings/{} HTTP/1.1\r\nHost: khairan.orbis.example\r\nAuthorization: Bearer {token}\r\n\
             Content-Length: 1048576\r\nExpect: 100-continue\r\n\r\n",
            files::id(n)
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        // The server asks for the body once the file has its room.
        let mut asked = [0; 12];
        stream.read_exact(&mut asked).await.unwrap();
        assert_eq!(&asked, b"HTTP/1.1 100");
        sending.push(stream);
    }
    let about = "The server has too many files in hand: nothing was shared, and the app tries again later.";
    let values = [("access_token", busy.dan.token.as_str()), ("project_id", &busy.project)];
    let ask = request("PUT", format!("/api/v1/projects/{}/meetings/{}", busy.project, files::id(1))).token(&busy.dan.token).file(&bare);
    fixtures.case(&busy.world, "share-unavailable", about, ask, &values, &[]).await;
}

async fn the_sync(fixtures: &mut Fixtures) {
    let shared = shared_with(Setup { team_settings: Some(TEAM_SETTINGS), ..USUAL }).await;
    let world = &shared.world;
    let (cleo, actor, project) = (&shared.cleo, shared.cleo.actor, shared.project.clone());
    let subscribed = move |store: &Store| {
        let project = Id::parse(&project).unwrap();
        store.transaction(Time::now(), |tx| tx.authorize(&actor, project, Right::Read)?.subscribe())?;
        // Two other computers of hers: a device asks once a minute.
        Ok([sign_in(store, "Cleo"), sign_in(store, "Cleo")])
    };
    let [second, third] = world.data.run(subscribed).await.unwrap();
    let person = cleo.id();
    let values = [
        ("access_token", cleo.token.as_str()),
        ("server_id", &shared.server),
        ("person_id", &person),
        ("project_id", &shared.project),
        ("entry_id", &shared.entry),
        ("share_id", &shared.share),
    ];
    let learn = [("manifest_etag", "header:etag")];
    let about = "Everything the person subscribed to and may read now.";
    let answer = fixtures.case(world, "sync", about, request("GET", "/api/v1/sync").token(&cleo.token), &values, &learn).await;
    let etag = answer.header("etag").unwrap().to_owned();

    let about = "A device asks once a minute at most.";
    fixtures.case(world, "sync-rate-limited", about, request("GET", "/api/v1/sync").token(&cleo.token), &values, &[]).await;
    let ask = request("GET", "/api/v1/sync").token(&second.token).header("if-none-match", &etag);
    let values = [("access_token", second.token.as_str()), ("manifest_etag", &etag)];
    fixtures.case(world, "sync-not-modified", "Nothing changed: nothing to do.", ask, &values, &[]).await;

    let (zoe, bob) = (administrator(world).await, shared.bob.actor.person);
    let erased = move |store: &Store| {
        store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.close_account(bob))?;
        store.erase_person(Time::now(), &zoe, bob)
    };
    world.data.run(erased).await.unwrap();
    let values = [
        ("access_token", third.token.as_str()),
        ("server_id", &shared.server),
        ("person_id", &person),
        ("project_id", &shared.project),
        ("entry_id", &shared.entry),
        ("share_id", &shared.share),
    ];
    let about = "Who shared the meeting left, and the company had their name erased.";
    let ask = request("GET", "/api/v1/sync").token(&third.token);
    fixtures.case(world, "sync-former-member", about, ask, &values, &learn).await;
}

async fn the_team_settings(fixtures: &mut Fixtures) {
    let settings = shared_with(Setup { team_settings: Some(TEAM_SETTINGS), ..USUAL }).await;
    let dan = &settings.dan.token;
    let values = [("access_token", dan.as_str())];
    let ask = || request("GET", "/api/v1/team-settings?format=1").token(dan);
    let about = "The company's settings, for anybody signed in.";
    let answer = fixtures.case(&settings.world, "team-settings", about, ask(), &values, &[]).await;
    let held = ask().header("if-none-match", answer.header("etag").unwrap());
    let about = "The app holds these settings already.";
    fixtures.case(&settings.world, "team-settings-not-modified", about, held, &values, &[]).await;

    let none = shared().await;
    let dan = &none.dan.token;
    let ask = request("GET", "/api/v1/team-settings?format=1").token(dan);
    let about = "The company set no team settings.";
    fixtures.case(&none.world, "team-settings-not-found", about, ask, &[("access_token", dan)], &[]).await;
}

/// The files of the server's sources, one after the other.
fn sources() -> String {
    let mut folders = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut code = String::new();
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => folders.push(path),
                false => code.push_str(&fs::read_to_string(path).unwrap()),
            }
        }
    }
    code
}

/// The method and pattern of every route of the app's door that the sources declare.
fn app_routes() -> Vec<(&'static str, String)> {
    let code = sources();
    let constant = |name: &str| {
        let declared = code.split(&format!("const {name}: &str = \"")).nth(1);
        declared.unwrap_or_else(|| panic!("a route is named by {name}, which is not a constant of text")).split('"').next().unwrap()
    };
    let mut routes = Vec::new();
    for after in code.split(".route(").skip(1) {
        // To the parenthesis that closes `.route(`.
        let mut open = 1;
        let call: String = after
            .chars()
            .take_while(|c| {
                open += i32::from(*c == '(') - i32::from(*c == ')');
                open > 0
            })
            .collect();
        let (path, methods) = call.trim_start().split_once(',').unwrap();
        let path = match path.strip_prefix('"') {
            Some(text) => text.trim_end_matches('"'),
            None => constant(path),
        };
        // `/sign-in` and `/web` are the pages' door.
        // And the consent page, with its style, is the person's browser's, not the app's.
        let the_browsers = ["/oauth/consent", "/oauth/consent.css"].contains(&path);
        if !path.starts_with("/api/v1") && !path.starts_with("/oauth") || the_browsers {
            continue;
        }
        let methods = format!(" {}", methods.trim_start());
        let before = routes.len();
        for (method, declared) in [("GET", "get"), ("POST", "post"), ("PUT", "put"), ("DELETE", "delete"), ("PATCH", "patch")] {
            if methods.starts_with(&format!(" {declared}(")) || methods.contains(&format!(".{declared}(")) {
                routes.push((method, path.to_owned()));
            }
        }
        assert!(routes.len() > before, "no method read for {path}: {methods}");
    }
    assert!(routes.len() >= 14, "{routes:?}");
    routes
}

fn is_of(path: &str, pattern: &str) -> bool {
    let path = path.split('?').next().unwrap();
    let (path, pattern): (Vec<_>, Vec<_>) = (path.split('/').collect(), pattern.split('/').collect());
    path.len() == pattern.len() && path.iter().zip(&pattern).all(|(part, wanted)| wanted.starts_with('{') || part == wanted)
}

/// What the files as a whole lack.
fn missing(files: &[Value]) -> Vec<String> {
    let mut wrong = Vec::new();
    for (method, pattern) in app_routes() {
        let played =
            |file: &&Value| file["request"]["method"] == method && is_of(file["request"]["path"].as_str().unwrap_or_default(), &pattern);
        if !files.iter().any(|file| played(&file)) {
            wrong.push(format!("no fixture for the route {method} {pattern}"));
        }
    }

    let mut answered = BTreeSet::new();
    for file in files {
        let (error, status) = (&file["answer"]["body"]["error"], file["answer"]["status"].as_u64());
        if let Some(code) = error["code"].as_str() {
            answered.insert(code.to_owned());
            if !CODES.iter().any(|(known, expected)| *known == code && status == Some(u64::from(*expected))) {
                wrong.push(format!("the contract has no `{code}` with status {status:?}"));
            }
        } else if let Some(code) = error.as_str() {
            answered.insert(format!("oauth {code}"));
        }
    }
    for (code, _) in CODES {
        if !answered.contains(*code) {
            wrong.push(format!("no fixture for the code `{code}`"));
        }
    }
    if !answered.contains("oauth invalid_grant") {
        wrong.push("no fixture for `invalid_grant`".to_owned());
    }

    // A code that `api.rs` or `upload.rs` starts to answer is one of the contract's.
    let api =
        include_str!("../src/api.rs").to_owned() + &include_str!("../src/api/upload.rs").replace("unprocessable(\"", "StatusCode::A, \"");
    for after in api.split("StatusCode::").skip(1) {
        let name = after.trim_start_matches(|c: char| c.is_ascii_uppercase() || c == '_');
        let Some(code) = name.strip_prefix(", \"").and_then(|rest| rest.split('"').next()) else { continue };
        if !CODES.iter().any(|(known, _)| *known == code) && !PAGES_ONLY.contains(&code) {
            wrong.push(format!("`api.rs` answers `{code}`, which the contract does not name"));
        }
    }
    wrong
}

#[tokio::test]
async fn the_server_answers_as_the_contract_fixtures_say() {
    let write = std::env::var_os("KHAIRAN_WRITE_FIXTURES").is_some();
    assert!(!(write && std::env::var_os("CI").is_some()), "the fixtures are never written in CI");
    let mut fixtures = Fixtures { write, played: BTreeSet::new(), wrong: Vec::new() };
    finding_the_server(&mut fixtures).await;
    the_sign_in(&mut fixtures).await;
    the_tokens(&mut fixtures).await;
    the_person(&mut fixtures).await;
    the_projects(&mut fixtures).await;
    the_subscriptions(&mut fixtures).await;
    the_files(&mut fixtures).await;
    the_shares(&mut fixtures).await;
    the_project_files(&mut fixtures).await;
    the_moves(&mut fixtures).await;
    the_sync(&mut fixtures).await;
    the_team_settings(&mut fixtures).await;

    let mut files = Vec::new();
    for entry in fs::read_dir(folder()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|kind| kind == "json") {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !fixtures.played.contains(&name) {
                fixtures.wrong.push(format!("{name} is played by no case"));
            }
            files.push(serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap());
        }
    }
    fixtures.wrong.extend(missing(&files));
    assert!(fixtures.wrong.is_empty(), "{}", fixtures.wrong.join("\n\n"));
}
