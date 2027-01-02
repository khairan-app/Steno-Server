//! What the fuzz targets do with the bytes they are given, and what must be true of every file the server takes
//! (docs/design.md, section 7). `scripts/fuzz.sh` runs them.
//!
//! - [`file()`]: the bytes are the file somebody sends;
//! - [`archive()`]: they say how to put an archive together, and what to hide in it;
//! - [`text()`]: they are the texts of the entries of an archive that is otherwise right;
//! - [`content()`]: they choose a valid content, and what is wrong with it, so that the answer is known.
//!
//! Every file goes to the three functions of `khairan_file` that take one, for companies of different rules. What they
//! accept is then looked at by [`checks`], which shares no code with them but the `zip` and JSON crates.

pub mod checks;
mod layout;
mod made;

use std::sync::{Arc, LazyLock};

use khairan_format::limits::MAX_FILE_BYTES;
use khairan_format::{KIND_MEETING, SharedFile};
use khairan_server::config::Policy;
use khairan_server::http::Info;
use khairan_server::khairan_file::{self, Asked, Refused, UploadRules};
use khairan_server::team_settings;
use khairan_server_store::{CheckedMeeting, CheckedProject, Creators, Id, Rules, Time};

/// A word of each company that excludes some: a title that holds one is refused.
pub(crate) const EXCLUDED: [&str; 2] = ["zephyr", "Rémunération"];

/// A company, by what it keeps out.
#[derive(Debug)]
pub(crate) struct Company {
    pub(crate) transcripts: bool,
    pub(crate) excludes: bool,
    pub(crate) rules: UploadRules,
}

pub(crate) static COMPANIES: LazyLock<[Company; 4]> = LazyLock::new(|| {
    [(true, false), (false, true), (true, true), (false, false)].map(|(transcripts, excludes)| company(transcripts, excludes))
});

fn company(transcripts_allowed: bool, excludes: bool) -> Company {
    let (min_sync_interval_s, max_file_bytes) = (1800, 33_554_432);
    let rules = Rules {
        transcripts_allowed,
        min_sync_interval_s,
        project_creators: Creators::Everyone,
        audit_retention_days: 365,
        sign_in_days: 7,
        max_file_bytes,
        storage: Default::default(),
        allowed_groups: None,
        admin_group: None,
        team_settings: None,
    };
    let team_settings = excludes.then(|| {
        let path = std::env::temp_dir().join(format!("khairan-fuzz-{}-{transcripts_allowed}.toml", std::process::id()));
        std::fs::write(&path, format!("[privacy]\nexcluded_titles = {EXCLUDED:?}\n")).expect("the team settings are written");
        let settings = team_settings::load(&path);
        std::fs::remove_file(&path).expect("the team settings are removed");
        Arc::new(settings.expect("the team settings are right"))
    });
    let info = Info {
        rules,
        everyone_creates_projects: true,
        old_after_days: None,
        server_id: "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21".into(),
        name: "Orbis".into(),
        public_url: "https://khairan.orbis.example".into(),
        policy: Policy { transcripts_allowed, min_sync_interval_s, max_file_bytes },
        team_settings,
    };
    Company { transcripts: transcripts_allowed, excludes, rules: UploadRules::from(&info) }
}

/// The server's clock. Always the same, so that a file found one day says the same the next: the app's reader alone
/// looks at the real one, for files dated after today.
pub(crate) fn now() -> Time {
    Time::from_rfc3339("2026-02-01T12:00:00Z").expect("a time")
}

pub(crate) fn id(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// The bytes are the file. As for the two targets below, the answer is whether a company took it, which the seeds are
/// checked with.
pub fn file(data: &[u8]) -> bool {
    sent(data)
}

/// What [`archive()`] makes once, which takes seconds: not while a file is timed, since the time is the server's.
pub fn before_archive() {
    made::prepare();
}

/// The bytes say how the archive is put together.
pub fn archive(data: &[u8]) -> bool {
    sent(&made::archive(data))
}

/// The bytes are the texts of the entries, with [`BETWEEN`] between them: the manifest, `project.json` when the manifest
/// says that there is one, then the meetings.
pub fn text(data: &[u8]) -> bool {
    sent(&made::from_texts(data))
}

/// What stands between two entries of [`text()`].
pub const BETWEEN: &[u8] = b"\n====\n";

/// The bytes choose a content, and what is wrong with it.
pub fn content(data: &[u8]) {
    let Ok(made) = made::content(data) else { return };
    let (company, most_bytes) = (&COMPANIES[made.company], made.most_bytes);
    let bytes = || made.bytes.clone();
    let (right, wrong) = if made.meeting {
        let asked = Asked { share_id: Id::parse(&made.asked).expect("an id"), now: now(), most_bytes };
        let taken = khairan_file::check_meeting(bytes(), &company.rules, &asked);
        let taken = taken.map(|meeting| checks::meeting(&meeting, company, &asked));
        (taken, khairan_file::check_project(bytes(), &company.rules, now(), most_bytes).err())
    } else {
        let asked = Asked { share_id: Id::parse(&id(0)).expect("an id"), now: now(), most_bytes };
        let taken = khairan_file::check_project(bytes(), &company.rules, now(), most_bytes);
        let taken = taken.map(|project| checks::project(&project, company, most_bytes));
        (taken, khairan_file::check_meeting(bytes(), &company.rules, &asked).err())
    };
    assert!(wrong.is_some(), "a file was taken where the other kind is shared");
    match (&made.wrong[..], right) {
        // It may be right, and still too large for this company.
        (_, Err(Refused::TooLarge)) if most_bytes < MAX_FILE_BYTES => {}
        ([], right) => assert_eq!(right, Ok(()), "a file with nothing wrong is refused"),
        ([why], right) => assert_eq!(right, Err(*why), "what is wrong with the file is not what the server says"),
        (several, right) => assert!(right.is_err(), "a file is taken with all of this wrong: {several:?}"),
    }
}

/// Gives the file to each function that takes one, as each company does.
fn sent(bytes: &[u8]) -> bool {
    let mut taken = false;
    for company in &*COMPANIES {
        let read = khairan_file::read(bytes, &company.rules);
        if let Ok(file) = &read {
            checks::read(bytes, file, company);
        }
        let share_id = listed(&read).unwrap_or_else(|| Id::parse(&id(1)).expect("an id"));
        let asked = Asked { share_id, now: now(), most_bytes: MAX_FILE_BYTES };
        let meeting = khairan_file::check_meeting(bytes.to_vec(), &company.rules, &asked);
        let project = khairan_file::check_project(bytes.to_vec(), &company.rules, now(), MAX_FILE_BYTES);
        taken |= meeting.is_ok() || project.is_ok();
        both(&read, meeting, project, company, &asked);
    }
    taken
}

/// The first meeting of a file that was read.
fn listed(read: &Result<SharedFile, Refused>) -> Option<Id> {
    Id::parse(read.as_ref().ok()?.manifest.meetings.first()?)
}

/// What the three functions say of one file agrees.
fn both(
    read: &Result<SharedFile, Refused>,
    meeting: Result<CheckedMeeting, Refused>,
    project: Result<CheckedProject, Refused>,
    company: &Company,
    asked: &Asked,
) {
    assert!(meeting.is_err() || project.is_err(), "one file is taken as a meeting and as a project");
    if let Ok(meeting) = meeting {
        let read = read.as_ref().expect("a meeting is taken that is not read");
        assert_eq!(read.manifest.kind, KIND_MEETING);
        checks::meeting(&meeting, company, asked);
        checks::same_meetings(read, &[&meeting], company);
    }
    if let Ok(project) = project {
        let read = read.as_ref().expect("a project is taken that is not read");
        checks::project(&project, company, asked.most_bytes);
        let (template, meetings) = project.files_for_tests();
        checks::same_template(read, template, company);
        checks::same_meetings(read, &meetings.iter().collect::<Vec<_>>(), company);
    }
}
