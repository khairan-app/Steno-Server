//! The real service on a loopback port, the fake provider, and somebody who plays the app and the
//! browser. A test binary that uses it declares `common` and `provider` too.
#![cfg(test)]
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use khairan_server::api::app;
use khairan_server::config::load;
use khairan_server::data::Data;
use khairan_server::http::{Info, Limits, Log, serve};
use khairan_server::metrics::Metrics;
use khairan_server::oauth::{self, Clock};
use khairan_server::sign_in::{Provider, outbound};
use khairan_server::team_settings;
use khairan_server_outbound::Resolve;
use khairan_server_store::{Actor, Error, Store, Time};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::common::Folder;
use crate::provider::{self, CLIENT_ID, Fake, Key, NOW, SECRET};

pub(crate) const ORIGIN: &str = "https://khairan.orbis.example";
pub(crate) const REDIRECT: &str = "http://127.0.0.1:49152/callback";
pub(crate) const VERIFIER: &str = "made-up-verifier-of-the-app-000000000000000";
pub(crate) const STATE: &str = "made-up-state-of-the-app";
pub(crate) const COOKIE: &str = "__Host-khairan-sign-in";
/// Ties the consent page to the browser it was shown in.
pub(crate) const CONSENT: &str = "__Host-khairan-consent";
pub(crate) const BEHIND_PROXY: &str = "[reverse_proxy]\naddresses = [\"127.0.0.1\"]";

/// The consent page one browser was sent to.
pub(crate) struct Consent {
    /// The browser's cookie, as it sends it back.
    pub(crate) cookie: String,
    /// The value in the page's address and form.
    pub(crate) request: String,
}

impl Consent {
    /// The page the answer of the provider's return sends the browser to.
    pub(crate) fn of(answer: &Answer) -> Self {
        assert_eq!(answer.status, 303, "{}", answer.body);
        let location = answer.header("location").unwrap();
        let request = location.strip_prefix("/oauth/consent?request=").unwrap_or_else(|| panic!("nobody was asked: {location}"));
        let cookie = answer.set_cookie(CONSENT).expect("no cookie for the page").split(';').next().unwrap();
        Self { cookie: cookie.to_owned(), request: request.to_owned() }
    }

    pub(crate) fn page(&self) -> String {
        format!("/oauth/consent?request={}", self.request)
    }
}

pub(crate) struct Setup {
    pub(crate) name: &'static str,
    pub(crate) proxy: &'static str,
    pub(crate) access: &'static str,
    /// The content of the team settings file, when there is one.
    pub(crate) team_settings: Option<&'static str>,
    /// Other lines of `[policy]`.
    pub(crate) policy: &'static str,
    /// The free space to keep, when a test says the disk is nearly full.
    pub(crate) reserve: Option<u64>,
    /// How long an upload waits for its turn.
    pub(crate) upload_turn: Duration,
}

pub(crate) const USUAL: Setup = Setup {
    name: "Orbis",
    proxy: BEHIND_PROXY,
    access: "admin_group = \"khairan-admins\"",
    team_settings: None,
    policy: "",
    reserve: None,
    upload_turn: Duration::from_secs(30),
};

pub(crate) struct World {
    pub(crate) fake: Fake,
    pub(crate) address: SocketAddr,
    pub(crate) data: Data,
    pub(crate) server_id: String,
    /// Seconds since [`NOW`].
    pub(crate) passed: Arc<AtomicU64>,
    pub(crate) lines: Arc<Mutex<Vec<String>>>,
    pub(crate) metrics: Arc<Metrics>,
    pub(crate) _folder: Folder,
}

pub(crate) async fn world() -> World {
    world_with(USUAL).await
}

pub(crate) async fn world_with(setup: Setup) -> World {
    let fake = provider::start(Key::ec("first")).await;
    let folder = Folder::new();
    let data = folder.dir("data", 0o700);
    let authority = folder.file("authority.pem", &fake.authority_pem, 0o644);
    let team_settings = setup.team_settings.map_or_else(String::new, |content| {
        format!("team_settings_file = \"{}\"\n", folder.file("team-settings.toml", content, 0o600).display())
    });
    let policy = team_settings + setup.policy;
    let policy = if policy.is_empty() { policy } else { format!("[policy]\n{policy}\n") };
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
{policy}"#,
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
    let mut store = Store::open(&config.data_dir).unwrap();
    store.limit_storage(config.storage);
    if let Some(reserve) = setup.reserve {
        store.keep_free_for_tests(reserve);
    }

    let passed = Arc::new(AtomicU64::new(0));
    let since = passed.clone();
    let clock: Clock = Arc::new(move || UNIX_EPOCH + Duration::from_secs(NOW + since.load(Ordering::SeqCst)));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: Log = Arc::new(move |line| sink.lock().unwrap().push(line.to_string()));
    let team = config.team_settings_file.as_deref().map(|file| Arc::new(team_settings::load(file).unwrap()));
    let info = Info {
        rules: config.rules(team.as_deref()),
        server_id: store.server_id().to_string(),
        name: config.name.clone(),
        public_url: config.public_url.clone(),
        policy: config.policy,
        team_settings: team,
        everyone_creates_projects: config.project_creators.is_none(),
        old_after_days: config.old_after_days,
    };
    let data = Data::new(store);
    let sign_in = oauth::router(&config, Provider::new(&config, client), data.clone(), log.clone(), clock.clone());
    let limits = Limits { upload_turn: setup.upload_turn, ..Limits::default() };
    let metrics = Arc::new(Metrics::default());
    let app = app(&info, data.clone(), sign_in, clock, &limits, log, metrics.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, app, None, limits, std::future::pending()));
    World { fake, address, data, server_id: info.server_id, passed, lines, metrics, _folder: folder }
}

pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) head: String,
    pub(crate) body: String,
}

impl Answer {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| Value::String(self.body.clone()))
    }

    /// A parameter of the address the browser is sent to.
    pub(crate) fn sent(&self, name: &str) -> Option<String> {
        let (_, query) = self.header("location")?.split_once('?')?;
        query.split('&').find_map(|pair| pair.strip_prefix(&format!("{name}="))).map(str::to_owned)
    }

    pub(crate) fn cookie(&self) -> Option<&str> {
        self.header("set-cookie")?.split(';').next()
    }

    /// The one page of ours: nothing redirects, runs or loads from it.
    /// What the answer sets the cookie `name` to, with its attributes.
    pub(crate) fn set_cookie(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            let value = value.trim();
            (key.eq_ignore_ascii_case("set-cookie") && value.strip_prefix(name)?.starts_with('=')).then_some(value)
        })
    }

    pub(crate) fn assert_page(&self, status: u16) {
        assert_eq!(self.status, status, "{}", self.body);
        assert_eq!(self.header("location"), None);
        assert_eq!(self.header("content-type"), Some("text/html; charset=utf-8"));
        assert!(self.header("content-security-policy").unwrap().starts_with("default-src 'none';"));
        for forbidden in ["<script", "<style", "<link", "<img", "http:", "https:"] {
            assert!(!self.body.contains(forbidden), "{forbidden} in {}", self.body);
        }
    }

    pub(crate) fn assert_oauth(&self, status: u16, error: &str) {
        assert_eq!((self.status, self.json()["error"].as_str()), (status, Some(error)), "{}", self.body);
        assert_eq!(self.header("cache-control"), Some("no-store"));
    }
}

impl World {
    /// What the metrics port answers to one request.
    pub(crate) async fn scrape(&self, path: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = khairan_server::metrics::router(self.metrics.clone(), self.data.clone());
        let server = tokio::spawn(serve(listener, router, None, Limits::default(), std::future::pending()));
        let mut stream = TcpStream::connect(address).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        server.abort();
        answer
    }

    /// The test's own folder, which holds `data`.
    pub(crate) fn folder(&self) -> &std::path::Path {
        &self._folder.0
    }

    pub(crate) async fn send(&self, method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        self.send_bytes(method, target, headers, body.as_bytes()).await
    }

    pub(crate) async fn send_bytes(&self, method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> Answer {
        let mut request = format!("{method} {target} HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n");
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        if ["POST", "PUT", "PATCH"].contains(&method) || !body.is_empty() {
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        // A server that refuses early may close before everything is written.
        let _ = stream.write_all(&[request.as_bytes(), body].concat()).await;
        let mut all = Vec::new();
        let _ = stream.read_to_end(&mut all).await;
        let all = String::from_utf8_lossy(&all).into_owned();
        let (head, body) = all.split_once("\r\n\r\n").expect("no answer");
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        Answer { status, head: head.to_owned(), body: body.to_owned() }
    }

    pub(crate) async fn get(&self, target: &str, headers: &[(&str, &str)]) -> Answer {
        self.send("GET", target, headers, "").await
    }

    pub(crate) async fn post(&self, path: &str, fields: &[(&str, &str)], headers: &[(&str, &str)]) -> Answer {
        let mut all = vec![("Content-Type", "application/x-www-form-urlencoded")];
        all.extend_from_slice(headers);
        self.send("POST", path, &all, &form(fields)).await
    }

    /// Starts a sign-in as the app does: the answer of `/oauth/authorize`.
    pub(crate) async fn authorize(&self, headers: &[(&str, &str)]) -> Answer {
        self.get(&format!("/oauth/authorize?{}", form(&asked())), headers).await
    }

    /// From a started sign-in, through the provider: what the browser is told to fetch next.
    pub(crate) async fn through_provider(&self, started: &Answer) -> String {
        let back = self.fake.browse(started.header("location").expect("not sent to the provider")).await;
        format!("/oauth/callback?code={}&state={}", back["code"], back["state"])
    }

    /// The browser presses `answer` on the page, as a browser sends a form of this server's page.
    pub(crate) async fn press(&self, consent: &Consent, answer: &str) -> Answer {
        let headers = [("Cookie", consent.cookie.as_str()), ("Origin", ORIGIN), ("Sec-Fetch-Site", "same-origin")];
        self.post("/oauth/consent", &[("request", &consent.request), ("answer", answer)], &headers).await
    }

    /// The return from the provider, up to what the app is told: when the person is asked, they
    /// accept.
    pub(crate) async fn finish(&self, callback: &str, headers: &[(&str, &str)]) -> Answer {
        let back = self.get(callback, headers).await;
        match back.header("location") {
            Some(location) if location.starts_with("/oauth/consent?") => self.press(&Consent::of(&back), "allow").await,
            _ => back,
        }
    }

    /// A whole trip of a browser: the server's code for the app.
    pub(crate) async fn code(&self) -> String {
        let started = self.authorize(&[]).await;
        let callback = self.through_provider(&started).await;
        let back = self.finish(&callback, &[("Cookie", started.cookie().unwrap())]).await;
        back.sent("code").unwrap_or_else(|| panic!("no code: {}", back.head))
    }

    pub(crate) async fn exchange(&self, code: &str) -> Answer {
        self.post("/oauth/token", &exchange_of(code), &[]).await
    }

    pub(crate) async fn refresh(&self, token: &str, headers: &[(&str, &str)]) -> Answer {
        self.post("/oauth/token", &[("grant_type", "refresh_token"), ("refresh_token", token)], headers).await
    }

    /// A whole sign-in: the access and refresh tokens.
    pub(crate) async fn sign_in(&self) -> (String, String) {
        let answer = self.exchange(&self.code().await).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        pair(&answer)
    }

    pub(crate) fn pass(&self, seconds: u64) {
        let passed = self.passed.fetch_add(seconds, Ordering::SeqCst) + seconds;
        let now = NOW + passed;
        self.fake.behave(|b| b.claim_changes = json!({ "iat": now, "exp": now + 300 }));
    }

    pub(crate) fn now(&self) -> Time {
        Time::from_millis(i64::try_from((NOW + self.passed.load(Ordering::SeqCst)) * 1000).unwrap())
    }

    /// Who an access token belongs to, if it still opens anything.
    pub(crate) async fn actor(&self, access_token: &str) -> Option<Actor> {
        let (now, token) = (self.now(), access_token.to_owned());
        self.data.run(move |store| store.authenticate(now, &token)).await.ok()
    }

    pub(crate) async fn opens(&self, access_token: &str) -> bool {
        self.actor(access_token).await.is_some()
    }

    pub(crate) async fn administers(&self, access_token: &str) -> bool {
        let (actor, now) = (self.actor(access_token).await.unwrap(), self.now());
        let asked = self.data.run(move |store| store.transaction(now, |tx| tx.administrator(&actor).map(|_| ()))).await;
        !matches!(asked, Err(Error::Forbidden))
    }

    pub(crate) async fn people_signed_in(&self) -> usize {
        let log = self.data.run(|store| {
            let mut out = Vec::new();
            store.export_audit(&mut out)?;
            Ok(String::from_utf8_lossy(&out).into_owned())
        });
        log.await.unwrap().matches("\"signed_in\"").count()
    }
}

pub(crate) fn form(fields: &[(&str, &str)]) -> String {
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

pub(crate) fn challenge() -> &'static str {
    static CHALLENGE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CHALLENGE.get_or_init(|| URL_SAFE_NO_PAD.encode(digest(&SHA256, VERIFIER.as_bytes())))
}

/// What the app asks at the authorization endpoint.
pub(crate) fn asked() -> Vec<(&'static str, &'static str)> {
    vec![
        ("response_type", "code"),
        ("client_id", "khairan-app"),
        ("redirect_uri", REDIRECT),
        ("state", STATE),
        ("code_challenge", challenge()),
        ("code_challenge_method", "S256"),
    ]
}

pub(crate) fn changed<'a>(mut fields: Vec<(&'a str, &'a str)>, name: &'a str, value: &'a str) -> Vec<(&'a str, &'a str)> {
    let field = fields.iter_mut().find(|(n, _)| *n == name).unwrap();
    field.1 = value;
    fields
}

pub(crate) fn exchange_of(code: &str) -> Vec<(&str, &str)> {
    vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", REDIRECT),
        ("client_id", "khairan-app"),
        ("code_verifier", VERIFIER),
        ("device_name", "Khairan (Linux)"),
    ]
}

pub(crate) fn pair(answer: &Answer) -> (String, String) {
    let text = |name: &str| answer.json()[name].as_str().unwrap().to_owned();
    (text("access_token"), text("refresh_token"))
}
