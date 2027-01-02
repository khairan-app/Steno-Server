//! Sharing a meeting and updating it, through the real service on a loopback port: who may, what is
//! refused and why, what is kept, and what an upload may cost.
#![cfg(test)]

mod common;
#[path = "common/files.rs"]
mod files;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

use common::Folder;
use files::{Archive, bare, full, hiding, manifest, meeting_file, project, sound, zip_of};
use khairan_format::limits::MAX_FILE_BYTES;
use khairan_format::{KIND_MEETING, KIND_PROJECT, Manifest, SharedMeeting, SharedProject, SharedSegment, VERSION, write, write_each};
use khairan_server::api::app;
use khairan_server::config::Policy;
use khairan_server::data::Data;
use khairan_server::http::{Info, Limits, Log, serve};
use khairan_server::khairan_file::{self, UploadRules};
use khairan_server::metrics::Metrics;
use khairan_server::team_settings;
use khairan_server_store::{Actor, Id, Operator, Proof, Right, Role, SignIn, StorageLimits, Store, Time};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

/// A word of the titles that the company keeps out.
const EXCLUDED: &str = "Brindille";
/// What the title and the texts of the files hold, which no answer and no line of the log may.
const MARKS: [&str; 6] = ["Invented review", "red kite", "kite ships", "Shall we begin", "Ada Example", EXCLUDED];

struct Setup {
    transcripts_allowed: bool,
    max_file_bytes: u64,
    storage: StorageLimits,
    /// The free space to keep, in the place of the real one.
    reserve: u64,
    limits: Limits,
}

impl Default for Setup {
    fn default() -> Self {
        let (max_file_bytes, storage) = (33_554_432, StorageLimits::default());
        Self { transcripts_allowed: true, max_file_bytes, storage, reserve: 0, limits: Limits::default() }
    }
}

/// Stops who asks for the time, after so many others: where it is said that they came, and what they then
/// wait for.
type Gate = (usize, oneshot::Sender<()>, mpsc::Receiver<()>);

#[derive(Clone)]
struct Person {
    actor: Actor,
    token: String,
}

/// Ada owns a project; Bob contributes to it, Cleo reads it, Dan is nobody to it, and Zoe administers
/// the server. Nothing is shared yet.
struct World {
    address: SocketAddr,
    data: Data,
    server_id: String,
    setup: Setup,
    lines: Arc<Mutex<Vec<String>>>,
    metrics: Arc<Metrics>,
    passed: Arc<AtomicU64>,
    gate: Arc<Mutex<Option<Gate>>>,
    project: Id,
    ada: Person,
    bob: Person,
    cleo: Person,
    dan: Person,
    zoe: Person,
    folder: Folder,
}

fn sign_in(store: &Store, name: &str) -> Person {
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

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Person {
    fn id(&self) -> String {
        self.actor.person.to_string()
    }
}

/// Asks again until it is so, and fails after a minute.
async fn until(mut so: impl AsyncFnMut() -> bool) {
    let started = Instant::now();
    while !so().await {
        assert!(started.elapsed() < Duration::from_secs(60), "it never came");
        sleep(Duration::from_millis(10)).await;
    }
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("{} {}", self.status, String::from_utf8_lossy(&self.body)))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    #[track_caller]
    fn refused(&self, status: u16, code: &str) {
        let body = self.json();
        assert_eq!((self.status, body["error"]["code"].as_str()), (status, Some(code)), "{body}");
    }

    /// The contract's `Shared`.
    #[track_caller]
    fn shared(&self, status: &str) -> Value {
        let body = self.json();
        assert_eq!((self.status, body["status"].as_str()), (200, Some(status)), "{body}");
        body
    }
}

impl World {
    async fn new() -> Self {
        Self::with(Setup::default()).await
    }

    async fn with(setup: Setup) -> Self {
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
    async fn start(&mut self) {
        let text = format!("[privacy]\nexcluded_titles = [\"{EXCLUDED}\"]\n");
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
    async fn begin(&self, who: &Person, method: &str, path: &str, headers: &str) -> TcpStream {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        let token = &who.token;
        let head =
            format!("{method} {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n");
        stream.write_all(format!("{head}{headers}\r\n").as_bytes()).await.unwrap();
        stream
    }

    /// An upload whose file the server now waits for: it has looked at everything that comes before.
    async fn awaited(&self, who: &Person, n: usize, length: usize) -> TcpStream {
        let headers = format!("Content-Length: {length}\r\nExpect: 100-continue\r\n");
        let mut stream = self.begin(who, "PUT", &self.own(n), &headers).await;
        let mut said = [0; 25];
        timeout(Duration::from_secs(20), stream.read_exact(&mut said)).await.expect("the file is not asked for").unwrap();
        assert_eq!(said, *b"HTTP/1.1 100 Continue\r\n\r\n");
        stream
    }

    /// An upload whose file is being read, until what is given back is dropped. Once the file is there, the
    /// time is asked for when its turn comes, and then by the reading.
    async fn being_read(&self, who: &Person, n: usize, file: &[u8]) -> (TcpStream, mpsc::Sender<()>) {
        let mut stream = self.awaited(who, n, file.len()).await;
        let ((reached, reading), (release, released)) = (oneshot::channel(), mpsc::channel());
        *self.gate.lock().unwrap() = Some((1, reached, released));
        stream.write_all(file).await.unwrap();
        timeout(Duration::from_secs(20), reading).await.expect("the file is not read").unwrap();
        (stream, release)
    }

    /// Who the log says was refused by this limit, a line each.
    fn told_of(&self, limit: &str) -> Vec<String> {
        let lines = self.lines.lock().unwrap();
        let lines = lines.iter().map(|line| serde_json::from_str::<Value>(line).unwrap());
        let told = lines.filter(|line| line["event"] == "limit_reached" && line["limit"] == limit);
        told.map(|line| line["person"].as_str().unwrap_or("nobody").to_owned()).collect()
    }

    async fn call(&self, who: &Person, method: &str, path: &str) -> Answer {
        answer(self.begin(who, method, path, "").await).await
    }

    async fn put(&self, who: &Person, path: &str, headers: &str, file: &[u8]) -> Answer {
        let mut stream = self.begin(who, "PUT", path, &format!("Content-Length: {}\r\n{headers}", file.len())).await;
        // The server may refuse and close before everything is written.
        let _ = stream.write_all(file).await;
        answer(stream).await
    }

    fn own(&self, n: usize) -> String {
        format!("/api/v1/projects/{}/meetings/{}", self.project, files::id(n))
    }

    async fn share(&self, who: &Person, n: usize, file: &[u8]) -> Answer {
        self.put(who, &self.own(n), "", file).await
    }

    async fn update(&self, who: &Person, entry: &str, file: &[u8]) -> Answer {
        self.put(who, &format!("/api/v1/meetings/{entry}/file"), "", file).await
    }

    async fn stored(&self, who: &Person, entry: &str) -> Answer {
        self.call(who, "GET", &format!("/api/v1/meetings/{entry}/file")).await
    }

    /// What a computer that has not asked yet is told of the project.
    async fn listed(&self, subject: &'static str) -> Vec<Value> {
        let project = self.project;
        let person = self.data.run(move |store| {
            let person = sign_in(store, subject);
            store.transaction(Time::now(), |tx| tx.authorize(&person.actor, project, Right::Read)?.subscribe())?;
            Ok(person)
        });
        let answer = self.call(&person.await.unwrap(), "GET", "/api/v1/sync").await;
        answer.json()["projects"][0]["meetings"].as_array().unwrap().clone()
    }

    async fn as_owner(&self, work: impl FnOnce(Proof<'_>) -> Result<(), khairan_server_store::Error> + Send + 'static) {
        let (ada, project) = (self.ada.actor, self.project);
        self.data.run(move |store| store.transaction(Time::now(), |tx| work(tx.authorize(&ada, project, Right::Manage)?))).await.unwrap();
    }

    async fn give(&self, who: &Person, role: Role) {
        let person = who.actor.person;
        self.as_owner(move |project| project.grant(person, role)).await;
    }

    async fn close(&self, who: &Person) {
        let (zoe, gone) = (self.zoe.actor, who.actor.person);
        self.data.run(move |store| store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.close_account(gone))).await.unwrap();
    }

    fn database(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.folder.0.join("data").join("server.db")).unwrap()
    }

    /// How many entries there are, files on the disk, whole or not, and events about a share.
    fn kept(&self) -> [usize; 3] {
        let count = |sql: &str| usize::try_from(self.database().query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap()).unwrap();
        let files = std::fs::read_dir(self.folder.0.join("data").join("files")).unwrap().count();
        let events = count("SELECT count(*) FROM audit_event WHERE action IN ('meeting_shared', 'meeting_updated', 'meeting_unchanged')");
        [count("SELECT count(*) FROM shared_meeting"), files, events]
    }

    /// The events about shares, and who made each.
    fn events(&self) -> Vec<(String, String)> {
        let db = self.database();
        let mut events =
            db.prepare("SELECT action, actor FROM audit_event WHERE action LIKE 'meeting_%' ORDER BY seq").expect("the audit log");
        events.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
    }

    async fn metric(&self, name: &str) -> u64 {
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

    async fn refused_by(&self, rule: &str) -> u64 {
        self.metric(&format!("khairan_shares_refused_total{{rule=\"{rule}\"}}")).await
    }

    fn last_line(&self) -> Value {
        serde_json::from_str(self.lines.lock().unwrap().last().unwrap()).unwrap()
    }
}

async fn answer(mut stream: TcpStream) -> Answer {
    let mut all = Vec::new();
    let _ = timeout(Duration::from_secs(60), stream.read_to_end(&mut all)).await.expect("no answer in a minute");
    let at = all.windows(4).position(|four| four == b"\r\n\r\n").expect("no answer");
    let head = String::from_utf8(all[..at].to_vec()).unwrap();
    Answer { status: head.split(' ').nth(1).unwrap().parse().unwrap(), head, body: all[at + 4..].to_vec() }
}

fn rfc3339(from_now: i64) -> String {
    Time::from_millis(Time::now().millis() + from_now * 1000).rfc3339()
}

/// A file of `meeting`, written at this moment.
fn written(exported_at: &str, meeting: SharedMeeting) -> Vec<u8> {
    let listed = manifest(KIND_MEETING, vec![meeting.share_id.clone()]);
    let listed = Manifest { transcript: !meeting.segments.is_empty(), exported_at: exported_at.to_owned(), ..listed };
    write(&listed, None, &[meeting]).unwrap()
}

fn titled(n: usize, title: &str) -> SharedMeeting {
    SharedMeeting { title: title.to_owned(), ..bare(n) }
}

/// The 2nd of January 2026, at this hour.
fn hour(hour: u32) -> String {
    format!("2026-01-02T{hour:02}:00:00Z")
}

#[tokio::test]
async fn a_meeting_is_shared_updated_and_read_back() {
    let world = World::new().await;
    let first = world.share(&world.bob, 1, &written(&hour(10), full(1))).await;
    assert_eq!(first.header("content-type"), Some("application/json"));
    let first = first.shared("created");
    let entry = first["id"].as_str().unwrap();
    assert_eq!(first, json!({ "id": entry, "share_id": files::id(1), "status": "created", "etag": first["etag"], "same_as": [] }));

    let stored = world.stored(&world.cleo, entry).await;
    assert_eq!(stored.header("etag"), Some(format!("\"{}\"", first["etag"].as_str().unwrap()).as_str()));
    let info = UploadRules::from(&rules_of_a_company());
    assert_eq!(khairan_file::read(&stored.body, &info).unwrap().meetings, [full(1)]);

    // The same content changes nothing; a later one replaces; an older or as old one does not.
    assert_eq!(world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("unchanged")["etag"], first["etag"]);
    let later = world.share(&world.bob, 1, &written(&hour(12), titled(1, "Corrected"))).await.shared("updated");
    assert_eq!(later["id"], entry);
    assert_ne!(later["etag"], first["etag"]);
    for older in [12, 11, 9] {
        world.share(&world.bob, 1, &written(&hour(older), titled(1, "Too old"))).await.refused(409, "outdated");
    }
    assert_eq!(khairan_file::read(&world.stored(&world.cleo, entry).await.body, &info).unwrap().meetings[0].title, "Corrected");
    assert_eq!(world.kept(), [1, 1, 3]);

    // Who shared it is who signed in, and never who the file says.
    let listed = &world.listed("cleo").await[0];
    assert_eq!((listed["shared_by"].as_str(), listed["exported_at"].as_str()), (Some("bob Orbis"), Some(hour(12).as_str())));
    let bob = world.bob.actor.person.to_string();
    let events = ["meeting_shared", "meeting_unchanged", "meeting_updated"].map(|action| (action.to_owned(), bob.clone()));
    assert_eq!(world.events(), events);
}

fn rules_of_a_company() -> Info {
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

/// Each file is refused by both routes, for this reason, and leaves nothing: no entry, no file, whole or
/// not, no event, and not a word of it in the answer or the log.
async fn refused_everywhere(world: &World, files: Vec<(&str, Vec<u8>, u16, &str, &str)>) {
    let entry = world.share(&world.bob, 1, &written(&hour(8), titled(1, "Kept"))).await.shared("created");
    let (entry, before) = (entry["id"].as_str().unwrap(), world.kept());
    for (what, file, status, code, rule) in files {
        // A person's share of uploads comes back.
        world.passed.fetch_add(60, Ordering::SeqCst);
        let counted = world.refused_by(rule).await;
        for path in [world.own(1), format!("/api/v1/meetings/{entry}/file")] {
            let answer = world.put(&world.bob, &path, "", &file).await;
            assert_eq!((answer.status, answer.json()["error"]["code"].as_str()), (status, Some(code)), "{what}");
            let said = String::from_utf8_lossy(&answer.body).into_owned();
            assert!(!MARKS.iter().any(|mark| said.contains(mark)), "{what}: {said}");
            let line = world.last_line();
            assert_eq!((line["rule"].as_str(), line["status"].as_u64()), (Some(rule), Some(status.into())), "{what}: {line}");
        }
        assert_eq!(world.refused_by(rule).await, counted + 2, "{what}");
        assert_eq!(world.kept(), before, "{what}");
    }
    let lines = world.lines.lock().unwrap().join("\n");
    assert!(!MARKS.iter().any(|mark| lines.contains(mark)), "{lines}");
}

/// Guarantee G1, through the route.
#[tokio::test]
async fn upload_rejects_audio_api() {
    let world = World::new().await;
    let file = Archive::of(&meeting_file(full(1)));
    let recording = file.with("recording.ogg", &sound(b"OggS")).bytes();
    let named = file.with(&format!("meetings/{}.json", files::id(2)), &sound(b"RIFF")).bytes();
    let behind = Archive { after: sound(b"ID3"), ..file.clone() }.bytes();
    let alone = sound(b"OggS\0\x02");
    refused_everywhere(
        &world,
        vec![
            ("a recording", recording, 422, "invalid_file", "unexpected_content"),
            ("one named as a meeting", named, 422, "invalid_file", "unexpected_content"),
            ("one behind the archive", behind, 422, "invalid_file", "unexpected_content"),
            ("nothing else", alone, 422, "invalid_file", "invalid"),
        ],
    )
    .await;
}

/// Guarantee G3, through the route.
#[tokio::test]
async fn upload_rejects_confidential_api() {
    let world = World::new().await;
    let mut template = project();
    template.template.confidential = true;
    let listed = manifest(KIND_PROJECT, vec![files::id(1)]);
    let confidential = write(&listed, Some(&template), &[bare(1)]).unwrap();
    let title = format!("The {} review", EXCLUDED.to_uppercase());
    refused_everywhere(
        &world,
        vec![
            ("a confidential project", confidential, 422, "confidential", "confidential"),
            ("an excluded title", meeting_file(titled(1, &title)), 422, "excluded_title", "excluded_title"),
        ],
    )
    .await;
}

/// Guarantee G4, through the route.
#[tokio::test]
async fn upload_rejects_transcript_api() {
    let listed = manifest(KIND_MEETING, vec![files::id(1)]);
    let unticked = write(&listed, None, &[full(1)]).unwrap();
    let world = World::new().await;
    refused_everywhere(&world, vec![("not ticked", unticked.clone(), 422, "invalid_file", "transcript_not_ticked")]).await;

    let world = World::with(Setup { transcripts_allowed: false, ..Setup::default() }).await;
    let said = write(&Manifest { transcript: true, ..listed }, None, &[bare(1)]).unwrap();
    refused_everywhere(
        &world,
        vec![
            ("ticked", meeting_file(full(1)), 422, "transcript_forbidden", "transcript_forbidden"),
            ("not ticked", unticked, 422, "transcript_forbidden", "transcript_forbidden"),
            ("said and absent", said, 422, "transcript_forbidden", "transcript_forbidden"),
        ],
    )
    .await;
}

#[tokio::test]
async fn upload_rejects_password_api() {
    let world = World::new().await;
    let protected = khairan_format::protect(&meeting_file(full(1)), "an invented password").unwrap();
    refused_everywhere(&world, vec![("protected", protected, 422, "protected_file", "protected")]).await;
}

#[tokio::test]
async fn upload_rejects_what_is_not_the_meeting_it_names() {
    let world = World::new().await;
    let listed = manifest(KIND_PROJECT, vec![files::id(1)]);
    let project_file = |project: &SharedProject, listed: &Manifest| write(listed, Some(project), &[bare(1)]).unwrap();
    let empty = write(&manifest(KIND_PROJECT, vec![]), Some(&project()), &[]).unwrap();
    let newer = Manifest { version: VERSION + 1, ..manifest(KIND_MEETING, vec![files::id(1)]) };
    let newer = write(&newer, None, &[full(1)]).unwrap();
    let drawn = Archive::of(&newer).with("drawings/1.svg", b"<svg/>").bytes();
    let whole = meeting_file(full(1));
    refused_everywhere(
        &world,
        vec![
            ("another meeting", meeting_file(full(2)), 422, "invalid_file", "another_meeting"),
            ("a project", project_file(&project(), &listed), 422, "invalid_file", "another_meeting"),
            ("a project without a meeting", empty, 422, "invalid_file", "another_meeting"),
            ("a newer format", newer, 422, "unsupported_format", "newer_format"),
            ("a newer format with a new entry", drawn, 422, "unsupported_format", "newer_format"),
            ("nothing", vec![], 422, "invalid_file", "invalid"),
            ("half a file", whole[..whole.len() / 2].to_vec(), 422, "invalid_file", "invalid"),
            ("too many entries", too_many_entries(), 413, "too_large", "too_large"),
        ],
    )
    .await;
}

fn too_many_entries() -> Vec<u8> {
    let names: Vec<_> = (0..2_003).map(|n| format!("meetings/{}.json", files::id(n))).collect();
    zip_of(&names.iter().map(|name| (name.as_str(), &b"{}"[..])).collect::<Vec<_>>())
}

#[tokio::test]
async fn upload_rejects_future_exported_at() {
    let world = World::new().await;
    world.share(&world.bob, 1, &written(&rfc3339(240), bare(1))).await.shared("created");
    let ahead = written(&rfc3339(330), bare(2));
    world.share(&world.bob, 2, &ahead).await.refused(422, "clock_ahead");
    assert_eq!((world.last_line()["rule"].as_str(), world.kept()), (Some("clock_ahead"), [1, 1, 1]));
    // It is the clock that refused it: once it is right, the same file is taken.
    world.passed.store(60, Ordering::SeqCst);
    world.share(&world.bob, 2, &ahead).await.shared("created");
}

/// However far ahead, it is the clock that is wrong, though the app's reader takes a file dated more than
/// a day ahead for one that is not valid.
#[tokio::test]
async fn upload_rejects_a_clock_days_or_years_ahead() {
    let world = World::new().await;
    let refused = async |what: &str, file: &[u8], code: &str, rule: &str| {
        world.passed.fetch_add(60, Ordering::SeqCst);
        world.share(&world.bob, 1, file).await.refused(422, code);
        assert_eq!((world.last_line()["rule"].as_str(), world.kept()), (Some(rule), [0, 0, 0]), "{what}");
    };
    for hours in [23, 25, 48, 24 * 366, 24 * 20_000] {
        let date = rfc3339(hours * 3600);
        refused("the file alone", &written(&date, full(1)), "clock_ahead", "clock_ahead").await;
        // The same clock dated the check of an action.
        let mut checked = full(1);
        checked.actions[0].check.as_mut().unwrap().checked_at = date.clone();
        refused("an action too", &written(&date, checked), "clock_ahead", "clock_ahead").await;

        // By hand: the app's reader takes the id of a meeting in any form.
        let name = format!("meetings/{}.json", files::id(1));
        for id in [files::id(1).to_uppercase(), files::id(1).replace('-', ""), format!("urn:uuid:{}", files::id(1))] {
            let listed = Manifest { exported_at: date.clone(), ..files::ticked(manifest(KIND_MEETING, vec![id.clone()])) };
            let (listed, held) = (serde_json::to_vec(&listed).unwrap(), serde_json::to_vec(&full(1)).unwrap());
            refused(&id, &zip_of(&[("manifest.json", &listed), (&name, &held)]), "clock_ahead", "clock_ahead").await;
        }

        // What is not a file it could take, were it dated right, is refused for that.
        refused("another meeting", &written(&date, full(2)), "invalid_file", "another_meeting").await;
        refused("an excluded title", &written(&date, titled(1, EXCLUDED)), "excluded_title", "excluded_title").await;
        let listed = Manifest { exported_at: date.clone(), ..manifest(KIND_MEETING, vec![files::id(1)]) };
        let unticked = write(&listed, None, &[full(1)]).unwrap();
        refused("not ticked", &unticked, "invalid_file", "transcript_not_ticked").await;
        let more = Archive::of(&written(&date, full(1))).with(&format!("meetings/{}.json", files::id(2)), &sound(b"RIFF")).bytes();
        refused("one more entry", &more, "invalid_file", "unexpected_content").await;
        let broken = SharedMeeting { started_at: "yesterday".to_owned(), ..full(1) };
        refused("another date", &written(&date, broken), "invalid_file", "invalid").await;
        let cut = zip_of(&[("manifest.json", &serde_json::to_vec(&listed).unwrap()), (&name, b"{")]);
        refused("half a meeting", &cut, "invalid_file", "invalid").await;
    }
    // An action checked in the future, in a file that is not from there.
    let mut checked = full(1);
    checked.actions[0].check.as_mut().unwrap().checked_at = rfc3339(25 * 3600);
    refused("an action alone", &written(&hour(10), checked), "invalid_file", "invalid").await;
}

/// What is kept is written again from what was read: nothing that hid in the file stays, and the same
/// content has the same bytes, sent again or after a restart.
#[tokio::test]
async fn what_hides_in_a_file_is_not_kept_and_the_same_content_is_unchanged() {
    let mut world = World::new().await;
    let clean = meeting_file(full(1));
    let first = world.share(&world.bob, 1, &clean).await.shared("created");
    let entry = first["id"].as_str().unwrap();
    for hidden in hiding(full(1)) {
        assert!(hidden.len() > clean.len());
        assert_eq!(world.share(&world.bob, 1, &hidden).await.shared("unchanged")["etag"], first["etag"]);
        assert_eq!(world.update(&world.bob, entry, &hidden).await.shared("unchanged")["etag"], first["etag"]);
    }
    assert_eq!(world.stored(&world.cleo, entry).await.body, clean);
    world.start().await;
    assert_eq!(world.share(&world.bob, 1, &clean).await.shared("unchanged")["etag"], first["etag"]);
    // First sent with something hidden, it is kept without it as well.
    let [_, hidden, _] = hiding(full(2));
    let second = world.share(&world.bob, 2, &hidden).await.shared("created");
    assert_eq!(world.stored(&world.cleo, second["id"].as_str().unwrap()).await.body, meeting_file(full(2)));
}

/// The bytes of a file written again depend on its content alone: not on the day, the computer or its
/// processor. When this changes, every meeting sent again without a change is answered `outdated`:
/// docs/design.md, section 7, says what to do.
#[tokio::test]
async fn a_file_written_again_has_these_bytes_on_every_computer() {
    let world = World::new().await;
    let said = |n: usize| SharedSegment {
        ts: format!("2026-01-02T09:{:02}:{:02}Z", n / 60 % 60, n % 60),
        t0: Some(f64::from(u32::try_from(n).unwrap()) * 1.5),
        t1: None,
        speaker: ["Ada Example", "Grace Example"][n % 2].to_owned(),
        text: format!("The kite number {} flies {} metres high, {}.", n * 7919 % 1000, n * n % 977, ["so it is said", "we think"][n % 2]),
    };
    let long = SharedMeeting { segments: (0..3_000).map(said).collect(), ..full(1) };
    let shared = world.share(&world.bob, 1, &meeting_file(long)).await.shared("created");
    assert_eq!(shared["etag"], GOLDEN);
    let stored = world.stored(&world.bob, shared["id"].as_str().unwrap()).await.body;
    // The date of each entry of the archive: the first a zip can write, and no clock.
    for entry in Archive::of(&stored).entries {
        assert_eq!((&entry.local[10..14], &entry.central[12..16]), (&[0, 0, 0x21, 0][..], &[0, 0, 0x21, 0][..]));
    }
}

const GOLDEN: &str = "sha256:6dbc854818d851a833439dce14aefce1323040343f61b27bed8c65b95f10fd51";

#[tokio::test]
async fn only_if_match_star_asks_to_replace_and_any_other_value_is_refused() {
    let world = World::new().await;
    let (file, path) = (written(&hour(10), full(1)), world.own(1));
    world.put(&world.bob, &path, "If-Match: *\r\n", &file).await.refused(412, "not_shared");
    let etag = "\"sha256:00\"";
    for value in [etag, "", "**", "*, *", "W/*", "\"*\"", "*\r\nIf-Match: *", &format!("*\r\nIf-Match: {etag}")] {
        let header = format!("If-Match: {value}\r\n");
        world.put(&world.bob, &path, &header, &file).await.refused(400, "invalid_request");
    }
    assert_eq!(world.kept(), [0, 0, 0]);

    let entry = world.share(&world.bob, 1, &file).await.shared("created")["id"].as_str().unwrap().to_owned();
    let later = |at| written(&hour(at), full(1));
    world.put(&world.bob, &path, "If-Match: *\r\n", &later(11)).await.shared("updated");
    // The same rule for an entry, which is there or is not.
    let by_entry = format!("/api/v1/meetings/{entry}/file");
    world.put(&world.bob, &by_entry, &format!("If-Match: {etag}\r\n"), &later(12)).await.refused(400, "invalid_request");
    world.put(&world.bob, &by_entry, "If-Match: *\r\n", &later(12)).await.shared("updated");

    // What an owner removed does not come back unseen.
    assert_eq!(world.call(&world.ada, "DELETE", &format!("/api/v1/meetings/{entry}")).await.status, 204);
    world.put(&world.bob, &path, "If-Match: *\r\n", &later(13)).await.refused(412, "not_shared");
    world.put(&world.bob, &by_entry, "If-Match: *\r\n", &later(13)).await.refused(404, "not_found");
    assert_eq!(world.kept()[..2], [0, 0]);
}

/// The rights come before a byte of the file, which is announced here and never sent.
#[tokio::test]
async fn who_may_not_share_is_told_before_sending_the_file() {
    let world = World::new().await;
    let entry = world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("created")["id"].as_str().unwrap().to_owned();
    let (missing, by_entry) = (files::id(404), format!("/api/v1/meetings/{entry}/file"));
    world.give(&world.zoe, Role::Contributor).await;
    for (who, path, status, code) in [
        (&world.dan, world.own(1), 404, "not_found"),
        (&world.dan, by_entry.clone(), 404, "not_found"),
        (&world.ada, format!("/api/v1/projects/{missing}/meetings/{missing}"), 404, "not_found"),
        (&world.ada, format!("/api/v1/projects/{}/meetings/made-up", world.project), 404, "not_found"),
        (&world.ada, format!("/api/v1/meetings/{missing}/file"), 404, "not_found"),
        (&world.cleo, world.own(1), 403, "forbidden"),
        (&world.cleo, by_entry.clone(), 403, "not_yours"),
        (&world.zoe, by_entry.clone(), 403, "not_yours"),
        // An owner too, as long as who shared it has an account.
        (&world.ada, by_entry.clone(), 403, "not_yours"),
    ] {
        let refused = answer(world.begin(who, "PUT", &path, "Content-Length: 1000000\r\nExpect: 100-continue\r\n").await).await;
        refused.refused(status, code);
        assert_eq!(refused.header("connection"), Some("close"), "{path}");
    }
    // Who shared it and was made a reader since.
    world.give(&world.bob, Role::Reader).await;
    world.update(&world.bob, &entry, b"").await.refused(403, "forbidden");
    world.share(&world.bob, 1, b"").await.refused(403, "forbidden");
    world.give(&world.bob, Role::Contributor).await;
    world.as_owner(|project| project.archive()).await;
    for path in [world.own(1), world.own(2), by_entry] {
        let refused = answer(world.begin(&world.bob, "PUT", &path, "Content-Length: 1000000\r\n").await).await;
        refused.refused(409, "archived");
    }
    assert_eq!(world.kept(), [1, 1, 1]);
    assert_eq!(world.refused_by("archived").await, 3);
}

/// Without a token, nothing of the file is waited for either.
#[tokio::test]
async fn a_file_sent_without_a_token_is_refused_unread() {
    let world = World::new().await;
    let nobody = Person { token: "made-up".to_owned(), ..world.bob.clone() };
    for path in [world.own(1), format!("/api/v1/meetings/{}/file", files::id(1))] {
        answer(world.begin(&nobody, "PUT", &path, "Content-Length: 1000000\r\n").await).await.refused(401, "unauthorized");
    }
}

/// The rights are asked again when the file is stored: what changed while it came counts.
#[tokio::test]
async fn who_is_removed_while_sending_shares_nothing() {
    let world = World::new().await;
    let entry = world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("created")["id"].as_str().unwrap().to_owned();
    let file = written(&hour(11), full(1));
    let (start, end) = file.split_at(file.len() / 2);
    let mut sending = Vec::new();
    for path in [world.own(1), format!("/api/v1/meetings/{entry}/file")] {
        let mut stream = world.begin(&world.bob, "PUT", &path, &format!("Content-Length: {}\r\n", file.len())).await;
        stream.write_all(start).await.unwrap();
        sending.push(stream);
    }
    // Long enough for both to be past the first look at the rights.
    sleep(Duration::from_millis(200)).await;
    let bob = world.bob.actor.person;
    world.as_owner(move |project| project.remove(bob)).await;
    for mut stream in sending {
        stream.write_all(end).await.unwrap();
        answer(stream).await.refused(404, "not_found");
    }
    assert_eq!(world.kept(), [1, 1, 1]);
}

#[tokio::test]
async fn a_file_over_the_limit_is_refused_before_it_is_read_or_as_it_grows() {
    let company = 200_000;
    for (max_file_bytes, most) in [(company, 200_000), (33_554_432, MAX_FILE_BYTES)] {
        let world = World::with(Setup { max_file_bytes, ..Setup::default() }).await;
        let entry = world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("created")["id"].as_str().unwrap().to_owned();
        for path in [world.own(1), format!("/api/v1/meetings/{entry}/file")] {
            // Announced, and never sent.
            let announced = format!("Content-Length: {}\r\n", most + 1);
            answer(world.begin(&world.bob, "PUT", &path, &announced).await).await.refused(413, "too_large");
            // Not announced: refused as soon as it is one byte over, though it says more comes.
            let mut stream = world.begin(&world.bob, "PUT", &path, "Transfer-Encoding: chunked\r\n").await;
            stream.write_all(format!("{:x}\r\n", most + 1).as_bytes()).await.unwrap();
            stream.write_all(&vec![b'x'; most + 1]).await.unwrap();
            answer(stream).await.refused(413, "too_large");
            // At the limit, the size is not the reason.
            world.put(&world.bob, &path, "", &vec![b'x'; most]).await.refused(422, "invalid_file");
        }
        assert_eq!((world.kept(), world.refused_by("too_large").await), ([1, 1, 1], 4));
    }
}

/// A client that sends everything before it reads gets the answer all the same.
#[tokio::test]
async fn who_is_still_sending_gets_the_answer() {
    let world = World::new().await;
    for (who, status) in [(&world.bob, 413), (&world.dan, 404)] {
        let mut stream = world.begin(who, "PUT", &world.own(1), &format!("Content-Length: {}\r\n", MAX_FILE_BYTES + 1)).await;
        for piece in vec![b'x'; MAX_FILE_BYTES + 1].chunks(1 << 20) {
            stream.write_all(piece).await.expect("the connection was closed on who was sending");
        }
        sleep(Duration::from_millis(50)).await;
        assert_eq!(answer(stream).await.status, status);
    }
}

/// The file that is kept is the one written again: it is held to the limit too.
#[tokio::test]
async fn a_file_that_is_over_the_limit_once_written_again_is_too_large() {
    let file = written(&hour(10), full(1));
    let max_file_bytes = u64::try_from(file.len()).unwrap();
    // The app writes the manifest on several lines: on one, the same file is shorter.
    let world = World::with(Setup { max_file_bytes: max_file_bytes - 1, ..Setup::default() }).await;
    let mut listed = manifest(KIND_MEETING, vec![files::id(1)]);
    listed.transcript = true;
    listed.exported_at = hour(10);
    let name = format!("meetings/{}.json", files::id(1));
    let shorter = zip_of(&[("manifest.json", &serde_json::to_vec(&listed).unwrap()), (&name, &serde_json::to_vec(&full(1)).unwrap())]);
    assert!(shorter.len() < file.len(), "{} {}", shorter.len(), file.len());
    world.share(&world.bob, 1, &shorter).await.refused(413, "too_large");
    assert_eq!(world.kept(), [0, 0, 0]);
    let world = World::with(Setup { max_file_bytes, ..Setup::default() }).await;
    world.share(&world.bob, 1, &shorter).await.shared("created");
}

#[tokio::test]
async fn a_slow_or_cut_file_is_given_up_on() {
    let limits = Limits { body_timeout: Duration::from_millis(300), upload_timeout: Duration::from_millis(900), ..Limits::default() };
    let world = World::with(Setup { limits, ..Setup::default() }).await;
    let announced = "Content-Length: 1000\r\n";
    // Nothing more comes.
    let started = Instant::now();
    let mut stream = world.begin(&world.bob, "PUT", &world.own(1), announced).await;
    stream.write_all(b"PK").await.unwrap();
    answer(stream).await.refused(400, "invalid_request");
    assert!(started.elapsed() < Duration::from_millis(900), "{:?}", started.elapsed());
    // Something comes, and would for ever.
    let (started, stream) = (Instant::now(), world.begin(&world.bob, "PUT", &world.own(1), announced).await);
    let (mut reading, mut writing) = stream.into_split();
    let drip = tokio::spawn(async move {
        while writing.write_all(b"x").await.is_ok() {
            sleep(Duration::from_millis(50)).await;
        }
    });
    let mut all = Vec::new();
    let mut piece = [0; 1024];
    while !String::from_utf8_lossy(&all).contains("invalid_request") {
        let read = timeout(Duration::from_secs(5), reading.read(&mut piece)).await.unwrap().unwrap();
        assert!(read > 0, "closed without an answer");
        all.extend_from_slice(&piece[..read]);
    }
    assert!((Duration::from_millis(850)..Duration::from_secs(3)).contains(&started.elapsed()), "{:?}", started.elapsed());
    drip.abort();
    // The client left.
    let mut stream = world.begin(&world.bob, "PUT", &world.own(1), announced).await;
    stream.write_all(b"PK").await.unwrap();
    drop(stream);
    world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("created");
    assert_eq!(world.kept(), [1, 1, 1]);
}

#[tokio::test]
async fn a_person_has_two_uploads_in_progress_at_most() {
    let world = World::new().await;
    let mut held = vec![world.awaited(&world.bob, 1, 1000).await, world.awaited(&world.bob, 2, 1000).await];
    let limited = world.share(&world.bob, 3, &written(&hour(10), full(3))).await;
    limited.refused(429, "rate_limited");
    assert_eq!(limited.header("retry-after"), Some("5"));
    world.share(&world.bob, 3, &written(&hour(10), full(3))).await.refused(429, "rate_limited");
    assert_eq!(world.metric("khairan_limits_reached_total{limit=\"uploads_in_progress\"}").await, 2);
    assert_eq!(world.told_of("uploads_in_progress"), [world.bob.id()], "the log is told once");
    // Somebody else is not held back, and neither is this person once one of theirs is over.
    world.share(&world.ada, 3, &written(&hour(10), full(3))).await.shared("created");
    held.pop();
    until(async || world.share(&world.bob, 3, &written(&hour(10), full(3))).await.status == 200).await;
}

#[tokio::test]
async fn a_person_sends_so_many_files_a_minute_and_only_where_they_may() {
    let world = World::new().await;
    for _ in 0..35 {
        world.share(&world.dan, 1, b"").await.refused(404, "not_found");
    }
    world.give(&world.dan, Role::Contributor).await;
    for n in 0..30 {
        assert_eq!(world.share(&world.dan, 1, b"made up").await.status, 422, "{n}");
    }
    let limited = world.share(&world.dan, 1, &written(&hour(10), full(1))).await;
    limited.refused(429, "rate_limited");
    assert!((1..=60).contains(&limited.header("retry-after").unwrap().parse::<u64>().unwrap()));
    world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("created");
    world.passed.store(60, Ordering::SeqCst);
    world.share(&world.dan, 1, &written(&hour(10), full(1))).await.shared("created");
}

/// The files being received hold so much memory and no more: past it, the next waits, and then is told
/// to come back. Large ones have room of their own, which they take once they are large: an ordinary file
/// passes beside them, and beside those that are announced and do not come.
#[tokio::test]
async fn the_memory_of_uploads_is_bounded() {
    let limits = Limits { upload_turn: Duration::from_millis(300), ..Limits::default() };
    let world = World::with(Setup { limits, ..Setup::default() }).await;
    world.give(&world.zoe, Role::Contributor).await;
    world.give(&world.dan, Role::Contributor).await;
    let mut held = Vec::new();
    for (who, n) in [(&world.ada, 1), (&world.ada, 2), (&world.bob, 1), (&world.bob, 2)] {
        held.push(world.awaited(who, n, MAX_FILE_BYTES).await);
    }
    // Four of the largest files are announced: an ordinary file passes, and a large one.
    let large = vec![b'x'; 2 << 20];
    world.share(&world.zoe, 3, &written(&hour(10), full(3))).await.shared("created");
    world.share(&world.zoe, 4, &large).await.refused(422, "invalid_file");
    // Three of them are coming, and one does not say how long it is.
    held.pop();
    for stream in &mut held[1..] {
        stream.write_all(&large).await.unwrap();
    }
    held[0] = world.begin(&world.ada, "PUT", &world.own(1), "Transfer-Encoding: chunked\r\n").await;
    held[0].write_all(format!("{:x}\r\n", MAX_FILE_BYTES).as_bytes()).await.unwrap();
    held[0].write_all(&large).await.unwrap();
    until(async || {
        world.passed.fetch_add(60, Ordering::SeqCst);
        world.share(&world.zoe, 4, &vec![b'x'; MAX_FILE_BYTES]).await.status == 503
    })
    .await;
    assert_eq!(world.metric("khairan_limits_reached_total{limit=\"uploads_memory\"}").await, 1);
    assert_eq!(world.told_of("uploads_memory"), [world.zoe.id()]);
    world.share(&world.zoe, 4, &vec![b'x'; MAX_FILE_BYTES]).await.refused(503, "unavailable");
    world.share(&world.dan, 4, &vec![b'x'; MAX_FILE_BYTES]).await.refused(503, "unavailable");
    assert_eq!(world.told_of("uploads_memory"), [world.zoe.id(), world.dan.id()], "once for each person");
    world.share(&world.zoe, 5, &written(&hour(10), full(5))).await.shared("created");
    held.pop();
    until(async || {
        world.passed.fetch_add(60, Ordering::SeqCst);
        world.share(&world.zoe, 4, &large).await.status == 422
    })
    .await;
}

/// Files are read one at a time, and one whose client left keeps its place to its end: sending and
/// leaving does not start a second reading beside the first.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_being_read_keeps_its_place_when_its_client_leaves() {
    let limits = Limits { upload_turn: Duration::from_millis(100), ..Limits::default() };
    let world = World::with(Setup { limits, ..Setup::default() }).await;
    let short = written(&hour(10), full(2));
    let (stream, release) = world.being_read(&world.bob, 1, &written(&hour(10), full(1))).await;
    drop(stream);
    // Long enough for the server to know that the client left, which nothing tells from outside.
    sleep(Duration::from_millis(200)).await;
    for _ in 0..2 {
        world.share(&world.ada, 2, &short).await.refused(503, "unavailable");
    }
    assert_eq!(world.metric("khairan_limits_reached_total{limit=\"uploads_reading\"}").await, 2);
    assert_eq!(world.told_of("uploads_reading"), [world.ada.id()], "the log is told once");
    // The person's count is held as well.
    let second = world.awaited(&world.bob, 3, 1000).await;
    world.share(&world.bob, 2, &short).await.refused(429, "rate_limited");
    drop((second, release));
    until(async || world.share(&world.ada, 2, &short).await.status == 200).await;
}

/// Files are read off the threads that serve: with one such thread, others are answered meanwhile.
#[tokio::test]
async fn the_others_are_served_while_a_file_is_read() {
    let world = World::new().await;
    let (stream, release) = world.being_read(&world.bob, 1, &written(&hour(10), full(1))).await;
    for _ in 0..3 {
        assert_eq!(world.call(&world.cleo, "GET", "/api/v1/server").await.status, 200);
        assert_eq!(world.stored(&world.cleo, &files::id(9)).await.status, 404);
    }
    release.send(()).expect("the reading waited, and is still there");
    answer(stream).await.shared("created");
}

/// What reading the files of one person takes is bounded, however many they are: past it they come back
/// later, and the others go on.
#[tokio::test]
async fn a_person_has_so_much_reading_time_and_then_comes_back() {
    let limits = Limits { upload_reading: Duration::from_millis(1), ..Limits::default() };
    let world = World::with(Setup { limits, ..Setup::default() }).await;
    let file = |n: usize| written(&hour(10), full(n));
    // The second is sent before the first is read: it is refused once it is its turn.
    let (first, release) = world.being_read(&world.bob, 1, &file(1)).await;
    let mut second = world.awaited(&world.bob, 2, file(2).len()).await;
    second.write_all(&file(2)).await.unwrap();
    drop(release);
    answer(first).await.shared("created");
    answer(second).await.refused(429, "rate_limited");
    // The third is not even received.
    let third = answer(world.begin(&world.bob, "PUT", &world.own(3), "Content-Length: 1000\r\n").await).await;
    third.refused(429, "rate_limited");
    assert!((1..=600).contains(&third.header("retry-after").unwrap().parse::<u64>().unwrap()));
    assert_eq!(world.metric("khairan_limits_reached_total{limit=\"uploads_reading_time\"}").await, 2);
    assert_eq!(world.told_of("uploads_reading_time"), [world.bob.id()], "the log is told once");
    world.share(&world.ada, 3, &file(3)).await.shared("created");
    world.passed.store(600, Ordering::SeqCst);
    world.share(&world.bob, 2, &file(2)).await.shared("created");
}

#[tokio::test]
async fn a_meeting_shared_in_another_project_is_a_conflict() {
    let world = World::new().await;
    let bob = world.bob.actor;
    let other = world.data.run(move |store| store.transaction(Time::now(), |tx| Ok(tx.create_project(&bob, "Ocelot")?.project()))).await;
    let other = format!("/api/v1/projects/{}/meetings/{}", other.unwrap(), files::id(1));
    world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("created");
    world.put(&world.bob, &other, "", &written(&hour(11), full(1))).await.refused(409, "conflict");
    world.put(&world.bob, &other, "If-Match: *\r\n", &written(&hour(11), full(1))).await.refused(409, "conflict");
    assert_eq!((world.kept(), world.refused_by("conflict").await), ([1, 1, 1], 2));
}

#[tokio::test]
async fn a_project_takes_2000_meetings() {
    let world = World::new().await;
    world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("created");
    let (ada, project) = (world.ada.actor.person, world.project);
    world
        .database()
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1999)
             INSERT INTO shared_meeting SELECT printf('10000000-0000-4000-8000-%012d', i), printf('20000000-0000-4000-8000-%012d', i), '{ada}',
                    '{project}', '{zeroes}', 0, 0, 0, 0, NULL, NULL FROM n;",
            zeroes = "0".repeat(64),
        ))
        .unwrap();
    world.share(&world.bob, 2, &written(&hour(10), full(2))).await.refused(409, "limit_reached");
    // One that is there is still updated.
    world.share(&world.bob, 1, &written(&hour(11), full(1))).await.shared("updated");
}

#[tokio::test]
async fn a_full_project_person_server_or_disk_takes_no_more_and_says_which() {
    let size = u64::try_from(meeting_file(full(1)).len()).unwrap();
    let most = Some(size + size / 2);
    let storage = |project, person, server| StorageLimits { project, person, server };
    for (storage, reserve, limit, counted) in [
        (storage(most, None, None), 0, "project", "storage_project"),
        (storage(None, most, None), 0, "person", "storage_person"),
        (storage(None, None, most), 0, "server", "storage_server"),
        // A disk that is nearly full: to who shares, so is the server.
        (storage(None, None, None), u64::MAX, "server", "disk_reserve"),
    ] {
        let world = World::with(Setup { storage, reserve, ..Setup::default() }).await;
        let mut kept = [0; 3];
        if reserve == 0 {
            world.share(&world.bob, 1, &meeting_file(full(1))).await.shared("created");
            kept = [1, 1, 1];
        }
        let refused = world.share(&world.bob, 2, &meeting_file(full(2))).await;
        refused.refused(409, "storage_full");
        assert_eq!(refused.json()["error"]["limit"], limit, "{counted}");
        assert_eq!((world.kept(), world.refused_by("storage_full").await), (kept, 1), "{counted}");
        assert_eq!(world.metric(&format!("khairan_limits_reached_total{{limit=\"{counted}\"}}")).await, 1);
        assert!(world.last_line()["fault"].is_string(), "the operator is told");
    }
}

/// Bob was given the file by Ada and shares it first: his entry and hers live side by side.
#[tokio::test]
async fn a_meeting_shared_first_by_somebody_else_is_still_its_authors() {
    let world = World::new().await;
    let file = written(&hour(10), full(1));
    let bobs = world.share(&world.bob, 1, &file).await.shared("created");
    let adas = world.share(&world.ada, 1, &file).await.shared("created");
    let (bobs_id, adas_id) = (bobs["id"].as_str().unwrap(), adas["id"].as_str().unwrap());
    assert_ne!(bobs_id, adas_id);
    assert_eq!((&bobs["same_as"], &adas["same_as"], &adas["etag"]), (&json!([]), &json!([bobs_id]), &bobs["etag"]));

    // Each updates theirs, and Bob never the one of Ada.
    world.share(&world.bob, 1, &written(&hour(12), titled(1, "As Bob has it"))).await.shared("updated");
    assert_eq!(world.stored(&world.cleo, adas_id).await.body, file);
    world.update(&world.bob, adas_id, &written(&hour(13), titled(1, "As Bob has it"))).await.refused(403, "not_yours");
    world.share(&world.ada, 1, &written(&hour(11), titled(1, "As Ada has it"))).await.shared("updated");
    assert_eq!(world.call(&world.bob, "DELETE", &format!("/api/v1/meetings/{adas_id}")).await.status, 403);
    assert_eq!(world.call(&world.ada, "DELETE", &format!("/api/v1/meetings/{adas_id}")).await.status, 204);
    assert_eq!(world.stored(&world.cleo, bobs_id).await.status, 200);
    assert_eq!(world.kept()[..2], [1, 1]);
}

/// The same meeting from two computers of one person is one entry, whichever sends the later version.
#[tokio::test]
async fn two_computers_of_one_person_share_one_entry() {
    let world = World::new().await;
    let second = world.data.run(|store| Ok(sign_in(store, "bob"))).await.unwrap();
    assert_ne!(second.actor.device, world.bob.actor.device);
    let first = world.share(&world.bob, 1, &written(&hour(10), titled(1, "First"))).await.shared("created");
    let later = world.share(&second, 1, &written(&hour(11), titled(1, "Second"))).await.shared("updated");
    assert_eq!((&later["id"], &later["same_as"]), (&first["id"], &json!([])));
    world.share(&world.bob, 1, &written(&hour(10), titled(1, "First"))).await.refused(409, "outdated");
    world.share(&world.bob, 1, &written(&hour(11), titled(1, "Second"))).await.shared("unchanged");
    assert_eq!(world.kept()[..2], [1, 1]);
}

#[tokio::test]
async fn an_owner_updates_what_somebody_who_left_had_shared() {
    let world = World::new().await;
    let first = world.share(&world.bob, 1, &written(&hour(10), full(1))).await.shared("created");
    let entry = first["id"].as_str().unwrap();
    let file = written(&hour(11), titled(1, "Taken over"));
    world.update(&world.ada, entry, &file).await.refused(403, "not_yours");
    world.close(&world.bob).await;
    world.give(&world.zoe, Role::Contributor).await;
    world.update(&world.zoe, entry, &file).await.refused(403, "not_yours");
    // The file must be of this meeting.
    world.update(&world.ada, entry, &written(&hour(11), full(2))).await.refused(422, "invalid_file");
    let updated = world.update(&world.ada, entry, &file).await.shared("updated");
    assert_eq!((&updated["id"], updated["share_id"].as_str()), (&first["id"], Some(files::id(1).as_str())));
    world.update(&world.ada, entry, &written(&hour(10), full(1))).await.refused(409, "outdated");
    // It stays what Bob shared.
    let listed = &world.listed("cleo").await[0];
    assert_eq!((listed["shared_by"].as_str(), listed["sharer_left"].as_bool()), (Some("bob Orbis"), Some(true)));
    assert_eq!(world.events().last().unwrap(), &("meeting_updated".to_owned(), world.ada.actor.person.to_string()));
}

/// Only within a project: who reads one of the entries reads the others.
#[tokio::test]
async fn the_same_meeting_shared_by_several_people_is_said_to_be_the_same() {
    let world = World::new().await;
    world.give(&world.zoe, Role::Contributor).await;
    let dan = world.dan.actor;
    let other = world.data.run(move |store| store.transaction(Time::now(), |tx| Ok(tx.create_project(&dan, "Ocelot")?.project()))).await;
    let elsewhere = format!("/api/v1/projects/{}/meetings/{}", other.unwrap(), files::id(1));
    world.put(&world.dan, &elsewhere, "", &written(&hour(10), full(1))).await.shared("created");

    let mut ids = Vec::new();
    for who in [&world.ada, &world.bob, &world.zoe] {
        let shared = world.share(who, 1, &written(&hour(10), full(1))).await.shared("created");
        assert_eq!(shared["same_as"], json!(ids), "in the order of the ids, and without the other project");
        ids.push(shared["id"].as_str().unwrap().to_owned());
        ids.sort();
    }
    world.share(&world.ada, 2, &written(&hour(10), full(2))).await.shared("created");
    let listed = world.listed("cleo").await;
    assert_eq!(listed.len(), 4);
    for entry in listed {
        let others: Vec<_> = ids.iter().filter(|id| **id != entry["id"] && entry["share_id"] == files::id(1)).collect();
        assert_eq!(entry["same_as"], json!(others));
    }
    // No longer once it is gone.
    assert_eq!(world.call(&world.ada, "DELETE", &format!("/api/v1/meetings/{}", ids[0])).await.status, 204);
    for entry in world.listed("bob").await.iter().filter(|entry| entry["share_id"] == files::id(1)) {
        let other = if entry["id"] == *ids[1] { &ids[2] } else { &ids[1] };
        assert_eq!(entry["same_as"], json!([other]));
    }
}

/// A file that the app's writer makes in pieces is read as any other.
#[tokio::test]
async fn a_file_sent_in_pieces_without_its_length_is_taken() {
    let world = World::new().await;
    let listed = Manifest { exported_at: hour(10), ..manifest(KIND_MEETING, vec![files::id(1)]) };
    let file = write_each(&listed, None, [Ok::<_, khairan_format::Error>(bare(1))], MAX_FILE_BYTES).unwrap();
    let mut stream = world.begin(&world.bob, "PUT", &world.own(1), "Transfer-Encoding: chunked\r\n").await;
    for piece in file.chunks(100) {
        stream.write_all(&[format!("{:x}\r\n", piece.len()).as_bytes(), piece, b"\r\n"].concat()).await.unwrap();
    }
    stream.write_all(b"0\r\n\r\n").await.unwrap();
    answer(stream).await.shared("created");
}
