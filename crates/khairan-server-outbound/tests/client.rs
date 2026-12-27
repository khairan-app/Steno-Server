//! The one client, against a server with a certificate of a made-up authority on a loopback port.
#![cfg(test)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use khairan_server_outbound::{CertificateDer, Error, Limits, Outbound, Resolve, http};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

const HOST: &str = "id.orbis.example";

/// A server that gives every request the same bytes, then `then` more for ever or closes.
struct Server {
    port: u16,
    authority: CertificateDer<'static>,
    requests: Arc<Mutex<Vec<String>>>,
}

async fn server(answer: &'static str, for_ever: bool) -> Server {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec![HOST.to_owned()]).unwrap().signed_by(&key, &ca).unwrap();
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone()], PrivateKeyDer::try_from(key.serialize_der()).unwrap())
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let Ok(mut stream) = acceptor.accept(stream).await else { continue };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buffer = [0; 4096];
                let read = stream.read(&mut buffer).await.unwrap_or(0);
                seen.lock().unwrap().push(String::from_utf8_lossy(&buffer[..read]).into_owned());
                let _ = stream.write_all(answer.as_bytes()).await;
                let _ = stream.flush().await;
                if for_ever {
                    loop {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        if stream.write_all(b"1\r\nx\r\n").await.is_err() || stream.flush().await.is_err() {
                            break;
                        }
                    }
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    Server { port, authority: ca.der().clone(), requests }
}

/// Every name is this computer, and each name asked is kept.
fn loopback(asked: Arc<Mutex<Vec<String>>>) -> Resolve {
    Arc::new(move |host: &str, port| {
        asked.lock().unwrap().push(format!("{host}:{port}"));
        Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))])
    })
}

fn short() -> Limits {
    Limits { connect: Duration::from_secs(2), total: Duration::from_millis(800), answer_bytes: 64 }
}

fn client(server: &Server, asked: &Arc<Mutex<Vec<String>>>) -> Outbound {
    let allowed = [format!("{HOST}:{}", server.port)];
    Outbound::new(&allowed, vec![server.authority.clone()], short()).unwrap().resolving_with(loopback(asked.clone()))
}

async fn get(client: &Outbound, url: &str) -> Result<http::Response<Vec<u8>>, Error> {
    client.send(http::Request::get(url).body(String::new()).unwrap()).await
}

const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nSet-Cookie: seen=1\r\n\r\nok";

#[tokio::test]
async fn a_configured_host_is_reached_with_nothing_about_the_server_but_its_name() {
    let server = server(OK, false).await;
    let asked = Arc::default();
    let client = client(&server, &asked);
    for _ in 0..2 {
        let answer = get(&client, &format!("https://ID.orbis.example:{}/a?b=c", server.port)).await.unwrap();
        assert_eq!((answer.status().as_u16(), answer.body().as_slice()), (200, &b"ok"[..]));
    }
    let requests = server.requests.lock().unwrap().clone();
    assert!(requests[0].starts_with("GET /a?b=c HTTP/1.1\r\n"), "{requests:?}");
    assert!(requests[0].to_ascii_lowercase().contains("\r\nuser-agent: khairan-server\r\n"), "{requests:?}");
    assert!(!requests[1].to_ascii_lowercase().contains("cookie"), "{requests:?}");
}

#[tokio::test]
async fn no_outbound_host_but_configured() {
    let server = server(OK, false).await;
    let asked = Arc::default();
    let client = client(&server, &asked);
    let port = server.port;
    for url in [
        format!("https://elsewhere.example:{port}/"),
        format!("https://{HOST}/"),
        format!("https://{HOST}:443/"),
        format!("https://{HOST}.:{port}/"),
        format!("https://{HOST}.elsewhere.example:{port}/"),
        format!("https://{HOST}:{port}@elsewhere.example/"),
        format!("https://elsewhere.example@{HOST}:{port}/"),
        format!("https://127.0.0.1:{port}/"),
        format!("http://{HOST}:{port}/"),
        "/relative".to_owned(),
    ] {
        let refused = get(&client, &url).await.expect_err(&url);
        assert!(matches!(refused, Error::NotAllowed { .. } | Error::Address), "{url}: {refused:?}");
    }
    // Refused before any name is looked up.
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());
    get(&client, &format!("https://{HOST}:{port}/")).await.unwrap();
    assert_eq!(*asked.lock().unwrap(), [format!("{HOST}:{port}")]);
}

#[tokio::test]
async fn a_refusal_names_the_host_and_the_key_to_add() {
    let server = server(OK, false).await;
    let refused = get(&client(&server, &Arc::default()), "https://keys.orbis.example/jwks").await.unwrap_err();
    let said = refused.to_string();
    assert!(said.contains("keys.orbis.example") && said.contains("identity_provider.other_hosts"), "{said}");
    assert!(!said.contains("jwks"), "{said}");
}

#[tokio::test]
async fn an_unknown_authority_is_an_error_that_names_the_host() {
    let server = server(OK, false).await;
    let allowed = [format!("{HOST}:{}", server.port)];
    let client = Outbound::new(&allowed, Vec::new(), short()).unwrap().resolving_with(loopback(Arc::default()));
    let failed = get(&client, &format!("https://{HOST}:{}/", server.port)).await.unwrap_err();
    assert!(matches!(failed, Error::Certificate { .. }), "{failed:?}");
    let said = failed.to_string();
    assert!(said.contains(HOST) && said.contains("identity_provider.ca_file"), "{said}");
    assert!(server.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_certificate_for_another_name_is_refused() {
    let server = server(OK, false).await;
    let allowed = [format!("other.orbis.example:{}", server.port)];
    let client = Outbound::new(&allowed, vec![server.authority.clone()], short()).unwrap().resolving_with(loopback(Arc::default()));
    let failed = get(&client, &format!("https://other.orbis.example:{}/", server.port)).await.unwrap_err();
    assert!(matches!(failed, Error::Certificate { .. }), "{failed:?}");
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let server = server("HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/\r\nContent-Length: 0\r\n\r\n", false).await;
    let asked = Arc::default();
    let failed = get(&client(&server, &asked), &format!("https://{HOST}:{}/", server.port)).await.unwrap_err();
    assert!(matches!(failed, Error::Redirect { .. }), "{failed:?}");
    assert_eq!(asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_answer_above_the_limit_is_refused() {
    const BIG: &str = "HTTP/1.1 200 OK\r\nContent-Length: 65\r\n\r\n\
                       xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";
    let server = server(BIG, false).await;
    let failed = get(&client(&server, &Arc::default()), &format!("https://{HOST}:{}/", server.port)).await;
    assert!(matches!(failed, Err(Error::TooLarge { .. })), "{failed:?}");
}

#[tokio::test]
async fn an_answer_that_never_ends_is_given_up_on() {
    let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    for (answer, for_ever) in [(chunked, true), ("", true), ("HTTP/1.1 200 OK\r\n", false)] {
        let server = server(answer, for_ever).await;
        let started = Instant::now();
        let failed = get(&client(&server, &Arc::default()), &format!("https://{HOST}:{}/", server.port)).await;
        assert!(failed.is_err(), "{failed:?}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}

#[tokio::test]
async fn a_host_that_does_not_answer_is_named() {
    let allowed = [format!("{HOST}:1")];
    let client = Outbound::new(&allowed, Vec::new(), short()).unwrap().resolving_with(loopback(Arc::default()));
    let failed = get(&client, &format!("https://{HOST}:1/")).await.unwrap_err();
    assert!(failed.to_string().contains(HOST), "{failed}");
}
