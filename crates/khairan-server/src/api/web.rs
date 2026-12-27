//! What the server's own pages call, under `/web/api`: internal, free to change, and opened by the
//! session cookie only. No `Authorization` header is ever read here.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use aws_lc_rs::digest::{SHA256, digest};
use axum::Router;
use axum::extract::{Extension, Path, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::routing::{delete, get, post};
use khairan_server_store::{Actor, Error, Id, Time, Tx};
use serde_json::{Value, json};

use super::{EVERYONE_CREATES_PROJECTS, Refusal, id, ok};
use crate::data::Data;
use crate::http::{self, Info};
use crate::oauth::{Clock, cookies};
use crate::sign_in::same;

/// The session's cookie. `__Host-`: only this origin, over HTTPS, can set it.
pub(crate) const SESSION_COOKIE: &str = "__Host-khairan-session";
/// The header that carries the session's CSRF token.
const CSRF_HEADER: &str = "x-csrf-token";

pub(super) struct Web {
    data: Data,
    clock: Clock,
    origin: String,
}

impl Web {
    pub(super) fn new(info: &Info, data: Data, clock: Clock) -> Arc<Self> {
        Arc::new(Self { data, clock, origin: info.public_url.clone() })
    }

    fn now(&self) -> Time {
        let since = (self.clock)().duration_since(UNIX_EPOCH).unwrap_or_default();
        Time::from_millis(i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
    }

    /// Runs `work` in one transaction of the store.
    async fn run<T: Send + 'static>(&self, work: impl FnOnce(&Tx<'_>) -> Result<T, Error> + Send + 'static) -> Result<T, Error> {
        let now = self.now();
        self.data.run(move |store| store.transaction(now, work)).await
    }
}

pub(super) fn routes(web: Arc<Web>) -> Router {
    Router::new()
        .route("/web/api/me", get(me))
        .route("/web/api/sign-out", post(sign_out))
        .route("/web/api/sessions", get(sessions))
        .route("/web/api/sessions/{id}", delete(end_session))
        .route("/web/api/devices/{id}", delete(revoke_device))
        .with_state(web)
}

/// The session's CSRF token, derived from its cookie: a page of another origin can make the browser
/// send the cookie, but reads neither.
#[derive(Clone)]
struct Csrf(String);

impl Csrf {
    fn of(session: &str) -> Self {
        let hash = digest(&SHA256, format!("khairan-csrf\0{session}").as_bytes());
        Self(hash.as_ref().iter().fold(String::new(), |mut hex, byte| {
            // Writing to a string cannot fail.
            let _ = write!(hex, "{byte:02x}");
            hex
        }))
    }
}

/// The one layer of everything under `/web/api`, paths that do not exist included: it asks for a
/// session, and for more before anything that changes something.
pub(super) async fn session(State(web): State<Arc<Web>>, mut request: Request, next: Next) -> Response {
    let under = request.uri().path().strip_prefix("/web/api").is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    if !under {
        return next.run(request).await;
    }
    // Two cookies of the name say nothing of which to believe.
    let mut sent = cookies(request.headers(), SESSION_COOKIE);
    let (Some(token), None) = (sent.next(), sent.next()) else { return Denied(Error::Unauthorized).into_response() };
    let token = token.to_owned();
    drop(sent);
    let csrf = Csrf::of(&token);
    let now = web.now();
    let actor = match web.data.run(move |store| store.session(now, &token)).await {
        Ok(actor) => actor,
        Err(why) => return Denied(why).into_response(),
    };
    let method = request.method();
    if method != Method::GET && method != Method::HEAD {
        if !from_our_own_page(request.headers(), &web.origin, &csrf) {
            return http::refusal(StatusCode::FORBIDDEN, "csrf_refused", "not sent by a page of this server");
        }
        if method != Method::DELETE && !is_json(request.headers()) {
            return http::refusal(StatusCode::UNSUPPORTED_MEDIA_TYPE, "invalid_request", "the body must be application/json");
        }
    }
    request.extensions_mut().insert(actor);
    request.extensions_mut().insert(csrf);
    next.run(request).await
}

/// The CSRF token, and the browser's own word on where the request comes from: a current browser
/// sends `Sec-Fetch-Site` or `Origin` with every change, and each that it sends must say us.
fn from_our_own_page(headers: &HeaderMap, origin: &str, csrf: &Csrf) -> bool {
    // `Err` when the header is there twice.
    let only = |name: &str| {
        let mut values = headers.get_all(name).iter();
        let first = values.next();
        match values.next() {
            None => Ok(first.map(|value| value.to_str().unwrap_or_default())),
            Some(_) => Err(()),
        }
    };
    let token = matches!(only(CSRF_HEADER), Ok(Some(token)) if same(token, &csrf.0));
    let (Ok(site), Ok(from)) = (only("sec-fetch-site"), only("origin")) else { return false };
    token && (site.is_some() || from.is_some()) && site.is_none_or(|site| site == "same-origin") && from.is_none_or(|from| from == origin)
}

fn is_json(headers: &HeaderMap) -> bool {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()?.split(';').next());
    kind.is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
}

/// A refusal of this door: the app's, but with no word of a bearer token.
struct Denied(Error);

impl From<Error> for Denied {
    fn from(error: Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for Denied {
    fn into_response(self) -> Response {
        match self.0 {
            Error::Unauthorized | Error::AccountClosed => http::refusal(StatusCode::UNAUTHORIZED, "unauthorized", "sign in first"),
            other => Refusal(other).into_response(),
        }
    }
}

type Answer = Result<Response, Denied>;

fn done() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn path_id(text: &str) -> Result<Id, Denied> {
    id(text).map_err(|refusal| Denied(refusal.0))
}

async fn me(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Extension(csrf): Extension<Csrf>) -> Answer {
    let account = web.run(move |tx| tx.account(&actor)).await?;
    Ok(ok(&json!({
        "id": account.id.to_string(),
        "name": account.name,
        "role": if account.administrator { "admin" } else { "member" },
        "can_create_projects": EVERYONE_CREATES_PROJECTS,
        "csrf_token": csrf.0,
    })))
}

async fn sign_out(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    let session = actor.session.ok_or(Denied(Error::Unauthorized))?;
    web.run(move |tx| tx.end_session(&actor, session)).await?;
    let forget = format!("{SESSION_COOKIE}=; Path=/; Max-Age=0; Secure; HttpOnly; SameSite=Lax");
    Ok((AppendHeaders([(header::SET_COOKIE, forget)]), done()).into_response())
}

async fn sessions(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    let (sessions, devices) = web.run(move |tx| Ok((tx.sessions(&actor)?, tx.devices(&actor)?))).await?;
    let sessions: Vec<Value> = sessions
        .iter()
        .map(|s| {
            json!({ "id": s.id.to_string(), "created_at": s.created_at.rfc3339(), "last_seen_at": s.last_seen_at.rfc3339(),
                    "ends_at": s.ends_at.rfc3339(), "current": s.current })
        })
        .collect();
    let devices: Vec<Value> = devices
        .iter()
        .map(|d| {
            json!({ "id": d.id.to_string(), "name": d.name, "created_at": d.created_at.rfc3339(),
                    "last_seen_at": d.last_seen_at.rfc3339() })
        })
        .collect();
    Ok(ok(&json!({ "sessions": sessions, "devices": devices })))
}

async fn end_session(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(session): Path<String>) -> Answer {
    let session = path_id(&session)?;
    web.run(move |tx| tx.end_session(&actor, session)).await?;
    Ok(done())
}

async fn revoke_device(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(device): Path<String>) -> Answer {
    let device = path_id(&device)?;
    web.run(move |tx| tx.revoke_device(&actor, device)).await?;
    Ok(done())
}
