//! The HTTP service on a loopback port of its own: limits, headers, the shape of errors, the log.
#![cfg(test)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::routing::{get, post};
use khairan_server::config::Policy;
use khairan_server::http::{Info, Limits, Log, guard, routes, serve};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};
use tokio_rustls::TlsAcceptor;

const ORIGIN: &str = "https://khairan.orbis.example";

fn info() -> Info {
    Info {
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
        server_id: "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21".to_owned(),
        name: "Orbis".to_owned(),
        public_url: ORIGIN.to_owned(),
        policy: Policy { transcripts_allowed: true, min_sync_interval_s: 1800, max_file_bytes: 33_554_432 },
        team_settings: None,
    }
}

fn short() -> Limits {
    Limits {
        header_timeout: Duration::from_millis(400),
        body_timeout: Duration::from_millis(400),
        stall_timeout: Duration::from_millis(400),
        shutdown_grace: Duration::from_millis(600),
        ..Limits::default()
    }
}

struct Running {
    address: SocketAddr,
    lines: Arc<Mutex<Vec<String>>>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// The routes of the server, and some that only a test has.
async fn start_with(info: Info, limits: Limits, tls: Option<TlsAcceptor>) -> Running {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: Log = Arc::new(move |line| sink.lock().unwrap().push(line.to_string()));
    let router: Router = routes(&info)
        .route("/api/v1/test/panic", get(|| async { boom() }))
        .route("/api/v1/test/echo", post(|body: String| async { body }))
        .route(
            "/api/v1/test/slow",
            get(|| async {
                sleep(Duration::from_millis(200)).await;
                "done"
            }),
        )
        .route("/api/v1/test/stuck", get(|| sleep(Duration::from_secs(60))))
        .route("/api/v1/test/large", get(|| async { "x".repeat(16 * 1024 * 1024) }))
        .route("/api/v1/test/{id}", get(|| async { "one" }));
    let app = guard(router, &info, &limits, log, Default::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(serve(listener, app, tls, limits, async {
        let _ = stopped.await;
    }));
    Running { address, lines, stop, task }
}

#[allow(clippy::panic, reason = "a handler that panics is what is tested")]
fn boom() -> &'static str {
    panic!("made-up meeting text");
}

async fn start() -> Running {
    start_with(info(), short(), None).await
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
        serde_json::from_str(&self.body).unwrap()
    }
}

/// Reads until the server closes: every request below asks it to.
async fn read_all(stream: &mut (impl AsyncRead + Unpin)) -> String {
    let mut all = Vec::new();
    // A reset after the answer still leaves the answer.
    let _ = timeout(Duration::from_secs(5), stream.read_to_end(&mut all)).await.expect("the server kept the connection");
    String::from_utf8_lossy(&all).into_owned()
}

fn answer(text: &str) -> Answer {
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or_else(|| panic!("no answer in {text:?}"));
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Answer { status, head: head.to_owned(), body: body.to_owned() }
}

async fn send(stream: &mut (impl AsyncRead + AsyncWrite + Unpin), request: &str) -> Answer {
    stream.write_all(request.as_bytes()).await.unwrap();
    answer(&read_all(stream).await)
}

fn request(method: &str, path: &str, headers: &str, body: &str) -> String {
    format!("{method} {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n{headers}\r\n{body}")
}

impl Running {
    async fn connect(&self) -> TcpStream {
        TcpStream::connect(self.address).await.unwrap()
    }

    async fn send(&self, request: &str) -> Answer {
        send(&mut self.connect().await, request).await
    }

    async fn get(&self, path: &str) -> Answer {
        self.send(&request("GET", path, "", "")).await
    }
}

fn assert_guarded(answer: &Answer) {
    let expected = [
        ("strict-transport-security", "max-age=31536000"),
        ("content-security-policy", "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-store"),
    ];
    for (name, value) in expected {
        assert_eq!(answer.header(name), Some(value), "{name} of a {}", answer.status);
    }
    assert_eq!(answer.header("server"), None);
}

fn assert_error(answer: &Answer, status: u16, code: &str) {
    assert_eq!(answer.status, status, "{}", answer.body);
    assert_guarded(answer);
    assert_eq!(answer.header("content-type"), Some("application/json"));
    let body = answer.json();
    assert_eq!(body.as_object().unwrap().keys().collect::<Vec<_>>(), ["error"]);
    assert_eq!(body["error"]["code"], code);
    assert!(body["error"]["message"].is_string());
}

#[tokio::test]
async fn the_server_answer_is_the_contract_example() {
    let server = start().await;
    let answer = server.get("/api/v1/server").await;
    assert_eq!(answer.status, 200);
    assert_guarded(&answer);
    assert_eq!(answer.header("content-type"), Some("application/json"));
    // Copied from section 13 of the app's docs/contracts.md.
    let contract = json!(
        { "server_id": "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21", "name": "Orbis", "server_version": env!("CARGO_PKG_VERSION"), "api_versions": [1],
          "sign_in": { "authorization_endpoint": "https://khairan.orbis.example/oauth/authorize",
                       "token_endpoint": "https://khairan.orbis.example/oauth/token",
                       "revocation_endpoint": "https://khairan.orbis.example/oauth/revoke" },
          "policy": { "transcripts_allowed": true, "min_sync_interval_s": 1800, "max_file_bytes": 33554432 } }
    );
    assert_eq!(answer.json(), contract);
}

#[tokio::test]
async fn the_health_check_says_ok_and_nothing_else() {
    let answer = start().await.get("/healthz").await;
    assert_eq!((answer.status, answer.body.as_str()), (200, "ok"));
    assert_guarded(&answer);
}

#[tokio::test]
async fn hsts_is_sent_only_when_served_over_https() {
    let info = Info { public_url: "http://127.0.0.1:8080".to_owned(), ..info() };
    let answer = start_with(info, short(), None).await.get("/healthz").await;
    assert_eq!(answer.header("strict-transport-security"), None);
    assert_eq!(answer.header("x-content-type-options"), Some("nosniff"));
}

#[tokio::test]
async fn unknown_paths_and_wrong_methods_have_the_contract_shape() {
    let server = start().await;
    for path in ["/api/v1/nothing", "/api/v1/server/", "/oauth/token", "/", "/api/v2/server"] {
        assert_error(&server.get(path).await, 404, "not_found");
    }
    for path in ["/api/v1/server", "/healthz"] {
        let answer = server.send(&request("DELETE", path, "", "")).await;
        assert_error(&answer, 405, "invalid_request");
        assert_eq!(answer.header("allow"), Some("GET,HEAD"));
    }
}

#[tokio::test]
async fn a_declared_body_above_the_limit_is_refused_before_it_is_read() {
    let server = start_with(info(), Limits { body_timeout: Duration::from_secs(30), ..short() }, None).await;
    let started = Instant::now();
    for path in ["/api/v1/test/echo", "/api/v1/server", "/api/v1/nothing"] {
        let answer = server.send(&request("POST", path, "Content-Length: 1000000\r\n", "abc")).await;
        assert_error(&answer, 413, "too_large");
    }
    assert!(started.elapsed() < Duration::from_secs(5), "the server waited for the body");
}

#[tokio::test]
async fn a_body_that_grows_above_the_limit_is_refused() {
    let server = start().await;
    let chunk = "x".repeat(Limits::default().body_bytes + 1);
    let body = format!("{:x}\r\n{chunk}\r\n0\r\n\r\n", chunk.len());
    let answer = server.send(&request("POST", "/api/v1/test/echo", "Transfer-Encoding: chunked\r\n", &body)).await;
    assert_error(&answer, 413, "too_large");
}

#[tokio::test]
async fn an_unreadable_body_has_the_contract_shape() {
    let server = start().await;
    let chunked = request("POST", "/api/v1/test/echo", "Transfer-Encoding: chunked\r\n", "nonsense\r\n");
    assert_error(&server.send(&chunked).await, 400, "invalid_request");
    // Read, but not what the handler takes.
    let mut bytes = request("POST", "/api/v1/test/echo", "Content-Length: 2\r\n", "").into_bytes();
    bytes.extend([0xff, 0xfe]);
    let mut stream = server.connect().await;
    stream.write_all(&bytes).await.unwrap();
    assert_error(&answer(&read_all(&mut stream).await), 400, "invalid_request");
}

#[tokio::test]
async fn a_slow_body_is_given_up_on() {
    let server = start().await;
    let answer = server.send(&request("POST", "/api/v1/test/echo", "Content-Length: 100\r\n", "abc")).await;
    assert_error(&answer, 400, "invalid_request");
}

#[tokio::test]
async fn a_panic_answers_500_without_its_text_and_the_server_lives_on() {
    let server = start().await;
    let answer = server.get("/api/v1/test/panic").await;
    assert_error(&answer, 500, "server_error");
    assert!(!answer.body.contains("meeting"), "{}", answer.body);
    assert_eq!(server.get("/healthz").await.status, 200);
}

#[tokio::test]
async fn the_log_names_the_route_pattern_and_nothing_the_client_sent() {
    let server = start().await;
    let secret = "s3cr3t-7c21";
    let headers = format!("Authorization: Bearer {secret}\r\nUser-Agent: {secret}\r\nX-Forwarded-For: {secret}\r\n");
    for (method, path) in [("GET", "/api/v1/test/"), ("GET", "/api/v1/nothing/"), (secret, "/api/v1/test/")] {
        let path = format!("{path}{secret}?code={secret}&state={secret}");
        server.send(&request(method, &path, &headers, "")).await;
    }
    let lines = server.lines.lock().unwrap().clone();
    assert_eq!(lines.len(), 3, "{lines:#?}");
    assert!(!lines.iter().any(|line| line.contains(secret)), "{lines:#?}");
    assert!(lines[0].contains(r#""method":"GET","route":"/api/v1/test/{id}","status":200,"duration_ms":"#), "{lines:#?}");
    assert!(lines[1].contains(r#""method":"GET","route":null,"status":404,"duration_ms":"#), "{lines:#?}");
    assert!(lines[2].contains(r#""method":"other","route":"/api/v1/test/{id}","status":405,"#), "{lines:#?}");
}

#[tokio::test]
async fn headers_sent_one_byte_at_a_time_are_cut_off() {
    let server = start().await;
    let stream = server.connect().await;
    let (mut reading, mut writing) = stream.into_split();
    let started = Instant::now();
    let drip = tokio::spawn(async move {
        for byte in b"GET /healthz HTTP/1.1\r\nHost: khairan.orbis.example\r\n".iter().cycle() {
            if writing.write_all(&[*byte]).await.is_err() {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
    });
    assert!(!read_all(&mut reading).await.contains("200"));
    assert!(started.elapsed() < Duration::from_secs(3));
    drip.abort();
}

#[tokio::test]
async fn an_idle_connection_is_closed() {
    let server = start().await;
    // One that says nothing, and one that asked once and stays.
    assert_eq!(read_all(&mut server.connect().await).await, "");
    let mut kept = server.connect().await;
    kept.write_all(b"GET /healthz HTTP/1.1\r\nHost: khairan.orbis.example\r\n\r\n").await.unwrap();
    assert_eq!(answer(&read_all(&mut kept).await).body, "ok");
}

#[tokio::test]
async fn headers_above_the_limit_are_refused() {
    let server = start().await;
    let big = format!("X-Long: {}\r\n", "x".repeat(Limits::default().header_bytes));
    let many = "X-One: 1\r\n".repeat(Limits::default().headers + 1);
    for headers in [big, many] {
        let mut stream = server.connect().await;
        // The server may close before the last bytes are written.
        let _ = stream.write_all(request("GET", "/healthz", &headers, "").as_bytes()).await;
        assert!(!read_all(&mut stream).await.contains("200 OK"));
    }
}

#[tokio::test]
async fn connections_above_the_limit_wait_their_turn() {
    let server = start_with(info(), Limits { connections: 1, ..short() }, None).await;
    let held = server.connect().await;
    let started = Instant::now();
    assert_eq!(server.get("/healthz").await.status, 200);
    // Answered only once the silent one was given up on.
    assert!(started.elapsed() >= Duration::from_millis(300), "{:?}", started.elapsed());
    drop(held);
}

#[tokio::test]
async fn a_client_that_never_reads_is_dropped() {
    let server = start_with(info(), Limits { connections: 1, ..short() }, None).await;
    let mut held = server.connect().await;
    held.write_all(request("GET", "/api/v1/test/large", "", "").as_bytes()).await.unwrap();
    // The one place is free again although the first answer was never read.
    assert_eq!(server.get("/healthz").await.status, 200);
    drop(held);
}

#[tokio::test]
async fn stopping_lets_the_request_in_progress_end_and_takes_no_new_connection() {
    let server = start().await;
    let mut running = server.connect().await;
    running.write_all(request("GET", "/api/v1/test/slow", "", "").as_bytes()).await.unwrap();
    sleep(Duration::from_millis(50)).await;
    server.stop.send(()).unwrap();
    sleep(Duration::from_millis(50)).await;
    assert!(TcpStream::connect(server.address).await.is_err());
    assert_eq!(answer(&read_all(&mut running).await).body, "done");
    timeout(Duration::from_secs(2), server.task).await.expect("the server did not end").unwrap();
}

#[tokio::test]
async fn stopping_does_not_wait_for_ever() {
    let server = start().await;
    let mut stuck = server.connect().await;
    stuck.write_all(request("GET", "/api/v1/test/stuck", "", "").as_bytes()).await.unwrap();
    sleep(Duration::from_millis(50)).await;
    server.stop.send(()).unwrap();
    timeout(Duration::from_secs(3), server.task).await.expect("the server did not end").unwrap();
}

#[tokio::test]
async fn tls_ends_here_with_version_1_2_at_least() {
    use tokio_rustls::rustls::pki_types::{PrivateKeyDer, ServerName};
    use tokio_rustls::rustls::{ClientConfig, RootCertStore, version};

    let made = rcgen::generate_simple_self_signed(vec!["khairan.orbis.example".to_owned()]).unwrap();
    let key = PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let config = khairan_server::config::tls_config(vec![made.cert.der().clone()], key).unwrap();
    let server = start_with(info(), short(), Some(TlsAcceptor::from(Arc::new(config)))).await;

    let mut roots = RootCertStore::empty();
    roots.add(made.cert.der().clone()).unwrap();
    for version in [&version::TLS12, &version::TLS13] {
        let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
        let client = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[version])
            .unwrap()
            .with_root_certificates(roots.clone())
            .with_no_client_auth();
        let name = ServerName::try_from("khairan.orbis.example").unwrap();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client));
        let mut stream = connector.connect(name, server.connect().await).await.unwrap();
        let answer = send(&mut stream, &request("GET", "/healthz", "", "")).await;
        assert_eq!(answer.status, 200);
        assert_guarded(&answer);
    }
    // Plain HTTP and a handshake that never starts both end.
    let mut plain = server.connect().await;
    plain.write_all(request("GET", "/healthz", "", "").as_bytes()).await.unwrap();
    assert!(!read_all(&mut plain).await.contains("200 OK"));
    assert_eq!(read_all(&mut server.connect().await).await, "");
}
