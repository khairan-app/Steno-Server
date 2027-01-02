//! Sharing a meeting and updating it: the two routes that take a file, and what each may cost.
//!
//! In this order, so that the expensive part comes last and only for who may ask for it: the rights, in
//! a transaction; the size that is announced; the person's share of uploads; room in memory; the body;
//! a turn to read it, off the async threads; and the store, which asks for the rights again in the
//! transaction that writes. Nothing touches the disk before that one.
//!
//! Turns go around the people who wait, not the files: each has one file in the line at most, so somebody
//! who sends many slow ones makes the others wait for one of them at a time.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
use crate::limits::{Allowance, MINUTE, Notices, Over, Reached};
use crate::metrics::ShareRefused;
use crate::oauth::Clock;

/// The largest file there is, whatever the configuration says.
const LARGEST: usize = khairan_format::limits::MAX_FILE_BYTES;
/// Files read at once. One made to be heavy takes some 400 MB for a second or more, and the processor
/// with it: the program of the image is measured at each change (docs/design.md, section 12).
const READ_AT_ONCE: usize = 1;
/// Up to here a file is ordinary, and has room of its own: those who send large ones, or announce them and
/// send nothing, leave it free.
const ORDINARY: usize = 1 << 20;
/// What files being received and waiting for their turn hold in memory, together: the first megabyte of
/// each, and the whole of each that is larger. That is four of the largest in all.
const ORDINARY_BYTES: usize = LARGEST;
const LARGE_BYTES: usize = 3 * LARGEST;
/// Of one person, from the first byte to the answer: a computer sends one at a time.
const IN_PROGRESS: usize = 2;
/// What a person who has too many in progress is told to wait, in seconds.
const SOON: u64 = 5;

/// What an upload goes by.
pub(super) struct Uploads {
    rules: UploadRules,
    bounds: Bounds,
}

impl Uploads {
    pub(super) fn new(info: &Info, limits: &Limits) -> Self {
        let most_bytes = usize::try_from(info.policy.max_file_bytes).unwrap_or(LARGEST).min(LARGEST);
        Self { rules: UploadRules::from(info), bounds: Bounds::new(most_bytes, limits) }
    }
}

/// What uploads may cost, each and together.
struct Bounds {
    /// The company's limit, within [`LARGEST`].
    most_bytes: usize,
    whole_body: Duration,
    idle_body: Duration,
    turn: Duration,
    reading: Arc<Semaphore>,
    /// Milliseconds of it, for each person.
    reading_time: Arc<Allowance>,
    ordinary: Arc<Semaphore>,
    large: Arc<Semaphore>,
    in_progress: Arc<Mutex<HashMap<Id, Theirs>>>,
    too_many: Notices,
    no_room: Notices,
    no_turn: Notices,
}

/// The uploads of one person.
#[derive(Default)]
struct Theirs {
    count: usize,
    /// Held by the one of them that is in the line to be read, or being read.
    line: Arc<tokio::sync::Mutex<()>>,
}

impl Bounds {
    fn new(most_bytes: usize, limits: &Limits) -> Self {
        Self {
            most_bytes,
            whole_body: limits.upload_timeout,
            idle_body: limits.body_timeout,
            turn: limits.upload_turn,
            reading: Arc::new(Semaphore::new(READ_AT_ONCE)),
            reading_time: Arc::new(Allowance::new(
                "uploads_reading_time",
                "person",
                &[(10 * MINUTE, u32::try_from(limits.upload_reading.as_millis()).unwrap_or(u32::MAX))],
            )),
            ordinary: Arc::new(Semaphore::new(ORDINARY_BYTES)),
            large: Arc::new(Semaphore::new(LARGE_BYTES)),
            in_progress: Arc::default(),
            too_many: Notices::new("uploads_in_progress"),
            no_room: Notices::new("uploads_memory"),
            no_turn: Notices::new("uploads_reading"),
        }
    }

    /// One more upload of this person, until what is given back is dropped.
    fn begin(&self, person: Id, now: SystemTime) -> Result<InProgress, Stopped> {
        let mut all = self.in_progress.lock().unwrap_or_else(PoisonError::into_inner);
        let theirs = all.entry(person).or_default();
        if theirs.count >= IN_PROGRESS {
            return Err(Stopped::Over(Over { reached: self.too_many.reached(person, now), wait: SOON }));
        }
        theirs.count += 1;
        Ok(InProgress { all: self.in_progress.clone(), person, line: theirs.line.clone() })
    }

    /// Waits for `bytes` of this room, for as long as an upload may.
    async fn room(&self, of: &Arc<Semaphore>, bytes: usize, by: &Sender<'_>) -> Result<OwnedSemaphorePermit, Stopped> {
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
        match timeout(self.turn, of.clone().acquire_many_owned(bytes)).await {
            Ok(Ok(room)) => Ok(room),
            _ => Err(Stopped::Busy(self.no_room.reached(by.person, (by.clock)()))),
        }
    }

    /// Takes the body whole in memory, as there is room for it, and never more of it than a file may
    /// weigh. Room for a large one is taken once it is one: to announce it is not enough.
    async fn receive(&self, by: &Sender<'_>, announced: Option<u64>, body: Body) -> Result<(Vec<u8>, OwnedSemaphorePermit), Stopped> {
        let most = announced.and_then(|length| usize::try_from(length).ok()).unwrap_or(self.most_bytes).min(self.most_bytes);
        let mut held = most.min(ORDINARY);
        let mut room = self.room(&self.ordinary, held, by).await?;
        let mut whole = Vec::with_capacity(held);
        let (mut end, mut pieces) = (Instant::now() + self.whole_body, body.into_data_stream());
        loop {
            let piece = timeout_at(end, timeout(self.idle_body, pieces.next())).await;
            let Ok(Ok(piece)) = piece else { return Err(Stopped::Unread) };
            let Some(piece) = piece else { return Ok((whole, room)) };
            let piece = piece.map_err(|_cut_or_malformed| Stopped::Unread)?;
            if whole.len() + piece.len() > most {
                return Err(Stopped::File(Refused::TooLarge));
            }
            if whole.len() + piece.len() > held {
                // The whole of it at once: of two that each held a part, none could end. The time it waits is
                // not its client's.
                let waited = Instant::now();
                room = self.room(&self.large, most, by).await?;
                end += waited.elapsed();
                held = most;
                // One that grows is copied, and is there twice meanwhile.
                whole.reserve_exact(most - whole.len());
            }
            whole.extend_from_slice(&piece);
        }
    }

    /// Waits to read a file of this person: for the other one they have in the line, and then for one file
    /// at most of each of the others. What is given back is held until the file is read.
    async fn turn(&self, mine: &InProgress, clock: &Clock) -> Result<Turn, Stopped> {
        let person = mine.person;
        let wait = async {
            let line = mine.line.clone().lock_owned().await;
            Some((self.reading.clone().acquire_owned().await.ok()?, line))
        };
        let Ok(Some((place, line))) = timeout(self.turn, wait).await else {
            return Err(Stopped::Busy(self.no_turn.reached(person, clock())));
        };
        // Again, now that the one before it was read.
        self.reading_time.over(person, clock()).map_err(Stopped::Over)?;
        let (time, clock) = (self.reading_time.clone(), clock.clone());
        Ok(Turn { since: Instant::now(), person, time, clock, _place: place, _line: line })
    }
}

/// Who sends a file, and what time it is.
struct Sender<'a> {
    person: Id,
    clock: &'a Clock,
}

/// The right to read a file, until dropped. How long it was held is then counted, before anybody else has
/// it, and the place is given back first: the next file of the same person comes after who waits already.
struct Turn {
    since: Instant,
    person: Id,
    time: Arc<Allowance>,
    clock: Clock,
    _place: OwnedSemaphorePermit,
    _line: tokio::sync::OwnedMutexGuard<()>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        let took = u32::try_from(self.since.elapsed().as_millis()).unwrap_or(u32::MAX);
        self.time.spend(self.person, took.saturating_add(1), (self.clock)());
    }
}

/// Counted among its person's uploads in progress until dropped.
struct InProgress {
    all: Arc<Mutex<HashMap<Id, Theirs>>>,
    person: Id,
    line: Arc<tokio::sync::Mutex<()>>,
}

impl Drop for InProgress {
    fn drop(&mut self) {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(theirs) = all.get_mut(&self.person) {
            theirs.count -= 1;
            if theirs.count == 0 {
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
    /// The server has too many files in hand.
    Busy(Reached),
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
            Self::Busy(reached) => {
                let mut response = http::error(StatusCode::SERVICE_UNAVAILABLE);
                response.extensions_mut().insert(reached);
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
    let Uploads { rules, bounds } = &api.uploads;
    let announced = request.headers().get(header::CONTENT_LENGTH).and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
    if announced.is_some_and(|length| usize::try_from(length).map_or(true, |length| length > bounds.most_bytes)) {
        return Err(Stopped::File(Refused::TooLarge));
    }
    let (person, now) = (actor.person, (api.clock)());
    let in_progress = bounds.begin(person, now)?;
    bounds.reading_time.over(person, now).map_err(Stopped::Over)?;
    api.limited.uploads.take(person, now).map_err(Stopped::Over)?;
    let (bytes, room) = bounds.receive(&Sender { person, clock: &api.clock }, announced, request.into_body()).await?;

    let turn = bounds.turn(&in_progress, &api.clock).await?;
    let (rules, most_bytes, clock) = (rules.clone(), bounds.most_bytes, api.clock.clone());
    // The place, the memory and the person's count go with the work: a client that leaves does not stop
    // a file being read, and must not let another one start beside it.
    let held = (in_progress, room);
    let read = spawn_blocking(move || {
        let since = clock().duration_since(UNIX_EPOCH).unwrap_or_default();
        let now = Time::from_millis(i64::try_from(since.as_millis()).unwrap_or(i64::MAX));
        let checked = check_meeting(bytes, &rules, &Asked { share_id, now, most_bytes });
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

#[cfg(test)]
mod tests {
    use std::pin::pin;

    use futures_util::FutureExt as _;

    use super::*;

    fn bounds(upload_turn: Duration) -> Bounds {
        Bounds::new(LARGEST, &Limits { upload_turn, ..Limits::default() })
    }

    /// Bob has a file being read and another that waits; Ada and then Cleo come after both, and pass
    /// before his second.
    #[tokio::test]
    async fn turns_go_around_the_people_who_wait() {
        let bounds = bounds(Duration::from_secs(60));
        let clock: Clock = Arc::new(SystemTime::now);
        let [ada, bob, cleo] = [(); 3].map(|()| Id::random().unwrap());
        let begun = |person| bounds.begin(person, SystemTime::now()).unwrap_or_else(|_| panic!("too many"));
        let [first, second, adas, cleos] = [bob, bob, ada, cleo].map(begun);
        let reading = bounds.turn(&first, &clock).await.unwrap_or_else(|_| panic!("nobody was before it"));
        let (mut second, mut adas, mut cleos) =
            (pin!(bounds.turn(&second, &clock)), pin!(bounds.turn(&adas, &clock)), pin!(bounds.turn(&cleos, &clock)));
        assert!((&mut second).now_or_never().is_none() && (&mut adas).now_or_never().is_none() && (&mut cleos).now_or_never().is_none());
        drop(reading);
        // Woken first, as it came first, Bob's second only gets in the line.
        assert!((&mut second).now_or_never().is_none() && (&mut cleos).now_or_never().is_none());
        drop(adas.await.unwrap_or_else(|_| panic!("it was Ada's turn")));
        assert!((&mut second).now_or_never().is_none());
        drop(cleos.await.unwrap_or_else(|_| panic!("it was Cleo's turn")));
        assert!(second.await.is_ok());
    }

    /// Ordinary files have room of their own, and it has an end too.
    #[tokio::test]
    async fn the_room_of_ordinary_files_is_bounded() {
        let bounds = bounds(Duration::from_millis(50));
        let clock: Clock = Arc::new(SystemTime::now);
        let by = Sender { person: Id::random().unwrap(), clock: &clock };
        let received = async |announced, body: &str| bounds.receive(&by, announced, Body::from(body.to_owned())).await;
        let mut held = Vec::new();
        for _ in 0..ORDINARY_BYTES / ORDINARY {
            // It does not say how long it is: it might be ordinary to its end.
            held.push(received(None, "PK").await.unwrap_or_else(|_| panic!("there was room")));
        }
        assert!(matches!(received(Some(2), "PK").await, Err(Stopped::Busy(Reached { limit: "uploads_memory", first: true, .. }))));
        held.pop();
        assert!(received(Some(2), "PK").await.is_ok_and(|(whole, _)| whole == b"PK"));
        assert_eq!(bounds.large.available_permits(), LARGE_BYTES, "nothing large came");
    }
}
