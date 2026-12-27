//! What the app asks with a token: section 13 of the app's `docs/contracts.md`, which fixes every
//! path, shape, status and code here.
//!
//! **Nothing under `/api/v1` but `/server` is answered without a token**, a path that does not
//! exist included. One layer over all the routes sees to it, so a route added under that prefix is
//! covered without doing anything.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, put};
use futures_util::stream;
use khairan_server_store::{
    Account, Actor, Error, FileHash, Id, MANIFEST_ENTRIES, MANIFEST_PROJECTS, Meeting, Project, Right, Role, Store, Time, Tx,
};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;
use tokio::time::Instant;

use crate::data::Data;
use crate::http::{self, Fault, Info, Limits, Log, guard, routes};
use crate::metrics::{Metrics, Reached};
use crate::oauth::Clock;
use crate::pages::{BUILT, pages};

/// The contract's bounds on the time between two periodic fetches, in seconds.
const SYNC_INTERVAL: (u64, u64) = (1_800, 86_400);
/// The sync button: once a minute at most, per device.
const SYNC_WINDOW: Duration = Duration::from_secs(60);
/// The most devices remembered within one window.
const SYNC_DEVICES: usize = 100_000;

/// What the app accepts of a manifest; the two counts are the store's.
const MANIFEST_BYTES: usize = 16 * 1024 * 1024;

/// How much of a file is in memory at once, per download.
const CHUNK: usize = 64 * 1024;

mod web;

pub(crate) use web::SESSION_COOKIE;

struct Api {
    everyone_creates_projects: bool,
    data: Data,
    server_id: String,
    min_interval_s: u64,
    syncs: Mutex<Syncs>,
}

/// The whole service: the public routes, these, those of `sign_in`, which ask for no token, and the
/// bounds every request goes through.
pub fn app(info: &Info, data: Data, sign_in: Router, clock: Clock, limits: &Limits, log: Log, metrics: Arc<Metrics>) -> Router {
    let web = web::Web::new(info, data.clone(), clock, log.clone(), metrics.clone());
    let api = Arc::new(Api {
        everyone_creates_projects: info.everyone_creates_projects,
        data: data.clone(),
        server_id: info.server_id.clone(),
        min_interval_s: info.policy.min_sync_interval_s.clamp(SYNC_INTERVAL.0, SYNC_INTERVAL.1),
        syncs: Mutex::default(),
    });
    let signed_in = Router::new()
        .route("/api/v1/me", get(me))
        .route("/api/v1/projects", get(projects).post(create_project))
        .route("/api/v1/subscriptions/{project_id}", put(subscribe).delete(unsubscribe))
        .route("/api/v1/meetings/{entry}", delete(withdraw))
        .route("/api/v1/meetings/{entry}/file", get(meeting_file))
        .route("/api/v1/sync", get(sync))
        // There are none yet, which is what the contract's `not_found` says.
        .route("/api/v1/team-settings", get(|| async { Refusal(Error::NotFound) }))
        .with_state(api);
    // The layer goes over all of them: a router merged after it would bring a fallback of its own,
    // and unknown paths under `/api/v1` would be answered without a token.
    let readiness = Router::new()
        .route("/readyz", get(ready))
        .with_state(Arc::new(Readiness { data: data.clone(), last: tokio::sync::Mutex::default() }));
    let router = routes(info).merge(readiness).merge(signed_in).merge(web::routes(web.clone())).merge(sign_in);
    let router = pages(router, BUILT);
    // Two doors, a layer each: the app's token opens nothing of the browser's, and the other way round.
    let router = router.layer(from_fn_with_state(data, authenticate)).layer(from_fn_with_state(web, web::session));
    guard(router, info, limits, log, metrics)
}

/// How long an answer about readiness is given again.
const READY_FOR: Duration = Duration::from_secs(1);

/// The last look at the store, and when. Held while looking: whoever asks meanwhile gets that look.
struct Readiness {
    data: Data,
    last: tokio::sync::Mutex<Option<(Instant, bool)>>,
}

/// Whether the server can work, to anybody: yes or no, and nothing of why. No token is asked, so
/// the store is looked at once a second at most, however many ask.
async fn ready(State(readiness): State<Arc<Readiness>>) -> Response {
    let mut last = readiness.last.lock().await;
    let ready = match *last {
        Some((at, ready)) if at.elapsed() < READY_FOR => ready,
        _ => {
            let ready = readiness.data.run(|store| Ok(store.ready())).await.unwrap_or(false);
            *last = Some((Instant::now(), ready));
            ready
        }
    };
    if ready { "ok".into_response() } else { http::error(StatusCode::SERVICE_UNAVAILABLE) }
}

/// The one place that reads `Authorization`. Handlers get the [`Actor`] it leaves, and none when
/// it did not run.
async fn authenticate(State(data): State<Data>, mut request: Request, next: Next) -> Response {
    let under_api = request.uri().path().strip_prefix("/api/v1").is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    if !under_api || request.uri().path() == "/api/v1/server" {
        return next.run(request).await;
    }
    let Some(token) = bearer(request.headers()) else { return Refusal(Error::Unauthorized).into_response() };
    match data.run(move |store| store.authenticate(Time::now(), &token)).await {
        Ok(actor) => {
            request.extensions_mut().insert(actor);
            next.run(request).await
        }
        Err(e) => Refusal(e).into_response(),
    }
}

/// The token of the one `Authorization` header. Two headers name nobody.
fn bearer(headers: &HeaderMap) -> Option<String> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else { return None };
    let (scheme, token) = value.to_str().ok()?.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then(|| token.to_owned())
}

/// The store's refusals, as the contract says them: the one place that maps them.
struct Refusal(Error);

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self(error)
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, code, message) = match &self.0 {
            Error::Unauthorized | Error::AccountClosed => {
                let mut response = http::error(StatusCode::UNAUTHORIZED);
                response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
                return response;
            }
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found", "not found"),
            Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "not allowed"),
            Error::NotYours => (StatusCode::FORBIDDEN, "not_yours", "shared by someone else"),
            Error::Conflict | Error::LastOwner => (StatusCode::CONFLICT, "conflict", "conflicts with what the server holds"),
            Error::Outdated => (StatusCode::CONFLICT, "outdated", "not later than the stored version"),
            Error::LimitReached => (StatusCode::CONFLICT, "limit_reached", "a limit is reached"),
            Error::Archived => (StatusCode::CONFLICT, "archived", "the project is archived"),
            Error::HasOwner => (StatusCode::CONFLICT, "has_owner", "the project has an owner"),
            Error::NotShared => (StatusCode::PRECONDITION_FAILED, "not_shared", "no entry to replace"),
            Error::InvalidInput(_) => (StatusCode::BAD_REQUEST, "invalid_request", "the request cannot be read"),
            fault => return server_fault(fault),
        };
        let mut response = http::refusal(status, code, message);
        if matches!(self.0, Error::LimitReached) {
            response.extensions_mut().insert(Reached("store_count"));
        }
        response
    }
}

/// What the log may say of a failure of the store: a database or system error's own words can hold
/// a path.
pub(crate) fn kind_of(error: &Error) -> Fault {
    Fault(match error {
        Error::Database(e) => format!("database: {:?}", e.sqlite_error_code()),
        Error::Io(e) => format!("storage: {}", e.kind()),
        // The rest are this code's own sentences.
        other => other.to_string(),
    })
}

/// `500` with no detail for the client.
fn server_fault(error: &Error) -> Response {
    let mut response = http::error(StatusCode::INTERNAL_SERVER_ERROR);
    response.extensions_mut().insert(kind_of(error));
    if matches!(error, Error::NoRoom) {
        response.extensions_mut().insert(Reached("disk_reserve"));
    }
    response
}

/// An id as the path gives it. One that is not an id names nothing.
fn id(text: &str) -> Result<Id, Refusal> {
    Id::parse(text).ok_or(Refusal(Error::NotFound))
}

fn json_answer(status: StatusCode, body: impl Into<Body>) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body.into()).into_response()
}

fn ok(body: &Value) -> Response {
    json_answer(StatusCode::OK, body.to_string())
}

async fn me(State(api): State<Arc<Api>>, Extension(actor): Extension<Actor>) -> Result<Response, Refusal> {
    let everyone = api.everyone_creates_projects;
    let (account, devices) =
        api.data.run(move |store| store.transaction(Time::now(), |tx| Ok((tx.account(&actor)?, tx.devices(&actor)?)))).await?;
    let devices: Vec<Value> = devices
        .iter()
        .map(|d| {
            json!({ "id": d.id.to_string(), "name": d.name, "created_at": d.created_at.rfc3339(),
                    "last_seen_at": d.last_seen_at.rfc3339(), "current": d.current })
        })
        .collect();
    Ok(ok(&json!({
        "id": account.id.to_string(),
        "name": account.name,
        "server_role": if account.administrator { "admin" } else { "member" },
        "can_create_projects": may_create_projects(everyone, &account),
        "groups": [],
        "devices": devices,
    })))
}

/// The company's choice (`access.project_creators`): everyone, or the members of the groups it
/// names and the administrators.
fn may_create_projects(everyone: bool, account: &Account) -> bool {
    everyone || account.administrator || account.in_creator_group
}

/// The one way both doors create a project.
fn create(tx: &Tx<'_>, everyone: bool, actor: &Actor, name: &str) -> Result<Project, Error> {
    if !may_create_projects(everyone, &tx.account(actor)?) {
        return Err(Error::Forbidden);
    }
    tx.create_project(actor, name)?.info()
}

fn role(role: Role) -> &'static str {
    match role {
        Role::Reader => "reader",
        Role::Contributor => "contributor",
        Role::Owner => "owner",
    }
}

fn project_json(project: &Project) -> Value {
    json!({ "id": project.id.to_string(), "name": project.name, "role": role(project.role), "subscribed": project.subscribed,
            "archived": project.archived })
}

async fn projects(State(api): State<Arc<Api>>, Extension(actor): Extension<Actor>) -> Result<Response, Refusal> {
    let projects = api
        .data
        .run(move |store| {
            store.transaction(Time::now(), |tx| tx.member_projects(&actor)?.iter().map(|p| p.info()).collect::<Result<Vec<_>, _>>())
        })
        .await?;
    Ok(ok(&json!({ "projects": projects.iter().map(project_json).collect::<Vec<_>>() })))
}

async fn create_project(State(api): State<Arc<Api>>, Extension(actor): Extension<Actor>, body: Bytes) -> Result<Response, Refusal> {
    // Unknown fields are ignored, as the contract says.
    let name = serde_json::from_slice::<Value>(&body).ok().and_then(|body| body.get("name")?.as_str().map(str::to_owned));
    let name = name.ok_or(Refusal(Error::InvalidInput("a project needs a name")))?;
    let everyone = api.everyone_creates_projects;
    let project = api.data.run(move |store| store.transaction(Time::now(), |tx| create(tx, everyone, &actor, &name))).await?;
    Ok(json_answer(StatusCode::CREATED, project_json(&project).to_string()))
}

async fn subscribe(
    State(api): State<Arc<Api>>,
    Extension(actor): Extension<Actor>,
    Path(project): Path<String>,
) -> Result<StatusCode, Refusal> {
    let project = id(&project)?;
    api.data.run(move |store| store.transaction(Time::now(), |tx| tx.authorize(&actor, project, Right::Read)?.subscribe())).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn unsubscribe(
    State(api): State<Arc<Api>>,
    Extension(actor): Extension<Actor>,
    Path(project): Path<String>,
) -> Result<StatusCode, Refusal> {
    let project = id(&project)?;
    api.data.run(move |store| store.transaction(Time::now(), |tx| tx.authorize(&actor, project, Right::Read)?.unsubscribe())).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn withdraw(
    State(api): State<Arc<Api>>,
    Extension(actor): Extension<Actor>,
    Path(entry): Path<String>,
) -> Result<StatusCode, Refusal> {
    let entry = id(&entry)?;
    api.data.run(move |store| store.transaction(Time::now(), |tx| tx.authorize_entry(&actor, entry, Right::Read)?.withdraw(entry))).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn etag(hash: FileHash) -> String {
    format!("\"sha256:{hash}\"")
}

/// Whether the client says it holds this version. A weak form of the tag counts, as the standard
/// says for `If-None-Match`.
fn holds(headers: &HeaderMap, etag: &str) -> bool {
    let mut tags = headers.get_all(header::IF_NONE_MATCH).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(','));
    tags.any(|tag| {
        let tag = tag.trim();
        tag.strip_prefix("W/").unwrap_or(tag) == etag
    })
}

async fn meeting_file(
    State(api): State<Arc<Api>>,
    Extension(actor): Extension<Actor>,
    Path(entry): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, Refusal> {
    let entry = id(&entry)?;
    // What the entry is, without its content: enough for a `304` or a `HEAD`, which read nothing
    // and so are no event of the log.
    let meeting: Meeting = api
        .data
        .run(move |store| store.transaction(Time::now(), |tx| tx.authorize_entry(&actor, entry, Right::Read)?.meeting(entry)))
        .await?;
    let tag = etag(meeting.file);
    if holds(&headers, &tag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, tag)]).into_response());
    }
    let kind = (header::CONTENT_TYPE, "application/x-khairan".to_owned());
    if method == Method::HEAD {
        return Ok((StatusCode::OK, [kind, (header::ETAG, tag)]).into_response());
    }
    // Asks again, writes the event, and gives the file only once the event is on disk.
    let (hash, file, length) = api
        .data
        .run(move |store| {
            let (hash, file) = store.read_meeting_file(Time::now(), &actor, entry)?;
            let length = file.metadata()?.len();
            Ok((hash, file, length))
        })
        .await?;
    // A piece at a time: many slow downloads cannot fill the memory.
    let pieces = stream::try_unfold(tokio::fs::File::from_std(file), |mut file| async move {
        let mut piece = vec![0; CHUNK];
        let read = file.read(&mut piece).await?;
        piece.truncate(read);
        Ok::<_, std::io::Error>((read > 0).then(|| (Bytes::from(piece), file)))
    });
    Ok((StatusCode::OK, [kind, (header::ETAG, etag(hash)), (header::CONTENT_LENGTH, length.to_string())], Body::from_stream(pieces))
        .into_response())
}

/// When each device last had a manifest, in memory only: nothing is written to count, and what is
/// older than the window is forgotten.
#[derive(Default)]
struct Syncs(HashMap<Id, Instant>);

impl Syncs {
    /// Lets this device through, or gives the seconds it has to wait.
    fn take(&mut self, device: Id, now: Instant) -> Result<(), u64> {
        if let Some(last) = self.0.get(&device) {
            let since = now.duration_since(*last);
            if since < SYNC_WINDOW {
                return Err((SYNC_WINDOW - since).as_secs().max(1));
            }
        }
        if self.0.len() >= 1024 {
            self.0.retain(|_, last| now.duration_since(*last) < SYNC_WINDOW);
        }
        if self.0.len() >= SYNC_DEVICES {
            return Err(SYNC_WINDOW.as_secs());
        }
        self.0.insert(device, now);
        Ok(())
    }
}

struct Listed {
    person: Id,
    projects: Vec<(Project, Vec<Meeting>)>,
}

/// Everything the person subscribed to and may read now, or nothing: the app deletes the copies
/// that a manifest does not list.
fn manifest(store: &Store, actor: &Actor) -> Result<Option<Listed>, Error> {
    store.transaction(Time::now(), |tx| {
        let proofs = tx.subscribed_projects(actor)?;
        if i64::try_from(proofs.len()).map_or(true, |count| count > MANIFEST_PROJECTS) {
            return Ok(None);
        }
        let (mut projects, mut entries) = (Vec::new(), 0);
        for proof in proofs {
            let meetings = proof.meetings()?;
            entries += i64::try_from(meetings.len()).unwrap_or(MANIFEST_ENTRIES + 1);
            if entries > MANIFEST_ENTRIES {
                return Ok(None);
            }
            projects.push((proof.info()?, meetings));
        }
        Ok(Some(Listed { person: actor.person, projects }))
    })
}

impl Listed {
    /// Projects and entries come in the order of their ids: unchanged, the bytes are the same.
    fn write(&self, server_id: &str, min_interval_s: u64) -> String {
        let projects: Vec<Value> = self
            .projects
            .iter()
            .map(|(project, meetings)| {
                let meetings: Vec<Value> = meetings
                    .iter()
                    .map(|m| {
                        json!({ "id": m.id.to_string(), "share_id": m.share_id.to_string(), "etag": format!("sha256:{}", m.file),
                                "exported_at": m.exported_at.rfc3339(), "shared_by": m.shared_by, "sharer_left": m.sharer_left,
                                "transcript": m.transcript, "same_as": [] })
                    })
                    .collect();
                json!({ "id": project.id.to_string(), "name": project.name, "role": role(project.role), "template_etag": null,
                        "meetings": meetings })
            })
            .collect();
        json!({ "server_id": server_id, "person_id": self.person.to_string(), "projects": projects, "team_settings_etag": null,
                "min_interval_s": min_interval_s })
        .to_string()
    }
}

/// A project can grow after people subscribed to it, past what the app accepts in one manifest.
/// What the server should then do is open (design, Q27): until it is answered there is no manifest,
/// which deletes nothing, and the log names the person.
fn too_large(person: Id) -> Response {
    let mut response = Refusal(Error::LimitReached).into_response();
    response.extensions_mut().insert(Fault(format!("the manifest of person {person} is past the contract's limits")));
    response.extensions_mut().insert(Reached("manifest_size"));
    response
}

async fn sync(State(api): State<Arc<Api>>, Extension(actor): Extension<Actor>, headers: HeaderMap) -> Result<Response, Refusal> {
    // Every access token is a device's.
    let device = actor.device.ok_or(Refusal(Error::Unauthorized))?;
    let taken = api.syncs.lock().unwrap_or_else(PoisonError::into_inner).take(device, Instant::now());
    if let Err(wait) = taken {
        let mut response = http::error(StatusCode::TOO_MANY_REQUESTS);
        response.extensions_mut().insert(Reached("sync_interval"));
        response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(wait));
        return Ok(response);
    }
    let (server_id, min_interval_s) = (api.server_id.clone(), api.min_interval_s);
    // Written off the async threads too: it can be megabytes.
    let written = api
        .data
        .run(move |store| {
            let body = manifest(store, &actor)?.map(|listed| listed.write(&server_id, min_interval_s));
            let body = body.filter(|body| body.len() <= MANIFEST_BYTES);
            Ok(body.map(|body| (etag(FileHash::of(body.as_bytes())), body)))
        })
        .await?;
    let Some((tag, body)) = written else { return Ok(too_large(actor.person)) };
    if holds(&headers, &tag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, tag)]).into_response());
    }
    let mut response = json_answer(StatusCode::OK, body);
    response.headers_mut().insert(header::ETAG, HeaderValue::from_str(&tag).map_err(|_error| Error::Corrupt("an etag"))?);
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the routes that share will answer: the store decides, this maps it.
    #[test]
    fn a_share_refused_by_an_archived_project_or_a_missing_entry_has_its_status() {
        for (error, status) in [(Error::Archived, 409), (Error::NotShared, 412), (Error::HasOwner, 409)] {
            assert_eq!(Refusal(error).into_response().status(), status);
        }
    }

    #[test]
    fn a_device_is_let_through_once_a_minute_and_then_forgotten() {
        let (mut syncs, start) = (Syncs::default(), Instant::now());
        let device = Id::random().unwrap();
        assert_eq!(syncs.take(device, start), Ok(()));
        assert_eq!(syncs.take(device, start + Duration::from_secs(20)), Err(40));
        // A refused request does not push the next one further.
        assert_eq!(syncs.take(device, start + Duration::from_millis(59_999)), Err(1));
        assert_eq!(syncs.take(device, start + SYNC_WINDOW), Ok(()));
        for _ in 0..1100 {
            syncs.take(Id::random().unwrap(), start + SYNC_WINDOW).unwrap();
        }
        syncs.take(Id::random().unwrap(), start + SYNC_WINDOW * 3).unwrap();
        assert!(syncs.0.len() < 100, "{}", syncs.0.len());
    }
}
