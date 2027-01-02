//! Reading a `.khairan` file somebody gave the server: bytes in, the checked content or why not.
//!
//! The reader is the app's own (`khairan-format`, docs/design.md section 12), so both agree on what
//! a valid file is: its limits are `khairan_format::limits` and a few the crate keeps to itself.
//!
//! The reader passes over what it does not look for, audio included, so [`read`] first checks that
//! the file holds nothing else (guarantee G1, docs/design.md section 7): the manifest, the project of
//! a project file and the meetings the manifest lists, with no byte outside them. Nothing else may
//! read a file here: `clippy.toml` refuses the app's reader, and what opens an archive, anywhere else.
//!
//! What it read is then held against the company's rules, which [`read`] asks for: nothing confidential
//! (G3), and no transcript that the file did not tick or the administrator forbids (G4). One meeting
//! refused refuses the whole file.
//!
//! An upload goes through [`check_meeting`], which adds what depends on the request and on the clock, and
//! **does not keep the bytes it was given**: it writes the file again from what it read, and reads that.
//! What hid inside an entry, such as a field the reader does not know, is left behind. docs/design.md,
//! section 7, says what can still hide.

use std::collections::HashSet;
use std::io::{BufWriter, Cursor, Read as _, Write as _};
use std::sync::Arc;
use std::time::Duration;

pub use khairan_format::SharedFile;
use khairan_format::limits::{MAX_FILE_BYTES, MAX_PROJECT_MEETINGS};
use khairan_format::{Error, ErrorKind, KIND_MEETING, Manifest, SharedMeeting, write_each};
use khairan_server_store::{CheckedMeeting, Id, MeetingFacts, Time};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::http::Info;
use crate::team_settings::TeamSettings;

/// Entries of the largest file: the manifest, `project.json` and its meetings.
const MAX_ENTRIES: usize = MAX_PROJECT_MEETINGS + 2;
/// What the app's reader decompresses of a file at most.
const MAX_UNZIPPED_BYTES: u64 = 128 * 1024 * 1024;
const MANIFEST: &str = "manifest.json";

/// How far after the server's clock a file may say it was written (the contract). It comes from a
/// computer, and orders the versions of a meeting: kept, a date a year ahead would make every later
/// correction an older version.
const CLOCK_AHEAD: Duration = Duration::from_secs(5 * 60);

/// Why a file is not read, as far as an answer to who sent it needs to tell apart.
///
/// The reader's own message is dropped: it is in French and may quote the file, which neither an
/// answer nor the log takes from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Over the size of a file, the number of its entries or what they decompress to.
    TooLarge,
    /// Written by a newer Khairan than this server reads: a higher version of the format or of the
    /// protection, or a kind of file not known yet, whatever else such a file holds.
    Newer,
    /// Protected by a password, which the server never takes (#11).
    Protected,
    /// It holds something a Khairan file does not: an entry its manifest does not list, or bytes that
    /// belong to no entry. It may be audio, which the server never takes (guarantee G1).
    Unexpected,
    /// A project whose template is confidential (guarantee G3).
    Confidential,
    /// A meeting whose title holds an excluded word of the team settings (guarantee G3). Which one, and
    /// which word, is not said.
    ExcludedTitle,
    /// A transcript, or what comes from one, in a file that says it has none (guarantee G4).
    TranscriptNotTicked,
    /// A transcript, or a file that says it has one, when the administrator forbids them (guarantee G4).
    TranscriptForbidden,
    /// A project file, or a file of another meeting than the one the request names.
    AnotherMeeting,
    /// It says it was written more than `CLOCK_AHEAD` after the server's clock.
    ClockAhead,
    /// Anything else: not a Khairan file, damaged, a field missing or over its limit.
    Invalid,
}

impl Refused {
    /// The word of the log and the metrics, finer than the contract's code.
    pub fn rule(self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::Newer => "newer_format",
            Self::Protected => "protected",
            Self::Unexpected => "unexpected_content",
            Self::Confidential => "confidential",
            Self::ExcludedTitle => "excluded_title",
            Self::TranscriptNotTicked => "transcript_not_ticked",
            Self::TranscriptForbidden => "transcript_forbidden",
            Self::AnotherMeeting => "another_meeting",
            Self::ClockAhead => "clock_ahead",
            Self::Invalid => "invalid",
        }
    }
}

/// What the company keeps out of its server, which [`read`] applies to a file.
///
/// Made from what the server loaded at start and from nothing else: a route cannot ask for a file
/// without the rules, nor write others of its own.
#[derive(Clone, Debug)]
pub struct UploadRules {
    transcripts_allowed: bool,
    /// `None` when the configuration names no file of team settings: no title is excluded then.
    team_settings: Option<Arc<TeamSettings>>,
}

impl From<&Info> for UploadRules {
    fn from(info: &Info) -> Self {
        Self { transcripts_allowed: info.policy.transcripts_allowed, team_settings: info.team_settings.clone() }
    }
}

/// The content of the `.khairan` file `bytes` (untrusted), once the file is known to hold nothing
/// else, every field the reader knows is checked, and the company's `rules` let it in.
///
/// It takes processor time and, for a large file, several times what the file decompresses to in
/// memory: an async caller runs it off the async threads and bounds how many run at once.
///
/// # Errors
///
/// [`Refused`], for a file that holds anything but its text, one the app's reader refuses, one
/// protected by a password, or one the rules keep out.
#[expect(clippy::disallowed_methods, reason = "the one place that reads a file, with the check around it")]
pub fn read(bytes: &[u8], rules: &UploadRules) -> Result<SharedFile, Refused> {
    // Without a password, a protected file is only told apart: no key is derived.
    let plain = khairan_format::unlock(bytes, None).map_err(|e| refused(&e))?;
    let held = entries(&plain).map_err(|why| match why {
        Refused::Unexpected if is_newer(&plain) => Refused::Newer,
        why => why,
    })?;
    let file = khairan_format::read(&plain).map_err(|e| refused(&e))?;
    // Only the manifest, now read, says which entries are expected.
    let listed: HashSet<_> = file.manifest.meetings.iter().cloned().collect();
    if held.project != file.project.is_some() || held.meetings != listed {
        return Err(Refused::Unexpected);
    }
    allowed(&file, rules)?;
    Ok(file)
}

/// What a request says of the meeting file it sends.
#[derive(Clone, Copy, Debug)]
pub struct Asked {
    /// Of the meeting it shares, or of the entry it replaces.
    pub share_id: Id,
    pub now: Time,
    /// What the company takes at most, which the file must fit in once written again too.
    pub most_bytes: usize,
}

/// The one way from the bytes of an upload to what the store takes: a file of the one meeting the
/// request names, read by [`read`] with the company's `rules`, and dated by a clock that is right.
///
/// **The bytes received are not kept.** The file is written again from what was read, so that it holds
/// nothing the reader passed over, and the same content always gives the same bytes. What was written is
/// read again with the same rules: what is stored is what was checked.
///
/// # Errors
///
/// As [`read`], and for a file that is not what the request `asked` for.
#[expect(clippy::disallowed_methods, reason = "the one place that says a file is checked, once it is")]
pub fn check_meeting(bytes: Vec<u8>, rules: &UploadRules, asked: &Asked) -> Result<CheckedMeeting, Refused> {
    if bytes.len() > asked.most_bytes {
        return Err(Refused::TooLarge);
    }
    let file = match read(&bytes, rules) {
        // The app's reader takes a file dated a day ahead for one that is not valid. To who shares it, it is
        // the clock of their computer: unless the file is not valid either once that is put right.
        Err(Refused::Invalid) => {
            let on_time = on_time(&bytes, asked.now).ok_or(Refused::Invalid)?;
            drop(bytes);
            facts(&read(&on_time, rules)?, asked)?;
            return Err(Refused::ClockAhead);
        }
        file => file?,
    };
    facts(&file, asked)?;
    // One copy at a time: together they are what an upload costs in memory.
    drop(bytes);
    let meetings = file.meetings.into_iter().map(Ok::<_, Error>);
    let bytes = write_each(&file.manifest, None, meetings, asked.most_bytes).map_err(|e| refused(&e))?;
    let facts = facts(&read(&bytes, rules)?, asked)?;
    Ok(CheckedMeeting::new(facts, bytes))
}

/// What the store keeps beside the file, once it is known to be the one the request is about.
fn facts(file: &SharedFile, asked: &Asked) -> Result<MeetingFacts, Refused> {
    let (true, None, [meeting]) = (file.manifest.kind == KIND_MEETING, &file.project, &file.meetings[..]) else {
        return Err(Refused::AnotherMeeting);
    };
    if Id::parse(&meeting.share_id) != Some(asked.share_id) {
        return Err(Refused::AnotherMeeting);
    }
    let time = |text: &str| Time::from_rfc3339(text).ok_or(Refused::Invalid);
    let exported_at = time(&file.manifest.exported_at)?;
    if exported_at > asked.now.plus(CLOCK_AHEAD) {
        return Err(Refused::ClockAhead);
    }
    Ok(MeetingFacts {
        share_id: asked.share_id,
        exported_at,
        transcript: file.manifest.transcript,
        started_at: Some(time(&meeting.started_at)?),
        ended_at: meeting.ended_at.as_deref().map(time).transpose()?,
    })
}

/// The meeting file `bytes` with the dates that the clock of the computer gave it put at `now`, for one that
/// says it was written later than a file may; `None` for any other. They are the two that the app's reader
/// holds to a clock: the file's own, and when an action was checked. All the rest is as it was, what makes
/// it refused included, and [`read`] then says whether anything does.
#[expect(clippy::disallowed_methods, reason = "the file is refused already: this only says why")]
fn on_time(bytes: &[u8], now: Time) -> Option<Vec<u8>> {
    let latest = now.plus(CLOCK_AHEAD);
    let late = |date: &str| Time::from_rfc3339(date).is_some_and(|date| date > latest);
    let mut zip = ZipArchive::new(Cursor::new(bytes)).ok()?;
    let content = |zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str| {
        let mut content = Vec::new();
        zip.by_name(name).ok()?.take(MAX_UNZIPPED_BYTES).read_to_end(&mut content).ok()?;
        Some(content)
    };
    let mut manifest: Manifest = serde_json::from_slice(&content(&mut zip, MANIFEST)?).ok()?;
    let [listed] = &manifest.meetings[..] else { return None };
    if !late(&manifest.exported_at) {
        return None;
    }
    // The reader takes a UUID in any of its forms, and looks for the entry by the usual one.
    let digits = |id: &str| id.to_ascii_lowercase().trim_start_matches("urn:uuid:").replace(['-', '{', '}'], "");
    let listed = digits(listed);
    let name = (0..zip.len()).find_map(|index| {
        let entry = zip.by_index_raw(index).ok()?;
        let name = str::from_utf8(entry.name_raw()).ok()?;
        let id = name.strip_prefix("meetings/")?.strip_suffix(".json")?;
        (digits(id) == listed).then(|| name.to_owned())
    })?;
    let mut meeting: SharedMeeting = serde_json::from_slice(&content(&mut zip, &name)?).ok()?;
    manifest.exported_at = now.rfc3339();
    for check in meeting.actions.iter_mut().filter_map(|action| action.check.as_mut()).filter(|check| late(&check.checked_at)) {
        check.checked_at = now.rfc3339();
    }
    let mut again = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).ok()?;
        let (is_manifest, is_meeting) = (entry.name_raw() == MANIFEST.as_bytes(), entry.name_raw() == name.as_bytes());
        if !is_manifest && !is_meeting {
            again.raw_copy_file(entry).ok()?;
            continue;
        }
        drop(entry);
        again.start_file(if is_manifest { MANIFEST } else { &name }, options).ok()?;
        // Straight into the archive: a meeting may be 128 MB, and is in memory once already.
        let mut to = BufWriter::new(&mut again);
        if is_manifest { serde_json::to_writer(&mut to, &manifest) } else { serde_json::to_writer(&mut to, &meeting) }.ok()?;
        to.flush().ok()?;
    }
    Some(again.finish().ok()?.into_inner())
}

/// Whether a file whose layout is not the one of today says it comes from a newer Khairan, which may
/// well write another: the person is told to have the server updated, and not that the file is damaged.
/// It is refused either way.
///
/// Only its manifest is looked at, alone, by the app's reader: nothing else of the file is decompressed.
#[expect(clippy::disallowed_methods, reason = "the file is refused already: this only says why")]
fn is_newer(bytes: &[u8]) -> bool {
    let manifest = || {
        let mut zip = ZipArchive::new(Cursor::new(bytes)).ok()?;
        let index = zip.index_for_name(MANIFEST)?;
        let mut alone = ZipWriter::new(Cursor::new(Vec::new()));
        alone.raw_copy_file(zip.by_index_raw(index).ok()?).ok()?;
        Some(alone.finish().ok()?.into_inner())
    };
    manifest().is_some_and(|alone| khairan_format::read(&alone).is_err_and(|e| e.kind() == ErrorKind::Unsupported))
}

/// The company's rules, for the whole file: one meeting they keep out refuses it.
fn allowed(file: &SharedFile, rules: &UploadRules) -> Result<(), Refused> {
    if file.project.as_ref().is_some_and(|project| project.template.confidential) {
        return Err(Refused::Confidential);
    }
    if rules.team_settings.as_ref().is_some_and(|team| file.meetings.iter().any(|meeting| team.exclude(&meeting.title))) {
        return Err(Refused::ExcludedTitle);
    }
    let (ticked, held) = (file.manifest.transcript, file.meetings.iter().any(holds_transcript));
    if !rules.transcripts_allowed && (ticked || held) {
        return Err(Refused::TranscriptForbidden);
    }
    if held && !ticked {
        return Err(Refused::TranscriptNotTicked);
    }
    Ok(())
}

/// The meeting holds something that comes from its transcript: the sentences, the notes and chapters
/// placed in them, the names of their speakers. The app sends none of it unless the transcript is ticked.
///
/// Every field is named: one the format gains does not compile until it is put on one side or the other.
fn holds_transcript(meeting: &SharedMeeting) -> bool {
    let SharedMeeting {
        segments,
        notes,
        chapters,
        speakers,
        // What the app sends of every meeting. A decision, an action, the evidence of its check or a note
        // on a link may quote what was said: they belong to the summary, and nothing tells them apart.
        share_id: _,
        title: _,
        started_at: _,
        ended_at: _,
        call_app: _,
        summary: _,
        refs: _,
        decisions: _,
        actions: _,
        participants: _,
        tags: _,
    } = meeting;
    !(segments.is_empty() && notes.is_empty() && chapters.is_empty() && speakers.is_empty())
}

/// The entries of a file beside its manifest.
struct Entries {
    project: bool,
    /// The `<share_id>` of each `meetings/<share_id>.json`, whatever is written there.
    meetings: HashSet<String>,
}

/// What the archive `bytes` holds, refused if any of it cannot be part of a Khairan file. Nothing is
/// decompressed. The archive is opened as the reader opens it, by the same code: what one finds under
/// a name, the other does too.
#[expect(clippy::disallowed_methods, reason = "the check itself")]
fn entries(bytes: &[u8]) -> Result<Entries, Refused> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Refused::TooLarge);
    }
    let zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_not_an_archive| Refused::Invalid)?;
    if zip.len() > MAX_ENTRIES {
        return Err(Refused::TooLarge);
    }
    nothing_outside_entries(bytes, &zip).ok_or(Refused::Unexpected)?;
    let mut held = Entries { project: false, meetings: HashSet::new() };
    for name in zip.file_names_raw() {
        match name {
            name if name == MANIFEST.as_bytes() => {}
            b"project.json" => held.project = true,
            _ => {
                let id = name.strip_prefix(b"meetings/").and_then(|rest| rest.strip_suffix(b".json"));
                let id = id.and_then(|id| std::str::from_utf8(id).ok()).ok_or(Refused::Unexpected)?;
                held.meetings.insert(id.to_owned());
            }
        }
    }
    Ok(held)
}

/// `Some` when every byte of the file is where the app's writer puts one: the entries one after the
/// other from the first byte, then the directory, then the end record, which ends the file. No
/// comment, no extra field, and before each entry the same header as in the directory.
///
/// So nothing is before, between or after the entries, and a name given twice shows: the reader keeps
/// its last entry only, and the others leave a gap.
fn nothing_outside_entries(bytes: &[u8], zip: &ZipArchive<Cursor<&[u8]>>) -> Option<()> {
    let at = |start: u64, len: usize| {
        let start = usize::try_from(start).ok()?;
        bytes.get(start..start.checked_add(len)?)
    };
    let directory = zip.central_directory_start();
    let (mut next, mut next_listed) = (0, directory);
    for index in 0..zip.len() {
        let entry = zip.by_index_data(index).ok()?;
        let name = entry.name_raw();
        let (header, listed) = (at(next, 30)?, at(next_listed, 46)?);
        let in_place = entry.header_start() == next && entry.central_header_start() == next_listed;
        // From the version to the length of the name, both are written the same way.
        let same = header.starts_with(b"PK\x03\x04") && header[4..28] == listed[6..30] && at(next + 30, name.len())? == name;
        // Extra field of the one, then of the other, comment, disk number, internal attributes.
        let bare = header[28..30] == [0; 2] && listed[30..38] == [0; 8];
        (in_place && same && bare).then_some(())?;
        let name = u64::try_from(name.len()).ok()?;
        next = (next + 30 + name).checked_add(entry.compressed_size())?;
        next_listed += 46 + name;
    }
    let count = u16::try_from(zip.len()).ok()?.to_le_bytes();
    let size = u32::try_from(next_listed - directory).ok()?.to_le_bytes();
    let start = u32::try_from(directory).ok()?.to_le_bytes();
    let end = [&b"PK\x05\x06\0\0\0\0"[..], &count, &count, &size, &start, &[0; 2]].concat();
    (next == directory && bytes.get(usize::try_from(next_listed).ok()?..)? == end).then_some(())
}

fn refused(error: &Error) -> Refused {
    match error.kind() {
        ErrorKind::TooLarge => Refused::TooLarge,
        ErrorKind::Unsupported => Refused::Newer,
        ErrorKind::PasswordRequired | ErrorKind::WrongPassword => Refused::Protected,
        // `Other` is about a disk, and nothing here reads one: the bytes are at fault.
        _ => Refused::Invalid,
    }
}
