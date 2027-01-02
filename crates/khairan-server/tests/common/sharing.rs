//! The real service on a loopback port, for people who already signed in to the app, and what they share. A test
//! binary that uses it declares `common` and `files` too.
#![cfg(test)]
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

use khairan_format::{KIND_MEETING, Manifest, SharedMeeting, write};
use khairan_server::api::app;
use khairan_server::config::Policy;
use khairan_server::data::Data;
use khairan_server::http::{Info, Limits, Log, serve};
use khairan_server::metrics::Metrics;
use khairan_server::team_settings;
use khairan_server_store::{Actor, Id, Operator, Proof, Right, Role, SignIn, StorageLimits, Store, Time};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

use crate::common::Folder;
use crate::files::{self, bare, manifest};

/// A word of the titles that the company keeps out.
pub(crate) const EXCLUDED: &str = "Brindille";
/// What the title and the texts of the files hold, which no answer and no line of the log may.
pub(crate) const MARKS: [&str; 6] = ["Invented review", "red kite", "kite ships", "Shall we begin", "Ada Example", EXCLUDED];

pub(crate) struct Setup {
    pub(crate) transcripts_allowed: bool,
    pub(crate) max_file_bytes: u64,
    pub(crate) storage: StorageLimits,
    /// The free space to keep, in the place of the real one.
    pub(crate) reserve: u64,
    pub(crate) limits: Limits,
    /// The word that no title may hold.
    pub(crate) excluded: &'static str,
}

impl Default for Setup {
    fn default() -> Self {
        let (max_file_bytes, storage) = (33_554_432, StorageLimits::default());
        Self { transcripts_allowed: true, max_file_bytes, storage, reserve: 0, limits: Limits::default(), excluded: EXCLUDED }
    }
}

/// Stops who asks for the time, after so many others: where it is said that they came, and what they then
/// wait for.
pub(crate) type Gate = (usize, oneshot::Sender<()>, mpsc::Receiver<()>);

#[derive(Clone)]
pub(crate) struct Person {
    pub(crate) actor: Actor,
    pub(crate) token: String,
}

/// Ada owns a project; Bob contributes to it, Cleo reads it, Dan is nobody to it, and Zoe administers
/// the server. Nothing is shared yet.
pub(crate) struct World {
    pub(crate) address: SocketAddr,
    pub(crate) data: Data,
    pub(crate) server_id: String,
    pub(crate) setup: Setup,
    pub(crate) lines: Arc<Mutex<Vec<String>>>,
    pub(crate) metrics: Arc<Metrics>,
    pub(crate) passed: Arc<AtomicU64>,
    pub(crate) gate: Arc<Mutex<Option<Gate>>>,
    pub(crate) project: Id,
    pub(crate) ada: Person,
    pub(crate) bob: Person,
    pub(crate) cleo: Person,
    pub(crate) dan: Person,
    pub(crate) zoe: Person,
    pub(crate) folder: Folder,
}

pub(crate) fn sign_in(store: &Store, name: &str) -> Person {
    let shown = format!("{name} Orbis");
    let who = SignIn {
        issuer: "https://login.orbis.example",
        subject: name,
        name: &shown,
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
    Person { actor: store.authenticate(Time::now(), &tokens.access_token).unwrap(), token: tokens.access_token }
}

pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) head: String,
    pub(crate) body: Vec<u8>,
}

impl Person {
    pub(crate) fn id(&self) -> String {
        self.actor.person.to_string()
    }
}

/// Asks again until it is so, and fails after a minute.
pub(crate) async fn until(mut so: impl AsyncFnMut() -> bool) {
    let started = Instant::now();
    while !so().await {
        assert!(started.elapsed() < Duration::from_secs(60), "it never came");
        sleep(Duration::from_millis(10)).await;
    }
}

impl Answer {
    pub(crate) fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("{} {}", self.status, String::from_utf8_lossy(&self.body)))
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    #[track_caller]
    pub(crate) fn refused(&self, status: u16, code: &str) {
        let body = self.json();
        assert_eq!((self.status, body["error"]["code"].as_str()), (status, Some(code)), "{body}");
    }

    /// The contract's `Shared`.
    #[track_caller]
    pub(crate) fn shared(&self, status: &str) -> Value {
        let body = self.json();
        assert_eq!((self.status, body["status"].as_str()), (200, Some(status)), "{body}");
        body
    }
}

impl World {
    pub(crate) async fn new() -> Self {
        Self::with(Setup::default()).await
    }

    pub(crate) async fn with(setup: Setup) -> Self {
        let folder = Folder::new();
        let dir = folder.0.join("data");
        let mut store = Store::open(&dir).unwrap();
        store.limit_storage(setup.storage);
        store.keep_free_for_tests(setup.reserve);
        let [ada, bob, cleo, dan, zoe] = ["ada", "bob", "cleo", "dan", "zoe"].map(|name| sign_in(&store, name));
        Operator::open(&dir).unwrap().bootstrap_administrator(Time::now(), zoe.actor.person).unwrap();
        let project = store
            .transaction(Time::now(), |tx| {
                let project = tx.create_project(&ada.actor, "Tamarin API")?.project();
                tx.authorize(&ada.actor, project, Right::Manage)?.grant(bob.actor.person, Role::Contributor)?;
                tx.authorize(&ada.actor, project, Right::Manage)?.grant(cleo.actor.person, Role::Reader)?;
                Ok(project)
            })
            .unwrap();
        let (server_id, data) = (store.server_id().to_string(), Data::new(store));
        let lines = Arc::default();
        let (metrics, passed, gate) = Default::default();
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let mut world = Self { address, data, server_id, setup, lines, metrics, passed, gate, project, ada, bob, cleo, dan, zoe, folder };
        world.start().await;
        world
    }

    /// Serves the same store, as a server that was just started does.
    pub(crate) async fn start(&mut self) {
        let text = format!("[privacy]\nexcluded_titles = [\"{}\"]\n", self.setup.excluded);
        let team = team_settings::load(&self.folder.file("team.toml", &text, 0o600)).unwrap();
        let (transcripts_allowed, max_file_bytes) = (self.setup.transcripts_allowed, self.setup.max_file_bytes);
        let info = Info {
            rules: khairan_server_store::Rules {
                transcripts_allowed,
                min_sync_interval_s: 1800,
                project_creators: khairan_server_store::Creators::Everyone,
                audit_retention_days: 365,
                sign_in_days: 7,
                max_file_bytes,
                storage: self.setup.storage,
                allowed_groups: None,
                admin_group: None,
                team_settings: None,
            },
            everyone_creates_projects: true,
            old_after_days: None,
            server_id: self.server_id.clone(),
            name: "Orbis".to_owned(),
            public_url: "https://khairan.orbis.example".to_owned(),
            policy: Policy { transcripts_allowed, min_sync_interval_s: 1800, max_file_bytes },
            team_settings: Some(Arc::new(team)),
        };
        let (lines, passed, gate) = (self.lines.clone(), self.passed.clone(), self.gate.clone());
        let log: Log = Arc::new(move |line| lines.lock().unwrap().push(line.to_string()));
        let clock = Arc::new(move || {
            let held = gate.lock().unwrap().take_if(|(before, ..)| std::mem::replace(before, before.saturating_sub(1)) == 0);
            if let Some((_, reached, release)) = held {
                let _ = reached.send(());
                // Not for ever: a test that fails must end.
                let _ = release.recv_timeout(Duration::from_secs(20));
            }
            SystemTime::now() + Duration::from_secs(passed.load(Ordering::SeqCst))
        });
        let limits = self.setup.limits;
        let router = app(&info, self.data.clone(), axum::Router::new(), clock, &limits, log, self.metrics.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        self.address = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, router, None, limits, std::future::pending()));
    }

    /// The start of a request, up to its body.
    pub(crate) async fn begin(&self, who: &Person, method: &str, path: &str, headers: &str) -> TcpStream {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        let token = &who.token;
        let head =
            format!("{method} {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n");
        stream.write_all(format!("{head}{headers}\r\n").as_bytes()).await.unwrap();
        stream
    }

    /// An upload whose file the server now waits for: it has looked at everything that comes before.
    pub(crate) async fn awaited(&self, who: &Person, n: usize, length: usize) -> TcpStream {
        let headers = format!("Content-Length: {length}\r\nExpect: 100-continue\r\n");
        let mut stream = self.begin(who, "PUT", &self.own(n), &headers).await;
        let mut said = [0; 25];
        timeout(Duration::from_secs(20), stream.read_exact(&mut said)).await.expect("the file is not asked for").unwrap();
        assert_eq!(said, *b"HTTP/1.1 100 Continue\r\n\r\n");
        stream
    }

    /// An upload whose file is being read, until what is given back is dropped. Once the file is there, the
    /// time is asked for when its turn comes, and then by the reading.
    pub(crate) async fn being_read(&self, who: &Person, n: usize, file: &[u8]) -> (TcpStream, mpsc::Sender<()>) {
        let mut stream = self.awaited(who, n, file.len()).await;
        let ((reached, reading), (release, released)) = (oneshot::channel(), mpsc::channel());
        *self.gate.lock().unwrap() = Some((1, reached, released));
        stream.write_all(file).await.unwrap();
        timeout(Duration::from_secs(20), reading).await.expect("the file is not read").unwrap();
        (stream, release)
    }

    /// Who the log says was refused by this limit, a line each.
    pub(crate) fn told_of(&self, limit: &str) -> Vec<String> {
        let lines = self.lines.lock().unwrap();
        let lines = lines.iter().map(|line| serde_json::from_str::<Value>(line).unwrap());
        let told = lines.filter(|line| line["event"] == "limit_reached" && line["limit"] == limit);
        told.map(|line| line["person"].as_str().unwrap_or("nobody").to_owned()).collect()
    }

    pub(crate) async fn call(&self, who: &Person, method: &str, path: &str) -> Answer {
        answer(self.begin(who, method, path, "").await).await
    }

    pub(crate) async fn put(&self, who: &Person, path: &str, headers: &str, file: &[u8]) -> Answer {
        let mut stream = self.begin(who, "PUT", path, &format!("Content-Length: {}\r\n{headers}", file.len())).await;
        // The server may refuse and close before everything is written.
        let _ = stream.write_all(file).await;
        answer(stream).await
    }

    pub(crate) fn own(&self, n: usize) -> String {
        format!("/api/v1/projects/{}/meetings/{}", self.project, files::id(n))
    }

    pub(crate) async fn share(&self, who: &Person, n: usize, file: &[u8]) -> Answer {
        self.put(who, &self.own(n), "", file).await
    }

    pub(crate) async fn update(&self, who: &Person, entry: &str, file: &[u8]) -> Answer {
        self.put(who, &format!("/api/v1/meetings/{entry}/file"), "", file).await
    }

    pub(crate) async fn stored(&self, who: &Person, entry: &str) -> Answer {
        self.call(who, "GET", &format!("/api/v1/meetings/{entry}/file")).await
    }

    /// What a computer that has not asked yet is told of the project.
    pub(crate) async fn listed(&self, subject: &'static str) -> Vec<Value> {
        let project = self.project;
        let person = self.data.run(move |store| {
            let person = sign_in(store, subject);
            store.transaction(Time::now(), |tx| tx.authorize(&person.actor, project, Right::Read)?.subscribe())?;
            Ok(person)
        });
        let answer = self.call(&person.await.unwrap(), "GET", "/api/v1/sync").await;
        answer.json()["projects"][0]["meetings"].as_array().unwrap().clone()
    }

    pub(crate) async fn as_owner(&self, work: impl FnOnce(Proof<'_>) -> Result<(), khairan_server_store::Error> + Send + 'static) {
        let (ada, project) = (self.ada.actor, self.project);
        self.data.run(move |store| store.transaction(Time::now(), |tx| work(tx.authorize(&ada, project, Right::Manage)?))).await.unwrap();
    }

    pub(crate) async fn give(&self, who: &Person, role: Role) {
        let person = who.actor.person;
        self.as_owner(move |project| project.grant(person, role)).await;
    }

    pub(crate) async fn close(&self, who: &Person) {
        let (zoe, gone) = (self.zoe.actor, who.actor.person);
        self.data.run(move |store| store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.close_account(gone))).await.unwrap();
    }

    pub(crate) fn database(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.folder.0.join("data").join("server.db")).unwrap()
    }

    /// How many entries there are, files on the disk, whole or not, and events about a share.
    pub(crate) fn kept(&self) -> [usize; 3] {
        let count = |sql: &str| usize::try_from(self.database().query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap()).unwrap();
        let files = std::fs::read_dir(self.folder.0.join("data").join("files")).unwrap().count();
        let events = count("SELECT count(*) FROM audit_event WHERE action IN ('meeting_shared', 'meeting_updated', 'meeting_unchanged')");
        [count("SELECT count(*) FROM shared_meeting"), files, events]
    }

    /// The events about shares, and who made each.
    pub(crate) fn events(&self) -> Vec<(String, String)> {
        let db = self.database();
        let mut events =
            db.prepare("SELECT action, actor FROM audit_event WHERE action LIKE 'meeting_%' ORDER BY seq").expect("the audit log");
        events.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
    }

    pub(crate) async fn metric(&self, name: &str) -> u64 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = khairan_server::metrics::router(self.metrics.clone(), self.data.clone());
        let server = tokio::spawn(serve(listener, router, None, Limits::default(), std::future::pending()));
        let mut stream = TcpStream::connect(address).await.unwrap();
        stream.write_all(b"GET /metrics HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut all = String::new();
        stream.read_to_string(&mut all).await.unwrap();
        server.abort();
        let found = all.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')?.parse().ok());
        found.unwrap_or_default()
    }

    pub(crate) async fn refused_by(&self, rule: &str) -> u64 {
        self.metric(&format!("khairan_shares_refused_total{{rule=\"{rule}\"}}")).await
    }

    pub(crate) fn last_line(&self) -> Value {
        serde_json::from_str(self.lines.lock().unwrap().last().unwrap()).unwrap()
    }
}

pub(crate) async fn answer(mut stream: TcpStream) -> Answer {
    let mut all = Vec::new();
    let _ = timeout(Duration::from_secs(60), stream.read_to_end(&mut all)).await.expect("no answer in a minute");
    let at = all.windows(4).position(|four| four == b"\r\n\r\n").expect("no answer");
    let head = String::from_utf8(all[..at].to_vec()).unwrap();
    Answer { status: head.split(' ').nth(1).unwrap().parse().unwrap(), head, body: all[at + 4..].to_vec() }
}

pub(crate) fn rfc3339(from_now: i64) -> String {
    Time::from_millis(Time::now().millis() + from_now * 1000).rfc3339()
}

/// A file of `meeting`, written at this moment.
pub(crate) fn written(exported_at: &str, meeting: SharedMeeting) -> Vec<u8> {
    let listed = manifest(KIND_MEETING, vec![meeting.share_id.clone()]);
    let listed = Manifest { transcript: !meeting.segments.is_empty(), exported_at: exported_at.to_owned(), ..listed };
    write(&listed, None, &[meeting]).unwrap()
}

pub(crate) fn titled(n: usize, title: &str) -> SharedMeeting {
    SharedMeeting { title: title.to_owned(), ..bare(n) }
}

/// The 2nd of January 2026, at this hour.
pub(crate) fn hour(hour: u32) -> String {
    format!("2026-01-02T{hour:02}:00:00Z")
}

pub(crate) fn rules_of_a_company() -> Info {
    let (transcripts_allowed, min_sync_interval_s, max_file_bytes) = (true, 1800, 33_554_432);
    Info {
        rules: khairan_server_store::Rules {
            transcripts_allowed,
            min_sync_interval_s,
            project_creators: khairan_server_store::Creators::Everyone,
            audit_retention_days: 365,
            sign_in_days: 7,
            max_file_bytes,
            storage: StorageLimits::default(),
            allowed_groups: None,
            admin_group: None,
            team_settings: None,
        },
        everyone_creates_projects: true,
        old_after_days: None,
        server_id: files::id(7),
        name: "Orbis".to_owned(),
        public_url: "https://khairan.orbis.example".to_owned(),
        policy: Policy { transcripts_allowed, min_sync_interval_s, max_file_bytes },
        team_settings: None,
    }
}
