//! The app signs in: the real service on a loopback port, the fake provider, and somebody who plays
//! the app and its browser, honestly or not.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::Folder;
use khairan_server::api::app;
use khairan_server::config::load;
use khairan_server::data::Data;
use khairan_server::http::{Info, Limits, Log, serve};
use khairan_server::oauth::{self, Clock};
use khairan_server::sign_in::{Provider, outbound};
use khairan_server_outbound::Resolve;
use khairan_server_store::{Actor, Error, Right, Store, Time};
use provider::{CLIENT_ID, Discovery, Fake, Key, NOW, SECRET, TokenEndpoint};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const ORIGIN: &str = "https://khairan.orbis.example";
const REDIRECT: &str = "http://127.0.0.1:49152/callback";
const VERIFIER: &str = "made-up-verifier-of-the-app-000000000000000";
const STATE: &str = "made-up-state-of-the-app";
const COOKIE: &str = "__Host-khairan-sign-in";
const BEHIND_PROXY: &str = "[reverse_proxy]\naddresses = [\"127.0.0.1\"]";

struct Setup {
    name: &'static str,
    proxy: &'static str,
    access: &'static str,
}

const USUAL: Setup = Setup { name: "Orbis", proxy: BEHIND_PROXY, access: "admin_group = \"khairan-admins\"" };

struct World {
    fake: Fake,
    address: SocketAddr,
    data: Data,
    server_id: String,
    /// Seconds since [`NOW`].
    passed: Arc<AtomicU64>,
    lines: Arc<Mutex<Vec<String>>>,
    _folder: Folder,
}

async fn world() -> World {
    world_with(USUAL).await
}

async fn world_with(setup: Setup) -> World {
    let fake = provider::start(Key::ec("first")).await;
    let folder = Folder::new();
    let data = folder.dir("data", 0o700);
    let authority = folder.file("authority.pem", &fake.authority_pem, 0o644);
    let text = format!(
        r#"data_dir = "{}"
public_url = "{ORIGIN}"
name = '{}'
listen = "127.0.0.1:8080"
{}

[identity_provider]
issuer = "{}"
client_id = "{CLIENT_ID}"
ca_file = "{}"

[access]
{}
"#,
        data.display(),
        setup.name,
        setup.proxy,
        fake.issuer,
        authority.display(),
        setup.access,
    );
    let config = load(&folder.file("config.toml", &text, 0o600), Some(SECRET.into())).unwrap();
    let loopback: Resolve = Arc::new(|_host: &str, port| Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))]));
    let client = outbound(&config, khairan_server_outbound::Limits::default()).unwrap().resolving_with(loopback);
    let store = Store::open(&config.data_dir).unwrap();

    let passed = Arc::new(AtomicU64::new(0));
    let since = passed.clone();
    let clock: Clock = Arc::new(move || UNIX_EPOCH + Duration::from_secs(NOW + since.load(Ordering::SeqCst)));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: Log = Arc::new(move |line| sink.lock().unwrap().push(line));
    let info = Info {
        server_id: store.server_id().to_string(),
        name: config.name.clone(),
        public_url: config.public_url.clone(),
        policy: config.policy,
    };
    let data = Data::new(store);
    let sign_in = oauth::router(&config, Provider::new(&config, client), data.clone(), log.clone(), clock);
    let limits = Limits::default();
    let app = app(&info, data.clone(), sign_in, &limits, log);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, app, None, limits, std::future::pending()));
    World { fake, address, data, server_id: info.server_id, passed, lines, _folder: folder }
}

struct Answer {
    status: u16,
    head: String,
    body: String,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| Value::String(self.body.clone()))
    }

    /// A parameter of the address the browser is sent to.
    fn sent(&self, name: &str) -> Option<String> {
        let (_, query) = self.header("location")?.split_once('?')?;
        query.split('&').find_map(|pair| pair.strip_prefix(&format!("{name}="))).map(str::to_owned)
    }

    fn cookie(&self) -> Option<&str> {
        self.header("set-cookie")?.split(';').next()
    }

    /// The one page of ours: nothing redirects, runs or loads from it.
    fn assert_page(&self, status: u16) {
        assert_eq!(self.status, status, "{}", self.body);
        assert_eq!(self.header("location"), None);
        assert_eq!(self.header("content-type"), Some("text/html; charset=utf-8"));
        assert!(self.header("content-security-policy").unwrap().starts_with("default-src 'none';"));
        for forbidden in ["<script", "<style", "<link", "<img", "http:", "https:"] {
            assert!(!self.body.contains(forbidden), "{forbidden} in {}", self.body);
        }
    }

    fn assert_oauth(&self, status: u16, error: &str) {
        assert_eq!((self.status, self.json()["error"].as_str()), (status, Some(error)), "{}", self.body);
        assert_eq!(self.header("cache-control"), Some("no-store"));
    }
}

impl World {
    async fn send(&self, method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        let mut request = format!("{method} {target} HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n");
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        if method == "POST" {
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        request.push_str(body);
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        // A server that refuses early may close before everything is written.
        let _ = stream.write_all(request.as_bytes()).await;
        let mut all = Vec::new();
        let _ = stream.read_to_end(&mut all).await;
        let all = String::from_utf8_lossy(&all).into_owned();
        let (head, body) = all.split_once("\r\n\r\n").expect("no answer");
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        Answer { status, head: head.to_owned(), body: body.to_owned() }
    }

    async fn get(&self, target: &str, headers: &[(&str, &str)]) -> Answer {
        self.send("GET", target, headers, "").await
    }

    async fn post(&self, path: &str, fields: &[(&str, &str)], headers: &[(&str, &str)]) -> Answer {
        let mut all = vec![("Content-Type", "application/x-www-form-urlencoded")];
        all.extend_from_slice(headers);
        self.send("POST", path, &all, &form(fields)).await
    }

    /// Starts a sign-in as the app does: the answer of `/oauth/authorize`.
    async fn authorize(&self, headers: &[(&str, &str)]) -> Answer {
        self.get(&format!("/oauth/authorize?{}", form(&asked())), headers).await
    }

    /// From a started sign-in, through the provider: what the browser is told to fetch next.
    async fn through_provider(&self, started: &Answer) -> String {
        let back = self.fake.browse(started.header("location").expect("not sent to the provider")).await;
        format!("/oauth/callback?code={}&state={}", back["code"], back["state"])
    }

    /// A whole trip of a browser: the server's code for the app.
    async fn code(&self) -> String {
        let started = self.authorize(&[]).await;
        let callback = self.through_provider(&started).await;
        let back = self.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
        back.sent("code").unwrap_or_else(|| panic!("no code: {}", back.head))
    }

    async fn exchange(&self, code: &str) -> Answer {
        self.post("/oauth/token", &exchange_of(code), &[]).await
    }

    async fn refresh(&self, token: &str, headers: &[(&str, &str)]) -> Answer {
        self.post("/oauth/token", &[("grant_type", "refresh_token"), ("refresh_token", token)], headers).await
    }

    /// A whole sign-in: the access and refresh tokens.
    async fn sign_in(&self) -> (String, String) {
        let answer = self.exchange(&self.code().await).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        pair(&answer)
    }

    fn pass(&self, seconds: u64) {
        let passed = self.passed.fetch_add(seconds, Ordering::SeqCst) + seconds;
        let now = NOW + passed;
        self.fake.behave(|b| b.claim_changes = json!({ "iat": now, "exp": now + 300 }));
    }

    fn now(&self) -> Time {
        Time::from_millis(i64::try_from((NOW + self.passed.load(Ordering::SeqCst)) * 1000).unwrap())
    }

    /// Who an access token belongs to, if it still opens anything.
    async fn actor(&self, access_token: &str) -> Option<Actor> {
        let (now, token) = (self.now(), access_token.to_owned());
        self.data.run(move |store| store.authenticate(now, &token)).await.ok()
    }

    async fn opens(&self, access_token: &str) -> bool {
        self.actor(access_token).await.is_some()
    }

    async fn administers(&self, access_token: &str) -> bool {
        let (actor, now) = (self.actor(access_token).await.unwrap(), self.now());
        let asked = self.data.run(move |store| store.transaction(now, |tx| tx.administrator(&actor).map(|_| ()))).await;
        !matches!(asked, Err(Error::Forbidden))
    }

    async fn people_signed_in(&self) -> usize {
        let log = self.data.run(|store| {
            let mut out = Vec::new();
            store.export_audit(&mut out)?;
            Ok(String::from_utf8_lossy(&out).into_owned())
        });
        log.await.unwrap().matches("\"signed_in\"").count()
    }
}

fn form(fields: &[(&str, &str)]) -> String {
    let encoded = |text: &str| {
        text.bytes()
            .map(|b| match b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                true => char::from(b).to_string(),
                false => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    fields.iter().map(|(name, value)| format!("{name}={}", encoded(value))).collect::<Vec<_>>().join("&")
}

fn challenge() -> &'static str {
    static CHALLENGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CHALLENGE.get_or_init(|| URL_SAFE_NO_PAD.encode(digest(&SHA256, VERIFIER.as_bytes())))
}

/// What the app asks at the authorization endpoint.
fn asked() -> Vec<(&'static str, &'static str)> {
    vec![
        ("response_type", "code"),
        ("client_id", "khairan-app"),
        ("redirect_uri", REDIRECT),
        ("state", STATE),
        ("code_challenge", challenge()),
        ("code_challenge_method", "S256"),
    ]
}

fn changed<'a>(mut fields: Vec<(&'a str, &'a str)>, name: &'a str, value: &'a str) -> Vec<(&'a str, &'a str)> {
    let field = fields.iter_mut().find(|(n, _)| *n == name).unwrap();
    field.1 = value;
    fields
}

fn exchange_of(code: &str) -> Vec<(&str, &str)> {
    vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", REDIRECT),
        ("client_id", "khairan-app"),
        ("code_verifier", VERIFIER),
        ("device_name", "Khairan (Linux)"),
    ]
}

fn pair(answer: &Answer) -> (String, String) {
    let text = |name: &str| answer.json()[name].as_str().unwrap().to_owned();
    (text("access_token"), text("refresh_token"))
}

#[tokio::test]
async fn an_app_signs_in_refreshes_and_signs_out() {
    let world = world().await;
    // The API reads the system's clock: the tokens made here must be good by it.
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    let started = world.authorize(&[]).await;
    assert_eq!(started.status, 303, "{}", started.body);
    assert!(started.header("location").unwrap().starts_with(&world.fake.issuer));
    let cookie = started.header("set-cookie").unwrap();
    assert!(cookie.starts_with(&format!("{COOKIE}=")), "{cookie}");
    for attribute in ["; Path=/", "; Secure", "; HttpOnly", "; SameSite=Lax", "; Max-Age=600"] {
        assert!(cookie.contains(attribute), "{cookie}");
    }

    let callback = world.through_provider(&started).await;
    let back = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    assert_eq!(back.status, 303, "{}", back.body);
    assert!(back.header("location").unwrap().starts_with(&format!("{REDIRECT}?")));
    assert_eq!(back.sent("state").as_deref(), Some(STATE));
    assert!(back.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert!(back.body.is_empty());
    // Nobody is recorded until the app has shown its verifier.
    assert_eq!(world.people_signed_in().await, 0);

    let tokens = world.exchange(&back.sent("code").unwrap()).await;
    assert_eq!(tokens.status, 200, "{}", tokens.body);
    assert_eq!(tokens.header("cache-control"), Some("no-store"));
    assert_eq!(tokens.header("content-type"), Some("application/json"));
    let body = tokens.json();
    assert_eq!((body["token_type"].as_str(), body["expires_in"].as_u64()), (Some("Bearer"), Some(900)));
    assert_eq!(body["device_id"].as_str().map(str::len), Some(36));
    let (access, refresh) = pair(&tokens);
    assert!(world.opens(&access).await);
    let me = world.get("/api/v1/me", &[("Authorization", &format!("Bearer {access}"))]).await;
    assert_eq!(me.status, 200, "{}", me.body);

    let rotated = world.refresh(&refresh, &[]).await;
    assert_eq!(rotated.status, 200, "{}", rotated.body);
    assert_eq!(rotated.json()["device_id"], body["device_id"]);
    let (next_access, next_refresh) = pair(&rotated);
    assert!(world.opens(&next_access).await && !world.opens(&access).await);

    let signed_out = world.post("/oauth/revoke", &[("token", &next_refresh)], &[]).await;
    assert_eq!((signed_out.status, signed_out.body.as_str()), (200, ""));
    assert!(!world.opens(&next_access).await);
    world.refresh(&next_refresh, &[]).await.assert_oauth(400, "invalid_grant");
    assert_eq!(world.post("/oauth/revoke", &[("token", "nothing-known")], &[]).await.status, 200);
    world.post("/oauth/revoke", &[], &[]).await.assert_oauth(400, "invalid_request");
}

#[tokio::test]
async fn a_reused_refresh_token_revokes_the_device() {
    let world = world().await;
    let (_, first) = world.sign_in().await;
    let (access, second) = pair(&world.refresh(&first, &[]).await);
    world.refresh(&first, &[]).await.assert_oauth(400, "invalid_grant");
    world.refresh(&second, &[]).await.assert_oauth(400, "invalid_grant");
    assert!(!world.opens(&access).await);
}

/// Someone starts a sign-in and has another person finish it: the code would reach that person's
/// app, signed in as whoever started. Only the browser that started a trip ends it.
#[tokio::test]
async fn only_the_browser_that_started_a_sign_in_ends_it() {
    let world = world().await;
    let theirs = world.authorize(&[]).await;
    let callback = world.through_provider(&theirs).await;
    let another = world.authorize(&[]).await;
    let forged = format!("{COOKIE}={}", "a".repeat(43));
    for cookie in [None, Some(another.cookie().unwrap()), Some(forged.as_str()), Some("unrelated=1")] {
        let headers: Vec<_> = cookie.map(|cookie| ("Cookie", cookie)).into_iter().collect();
        let answer = world.get(&callback, &headers).await;
        answer.assert_page(400);
        assert_eq!(answer.header("set-cookie"), None);
    }
    assert_eq!(world.fake.seen(|s| s.token_requests), 0);
    // Nor did those attempts take the trip from who started it, who then ends it once.
    let cookies = format!("unrelated=1; {}", theirs.cookie().unwrap());
    assert_eq!(world.get(&callback, &[("Cookie", &cookies)]).await.status, 303);
    world.get(&callback, &[("Cookie", &cookies)]).await.assert_page(400);
}

#[tokio::test]
async fn a_sign_in_that_takes_more_than_ten_minutes_is_started_again() {
    let world = world().await;
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    world.pass(600);
    world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await.assert_page(400);
}

#[tokio::test]
async fn a_client_or_a_redirect_address_that_is_not_the_apps_is_never_redirected_to() {
    let world = world().await;
    let ask = |fields: Vec<(&str, &str)>| format!("/oauth/authorize?{}", form(&fields));
    let mut refused = vec![
        ask(changed(asked(), "client_id", "another-app")),
        format!("{}&client_id=khairan-app", ask(asked())),
        format!("{}&{}", ask(asked()), form(&[("redirect_uri", "http://elsewhere.example/callback")])),
        ask(asked().into_iter().filter(|(name, _)| *name != "redirect_uri").collect()),
        format!("{}&x=%zz", ask(asked())),
    ];
    for address in [
        "http://127.0.0.1.elsewhere.example:49152/callback",
        "http://127.0.0.1.elsewhere.example/callback",
        "http://localhost:49152/callback",
        "http://[::1]:49152/callback",
        "http://lea@127.0.0.1:49152/callback",
        "http://127.0.0.1:49152@elsewhere.example/callback",
        "https://127.0.0.1:49152/callback",
        "HTTP://127.0.0.1:49152/callback",
        "http://127.0.0.1/callback",
        "http://127.0.0.1:/callback",
        "http://127.0.0.1:0/callback",
        "http://127.0.0.1:65536/callback",
        "http://127.0.0.1:049152/callback",
        "http://127.0.0.1:+80/callback",
        "http://127.0.0.1:49152/callback/",
        "http://127.0.0.1:49152/callback?to=elsewhere",
        "http://127.0.0.1:49152/callback#part",
        "http://127.0.0.1:49152/other",
    ] {
        refused.push(ask(changed(asked(), "redirect_uri", address)));
    }
    for target in &refused {
        let answer = world.get(target, &[]).await;
        answer.assert_page(400);
        assert_eq!(answer.header("set-cookie"), None, "{target}");
    }
    assert_eq!(world.fake.seen(|s| s.discovery_reads), 0);
}

#[tokio::test]
async fn any_other_mistake_goes_back_to_the_app_as_oauth_says() {
    let world = world().await;
    let ask = |fields: Vec<(&str, &str)>| format!("/oauth/authorize?{}", form(&fields));
    let long = "s".repeat(1025);
    let without = |name: &str| ask(asked().into_iter().filter(|(n, _)| *n != name).collect());
    for (target, error, with_state) in [
        (ask(changed(asked(), "response_type", "token")), "unsupported_response_type", true),
        (without("response_type"), "invalid_request", true),
        (ask(changed(asked(), "code_challenge_method", "plain")), "invalid_request", true),
        (without("code_challenge_method"), "invalid_request", true),
        (without("code_challenge"), "invalid_request", true),
        (ask(changed(asked(), "code_challenge", "too-short")), "invalid_request", true),
        (ask(changed(asked(), "code_challenge", &"*".repeat(43))), "invalid_request", true),
        (format!("{}&scope=a&scope=b", ask(asked())), "invalid_request", true),
        (without("state"), "invalid_request", false),
        (ask(changed(asked(), "state", "")), "invalid_request", false),
        (ask(changed(asked(), "state", &long)), "invalid_request", false),
        (ask(changed(asked(), "state", "a\r\nb")), "invalid_request", false),
        (format!("{}&state=another", ask(asked())), "invalid_request", false),
    ] {
        let answer = world.get(&target, &[]).await;
        assert_eq!(answer.status, 303, "{target}");
        assert!(answer.header("location").unwrap().starts_with(&format!("{REDIRECT}?")), "{target}");
        assert_eq!(answer.sent("error").as_deref(), Some(error), "{target}");
        assert_eq!(answer.sent("state").is_some(), with_state, "{target}");
        assert_eq!(answer.header("set-cookie"), None);
    }
    // A state no request of the app holds is not even read.
    let huge = world.get(&ask(changed(asked(), "state", &"s".repeat(100 * 1024))), &[]).await;
    assert!((400..500).contains(&huge.status), "{}", huge.head);
    assert_eq!(huge.header("location"), None);
}

/// A company's name reaches the page as text, whatever it holds, in the reader's language.
#[tokio::test]
async fn the_page_is_in_french_or_english_and_escapes_the_name() {
    let world = world_with(Setup { name: "Orbis <b> & \"co\"", ..USUAL }).await;
    let page = |language: &'static str| {
        let headers = if language.is_empty() { Vec::new() } else { vec![("Accept-Language", language)] };
        let world = &world;
        async move { world.get("/oauth/authorize", &headers).await }
    };
    for (language, word) in [
        ("", "lang=\"en\""),
        ("de-DE, de;q=0.9", "lang=\"en\""),
        ("fr-FR,fr;q=0.9,en;q=0.8", "lang=\"fr\""),
        ("en-GB,en;q=0.9,fr;q=0.8", "lang=\"en\""),
        ("de, fr;q=0.5", "lang=\"fr\""),
        ("en;q=0.2, fr;q=0.7", "lang=\"fr\""),
    ] {
        let answer = page(language).await;
        answer.assert_page(400);
        assert!(answer.body.contains(word), "{language}: {}", answer.body);
        assert!(answer.body.contains("Orbis &lt;b&gt; &amp; &quot;co&quot;"), "{}", answer.body);
    }
}

#[tokio::test]
async fn a_code_is_worthless_without_its_verifier_its_address_and_its_client() {
    let world = world().await;
    let other = "another-verifier-of-somebody-else-000000000";
    for (name, value) in [("code_verifier", other), ("redirect_uri", "http://127.0.0.1:49153/callback"), ("client_id", "another-app")] {
        let code = world.code().await;
        let answer = world.post("/oauth/token", &changed(exchange_of(&code), name, value), &[]).await;
        let expected = if name == "client_id" { "invalid_client" } else { "invalid_grant" };
        answer.assert_oauth(400, expected);
        if name != "client_id" {
            // Presented wrongly, it is spent.
            world.exchange(&code).await.assert_oauth(400, "invalid_grant");
        }
    }
    assert_eq!(world.people_signed_in().await, 0);
}

#[tokio::test]
async fn a_code_serves_once_and_a_second_use_revokes_what_the_first_gave() {
    let world = world().await;
    let code = world.code().await;
    let (access, refresh) = pair(&world.exchange(&code).await);
    world.exchange(&code).await.assert_oauth(400, "invalid_grant");
    assert!(!world.opens(&access).await);
    world.refresh(&refresh, &[]).await.assert_oauth(400, "invalid_grant");
}

#[tokio::test]
async fn a_code_lasts_one_minute() {
    let world = world().await;
    let code = world.code().await;
    world.pass(60);
    world.exchange(&code).await.assert_oauth(400, "invalid_grant");
}

#[tokio::test]
async fn a_token_request_that_is_not_as_oauth_says_is_refused() {
    let world = world().await;
    let code = world.code().await;
    let good = form(&exchange_of(&code));
    for content_type in ["application/json", "text/plain", "multipart/form-data"] {
        world.send("POST", "/oauth/token", &[("Content-Type", content_type)], &good).await.assert_oauth(400, "invalid_request");
    }
    world.send("POST", "/oauth/token", &[], &good).await.assert_oauth(400, "invalid_request");
    let kind = [("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")];
    for body in [format!("{good}&code={code}"), format!("{good}&grant_type=refresh_token"), "grant_type=%ff".to_owned()] {
        world.send("POST", "/oauth/token", &kind, &body).await.assert_oauth(400, "invalid_request");
    }
    for name in ["grant_type", "code", "redirect_uri", "client_id", "code_verifier", "device_name"] {
        let fields: Vec<_> = exchange_of(&code).into_iter().filter(|(n, _)| *n != name).collect();
        world.post("/oauth/token", &fields, &[]).await.assert_oauth(400, "invalid_request");
    }
    let long = "d".repeat(201);
    for (name, value) in [("code_verifier", "short"), ("device_name", long.as_str()), ("device_name", "")] {
        world.post("/oauth/token", &changed(exchange_of(&code), name, value), &[]).await.assert_oauth(400, "invalid_request");
    }
    world.post("/oauth/token", &[("grant_type", "password")], &[]).await.assert_oauth(400, "unsupported_grant_type");
    let large = format!("{good}&padding={}", "p".repeat(70 * 1024));
    assert_eq!(world.send("POST", "/oauth/token", &kind, &large).await.status, 413);
    assert_eq!(world.get("/oauth/token", &[]).await.status, 405);
    // None of this spent the code.
    assert_eq!(world.send("POST", "/oauth/token", &kind, &good).await.status, 200);
}

#[tokio::test]
async fn a_closed_account_is_said_to_its_refresh_token_as_the_contract_says() {
    let world = world().await;
    let (access, refresh) = world.sign_in().await;
    // Lea is in the group that administers the server, and closes her own account.
    let (actor, now) = (world.actor(&access).await.unwrap(), world.now());
    world.data.run(move |store| store.transaction(now, |tx| tx.administrator(&actor)?.close_account(actor.person))).await.unwrap();
    let answer = world.refresh(&refresh, &[]).await;
    answer.assert_oauth(400, "invalid_grant");
    assert_eq!(
        answer.json(),
        json!({ "error": "invalid_grant", "account": "closed", "server_id": world.server_id,
                "person_id": actor.person.to_string() })
    );
    // And she cannot sign in again.
    world.exchange(&world.code().await).await.assert_oauth(400, "invalid_grant");
}

#[tokio::test]
async fn the_administrator_group_is_followed_at_each_sign_in() {
    let world = world().await;
    // Somebody else, outside the group, makes a project.
    world.fake.behave(|b| b.claim_changes = json!({ "sub": "9c1d", "groups": ["staff"] }));
    let (theirs, now) = (world.actor(&world.sign_in().await.0).await.unwrap(), world.now());
    let project = world.data.run(move |store| store.transaction(now, |tx| Ok(tx.create_project(&theirs, "Atlas")?.project())));
    let project = project.await.unwrap();
    world.fake.behave(|b| b.claim_changes = json!({}));

    let (access, _) = world.sign_in().await;
    assert!(world.administers(&access).await);
    // G6: the role the group gives opens no project.
    let actor = world.actor(&access).await.unwrap();
    let read = world.data.run(move |store| store.transaction(now, |tx| tx.authorize(&actor, project, Right::Read).map(|_| ())));
    assert!(matches!(read.await, Err(Error::NotFound)));
    world.fake.behave(|b| b.claim_changes = json!({ "groups": ["staff"] }));
    assert!(!world.administers(&world.sign_in().await.0).await);
}

#[tokio::test]
async fn a_sign_in_lasts_what_the_configuration_says() {
    let world = world_with(Setup { access: "sign_in_days = 1", ..USUAL }).await;
    let (_, refresh) = world.sign_in().await;
    world.pass(24 * 3600 - 1);
    let (_, refresh) = pair(&world.refresh(&refresh, &[]).await);
    world.pass(1);
    world.refresh(&refresh, &[]).await.assert_oauth(400, "invalid_grant");
}

#[tokio::test]
async fn a_sign_in_the_provider_or_the_configuration_refuses_goes_back_to_the_app() {
    let world = world_with(Setup { access: "allowed_groups = [\"board\"]", ..USUAL }).await;
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    let answer = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    assert_eq!(answer.sent("error").as_deref(), Some("access_denied"), "{}", answer.head);
    assert_eq!(answer.sent("state").as_deref(), Some(STATE));
    assert_eq!(answer.sent("code"), None);
    assert!(world.lines.lock().unwrap().iter().any(|line| line.contains("access.allowed_groups")));
    // The trip is gone whatever happened.
    world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await.assert_page(400);
}

#[tokio::test]
async fn a_provider_that_is_down_is_told_to_the_app() {
    let world = world().await;
    world.fake.behave(|b| b.discovery = Discovery::Down);
    let answer = world.authorize(&[]).await;
    assert_eq!(answer.sent("error").as_deref(), Some("temporarily_unavailable"), "{}", answer.head);
    assert_eq!(answer.header("set-cookie"), None);
}

#[tokio::test]
async fn starting_sign_ins_is_limited_for_each_client_address() {
    let world = world().await;
    let from = |address: &'static str| [("X-Forwarded-For", address)];
    for _ in 0..300 {
        assert_eq!(world.authorize(&from("2001:db8::1")).await.status, 303);
    }
    // The same /64 is the same client.
    let limited = world.authorize(&from("2001:db8::ffff:2")).await;
    limited.assert_page(429);
    assert_eq!(limited.header("retry-after"), Some("60"));
    assert_eq!(limited.header("set-cookie"), None);
    assert_eq!(world.authorize(&from("192.0.2.1")).await.status, 303);
    world.pass(60);
    assert_eq!(world.authorize(&from("2001:db8::1")).await.status, 303);
}

/// A company's offices often reach the server through one address, and come back on the same
/// morning.
#[tokio::test]
async fn an_office_behind_one_address_signs_in_within_two_minutes() {
    let world = world().await;
    let office = [("X-Forwarded-For", "192.0.2.1")];
    let mut started = Vec::new();
    for person in 0..200 {
        if person % 4 == 0 {
            world.pass(1);
        }
        let trip = world.authorize(&office).await;
        assert_eq!(trip.status, 303, "person {person}");
        started.push(trip);
    }
    for (person, trip) in started.iter().enumerate() {
        world.fake.behave(|b| b.claim_changes["sub"] = json!(format!("person-{person}")));
        let callback = world.through_provider(trip).await;
        let back = world.get(&callback, &[("Cookie", trip.cookie().unwrap()), office[0]]).await;
        let code = back.sent("code").unwrap_or_else(|| panic!("person {person}: {}", back.head));
        let tokens = world.post("/oauth/token", &exchange_of(&code), &office).await;
        assert_eq!(tokens.status, 200, "person {person}: {}", tokens.body);
        if person % 4 == 0 {
            world.pass(1);
        }
    }
    assert_eq!(world.people_signed_in().await, 200);
}

/// One machine of the office that hammers the server does not stop the others.
#[tokio::test]
async fn what_is_wrong_is_limited_and_what_is_right_never_is() {
    let world = world().await;
    let (_, mut refresh) = world.sign_in().await;
    let office = [("X-Forwarded-For", "192.0.2.1")];
    let guess = |n: usize| {
        let world = &world;
        async move {
            match n % 2 {
                0 => world.refresh("r.guessed", &office).await,
                _ => world.post("/oauth/token", &exchange_of("guessed"), &office).await,
            }
        }
    };
    for n in 0..20 {
        guess(n).await.assert_oauth(400, "invalid_grant");
    }
    for n in 0..100 {
        let limited = guess(n).await;
        limited.assert_oauth(429, "temporarily_unavailable");
        assert_eq!(limited.header("retry-after"), Some("60"));
        if n % 10 == 0 {
            let answer = world.refresh(&refresh, &office).await;
            assert_eq!(answer.status, 200, "{}", answer.body);
            refresh = pair(&answer).1;
        }
    }
    // A right code too.
    let code = world.code().await;
    assert_eq!(world.post("/oauth/token", &exchange_of(&code), &office).await.status, 200);
    // Another address has its own count.
    world.refresh("r.guessed", &[("X-Forwarded-For", "192.0.2.2")]).await.assert_oauth(400, "invalid_grant");
}

/// Twenty colleagues whose sign-in ended are not twenty guesses.
#[tokio::test]
async fn a_token_or_a_code_of_the_server_that_opens_nothing_is_not_counted() {
    let world = world().await;
    let code = world.code().await;
    let (_, replaced) = pair(&world.exchange(&code).await);
    let (_, current) = pair(&world.refresh(&replaced, &[]).await);
    // Replaced, then revoked with its device; then a code that was used.
    for _ in 0..30 {
        world.refresh(&replaced, &[]).await.assert_oauth(400, "invalid_grant");
        world.refresh(&current, &[]).await.assert_oauth(400, "invalid_grant");
        world.exchange(&code).await.assert_oauth(400, "invalid_grant");
    }
    world.refresh("r.guessed", &[]).await.assert_oauth(400, "invalid_grant");
}

/// Without a declared proxy, a client chooses nothing about whom it is counted as.
#[tokio::test]
async fn a_forged_forwarded_address_changes_nothing() {
    let world = world_with(Setup { proxy: "", ..USUAL }).await;
    for n in 0..20 {
        let address = format!("192.0.2.{n}");
        world.refresh("r.guessed", &[("X-Forwarded-For", &address)]).await.assert_oauth(400, "invalid_grant");
    }
    world.refresh("r.guessed", &[("X-Forwarded-For", "203.0.113.9")]).await.assert_oauth(429, "temporarily_unavailable");
}

/// An operator who forgot `reverse_proxy.addresses` has everyone counted as one.
#[tokio::test]
async fn a_forwarded_address_from_an_undeclared_proxy_is_said_once() {
    let warnings = |world: &World| {
        let lines = world.lines.lock().unwrap();
        assert!(!lines.iter().any(|line| line.contains("203.0.113.")), "{lines:?}");
        lines.iter().filter(|line| line.contains("reverse_proxy.addresses")).count()
    };
    let forwarded = [("X-Forwarded-For", "203.0.113.9")];
    let world = world_with(Setup { proxy: "", ..USUAL }).await;
    world.authorize(&[]).await;
    assert_eq!(warnings(&world), 0);
    for _ in 0..3 {
        world.authorize(&forwarded).await;
        world.refresh("r.guessed", &forwarded).await;
    }
    assert_eq!(warnings(&world), 1);

    let declared = world_with(USUAL).await;
    declared.authorize(&forwarded).await;
    assert_eq!(warnings(&declared), 0);
}

#[tokio::test]
async fn a_provider_that_fails_at_the_callback_is_not_a_refusal() {
    for (mode, error) in [
        (TokenEndpoint::Answers(503, ""), "temporarily_unavailable"),
        (TokenEndpoint::Answers(400, "{\"error\":\"invalid_grant\"}"), "access_denied"),
    ] {
        let world = world().await;
        let started = world.authorize(&[]).await;
        let callback = world.through_provider(&started).await;
        world.fake.behave(|b| b.token_endpoint = mode);
        let answer = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
        assert_eq!(answer.sent("error").as_deref(), Some(error), "{}", answer.head);
        assert_eq!(answer.sent("state").as_deref(), Some(STATE));
    }
}

#[tokio::test]
async fn the_log_holds_no_secret_and_nothing_of_a_person() {
    let world = world().await;
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    let cookie = started.cookie().unwrap().to_owned();
    world.get(&callback, &[]).await;
    let back = world.get(&callback, &[("Cookie", &cookie)]).await;
    let code = back.sent("code").unwrap();
    let (access, refresh) = pair(&world.exchange(&code).await);
    let (next_access, next_refresh) = pair(&world.refresh(&refresh, &[]).await);
    world.exchange(&code).await;
    world.refresh(&refresh, &[]).await;
    world.post("/oauth/revoke", &[("token", &next_refresh)], &[]).await;
    world.fake.behave(|b| b.claim_changes = json!({ "aud": "another" }));
    let started_again = world.authorize(&[]).await;
    let callback_again = world.through_provider(&started_again).await;
    world.get(&callback_again, &[("Cookie", started_again.cookie().unwrap())]).await;

    let lines = world.lines.lock().unwrap().join("\n");
    assert!(lines.contains("route=/oauth/token") && lines.contains("audience"), "{lines}");
    let provider_code = world.fake.seen(|s| s.last_code.clone());
    let cookie_value = cookie.split_once('=').unwrap().1;
    let secrets = [
        STATE,
        VERIFIER,
        challenge(),
        &code,
        &access,
        &refresh,
        &next_access,
        &next_refresh,
        cookie_value,
        &provider_code,
        "Léa",
        "lea.martin",
        "7f3a",
        "49152",
        SECRET,
    ];
    for secret in secrets {
        assert!(!lines.contains(secret), "{secret} in {lines}");
    }
}
