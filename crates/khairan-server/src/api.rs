//! What the app asks with a token: section 13 of the app's `docs/contracts.md`, which fixes every
//! path, shape, status and code here.
//!
//! **Nothing under `/api/v1` but `/server` is answered without a token**, a path that does not
//! exist included. One layer over all the routes sees to it, so a route added under that prefix is
//! covered without doing anything.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use futures_util::stream;
use khairan_server_store::{
    Account, Actor, Error, FileHash, Id, Limit, MANIFEST_ENTRIES, MANIFEST_PROJECTS, Meeting, Project, Right, Role, Store, Time, Tx,
};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;
use tokio::time::Instant;

use crate::data::Data;
use crate::directory::Directory;
use crate::http::{self, Fault, Info, Limits, Log, guard, routes};
use crate::khairan_file::title_enters;
use crate::limits::{Limited, Reached};
use crate::metrics::Metrics;
use crate::oauth::Clock;
use crate::pages::{BUILT, pages};
use crate::team_settings::{self, TeamSettings};

/// The contract's bounds on the time between two periodic fetches, in seconds.
const SYNC_INTERVAL: (u64, u64) = (1_800, 86_400);
/// What the app accepts of a manifest; the two counts are the store's.
const MANIFEST_BYTES: usize = 16 * 1024 * 1024;

/// The type of a `.khairan` file.
const KHAIRAN: &str = "application/x-khairan";

/// How much of a file is in memory at once, per download.
const CHUNK: usize = 64 * 1024;

mod upload;
mod web;

pub(crate) use web::{SESSION_COOKIE, form_from_here};

struct Api {
    everyone_creates_projects: bool,
    data: Data,
    server_id: String,
    min_interval_s: u64,
    team_settings: Option<Arc<TeamSettings>>,
    clock: Clock,
    limited: Arc<Limited>,
    uploads: upload::Uploads,
}

/// The routes that sign people in, and who asks the identity provider about them again.
#[derive(Debug)]
pub struct SignInDoor {
    pub(crate) router: Router,
    pub(crate) directory: Option<Arc<Directory>>,
}

/// Routes that sign nobody in: there is nobody to ask.
impl From<Router> for SignInDoor {
    fn from(router: Router) -> Self {
        Self { router, directory: None }
    }
}

/// The whole service: the public routes, these, those of `sign_in`, which ask for no token, and the
/// bounds every request goes through.
pub fn app(
    info: &Info,
    data: Data,
    sign_in: impl Into<SignInDoor>,
    clock: Clock,
    limits: &Limits,
    log: Log,
    metrics: Arc<Metrics>,
) -> Router {
    let SignInDoor { router: sign_in, directory } = sign_in.into();
    let limited = Arc::new(Limited::new(limits));
    let web = web::Web::new(info, data.clone(), clock.clone(), log.clone(), metrics.clone(), limited.clone(), directory);
    let api = Arc::new(Api {
        everyone_creates_projects: info.everyone_creates_projects,
        data: data.clone(),
        server_id: info.server_id.clone(),
        min_interval_s: info.policy.min_sync_interval_s.clamp(SYNC_INTERVAL.0, SYNC_INTERVAL.1),
        team_settings: info.team_settings.clone(),
        clock: clock.clone(),
        limited: limited.clone(),
        uploads: upload::Uploads::new(info, limits),
    });
    let signed_in = Router::new()
        .route("/api/v1/me", get(me))
        .route("/api/v1/projects", get(projects).post(create_project))
        .route("/api/v1/subscriptions/{project_id}", put(subscribe).delete(unsubscribe))
        .route("/api/v1/meetings/{entry}", delete(withdraw))
        .route("/api/v1/meetings/{entry}/move", post(move_meeting))
        .route("/api/v1/projects/{id}/file", get(template_file).put(upload::share_project))
        .route("/api/v1/projects/{id}/meetings/{share_id}", put(upload::share))
        .route("/api/v1/meetings/{entry}/file", get(meeting_file).put(upload::replace))
        .route("/api/v1/sync", get(sync))
        .route("/api/v1/team-settings", get(team_settings))
        .with_state(api.clone());
    // The layer goes over all of them: a router merged after it would bring a fallback of its own,
    // and unknown paths under `/api/v1` would be answered without a token.
    let readiness = Router::new()
        .route("/readyz", get(ready))
        .with_state(Arc::new(Readiness { data: data.clone(), last: tokio::sync::Mutex::default() }));
    let router = routes(info).merge(readiness).merge(signed_in).merge(web::routes(web.clone())).merge(sign_in);
    let router = pages(router, BUILT);
    // Two doors, a layer each: the app's token opens nothing of the browser's, and the other way round.
    let router = router.layer(from_fn_with_state(api, authenticate)).layer(from_fn_with_state(web, web::session));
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
async fn authenticate(State(api): State<Arc<Api>>, mut request: Request, next: Next) -> Response {
    let under_api = request.uri().path().strip_prefix("/api/v1").is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    if !under_api || request.uri().path() == "/api/v1/server" {
        return next.run(request).await;
    }
    let Some(token) = bearer(request.headers()) else { return Refusal(Error::Unauthorized).into_response() };
    match api.data.run(move |store| store.authenticate(Time::now(), &token)).await {
        Ok(actor) => {
            if ![Method::GET, Method::HEAD].contains(request.method())
                && let Err(limited) = api.limited.changes.take(actor.person, (api.clock)())
            {
                return limited.answer();
            }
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

impl Refusal {
    /// The status, the contract's code and what goes with it; `None` for a failure of the server.
    fn said(error: &Error) -> Option<(StatusCode, &'static str, &'static str)> {
        Some(match error {
            Error::Unauthorized | Error::AccountClosed => (StatusCode::UNAUTHORIZED, "unauthorized", "a valid token is required"),
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found", "not found"),
            Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden", "not allowed"),
            Error::NotYours => (StatusCode::FORBIDDEN, "not_yours", "shared by someone else"),
            Error::Conflict | Error::LastOwner | Error::ThroughGroup => {
                (StatusCode::CONFLICT, "conflict", "conflicts with what the server holds")
            }
            Error::Outdated => (StatusCode::CONFLICT, "outdated", "not later than the stored version"),
            Error::LimitReached => (StatusCode::CONFLICT, "limit_reached", "a limit is reached"),
            Error::StorageFull(_) | Error::NoRoom => (StatusCode::CONFLICT, "storage_full", "there is no room for this file"),
            Error::AccountOpen => (StatusCode::CONFLICT, "account_open", "the account is open"),
            Error::Erased => (StatusCode::CONFLICT, "erased", "the person's name was erased"),
            Error::Archived => (StatusCode::CONFLICT, "archived", "the project is archived"),
            Error::HasOwner => (StatusCode::CONFLICT, "has_owner", "the project has an owner"),
            // The code of an upload, for the same rule.
            Error::ExcludedTitle => (StatusCode::UNPROCESSABLE_ENTITY, "excluded_title", "the title holds a word the company excludes"),
            Error::NotShared => (StatusCode::PRECONDITION_FAILED, "not_shared", "no entry to replace"),
            Error::InvalidInput(_) => (StatusCode::BAD_REQUEST, "invalid_request", "the request cannot be read"),
            _ => return None,
        })
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let full = |limit, reached| storage_full(&self.0, limit, reached);
        match &self.0 {
            Error::StorageFull(Limit::Project) => return full("project", "storage_project"),
            Error::StorageFull(Limit::Person) => return full("person", "storage_person"),
            Error::StorageFull(Limit::Server) => return full("server", "storage_server"),
            // To who shares, the server is full and not broken.
            Error::NoRoom => return full("server", "disk_reserve"),
            _ => {}
        }
        let Some((status, code, message)) = Self::said(&self.0) else { return server_fault(&self.0) };
        let mut response = http::refusal(status, code, message);
        if status == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        if matches!(self.0, Error::LimitReached) {
            response.extensions_mut().insert(Reached::new("store_count"));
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
    response
}

/// `409 storage_full`, which says which limit. The log line and the metrics tell the operator's
/// limits from the reserve of free space.
fn storage_full(error: &Error, limit: &str, reached: &'static str) -> Response {
    let body = json!({ "error": { "code": "storage_full", "message": "there is no room for this file", "limit": limit } });
    let mut response = json_answer(StatusCode::CONFLICT, body.to_string());
    response.extensions_mut().insert(Reached::new(reached));
    response.extensions_mut().insert(kind_of(error));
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
    let (account, devices, groups) = api
        .data
        .run(move |store| store.transaction(Time::now(), |tx| Ok((tx.account(&actor)?, tx.devices(&actor)?, tx.my_groups(&actor)?))))
        .await?;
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
        "groups": groups.iter().map(|g| json!({ "id": g.id.to_string(), "name": g.name })).collect::<Vec<_>>(),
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
    if let Err(limited) = api.limited.projects.take(actor.person, (api.clock)()) {
        return Ok(limited.answer());
    }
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

/// `POST /api/v1/meetings/{entry}/move`. The links it makes and leaves are events too, so they count with those
/// of what the person shares.
async fn move_meeting(
    State(api): State<Arc<Api>>,
    Extension(actor): Extension<Actor>,
    Path(entry): Path<String>,
    body: Bytes,
) -> Result<Response, Refusal> {
    let entry = id(&entry)?;
    // Unknown fields are ignored, as the contract says.
    let target = serde_json::from_slice::<Value>(&body).ok().and_then(|body| body.get("project_id")?.as_str().map(str::to_owned));
    let target = id(&target.ok_or(Refusal(Error::InvalidInput("a meeting moves to a project")))?)?;
    let (person, written) = (actor.person, &api.limited.written);
    if let Err(limited) = written.over(person, (api.clock)()) {
        return Ok(limited.answer());
    }
    let rules = api.uploads.rules.clone();
    let moved = move |tx: &Tx<'_>| {
        let from = tx.authorize_entry(&actor, entry, Right::Read)?;
        // Whose it is comes first: who may not move it learns nothing of the other project.
        from.may_move(entry)?;
        from.move_to(entry, &tx.authorize(&actor, target, Right::Contribute)?, |file| title_enters(file, &rules))?;
        Ok(tx.events())
    };
    // Counted where it is written: a client that leaves does not wait for it.
    let (limited, clock) = (api.limited.clone(), api.clock.clone());
    let keep = move |store: &Store| {
        let events = store.transaction(Time::now(), moved)?;
        limited.written.spend(person, events, clock());
        Ok(())
    };
    api.data.run(keep).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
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
    let device = actor.device.ok_or(Refusal(Error::Unauthorized))?;
    if let Err(limited) = api.limited.files.take(device, (api.clock)()) {
        return Ok(limited.answer());
    }
    // What the entry is, without its content: enough for a `304` or a `HEAD`, which read nothing
    // and so are no event of the log.
    let meeting: Meeting = api
        .data
        .run(move |store| store.transaction(Time::now(), |tx| tx.authorize_entry(&actor, entry, Right::Read)?.meeting(entry)))
        .await?;
    if let Some(answer) = without_content(meeting.file, &method, &headers) {
        return Ok(answer);
    }
    // Asks again, writes the event, and gives the file only once the event is on disk.
    download(&api, move |store| store.read_meeting_file(Time::now(), &actor, entry)).await
}

/// `GET /api/v1/projects/{id}/file`: the template, as [`meeting_file`] gives a meeting.
async fn template_file(
    State(api): State<Arc<Api>>,
    Extension(actor): Extension<Actor>,
    Path(project): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, Refusal> {
    let project = id(&project)?;
    let device = actor.device.ok_or(Refusal(Error::Unauthorized))?;
    if let Err(limited) = api.limited.files.take(device, (api.clock)()) {
        return Ok(limited.answer());
    }
    let template =
        api.data.run(move |store| store.transaction(Time::now(), |tx| tx.authorize(&actor, project, Right::Read)?.template())).await?;
    if let Some(answer) = without_content(template.ok_or(Refusal(Error::NotFound))?, &method, &headers) {
        return Ok(answer);
    }
    download(&api, move |store| store.read_template_file(Time::now(), &actor, project)).await
}

/// The answer to who holds this file already, or only asks what it is.
fn without_content(file: FileHash, method: &Method, headers: &HeaderMap) -> Option<Response> {
    let tag = etag(file);
    if holds(headers, &tag) {
        return Some((StatusCode::NOT_MODIFIED, [(header::ETAG, tag)]).into_response());
    }
    (method == Method::HEAD).then(|| (StatusCode::OK, [(header::CONTENT_TYPE, KHAIRAN.to_owned()), (header::ETAG, tag)]).into_response())
}

/// Sends the file that `read` opens once its event is written.
async fn download(
    api: &Api,
    read: impl FnOnce(&Store) -> Result<(FileHash, std::fs::File), Error> + Send + 'static,
) -> Result<Response, Refusal> {
    let (hash, file, length) = api
        .data
        .run(move |store| {
            let (hash, file) = read(store)?;
            let length = file.metadata()?.len();
            Ok((hash, file, length))
        })
        .await?;
    let kind = (header::CONTENT_TYPE, KHAIRAN.to_owned());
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

/// The one `format` of the query, the highest the app reads: a whole number of 1 or more.
fn highest_read(query: Option<&str>) -> Option<u64> {
    let pairs = query.unwrap_or_default().split('&').map(|pair| pair.split_once('=').unwrap_or((pair, "")));
    let mut given = pairs.filter_map(|(key, value)| (key == "format").then_some(value));
    let (Some(value), None) = (given.next(), given.next()) else { return None };
    value.bytes().all(|b| b.is_ascii_digit()).then(|| value.parse().ok()).flatten().filter(|format| *format >= 1)
}

/// The company's settings, the same for everybody who is signed in. They hold no meeting: reading
/// them is no event.
async fn team_settings(State(api): State<Arc<Api>>, uri: Uri, headers: HeaderMap) -> Result<Response, Refusal> {
    let Some(team) = &api.team_settings else { return Err(Refusal(Error::NotFound)) };
    let Some(highest) = highest_read(uri.query()) else { return Err(Refusal(Error::InvalidInput("format"))) };
    if highest < u64::from(team_settings::FORMAT) {
        return Ok(http::refusal(StatusCode::UNPROCESSABLE_ENTITY, "unsupported_format", "the app reads an older format"));
    }
    let tag = etag(team.hash);
    if holds(&headers, &tag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, tag)]).into_response());
    }
    Ok((StatusCode::OK, [(header::CONTENT_TYPE, "application/toml".to_owned()), (header::ETAG, tag)], team.body.clone()).into_response())
}

/// A project, its meetings and, for those that have some, the others of the same meeting.
type InProject = (Project, Vec<Meeting>, HashMap<Id, Vec<Id>>);

struct Listed {
    person: Id,
    projects: Vec<InProject>,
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
            projects.push((proof.info()?, meetings, proof.same_meetings()?));
        }
        Ok(Some(Listed { person: actor.person, projects }))
    })
}

impl Listed {
    /// Projects and entries come in the order of their ids: unchanged, the bytes are the same.
    fn write(&self, server_id: &str, min_interval_s: u64, team_settings_etag: Option<&str>) -> String {
        let projects: Vec<Value> = self
            .projects
            .iter()
            .map(|(project, meetings, same)| {
                let meetings: Vec<Value> = meetings
                    .iter()
                    .map(|m| {
                        // Within one project: who reads one of them reads the others.
                        let same_as: Vec<String> = same.get(&m.id).into_iter().flatten().map(Id::to_string).collect();
                        json!({ "id": m.id.to_string(), "share_id": m.share_id.to_string(), "etag": format!("sha256:{}", m.file),
                                "exported_at": m.exported_at.rfc3339(), "shared_by": m.shared_by, "sharer_left": m.sharer_left,
                                "transcript": m.transcript, "same_as": same_as })
                    })
                    .collect();
                json!({ "id": project.id.to_string(), "name": project.name, "role": role(project.role),
                        "template_etag": project.template.map(|file| format!("sha256:{file}")),
                        "meetings": meetings })
            })
            .collect();
        json!({ "server_id": server_id, "person_id": self.person.to_string(), "projects": projects, "team_settings_etag": team_settings_etag,
                "min_interval_s": min_interval_s })
        .to_string()
    }
}

/// A project can grow after people subscribed to it, past what the app accepts in one manifest.
/// There is then no manifest, which deletes nothing: the app tells the person to unsubscribe from
/// some projects, and the log names them (design, Q27).
fn too_large(person: Id) -> Response {
    let mut response = Refusal(Error::LimitReached).into_response();
    response.extensions_mut().insert(Fault(format!("the manifest of person {person} is past the contract's limits")));
    response.extensions_mut().insert(Reached::new("manifest_size"));
    response
}

async fn sync(State(api): State<Arc<Api>>, Extension(actor): Extension<Actor>, headers: HeaderMap) -> Result<Response, Refusal> {
    // Every access token is a device's.
    let device = actor.device.ok_or(Refusal(Error::Unauthorized))?;
    if let Err(limited) = api.limited.syncs.take(device, (api.clock)()) {
        return Ok(limited.answer());
    }
    let (server_id, min_interval_s) = (api.server_id.clone(), api.min_interval_s);
    let team = api.team_settings.as_ref().map(|team| format!("sha256:{}", team.hash));
    // Written off the async threads too: it can be megabytes.
    let written = api
        .data
        .run(move |store| {
            let body = manifest(store, &actor)?.map(|listed| listed.write(&server_id, min_interval_s, team.as_deref()));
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

    /// The store decides, this maps it. The reserve of free space
    /// reads as a full server to who shares, and the operator's log and metrics tell the two apart.
    #[tokio::test]
    async fn a_file_there_is_no_room_for_is_storage_full_and_says_which_limit() {
        for (error, limit, reached, fault) in [
            (Error::StorageFull(Limit::Project), "project", "storage_project", "the project's storage limit is reached"),
            (Error::StorageFull(Limit::Person), "person", "storage_person", "the person's storage limit is reached"),
            (Error::StorageFull(Limit::Server), "server", "storage_server", "the server's storage limit is reached"),
            (Error::NoRoom, "server", "disk_reserve", "not enough free space to take another file"),
        ] {
            let response = Refusal(error).into_response();
            assert_eq!(response.status(), 409);
            assert_eq!(response.extensions().get::<Reached>().map(|found| found.limit), Some(reached));
            assert_eq!(response.extensions().get::<Fault>().map(|found| found.0.as_str()), Some(fault));
            let body = axum::body::to_bytes(response.into_body(), 1024).await.unwrap();
            let said: Value = serde_json::from_slice(&body).unwrap();
            let expected = json!({ "error": { "code": "storage_full", "message": "there is no room for this file", "limit": limit } });
            assert_eq!(said, expected);
        }
    }
}
