//! The files the fuzzer starts from, made by the code that the server's own tests use: none is kept in the repository.
//! Each target is run on them, so that one that says something untrue of an ordinary file is seen here first.
//! `scripts/fuzz.sh` tells which target stopped by the name of the test, `seeds_of_<target>`.
#![cfg(test)]

#[path = "../../crates/khairan-server/tests/common/files.rs"]
mod files;

use std::path::PathBuf;

use files::*;
use khairan_format::{KIND_PROJECT, Manifest, SharedMeeting, SharedProject};
use khairan_server_fuzz::{BETWEEN, archive, content, file, text};
use serde_json::{Value, to_value};

/// Where `scripts/fuzz.sh` wants them, a folder for each target.
const SEEDS: &str = "KHAIRAN_SEEDS";

fn write(target: &str, name: &str, bytes: &[u8]) {
    let folder = std::env::var(SEEDS).map_or_else(|_| PathBuf::from(env!("CARGO_TARGET_TMPDIR")), PathBuf::from).join(target);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("seed-{name}")), bytes).unwrap();
}

/// What the app sends when the transcript is not ticked.
fn without_transcript(n: usize) -> SharedMeeting {
    SharedMeeting { segments: vec![], notes: vec![], chapters: vec![], speakers: vec![], ..full(n) }
}

/// A title that two of the companies exclude, by a word they write without its accent. The two others take it.
fn excluded_title() -> SharedMeeting {
    SharedMeeting { title: "Le Zéphyr".into(), ..bare(1) }
}

#[test]
fn seeds_of_file() {
    let project = |meetings: &[SharedMeeting]| project_file("2026-01-02T10:00:00Z", &project(), meetings);
    for (name, bytes) in [
        ("bare", meeting_file(bare(1))),
        ("full", meeting_file(full(1))),
        ("without-transcript", meeting_file(without_transcript(1))),
        ("excluded-title", meeting_file(excluded_title())),
        ("template", project(&[])),
        ("project", project(&[full(1), bare(2)])),
    ] {
        assert!(file(&bytes), "{name}: refused");
        write("file", name, &bytes);
    }
    for (n, bytes) in hiding(full(1)).iter().enumerate() {
        assert!(file(bytes), "what hides in an entry is left behind, and the file is taken");
        write("file", &format!("hiding-{n}"), bytes);
    }

    let whole = Archive::of(&meeting_file(bare(1)));
    let mut twice = whole.clone();
    twice.entries.push(whole.entries[1].clone());
    let mut commented = whole.clone();
    commented.comment = sound(b"OggS");
    for (name, bytes) in [
        ("extra", whole.with("recording.ogg", &sound(b"OggS")).bytes()),
        ("twice", twice.bytes()),
        ("commented", commented.bytes()),
        ("protected", khairan_format::protect(&meeting_file(bare(1)), "an invented password").unwrap()),
    ] {
        assert!(!file(&bytes), "{name}: taken");
        write("file", name, &bytes);
    }
}

#[test]
fn seeds_of_text() {
    let texts = |kind: &str, ticked: bool, project: Option<SharedProject>, meetings: &[SharedMeeting]| {
        let listed = manifest(kind, meetings.iter().map(|meeting| meeting.share_id.clone()).collect());
        let mut texts = vec![to_value(Manifest { transcript: ticked, ..listed }).unwrap()];
        texts.extend(project.map(|project| to_value(project).unwrap()));
        texts.extend(meetings.iter().map(|meeting| to_value(meeting).unwrap()));
        texts.iter().map(Value::to_string).collect::<Vec<_>>().join(str::from_utf8(BETWEEN).unwrap()).into_bytes()
    };
    for (name, bytes) in [
        ("bare", texts("meeting", false, None, &[bare(1)])),
        ("full", texts("meeting", true, None, &[full(1)])),
        ("without-transcript", texts("meeting", false, None, &[without_transcript(1)])),
        ("excluded-title", texts("meeting", false, None, &[excluded_title()])),
        ("template", texts(KIND_PROJECT, false, Some(project()), &[])),
        ("project", texts(KIND_PROJECT, true, Some(project()), &[full(1), bare(2)])),
    ] {
        assert!(text(&bytes), "{name}: refused");
        write("text", name, &bytes);
    }
}

/// The two targets that make their file start from any bytes. These do not change from one day to the next.
fn any_bytes(target: &str, mut run: impl FnMut(&[u8])) {
    for n in 0..1_000_u32 {
        let bytes: Vec<_> = (0..2_048).map(|at| (n * 2_048 + at).wrapping_mul(2_654_435_761).to_le_bytes()[3]).collect();
        run(&bytes);
        if n < 50 {
            write(target, &n.to_string(), &bytes);
        }
    }
}

#[test]
fn seeds_of_archive() {
    assert!(archive(&[]), "with nothing changed, the archive is right");
    let mut taken = 0;
    any_bytes("archive", |bytes| taken += u32::from(archive(bytes)));
    assert!((1..1_000).contains(&taken), "always the same answer: {taken}");
}

#[test]
fn seeds_of_content() {
    any_bytes("content", content);
}
