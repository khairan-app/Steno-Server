//! What must be true of every file the server takes, whatever it was sent.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Cursor, Read as _, Seek as _, Write as _};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use khairan_format::{KIND_MEETING, KIND_PROJECT, Manifest, SharedFile, SharedMeeting};
use khairan_server::khairan_file::{self, Asked};
use khairan_server_store::{CheckedMeeting, CheckedProject, Id, MeetingFacts, Time};
use serde_json::Value;
use zip::ZipArchive;

use crate::{Company, EXCLUDED, layout, now};

/// The fields of the format, all depths together: a file that is kept holds no other. One the format gains is added
/// here once somebody has said whether it comes from the transcript (`holds_transcript`, in `khairan_file.rs`).
const MANIFEST: &str = "format version kind exported_at app_version sender transcript meetings";
const PROJECT: &str = "share_id template name context language correlation confidential retention_days agent search summary \
    quick model effort";
const MEETING: &str = "share_id title started_at ended_at call_app summary markdown provider model refs kind ref url verified \
    note decisions text actions owner due status check evidence checked_at speakers label display_name \
    participants name segments ts t0 t1 speaker notes at_s chapters segment tags";
/// Those of a meeting that come from its transcript (guarantee G4).
const TRANSCRIPT: [&str; 4] = ["segments", "notes", "chapters", "speakers"];

/// A file that [`khairan_file::read`] gave back: nothing in it but the entries its manifest lists (G1), and nothing the
/// company keeps out (G3, G4).
pub(crate) fn read(bytes: &[u8], file: &SharedFile, company: &Company) {
    only_what_is_listed(bytes, &file.manifest.meetings, file.project.is_some());
    assert_eq!(file.project.is_some(), file.manifest.kind == KIND_PROJECT);
    assert!(!file.project.as_ref().is_some_and(|project| project.template.confidential), "G3: a confidential template is read");
    for meeting in &file.meetings {
        let meeting = serde_json::to_value(meeting).expect("a meeting");
        enters(&meeting, file.manifest.transcript, company);
    }
    assert!(company.transcripts || !file.manifest.transcript, "G4: a transcript is read where they are forbidden");
}

/// A meeting the store would keep.
pub(crate) fn meeting(meeting: &CheckedMeeting, company: &Company, asked: &Asked) {
    let bytes = meeting.file_for_tests();
    let (manifest, read) = kept(bytes, KIND_MEETING, &[asked.share_id], company, asked.most_bytes);
    told(&meeting.facts_for_tests(), asked.share_id, &manifest, &read[0]);
    title_enters(bytes, company);
    // The same content gives the same file, which is what « unchanged » rests on.
    let again = khairan_file::check_meeting(bytes.to_vec(), &company.rules, asked).expect("a file that is kept is not taken again");
    if again.file_for_tests() != bytes {
        moved(bytes, again.file_for_tests(), asked.share_id, company);
    }
}

/// The file `before`, sent again, gave other bytes: by what [`same`] lets move, and by nothing else. The texts of the meeting
/// are compared, and not only what is read of them: `#x` and `x` are both read as `x`.
fn moved(before: &[u8], after: &[u8], share_id: Id, company: &Company) {
    let name = format!("meetings/{share_id}.json");
    let (text, text_after) = (text(before, &name), text(after, &name));
    let written: SharedMeeting = serde_json::from_str(&text).expect("a meeting");
    let read = |bytes: &[u8]| khairan_file::read(bytes, &company.rules).expect("a file that is kept is not read");
    let (before, after) = (read(before), read(after));
    let (meeting, meeting_after) = (&before.meetings[0], &after.meetings[0]);
    let allowed = before.manifest == after.manifest && same(&written, meeting) && same(meeting, meeting_after);
    assert!(allowed, "a file that is kept changes when it is sent again");
    let expected = serde_json::to_string(meeting).expect("a meeting");
    let spelled = spelled_as(&text, &serde_json::to_string(&written).expect("a meeting")) && text_after == expected;
    assert!(spelled && text != text_after, "the same content gives another file when it is sent again");
}

/// The JSON `text` is `expected` but for the numbers, which `serde_json` may not read to the last digit: each is then spelled
/// as it writes the number that the standard library, which is exact, reads there.
fn spelled_as(text: &str, expected: &str) -> bool {
    let ((rest, numbers), (expected, _)) = (without_numbers(text), without_numbers(expected));
    let usual = |number: &String| number.parse::<f64>().is_ok_and(|read| serde_json::to_string(&read).is_ok_and(|usual| usual == *number));
    rest == expected && numbers.iter().all(usual)
}

/// The JSON `text` with a 0 in the place of each number, and the numbers. A whole one stays: it is read as it is written.
fn without_numbers(text: &str) -> (String, Vec<String>) {
    let (mut rest, mut numbers, mut letters) = (String::new(), vec![], text.chars().peekable());
    let mut quoted = false;
    while let Some(letter) = letters.next() {
        if !quoted && (letter == '-' || letter.is_ascii_digit()) {
            let mut number = String::from(letter);
            while let Some(next) = letters.next_if(|next| next.is_ascii_digit() || "+-.eE".contains(*next)) {
                number.push(next);
            }
            if number.contains(['.', 'e', 'E']) {
                numbers.push(std::mem::replace(&mut number, "0".into()));
            }
            rest.push_str(&number);
            continue;
        }
        rest.push(letter);
        if quoted && letter == '\\' {
            rest.extend(letters.next());
        } else if letter == '"' {
            quoted = !quoted;
        }
    }
    (rest, numbers)
}

/// A project the store would keep: a template without a meeting, and each meeting as if it had been sent alone.
pub(crate) fn project(project: &CheckedProject, company: &Company, most_bytes: usize) {
    let (template, meetings) = project.files_for_tests();
    kept(template, KIND_PROJECT, &[], company, most_bytes);
    let again = khairan_file::check_project(template.to_vec(), &company.rules, now(), most_bytes).expect("a template is not taken again");
    assert!(again.files_for_tests().0 == template, "a template that is kept changes when it is sent again");
    let mut ids = BTreeSet::new();
    for alone in meetings {
        let share_id = khairan_file::read(alone.file_for_tests(), &company.rules).expect("a file that is kept is not read").meetings[0]
            .share_id
            .clone();
        let asked = Asked { share_id: Id::parse(&share_id).expect("an id"), now: now(), most_bytes };
        meeting(alone, company, &asked);
        assert!(ids.insert(share_id), "a meeting is kept twice");
    }
}

/// What is kept of each meeting is what was read of it, under the manifest that was read.
pub(crate) fn same_meetings(read: &SharedFile, kept: &[&CheckedMeeting], company: &Company) {
    assert_eq!(read.meetings.len(), kept.len(), "a meeting is lost");
    for (meeting, kept) in read.meetings.iter().zip(kept) {
        let file = khairan_file::read(kept.file_for_tests(), &company.rules).expect("a file that is kept is not read");
        assert!(same(meeting, &file.meetings[0]), "what is kept of a meeting is not what was read");
        let alone = Manifest { kind: KIND_MEETING.into(), meetings: vec![meeting.share_id.clone()], ..read.manifest.clone() };
        assert_eq!(file.manifest, alone, "what is kept of the manifest is not what was read");
    }
}

pub(crate) fn same_template(read: &SharedFile, kept: &[u8], company: &Company) {
    let file = khairan_file::read(kept, &company.rules).expect("a template that is kept is not read");
    assert!(file.project == read.project, "what is kept of a template is not what was read");
    let alone = Manifest { transcript: false, meetings: vec![], ..read.manifest.clone() };
    assert_eq!(file.manifest, alone, "what is kept of the manifest is not what was read");
}

/// The meeting `before`, read once more, is `after`. Two things of a forged file still move then, neither of which the app
/// writes, and nothing else may:
///
/// - a tag that kept a `#` too many: the app's reader takes off those at the start and then the spaces, once, so
///   `# #x` gives `#x`, which gives `x`;
/// - the last digit of a number written with more digits than a time has, or a size no time has: `serde_json` reads it
///   within two of the nearest values (five million of each size tried) without its feature `float_roundtrip`.
fn same(before: &SharedMeeting, after: &SharedMeeting) -> bool {
    let apart = |meeting: &SharedMeeting| {
        let (mut meeting, mut numbers) = (meeting.clone(), vec![]);
        for sentence in &mut meeting.segments {
            numbers.extend([sentence.t0.take(), sentence.t1.take()]);
        }
        numbers.extend(meeting.notes.iter_mut().map(|note| note.at_s.take()));
        (std::mem::take(&mut meeting.tags), numbers, meeting)
    };
    let ((tags, numbers, before), (tags_after, numbers_after, after)) = (apart(before), apart(after));
    let close = |(before, after): (&Option<f64>, &Option<f64>)| match (before, after) {
        (Some(before), Some(after)) => before.to_bits().abs_diff(after.to_bits()) <= 2,
        (before, after) => before == after,
    };
    before == after
        && (tags == tags_after || read_once_more(&tags) == tags_after)
        && numbers.len() == numbers_after.len()
        && numbers.iter().zip(&numbers_after).all(close)
}

/// Tags that were read already: those that start with a `#` still lose it, and go when nothing is left or when another
/// comes before that is the same but for the case.
fn read_once_more(tags: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let tags = tags.iter().map(|tag| if tag.starts_with('#') { tag.trim_start_matches('#').trim() } else { tag });
    tags.filter(|tag| !tag.is_empty() && seen.insert(tag.to_lowercase())).map(str::to_owned).collect()
}

fn only_what_is_listed(bytes: &[u8], meetings: &[String], project: bool) {
    let names = layout::names(bytes).unwrap_or_else(|why| panic!("G1: {why}"));
    let found: BTreeSet<_> = names.iter().map(|name| String::from_utf8_lossy(name).into_owned()).collect();
    assert_eq!(found.len(), names.len(), "G1: an entry given twice");
    let mut expected: BTreeSet<_> = meetings.iter().map(|id| format!("meetings/{id}.json")).collect();
    expected.insert("manifest.json".into());
    expected.extend(project.then(|| "project.json".into()));
    assert!(found == expected, "G1: an entry that the manifest does not list");
}

/// What the store is told beside the file is what the file says. When the meeting was over is not looked at: without an
/// end, it is worked out from the sentences.
fn told(facts: &MeetingFacts, share_id: Id, manifest: &Value, meeting: &Value) {
    let time = |value: &Value| value.as_str().map(|text| Time::from_rfc3339(text).expect("a date"));
    assert_eq!(facts.share_id, share_id, "the store is told of another meeting");
    assert_eq!(Value::Bool(facts.transcript), manifest["transcript"], "the store is told something else of the transcript");
    let dates = [Some(facts.exported_at), facts.started_at, facts.ended_at];
    let said = [&manifest["exported_at"], &meeting["started_at"], &meeting["ended_at"]].map(time);
    assert_eq!(dates, said, "the store is told other dates");
}

/// The bytes of a file that is kept: read as JSON, so that what the reader passes over is seen. Gives its manifest and its
/// meetings.
fn kept(bytes: &[u8], kind: &str, meetings: &[Id], company: &Company, most_bytes: usize) -> (Value, Vec<Value>) {
    assert!(bytes.len() <= most_bytes, "a file is kept that is over the limit");
    let meetings: Vec<_> = meetings.iter().map(ToString::to_string).collect();
    only_what_is_listed(bytes, &meetings, kind == KIND_PROJECT);

    let manifest = entry(bytes, "manifest.json", MANIFEST);
    assert_eq!(manifest["kind"], kind);
    assert_eq!(manifest["meetings"], serde_json::json!(meetings));
    let exported_at = manifest["exported_at"].as_str().and_then(Time::from_rfc3339).expect("a date");
    assert!(exported_at <= now().plus(Duration::from_secs(300)), "a file is kept that is dated ahead");
    let ticked = manifest["transcript"] == true;
    assert!(company.transcripts || !ticked, "G4: a transcript is kept where they are forbidden");
    if kind == KIND_PROJECT {
        let project = entry(bytes, "project.json", PROJECT);
        assert_eq!(project["template"]["confidential"], false, "G3: a confidential template is kept");
    }
    let read = |id: &String| {
        let meeting = entry(bytes, &format!("meetings/{id}.json"), MEETING);
        assert_eq!(meeting["share_id"], **id);
        enters(&meeting, ticked, company);
        meeting
    };
    let meetings = meetings.iter().map(read).collect();
    (manifest, meetings)
}

/// G3 and G4, for one meeting.
fn enters(meeting: &Value, ticked: bool, company: &Company) {
    let excluded = company.excludes && excluded(meeting["title"].as_str().expect("a title"));
    assert!(!excluded, "G3: a meeting of an excluded title");
    let held = TRANSCRIPT.iter().any(|field| meeting[field].as_array().is_some_and(|list| !list.is_empty()));
    assert!(!held || (ticked && company.transcripts), "G4: a transcript that is not ticked, or is forbidden");
}

/// The title holds a word of [`EXCLUDED`], without case or accents.
fn excluded(title: &str) -> bool {
    let title = folded(title);
    EXCLUDED.iter().any(|word| title.contains(&folded(word)))
}

/// Lower case, without the usual accents, in one character with their letter or after it. The server's rule knows every
/// letter of Unicode. This one knows less on purpose: a title it finds excluded is excluded, whoever reads it.
fn folded(text: &str) -> String {
    let accents = [("àáâãäå", 'a'), ("èéêë", 'e'), ("ìíîï", 'i'), ("ñ", 'n'), ("òóôõö", 'o'), ("ùúûü", 'u'), ("ýÿ", 'y')];
    let letters = text.chars().flat_map(char::to_lowercase).filter(|letter| !('\u{300}'..='\u{36f}').contains(letter));
    letters.map(|letter| accents.iter().find(|(with, _)| with.contains(letter)).map_or(letter, |(_, without)| *without)).collect()
}

fn text(bytes: &[u8], name: &str) -> String {
    #[expect(clippy::disallowed_methods, reason = "looks at what the server wrote")]
    let mut zip = ZipArchive::new(Cursor::new(bytes)).expect("an archive");
    let mut text = String::new();
    zip.by_name(name).expect("the entry").read_to_string(&mut text).expect("a text");
    text
}

/// The entry, which has no field but those.
fn entry(bytes: &[u8], name: &str, fields: &str) -> Value {
    let value: Value = serde_json::from_str(&text(bytes, name)).expect("JSON");
    let mut left = vec![&value];
    while let Some(value) = left.pop() {
        if let Value::Object(object) = value {
            assert!(object.keys().all(|key| fields.split(' ').any(|field| field == key)), "G1: a field that the format does not have");
            left.extend(object.values());
        } else if let Value::Array(list) = value {
            left.extend(list);
        }
    }
    value
}

/// One file for all: made anew each time, it would be most of what a target does.
static ON_DISK: LazyLock<Mutex<File>> = LazyLock::new(|| {
    let path = std::env::temp_dir().join(format!("khairan-fuzz-{}", std::process::id()));
    let file = File::options().read(true).write(true).create_new(true).open(&path).expect("a file");
    std::fs::remove_file(path).expect("its name is removed");
    Mutex::new(file)
});

/// Moving a meeting looks at its title again, in the file that is kept: it finds what the upload did.
fn title_enters(bytes: &[u8], company: &Company) {
    let mut file = ON_DISK.lock().expect("one thread");
    file.set_len(0).expect("an empty file");
    file.rewind().expect("its start");
    file.write_all(bytes).expect("a file on the disk");
    file.rewind().expect("its start");
    let enters = khairan_file::title_enters(file.try_clone().expect("the same file"), &company.rules);
    assert!(enters.expect("the title is found"), "a title that was taken is refused when the meeting moves");
}

#[cfg(test)]
mod tests {
    use std::panic::AssertUnwindSafe;

    use khairan_format::{FORMAT, VERSION};

    use super::*;
    use crate::made::from_texts;
    use crate::{BETWEEN, COMPANIES};

    fn read(tags: &[&str], t0: f64) -> SharedMeeting {
        let sentence = serde_json::json!({ "ts": "2026-02-01T10:00:00Z", "t0": t0, "speaker": "Ada Example", "text": "A kite." });
        let id = "00000000-0000-4000-8000-000000000001";
        let meeting = serde_json::json!({
            "share_id": id, "title": "Kite", "started_at": "2026-02-01T10:00:00Z", "tags": tags, "segments": [sentence],
            "summary": { "markdown": "A kite.", "provider": "invented", "model": "invented" }, "chapters": [{ "segment": 0, "title": "Kite" }],
        });
        serde_json::from_value(meeting).expect("a meeting")
    }

    #[test]
    fn a_tag_loses_the_hash_it_kept_and_nothing_else_moves() {
        let before = read(&["#x", "# #y", "X", "#", "z"], 1.5);
        for after in [&["#x", "# #y", "X", "#", "z"][..], &["x", "#y", "z"]] {
            assert!(same(&before, &read(after, 1.5)), "{after:?}");
        }
        for after in [&["x", "y", "z"][..], &["x", "#y"], &["x", "z", "#y"], &["x", "#y", "Z"], &["x", "#y", "X", "z"], &[]] {
            assert!(!same(&before, &read(after, 1.5)), "{after:?}");
        }
    }

    /// What a check says of a meeting the store would keep; nothing when it finds nothing.
    fn said(facts: MeetingFacts, bytes: &[u8], asked: &Asked) -> Option<String> {
        let kept = CheckedMeeting::for_tests(facts, bytes.to_vec());
        let stopped = std::panic::catch_unwind(AssertUnwindSafe(|| meeting(&kept, &COMPANIES[0], asked))).err()?;
        let text = stopped.downcast_ref::<String>().cloned();
        text.or_else(|| stopped.downcast_ref::<&str>().map(|text| (*text).to_owned()))
    }

    /// The request for a meeting, and a file of it as somebody sends it: its JSON is not spelled as the server does.
    fn sent(content: &SharedMeeting) -> (Asked, Vec<u8>) {
        let manifest = serde_json::json!({
            "format": FORMAT, "version": VERSION, "kind": KIND_MEETING, "exported_at": "2026-02-01T11:00:00Z", "transcript": true,
            "meetings": [content.share_id],
        });
        let texts = [manifest.to_string().into_bytes(), serde_json::to_vec_pretty(content).expect("a meeting")];
        let asked = Asked { share_id: Id::parse(&content.share_id).expect("an id"), now: now(), most_bytes: 1 << 20 };
        (asked, from_texts(&texts.join(BETWEEN)))
    }

    fn taken(content: &SharedMeeting) -> (Asked, MeetingFacts, Vec<u8>) {
        let (asked, sent) = sent(content);
        let taken = khairan_file::check_meeting(sent, &COMPANIES[0].rules, &asked).expect("a file that is right");
        (asked, taken.facts_for_tests(), taken.file_for_tests().to_vec())
    }

    #[test]
    fn a_kept_file_sent_again_moves_by_a_tag_and_by_nothing_else() {
        for tags in [&["x"][..], &["# #x"], &["# # #x"], &["# #x", "x", "# #"]] {
            let (asked, facts, bytes) = taken(&read(tags, 1.5));
            assert_eq!(said(facts, &bytes, &asked), None, "{tags:?}");
        }

        let (asked, facts, bytes) = taken(&read(&["x"], 1.5));
        // Another date of the first entry, in both of its headers.
        let mut dated = bytes.clone();
        let directory = dated.windows(4).position(|bytes| bytes == b"PK\x01\x02").expect("a directory");
        for at in [12, directory + 14] {
            dated[at] ^= 1;
        }
        // The same meeting, spelled otherwise.
        let (_, spelled) = sent(&read(&["x"], 1.5));
        for (other, what) in
            [(dated, "gives another file"), (sent(&SharedMeeting { title: "Kite ".into(), ..read(&["x"], 1.5) }).1, "changes")]
        {
            let why = said(facts, &other, &asked).expect("it is found");
            assert!(why.contains(what), "{why}");
        }
        for (before, after) in [(&bytes, &spelled), (&spelled, &bytes)] {
            let why = std::panic::catch_unwind(|| moved(before, after, asked.share_id, &COMPANIES[0]));
            assert!(why.is_err(), "a server that spells the same meeting in two ways is found");
        }
    }

    #[test]
    fn a_text_is_spelled_in_one_way_but_for_what_a_number_reads_as() {
        let expected = r#"{"text":"a \"1.5\" \\","t0":1.5,"t1":null,"at_s":-2e-7,"segment":3}"#;
        assert!(spelled_as(expected, expected));
        assert!(spelled_as(&expected.replace(":1.5", ":1.5000000000000002"), expected));
        for (from, to) in [
            (":1.5", ":1.50"),
            (":1.5", ": 1.5"),
            (":1.5", ":1"),
            (":3", ":4"),
            (":3", ":3.0"),
            ("\"1.5", "\"1.6"),
            ("2e-7", "0.0000002"),
            ("null", "1.5"),
            ("a ", "a  "),
        ] {
            assert!(!spelled_as(&expected.replace(from, to), expected), "{to}");
        }
    }

    #[test]
    fn what_the_store_is_told_is_what_the_file_says() {
        let (asked, facts, bytes) = taken(&read(&["x"], 1.5));
        let why = said(MeetingFacts { transcript: false, ..facts }, &bytes, &asked).expect("a wrong fact is found");
        assert!(why.contains("something else of the transcript"), "{why}");
        let why = said(MeetingFacts { ended_at: Some(now()), ..facts }, &bytes, &asked).expect("a wrong date is found");
        assert!(why.contains("other dates"), "{why}");
    }

    #[test]
    fn a_title_is_excluded_without_case_or_accents() {
        for title in ["Zephyr", "le ZÉPHYR", "ze\u{301}phy\u{308}r", "Remuneration", "RE\u{301}MUNÉRATION 2026", "rèmünêrâtîôñ"] {
            assert!(excluded(title), "{title}");
        }
        for title in ["", "zephy", "ze phyr", "remunerate", "Kite"] {
            assert!(!excluded(title), "{title}");
        }
    }

    #[test]
    fn a_number_moves_by_its_last_digit_at_most() {
        let moved = |steps: u64| f64::from_bits(1234.5_f64.to_bits() + steps);
        let before = read(&[], moved(0));
        assert!(same(&before, &read(&[], moved(2))) && same(&read(&[], moved(2)), &before));
        assert!(!same(&before, &read(&[], moved(3))) && !same(&before, &read(&[], 1234.501)));
        let mut without = before.clone();
        without.segments[0].t0 = None;
        assert!(!same(&before, &without));
    }
}
