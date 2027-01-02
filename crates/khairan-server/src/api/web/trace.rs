//! « Ma trace » (#117): what the log says of the person who asks, and who received what they
//! shared, which they may withdraw. Every answer is about the session's own person: no request names
//! one.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, RawQuery, State};
use axum::http::{HeaderMap, header};
use axum::response::IntoResponse;
use futures_util::stream;
use khairan_server_store::{Actor, Error, Id, Link, LogEvent, OwnExport, Related, Right, SharedByMe, SharedCursor, Time};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::journal::{DOWNLOAD_FOR, event, page, wanted};
use super::{Answer, Denied, Web, csrf_refused, done, named, ok, only, path_id, query, unreadable};
use crate::limits::{Over, Reached};

/// Downloads of one's own part at once, one a person. Their places are not the administrator's.
const DOWNLOADS: usize = 4;

/// Who is downloading their own part.
#[derive(Clone, Default)]
pub(super) struct Places(Arc<Taken>);

#[derive(Default)]
struct Taken {
    people: Mutex<HashSet<Id>>,
    /// Whether the log was told that no download had a place, since one last had.
    full: AtomicBool,
}

impl Places {
    fn take(&self, person: Id) -> Option<Place> {
        let mut people = self.0.people.lock().unwrap_or_else(PoisonError::into_inner);
        (people.len() < DOWNLOADS && people.insert(person)).then(|| Place { places: self.clone(), person })
    }
}

struct Place {
    places: Places,
    person: Id,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.places.0.people.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.person);
    }
}

/// The page's `before`, the one word these requests take.
fn before(raw: Option<String>) -> Result<Option<khairan_server_store::Cursor>, Denied> {
    let asked = query(raw)?;
    Ok(wanted(|name| (name == "before").then(|| asked.one(name)).flatten())?.before)
}

pub(super) async fn log(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, RawQuery(raw): RawQuery) -> Answer {
    let before = before(raw)?;
    let found = web.run(move |tx| tx.own_log(&actor, before)).await?;
    Ok(page(&found, false))
}

fn shared(meeting: &SharedByMe) -> Value {
    json!({
        "id": meeting.id.to_string(),
        "project": named(&meeting.project),
        "started_at": meeting.started_at.map(Time::rfc3339),
        "ended_at": meeting.ended_at.map(Time::rfc3339),
        "sent_at": meeting.sent_at.rfc3339(),
    })
}

/// `project.millis.meeting`, as the last page said it.
fn cursor(text: &str) -> Option<SharedCursor> {
    let mut parts = text.split('.');
    let (project, millis, entry) = (parts.next()?, parts.next()?, parts.next()?);
    let millis = Some(millis).filter(|text| text.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()?;
    let found = SharedCursor { project: Id::parse(project)?, sent_at: Time::from_millis(millis), entry: Id::parse(entry)? };
    parts.next().is_none().then_some(found)
}

/// The meetings the person shared, a page at a time.
pub(super) async fn meetings(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, RawQuery(raw): RawQuery) -> Answer {
    let asked = query(raw)?;
    let before = asked.one("before").map(|text| cursor(text).ok_or_else(|| unreadable("before"))).transpose()?;
    let found = web.run(move |tx| tx.shared_by_me(&actor, before)).await?;
    let meetings: Vec<Value> = found.meetings.iter().map(shared).collect();
    let next = found.next.map(|c| format!("{}.{}.{}", c.project, c.sent_at.millis(), c.entry));
    Ok(ok(&json!({ "meetings": meetings, "next": next })))
}

/// One of them.
pub(super) async fn meeting(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(meeting): Path<String>) -> Answer {
    let meeting = path_id(&meeting)?;
    let found = web.run(move |tx| tx.one_shared_by_me(&actor, meeting)).await?;
    Ok(ok(&shared(&found)))
}

/// Withdraws one of them, by the app's rule: the person reads its project now, as a reader
/// included, archived project included.
pub(super) async fn withdraw(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(meeting): Path<String>) -> Answer {
    let meeting = path_id(&meeting)?;
    web.run(move |tx| tx.authorize_entry(&actor, meeting, Right::Read)?.withdraw_own(meeting)).await?;
    Ok(done())
}

/// Who received one of them.
pub(super) async fn meeting_log(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path(meeting): Path<String>,
    RawQuery(raw): RawQuery,
) -> Answer {
    let meeting = path_id(&meeting)?;
    let before = before(raw)?;
    let found = web.run(move |tx| tx.shared_log(&actor, meeting, before)).await?;
    Ok(page(&found, false))
}

fn link(link: Link) -> &'static str {
    match link {
        Link::SameFile => "same_file",
        Link::Linked => "linked",
        Link::Suggested => "suggested",
        Link::Undone => "undone",
    }
}

fn recorded(one: &Related) -> Value {
    json!({
        "id": one.id.to_string(),
        "link": link(one.link),
        "shared_by": named(&one.shared_by),
        "started_at": one.started_at.map(Time::rfc3339),
        "ended_at": one.ended_at.map(Time::rfc3339),
    })
}

/// The others of the same meeting as one the person shared (#47), and those that may be: while they read its
/// project, as for what follows. Whether the project is archived too: it then takes no link.
pub(super) async fn related(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(meeting): Path<String>) -> Answer {
    let meeting = path_id(&meeting)?;
    let (archived, found) = web
        .run(move |tx| {
            let proof = tx.authorize_entry(&actor, meeting, Right::Read)?;
            let found = proof.related(meeting)?;
            Ok((proof.info()?.archived, found))
        })
        .await?;
    Ok(ok(&json!({ "archived": archived, "meetings": found.iter().map(recorded).collect::<Vec<_>>() })))
}

/// « C'est la même réunion ».
pub(super) async fn same(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path((meeting, other)): Path<(String, String)>,
) -> Answer {
    let (meeting, other) = (path_id(&meeting)?, path_id(&other)?);
    web.run(move |tx| tx.authorize_entry(&actor, meeting, Right::Read)?.same(meeting, other)).await?;
    Ok(done())
}

/// « Ce n'est pas la même ».
pub(super) async fn not_same(
    State(web): State<Arc<Web>>,
    Extension(actor): Extension<Actor>,
    Path((meeting, other)): Path<(String, String)>,
) -> Answer {
    let (meeting, other) = (path_id(&meeting)?, path_id(&other)?);
    web.run(move |tx| tx.authorize_entry(&actor, meeting, Right::Read)?.not_same(meeting, other)).await?;
    Ok(done())
}

struct Download {
    web: Arc<Web>,
    export: OwnExport,
    until: Instant,
    _place: Place,
}

async fn piece(mut download: Download) -> Result<Option<(Bytes, Download)>, Error> {
    if Instant::now() >= download.until {
        return Err(Error::LimitReached);
    }
    let mut export = download.export;
    let now = download.web.now();
    let (events, export) = download.web.data.run(move |store| Ok((store.own_piece(now, &mut export)?, export))).await?;
    download.export = export;
    Ok(events.map(|mut events| {
        events.iter_mut().for_each(write_erased);
        let lines: String = events.iter().map(|e| format!("{}\n", event(e, false))).collect();
        (Bytes::from(lines), download)
    }))
}

/// A file is read without the pages to choose the words for somebody whose name was erased: they
/// are written, in English like the rest of it.
fn write_erased(event: &mut LogEvent) {
    let sharers = [&mut event.meeting, &mut event.other_meeting].map(|meeting| meeting.as_mut().and_then(|m| m.shared_by.as_mut()));
    for named in [event.by.as_mut(), event.person.as_mut()].into_iter().chain(sharers).flatten() {
        named.name.get_or_insert_with(|| "former member".to_owned());
    }
}

/// One's own part as JSON lines, what the pages show of each event, sent piece by piece: an error
/// on the way cuts the answer before its end. A `GET`, since it changes nothing and writes nothing.
pub(super) async fn export(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, headers: HeaderMap) -> Answer {
    // Another site's page does not get to start one.
    if !matches!(only(&headers, "sec-fetch-site"), Ok(None | Some("same-origin" | "none"))) {
        return Ok(csrf_refused());
    }
    let Some(place) = web.own_downloads.take(actor.person) else {
        let first = !web.own_downloads.0.full.swap(true, Ordering::Relaxed);
        let reached = Reached { limit: "own_download", first, by: Some(("person", actor.person)) };
        return Ok(Over { reached, wait: 60 }.answer());
    };
    web.own_downloads.0.full.store(false, Ordering::Relaxed);
    let export = web.run(move |tx| tx.own_export(&actor)).await?;
    let download = Download { web: web.clone(), export, until: Instant::now() + DOWNLOAD_FOR, _place: place };
    let headers =
        [(header::CONTENT_TYPE, "application/x-ndjson"), (header::CONTENT_DISPOSITION, "attachment; filename=\"khairan-my-log.jsonl\"")];
    Ok((headers, Body::from_stream(stream::try_unfold(download, piece))).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_download_a_person_and_a_few_at_once() {
        let places = Places::default();
        let people: Vec<Id> = (0..=DOWNLOADS).map(|_| Id::random().unwrap()).collect();
        let first = places.take(people[0]);
        assert!(first.is_some() && places.take(people[0]).is_none());
        let others: Vec<_> = people[1..DOWNLOADS].iter().map(|&p| places.take(p)).collect();
        assert!(others.iter().all(Option::is_some));
        assert!(places.take(people[DOWNLOADS]).is_none());
        drop(first);
        assert!(places.take(people[DOWNLOADS]).is_some());
    }
}
