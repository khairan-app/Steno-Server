//! The one way the server opens a connection (guarantee G9): HTTPS to the hosts and ports its
//! operator configured, with certificates always checked. No redirect is followed, no cookie kept,
//! and no proxy is read from the environment.
//!
//! A crate of its own so that no other one depends on an HTTP client.

use std::fmt;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs as _};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use hyper::client::conn::http1;
use hyper::http::header::{HOST, HeaderValue, USER_AGENT};
use hyper::http::{Request, Response, Uri};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{self, ClientConfig, RootCertStore};

pub use hyper::http;
pub use tokio_rustls::rustls::pki_types::CertificateDer;

/// Turns a host and a port into addresses. Replaced by the tests.
pub type Resolve = Arc<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

/// The bounds on one exchange.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// To find the host, connect and finish the TLS handshake.
    pub connect: Duration,
    /// For the whole exchange, the end of the answer included.
    pub total: Duration,
    pub answer_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { connect: Duration::from_secs(5), total: Duration::from_secs(15), answer_bytes: 1024 * 1024 }
    }
}

/// Why nothing was obtained. Names a host and a port at most: never a path, a query nor a header.
#[derive(Debug)]
pub enum Error {
    /// Not an `https://` address with a host and without a user name.
    Address,
    NotAllowed {
        host: String,
    },
    Certificate {
        host: String,
        why: rustls::Error,
    },
    Connect {
        host: String,
        why: io::ErrorKind,
    },
    TimedOut {
        host: String,
    },
    Redirect {
        host: String,
    },
    TooLarge {
        host: String,
    },
    /// The connection broke, or what came back is not HTTP.
    Exchange {
        host: String,
    },
    /// The client cannot be built.
    Setup(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Address => f.write_str("not an https:// address of a host"),
            Self::NotAllowed { host } => write!(
                f,
                "{host} is not a host this server may reach: if the identity provider needs it, add it to \
                 identity_provider.other_hosts"
            ),
            Self::Certificate { host, why } => write!(
                f,
                "the certificate of {host} is refused ({why}): if an authority of the company signed it, give that \
                 authority in identity_provider.ca_file"
            ),
            Self::Connect { host, why } => write!(f, "{host} cannot be reached: {why}"),
            Self::TimedOut { host } => write!(f, "{host} took too long to answer"),
            Self::Redirect { host } => write!(f, "{host} answered with a redirect, which is not followed"),
            Self::TooLarge { host } => write!(f, "the answer of {host} is too large"),
            Self::Exchange { host } => write!(f, "the exchange with {host} failed"),
            Self::Setup(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

/// Asks the server running on this computer whether it answers, for the health check of a
/// container, which has no other program to ask with. It refuses any address but a loopback one, so
/// it can be turned on nobody.
///
/// Where the server ends TLS itself, the certificate is made for its public name, not for this
/// address: what is asked in clear is then refused with a TLS alert, which shows as well that the
/// server is reading, and no certificate is accepted unchecked.
pub async fn ask_own_health(server: SocketAddr, tls: bool, within: Duration) -> Result<(), &'static str> {
    if !server.ip().is_loopback() {
        return Err("only this computer is asked");
    }
    let answered = async {
        let mut stream = TcpStream::connect(server).await.map_err(|_error| "nothing is listening")?;
        let request = b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
        stream.write_all(request).await.map_err(|_error| "the server closed the connection")?;
        // What tells them apart: the status of an HTTP answer, or the first byte of a TLS alert.
        let expected: &[u8] = if tls { &[0x15] } else { b"HTTP/1.1 200" };
        let mut start = vec![0; expected.len()];
        stream.read_exact(&mut start).await.map_err(|_error| "the server did not answer")?;
        if start == expected { Ok(()) } else { Err("the server does not answer as it should") }
    };
    timeout(within, answered).await.unwrap_or(Err("the server took too long to answer"))
}

/// The client. It reaches the hosts it was built with and no other.
pub struct Outbound {
    /// Each as `host:port`, in lowercase.
    allowed: Vec<String>,
    tls: TlsConnector,
    resolve: Resolve,
    limits: Limits,
}

impl fmt::Debug for Outbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Outbound").field("allowed", &self.allowed).field("limits", &self.limits).finish_non_exhaustive()
    }
}

/// Where an address leads: the host and the port, as written in the list of allowed ones.
struct Target {
    /// Without the brackets of an IPv6 address.
    name: String,
    port: u16,
    key: String,
}

fn target(uri: &Uri) -> Result<Target, Error> {
    let authority = uri.authority().filter(|_| uri.scheme_str() == Some("https")).ok_or(Error::Address)?;
    if authority.as_str().contains('@') {
        return Err(Error::Address);
    }
    let host = authority.host().to_ascii_lowercase();
    let port = match authority.port() {
        Some(port) => port.as_str().parse().map_err(|_error| Error::Address)?,
        // `host:` and `host:99999` have no port the parser accepts.
        None if authority.as_str().len() == host.len() => 443,
        None => return Err(Error::Address),
    };
    let name = host.trim_start_matches('[').trim_end_matches(']').to_owned();
    if name.is_empty() {
        return Err(Error::Address);
    }
    Ok(Target { name, port, key: format!("{host}:{port}") })
}

impl Outbound {
    /// `hosts` are `host` or `host:port`, the port 443 when left out. `authorities` are trusted in
    /// addition to those of the system.
    pub fn new(hosts: &[String], authorities: Vec<CertificateDer<'static>>, limits: Limits) -> Result<Self, Error> {
        let allowed = hosts
            .iter()
            .map(|host| {
                let uri = format!("https://{host}").parse::<Uri>().map_err(|_error| Error::Address)?;
                Ok(target(&uri)?.key)
            })
            .collect::<Result<_, Error>>()?;

        let mut roots = RootCertStore::empty();
        // One unreadable certificate of the system does not stop the others from being used.
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        for authority in authorities {
            roots.add(authority).map_err(|_error| Error::Setup("a certificate authority cannot be used"))?;
        }
        if roots.is_empty() {
            return Err(Error::Setup("no certificate authority: the system has none and none is configured"));
        }
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut tls = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .map_err(|_error| Error::Setup("TLS cannot be set up"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];

        let resolve: Resolve = Arc::new(|host, port| Ok((host, port).to_socket_addrs()?.collect()));
        Ok(Self { allowed, tls: TlsConnector::from(Arc::new(tls)), resolve, limits })
    }

    #[must_use]
    pub fn resolving_with(self, resolve: Resolve) -> Self {
        Self { resolve, ..self }
    }

    /// Whether `url` may be requested. Looks up nothing.
    pub fn check(&self, url: &str) -> Result<(), Error> {
        self.allowed_target(&url.parse().map_err(|_error| Error::Address)?).map(drop)
    }

    fn allowed_target(&self, uri: &Uri) -> Result<Target, Error> {
        let target = target(uri)?;
        if !self.allowed.contains(&target.key) {
            return Err(Error::NotAllowed { host: target.key });
        }
        Ok(target)
    }

    /// One request on a connection of its own. Every status but a redirect is an answer.
    pub async fn send(&self, mut request: Request<String>) -> Result<Response<Vec<u8>>, Error> {
        // Before anything else: nothing is even looked up for a host that is not allowed.
        let target = self.allowed_target(request.uri())?;
        let host = target.key.clone();
        let written = request.uri().authority().map(|a| a.as_str()).unwrap_or_default();
        let written = HeaderValue::from_str(written).map_err(|_error| Error::Address)?;
        let path = request.uri().path_and_query().map_or("/", |path| path.as_str());
        *request.uri_mut() = path.parse().map_err(|_error| Error::Address)?;
        request.headers_mut().insert(HOST, written);
        request.headers_mut().insert(USER_AGENT, HeaderValue::from_static("khairan-server"));
        timeout(self.limits.total, self.exchange(target, request)).await.unwrap_or(Err(Error::TimedOut { host }))
    }

    async fn exchange(&self, target: Target, request: Request<String>) -> Result<Response<Vec<u8>>, Error> {
        let host = target.key.clone();
        let stream = timeout(self.limits.connect, self.connect(target))
            .await
            .unwrap_or_else(|_elapsed| Err(Error::TimedOut { host: host.clone() }))?;
        let failed = || Error::Exchange { host: host.clone() };
        let (mut sender, connection) =
            http1::Builder::new().max_buf_size(64 * 1024).handshake(TokioIo::new(stream)).await.map_err(|_error| failed())?;
        // Ends with the sender, or with this exchange when it is given up on.
        let mut connections = tokio::task::JoinSet::new();
        connections.spawn(connection);
        let response = sender.send_request(request).await.map_err(|_error| failed())?;
        if response.status().is_redirection() {
            return Err(Error::Redirect { host });
        }
        let (parts, body) = response.into_parts();
        let body = Limited::new(body, self.limits.answer_bytes)
            .collect()
            .await
            .map_err(|error| if error.is::<LengthLimitError>() { Error::TooLarge { host: host.clone() } } else { failed() })?;
        Ok(Response::from_parts(parts, body.to_bytes().to_vec()))
    }

    async fn connect(&self, target: Target) -> Result<tokio_rustls::client::TlsStream<TcpStream>, Error> {
        let Target { name, port, key: host } = target;
        let unreachable = |why: io::ErrorKind| Error::Connect { host: host.clone(), why };
        let (resolve, asked) = (self.resolve.clone(), name.clone());
        let addresses = tokio::task::spawn_blocking(move || resolve(&asked, port))
            .await
            .map_err(|_error| unreachable(io::ErrorKind::Other))?
            .map_err(|error| unreachable(error.kind()))?;
        let stream = TcpStream::connect(addresses.as_slice()).await.map_err(|error| unreachable(error.kind()))?;
        let server = ServerName::try_from(name).map_err(|_error| Error::Address)?;
        self.tls.connect(server, stream).await.map_err(|error| {
            match error.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()) {
                Some(why @ rustls::Error::InvalidCertificate(_)) => Error::Certificate { host: host.clone(), why: why.clone() },
                _ => unreachable(error.kind()),
            }
        })
    }
}
