//! What the server reads of a `.khairan` file, and what it refuses. The files are made here, from an
//! invented world, and the limits are those of `khairan-format`: the app's.
#![cfg(test)]

mod common;

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::Folder;
use khairan_format::limits::{MAX_FILE_BYTES, MAX_PROJECT_MEETINGS, MAX_SUMMARY_BYTES, MAX_TITLE};
use khairan_format::{
    FORMAT, KIND_MEETING, KIND_PROJECT, Manifest, NOTE_MARK, ProjectTemplate, SharedAction, SharedChapter, SharedCheck, SharedDecision,
    SharedFile, SharedMeeting, SharedNote, SharedParticipant, SharedProject, SharedRef, SharedSegment, SharedSpeaker, SharedSummary,
    VERSION, write, write_each,
};
use khairan_server::config::Policy;
use khairan_server::http::Info;
use khairan_server::khairan_file::{self, Refused, UploadRules};
use khairan_server::team_settings::{self, TeamSettings};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Entries of the largest file: the manifest, `project.json` and its meetings.
const MAX_ENTRIES: usize = MAX_PROJECT_MEETINGS + 2;

/// The rules of a server that loaded this.
fn rules(transcripts_allowed: bool, team_settings: Option<TeamSettings>) -> UploadRules {
    let (min_sync_interval_s, max_file_bytes) = (1800, 33_554_432);
    UploadRules::from(&Info {
        rules: khairan_server_store::Rules {
            transcripts_allowed,
            min_sync_interval_s,
            project_creators: khairan_server_store::Creators::Everyone,
            audit_retention_days: 365,
            sign_in_days: 7,
            max_file_bytes,
            storage: Default::default(),
            allowed_groups: None,
            admin_group: None,
            team_settings: None,
        },
        everyone_creates_projects: true,
        old_after_days: None,
        server_id: "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21".into(),
        name: "Orbis".into(),
        public_url: "https://khairan.orbis.example".into(),
        policy: Policy { transcripts_allowed, min_sync_interval_s, max_file_bytes },
        team_settings: team_settings.map(Arc::new),
    })
}

/// Reads a file as a company that has no rule of its own does.
fn read(bytes: &[u8]) -> Result<SharedFile, Refused> {
    khairan_file::read(bytes, &rules(true, None))
}

fn id(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn manifest(kind: &str, meetings: Vec<String>) -> Manifest {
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
fn ticked(manifest: Manifest) -> Manifest {
    Manifest { transcript: true, ..manifest }
}

fn bare(n: usize) -> SharedMeeting {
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

/// A meeting with something in every field.
fn full(n: usize) -> SharedMeeting {
    SharedMeeting {
        ended_at: Some("2026-01-02T09:30:00Z".into()),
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
            ts: "2026-01-02T09:00:05Z".into(),
            t0: Some(5.0),
            t1: Some(7.5),
            speaker: "Ada Example".into(),
            text: "Shall we begin?".into(),
        }],
        notes: vec![SharedNote { ts: "2026-01-02T09:00:06Z".into(), at_s: Some(6.0), kind: NOTE_MARK.into(), text: String::new() }],
        chapters: vec![SharedChapter { segment: 0, title: "Opening".into() }],
        tags: vec!["kite".into()],
        ..bare(n)
    }
}

fn meeting_file(meeting: SharedMeeting) -> Vec<u8> {
    let listed = manifest(KIND_MEETING, vec![meeting.share_id.clone()]);
    write(&Manifest { transcript: !meeting.segments.is_empty(), ..listed }, None, &[meeting]).unwrap()
}

fn project() -> SharedProject {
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

fn refusal(bytes: &[u8]) -> Refused {
    match read(bytes) {
        Ok(_) => panic!("the file was read"),
        Err(refused) => refused,
    }
}

#[test]
fn a_meeting_file_is_read_whole() {
    let manifest = ticked(manifest(KIND_MEETING, vec![id(1)]));
    let bytes = write(&manifest, None, &[full(1)]).unwrap();
    let file = read(&bytes).unwrap();
    assert_eq!(file.manifest, manifest);
    assert_eq!(file.project, None);
    assert_eq!(file.meetings, [full(1)]);
}

#[test]
fn a_project_file_is_read_whole() {
    let manifest = ticked(manifest(KIND_PROJECT, vec![id(1), id(2)]));
    let bytes = write(&manifest, Some(&project()), &[full(1), bare(2)]).unwrap();
    let file = read(&bytes).unwrap();
    assert_eq!(file.manifest, manifest);
    assert_eq!(file.project, Some(project()));
    assert_eq!(file.meetings, [full(1), bare(2)]);
}

#[test]
fn a_file_over_the_size_limit_is_too_large() {
    assert_eq!(refusal(&vec![0; MAX_FILE_BYTES + 1]), Refused::TooLarge);
    // At the limit the size is not the reason.
    assert_eq!(refusal(&vec![0; MAX_FILE_BYTES]), Refused::Invalid);
}

#[test]
fn an_archive_with_too_many_entries_is_too_large() {
    // Every meeting a project may hold, and one more that its manifest cannot list.
    let listed = manifest(KIND_PROJECT, (0..MAX_PROJECT_MEETINGS).map(id).collect());
    let file = |entries: usize| {
        let meetings: Vec<_> = (0..entries - 2).map(bare).collect();
        write(&listed, Some(&project()), &meetings).unwrap()
    };
    assert_eq!(read(&file(MAX_ENTRIES)).unwrap().meetings.len(), MAX_PROJECT_MEETINGS);
    assert_eq!(refusal(&file(MAX_ENTRIES + 1)), Refused::TooLarge);
}

#[test]
fn an_archive_that_decompresses_past_the_limit_is_too_large() {
    // 128 MB in all, a figure `khairan-format` keeps to itself: each meeting is within its own
    // limits, the sum is not.
    let summary = SharedSummary { markdown: "a".repeat(MAX_SUMMARY_BYTES), provider: None, model: None };
    let meetings = 128 * 1024 * 1024 / MAX_SUMMARY_BYTES + 1;
    let ids = (0..meetings).map(id).collect();
    let bytes = write_each(
        &manifest(KIND_PROJECT, ids),
        Some(&project()),
        (0..meetings).map(|n| Ok::<_, khairan_format::Error>(SharedMeeting { summary: Some(summary.clone()), ..bare(n) })),
        MAX_FILE_BYTES,
    )
    .unwrap();
    assert!(bytes.len() < MAX_FILE_BYTES / 4, "small as it is, large once decompressed");
    assert_eq!(refusal(&bytes), Refused::TooLarge);
}

#[test]
fn a_field_over_its_limit_makes_the_file_invalid() {
    let titled = |chars: usize| meeting_file(SharedMeeting { title: "é".repeat(chars), ..bare(1) });
    assert_eq!(read(&titled(MAX_TITLE)).unwrap().meetings[0].title.chars().count(), MAX_TITLE);
    assert_eq!(refusal(&titled(MAX_TITLE + 1)), Refused::Invalid);
    assert_eq!(refusal(&titled(4 * 1024 * 1024)), Refused::Invalid);
    // More meetings listed than a project holds.
    let ids = (0..=MAX_PROJECT_MEETINGS).map(id).collect();
    assert_eq!(refusal(&write(&manifest(KIND_PROJECT, ids), Some(&project()), &[]).unwrap()), Refused::Invalid);
}

#[test]
fn a_file_of_a_newer_khairan_is_refused_as_newer() {
    let newer = Manifest { version: VERSION + 1, ..manifest(KIND_MEETING, vec![id(1)]) };
    assert_eq!(refusal(&write(&newer, None, &[bare(1)]).unwrap()), Refused::Newer);
    let unknown = manifest("workspace", vec![id(1)]);
    assert_eq!(refusal(&write(&unknown, None, &[bare(1)]).unwrap()), Refused::Newer);
    // A newer way of protecting a file, which only its first bytes tell.
    assert_eq!(refusal(b"STENOENC\x02"), Refused::Newer);
}

#[test]
fn a_protected_file_is_refused_as_protected() {
    let protected = khairan_format::protect(&meeting_file(bare(1)), "an invented password").unwrap();
    assert_eq!(refusal(&protected), Refused::Protected);
    // Cut short, its header no longer says anything.
    assert_eq!(refusal(&protected[..20]), Refused::Invalid);
}

#[test]
fn what_is_not_a_khairan_file_is_invalid() {
    let noise: Vec<u8> = (0u32..4096).map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes()[3]).collect();
    let whole = meeting_file(bare(1));
    let foreign = Manifest { format: "another".into(), ..manifest(KIND_MEETING, vec![id(1)]) };
    let foreign = write(&foreign, None, &[bare(1)]).unwrap();
    for bytes in [&b""[..], b"Invented minutes, as plain text.", &noise, &whole[..whole.len() / 2], &foreign] {
        assert_eq!(refusal(bytes), Refused::Invalid);
    }
}

// What a file may hold beside its text (guarantee G1). Each file below is one the app writes with one
// thing changed, and the app reads it: only the server's own check can refuse it.

/// `bytes` is refused for what it holds, though the app's reader takes it.
#[track_caller]
#[expect(clippy::disallowed_methods, reason = "shows what the reader alone lets through")]
fn refused_as_unexpected(bytes: &[u8], what: &str) {
    if let Err(e) = khairan_format::read(bytes) {
        panic!("{what}: the app does not read it either, so this shows nothing: {e}");
    }
    match read(bytes) {
        Ok(_) => panic!("{what}: the file was read"),
        Err(refused) => assert_eq!(refused, Refused::Unexpected, "{what}"),
    }
}

/// An entry as an archive writes it, twice: before its data, and in the directory at the end.
#[derive(Clone)]
struct Entry {
    local: [u8; 30],
    local_name: Vec<u8>,
    local_extra: Vec<u8>,
    data: Vec<u8>,
    /// Bytes after the data, which no entry owns.
    after: Vec<u8>,
    central: [u8; 46],
    name: Vec<u8>,
    extra: Vec<u8>,
    comment: Vec<u8>,
}

/// An archive taken apart, to be put back together with one thing changed.
#[derive(Clone)]
struct Archive {
    before: Vec<u8>,
    entries: Vec<Entry>,
    before_end: Vec<u8>,
    comment: Vec<u8>,
    after: Vec<u8>,
}

fn u16_at(bytes: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()))
}

fn u32_at(bytes: &[u8], at: usize) -> usize {
    usize::try_from(u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())).unwrap()
}

fn le16(n: usize) -> [u8; 2] {
    u16::try_from(n).unwrap().to_le_bytes()
}

fn le32(n: usize) -> [u8; 4] {
    u32::try_from(n).unwrap().to_le_bytes()
}

impl Archive {
    /// Takes apart what a zip writer made.
    fn of(bytes: &[u8]) -> Self {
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
    fn bytes(&self) -> Vec<u8> {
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
    fn with(&self, name: &str, content: &[u8]) -> Self {
        let mut more = self.clone();
        more.entries.extend(Self::of(&zip_of(&[(name, content)])).entries);
        more
    }
}

/// An archive of `entries`, written as the app writes one.
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    for (name, content) in entries {
        zip.start_file(*name, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn noise(len: u32) -> Vec<u8> {
    (0..len).map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes()[3]).collect()
}

/// Invented sound: what a player looks for first, then noise.
fn sound(header: &[u8]) -> Vec<u8> {
    [header, &noise(4096)].concat()
}

fn meeting_archive() -> Archive {
    Archive::of(&meeting_file(full(1)))
}

fn project_archive() -> Archive {
    Archive::of(&write(&manifest(KIND_PROJECT, vec![id(1), id(2)]), Some(&project()), &[bare(1), bare(2)]).unwrap())
}

#[test]
fn an_archive_taken_apart_and_put_back_is_the_same() {
    // What the files below rest on.
    assert_eq!(meeting_archive().bytes(), meeting_file(full(1)));
    assert_eq!(Archive::of(&project_archive().bytes()).bytes(), project_archive().bytes());
}

#[test]
fn upload_rejects_extra_entry() {
    let extras = [
        ("recording.m4a", sound(b"\0\0\0\x20ftypM4A ")),
        ("recording.ogg", sound(b"OggS\0\x02")),
        ("recording.wav", sound(b"RIFF\x24\x10\0\0WAVEfmt ")),
        ("meetings/recording.m4a", sound(b"\0\0\0\x20ftypM4A ")),
        ("data", noise(4096)),
        // Empty, or text: what matters is that the manifest does not list it.
        ("empty", vec![]),
        ("notes.json", b"{}".to_vec()),
    ];
    for (name, content) in &extras {
        for file in [meeting_archive(), project_archive()] {
            refused_as_unexpected(&file.with(name, content).bytes(), name);
            // Wherever it is among the others.
            let mut first = file.with(name, content);
            first.entries.rotate_right(1);
            refused_as_unexpected(&first.bytes(), name);
        }
    }
}

#[test]
fn a_name_close_to_an_expected_one_is_refused() {
    let listed = format!("meetings/{}.json", id(1));
    for name in [
        "Manifest.json",
        "MANIFEST.JSON",
        "./manifest.json",
        "/manifest.json",
        "../manifest.json",
        "manifest.json ",
        "manifest.json\0",
        "manifest.json/",
        "Project.json",
        "meetings/project.json",
        "meetings.json",
        "meetings/",
        "meetings/.json",
        &listed.replace('/', "\\"),
        &listed.replace("meetings", "Meetings"),
        &listed.replace(".json", ".JSON"),
        &listed.replace(".json", ".json.json"),
        &listed.replace("meetings/", "meetings//"),
        &listed.replace("meetings/", "meetings/../meetings/"),
        &listed.replace("meetings/", "./meetings/"),
        &format!("../{listed}"),
        &format!("/{listed}"),
    ] {
        for file in [meeting_archive(), project_archive()] {
            // The writer would correct some of these: the name is put in afterwards.
            let mut file = file.with("x", b"{}");
            let entry = file.entries.last_mut().unwrap();
            entry.name = name.into();
            entry.local_name = name.into();
            refused_as_unexpected(&file.bytes(), &format!("{name:?}"));
        }
    }
}

#[test]
fn a_folder_is_refused() {
    let mut zip = ZipWriter::new(Cursor::new(vec![]));
    zip.add_directory("meetings", SimpleFileOptions::default()).unwrap();
    let folder = Archive::of(&zip.finish().unwrap().into_inner()).entries;
    let mut file = meeting_archive();
    file.entries.splice(1..1, folder);
    refused_as_unexpected(&file.bytes(), "a folder");
}

#[test]
fn an_entry_given_twice_is_refused() {
    // The reader keeps the last of a name, and says nothing of the others.
    for file in [meeting_archive(), project_archive()] {
        for n in 0..file.entries.len() {
            let mut twice = file.clone();
            let mut hidden = Archive::of(&zip_of(&[("x", &sound(b"OggS"))])).entries.remove(0);
            hidden.name.clone_from(&file.entries[n].name);
            hidden.local_name.clone_from(&file.entries[n].name);
            twice.entries.insert(n, hidden);
            refused_as_unexpected(&twice.bytes(), "another content under the same name");
            twice.entries[n] = file.entries[n].clone();
            refused_as_unexpected(&twice.bytes(), "the same entry twice");
        }
    }
}

#[test]
fn a_project_in_a_meeting_file_is_refused() {
    let bytes = write(&manifest(KIND_MEETING, vec![id(1)]), Some(&project()), &[bare(1)]).unwrap();
    refused_as_unexpected(&bytes, "project.json in a meeting file");
}

#[test]
fn a_meeting_that_is_not_listed_is_refused() {
    let bytes = write(&manifest(KIND_MEETING, vec![id(1)]), None, &[bare(1), bare(2)]).unwrap();
    refused_as_unexpected(&bytes, "a second meeting in a meeting file");
    let bytes = write(&manifest(KIND_PROJECT, vec![id(1)]), Some(&project()), &[bare(1), bare(2)]).unwrap();
    refused_as_unexpected(&bytes, "a meeting its project does not list");
    let bytes = write(&manifest(KIND_PROJECT, vec![]), Some(&project()), &[bare(1)]).unwrap();
    refused_as_unexpected(&bytes, "a meeting in a project that lists none");
}

#[test]
fn a_listed_entry_that_is_missing_makes_the_file_invalid() {
    let listed = manifest(KIND_PROJECT, vec![id(1), id(2)]);
    assert_eq!(refusal(&write(&listed, Some(&project()), &[bare(1)]).unwrap()), Refused::Invalid);
    assert_eq!(refusal(&write(&listed, None, &[bare(1), bare(2)]).unwrap()), Refused::Invalid);
    assert_eq!(refusal(&write(&manifest(KIND_MEETING, vec![id(1)]), None, &[]).unwrap()), Refused::Invalid);
    // Another in its place.
    assert_eq!(refusal(&write(&manifest(KIND_MEETING, vec![id(2)]), None, &[bare(1)]).unwrap()), Refused::Invalid);
}

#[test]
fn bytes_that_belong_to_no_entry_are_refused() {
    let sound = sound(b"OggS\0\x02");
    // The id of an extra field nobody defined, its length, its content.
    let field = [&[0xfe, 0xca][..], &le16(sound.len()), &sound].concat();
    for file in [meeting_archive(), project_archive()] {
        let refused = |what: &str, change: &dyn Fn(&mut Archive)| {
            let mut file = file.clone();
            change(&mut file);
            refused_as_unexpected(&file.bytes(), what);
        };
        refused("before the archive", &|f| f.before.clone_from(&sound));
        refused("after the archive", &|f| f.after.clone_from(&sound));
        refused("one byte after the archive", &|f| f.after = vec![0]);
        refused("the comment of the archive", &|f| f.comment.clone_from(&sound));
        refused("between the directory and its end", &|f| f.before_end.clone_from(&sound));
        for n in 0..file.entries.len() {
            refused("after an entry", &|f| f.entries[n].after.clone_from(&sound));
            refused("one byte after an entry", &|f| f.entries[n].after = vec![0]);
            refused("the comment of an entry", &|f| f.entries[n].comment.clone_from(&sound));
            refused("an extra field of the directory", &|f| f.entries[n].extra.clone_from(&field));
            refused("an extra field before the data", &|f| f.entries[n].local_extra.clone_from(&field));
        }
        // Positions counted from the archive's own start: what comes before it is less visible.
        refused_as_unexpected(&[&sound[..], &file.bytes()].concat(), "before the archive, which does not count it");
    }
}

#[test]
fn an_extra_field_counted_in_the_data_is_refused() {
    // Nothing is out of place: the field takes the start of the data, and the reader, which skips it,
    // reads as much past the end, where a compressed entry no longer looks.
    let sound = sound(b"OggS\0\x02");
    let field = [&[0xfe, 0xca][..], &le16(sound.len()), &sound].concat();
    let mut file = meeting_archive();
    file.entries[0].data.splice(0..0, field.iter().copied());
    let mut bytes = file.bytes();
    bytes[28..30].copy_from_slice(&le16(field.len()));
    refused_as_unexpected(&bytes, "an extra field that the sizes hide");
}

#[test]
fn a_header_that_differs_from_the_directory_is_refused() {
    for file in [meeting_archive(), project_archive()] {
        for n in 0..file.entries.len() {
            let refused = |what: &str, change: &dyn Fn(&mut Entry)| {
                let mut file = file.clone();
                change(&mut file.entries[n]);
                refused_as_unexpected(&file.bytes(), what);
            };
            refused("another name", &|e| e.local_name = b"recording.ogg".to_vec());
            refused("a name of the same length", &|e| e.local_name[0] ^= 0x20);
            refused("a name left out", &|e| e.local_name.clear());
            // Version, flags, method, time, date, checksum, full size. The two other lengths are
            // those of what is there, put by the helper.
            for at in (4..18).chain(22..26) {
                refused(&format!("byte {at}"), &|e| e.local[at] ^= 0x40);
            }
            // Where the directory gives a disk number and a type: always zero here.
            for at in 34..38 {
                refused(&format!("byte {at} of the directory"), &|e| e.central[at] = 1);
            }
        }
    }
}

#[test]
fn bytes_behind_an_entry_that_is_not_compressed_are_refused() {
    let content = serde_json::to_vec(&full(1)).unwrap();
    let stored = |data: Vec<u8>| {
        let mut file = meeting_archive();
        let entry = &mut file.entries[1];
        entry.data = data;
        entry.local[8..10].fill(0);
        entry.central[10..12].fill(0);
        file.bytes()
    };
    assert_eq!(read(&stored(content.clone())).unwrap().meetings, [full(1)]);
    assert_eq!(refusal(&stored([&content[..], &sound(b"OggS")].concat())), Refused::Invalid);
}

#[test]
fn entries_that_share_their_bytes_are_refused() {
    // The zip bomb that repeats one content under many names.
    let mut bytes = project_archive().bytes();
    let end = bytes.len() - 22;
    let last = end - 46 - format!("meetings/{}.json", id(2)).len();
    let first = last - 46 - format!("meetings/{}.json", id(1)).len();
    let start = bytes[first + 42..first + 46].to_vec();
    bytes[last + 42..last + 46].copy_from_slice(&start);
    assert_eq!(refusal(&bytes), Refused::Unexpected);
}

#[test]
fn an_extra_entry_is_refused_before_anything_is_decompressed() {
    // The manifest cannot be decompressed: the reader, had it come first, would have said so.
    let mut file = meeting_archive();
    file.entries[0].data.fill(0xff);
    assert_eq!(refusal(&file.bytes()), Refused::Invalid);
    assert_eq!(refusal(&file.with("recording.ogg", &sound(b"OggS")).bytes()), Refused::Unexpected);
}

#[test]
fn an_entry_that_holds_more_than_it_declares_is_invalid() {
    for size in [0, 1, 200] {
        let mut file = meeting_archive();
        file.entries[1].local[22..26].copy_from_slice(&le32(size));
        file.entries[1].central[24..28].copy_from_slice(&le32(size));
        assert_eq!(refusal(&file.bytes()), Refused::Invalid, "{size}");
    }
}

#[test]
fn upload_rejects_non_zip() {
    let whole = meeting_file(bare(1));
    for (what, bytes) in [
        ("nothing", vec![]),
        ("text", b"Invented minutes, as plain text.".to_vec()),
        ("JSON", serde_json::to_vec(&bare(1)).unwrap()),
        ("noise", noise(4096)),
        ("m4a", sound(b"\0\0\0\x20ftypM4A ")),
        ("ogg", sound(b"OggS\0\x02")),
        ("wav", sound(b"RIFF\x24\x10\0\0WAVEfmt ")),
        ("the start of an archive", whole[..whole.len() / 2].to_vec()),
        ("an archive without its last byte", whole[..whole.len() - 1].to_vec()),
    ] {
        assert_eq!(refusal(&bytes), Refused::Invalid, "{what}");
    }
    // Archives, but not of this kind.
    assert_eq!(refusal(&zip_of(&[])), Refused::Invalid);
    assert_eq!(refusal(&zip_of(&[("recording.wav", &sound(b"RIFF"))])), Refused::Unexpected);
    assert_eq!(refusal(&zip_of(&[("one.khairan", &whole), ("two.khairan", &whole)])), Refused::Unexpected);
}

#[test]
fn a_refusal_says_nothing_of_the_file() {
    let secret = "zanzibar";
    let titled = |title: String| meeting_file(SharedMeeting { title, ..bare(1) });
    let foreign = Manifest { format: secret.into(), ..manifest(KIND_MEETING, vec![id(1)]) };
    for bytes in [
        meeting_archive().with(secret, secret.as_bytes()).bytes(),
        meeting_archive().with(&format!("meetings/{secret}.json"), secret.as_bytes()).bytes(),
        titled(secret.repeat(MAX_TITLE)),
        write(&foreign, None, &[bare(1)]).unwrap(),
        write(&manifest(KIND_MEETING, vec![secret.into()]), None, &[bare(1)]).unwrap(),
    ] {
        assert!(!format!("{:?}", refusal(&bytes)).contains(secret));
    }
}

#[test]
#[expect(clippy::disallowed_methods, reason = "the reader alone, to compare")]
fn every_kind_of_file_the_app_writes_is_read() {
    let one = ticked(manifest(KIND_MEETING, vec![id(1)]));
    let none = manifest(KIND_PROJECT, vec![]);
    let many = ticked(manifest(KIND_PROJECT, (0..50).map(id).collect()));
    let long = SharedMeeting {
        segments: (0..5_000)
            .map(|n| SharedSegment { text: format!("Sentence {n} about the kite, é, 風."), ..full(1).segments.remove(0) })
            .collect(),
        ..full(1)
    };
    for bytes in [
        write(&one, None, &[full(1)]).unwrap(),
        write(&one, None, &[long]).unwrap(),
        write(&none, Some(&project()), &[]).unwrap(),
        write(&many, Some(&project()), &(0..50).map(full).collect::<Vec<_>>()).unwrap(),
    ] {
        assert_eq!(read(&bytes).unwrap(), khairan_format::read(&bytes).unwrap());
    }
}

#[test]
fn what_hides_inside_an_entry_is_not_seen() {
    // Said in docs/design.md, section 7: a file that is accepted may still hold more than its text.
    // Written again from what was read, it holds the text alone.
    let clean = meeting_file(full(1));
    let hidden = sound(b"OggS\0\x02");

    let mut behind = Archive::of(&clean);
    behind.entries[1].data.extend(&hidden);

    let mut content = serde_json::to_value(full(1)).unwrap();
    content["recording"] = serde_json::Value::from(hidden);
    let unknown = zip_of(&[
        ("manifest.json", &serde_json::to_vec_pretty(&ticked(manifest(KIND_MEETING, vec![id(1)]))).unwrap()),
        (&format!("meetings/{}.json", id(1)), &serde_json::to_vec(&content).unwrap()),
    ]);

    // The manifest alone goes through a reading that keeps the last of two fields of one name.
    let listed = serde_json::to_string(&ticked(manifest(KIND_MEETING, vec![id(1)]))).unwrap();
    let twice = zip_of(&[
        ("manifest.json", listed.replacen('{', &format!("{{\"sender\":\"{}\",", "b2dn".repeat(1024)), 1).as_bytes()),
        (&format!("meetings/{}.json", id(1)), &serde_json::to_vec(&full(1)).unwrap()),
    ]);

    for bytes in [behind.bytes(), unknown, twice] {
        assert!(bytes.len() > clean.len());
        let file = read(&bytes).unwrap();
        assert_eq!(write(&file.manifest, file.project.as_ref(), &file.meetings).unwrap(), clean);
    }
}

#[test]
fn a_known_field_given_twice_outside_the_manifest_is_invalid() {
    let listed = ticked(manifest(KIND_PROJECT, vec![id(1)]));
    let parts = [serde_json::to_string(&project()).unwrap(), serde_json::to_string(&full(1)).unwrap()];
    let file = |part: usize, before: &str, field: &str| {
        let mut parts = parts.clone();
        assert!(parts[part].contains(before));
        parts[part] = parts[part].replacen(before, &format!("{before}{field}"), 1);
        zip_of(&[
            ("manifest.json", &serde_json::to_vec(&listed).unwrap()),
            ("project.json", parts[0].as_bytes()),
            (&format!("meetings/{}.json", id(1)), parts[1].as_bytes()),
        ])
    };
    assert!(read(&file(0, "{", "")).is_ok());
    for (part, before, field) in [
        (0, "{", r#""share_id":"hidden","#),
        (0, r#""template":{"#, r#""context":"hidden","#),
        (1, "{", r#""title":"hidden","#),
        (1, r#""summary":{"#, r#""markdown":"hidden","#),
        (1, r#""segments":[{"#, r#""text":"hidden","#),
    ] {
        assert_eq!(refusal(&file(part, before, field)), Refused::Invalid, "{before}{field}");
    }
}

// What the company's rules keep out (guarantees G3 and G4). Each file below is a valid one.

/// The rules of a server whose team settings exclude `words`.
fn excluding(words: &[&str]) -> UploadRules {
    let words = serde_json::to_string(words).unwrap();
    let folder = Folder::new();
    let file = folder.file("team.toml", &format!("[privacy]\nexcluded_titles = {words}\n"), 0o600);
    rules(true, Some(team_settings::load(&file).unwrap()))
}

fn titled(n: usize, title: &str) -> SharedMeeting {
    SharedMeeting { title: title.into(), ..bare(n) }
}

/// A project file of these meetings.
fn project_file(ticked: bool, meetings: &[SharedMeeting]) -> Vec<u8> {
    let listed = manifest(KIND_PROJECT, meetings.iter().map(|m| m.share_id.clone()).collect());
    write(&Manifest { transcript: ticked, ..listed }, Some(&project()), meetings).unwrap()
}

#[test]
fn upload_rejects_confidential_template() {
    let file = |confidential: bool, meetings: &[SharedMeeting]| {
        let project = SharedProject { template: ProjectTemplate { confidential, ..project().template }, ..project() };
        write(&manifest(KIND_PROJECT, meetings.iter().map(|m| m.share_id.clone()).collect()), Some(&project), meetings).unwrap()
    };
    for meetings in [&[][..], &[bare(1)]] {
        assert_eq!(read(&file(true, meetings)), Err(Refused::Confidential));
        assert_eq!(read(&file(false, meetings)).unwrap().meetings, meetings);
    }
}

#[test]
fn upload_rejects_excluded_title() {
    let team = excluding(&["Annual review", "Rémunération"]);
    let refusal = |bytes: &[u8], rules: &UploadRules| khairan_file::read(bytes, rules).err();
    let (secret, other) = ("Ada: REMUNERATION 2026", "Kite review");

    assert_eq!(refusal(&meeting_file(titled(1, secret)), &team), Some(Refused::ExcludedTitle));
    assert_eq!(refusal(&meeting_file(titled(1, other)), &team), None);
    // No word, no list, no file of settings: nothing is excluded.
    for none in [excluding(&[]), excluding(&["", " ** "]), rules(true, None)] {
        assert_eq!(refusal(&meeting_file(titled(1, secret)), &none), None);
    }

    // One of them refuses the whole project file, wherever it is.
    for at in 0..3 {
        let meetings: Vec<_> = (0..3).map(|n| titled(n, if n == at { secret } else { other })).collect();
        assert_eq!(refusal(&project_file(false, &meetings), &team), Some(Refused::ExcludedTitle), "{at}");
    }
    let meetings: Vec<_> = (0..3).map(|n| titled(n, other)).collect();
    assert_eq!(refusal(&project_file(false, &meetings), &team), None);
}

/// What the app's own code answered: `PrivacySettings::title_excluded`, with `text.rs` at the pinned
/// commit, was run on each word and title. To add a case, run it there; never write its answer by hand.
const TITLES: &str = include_str!("excluded-titles.json");

#[test]
fn a_title_is_excluded_when_the_app_says_so() {
    let cases: Vec<serde_json::Value> = serde_json::from_str(TITLES).unwrap();
    for case in &cases {
        let (word, title) = (case["word"].as_str().unwrap(), case["title"].as_str().unwrap());
        let expected = case["excluded"].as_bool().unwrap().then_some(Refused::ExcludedTitle);
        // Alone, and among words that hold nothing of these titles.
        for words in [&[word][..], &["zzz", word, "0zz", "컬"]] {
            let refused = khairan_file::read(&meeting_file(titled(1, title)), &excluding(words)).err();
            assert_eq!(refused, expected, "{case}");
        }
    }
    assert_eq!(cases.len(), 87);
}

#[test]
fn upload_rejects_segments_without_flag() {
    let SharedMeeting { segments, notes, chapters, speakers, .. } = full(1);
    // All that the app sends when the transcript is not ticked.
    let without = SharedMeeting { segments: vec![], notes: vec![], chapters: vec![], speakers: vec![], ..full(1) };
    let with = [
        ("sentences", SharedMeeting { segments: segments.clone(), ..without.clone() }),
        ("notes", SharedMeeting { notes, ..without.clone() }),
        ("chapters", SharedMeeting { segments, chapters, ..without.clone() }),
        ("speakers", SharedMeeting { speakers, ..without.clone() }),
        ("all of them", full(1)),
    ];
    let meeting = |ticked: bool, meeting: &SharedMeeting| {
        let listed = Manifest { transcript: ticked, ..manifest(KIND_MEETING, vec![id(1)]) };
        read(&write(&listed, None, std::slice::from_ref(meeting)).unwrap())
    };
    for (what, held) in &with {
        assert_eq!(meeting(false, held), Err(Refused::TranscriptNotTicked), "{what}");
        assert_eq!(meeting(true, held).unwrap().meetings, std::slice::from_ref(held), "{what}");
        // One of them refuses the whole project file, wherever it is.
        for meetings in [[held.clone(), bare(2)], [bare(2), held.clone()]] {
            assert_eq!(read(&project_file(false, &meetings)), Err(Refused::TranscriptNotTicked), "{what}");
            assert_eq!(read(&project_file(true, &meetings)).unwrap().meetings, meetings, "{what}");
        }
    }
    for ticked in [false, true] {
        assert_eq!(meeting(ticked, &without).unwrap().meetings, std::slice::from_ref(&without));
        assert_eq!(read(&project_file(ticked, &[bare(2), without.clone()])).unwrap().meetings, [bare(2), without.clone()]);
    }
}

#[test]
fn upload_rejects_transcript_when_forbidden() {
    let forbidden = rules(false, None);
    let without = SharedMeeting { segments: vec![], notes: vec![], chapters: vec![], speakers: vec![], ..full(1) };
    for (ticked, meetings) in [
        (true, [full(1), bare(2)]),
        (true, [bare(2), full(1)]),
        // Ticked with nothing to show for it, and sent without being ticked: the rule says no to both.
        (true, [without.clone(), bare(2)]),
        (false, [bare(2), full(1)]),
    ] {
        let bytes = project_file(ticked, &meetings);
        assert_eq!(khairan_file::read(&bytes, &forbidden), Err(Refused::TranscriptForbidden));
    }
    assert_eq!(khairan_file::read(&meeting_file(full(1)), &forbidden), Err(Refused::TranscriptForbidden));

    // The rest of the same meeting, and the same file where the rule is not set.
    let bytes = project_file(false, &[without.clone(), bare(2)]);
    assert_eq!(khairan_file::read(&bytes, &forbidden).unwrap().meetings, [without, bare(2)]);
    assert_eq!(read(&project_file(true, &[full(1), bare(2)])).unwrap().meetings, [full(1), bare(2)]);
}

/// ```text
/// cargo test --release -p khairan-server --test khairan_file the_longest -- --ignored --nocapture
/// ```
///
/// The largest project, each title as long as it gets, against as many words as team settings hold (1 MB).
/// The figures are in docs/design.md, section 7.
#[test]
#[ignore = "a measure, run by hand in a release build"]
fn the_longest_titles_against_the_most_words() {
    // A Hangul syllable is three letters once taken apart: the longest a title becomes.
    let syllable = "각";
    for (what, words) in [
        ("as many words as the app keeps, of the length it keeps", (100..600).map(|n| format!("{}{n}", syllable.repeat(97))).collect()),
        ("short words, 1 MB", (0..110_000).map(|n| format!("{n:x}")).collect::<Vec<_>>()),
        ("words that start as the titles do, 1 MB", (1..780).map(|n| format!("{}{n}", syllable.repeat(n))).collect()),
    ] {
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        let start = Instant::now();
        let team = excluding(&words);
        let loaded = start.elapsed();
        let title = syllable.repeat(MAX_TITLE);
        let meetings: Vec<_> = (0..MAX_PROJECT_MEETINGS).map(|n| titled(n, &title)).collect();
        let bytes = project_file(false, &meetings);
        let timed = |rules: &UploadRules| {
            let start = Instant::now();
            khairan_file::read(&bytes, rules).unwrap();
            start.elapsed()
        };
        let (without, with) = (timed(&rules(true, None)), timed(&team));
        println!("{what}, {}: settings read in {loaded:?}; the file in {without:?}, with its titles checked in {with:?}", words.len());
    }
}

/// The `zip` of the app at the pinned commit, by its own `Cargo.lock`: what wrote [`BY_THE_APP`].
const APP_ZIP: &str = "9.10.0";

/// An invented project file, with one meeting, that `khairan_format::write` wrote in the app's own
/// repository at the pinned commit, with the app's `Cargo.lock`. The `write` the other tests call is
/// built with this server's `zip`, which may not be the app's. 9.8.2 and 9.9.0, in older published
/// versions of the app, give the same bytes.
const BY_THE_APP: &str = "\
    UEsDBBQAAAAIAAAAIQBKPDbUlwAAAOgAAAANAAAAbWFuaWZlc3QuanNvbkVM0QrCMBB771cc9+xGW0Sk3+GTIqNsN6nOa2mrCOK/S9uJ4Qgkl+QtAHD2\
    8W4zGsCUiT1uivmkmJxnNKCqvjmeSiREf6UxtxC9go+ZpqHVtdS7TqpO6oOSRpY7tqANYfgvou5Vr9onEU8U0QA/lqU6OVpOY3ShbM52SVTtO1F2fElo\
    4CQAAFCu6CptC+1/coVCAXAWny9QSwMEFAAAAAgAAAAhAKTp/DWPAAAAAgEAAAwAAABwcm9qZWN0Lmpzb25djsEKg0AMRO/7FSHnFjz00PoL/QgJGrcL\
    MVvWCC3iv0tEoTWHgXmTgZkDAI4vKtykDmvAar/rJjeX+2Gr6rEpXrxlPLyFjLGGOQAAoNLgDp/JePsBwDar8cccH+inqJPIToU0ThRPtM2lsJClrOdA\
    +9SxWiLBGnqSkfeosDnP2nT0Hf9rFFl9jKMAsIRlBVBLAwQUAAAACAAAACEAU/kfQpIAAADmAAAAMgAAAG1lZXRpbmdzLzAwMDAwMDAwLTAwMDAtNDAw\
    MC04MDAwLTAwMDAwMDAwMDAwMS5qc29uRcrBCsIwEATQX5E5p7AtIpo/8O5JkbI0KwZjDMm2IuK/iyXFOQy8Yd4oV87SewcLqmnmWv9qu7CmhYF6DQKL\
    fZwkqrhVlsnLEwZFOau4nhUWHXWbhtqGugPtLJElOsJAoquPOIZgMHAIPae0uIz3O+fXwiyXAns6GzgZfPGPWMmD/lGS8E1yVeKsfvCJo87L5wtQSwEC\
    FAMUAAAACAAAACEASjw21JcAAADoAAAADQAAAAAAAAAAAAAApIEAAAAAbWFuaWZlc3QuanNvblBLAQIUAxQAAAAIAAAAIQCk6fw1jwAAAAIBAAAMAAAA\
    AAAAAAAAAACkgcIAAABwcm9qZWN0Lmpzb25QSwECFAMUAAAACAAAACEAU/kfQpIAAADmAAAAMgAAAAAAAAAAAAAApIF7AQAAbWVldGluZ3MvMDAwMDAw\
    MDAtMDAwMC00MDAwLTgwMDAtMDAwMDAwMDAwMDAxLmpzb25QSwUGAAAAAAMAAwDVAAAAXQIAAAAA";

#[test]
fn a_file_written_with_the_apps_own_zip_is_read() {
    let bytes = STANDARD.decode(BY_THE_APP).unwrap();
    let file = read(&bytes).unwrap();
    assert_eq!(file.project.unwrap().template.name, "Kite");
    assert_eq!(file.meetings, [bare(1)]);
}

/// The app's repository at the pinned commit, where cargo put it.
fn app() -> PathBuf {
    let cargo = |args: &[&str]| {
        let out = Command::new(env!("CARGO")).args(args).current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    // For this computer only: the crates of the others may not be here.
    let version = cargo(&["-vV"]);
    let host = version.lines().find_map(|line| line.strip_prefix("host: ")).unwrap();
    let metadata = cargo(&["metadata", "--format-version", "1", "--offline", "--locked", "--filter-platform", host]);
    let metadata: serde_json::Value = serde_json::from_str(&metadata).unwrap();
    let format = metadata["packages"].as_array().unwrap().iter().find(|p| p["name"] == "khairan-format").unwrap();
    // <the app's repository>/crates/khairan-format/Cargo.toml
    Path::new(format["manifest_path"].as_str().unwrap()).ancestors().nth(3).unwrap().to_owned()
}

#[test]
fn the_file_written_by_the_app_is_from_the_zip_of_the_pinned_commit() {
    let lock = std::fs::read_to_string(app().join("Cargo.lock")).unwrap();
    assert!(
        lock.contains(&format!("name = \"zip\"\nversion = \"{APP_ZIP}\"\n")),
        "the app changed its `zip`: write BY_THE_APP again in its repository, at the pinned commit"
    );
}

#[test]
fn titles_are_compared_with_the_rule_of_the_pinned_commit() {
    let app = app();
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();
    // The code of a function, without the comments, which the copy has in English. It ends at the brace
    // that stands as far from the margin as the function does.
    let code = |source: &str, function: &str| {
        let (before, after) = source.split_once(&format!("fn {function}(")).unwrap_or_else(|| panic!("no `{function}`"));
        let line = before.lines().next_back().unwrap();
        let margin = &line[..line.len() - line.trim_start().len()];
        let body = after.split_once(&format!("\n{margin}}}\n")).unwrap().0;
        body.lines().filter(|line| !line.trim_start().starts_with("//")).map(|line| format!("{line}\n")).collect::<String>()
    };
    let (here, there) =
        (read(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/from_app.rs")), read(app.join("crates/khairan-core/src/text.rs")));
    for function in ["normalize", "normalize_keep"] {
        assert_eq!(code(&here, function), code(&there, function), "the app changed `{function}`: copy it again, and run TITLES again");
    }
    let rule = "&self, title: &str) -> bool {
        let t = crate::text::normalize(title);
        self.excluded_titles.iter().map(|w| crate::text::normalize(w)).any(|w| !w.is_empty() && t.contains(&w))
";
    let settings = read(app.join("crates/khairan-core/src/settings/mod.rs"));
    assert_eq!(code(&settings, "title_excluded"), rule, "the app changed `title_excluded`: follow it in `excluded_titles.rs`");
    // A branch before the comparison, or after it, would show.
    let start = "let t = crate::text::normalize(title);\n";
    for changed in [
        format!("if title.is_empty() {{\n            return true;\n        }}\n        {start}"),
        format!("{start}        let t = t + title;\n"),
    ] {
        let changed = settings.replace(start, &changed);
        assert_ne!(changed, settings);
        assert_ne!(code(&changed, "title_excluded"), rule);
    }

    // And with the same tables.
    let tables = |lock: PathBuf| {
        let lock = read(lock);
        let (_, after) = lock.split_once("name = \"unicode-normalization\"\nversion = ").unwrap();
        after.lines().next().unwrap().to_owned()
    };
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    assert_eq!(tables(server), tables(app.join("Cargo.lock")), "raise `unicode-normalization` with the app's");
}

#[test]
fn the_check_and_the_reader_open_an_archive_with_the_same_code() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock")).unwrap();
    assert_eq!(lock.lines().filter(|line| *line == "name = \"zip\"").count(), 1, "two versions of `zip`: raise both together");
}
