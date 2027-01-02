//! Files made from the bytes of the fuzzer, of an invented world.

use std::sync::LazyLock;

use khairan_format::limits::{MAX_FILE_BYTES, MAX_ITEM_TEXT, MAX_NAME, MAX_PEOPLE, MAX_TITLE};
use khairan_format::{FORMAT, KIND_MEETING, KIND_PROJECT, VERSION};
use khairan_server::khairan_file::Refused;
use libfuzzer_sys::arbitrary::{Result, Unstructured};
use serde_json::{Value, json};

use crate::layout::{Archive, Entry};
use crate::{BETWEEN, COMPANIES, id};

fn entry_name(id: &str) -> String {
    format!("meetings/{id}.json")
}

fn bare(n: usize) -> Value {
    json!({ "share_id": id(n), "title": "Invented review", "started_at": "2026-01-02T09:00:00Z" })
}

fn manifest(kind: &str, meetings: &[String]) -> Value {
    json!({ "format": FORMAT, "version": VERSION, "kind": kind, "exported_at": "2026-01-02T10:00:00Z", "meetings": meetings })
}

/// Once in so many times, and never once the fuzzer has no more bytes to give: what follows is then ordinary.
fn rarely(u: &mut Unstructured<'_>, times: u32) -> Result<bool> {
    Ok(u.int_in_range(1..=times)? == times)
}

/// Few bytes, most of the time: those of `arbitrary` are half of what is left each time, and after a few texts nothing
/// more would change.
fn some_bytes<'a>(u: &mut Unstructured<'a>) -> Result<&'a [u8]> {
    let most = if rarely(u, 16)? { 200 } else { 12 };
    let count = u.int_in_range(0..=most)?.min(u.len());
    u.bytes(count)
}

fn some_text(u: &mut Unstructured<'_>) -> Result<String> {
    Ok(String::from_utf8_lossy(some_bytes(u)?).into_owned())
}

// An archive that is wrong, around a content that is right.

/// What a file may hide: the start of a sound, for who reads a file that was found.
const SOUND: &[u8] = b"OggS\0\x02 invented sound";

/// Far more than is decompressed of a whole file, in few bytes: read whole, it would ask for more memory at once than
/// `scripts/fuzz.sh` lets a target take.
static BOMB: LazyLock<Entry> = LazyLock::new(|| Entry::spaces(300));

pub(crate) fn prepare() {
    LazyLock::force(&BOMB);
}

pub(crate) fn archive(data: &[u8]) -> Vec<u8> {
    put_together(&mut Unstructured::new(data)).unwrap_or_default()
}

fn put_together(u: &mut Unstructured<'_>) -> Result<Vec<u8>> {
    let project = u.arbitrary()?;
    let listed: Vec<_> = (1..=if project { u.int_in_range(0..=3)? } else { 1 }).collect();
    let ids: Vec<_> = listed.iter().copied().map(id).collect();
    let mut first = manifest(if project { KIND_PROJECT } else { KIND_MEETING }, &ids);
    if rarely(u, 4)? {
        // A clock that is ahead has the file read once more, by other code.
        first["exported_at"] = "2099-01-02T10:00:00Z".into();
    }
    let mut contents = vec![("manifest.json".to_owned(), first)];
    if project {
        contents.push(("project.json".into(), json!({ "share_id": id(900), "template": { "name": "Kite" } })));
    }
    contents.extend(listed.iter().map(|n| (entry_name(&id(*n)), bare(*n))));
    let contents: Vec<_> = contents.into_iter().map(|(name, content)| (name.into_bytes(), content.to_string().into_bytes())).collect();
    let mut file = Archive { entries: contents.iter().map(|(name, content)| Entry::of(name, content)).collect(), ..Archive::default() };

    for _ in 0..u.int_in_range(0..=3)? {
        change(u, &mut file, &contents)?;
    }
    let mut bytes = file.bytes();
    for _ in 0..u.int_in_range(0..=3)? {
        let at = u.choose_index(bytes.len())?;
        bytes[at] = u.arbitrary()?;
    }
    if rarely(u, 16)? {
        bytes.truncate(u.choose_index(bytes.len())?);
    }
    Ok(bytes)
}

fn hidden(u: &mut Unstructured<'_>) -> Result<Vec<u8>> {
    Ok(match u.int_in_range(0..=3)? {
        0 => vec![0],
        1 => SOUND.to_vec(),
        // An extra field that nobody defined: its id, its length, its content.
        2 => [&[0xfe, 0xca, 23, 0][..], SOUND].concat(),
        _ => some_bytes(u)?.to_vec(),
    })
}

fn name(u: &mut Unstructured<'_>) -> Result<Vec<u8>> {
    let known = ["recording.ogg", "manifest.json", "project.json", "Manifest.json", "./manifest.json", "meetings/", "manifest.json\0"];
    Ok(match u.int_in_range(0..=2)? {
        0 => u.choose(&known)?.as_bytes().to_vec(),
        1 => entry_name(&id(u.int_in_range(0..=4)?)).into_bytes(),
        _ => some_bytes(u)?.to_vec(),
    })
}

fn change(u: &mut Unstructured<'_>, file: &mut Archive, contents: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
    if file.entries.is_empty() {
        return Ok(());
    }
    let at = u.choose_index(file.entries.len())?;
    match u.int_in_range(0..=19)? {
        0 => file.before = hidden(u)?,
        1 => file.before_end = hidden(u)?,
        2 => file.comment = hidden(u)?,
        3 => file.after = hidden(u)?,
        4 => file.entries[at].after = hidden(u)?,
        5 => file.entries[at].extra = hidden(u)?,
        6 => file.entries[at].local_extra = hidden(u)?,
        7 => file.entries[at].comment = hidden(u)?,
        8 => file.entries[at].data.extend(hidden(u)?),
        9 => {
            let mut more = Entry::of(&name(u)?, &hidden(u)?);
            if u.arbitrary()? {
                more.local_name = name(u)?;
            }
            file.entries.insert(at, more);
        }
        10 => {
            let other = name(u)?;
            file.entries[at].local_name.clone_from(&other);
            file.entries[at].name = other;
        }
        11 => file.entries[at].local_name = name(u)?,
        12 => file.entries[at].local[u.int_in_range(0..=29)?] = u.arbitrary()?,
        13 => file.entries[at].central[u.int_in_range(0..=45)?] = u.arbitrary()?,
        14 => {
            let again = file.entries[at].clone();
            file.entries.push(again);
        }
        15 => {
            let other = u.choose_index(file.entries.len())?;
            file.entries.swap(at, other);
        }
        16 => drop(file.entries.remove(at)),
        17 => {
            // The same content, not compressed, and maybe more behind it.
            let entry = &mut file.entries[at];
            if let Some((_, content)) = contents.iter().find(|(name, _)| *name == entry.name) {
                entry.store(&if u.arbitrary()? { [content, &hidden(u)?[..]].concat() } else { content.clone() });
            }
        }
        18 => {
            let size = u32::from(u.arbitrary::<u16>()?).to_le_bytes();
            file.entries[at].local[22..26].copy_from_slice(&size);
            file.entries[at].central[24..28].copy_from_slice(&size);
        }
        // Rare: one such file takes the time of hundreds of others.
        19 if rarely(u, 8)? => {
            let bomb = &*BOMB;
            let entry = &mut file.entries[at];
            entry.data.clone_from(&bomb.data);
            // From the checksum to the full size: what it says of itself is true, or that of the entry it replaces.
            if u.arbitrary()? {
                entry.local[14..26].copy_from_slice(&bomb.local[14..26]);
                entry.central[16..28].copy_from_slice(&bomb.central[16..28]);
            }
        }
        _ => {}
    }
    Ok(())
}

// An archive that is right, around texts that may be anything.

pub(crate) fn from_texts(data: &[u8]) -> Vec<u8> {
    let (mut texts, mut rest) = (vec![], data);
    while let Some(at) = rest.windows(BETWEEN.len()).position(|bytes| bytes == BETWEEN) {
        texts.push(&rest[..at]);
        rest = &rest[at + BETWEEN.len()..];
    }
    texts.push(rest);
    // Entries are named after what the manifest says, so that one thing changed in it is one thing wrong.
    let manifest: Value = serde_json::from_slice(texts[0]).unwrap_or_default();
    let mut names = vec!["manifest.json".to_owned()];
    names.extend((manifest["kind"] == KIND_PROJECT).then(|| "project.json".to_owned()));
    let listed = manifest["meetings"].as_array().into_iter().flatten().filter_map(Value::as_str);
    names.extend(listed.map(|id| entry_name(&usual(id))));
    let others = (1..).map(|n| entry_name(&id(n)));
    let named = names.into_iter().chain(others).zip(texts);
    Archive { entries: named.map(|(name, text)| Entry::of(name.as_bytes(), text)).collect(), ..Archive::default() }.bytes()
}

/// A UUID in its usual form, from any the reader takes.
fn usual(id: &str) -> String {
    let digits = id.trim_start_matches("urn:uuid:").replace(['-', '{', '}'], "").to_lowercase();
    if digits.len() != 32 || !digits.is_ascii() {
        return id.to_owned();
    }
    [&digits[..8], &digits[8..12], &digits[12..16], &digits[16..20], &digits[20..]].join("-")
}

// A content that is right, or wrong in a way that is known.

/// A file, where it is sent, and what is wrong with it.
pub(crate) struct Made {
    pub(crate) bytes: Vec<u8>,
    /// In [`COMPANIES`].
    pub(crate) company: usize,
    pub(crate) meeting: bool,
    /// The meeting that the request names.
    pub(crate) asked: String,
    pub(crate) most_bytes: usize,
    pub(crate) wrong: Vec<Refused>,
}

pub(crate) fn content(data: &[u8]) -> Result<Made> {
    let u = &mut Unstructured::new(data);
    let company = u.choose_index(COMPANIES.len())?;
    let rules = &COMPANIES[company];
    let meeting = u.arbitrary()?;
    // A limit that is about the size of the file: what is written again may be over it, when what was sent is not.
    let limit = rarely(u, 8)?.then(|| u.int_in_range(0..=200)).transpose()?;
    let mut made = Made { bytes: vec![], company, meeting, asked: id(1), most_bytes: MAX_FILE_BYTES, wrong: vec![] };

    // What decides of the answer is chosen first: the fuzzer likes short inputs, and the texts use up what there is.
    let ahead = rarely(u, 8)?;
    // Ticked when it should be, most of the time.
    let otherwise = if rarely(u, 4)? { Some(u.arbitrary()?) } else { None };
    let wrong_as_a_whole = rarely(u, 4)?.then(|| u.int_in_range(0..=6)).transpose()?;
    if ahead {
        made.wrong.push(Refused::ClockAhead);
    }
    let count = if meeting { 1 } else { u.int_in_range(0..=4)? };
    let (mut meetings, mut held) = (vec![], false);
    for n in 1..=count {
        let (content, transcript) = one_meeting(u, n, ahead, rules.excludes, &mut made.wrong)?;
        held |= transcript;
        meetings.push((entry_name(&id(n)), content));
    }
    let ticked = otherwise.unwrap_or(held);
    if !rules.transcripts && (ticked || held) {
        made.wrong.push(Refused::TranscriptForbidden);
    } else if held && !ticked {
        made.wrong.push(Refused::TranscriptNotTicked);
    }

    let mut listed = (1..=count).map(|n| any_form(u, &id(n))).collect::<Result<Vec<_>>>()?;
    let mut manifest = manifest(if meeting { KIND_MEETING } else { KIND_PROJECT }, &[]);
    manifest["transcript"] = ticked.into();
    manifest["app_version"] = "2.1.1".into();
    manifest["sender"] = optional(u)?;
    let dates = if ahead {
        ["2026-02-01T12:05:00.001Z", "2026-02-01T13:06:00+01:00", "2099-01-02T10:00:00Z", "9999-12-01T00:00:00Z"]
    } else {
        ["2026-01-02T10:00:00Z", "2026-02-01T12:05:00Z", "2026-02-01T13:05:00+01:00", "1999-12-31T23:59:59.123456789Z"]
    };
    manifest["exported_at"] = (*u.choose(&dates)?).into();

    let mut entries = vec![];
    if !meeting {
        entries.push(("project.json".to_owned(), project(u, &mut made.wrong)?));
    }
    entries.append(&mut meetings);
    if let Some(which) = wrong_as_a_whole {
        wrong_file(which, &mut made, &mut manifest, &mut listed, &mut entries);
    }
    manifest["meetings"] = listed.into();
    unknown(u, &mut manifest)?;
    let mut text = manifest.to_string();
    if meeting && !ahead && rarely(u, 8)? {
        // Of a field given twice, the app's reader keeps the last, and such a meeting file is taken. The route of a project
        // is stricter: it reads the manifest itself too, and refuses the file as `invalid`. So does the second look at a
        // file whose clock is ahead. Here, only what is taken.
        text = text.replacen('{', "{\"transcript\":false,\"sender\":\"hidden\",", 1);
    }
    let first = Entry::of(b"manifest.json", text.as_bytes());
    let others = entries.iter().map(|(name, content)| Entry::of(name.as_bytes(), content.to_string().as_bytes()));
    made.bytes = Archive { entries: std::iter::once(first).chain(others).collect(), ..Archive::default() }.bytes();
    made.most_bytes = limit.map_or(MAX_FILE_BYTES, |more| made.bytes.len() - 20 + more);
    Ok(made)
}

/// One thing wrong with the file as a whole.
fn wrong_file(which: u8, made: &mut Made, manifest: &mut Value, listed: &mut Vec<String>, entries: &mut Vec<(String, Value)>) {
    made.wrong.push(match which {
        0 => {
            entries.push((entry_name(&id(9)), bare(9)));
            Refused::Unexpected
        }
        1 => {
            entries.push(("recording.ogg".into(), "invented sound".into()));
            Refused::Unexpected
        }
        2 if made.meeting => {
            entries.push(("project.json".into(), json!({ "share_id": id(900), "template": { "name": "Kite" } })));
            Refused::Unexpected
        }
        3 if made.meeting => {
            made.asked = id(2);
            Refused::AnotherMeeting
        }
        2 | 3 => {
            listed.push(id(1));
            listed.push(id(1));
            Refused::Invalid
        }
        4 => {
            manifest["version"] = (VERSION + 1).into();
            Refused::Newer
        }
        5 => {
            manifest["kind"] = "workspace".into();
            Refused::Newer
        }
        _ => {
            listed.push(id(8));
            Refused::Invalid
        }
    });
}

fn project(u: &mut Unstructured<'_>, wrong: &mut Vec<Refused>) -> Result<Value> {
    let confidential = rarely(u, 8)?;
    if confidential {
        wrong.push(Refused::Confidential);
    }
    let mut template = json!({
        "name": line(u, 120)?,
        "context": block(u)?,
        "template": optional(u)?,
        "language": optional(u)?,
        "correlation": optional(u)?,
        "confidential": confidential,
        "retention_days": u.arbitrary::<Option<i64>>()?,
    });
    if u.arbitrary()? {
        template["agent"] = json!({ "search": { "agent": optional_text(u)? }, "quick": { "model": optional_text(u)?, "effort": "low" } });
    }
    unknown(u, &mut template)?;
    let mut project = json!({ "share_id": any_form(u, &id(900))?, "template": template });
    unknown(u, &mut project)?;
    Ok(project)
}

/// A meeting, and whether it holds something of its transcript.
fn one_meeting(u: &mut Unstructured<'_>, n: usize, ahead: bool, excludes: bool, wrong: &mut Vec<Refused>) -> Result<(Value, bool)> {
    let mut meeting = bare(n);
    meeting["share_id"] = any_form(u, &id(n))?.into();
    let excluded = rarely(u, 8)?;
    meeting["title"] = title(u, excluded)?.into();
    if excluded && excludes {
        wrong.push(Refused::ExcludedTitle);
    }
    let mut held = false;
    if u.arbitrary()? {
        // Each part with the others or without: any of them is the transcript.
        if u.arbitrary()? {
            meeting["segments"] = list(u, |u| {
                let from = seconds(u)?;
                let (until, speaker) = (from + seconds(u)?, optional_text(u)?);
                Ok(json!({ "ts": "2026-01-02T09:00:05Z", "t0": from, "t1": until, "speaker": speaker, "text": block(u)? }))
            })?;
            let count = meeting["segments"].as_array().map_or(0, Vec::len);
            if count > 0 && u.arbitrary()? {
                meeting["chapters"] = list(u, |u| Ok(json!({ "segment": u.choose_index(count)?, "title": line(u, 120)? })))?;
            }
        }
        if u.arbitrary()? {
            meeting["notes"] = list(u, |u| {
                let kind = u.choose(&["text", "mark", "other"])?;
                Ok(json!({ "ts": "2026-01-02T09:00:06Z", "at_s": seconds(u)?, "kind": kind, "text": block(u)? }))
            })?;
        }
        if u.arbitrary()? {
            meeting["speakers"] = list(u, |u| Ok(json!({ "label": line(u, MAX_NAME)?, "display_name": line(u, MAX_NAME)? })))?;
        }
        held = ["segments", "notes", "speakers"].iter().any(|field| meeting[field].as_array().is_some_and(|list| !list.is_empty()));
    }
    let wrong_field = rarely(u, 16)?.then(|| u.int_in_range(0..=7)).transpose()?;
    meeting["started_at"] = (*u.choose(&["2026-01-02T09:00:00Z", "2026-01-02T10:00:00.5+01:00", "2026-01-02t09:00:00z"])?).into();
    if u.arbitrary()? {
        meeting["ended_at"] = (*u.choose(&["2026-01-02T09:30:00Z", "2026-01-02T10:00:00.9999999+01:00"])?).into();
    }
    meeting["call_app"] = optional(u)?;
    if u.arbitrary()? {
        meeting["summary"] = json!({ "markdown": block(u)?, "provider": optional(u)?, "model": optional(u)? });
    }
    meeting["decisions"] = list(u, |u| Ok(json!({ "text": line(u, MAX_ITEM_TEXT)? })))?;
    meeting["participants"] = list(u, |u| Ok(json!({ "name": line(u, MAX_NAME)? })))?;
    meeting["tags"] = list(u, |u| Ok(some_text(u)?.into()))?;
    meeting["refs"] = list(u, |u| {
        Ok(json!({ "kind": optional(u)?, "ref": optional(u)?, "title": optional(u)?, "url": "https://tracker.example/KITE-1",
            "verified": u.arbitrary::<bool>()?, "note": optional(u)? }))
    })?;
    // Checked at a time that the clock of the same computer gave, as far ahead as it is.
    let checked_at = if ahead { "2098-01-02T10:00:00Z" } else { "2026-01-02T09:45:00Z" };
    meeting["actions"] = list(u, |u| {
        let check =
            json!({ "status": "done", "evidence": optional(u)?, "url": "https://tracker.example/KITE-1", "checked_at": checked_at });
        let check = if u.arbitrary()? { check } else { Value::Null };
        Ok(
            json!({ "owner": optional(u)?, "text": line(u, MAX_ITEM_TEXT)?, "due": optional(u)?, "status": optional_text(u)?, "check": check }),
        )
    })?;

    if let Some(which) = wrong_field {
        wrong_meeting(which, &mut meeting);
        wrong.push(Refused::Invalid);
    }
    unknown(u, &mut meeting)?;
    Ok((meeting, held))
}

/// One field that is not valid, outside what comes from the transcript.
fn wrong_meeting(which: u8, meeting: &mut Value) {
    match which {
        0 => meeting["title"] = "é".repeat(MAX_TITLE + 1).into(),
        1 => meeting["call_app"] = "é".repeat(MAX_NAME + 1).into(),
        2 => meeting["participants"] = vec![json!({ "name": "Ada Example" }); MAX_PEOPLE + 1].into(),
        3 => meeting["ended_at"] = "2026-01-02T08:59:59Z".into(),
        4 => meeting["refs"] = json!([{ "url": "http://tracker.example/KITE-1" }]),
        5 => meeting["started_at"] = "2026-01-02".into(),
        6 => {
            meeting["actions"] =
                json!([{ "text": "Order the string", "check": { "status": "lost", "checked_at": "2026-01-02T09:45:00Z" } }]);
        }
        _ => meeting["title"] = Value::Null,
    }
}

/// Fields that the format does not have, as a newer app, or somebody who hides something, would add.
fn unknown(u: &mut Unstructured<'_>, object: &mut Value) -> Result<()> {
    if rarely(u, 8)? {
        object["aside"] = "said between us".into();
        object["recording"] = json!([79, 103, 103, 83]);
    }
    Ok(())
}

/// A few, or many.
fn list(u: &mut Unstructured<'_>, mut one: impl FnMut(&mut Unstructured<'_>) -> Result<Value>) -> Result<Value> {
    if rarely(u, 1_000)? {
        let same = one(u)?;
        return Ok(vec![same; 500].into());
    }
    (0..u.int_in_range(0..=2)?).map(|_| one(u)).collect()
}

/// A title that holds an excluded word when it is asked for, and none otherwise.
fn title(u: &mut Unstructured<'_>, excluded: bool) -> Result<String> {
    let pieces = ["kite", "Ñ", " ", "\u{1}", "\u{2028}", "-", "7", "風", "\"", "\\", ",\"title\":", "œ", "e\u{301}"];
    let some = |u: &mut Unstructured<'_>| (0..u.int_in_range(0..=4)?).map(|_| u.choose(&pieces).copied()).collect::<Result<String>>();
    let (before, after) = (some(u)?, some(u)?);
    let words = ["zephyr", "ZEPHYR", "Zéphyr", "remuneration", "RÉMUNÉRATION", "Re\u{301}mune\u{301}ration"];
    Ok(if excluded { format!("{before}{}{after}", u.choose(&words)?) } else { before + &after })
}

/// A text of one line that is not empty: any characters, or as many as there may be.
fn line(u: &mut Unstructured<'_>, most: usize) -> Result<String> {
    if rarely(u, 16)? {
        return Ok("é".repeat(most));
    }
    Ok(std::iter::once('a').chain(some_text(u)?.chars()).take(most.min(100)).collect())
}

/// A text of several lines, which is not empty either.
fn block(u: &mut Unstructured<'_>) -> Result<String> {
    Ok(format!("b{}", some_text(u)?))
}

fn optional_text(u: &mut Unstructured<'_>) -> Result<String> {
    Ok(some_text(u)?.chars().take(MAX_NAME).collect())
}

fn optional(u: &mut Unstructured<'_>) -> Result<Value> {
    Ok(if u.arbitrary()? { optional_text(u)?.into() } else { Value::Null })
}

fn seconds(u: &mut Unstructured<'_>) -> Result<f64> {
    Ok(if rarely(u, 4)? { f64::from(u.arbitrary::<u32>()?) / 1e3 } else { f64::from(u.arbitrary::<u16>()?) / 8.0 })
}

/// An id in one of the forms that the reader takes.
fn any_form(u: &mut Unstructured<'_>, id: &str) -> Result<String> {
    Ok(match u.int_in_range(0..=7)? {
        0 => id.to_uppercase(),
        1 => format!("urn:uuid:{id}"),
        2 => format!("{{{id}}}"),
        3 => id.replace('-', ""),
        _ => id.to_owned(),
    })
}
