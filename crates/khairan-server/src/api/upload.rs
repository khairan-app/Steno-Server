//! Sharing a meeting and updating it: the two routes that take a file, and what each may cost.
//!
//! In this order, so that the expensive part comes last and only for who may ask for it: the rights, in
//! a transaction; the size that is announced; the person's share of uploads; room in memory; the body;
//! a turn to read it, off the async threads; and the store, which asks for the rights again in the
//! transaction that writes. Nothing touches the disk before that one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Extension, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt as _;
use khairan_server_store::{Actor, Error, Id, Right, Shared, Status, Time};
use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, timeout, timeout_at};

use super::{Api, Refusal, id, ok};
use crate::http::{self, Info, Limits};
use crate::khairan_file::{Asked, Refused, UploadRules, check_meeting};
use crate::limits::{Over, Reached};
use crate::metrics::ShareRefused;

/// The largest file there is, whatever the configuration says.
const LARGEST: usize = khairan_format::limits::MAX_FILE_BYTES;
/// Files read at once. One made for it takes the process up to 920 MB for a second (docs/design.md,
/// section 12): two would not fit in the memory the server is said to need.
const READ_AT_ONCE: usize = 1;
/// What the files being received and waiting for their turn hold in memory, together: four of the largest.
const RECEIVED_BYTES: usize = 4 * LARGEST;
/// Of one person, from the first byte to the answer: a computer sends one at a time.
const IN_PROGRESS: usize = 2;
/// What a person who has too many in progress is told to wait, in seconds.
const SOON: u64 = 5;

/// What an upload goes by, and what bounds them together.
pub(super) struct Uploads {
    rules: UploadRules,
    /// The company's limit, within [`LARGEST`].
    most_bytes: usize,
    whole_body: Duration,
    idle_body: Duration,
    turn: Duration,
    reading: Arc<Semaphore>,
    memory: Arc<Semaphore>,
    in_progress: Arc<Mutex<HashMap<Id, usize>>>,
}

impl Uploads {
    pub(super) fn new(info: &Info, limits: &Limits) -> Self {
        Self {
            rules: UploadRules::from(info),
            most_bytes: usize::try_from(info.policy.max_file_bytes).unwrap_or(LARGEST).min(LARGEST),
            whole_body: limits.upload_timeout,
            idle_body: limits.body_timeout,
            turn: limits.upload_turn,
            reading: Arc::new(Semaphore::new(READ_AT_ONCE)),
            memory: Arc::new(Semaphore::new(RECEIVED_BYTES)),
            in_progress: Arc::default(),
        }
    }

    /// One more upload of this person, until what is given back is dropped.
    fn begin(&self, person: Id) -> Result<InProgress, Stopped> {
        let mut all = self.in_progress.lock().unwrap_or_else(PoisonError::into_inner);
        let count = all.entry(person).or_default();
        if *count >= IN_PROGRESS {
            let reached = Reached { by: Some(("person", person)), ..Reached::new("uploads_in_progress") };
            return Err(Stopped::Over(Over { reached, wait: SOON }));
        }
        *count += 1;
        Ok(InProgress { all: self.in_progress.clone(), person })
    }

    /// Takes the body whole in memory, once there is room for it, and never more of it than a file may
    /// weigh.
    async fn receive(&self, announced: Option<u64>, body: Body) -> Result<(Vec<u8>, OwnedSemaphorePermit), Stopped> {
        let most = announced.and_then(|length| usize::try_from(length).ok()).unwrap_or(self.most_bytes).min(self.most_bytes);
        let bytes = u32::try_from(most).unwrap_or(u32::MAX);
        let room = timeout(self.turn, self.memory.clone().acquire_many_owned(bytes)).await;
        let Ok(Ok(room)) = room else { return Err(Stopped::Busy("uploads_memory")) };
        // At its full size from the start: one that grows is copied, and is there twice meanwhile.
        let mut whole = Vec::with_capacity(most);
        let (end, mut pieces) = (Instant::now() + self.whole_body, body.into_data_stream());
        loop {
            let piece = timeout_at(end, timeout(self.idle_body, pieces.next())).await;
            let Ok(Ok(piece)) = piece else { return Err(Stopped::Unread) };
            let Some(piece) = piece else { return Ok((whole, room)) };
            let piece = piece.map_err(|_cut_or_malformed| Stopped::Unread)?;
            if whole.len() + piece.len() > most {
                return Err(Stopped::File(Refused::TooLarge));
            }
            whole.extend_from_slice(&piece);
        }
    }
}

/// Counted among its person's uploads in progress until dropped.
struct InProgress {
    all: Arc<Mutex<HashMap<Id, usize>>>,
    person: Id,
}

impl Drop for InProgress {
    fn drop(&mut self) {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = all.get_mut(&self.person) {
            *count -= 1;
            if *count == 0 {
                all.remove(&self.person);
            }
        }
    }
}

/// Why an upload shares nothing.
pub(super) enum Stopped {
    Store(Error),
    File(Refused),
    /// Cut, too slow, or not what HTTP says a body is.
    Unread,
    /// The person's own share of uploads is used up.
    Over(Over),
    /// The server has too many files in hand, by the name of this limit.
    Busy(&'static str),
}

impl From<Error> for Stopped {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

impl From<Refusal> for Stopped {
    fn from(Refusal(error): Refusal) -> Self {
        Self::Store(error)
    }
}

impl IntoResponse for Stopped {
    fn into_response(self) -> Response {
        match self {
            Self::Store(error) => {
                let rule = Refusal::said(&error).map(|(_, code, _)| code);
                let mut response = Refusal(error).into_response();
                if let Some(rule) = rule {
                    response.extensions_mut().insert(ShareRefused(rule));
                }
                response
            }
            Self::File(why) => {
                let mut response = refused(why);
                response.extensions_mut().insert(ShareRefused(why.rule()));
                response
            }
            Self::Unread => http::error(StatusCode::BAD_REQUEST),
            Self::Over(over) => over.answer(),
            Self::Busy(limit) => {
                let mut response = http::error(StatusCode::SERVICE_UNAVAILABLE);
                response.extensions_mut().insert(Reached::new(limit));
                response
            }
        }
    }
}

/// The contract's code of each refusal. None says what the file holds.
fn refused(why: Refused) -> Response {
    let unprocessable = |code, message| http::refusal(StatusCode::UNPROCESSABLE_ENTITY, code, message);
    match why {
        Refused::TooLarge => http::error(StatusCode::PAYLOAD_TOO_LARGE),
        Refused::Newer => unprocessable("unsupported_format", "the file is of a newer format than this server reads"),
        Refused::Protected => unprocessable("protected_file", "the file is protected by a password"),
        Refused::Confidential => unprocessable("confidential", "confidential content is not shared"),
        Refused::ExcludedTitle => unprocessable("excluded_title", "the title holds a word the company excludes"),
        Refused::TranscriptForbidden => unprocessable("transcript_forbidden", "this server takes no transcript"),
        Refused::ClockAhead => unprocessable("clock_ahead", "the file is dated after the server's clock"),
        Refused::Unexpected | Refused::TranscriptNotTicked | Refused::AnotherMeeting | Refused::Invalid => {
            unprocessable("invalid_file", "not a file this request can share")
        }
    }
}

/// Whether only a replacement is asked for: `If-Match: *`, or no such header. Any other value asks
/// for something this server would not do, and is refused before it is taken for a plain share.
fn replace_only(headers: &HeaderMap) -> Result<bool, Stopped> {
    let mut values = headers.get_all(header::IF_MATCH).iter();
    match (values.next(), values.next()) {
        (None, _) => Ok(false),
        (Some(value), None) if value.as_bytes() == b"*" => Ok(true),
        _ => Err(Error::InvalidInput("If-Match").into()),
    }
}

/// Where a file goes.
#[derive(Clone, Copy)]
enum Place {
    /// The person's own entry of a project, created or replaced.
    Own { project: Id, replace_only: bool },
    /// An entry that is there, whose sharer it stays.
    Entry(Id),
}

/// `PUT /api/v1/projects/{id}/meetings/{share_id}`.
pub(super) async fn share(
    State(api): State<Arc<Api>>,
    Extension(actor): Extension<Actor>,
    Path((project, share_id)): Path<(String, String)>,
    request: Request,
) -> Result<Response, Stopped> {
    let (project, share_id) = (id(&project)?, id(&share_id)?);
    let replace_only = replace_only(request.headers())?;
    let may = move |tx: &khairan_server_store::Tx<'_>| {
        tx.authorize(&actor, project, Right::Contribute)?.may_share(share_id, replace_only)?;
        Ok(share_id)
    };
    let share_id = api.data.run(move |store| store.transaction(Time::now(), may)).await?;
    take(&api, actor, Place::Own { project, replace_only }, share_id, request).await
}

/// `PUT /api/v1/meetings/{entry}/file`.
pub(super) async fn replace(
    State(api): State<Arc<Api>>,
    Extension(actor): Extension<Actor>,
    Path(entry): Path<String>,
    request: Request,
) -> Result<Response, Stopped> {
    let entry = id(&entry)?;
    // The entry is there or this answers 404: asking for a replacement only changes nothing here.
    replace_only(request.headers())?;
    let may = move |tx: &khairan_server_store::Tx<'_>| tx.authorize_entry(&actor, entry, Right::Read)?.may_replace(entry);
    let share_id = api.data.run(move |store| store.transaction(Time::now(), may)).await?;
    take(&api, actor, Place::Entry(entry), share_id, request).await
}

/// Receives the file of somebody who may send it, checks it and stores it.
async fn take(api: &Api, actor: Actor, place: Place, share_id: Id, request: Request) -> Result<Response, Stopped> {
    let uploads = &api.uploads;
    let announced = request.headers().get(header::CONTENT_LENGTH).and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
    if announced.is_some_and(|length| usize::try_from(length).map_or(true, |length| length > uploads.most_bytes)) {
        return Err(Stopped::File(Refused::TooLarge));
    }
    let in_progress = uploads.begin(actor.person)?;
    let now = (api.clock)();
    api.limited.uploads.take(actor.person, now).map_err(Stopped::Over)?;
    let (bytes, room) = uploads.receive(announced, request.into_body()).await?;

    let turn = timeout(uploads.turn, uploads.reading.clone().acquire_owned()).await;
    let Ok(Ok(turn)) = turn else { return Err(Stopped::Busy("uploads_reading")) };
    let since = (api.clock)().duration_since(UNIX_EPOCH).unwrap_or_default();
    let now = Time::from_millis(i64::try_from(since.as_millis()).unwrap_or(i64::MAX));
    let (rules, asked) = (uploads.rules.clone(), Asked { share_id, now, most_bytes: uploads.most_bytes });
    // The place, the memory and the person's count go with the work: a client that leaves does not stop
    // a file being read, and must not let another one start beside it.
    let held = (in_progress, room);
    let read = spawn_blocking(move || {
        let checked = check_meeting(bytes, &rules, &asked);
        drop(turn);
        (checked, held)
    });
    // A panic was already reported by its place, by the panic hook.
    let (checked, held) = read.await.map_err(|_panicked| Error::Corrupt("a file's reading did not end"))?;
    let meeting = checked.map_err(Stopped::File)?;
    let shared = api
        .data
        .run(move |store| {
            let shared = store.transaction(Time::now(), |tx| match place {
                Place::Own { project, replace_only } => {
                    let proof = tx.authorize(&actor, project, Right::Contribute)?;
                    if replace_only { proof.share_replacing(&meeting) } else { proof.share(&meeting) }
                }
                Place::Entry(entry) => tx.authorize_entry(&actor, entry, Right::Contribute)?.replace(entry, &meeting),
            });
            drop((meeting, held));
            shared
        })
        .await?;
    Ok(answer(&shared))
}

/// The contract's `Shared`.
fn answer(shared: &Shared) -> Response {
    let status = match shared.status {
        Status::Created => "created",
        Status::Updated => "updated",
        Status::Unchanged => "unchanged",
    };
    ok(&json!({
        "id": shared.id.to_string(),
        "share_id": shared.share_id.to_string(),
        "status": status,
        "etag": format!("sha256:{}", shared.file),
        "same_as": shared.same_as.iter().map(Id::to_string).collect::<Vec<_>>(),
    }))
}
