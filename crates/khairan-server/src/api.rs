//! What the app asks with a token: section 13 of the app's `docs/contracts.md`, which fixes every
//! path, shape, status and code here.
//!
//! **Nothing under `/api/v1` but `/server` is answered without a token**, a path that does not
//! exist included. One layer over all the routes sees to it, so a route added under that prefix is
//! covered without doing anything.

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, put};
use futures_util::stream;
use khairan_server_store::{Actor, Error, FileHash, Id, Meeting, Project, Right, Role, Time};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;

use crate::data::Data;
use crate::http::{self, Fault, Info, Limits, Log, guard, routes};

/// Who may create a project is the company's choice (#9), and the configuration has no key for it
/// yet: everyone signed in may, and `can_create_projects` says so from this same place.
const EVERYONE_CREATES_PROJECTS: bool = true;

/// How much of a file is in memory at once, per download.
const CHUNK: usize = 64 * 1024;

struct Api {
    data: Data,
}

/// The whole service: the public routes, these, and the bounds every request goes through.
pub fn app(info: &Info, data: Data, limits: &Limits, log: Log) -> Router {
    let api = Arc::new(Api { data: data.clone() });
    let signed_in = Router::new()
        .route("/api/v1/me", get(me))
        .route("/api/v1/projects", get(projects).post(create_project))
        .route("/api/v1/subscriptions/{project_id}", put(subscribe).delete(unsubscribe))
        .route("/api/v1/meetings/{entry}", delete(withdraw))
        .route("/api/v1/meetings/{entry}/file", get(meeting_file))
        .with_state(api);
    let router = routes(info).merge(signed_in).layer(from_fn_with_state(data, authenticate));
    guard(router, info, limits, log)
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
            Error::InvalidInput(_) => (StatusCode::BAD_REQUEST, "invalid_request", "the request cannot be read"),
            fault => return server_fault(fault),
        };
        http::refusal(status, code, message)
    }
}

/// `500` with no detail for the client. The log gets the kind of failure: a database or system
/// error's own words can hold a path.
fn server_fault(error: &Error) -> Response {
    let what = match error {
        Error::Database(e) => format!("database: {:?}", e.sqlite_error_code()),
        Error::Io(e) => format!("storage: {}", e.kind()),
        // The rest are this code's own sentences.
        other => other.to_string(),
    };
    let mut response = http::error(StatusCode::INTERNAL_SERVER_ERROR);
    response.extensions_mut().insert(Fault(what));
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
        "can_create_projects": EVERYONE_CREATES_PROJECTS,
        "groups": [],
        "devices": devices,
    })))
}

fn role(role: Role) -> &'static str {
    match role {
        Role::Reader => "reader",
        Role::Contributor => "contributor",
        Role::Owner => "owner",
    }
}

fn project_json(project: &Project) -> Value {
    json!({ "id": project.id.to_string(), "name": project.name, "role": role(project.role), "subscribed": project.subscribed })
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
    if !EVERYONE_CREATES_PROJECTS {
        return Err(Refusal(Error::Forbidden));
    }
    // Unknown fields are ignored, as the contract says.
    let name = serde_json::from_slice::<Value>(&body).ok().and_then(|body| body.get("name")?.as_str().map(str::to_owned));
    let name = name.ok_or(Refusal(Error::InvalidInput("a project needs a name")))?;
    let project = api.data.run(move |store| store.transaction(Time::now(), |tx| tx.create_project(&actor, &name)?.info())).await?;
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
