//! What the server reads of a `.khairan` file, and what it refuses. The files are made here, from an
//! invented world, and the limits are those of `khairan-format`: the app's.
#![cfg(test)]

use khairan_format::limits::{MAX_FILE_BYTES, MAX_PROJECT_MEETINGS, MAX_SUMMARY_BYTES, MAX_TITLE};
use khairan_format::{
    FORMAT, KIND_MEETING, KIND_PROJECT, Manifest, NOTE_MARK, ProjectTemplate, SharedAction, SharedChapter, SharedCheck, SharedDecision,
    SharedMeeting, SharedNote, SharedParticipant, SharedProject, SharedRef, SharedSegment, SharedSpeaker, SharedSummary, VERSION, write,
    write_each,
};
use khairan_server::khairan_file::{Refused, read};

/// Entries the reader takes at most. `khairan-format` keeps the figure to itself: the manifest,
/// `project.json`, its meetings and some room.
const MAX_ENTRIES: usize = MAX_PROJECT_MEETINGS + 100;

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
    write(&manifest(KIND_MEETING, vec![meeting.share_id.clone()]), None, &[meeting]).unwrap()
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
    let manifest = Manifest { transcript: true, ..manifest(KIND_MEETING, vec![id(1)]) };
    let bytes = write(&manifest, None, &[full(1)]).unwrap();
    let file = read(&bytes).unwrap();
    assert_eq!(file.manifest, manifest);
    assert_eq!(file.project, None);
    assert_eq!(file.meetings, [full(1)]);
}

#[test]
fn a_project_file_is_read_whole() {
    let manifest = manifest(KIND_PROJECT, vec![id(1), id(2)]);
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
    // The manifest is one entry, and each meeting written another, listed or not.
    let file = |entries: usize| {
        let meetings: Vec<_> = (0..entries - 1).map(bare).collect();
        write(&manifest(KIND_MEETING, vec![id(0)]), None, &meetings).unwrap()
    };
    assert_eq!(read(&file(MAX_ENTRIES)).unwrap().meetings.len(), 1);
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
    // A meeting the manifest lists and the archive does not hold.
    let missing = write(&manifest(KIND_MEETING, vec![id(2)]), None, &[bare(1)]).unwrap();
    assert_eq!(refusal(&missing), Refused::Invalid);
}
