//! The files of the web application: their headers, what falls back to the application and what
//! never does. The files here are made up, so that these tests need no Node.js.
#![cfg(test)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use khairan_server::config::Policy;
use khairan_server::http::{Info, Limits, Log, guard, routes, serve};
use khairan_server::pages::{File, pages};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const FILES: &[File] = &[
    File { path: "/index.html", body: b"<!doctype html>the application", gzip: Some(b"gzipped index") },
    File { path: "/assets/app-1a2b3c.js", body: b"console.log(1)", gzip: Some(b"gzipped script") },
    File { path: "/assets/app-1a2b3c.css", body: b"body{}", gzip: None },
    File { path: "/assets/logo-9f.svg", body: b"<svg/>", gzip: None },
    File { path: "/assets/licenses-4d.txt", body: b"MIT", gzip: None },
];

const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; \
                           connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

async fn start(files: &'static [File]) -> SocketAddr {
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
        server_id: "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21".to_owned(),
        name: "Orbis".to_owned(),
        public_url: "https://khairan.orbis.example".to_owned(),
        policy: Policy { transcripts_allowed: true, min_sync_interval_s: 1800, max_file_bytes: 33_554_432 },
        team_settings: None,
        everyone_creates_projects: true,
        old_after_days: None,
    };
    let log: Log = Arc::new(|_| {});
    let limits = Limits { shutdown_grace: Duration::from_millis(100), ..Limits::default() };
    let router: Router = guard(pages(routes(&info), files), &info, &limits, log, Default::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, router, None, limits, std::future::pending::<()>()));
    address
}

async fn send(address: SocketAddr, method: &str, path: &str, headers: &str) -> Answer {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let request = format!("{method} {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n{headers}\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut all = Vec::new();
    let _ = timeout(Duration::from_secs(5), stream.read_to_end(&mut all)).await.expect("the server kept the connection");
    let end = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(all[..end].to_vec()).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Answer { status, head, body: all[end + 4..].to_vec() }
}

async fn get(address: SocketAddr, path: &str) -> Answer {
    send(address, "GET", path, "").await
}

#[tokio::test]
async fn a_page_of_the_application_has_the_strict_headers_and_is_never_cached() {
    let address = start(FILES).await;
    for path in ["/", "/index.html", "/projects/6b1f0c9e", "/nothing/at/all", "/assets"] {
        let answer = get(address, path).await;
        assert_eq!((answer.status, answer.body.as_slice()), (200, &b"<!doctype html>the application"[..]), "{path}");
        assert_eq!(answer.header("content-type"), Some("text/html; charset=utf-8"));
        assert_eq!(answer.header("content-security-policy"), Some(PAGE_POLICY));
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        assert_eq!(answer.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(answer.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(answer.header("strict-transport-security"), Some("max-age=31536000"));
        let permissions = answer.header("permissions-policy").unwrap();
        for off in ["camera=()", "microphone=()", "display-capture=()", "geolocation=()"] {
            assert!(permissions.contains(off), "{permissions}");
        }
        assert!(!permissions.contains("self") && !permissions.contains('*'), "{permissions}");
    }
}

#[tokio::test]
async fn an_asset_has_its_exact_type_and_is_kept_for_a_year() {
    let address = start(FILES).await;
    for (path, kind) in [
        ("/assets/app-1a2b3c.js", "text/javascript; charset=utf-8"),
        ("/assets/app-1a2b3c.css", "text/css; charset=utf-8"),
        ("/assets/logo-9f.svg", "image/svg+xml"),
        ("/assets/licenses-4d.txt", "text/plain; charset=utf-8"),
    ] {
        let answer = get(address, path).await;
        assert_eq!((answer.status, answer.header("content-type")), (200, Some(kind)), "{path}");
        assert_eq!(answer.header("cache-control"), Some("public, max-age=31536000, immutable"), "{path}");
        assert_eq!(answer.header("content-security-policy"), Some(PAGE_POLICY), "{path}");
    }
}

#[tokio::test]
async fn a_compressed_copy_goes_to_who_takes_it() {
    let address = start(FILES).await;
    let plain = &b"console.log(1)"[..];
    let packed = &b"gzipped script"[..];
    for (accepts, body, encoding) in [
        ("", plain, None),
        ("Accept-Encoding: br, zstd\r\n", plain, None),
        ("Accept-Encoding: gzip;q=0\r\n", plain, None),
        ("Accept-Encoding: gzip\r\n", packed, Some("gzip")),
        ("Accept-Encoding: br, gzip;q=0.5\r\n", packed, Some("gzip")),
    ] {
        let answer = send(address, "GET", "/assets/app-1a2b3c.js", accepts).await;
        assert_eq!((answer.body.as_slice(), answer.header("content-encoding")), (body, encoding), "{accepts}");
        assert_eq!(answer.header("vary"), Some("accept-encoding"), "{accepts}");
    }
}

#[tokio::test]
async fn the_server_s_own_paths_and_missing_assets_never_give_the_application() {
    let address = start(FILES).await;
    for path in [
        "/api",
        "/api/",
        "/api/v1/nothing",
        "/api/v2/server",
        "/web/api",
        "/web/api/me",
        "/oauth",
        "/oauth/token",
        "/healthz/",
        "/assets/",
        "/assets/app-000000.js",
        "/assets/../index.html",
        "/assets/%2e%2e/index.html",
        "/assets//etc/passwd",
        "/assets/app-1a2b3c.js/",
    ] {
        let answer = get(address, path).await;
        assert_eq!((answer.status, answer.header("content-type")), (404, Some("application/json")), "{path}");
        assert_eq!(answer.header("cache-control"), Some("no-store"), "{path}");
    }
}

#[tokio::test]
async fn only_get_and_head_reach_the_application() {
    let address = start(FILES).await;
    for method in ["POST", "PUT", "DELETE", "OPTIONS"] {
        assert_eq!(send(address, method, "/projects", "").await.status, 404, "{method}");
    }
    let answer = send(address, "HEAD", "/", "").await;
    assert_eq!((answer.status, answer.body.len()), (200, 0));
}

#[tokio::test]
async fn pages_that_were_not_built_say_so() {
    let address = start(&[]).await;
    for path in ["/", "/projects", "/assets/app.js"] {
        let answer = get(address, path).await;
        let page = String::from_utf8(answer.body.clone()).unwrap();
        if path.starts_with("/assets/") {
            assert_eq!(answer.status, 404);
            continue;
        }
        assert_eq!((answer.status, answer.header("content-type")), (503, Some("text/html; charset=utf-8")), "{path}");
        assert!(page.contains("were not built"), "{page}");
        assert_eq!(answer.header("content-security-policy"), Some(PAGE_POLICY));
    }
    assert_eq!(get(address, "/healthz").await.status, 200);
}

#[tokio::test]
async fn what_is_not_a_page_keeps_the_policy_that_allows_nothing() {
    let address = start(FILES).await;
    for path in ["/healthz", "/api/v1/server", "/api/v1/nothing"] {
        let answer = get(address, path).await;
        let policy = answer.header("content-security-policy").unwrap();
        assert!(policy.starts_with("default-src 'none'; base-uri 'none'"), "{path}: {policy}");
        assert!(answer.header("permissions-policy").is_some(), "{path}");
    }
}
