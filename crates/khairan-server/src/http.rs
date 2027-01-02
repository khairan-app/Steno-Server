//! The HTTP service: what every request and answer goes through, whatever the route, and the
//! connections that carry them.

use std::io;
use std::net::IpAddr;
use std::panic::{AssertUnwindSafe, PanicHookInfo};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::body::{Body, HttpBody as _, to_bytes};
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use axum::{Extension, Router};
use futures_util::future::{Either, select};
use futures_util::{FutureExt as _, StreamExt as _};
use http_body_util::LengthLimitError;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::{Sleep, sleep, timeout};
use tokio_rustls::TlsAcceptor;

use crate::config::Policy;
use crate::limits::Reached;
use crate::oauth::waiting::declared;
use crate::pages::Page;
use crate::team_settings::TeamSettings;
use khairan_server_store::Rules;

/// Nothing of a browser's powers is used: this application never records.
const PERMISSIONS: &str = "accelerometer=(), autoplay=(), camera=(), display-capture=(), encrypted-media=(), fullscreen=(), \
                           geolocation=(), gyroscope=(), magnetometer=(), microphone=(), midi=(), payment=(), \
                           publickey-credentials-get=(), screen-wake-lock=(), usb=(), xr-spatial-tracking=()";

/// What a page of the web application may load: its own origin, nothing inline, no `eval`.
const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; \
                           connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub use crate::log::{Line, Log};
use crate::metrics::{Metrics, ShareRefused};

/// Marks the page that asks the person to let the app sign in: the one answer of the server's own
/// whose form is sent, and whose answer goes to the app on this computer. Only `oauth` makes one.
#[derive(Debug, Clone)]
pub(crate) struct ConsentPage {
    /// Where the app listens, `http://127.0.0.1:<port>`: a browser may apply `form-action` to the
    /// redirect that follows the form.
    pub(crate) app: String,
}

/// The address a request's connection comes from, which [`serve`] adds to every request.
#[derive(Debug, Clone, Copy)]
pub struct Peer(pub IpAddr);

/// What is answered to this computer when it is not the declared proxy: what tells that the server
/// is there, and can work.
const HEALTH: [&str; 2] = ["/healthz", "/readyz"];

/// The routes that take a file, when they are asked with `PUT`: [`guard`] leaves them the body, which
/// they read within bounds of their own once they know that the person may send it.
const UPLOADS: [&str; 3] = ["/api/v1/projects/{id}/file", "/api/v1/projects/{id}/meetings/{share_id}", "/api/v1/meetings/{entry}/file"];

/// Between two lines that say a connection was refused.
const BETWEEN_REFUSALS: Duration = Duration::from_secs(60);

/// Who [`serve_from`] lets in: with `reverse_proxy.addresses`, the server is reached through those
/// only (Q50). None lets everybody in.
pub struct Door {
    proxies: Vec<IpAddr>,
    log: Log,
    /// When the last refusal was said.
    said: Mutex<Option<Instant>>,
}

impl std::fmt::Debug for Door {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Door").field("proxies", &self.proxies).finish_non_exhaustive()
    }
}

/// What a connection gets.
#[derive(Debug, PartialEq, Eq)]
enum Admitted {
    Whole,
    /// [`HEALTH`] and nothing else.
    Health,
    Nothing,
}

impl Door {
    pub fn new(proxies: Vec<IpAddr>, log: Log) -> Self {
        Self { proxies, log, said: Mutex::new(None) }
    }

    fn admits(&self, peer: IpAddr) -> Admitted {
        if self.proxies.is_empty() || declared(peer, &self.proxies) {
            Admitted::Whole
        } else if peer.to_canonical().is_loopback() {
            Admitted::Health
        } else {
            Admitted::Nothing
        }
    }

    /// Without the address, and once a minute at most: whoever connects chooses how often.
    fn refused(&self, peer: IpAddr) {
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        if said.is_some_and(|at| at.elapsed() < BETWEEN_REFUSALS) {
            return;
        }
        *said = Some(Instant::now());
        let why = "refused a connection from an address that is not in reverse_proxy.addresses. List there every address the \
                   proxy connects from, IPv4 and IPv6; in a container network, give the proxy a fixed one. From this computer, \
                   only /healthz and /readyz are answered. Said once a minute at most";
        let family = if peer.to_canonical().is_ipv4() { "ipv4" } else { "ipv6" };
        (self.log)(Line::warn("connection_refused").word("family", family).said("why", why));
    }
}

/// On a request of a connection that gets [`Admitted::Health`].
#[derive(Clone)]
struct HealthOnly(Arc<Door>);

/// Set once a request was answered without having been read to its end: its connection then goes on
/// reading for a while before it closes ([`Stalling`]).
#[derive(Clone, Default)]
struct LeftUnread(Arc<AtomicBool>);

/// How long a closing connection goes on reading what nobody asked for, so that a client that is still
/// sending gets the answer: closed with bytes unread, a connection is reset, and the answer may be lost.
const LINGER: Duration = Duration::from_secs(5);

/// What the server says about itself.
#[derive(Debug, Clone)]
pub struct Info {
    /// Made with the database and kept in it.
    pub server_id: String,
    pub name: String,
    pub public_url: String,
    pub policy: Policy,
    /// `policy.team_settings_file`, as it is handed out.
    pub team_settings: Option<Arc<TeamSettings>>,
    /// `false` when `access.project_creators` names who may create a project.
    pub everyone_creates_projects: bool,
    /// `version.old_after_days`.
    pub old_after_days: Option<u32>,
    /// The rules of the configuration, as the log keeps them and the administration shows them.
    pub rules: Rules,
}

/// The bounds on what a client may send and on how long it may take.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub header_bytes: usize,
    pub headers: usize,
    /// For every route but the uploads (`UPLOADS`), which have their own.
    pub body_bytes: usize,
    /// To finish a TLS handshake, to send the headers, and to stay idle between two requests.
    pub header_timeout: Duration,
    /// For a whole body, and for an upload the longest wait between two pieces of it.
    pub body_timeout: Duration,
    /// For the whole file of an upload.
    pub upload_timeout: Duration,
    /// How long an upload waits for room in memory, and then for its turn to be read.
    pub upload_turn: Duration,
    /// How long the files of one person may take to read in ten minutes.
    pub upload_reading: Duration,
    /// How many events of the log the shares and the moves of one person may write in a day.
    pub events_written: u32,
    /// How long an answer may wait for the client to take any of it.
    pub stall_timeout: Duration,
    pub connections: usize,
    /// What requests in progress are given when the server stops.
    pub shutdown_grace: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            header_bytes: 16 * 1024,
            headers: 64,
            body_bytes: 64 * 1024,
            header_timeout: Duration::from_secs(10),
            body_timeout: Duration::from_secs(10),
            // The largest file, at 2.3 Mbit/s.
            upload_timeout: Duration::from_secs(120),
            upload_turn: Duration::from_secs(30),
            upload_reading: Duration::from_secs(30),
            // A project of 2,000 meetings sent, then updated whole a hundred times, less one.
            events_written: 200_000,
            stall_timeout: Duration::from_secs(30),
            connections: 512,
            shutdown_grace: Duration::from_secs(10),
        }
    }
}

/// The routes that exist today. Pass them through [`guard`] before serving them.
pub fn routes(info: &Info) -> Router {
    let server = json!({
        "server_id": info.server_id,
        "name": info.name,
        "server_version": env!("CARGO_PKG_VERSION"),
        "api_versions": [1],
        "sign_in": {
            "authorization_endpoint": format!("{}/oauth/authorize", info.public_url),
            "token_endpoint": format!("{}/oauth/token", info.public_url),
            "revocation_endpoint": format!("{}/oauth/revoke", info.public_url),
        },
        "policy": {
            "transcripts_allowed": info.policy.transcripts_allowed,
            "min_sync_interval_s": info.policy.min_sync_interval_s,
            "max_file_bytes": info.policy.max_file_bytes,
        },
    })
    .to_string();
    Router::new()
        .route("/api/v1/server", get(move || async move { ([(header::CONTENT_TYPE, "application/json")], server) }))
        .route("/healthz", get(|| async { "ok" }))
}

#[derive(Clone)]
struct Guard {
    https: bool,
    body_bytes: usize,
    body_timeout: Duration,
    log: Log,
    metrics: Arc<Metrics>,
}

/// Puts every route of `router`, and its answers for unknown paths and methods, behind the same
/// bounds, headers, error shape and log. A route added afterwards is not covered.
pub fn guard(router: Router, info: &Info, limits: &Limits, log: Log, metrics: Arc<Metrics>) -> Router {
    let https = info.public_url.starts_with("https://");
    let guard = Guard { https, body_bytes: limits.body_bytes, body_timeout: limits.body_timeout, log, metrics };
    router.layer(from_fn_with_state(guard, guarded))
}

async fn guarded(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    let started = Instant::now();
    // Never what the client wrote: a method can be any word, and a path holds ids.
    let method = match *request.method() {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::DELETE => "DELETE",
        Method::OPTIONS => "OPTIONS",
        Method::PATCH => "PATCH",
        _ => "other",
    };
    let route = request.extensions().get::<MatchedPath>().cloned();

    let answered = AssertUnwindSafe(bounded(&guard, request, next)).catch_unwind().await;
    let mut response = answered.unwrap_or_else(|_panic| error(StatusCode::INTERNAL_SERVER_ERROR));

    let page = response.extensions().get::<Page>().copied();
    if guard.https {
        response.headers_mut().insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    }
    let (policy, cache) = match page {
        Some(Page { immutable }) => (PAGE_POLICY, if immutable { "public, max-age=31536000, immutable" } else { "no-store" }),
        None => ("default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'", "no-store"),
    };
    // The address was checked to be a loopback one with a port: it can hold nothing else.
    let consent = response.extensions().get::<ConsentPage>().and_then(|ConsentPage { app }| {
        let policy = format!(
            "default-src 'none'; style-src 'self'; img-src 'self'; base-uri 'none'; form-action 'self' {app}; frame-ancestors 'none'"
        );
        HeaderValue::try_from(policy).ok()
    });
    // With no referrer at all, a browser names no origin with a form: within this origin it may.
    let referrer = if consent.is_some() { "same-origin" } else { "no-referrer" };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, policy),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, referrer),
        (header::CACHE_CONTROL, cache),
        (HeaderName::from_static("permissions-policy"), PERMISSIONS),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if let Some(consent) = consent {
        headers.insert(header::CONTENT_SECURITY_POLICY, consent);
    }

    let status = response.status();
    let line = if status.is_server_error() { Line::error("request") } else { Line::info("request") };
    let mut line = line
        .word("method", method)
        .pattern(route.as_ref())
        .number("status", status.as_u16())
        .number("duration_ms", u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
    if let Some(Fault(what)) = response.extensions().get() {
        line = line.said("fault", what);
    }
    if let Some(ShareRefused(rule)) = response.extensions().get() {
        line = line.word("rule", rule);
    }
    guard.metrics.request(route.as_ref(), &response, started.elapsed());
    if let Some(&Reached { limit, first: true, by }) = response.extensions().get() {
        let said = Line::warn("limit_reached").word("limit", limit);
        (guard.log)(match by {
            Some((who, id)) => said.id(who, id),
            None => said,
        });
    }
    (guard.log)(line);
    response
}

/// Reads the body, within its bounds, before the handler runs. Only an upload reads its own.
async fn bounded(guard: &Guard, request: Request, next: Next) -> Response {
    if let Some(HealthOnly(door)) = request.extensions().get()
        && !HEALTH.contains(&request.uri().path())
    {
        if let Some(&Peer(peer)) = request.extensions().get() {
            door.refused(peer);
        }
        return refused(StatusCode::FORBIDDEN);
    }
    let route = request.extensions().get::<MatchedPath>().map(MatchedPath::as_str);
    if request.method() == Method::PUT && route.is_some_and(|route| UPLOADS.contains(&route)) {
        return shaped(unread(request, next).await);
    }
    let declared = request.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    if declared.is_some_and(|length| u64::try_from(guard.body_bytes).is_ok_and(|most| length > most)) {
        return refused(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let (parts, body) = request.into_parts();
    let body = match timeout(guard.body_timeout, to_bytes(body, guard.body_bytes)).await {
        Ok(Ok(body)) => body,
        Ok(Err(failed)) => {
            return refused(match failed.into_inner().is::<LengthLimitError>() {
                true => StatusCode::PAYLOAD_TOO_LARGE,
                false => StatusCode::BAD_REQUEST,
            });
        }
        Err(_) => return refused(StatusCode::BAD_REQUEST),
    };
    shaped(next.run(Request::from_parts(parts, Body::from(body))).await)
}

/// Lets a handler read the body, or answer without it: the connection cannot go on then.
async fn unread(request: Request, next: Next) -> Response {
    let left = request.extensions().get::<LeftUnread>().cloned().unwrap_or_default();
    let (parts, body) = request.into_parts();
    let ended = Arc::new(AtomicBool::new(body.is_end_stream()));
    let end = ended.clone();
    let mark = futures_util::stream::poll_fn(move |_| {
        end.store(true, Ordering::Relaxed);
        Poll::Ready(None)
    });
    let body = Body::from_stream(body.into_data_stream().chain(mark));
    let mut response = next.run(Request::from_parts(parts, body)).await;
    if !ended.load(Ordering::Relaxed) {
        left.0.store(true, Ordering::Relaxed);
        response.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

/// What the framework refuses by itself, in plain text or with nothing, gets the contract's shape. A
/// handler writes JSON, or a page for a person.
fn shaped(response: Response) -> Response {
    let status = response.status();
    let written =
        response.headers().get(header::CONTENT_TYPE).is_some_and(|kind| kind == "application/json" || kind == "text/html; charset=utf-8");
    if written || !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    let mut shaped = error(status);
    if let Some(allow) = response.headers().get(header::ALLOW) {
        shaped.headers_mut().insert(header::ALLOW, allow.clone());
    }
    shaped
}

/// An answer given without having read the request to its end: the connection cannot go on.
fn refused(status: StatusCode) -> Response {
    let mut response = error(status);
    response.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

/// What failed on the server's side, to be written on the request's log line and nowhere else.
/// It holds no name, title, token or path: whoever makes one is bound to that.
#[derive(Debug, Clone)]
pub(crate) struct Fault(pub(crate) String);

/// The contract's error body.
pub(crate) fn refusal(status: StatusCode, code: &str, message: &str) -> Response {
    let body = json!({ "error": { "code": code, "message": message } }).to_string();
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// The contract's error body, with the one of its codes that fits the status.
pub(crate) fn error(status: StatusCode) -> Response {
    let (status, code, message) = match status.as_u16() {
        401 => (status, "unauthorized", "a valid token is required"),
        403 => (status, "forbidden", "not allowed"),
        404 => (status, "not_found", "not found"),
        405 => (status, "invalid_request", "this method is not allowed here"),
        413 => (status, "too_large", "the request body is too large"),
        429 => (status, "rate_limited", "too many requests"),
        503 => (status, "unavailable", "the server is unavailable"),
        400..=499 => (StatusCode::BAD_REQUEST, "invalid_request", "the request cannot be read"),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, "server_error", "the server failed"),
    };
    refusal(status, code, message)
}

/// What the panic hook writes: where, never the message, which may hold what was being read.
pub fn panic_report(panic: &PanicHookInfo<'_>) -> Line {
    let line = Line::error("panic");
    match panic.location() {
        Some(at) => line.said("file", at.file()).number("line", at.line()).number("column", at.column()),
        None => line,
    }
}

/// Completes on SIGTERM or SIGINT. The signals are caught from the call on, not from the first wait.
pub fn stop_signal() -> io::Result<impl Future<Output = ()>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        select(pin!(terminate.recv()), pin!(interrupt.recv())).await;
    })
}

/// Serves `app` to everybody until `stop` completes, then ends the requests in progress within the
/// grace time.
pub async fn serve(listener: TcpListener, app: Router, tls: Option<TlsAcceptor>, limits: Limits, stop: impl Future<Output = ()>) {
    let open = Door::new(Vec::new(), Arc::new(|_| {}));
    serve_from(open, listener, app, tls, limits, stop).await;
}

/// [`serve`] to whom `door` lets in. A connection it refuses is closed before anything of it is
/// read. `app` must be behind [`guard`], which is what holds this computer to its health checks.
pub async fn serve_from(
    door: Door,
    listener: TcpListener,
    app: Router,
    tls: Option<TlsAcceptor>,
    limits: Limits,
    stop: impl Future<Output = ()>,
) {
    let door = Arc::new(door);
    let places = Arc::new(Semaphore::new(limits.connections));
    let (closing, _) = watch::channel(false);
    let mut connections = JoinSet::new();
    let mut stop = pin!(stop);
    loop {
        // A place first: past the limit, clients wait in the system's queue, unread.
        let next = async {
            let place = places.clone().acquire_owned().await;
            (place, listener.accept().await)
        };
        let Either::Right(((place, accepted), _)) = select(stop.as_mut(), pin!(next)).await else {
            break;
        };
        while connections.try_join_next().is_some() {}
        match accepted {
            Ok((stream, peer)) => {
                let app = match door.admits(peer.ip()) {
                    Admitted::Whole => app.clone(),
                    Admitted::Health => app.clone().layer(Extension(HealthOnly(door.clone()))),
                    // Closed as it is: nothing of it is read, and nothing is written to it.
                    Admitted::Nothing => {
                        door.refused(peer.ip());
                        continue;
                    }
                };
                let left = LeftUnread::default();
                let app = app.layer(Extension(Peer(peer.ip()))).layer(Extension(left.clone()));
                let stream = Stalling { stream, limit: limits.stall_timeout, waiting: None, left, lingering: None };
                let task = connection(stream, tls.clone(), app, limits, closing.subscribe());
                connections.spawn(async move {
                    task.await;
                    drop(place);
                });
            }
            // Out of file descriptors, for one: waiting is all there is to do.
            Err(_) => sleep(Duration::from_millis(100)).await,
        }
    }
    drop(listener);
    // Nobody listening means nothing to end.
    let _ = closing.send(true);
    let _ = timeout(limits.shutdown_grace, async { while connections.join_next().await.is_some() {} }).await;
    connections.shutdown().await;
}

async fn connection(stream: Stalling, tls: Option<TlsAcceptor>, app: Router, limits: Limits, mut closing: watch::Receiver<bool>) {
    let Some(tls) = tls else {
        return requests(stream, app, limits, closing).await;
    };
    let handshake = timeout(limits.header_timeout, tls.accept(stream));
    let shaken = match select(pin!(handshake), pin!(closing.wait_for(|closing| *closing))).await {
        Either::Left((Ok(Ok(stream)), _)) => Some(stream),
        _ => None,
    };
    if let Some(stream) = shaken {
        requests(stream, app, limits, closing).await;
    }
}

async fn requests(stream: impl AsyncRead + AsyncWrite + Unpin, app: Router, limits: Limits, mut closing: watch::Receiver<bool>) {
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.header_timeout)
        .max_buf_size(limits.header_bytes)
        .max_headers(limits.headers)
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app));
    let mut connection = pin!(connection);
    // How a connection fails is the client's doing and is not logged.
    let stopping = matches!(select(connection.as_mut(), pin!(closing.wait_for(|closing| *closing))).await, Either::Right(_));
    if stopping {
        connection.as_mut().graceful_shutdown();
        let _ = connection.await;
    }
}

/// A connection that fails when the client stops taking what is sent to it, and that closes without
/// losing the answer to a request that was not read to its end.
struct Stalling {
    stream: TcpStream,
    limit: Duration,
    waiting: Option<Pin<Box<Sleep>>>,
    left: LeftUnread,
    /// Until when it goes on reading, once it is closing.
    lingering: Option<Pin<Box<Sleep>>>,
}

impl Stalling {
    fn watch<T>(&mut self, cx: &mut Context<'_>, written: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        if written.is_ready() {
            self.waiting = None;
            return written;
        }
        let limit = self.limit;
        let waiting = self.waiting.get_or_insert_with(|| Box::pin(sleep(limit)));
        waiting.as_mut().poll(cx).map(|()| Err(io::ErrorKind::TimedOut.into()))
    }

    /// Reads what still comes, and drops it, until the client closes its side or [`LINGER`] passes.
    fn linger(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let until = self.lingering.get_or_insert_with(|| Box::pin(sleep(LINGER)));
        let mut dropped = [0; 16 * 1024];
        loop {
            if until.as_mut().poll(cx).is_ready() {
                return Poll::Ready(());
            }
            let mut piece = ReadBuf::new(&mut dropped);
            match Pin::new(&mut self.stream).poll_read(cx, &mut piece) {
                Poll::Ready(Ok(())) if !piece.filled().is_empty() => {}
                Poll::Ready(_) => return Poll::Ready(()),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

impl AsyncRead for Stalling {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stalling {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.watch(cx, written)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let flushed = Pin::new(&mut self.stream).poll_flush(cx);
        self.watch(cx, flushed)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.lingering.is_none() {
            let closed = Pin::new(&mut self.stream).poll_shutdown(cx);
            let closed = self.watch(cx, closed);
            if !matches!(closed, Poll::Ready(Ok(()))) || !self.left.0.load(Ordering::Relaxed) {
                return closed;
            }
        }
        self.linger(cx).map(Ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_gets_what_with_and_without_a_declared_proxy() {
        let door = |proxies: &[&str]| Door::new(proxies.iter().map(|a| a.parse().unwrap()).collect(), Arc::new(|_| {}));
        let gets = |door: &Door, from: &str| door.admits(from.parse().unwrap());

        let open = door(&[]);
        for from in ["127.0.0.1", "203.0.113.7", "2001:db8::7"] {
            assert_eq!(gets(&open, from), Admitted::Whole, "{from}");
        }
        let behind = door(&["10.0.0.2", "2001:db8::2", "::ffff:10.0.0.3"]);
        for from in ["10.0.0.2", "::ffff:10.0.0.2", "10.0.0.3", "::ffff:10.0.0.3", "2001:db8::2"] {
            assert_eq!(gets(&behind, from), Admitted::Whole, "{from}");
        }
        for from in ["127.0.0.1", "127.0.0.6", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(gets(&behind, from), Admitted::Health, "{from}");
        }
        for from in ["10.0.0.4", "::ffff:10.0.0.4", "2001:db8::4", "0.0.0.0", "::"] {
            assert_eq!(gets(&behind, from), Admitted::Nothing, "{from}");
        }
    }
}
