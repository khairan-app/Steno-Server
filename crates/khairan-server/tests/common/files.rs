//! `.khairan` files of an invented world: those the app writes, and those somebody forges.
#![cfg(test)]
#![allow(dead_code, reason = "each test binary uses a part of these files")]

use std::io::{Cursor, Write};

use khairan_format::{
    FORMAT, KIND_MEETING, KIND_PROJECT, Manifest, NOTE_MARK, ProjectTemplate, SharedAction, SharedChapter, SharedCheck, SharedDecision,
    SharedMeeting, SharedNote, SharedParticipant, SharedProject, SharedRef, SharedSegment, SharedSpeaker, SharedSummary, VERSION, write,
};
use khairan_server_store::Time;
use serde_json::json;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

pub(crate) fn id(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

pub(crate) fn manifest(kind: &str, meetings: Vec<String>) -> Manifest {
    Manifest {
        format: FORMAT.into(),
        version: VERSION,
        kind: kind.into(),
        exported_at: "2026-01-02T10:00:00Z".into(),
        app_version: "2.1.1".into(),
        sender: Some("Ada Example".into()),
        transcript: false,
        meetings,
    }
}

/// With its transcript.
pub(crate) fn ticked(manifest: Manifest) -> Manifest {
    Manifest { transcript: true, ..manifest }
}

pub(crate) fn bare(n: usize) -> SharedMeeting {
    SharedMeeting {
        share_id: id(n),
        title: "Invented review".into(),
        started_at: "2026-01-02T09:00:00Z".into(),
        ended_at: None,
        call_app: None,
        summary: None,
        refs: vec![],
        decisions: vec![],
        actions: vec![],
        speakers: vec![],
        participants: vec![],
        segments: vec![],
        notes: vec![],
        chapters: vec![],
        tags: vec![],
    }
}

/// This time of the 2nd of January 2026 for the first meeting, of the day before for the second, and so on: no two
/// took place at once.
fn day_of(n: usize, time: &str) -> String {
    let first = Time::from_rfc3339(&format!("2026-01-02T{time}Z")).unwrap().millis();
    Time::from_millis(first - (i64::try_from(n).unwrap() - 1) * 24 * 3_600_000).rfc3339()
}

/// A meeting with something in every field.
pub(crate) fn full(n: usize) -> SharedMeeting {
    SharedMeeting {
        started_at: day_of(n, "09:00:00"),
        ended_at: Some(day_of(n, "09:30:00")),
        call_app: Some("Example Call".into()),
        summary: Some(SharedSummary {
            markdown: "## Summary\n\nThe kite ships in spring.".into(),
            provider: Some("example".into()),
            model: Some("example-model".into()),
        }),
        refs: vec![SharedRef {
            kind: Some("ticket".into()),
            reference: Some("KITE-1".into()),
            title: Some("Kite string".into()),
            url: "https://tracker.example/KITE-1".into(),
            verified: true,
            note: Some("Found".into()),
        }],
        decisions: vec![SharedDecision { text: "Use a red kite".into() }],
        actions: vec![SharedAction {
            owner: Some("Ada Example".into()),
            text: "Order the string".into(),
            due: Some("next week".into()),
            status: "done".into(),
            check: Some(SharedCheck {
                status: "done".into(),
                evidence: Some("Delivered".into()),
                url: Some("https://tracker.example/KITE-1".into()),
                checked_at: "2026-01-02T09:45:00Z".into(),
            }),
        }],
        speakers: vec![SharedSpeaker { label: "S1".into(), display_name: "Ada Example".into() }],
        participants: vec![SharedParticipant { name: "Grace Example".into() }],
        segments: vec![SharedSegment {
            ts: day_of(n, "09:00:05"),
            t0: Some(5.0),
            t1: Some(7.5),
            speaker: "Ada Example".into(),
            text: "Shall we begin?".into(),
        }],
        notes: vec![SharedNote { ts: day_of(n, "09:00:06"), at_s: Some(6.0), kind: NOTE_MARK.into(), text: String::new() }],
        chapters: vec![SharedChapter { segment: 0, title: "Opening".into() }],
        tags: vec!["kite".into()],
        ..bare(n)
    }
}

pub(crate) fn meeting_file(meeting: SharedMeeting) -> Vec<u8> {
    let listed = manifest(KIND_MEETING, vec![meeting.share_id.clone()]);
    write(&Manifest { transcript: !meeting.segments.is_empty(), ..listed }, None, &[meeting]).unwrap()
}

pub(crate) fn project() -> SharedProject {
    SharedProject {
        share_id: id(900_000),
        template: ProjectTemplate {
            name: "Kite".into(),
            context: "An invented project.\nIt has two lines.".into(),
            template: None,
            language: Some("en".into()),
            correlation: None,
            confidential: false,
            retention_days: Some(30),
            agent: None,
        },
    }
}

/// A file of this project, with the transcripts of its meetings when one has any.
pub(crate) fn project_file(exported_at: &str, project: &SharedProject, meetings: &[SharedMeeting]) -> Vec<u8> {
    let listed = manifest(KIND_PROJECT, meetings.iter().map(|meeting| meeting.share_id.clone()).collect());
    let transcript = meetings.iter().any(|meeting| !meeting.segments.is_empty());
    write(&Manifest { transcript, exported_at: exported_at.to_owned(), ..listed }, Some(project), meetings).unwrap()
}

/// An entry as an archive writes it, twice: before its data, and in the directory at the end.
#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) local: [u8; 30],
    pub(crate) local_name: Vec<u8>,
    pub(crate) local_extra: Vec<u8>,
    pub(crate) data: Vec<u8>,
    /// Bytes after the data, which no entry owns.
    pub(crate) after: Vec<u8>,
    pub(crate) central: [u8; 46],
    pub(crate) name: Vec<u8>,
    pub(crate) extra: Vec<u8>,
    pub(crate) comment: Vec<u8>,
}

/// An archive taken apart, to be put back together with one thing changed.
#[derive(Clone)]
pub(crate) struct Archive {
    pub(crate) before: Vec<u8>,
    pub(crate) entries: Vec<Entry>,
    pub(crate) before_end: Vec<u8>,
    pub(crate) comment: Vec<u8>,
    pub(crate) after: Vec<u8>,
}

pub(crate) fn u16_at(bytes: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()))
}

pub(crate) fn u32_at(bytes: &[u8], at: usize) -> usize {
    usize::try_from(u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())).unwrap()
}

pub(crate) fn le16(n: usize) -> [u8; 2] {
    u16::try_from(n).unwrap().to_le_bytes()
}

pub(crate) fn le32(n: usize) -> [u8; 4] {
    u32::try_from(n).unwrap().to_le_bytes()
}

impl Archive {
    /// Takes apart what a zip writer made.
    pub(crate) fn of(bytes: &[u8]) -> Self {
        let end = bytes.len() - 22;
        let mut at = u32_at(bytes, end + 16);
        let mut entries = vec![];
        while at < end {
            let central: [u8; 46] = bytes[at..at + 46].try_into().unwrap();
            let name = bytes[at + 46..at + 46 + u16_at(&central, 28)].to_vec();
            at += 46 + name.len();
            let start = u32_at(&central, 42);
            let data = start + 30 + name.len();
            entries.push(Entry {
                local: bytes[start..start + 30].try_into().unwrap(),
                local_name: name.clone(),
                local_extra: vec![],
                data: bytes[data..data + u32_at(&central, 20)].to_vec(),
                after: vec![],
                central,
                name,
                extra: vec![],
                comment: vec![],
            });
        }
        Self { before: vec![], entries, before_end: vec![], comment: vec![], after: vec![] }
    }

    /// The bytes, every length and position right for what is there now.
    pub(crate) fn bytes(&self) -> Vec<u8> {
        let mut out = self.before.clone();
        let mut directory = vec![];
        for entry in &self.entries {
            let mut central = entry.central;
            central[20..24].copy_from_slice(&le32(entry.data.len()));
            central[28..30].copy_from_slice(&le16(entry.name.len()));
            central[30..32].copy_from_slice(&le16(entry.extra.len()));
            central[32..34].copy_from_slice(&le16(entry.comment.len()));
            central[42..46].copy_from_slice(&le32(out.len()));
            directory.extend([&central[..], &entry.name, &entry.extra, &entry.comment].concat());
            let mut local = entry.local;
            local[18..22].copy_from_slice(&le32(entry.data.len()));
            local[26..28].copy_from_slice(&le16(entry.local_name.len()));
            local[28..30].copy_from_slice(&le16(entry.local_extra.len()));
            out.extend([&local[..], &entry.local_name, &entry.local_extra, &entry.data, &entry.after].concat());
        }
        let start = out.len();
        out.extend(&directory);
        out.extend(&self.before_end);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend([le16(self.entries.len()), le16(self.entries.len())].concat());
        out.extend([le32(directory.len()), le32(start)].concat());
        out.extend(le16(self.comment.len()));
        out.extend([&self.comment[..], &self.after].concat());
        out
    }

    /// With one more entry.
    pub(crate) fn with(&self, name: &str, content: &[u8]) -> Self {
        let mut more = self.clone();
        more.entries.extend(Self::of(&zip_of(&[(name, content)])).entries);
        more
    }
}

/// An archive of `entries`, written as the app writes one.
pub(crate) fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    for (name, content) in entries {
        zip.start_file(*name, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

pub(crate) fn noise(len: u32) -> Vec<u8> {
    (0..len).map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes()[3]).collect()
}

/// Invented sound: what a player looks for first, then noise.
pub(crate) fn sound(header: &[u8]) -> Vec<u8> {
    [header, &noise(4096)].concat()
}

/// The files that hide sound where the reader passes over it: behind the compressed data of the meeting,
/// in a field it does not know, and in one the manifest gives twice.
pub(crate) fn hiding(meeting: SharedMeeting) -> [Vec<u8>; 3] {
    let clean = meeting_file(meeting.clone());
    let hidden = sound(b"OggS\0\x02");

    let mut behind = Archive::of(&clean);
    behind.entries[1].data.extend(&hidden);

    let name = format!("meetings/{}.json", meeting.share_id);
    let mut listed = manifest(KIND_MEETING, vec![meeting.share_id.clone()]);
    listed.transcript = !meeting.segments.is_empty();
    let mut content = serde_json::to_value(&meeting).unwrap();
    content["recording"] = serde_json::Value::from(hidden);
    let unknown =
        zip_of(&[("manifest.json", &serde_json::to_vec_pretty(&listed).unwrap()), (&name, &serde_json::to_vec(&content).unwrap())]);

    // The manifest alone goes through a reading that keeps the last of two fields of one name.
    let twice = serde_json::to_string(&listed).unwrap();
    let twice = zip_of(&[
        ("manifest.json", twice.replacen('{', &format!("{{\"sender\":\"{}\",", "b2dn".repeat(1024)), 1).as_bytes()),
        (&name, &serde_json::to_vec(&meeting).unwrap()),
    ]);
    [behind.bytes(), unknown, twice]
}

/// Made-up draws, the same each time.
fn draws(seed: usize) -> impl FnMut(usize) -> usize {
    let mut state = (u64::try_from(seed).unwrap() + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    move |below| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from((state >> 20) % u64::try_from(below).unwrap()).unwrap()
    }
}

/// A file made to cost the server a lot, by the name of its shape, and what it decompresses to: nearly all
/// that a file may, 128 MB. It is made without ever being whole in memory.
///
/// `ahead many`: the same, by a computer whose clock is far ahead. `project many`: the same meeting, in the file of
/// a project, which has a short one after it. `lying project many`: the same, where the short one is listed first and
/// said to decompress to more than the other, which nothing of the app writes and its reader takes.
pub(crate) fn heavy_file(shape: &str, n: usize) -> (Vec<u8>, usize) {
    let (shape, lying) = shape.strip_prefix("lying ").map_or((shape, false), |shape| (shape, true));
    let (shape, ahead) = shape.strip_prefix("ahead ").map_or((shape, false), |shape| (shape, true));
    let (shape, kind) = shape.strip_prefix("project ").map_or((shape, KIND_MEETING), |shape| (shape, KIND_PROJECT));
    let words = |n: usize, most: usize| {
        let (mut draw, mut text) = (draws(n), String::with_capacity(most + 16));
        while text.len() < most {
            text.push_str(&format!("{:x} ", draw(6_000)));
        }
        text.truncate(most);
        text
    };
    // Words of three to eight letters, some said far more often than others, and three times in four the same after
    // the same: it compresses as a transcript does, seven times.
    let speech = |n: usize| {
        let (mut draw, mut text, mut word) = (draws(n), String::new(), 0);
        while text.len() < 120 {
            word = if word == 0 || draw(4) == 0 {
                let most = draw(1_000) + 1;
                draw(most) + 1
            } else {
                word * 7 % 1_000 + 1
            };
            text.push_str(&format!("{:08x} ", word * 2_654_435_761 % (1 << 32))[word % 6..]);
        }
        text
    };
    let letters = |n: usize, count: usize, of: &[u8]| {
        let mut draw = draws(n);
        (0..count).map(|_| char::from(of[draw(of.len())])).collect::<String>()
    };
    /// How many meetings, how many sentences in each, and the text of each sentence.
    type Shape<'a> = (usize, usize, Box<dyn Fn(usize) -> String + 'a>);
    let (meetings, count, text): Shape<'_> = match shape {
        // Not heavy: half an hour of a meeting, then one of eight hours, and then a year of a project, an hour each:
        // 130 kB, and 18 compressed.
        "small" => (1, 300, Box::new(|n| words(n, 120))),
        "day" => (1, 5_000, Box::new(|n| words(n, 120))),
        "year" => (950, 650, Box::new(speech)),
        // One letter all along: the file weighs a hundred kilobytes.
        "long" => (1, 6_500, Box::new(|_| "a".repeat(20_000))),
        "many" => (1, 200_000, Box::new(|_| "a".repeat(570))),
        "accents" => (1, 3_200, Box::new(|_| "é".repeat(19_900))),
        // As large as a file gets, compressed.
        "words" => (1, 4_500, Box::new(|n| words(n, 14_000))),
        // As many of both as there may be, nearly as large.
        "many letters" => (1, 200_000, Box::new(|n| letters(n, 570, b"abc"))),
        // As many meetings as a project may have.
        "meetings" => (2_000, 3, Box::new(|n| letters(n, 20_000, b"abc"))),
        "sentences" => (2_000, 100, Box::new(|n| letters(n, 570, b"abc"))),
        // `letters abc`: those letters at random. With few of them every place looks like many others, which is
        // what compressing costs the most.
        other => {
            let of = other.strip_prefix("letters ").unwrap_or_else(|| panic!("{other}"));
            (1, 6_400, Box::new(|n| letters(n, 20_000, of.as_bytes())))
        }
    };
    let short = usize::from(kind == KIND_PROJECT && meetings == 1);
    let mut listed = ticked(manifest(kind, (n..n + meetings + short).map(id).collect()));
    if lying {
        listed.meetings.reverse();
    }
    if ahead {
        listed.exported_at = "2099-01-02T10:00:00Z".into();
    }
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("manifest.json", options).unwrap();
    zip.write_all(&serde_json::to_vec(&listed).unwrap()).unwrap();
    if kind == KIND_PROJECT {
        zip.start_file("project.json", options).unwrap();
        zip.write_all(&serde_json::to_vec(&project()).unwrap()).unwrap();
    }
    let mut unzipped = 0;
    for meeting in 0..meetings {
        zip.start_file(format!("meetings/{}.json", id(n + meeting)), options).unwrap();
        let empty = serde_json::to_string(&bare(n + meeting)).unwrap();
        zip.write_all(format!("{},\"segments\":[", empty.strip_suffix('}').unwrap()).as_bytes()).unwrap();
        for sentence in 0..count {
            let text = text(meeting * count + sentence);
            let said = json!({ "ts": "2026-01-02T09:00:05Z", "speaker": "S", "text": text }).to_string();
            unzipped += said.len() + 1;
            zip.write_all(format!("{}{said}", if sentence == 0 { "" } else { "," }).as_bytes()).unwrap();
        }
        zip.write_all(b"]}").unwrap();
    }
    if short == 1 {
        zip.start_file(format!("meetings/{}.json", id(n + 1)), options).unwrap();
        zip.write_all(&serde_json::to_vec(&bare(n + 1)).unwrap()).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    if !lying {
        return (bytes, unzipped);
    }
    let mut parts = Archive::of(&bytes);
    drop(bytes);
    let last = parts.entries.last_mut().unwrap();
    last.local[22..26].copy_from_slice(&le32(134_000_000));
    last.central[24..28].copy_from_slice(&le32(134_000_000));
    (parts.bytes(), unzipped)
}
