//! What the server's own pages call, under `/web/api`: internal, free to change, and opened by the
//! session cookie only. No `Authorization` header is ever read here.

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::UNIX_EPOCH;

use aws_lc_rs::digest::{SHA256, digest};
use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Extension, Path, RawQuery, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use axum::routing::{delete, get, patch, post, put};
use khairan_server_store::{
    Actor, Administration, Creators, Error, GroupRole, History, Holding, Id, Member, Named, PersonAccess, Project, Proof, Reason, Right,
    Role, Rules, Time, Tx,
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{Refusal, create, id, may_create_projects, ok, role};
use crate::data::{Checked, Data};
use crate::directory::{Directory, FOR_A_SESSION};
use crate::http::{self, Info, Log};
use crate::limits::{Limited, Reached};
use crate::metrics::Metrics;
use crate::oauth::{Clock, Parameters, cookies};
use crate::sign_in::same;
use crate::version;

mod former;
mod journal;
mod trace;

/// The session's cookie. `__Host-`: only this origin, over HTTPS, can set it.
pub(crate) const SESSION_COOKIE: &str = "__Host-khairan-session";
/// The header that carries the session's CSRF token.
const CSRF_HEADER: &str = "x-csrf-token";
/// The one change that a form makes rather than a script, so that the browser saves what it gets.
const EXPORT: &str = "/web/api/admin/log/export";
/// A download a form asks for too, with a `GET`: it changes nothing.
const OWN_EXPORT: &str = "/web/api/me/log/export";
/// The most such a form holds: a token and two times.
const FORM_BYTES: usize = 4096;

pub(super) struct Web {
    data: Data,
    clock: Clock,
    origin: String,
    everyone_creates_projects: bool,
    limited: Arc<Limited>,
    /// Asks the identity provider again about who uses a session.
    directory: Option<Arc<Directory>>,
    downloads: Arc<Semaphore>,
    /// Whether the log was told that no download has a place, since one last had.
    downloads_full: AtomicBool,
    own_downloads: trace::Places,
    log: Log,
    metrics: Arc<Metrics>,
    old_after_days: Option<u32>,
    /// What `GET /web/api/admin/rules` answers: it is the configuration's, which a restart changes.
    rules: Value,
}

impl Web {
    pub(super) fn new(
        info: &Info,
        data: Data,
        clock: Clock,
        log: Log,
        metrics: Arc<Metrics>,
        limited: Arc<Limited>,
        directory: Option<Arc<Directory>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            data,
            clock,
            origin: info.public_url.clone(),
            everyone_creates_projects: info.everyone_creates_projects,
            limited,
            directory,
            downloads: journal::downloads(),
            downloads_full: AtomicBool::new(false),
            own_downloads: trace::Places::default(),
            log,
            metrics,
            old_after_days: info.old_after_days,
            rules: rules(info),
        })
    }

    fn now(&self) -> Time {
        let since = (self.clock)().duration_since(UNIX_EPOCH).unwrap_or_default();
        Time::from_millis(i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
    }

    /// Says what a verification found, as the daily one does.
    fn said(&self, checked: &Checked) {
        checked.said(&self.log, &self.metrics);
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
        .route("/web/api/me/notice", post(read_notice))
        .route("/web/api/me/access", get(my_access))
        .route("/web/api/me/storage", get(my_storage))
        .route("/web/api/me/log", get(trace::log))
        .route(OWN_EXPORT, get(trace::export))
        .route("/web/api/me/meetings", get(trace::meetings))
        .route("/web/api/me/meetings/{id}", get(trace::meeting).delete(trace::withdraw))
        .route("/web/api/me/meetings/{id}/log", get(trace::meeting_log))
        .route("/web/api/me/meetings/{id}/same", get(trace::related))
        .route("/web/api/me/meetings/{id}/same/{other}", put(trace::same).delete(trace::not_same))
        .route("/web/api/sign-out", post(sign_out))
        .route("/web/api/sessions", get(sessions))
        .route("/web/api/sessions/{id}", delete(end_session))
        .route("/web/api/devices/{id}", delete(revoke_device))
        .route("/web/api/projects", get(projects).post(create_project))
        .route("/web/api/projects/{id}", get(project).patch(rename_project).delete(delete_project))
        .route("/web/api/projects/{id}/archive", post(archive))
        .route("/web/api/projects/{id}/reopen", post(reopen))
        .route("/web/api/projects/{id}/members/{person}", put(give_role).delete(remove_member))
        .route("/web/api/projects/{id}/members/{person}/why", get(why))
        .route("/web/api/projects/{id}/groups", get(project_groups))
        .route("/web/api/projects/{id}/groups/{group}", put(give_group_role).delete(remove_group_role))
        .route("/web/api/projects/{id}/history", get(history))
        .route("/web/api/projects/{id}/log", get(journal::project_log))
        .route("/web/api/admin/log", get(journal::log))
        .route("/web/api/admin/log/person", post(journal::person))
        .route("/web/api/admin/log/verification", get(journal::last_verification).post(journal::verify))
        .route(EXPORT, post(journal::export))
        .route("/web/api/people", get(people))
        .route("/web/api/admin/server", get(server))
        .route("/web/api/admin/rules", get(read_rules))
        .route("/web/api/admin/groups", get(groups).post(add_group))
        .route("/web/api/admin/groups/{id}", patch(rename_group).delete(remove_group))
        .route("/web/api/admin/people", get(all_people))
        .route("/web/api/admin/projects", get(all_projects))
        .route("/web/api/admin/projects/{id}", delete(delete_unowned_project))
        .route("/web/api/admin/people/{id}/access", get(person_access))
        .route("/web/api/admin/people/{id}/close", post(close_account))
        .route("/web/api/admin/people/{id}/reopen", post(reopen_account))
        .route("/web/api/admin/people/{id}/erase", post(former::erase))
        .route("/web/api/admin/people/{id}/shared", get(former::shared))
        .route("/web/api/admin/people/{id}/withdraw", post(former::withdraw))
        .route("/web/api/admin/people/{id}/revoke-devices", post(revoke_devices))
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
pub(super) async fn session(State(web): State<Arc<Web>>, request: Request, next: Next) -> Response {
    // A browser shows the answer to a form in place of the pages: what refuses the download there
    // is said by them.
    let form = match (request.method(), request.uri().path()) {
        (&Method::POST, EXPORT) => Some("/admin/log"),
        (&Method::GET, OWN_EXPORT) => Some("/account"),
        _ => None,
    };
    let form = form.filter(|_| matches!(only(request.headers(), "sec-fetch-mode"), Ok(Some("navigate"))));
    let answer = admit(web, request, next).await;
    match form {
        Some(page) if answer.status().is_client_error() => back_to(page, answer),
        _ => answer,
    }
}

/// To the page the form is on, with why among four words of ours: nothing of the request is in the
/// address. The log and the metrics still learn which limit refused.
fn back_to(page: &str, mut refused: Response) -> Response {
    let why = match (refused.status(), refused.extensions().get::<Reached>()) {
        (StatusCode::UNAUTHORIZED, _) => "signed-out",
        (StatusCode::TOO_MANY_REQUESTS, Some(Reached { limit: "audit_download" | "own_download", .. })) => "busy",
        (StatusCode::TOO_MANY_REQUESTS, _) => "limit",
        _ => "failed",
    };
    let mut back = Redirect::to(&format!("{page}?download={why}")).into_response();
    *back.extensions_mut() = std::mem::take(refused.extensions_mut());
    back
}

async fn admit(web: Arc<Web>, mut request: Request, next: Next) -> Response {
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
    let actor = match signed_in(&web, now, token).await {
        Ok(actor) => actor,
        Err(why) => return Denied(why).into_response(),
    };
    let method = request.method().clone();
    if method != Method::GET && method != Method::HEAD {
        // Counted before it is checked, the download's form included: what is refused costs a look
        // all the same.
        if let Err(limited) = web.limited.changes.take(actor.person, (web.clock)()) {
            return limited.answer();
        }
        if method == Method::POST && request.uri().path() == EXPORT {
            request = match from_our_own_form(request, &web.origin, &csrf).await {
                Ok(request) => request,
                Err(refused) => return refused,
            };
        } else {
            if !from_our_own_page(request.headers(), &web.origin, &csrf) {
                return csrf_refused();
            }
            if method != Method::DELETE && !is_content(request.headers(), "application/json") {
                return http::refusal(StatusCode::UNSUPPORTED_MEDIA_TYPE, "invalid_request", "the body must be application/json");
            }
        }
    }
    request.extensions_mut().insert(actor);
    request.extensions_mut().insert(csrf);
    next.run(request).await
}

/// Who the cookie's token is of, after the provider was asked again when that is due.
async fn signed_in(web: &Web, now: Time, token: String) -> Result<Actor, Error> {
    let presented = token.clone();
    let actor = web.data.run(move |store| store.session(now, &presented)).await?;
    let (Some(directory), Some(held)) = (&web.directory, actor.held()) else { return Ok(actor) };
    if !directory.refresh(held, FOR_A_SESSION).await? {
        return Ok(actor);
    }
    // Its answer may have ended the session.
    let now = web.now();
    web.data.run(move |store| store.session(now, &token)).await
}

fn csrf_refused() -> Response {
    http::refusal(StatusCode::FORBIDDEN, "csrf_refused", "not sent by a page of this server")
}

/// A header's one value: `Err` when it is there twice.
fn only<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, ()> {
    let mut values = headers.get_all(name).iter();
    let first = values.next();
    match values.next() {
        None => Ok(first.map(|value| value.to_str().unwrap_or_default())),
        Some(_) => Err(()),
    }
}

/// The CSRF token, and the browser's own word on where the request comes from: a current browser
/// sends `Sec-Fetch-Site` or `Origin` with every change, and each that it sends must say us.
fn from_our_own_page(headers: &HeaderMap, origin: &str, csrf: &Csrf) -> bool {
    let token = matches!(only(headers, CSRF_HEADER), Ok(Some(token)) if same(token, &csrf.0));
    let (Ok(site), Ok(from)) = (only(headers, "sec-fetch-site"), only(headers, "origin")) else { return false };
    token && (site.is_some() || from.is_some()) && site.is_none_or(|site| site == "same-origin") && from.is_none_or(|from| from == origin)
}

/// Whether the browser says that a form was sent by a page of this server. A page that sends no
/// referrer makes it say `Origin: null`: `Sec-Fetch-Site` is then what says where it comes from.
pub(crate) fn form_from_here(headers: &HeaderMap, origin: &str) -> bool {
    let (Ok(site), Ok(from)) = (only(headers, "sec-fetch-site"), only(headers, "origin")) else { return false };
    match site {
        Some(site) => site == "same-origin" && from.is_none_or(|from| from == origin || from == "null"),
        None => from == Some(origin),
    }
}

/// The same for a form, whose token is its `csrf` field: a form sets no header. Gives the request
/// back with its body.
async fn from_our_own_form(request: Request, origin: &str, csrf: &Csrf) -> Result<Request, Response> {
    let headers = request.headers();
    if !form_from_here(headers, origin) || !is_content(headers, "application/x-www-form-urlencoded") {
        return Err(csrf_refused());
    }
    let (parts, body) = request.into_parts();
    // The guard read it already, within its bounds.
    let body = to_bytes(body, FORM_BYTES).await.ok().ok_or_else(csrf_refused)?;
    let form = std::str::from_utf8(&body).ok().and_then(Parameters::read);
    if !form.as_ref().and_then(|form| form.one("csrf")).is_some_and(|token| same(token, &csrf.0)) {
        return Err(csrf_refused());
    }
    Ok(Request::from_parts(parts, Body::from(body)))
}

fn is_content(headers: &HeaderMap, expected: &str) -> bool {
    let kind = headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()?.split(';').next());
    kind.is_some_and(|kind| kind.trim().eq_ignore_ascii_case(expected))
}

/// A refusal of this door: the app's, but with no word of a bearer token, and the last owner told
/// apart so that the page can say it.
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
            Error::ThroughGroup => http::refusal(StatusCode::CONFLICT, "through_group", "this role comes from a group"),
            Error::LastOwner => http::refusal(StatusCode::CONFLICT, "last_owner", "the project would be left without an owner"),
            other => Refusal(other).into_response(),
        }
    }
}

type Answer = Result<Response, Denied>;

fn done() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn unreadable(what: &'static str) -> Denied {
    Denied(Error::InvalidInput(what))
}

fn path_id(text: &str) -> Result<Id, Denied> {
    id(text).map_err(|refusal| Denied(refusal.0))
}

/// The query, each parameter once.
fn query(raw: Option<String>) -> Result<Parameters, Denied> {
    let read = Parameters::read(&raw.unwrap_or_default()).filter(|query| !query.repeats());
    read.ok_or_else(|| unreadable("the query"))
}

/// The one member of the JSON body that is read. Others are ignored.
fn field(body: &Bytes, name: &str) -> Result<String, Denied> {
    let value = serde_json::from_slice::<Value>(body).ok().and_then(|body| body.get(name)?.as_str().map(str::to_owned));
    value.ok_or_else(|| unreadable("the body"))
}

async fn me(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Extension(csrf): Extension<Csrf>) -> Answer {
    let account = web.run(move |tx| tx.account(&actor)).await?;
    Ok(ok(&json!({
        "id": account.id.to_string(),
        "name": account.name,
        "role": if account.administrator { "admin" } else { "member" },
        "can_create_projects": may_create_projects(web.everyone_creates_projects, &account),
        "notice_read": account.notice_read,
        "csrf_token": csrf.0,
    })))
}

async fn read_notice(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    web.run(move |tx| tx.read_notice(&actor)).await?;
    Ok(done())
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

/// A project as its member's pages see it.
fn listed(project: &Project) -> Value {
    json!({ "id": project.id.to_string(), "name": project.name, "role": role(project.role), "archived": project.archived,
            "ends_at": project.ends_at.map(Time::rfc3339) })
}

async fn projects(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    let projects = web.run(move |tx| tx.member_projects(&actor)?.iter().map(Proof::info).collect::<Result<Vec<_>, _>>()).await?;
    let projects: Vec<Value> = projects.iter().map(listed).collect();
    Ok(ok(&json!({ "projects": projects })))
}

async fn create_project(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, body: Bytes) -> Answer {
    let name = field(&body, "name")?;
    if let Err(limited) = web.limited.projects.take(actor.person, (web.clock)()) {
        return Ok(limited.answer());
    }
    let everyone = web.everyone_creates_projects;
    let project = web.run(move |tx| create(tx, everyone, &actor, &name)).await?;
    Ok((StatusCode::CREATED, [(header::CONTENT_TYPE, "application/json")], listed(&project).to_string()).into_response())
}

/// Whether the person has the administrator role.
fn administers(tx: &Tx<'_>, actor: &Actor) -> Result<bool, Error> {
    match tx.administrator(actor) {
        Ok(_) => Ok(true),
        Err(Error::Forbidden) => Ok(false),
        Err(why) => Err(why),
    }
}

/// Under which authority somebody manages a project's members and name.
enum Manager<'t> {
    Owner(Proof<'t>),
    Administrator(Administration<'t>),
}

/// An owner manages as one; an administrator who is not, or who says that the project may be left
/// without an owner, as an administrator, and the log says so.
fn manager<'t>(tx: &'t Tx<'t>, actor: &Actor, project: Id, without_owner: bool) -> Result<Manager<'t>, Error> {
    match tx.authorize(actor, project, Right::Manage) {
        Ok(proof) if !without_owner => Ok(Manager::Owner(proof)),
        owner => match tx.administrator(actor) {
            Ok(administration) => Ok(Manager::Administrator(administration)),
            // As for anybody: not theirs to manage, or nothing to them.
            Err(Error::Forbidden) => Err(owner.err().unwrap_or(Error::Forbidden)),
            Err(why) => Err(why),
        },
    }
}

fn named(person: &Named) -> Value {
    json!({ "id": person.id.to_string(), "name": person.name })
}

fn member(m: &Member) -> Value {
    let own = m.own.as_ref();
    json!({ "id": m.id.to_string(), "name": m.name, "role": role(m.role), "closed": m.closed,
            "own_role": own.map(|own| role(own.role)), "granted_by": own.map(|own| named(&own.granted_by)),
            "granted_at": own.map(|own| own.granted_at.rfc3339()), "by_administrator": m.by_administrator,
            "ends_at": own.and_then(|own| own.ends_at).map(Time::rfc3339),
            "through": m.through.iter().map(ToString::to_string).collect::<Vec<_>>() })
}

/// Why a person reads a project: names, roles, groups and dates, nothing of a meeting.
fn reason(r: &Reason) -> Value {
    json!({ "role": role(r.role), "group": r.group.as_ref().map(named), "by": named(&r.granted_by), "at": r.granted_at.rfc3339(),
            "by_administrator": r.by_administrator, "ends_at": r.ends_at.map(Time::rfc3339) })
}

fn access(of: &PersonAccess) -> Value {
    let projects: Vec<Value> = of
        .projects
        .iter()
        .map(|p| {
            json!({ "id": p.project.to_string(), "name": p.name, "archived": p.archived, "role": role(p.role),
                    "reasons": p.reasons.iter().map(reason).collect::<Vec<_>>() })
        })
        .collect();
    json!({ "projects": projects, "more": of.more, "groups_at": of.groups_at.map(Time::rfc3339), "groups_chosen": of.groups_chosen, "closed": of.closed })
}

async fn why(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path((project, person)): Path<(String, String)>) -> Answer {
    let (project, person) = (path_id(&project)?, path_id(&person)?);
    let reasons = web
        .run(move |tx| match manager(tx, &actor, project, false)? {
            Manager::Owner(proof) => proof.why(person),
            Manager::Administrator(administration) => administration.why(project, person),
        })
        .await?;
    Ok(ok(&json!({ "reasons": reasons.iter().map(reason).collect::<Vec<_>>() })))
}

async fn my_access(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    let found = web.run(move |tx| tx.my_access(&actor)).await?;
    Ok(ok(&access(&found)))
}

/// What the person holds, of their limit. There is no such answer about anybody else.
async fn my_storage(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    let holding = web.run(move |tx| tx.my_storage(&actor)).await?;
    Ok(ok(&json!({ "storage": held(holding) })))
}

/// `null` when no limit is set, or for who is not told.
fn held(holding: Option<Holding>) -> Value {
    holding.map_or(Value::Null, |h| json!({ "bytes": h.bytes, "limit": h.limit }))
}

async fn person_access(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(person): Path<String>) -> Answer {
    let person = path_id(&person)?;
    let found = web.run(move |tx| tx.administrator(&actor)?.access_of(person)).await?;
    Ok(ok(&access(&found)))
}

fn group_role(g: &GroupRole) -> Value {
    json!({ "id": g.id.to_string(), "name": g.name, "role": role(g.role), "granted_by": named(&g.granted_by),
            "granted_at": g.granted_at.rfc3339(), "by_administrator": g.by_administrator })
}

async fn project(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(project): Path<String>) -> Answer {
    let project = path_id(&project)?;
    let (name, mine, archived, may_manage, members, groups, storage) = web
        .run(move |tx| match tx.authorize(&actor, project, Right::Read) {
            Ok(proof) => {
                let info = proof.info()?;
                let may_manage = info.role == Role::Owner || administers(tx, &actor)?;
                Ok((info.name, Some(info.role), info.archived, may_manage, proof.members()?, proof.groups()?, proof.storage()?))
            }
            // Not a member: the name and the members are the administrator's to see, no more.
            Err(Error::NotFound) if administers(tx, &actor)? => {
                let administration = tx.administrator(&actor)?;
                let (name, archived) = administration.project_summary(project)?;
                Ok((name, None, archived, true, administration.members(project)?, administration.group_roles(project)?, None))
            }
            Err(why) => Err(why),
        })
        .await?;
    Ok(ok(&json!({
        "id": project.to_string(),
        "name": name,
        "role": mine.map(role),
        "archived": archived,
        "may_manage": may_manage,
        "members": members.iter().map(member).collect::<Vec<_>>(),
        "groups": groups.iter().map(group_role).collect::<Vec<_>>(),
        "storage": held(storage),
    })))
}

async fn rename_project(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path(project): Path<String>,
    body: Bytes,
) -> Answer {
    let (project, name) = (path_id(&project)?, field(&body, "name")?);
    web.run(move |tx| match manager(tx, &actor, project, false)? {
        Manager::Owner(proof) => proof.rename(&name),
        Manager::Administrator(administration) => administration.rename(project, &name),
    })
    .await?;
    Ok(done())
}

async fn archive(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(project): Path<String>) -> Answer {
    let project = path_id(&project)?;
    web.run(move |tx| tx.authorize(&actor, project, Right::Manage)?.archive()).await?;
    Ok(done())
}

async fn reopen(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(project): Path<String>) -> Answer {
    let project = path_id(&project)?;
    web.run(move |tx| tx.authorize(&actor, project, Right::Manage)?.reopen()).await?;
    Ok(done())
}

/// A deletion is the path and nothing else: a query or a body would be somebody asking for
/// something that this does not do.
fn nothing_else(query: Option<&str>, body: &Bytes) -> Result<(), Denied> {
    if query.is_some() || !body.is_empty() {
        return Err(unreadable("a deletion takes the id only"));
    }
    Ok(())
}

async fn delete_project(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path(project): Path<String>,
    RawQuery(raw): RawQuery,
    body: Bytes,
) -> Answer {
    let project = path_id(&project)?;
    nothing_else(raw.as_deref(), &body)?;
    web.run(move |tx| tx.authorize(&actor, project, Right::Manage)?.delete()).await?;
    Ok(done())
}

async fn delete_unowned_project(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path(project): Path<String>,
    RawQuery(raw): RawQuery,
    body: Bytes,
) -> Answer {
    let project = path_id(&project)?;
    nothing_else(raw.as_deref(), &body)?;
    web.run(move |tx| tx.administrator(&actor)?.delete_project(project)).await?;
    Ok(done())
}

/// `?leave_without_owner=true`: the words that let an administrator take the last owner away.
fn without_owner(raw: Option<String>) -> Result<bool, Denied> {
    match query(raw)?.one("leave_without_owner") {
        None => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err(unreadable("leave_without_owner")),
    }
}

fn role_asked(body: &Bytes) -> Result<Role, Denied> {
    match field(body, "role")?.as_str() {
        "reader" => Ok(Role::Reader),
        "contributor" => Ok(Role::Contributor),
        "owner" => Ok(Role::Owner),
        _ => Err(unreadable("role")),
    }
}

/// The end asked for a role, in milliseconds; none when the body names none.
fn end_asked(body: &Bytes) -> Result<Option<Time>, Denied> {
    let body = serde_json::from_slice::<Value>(body).map_err(|_refused| unreadable("the body"))?;
    let Some(end) = body.get("ends_at") else { return Ok(None) };
    let end = end.as_str().and_then(|end| end.parse().ok()).ok_or_else(|| unreadable("ends_at"))?;
    Ok(Some(Time::from_millis(end)))
}

/// The groups that can be given a role in this project.
async fn project_groups(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(project): Path<String>) -> Answer {
    let project = path_id(&project)?;
    let chosen: Vec<Named> = web
        .run(move |tx| match manager(tx, &actor, project, false)? {
            Manager::Owner(proof) => proof.chosen_groups(),
            Manager::Administrator(administration) => {
                administration.project_summary(project)?;
                Ok(administration.groups()?.into_iter().map(|g| Named { id: g.id, name: Some(g.name) }).collect())
            }
        })
        .await?;
    Ok(ok(&json!({ "groups": chosen.iter().map(named).collect::<Vec<_>>() })))
}

async fn give_group_role(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path((project, group)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
    body: Bytes,
) -> Answer {
    let (project, group, without) = (path_id(&project)?, path_id(&group)?, without_owner(raw)?);
    let given = role_asked(&body)?;
    web.run(move |tx| match manager(tx, &actor, project, without)? {
        Manager::Owner(proof) => proof.grant_group(group, given),
        Manager::Administrator(administration) => administration.grant_group(project, group, given, without),
    })
    .await?;
    Ok(done())
}

async fn remove_group_role(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path((project, group)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Answer {
    let (project, group, without) = (path_id(&project)?, path_id(&group)?, without_owner(raw)?);
    web.run(move |tx| match manager(tx, &actor, project, without)? {
        Manager::Owner(proof) => proof.remove_group_role(group),
        Manager::Administrator(administration) => administration.remove_group_role(project, group, without),
    })
    .await?;
    Ok(done())
}

async fn groups(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    let groups = web.run(move |tx| tx.administrator(&actor)?.groups()).await?;
    let groups: Vec<Value> = groups
        .iter()
        .map(|g| json!({ "id": g.id.to_string(), "value": g.value, "name": g.name, "known": g.known, "projects": g.projects }))
        .collect();
    Ok(ok(&json!({ "groups": groups })))
}

async fn add_group(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, body: Bytes) -> Answer {
    let (value, name) = (field(&body, "value")?, field(&body, "name")?);
    let group = web.run(move |tx| tx.administrator(&actor)?.add_group(&value, &name)).await?;
    Ok((StatusCode::CREATED, ok(&json!({ "id": group.to_string() }))).into_response())
}

async fn rename_group(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(group): Path<String>, body: Bytes) -> Answer {
    let (group, name) = (path_id(&group)?, field(&body, "name")?);
    web.run(move |tx| tx.administrator(&actor)?.rename_group(group, &name)).await?;
    Ok(done())
}

async fn remove_group(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path(group): Path<String>,
    RawQuery(raw): RawQuery,
) -> Answer {
    let (group, without) = (path_id(&group)?, without_owner(raw)?);
    web.run(move |tx| tx.administrator(&actor)?.remove_group(group, without)).await?;
    Ok(done())
}

async fn give_role(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path((project, person)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
    body: Bytes,
) -> Answer {
    let (project, person, without) = (path_id(&project)?, path_id(&person)?, without_owner(raw)?);
    let (given, ends) = (role_asked(&body)?, end_asked(&body)?);
    web.run(move |tx| match (manager(tx, &actor, project, without)?, ends) {
        (Manager::Owner(proof), None) => proof.grant(person, given),
        (Manager::Owner(proof), Some(end)) => proof.grant_until(person, given, end),
        (Manager::Administrator(administration), None) => administration.grant(project, person, given, without),
        (Manager::Administrator(administration), Some(end)) => administration.grant_until(project, person, given, end, without),
    })
    .await?;
    Ok(done())
}

async fn remove_member(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path((project, person)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> Answer {
    let (project, person, without) = (path_id(&project)?, path_id(&person)?, without_owner(raw)?);
    web.run(move |tx| {
        // Anybody may leave.
        if person == actor.person && !without {
            return tx.authorize(&actor, project, Right::Read)?.leave();
        }
        match manager(tx, &actor, project, without)? {
            Manager::Owner(proof) => proof.remove(person),
            Manager::Administrator(administration) => administration.remove(project, person, without),
        }
    })
    .await?;
    Ok(done())
}

/// An event number, as the page before gave it.
fn event_number(text: &str) -> Result<i64, Denied> {
    let digits = Some(text).filter(|text| text.bytes().all(|b| b.is_ascii_digit()));
    digits.and_then(|text| text.parse().ok()).ok_or_else(|| unreadable("before"))
}

async fn history(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path(project): Path<String>,
    RawQuery(raw): RawQuery,
) -> Answer {
    let project = path_id(&project)?;
    let before = query(raw)?.one("before").map(event_number).transpose()?;
    let History { events, next } = web
        .run(move |tx| match manager(tx, &actor, project, false)? {
            Manager::Owner(proof) => proof.history(before),
            Manager::Administrator(administration) => administration.history(project, before),
        })
        .await?;
    let events: Vec<Value> = events
        .iter()
        .map(|e| {
            json!({ "at": e.at.rfc3339(), "action": e.action, "by": e.by.as_ref().map(named), "person": e.person.as_ref().map(named),
                    "role": e.role, "by_administrator": e.by_administrator, "group": e.group.as_ref().map(named), "source": e.source, "ends_at": e.ends_at.map(Time::rfc3339) })
        })
        .collect();
    Ok(ok(&json!({ "events": events, "next": next })))
}

async fn people(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, RawQuery(raw): RawQuery) -> Answer {
    let asked = query(raw)?;
    let (Some(project), Some(q)) = (asked.one("project"), asked.one("q")) else { return Err(unreadable("project and q")) };
    let (project, q) = (path_id(project)?, q.to_owned());
    // Every search counts, the refused ones too, whichever of the person's browsers asks.
    if let Err(limited) = web.limited.searches.take(actor.person, (web.clock)()) {
        return Ok(limited.answer());
    }
    let found = web
        .run(move |tx| match manager(tx, &actor, project, false)? {
            Manager::Owner(proof) => proof.people(&q),
            Manager::Administrator(administration) => administration.find_people(project, &q),
        })
        .await?;
    let found: Vec<Value> = found.iter().map(|p| json!({ "id": p.id.to_string(), "name": p.name, "email": p.email })).collect();
    Ok(ok(&json!({ "people": found })))
}

/// The rules in the words the log uses: never the name of a group, a path or an address. Every field
/// is named here, so that a rule added later does not compile until it is said or left out on purpose.
fn rules(info: &Info) -> Value {
    let Rules {
        transcripts_allowed,
        min_sync_interval_s,
        project_creators,
        audit_retention_days,
        sign_in_days,
        max_file_bytes,
        storage,
        allowed_groups,
        admin_group,
        // A digest, for the log. The text itself is below.
        team_settings: _,
    } = &info.rules;
    let project_creators = match project_creators {
        Creators::Everyone => "everyone",
        Creators::Administrators => "administrators",
        Creators::Groups(_) => "some_groups",
    };
    json!({
        "transcripts_allowed": transcripts_allowed,
        "min_sync_interval_s": min_sync_interval_s,
        "project_creators": project_creators,
        "audit_retention_days": audit_retention_days,
        "sign_in_days": sign_in_days,
        "max_file_bytes": max_file_bytes,
        "max_project_bytes": storage.project,
        "max_person_bytes": storage.person,
        "max_server_bytes": storage.server,
        "allowed_groups": if allowed_groups.is_some() { "some_groups" } else { "everyone" },
        "admin_group": if admin_group.is_some() { "one_group" } else { "none" },
        "old_after_days": info.old_after_days,
        "team_settings": info.team_settings.as_deref().map(|team| json!({ "text": team.text(), "left_out": team.kept_back() })),
    })
}

async fn read_rules(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    web.run(move |tx| tx.administrator(&actor).map(drop)).await?;
    Ok(ok(&web.rules))
}

/// The version, and whether it is older than the operator set: the server asks nobody (#97).
async fn server(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    web.run(move |tx| tx.administrator(&actor).map(drop)).await?;
    let built = version::built_at();
    Ok(ok(&json!({ "version": env!("CARGO_PKG_VERSION"), "built_at": built.map(Time::rfc3339),
                   "old_after_days": web.old_after_days,
                   "older_than_set": version::older_than(built, (web.clock)(), web.old_after_days) })))
}

async fn all_people(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    let people = web.run(move |tx| tx.administrator(&actor)?.people()).await?;
    let people: Vec<Value> = people
        .iter()
        .map(|p| {
            json!({ "id": p.id.to_string(), "name": p.name, "email": p.email,
                    "role": if p.administrator { "admin" } else { "member" }, "closed": p.closed, "projects": p.projects,
                    "computers": p.computers, "browsers": p.browsers, "last_sign_in": p.last_sign_in, "groups": p.groups })
        })
        .collect();
    Ok(ok(&json!({ "people": people })))
}

async fn all_projects(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    let projects = web.run(move |tx| tx.administrator(&actor)?.projects()).await?;
    let projects: Vec<Value> = projects
        .iter()
        .map(|p| {
            json!({ "id": p.id.to_string(), "name": p.name, "members": p.members, "owners": p.owners, "meetings": p.meetings,
                    "archived": p.archived, "storage": held(p.storage) })
        })
        .collect();
    Ok(ok(&json!({ "projects": projects })))
}

async fn close_account(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(person): Path<String>) -> Answer {
    let person = path_id(&person)?;
    web.run(move |tx| tx.administrator(&actor)?.close_account(person)).await?;
    Ok(done())
}

async fn reopen_account(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(person): Path<String>) -> Answer {
    let person = path_id(&person)?;
    web.run(move |tx| tx.administrator(&actor)?.reopen_account(person)).await?;
    Ok(done())
}

async fn revoke_devices(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(person): Path<String>) -> Answer {
    let person = path_id(&person)?;
    web.run(move |tx| tx.administrator(&actor)?.revoke_devices(person)).await?;
    Ok(done())
}
