//! The audit log in the pages (#75): read by an administrator, and by an owner for their project.
//! Every right is the store's; here are only the words of a request and of an answer.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, RawQuery, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use khairan_server_store::{Actor, Cursor, Entry, Error, Export, Kind, Log, LogEvent, Period, Time, Verification, Wanted};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

use super::{Answer, Denied, Manager, Web, manager, named, ok, path_id, query, unreadable};
use crate::data::{Checked, Data};
use crate::limits::{Over, Reached};
use crate::oauth::Parameters;

/// Downloads of the log at once: each is long, and few people make them.
const DOWNLOADS: usize = 2;
/// A download still running after this long is cut, so that a client that takes a few bytes now
/// and then does not keep its place for ever.
pub(super) const DOWNLOAD_FOR: Duration = Duration::from_secs(3600);

pub(super) fn downloads() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(DOWNLOADS))
}

/// A number as a page writes it: digits, nothing else.
fn number(text: &str) -> Option<i64> {
    Some(text).filter(|text| text.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()
}

/// A period, in milliseconds since 1970: a day of the person's time zone is for the page to say.
fn period<'a>(of: impl Fn(&str) -> Option<&'a str>) -> Result<Period, Denied> {
    let time = |name: &'static str| {
        let at = |text| number(text).map(Time::from_millis).ok_or_else(|| unreadable(name));
        of(name).map(at).transpose()
    };
    let whole = Period::default();
    Ok(Period { from: time("from")?.unwrap_or(whole.from), until: time("until")?.unwrap_or(whole.until) })
}

/// What a request asks for, wherever its words are.
pub(super) fn wanted<'a>(of: impl Fn(&str) -> Option<&'a str>) -> Result<Wanted, Denied> {
    let kind = of("kind").map(|name| Kind::named(name).ok_or_else(|| unreadable("kind"))).transpose()?;
    let cursor = |text: &str| {
        let (at, seq) = text.split_once('.')?;
        Some(Cursor { at: Time::from_millis(number(at)?), seq: number(seq)? })
    };
    let before = of("before").map(|text| cursor(text).ok_or_else(|| unreadable("before"))).transpose()?;
    Ok(Wanted { period: period(of)?, kind, before })
}

/// An event; the computers it names are for an administrator only.
pub(super) fn event(e: &LogEvent, administrator: bool) -> Value {
    let meeting = |of: &Option<Entry>| of.as_ref().map(|m| json!({ "id": m.id.to_string(), "shared_by": m.shared_by.as_ref().map(named) }));
    let mut event = json!({
        "at": e.at.rfc3339(),
        "action": e.action,
        "interface": e.interface,
        "by_administrator": e.by_administrator,
        "by": e.by.as_ref().map(named),
        "person": e.person.as_ref().map(named),
        "role": e.role,
        "group": e.group.as_ref().map(named),
        "source": e.source,
        "project": e.project.as_ref().map(named),
        "meeting": meeting(&e.meeting),
        "other_meeting": meeting(&e.other_meeting),
        "deleted_up_to": e.deleted_up_to,
        "backup_at": e.backup_at.map(Time::rfc3339),
        "ends_at": e.ends_at.map(Time::rfc3339),
        "policy": e.policy,
        "policy_was": e.policy_was,
        "policy_now": e.policy_now,
    });
    if administrator {
        event["device"] = json!(e.device.map(|id| id.to_string()));
        event["target_device"] = json!(e.target_device.map(|id| id.to_string()));
    }
    event
}

pub(super) fn page(log: &Log, administrator: bool) -> Response {
    let events: Vec<Value> = log.events.iter().map(|e| event(e, administrator)).collect();
    let next = log.next.map(|c| format!("{}.{}", c.at.millis(), c.seq));
    ok(&json!({ "events": events, "next": next }))
}

pub(super) async fn log(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, RawQuery(raw): RawQuery) -> Answer {
    let asked = query(raw)?;
    let wanted = wanted(|name| asked.one(name))?;
    let project = asked.one("project").map(path_id).transpose()?;
    let meeting = asked.one("meeting").map(path_id).transpose()?;
    let found = web.run(move |tx| tx.administrator(&actor)?.log(project, meeting, &wanted)).await?;
    Ok(page(&found, true))
}

pub(super) async fn project_log(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path(project): Path<String>,
    RawQuery(raw): RawQuery,
) -> Answer {
    let project = path_id(&project)?;
    let asked = query(raw)?;
    let wanted = wanted(|name| asked.one(name))?;
    let meeting = asked.one("meeting").map(path_id).transpose()?;
    let (found, administrator) = web
        .run(move |tx| match manager(tx, &actor, project, false)? {
            Manager::Owner(proof) => Ok((proof.log(meeting, &wanted)?, false)),
            Manager::Administrator(administration) => Ok((administration.log(Some(project), meeting, &wanted)?, true)),
        })
        .await?;
    Ok(page(&found, administrator))
}

/// Everything one person did. A `POST`: asking is written in the log.
pub(super) async fn person(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, body: Bytes) -> Answer {
    let body: Value = serde_json::from_slice(&body).ok().ok_or_else(|| unreadable("the body"))?;
    let text = |name: &str| body.get(name).and_then(Value::as_str);
    // A member that is not text would be a filter silently left out, and the answer wider than asked.
    if body.as_object().is_none_or(|all| all.values().any(|v| !v.is_string())) {
        return Err(unreadable("the body"));
    }
    let person = path_id(text("person").ok_or_else(|| unreadable("person"))?)?;
    let wanted = wanted(text)?;
    let found = web.run(move |tx| tx.administrator(&actor)?.look_up(person, &wanted)).await?;
    Ok(page(&found, true))
}

fn checked(checked: Option<Checked>) -> Response {
    let said = checked.map(|c| {
        let (events, broken_at) = match c.found {
            Verification::Intact { events } => (Some(events), None),
            Verification::Broken { at } => (None, Some(at)),
        };
        json!({ "checked_at": c.at.rfc3339(), "events": events, "broken_at": broken_at })
    });
    ok(&json!({ "last": said }))
}

pub(super) async fn last_verification(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    web.run(move |tx| tx.administrator(&actor).map(|_| ())).await?;
    Ok(checked(web.data.last_verification()))
}

/// Verifies now, or waits for the verification that is running.
pub(super) async fn verify(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>) -> Answer {
    web.run(move |tx| tx.administrator(&actor).map(|_| ())).await?;
    let found = web.data.verify_audit().await?;
    web.said(&found);
    Ok(checked(Some(found)))
}

/// What a download still holds: its place, and the time it must end by.
struct Download {
    data: Data,
    export: Export,
    until: Instant,
    _place: OwnedSemaphorePermit,
}

async fn piece(mut download: Download) -> Result<Option<(Bytes, Download)>, Error> {
    if Instant::now() >= download.until {
        return Err(Error::LimitReached);
    }
    let mut export = download.export;
    let (piece, export) = download.data.run(move |store| Ok((store.export_piece(&mut export)?, export))).await?;
    download.export = export;
    Ok(piece.map(|piece| (Bytes::from(piece), download)))
}

/// The log as the lines `audit export` writes, sent piece by piece: an error on the way cuts the
/// answer before its end, and its last line is the event of the download itself.
pub(super) async fn export(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, body: Bytes) -> Answer {
    let form = std::str::from_utf8(&body).ok().and_then(Parameters::read).filter(|form| !form.repeats());
    let form = form.ok_or_else(|| unreadable("the body"))?;
    // A form sends an empty field for a date left empty.
    let period = period(|name| form.one(name).filter(|value| !value.is_empty()))?;
    // The role first: who has none takes no place, and learns nothing of the downloads that run.
    web.run(move |tx| tx.administrator(&actor).map(|_| ())).await?;
    // Before the event is written: a download that does not happen is not in the log.
    let Ok(place) = web.downloads.clone().try_acquire_owned() else {
        let first = !web.downloads_full.swap(true, Ordering::Relaxed);
        let reached = Reached { limit: "audit_download", first, by: Some(("person", actor.person)) };
        // Nobody knows when a place comes free: a minute is soon enough to look again.
        return Ok(Over { reached, wait: 60 }.answer());
    };
    web.downloads_full.store(false, Ordering::Relaxed);
    let export = web.run(move |tx| tx.administrator(&actor)?.export(period)).await?;
    let download = Download { data: web.data.clone(), export, until: Instant::now() + DOWNLOAD_FOR, _place: place };
    let headers =
        [(header::CONTENT_TYPE, "application/x-ndjson"), (header::CONTENT_DISPOSITION, "attachment; filename=\"khairan-audit.jsonl\"")];
    Ok((headers, Body::from_stream(stream::try_unfold(download, piece))).into_response())
}
