//! Sharing a whole project in one file, and reading its template back, through the real service on a loopback
//! port. What is refused of a meeting alone is in `upload.rs`: here, that a project goes through the same.
#![cfg(test)]

mod common;
#[path = "common/files.rs"]
mod files;
#[path = "common/sharing.rs"]
mod sharing;

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::Duration;

use files::{Archive, bare, full, manifest, meeting_file, project, project_file, sound, zip_of};
use khairan_format::limits::MAX_FILE_BYTES;
use khairan_format::{KIND_PROJECT, Manifest, SharedMeeting, SharedProject, VERSION, write};
use khairan_server::http::Limits;
use khairan_server::khairan_file::{self, UploadRules};
use khairan_server_store::{Id, Right, Role, StorageLimits, Time};
use serde_json::{Value, json};
use sharing::*;
use tokio::io::AsyncWriteExt as _;
use tokio::time::sleep;

impl World {
    fn whole(&self) -> String {
        format!("/api/v1/projects/{}/file", self.project)
    }

    async fn share_all(&self, who: &Person, file: &[u8]) -> Answer {
        self.put(who, &self.whole(), "", file).await
    }

    async fn template(&self, who: &Person) -> Answer {
        self.call(who, "GET", &self.whole()).await
    }

    /// The rows, the events about content, and the files on the disk, whole or not.
    fn everything(&self) -> BTreeMap<String, Vec<String>> {
        let (db, mut all) = (self.database(), BTreeMap::new());
        for (what, sql) in [
            ("meetings", "SELECT id || project_id || file_hash || exported_at FROM shared_meeting ORDER BY id"),
            ("templates", "SELECT project_id || file_hash FROM project_template ORDER BY 1"),
            ("events", "SELECT action FROM audit_event WHERE action LIKE 'meeting_%' OR action LIKE 'template_%' ORDER BY seq"),
        ] {
            let rows = db.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<Vec<String>, _>>();
            all.insert(what.to_owned(), rows.unwrap());
        }
        let files = std::fs::read_dir(self.folder.0.join("data").join("files")).unwrap();
        let mut files: Vec<_> = files.map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        files.sort();
        all.insert("files".to_owned(), files);
        all
    }

    /// The project as the sync tells somebody who has not asked yet, and the `ETag` of the whole.
    async fn synced(&self, subject: &'static str) -> (Value, String) {
        // Who asks is subscribed first.
        self.listed(subject).await;
        let person = self.data.run(move |store| Ok(sign_in(store, subject))).await.unwrap();
        let answer = self.call(&person, "GET", "/api/v1/sync").await;
        (answer.json()["projects"][0].clone(), answer.header("etag").unwrap().to_owned())
    }

    /// Ada leaves the project to Zoe, and is only `role` in it.
    async fn ada_becomes(&self, role: Role) {
        let (ada, zoe, project) = (self.ada.actor, self.zoe.actor, self.project);
        let changed = self.data.run(move |store| {
            store.transaction(Time::now(), |tx| {
                tx.authorize(&ada, project, Right::Manage)?.grant(zoe.person, Role::Owner)?;
                tx.authorize(&zoe, project, Right::Manage)?.grant(ada.person, role)
            })
        });
        changed.await.unwrap();
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", khairan_server_store::FileHash::of(bytes))
}

/// The statuses of the meetings, in the order of the answer.
#[track_caller]
fn statuses(answer: &Answer, template: &str) -> Vec<String> {
    let body = answer.json();
    assert_eq!((answer.status, body["template"].as_str()), (200, Some(template)), "{body}");
    body["meetings"].as_array().unwrap().iter().map(|one| one["status"].as_str().unwrap().to_owned()).collect()
}

fn with_context(context: &str) -> SharedProject {
    let mut project = project();
    project.template.context = context.to_owned();
    project
}

/// The file of a project, by its manifest.
fn listing(listed: &Manifest, meetings: &[SharedMeeting]) -> Vec<u8> {
    write(listed, Some(&project()), meetings).unwrap()
}

/// A project made to be linked again and again: each file changes when its meetings took place, so that links fall
/// and others are made, each of them an event. What a person's files write in a day is bounded, and the others go on.
#[tokio::test]
async fn a_project_sent_again_and_again_to_fill_the_log_is_stopped() {
    let limits = Limits { events_written: 200, ..Limits::default() };
    let world = World::with(Setup { limits, ..Setup::default() }).await;
    let file = |turn: u32| {
        // Four groups of ten, mixed at each turn.
        let meetings: Vec<_> = (0..40)
            .map(|n| {
                let day = 1 + if turn.is_multiple_of(2) { n / 10 } else { n % 4 };
                let [started_at, ended_at] = [9, 10].map(|hour| Some(format!("2026-03-{day:02}T{hour:02}:00:00Z")));
                SharedMeeting { started_at: started_at.unwrap(), ended_at, ..full(n + 1) }
            })
            .collect();
        project_file(&hour(10 + turn), &project(), &meetings)
    };
    let events =
        || -> i64 { world.database().query_row("SELECT count(*) FROM audit_event WHERE actor IS NOT NULL", [], |r| r.get(0)).unwrap() };
    let (before, mut taken) = (events(), 0);
    let refused = loop {
        let answer = world.share_all(&world.bob, &file(taken)).await;
        if answer.status != 200 {
            break answer;
        }
        taken += 1;
        assert!(taken < 5, "nothing stops it");
    };
    refused.refused(429, "rate_limited");
    assert!((1..=24 * 3600).contains(&refused.header("retry-after").unwrap().parse::<u64>().unwrap()));
    // The last file goes past the bound: forty meetings, and five links at most of each, before and after.
    assert!((200..200 + 40 + 2 * 100 + 1).contains(&(events() - before)), "{taken} files, {} events", events() - before);
    assert_eq!(world.told_of("events_written"), [world.bob.id()]);
    // One meeting alone is refused too, and so is a move; the others share, and he reads.
    let one = written(&hour(23), full(1));
    world.share(&world.bob, 1, &one).await.refused(429, "rate_limited");
    world.share(&world.ada, 1, &one).await.shared("created");
    assert_eq!(world.call(&world.bob, "GET", "/api/v1/projects").await.status, 200);
    world.passed.store(24 * 3600, Ordering::SeqCst);
    world.share(&world.bob, 1, &one).await.shared("updated");
}

/// The largest is looked at last, and that does not show.
#[tokio::test]
async fn a_project_is_answered_in_the_order_of_its_file() {
    let world = World::new().await;
    let long = |n| SharedMeeting { title: "An invented review.".repeat(10), ..full(n) };
    let answer = world.share_all(&world.ada, &project_file(&hour(10), &project(), &[full(5), long(3), full(4), bare(1)])).await;
    assert_eq!(statuses(&answer, "taken"), ["created"; 4]);
    let of = |name: &str| answer.json()["meetings"].as_array().unwrap().iter().map(|one| one[name].clone()).collect::<Vec<_>>();
    assert_eq!(of("share_id"), [5, 3, 4, 1].map(files::id));
    let alone = [full(5), long(3), full(4)].map(|meeting| digest(&written(&hour(10), meeting)));
    assert_eq!(of("etag")[..3], alone);
}

#[tokio::test]
async fn a_project_is_shared_whole_and_answered_meeting_by_meeting() {
    let world = World::new().await;
    world.share(&world.bob, 2, &written(&hour(9), full(2))).await.shared("created");
    let bobs = world.listed("cleo").await[0]["id"].clone();
    let file = project_file(&hour(10), &project(), &[full(1), full(2), full(3)]);
    let answer = world.share_all(&world.ada, &file).await;
    assert_eq!(answer.header("content-type"), Some("application/json"));
    let body = answer.json();
    let expected: Vec<_> = (1..=3)
        .map(|n| {
            json!({ "id": body["meetings"][n - 1]["id"], "share_id": files::id(n), "status": "created",
                    "etag": digest(&written(&hour(10), full(n))), "same_as": if n == 2 { json!([bobs]) } else { json!([]) } })
        })
        .collect();
    assert_eq!(body, json!({ "template": "taken", "meetings": expected }));
    for n in 1..=3 {
        let stored = world.stored(&world.cleo, body["meetings"][n - 1]["id"].as_str().unwrap()).await;
        assert_eq!(stored.body, written(&hour(10), full(n)), "as if it had been sent alone");
    }

    // Again, then with one that changed and one that is new.
    assert_eq!(statuses(&world.share_all(&world.ada, &file).await, "taken"), ["unchanged"; 3]);
    let later = project_file(&hour(10), &project(), &[full(1), full(4)]);
    assert_eq!(statuses(&world.share_all(&world.ada, &later).await, "taken"), ["unchanged", "created"]);
    let later = project_file(&hour(11), &project(), &[full(1), full(5)]);
    assert_eq!(statuses(&world.share_all(&world.ada, &later).await, "taken"), ["updated", "created"]);
    // What it does not hold stays.
    assert_eq!(world.listed("cleo").await.len(), 6);
    let ada = world.ada.actor.person.to_string();
    let events = world.events();
    assert_eq!(events.iter().filter(|(_, by)| *by == ada).count(), 3 + 3 + 2 + 2, "an event each: {events:?}");
}

/// What one route kept, the other knows as the same, whatever hid in the file that was sent.
#[tokio::test]
async fn a_meeting_is_unchanged_from_one_route_to_the_other() {
    let world = World::new().await;
    let first = world.share(&world.ada, 1, &written(&hour(10), full(1))).await.shared("created");
    let whole = project_file(&hour(10), &project(), &[full(1), full(2)]);
    let answer = world.share_all(&world.ada, &whole).await;
    assert_eq!(statuses(&answer, "taken"), ["unchanged", "created"]);
    let meetings = answer.json()["meetings"].clone();
    assert_eq!((&meetings[0]["id"], &meetings[0]["etag"]), (&first["id"], &first["etag"]));
    let second = world.share(&world.ada, 2, &written(&hour(10), full(2))).await.shared("unchanged");
    assert_eq!((&second["id"], &second["etag"]), (&meetings[1]["id"], &meetings[1]["etag"]));

    // Without a transcript as well, which the file says for all of its meetings at once.
    let listed = Manifest { exported_at: hour(10), ..manifest(KIND_PROJECT, vec![files::id(3)]) };
    assert_eq!(statuses(&world.share_all(&world.ada, &listing(&listed, &[bare(3)])).await, "taken"), ["created"]);
    world.share(&world.ada, 3, &written(&hour(10), bare(3))).await.shared("unchanged");

    let before = world.everything();
    for (what, hidden) in hidden_in_a_project() {
        assert!(hidden.len() > whole.len(), "{what}");
        assert_eq!(statuses(&world.share_all(&world.ada, &hidden).await, "taken"), ["unchanged"; 2], "{what}");
        let after = world.everything();
        assert_eq!((&after["files"], &after["meetings"], &after["templates"]), {
            (&before["files"], &before["meetings"], &before["templates"])
        });
    }
}

/// The project of two full meetings with sound where the reader passes over it, or ids in another form.
fn hidden_in_a_project() -> Vec<(&'static str, Vec<u8>)> {
    let clean = Archive::of(&project_file(&hour(10), &project(), &[full(1), full(2)]));
    let hidden = sound(b"OggS\0\x02");
    let behind = |n: usize| {
        let mut file = clean.clone();
        file.entries[n].data.extend(&hidden);
        file.bytes()
    };
    let unknown = |ids: [String; 2]| {
        let listed = Manifest { exported_at: hour(10), ..files::ticked(manifest(KIND_PROJECT, ids.to_vec())) };
        let mut template = serde_json::to_value(project()).unwrap();
        template["template"]["recording"] = Value::from(hidden.clone());
        let mut entries = vec![
            ("manifest.json".to_owned(), serde_json::to_vec_pretty(&listed).unwrap()),
            ("project.json".to_owned(), serde_json::to_vec(&template).unwrap()),
        ];
        for (n, id) in (1..).zip(ids) {
            let mut content = serde_json::to_value(full(n)).unwrap();
            (content["recording"], content["share_id"]) = (Value::from(hidden.clone()), json!(id));
            entries.push((format!("meetings/{}.json", files::id(n)), serde_json::to_vec(&content).unwrap()));
        }
        zip_of(&entries.iter().map(|(name, content)| (name.as_str(), content.as_slice())).collect::<Vec<_>>())
    };
    let other_form = [1, 2].map(|n| format!("urn:uuid:{}", files::id(n).to_uppercase()));
    vec![
        ("behind the template", behind(1)),
        ("behind a meeting", behind(3)),
        ("in a field", unknown([1, 2].map(files::id))),
        ("ids in another form", unknown(other_form)),
    ]
}

/// Ada has a project here, with a template; then she sends each of these, where the last thing is at fault.
async fn refused_whole(world: &World, files: Vec<(&str, Vec<u8>, u16, &str, &str)>) {
    statuses(&world.share_all(&world.ada, &project_file(&hour(8), &with_context("Kept"), &[bare(1)])).await, "taken");
    let before = world.everything();
    for (what, file, status, code, rule) in files {
        world.passed.fetch_add(60, Ordering::SeqCst);
        let counted = world.refused_by(rule).await;
        let answer = world.share_all(&world.ada, &file).await;
        assert_eq!((answer.status, answer.json()["error"]["code"].as_str()), (status, Some(code)), "{what}");
        let said = String::from_utf8_lossy(&answer.body).into_owned();
        assert!(!MARKS.iter().any(|mark| said.contains(mark)), "{what}: {said}");
        let line = world.last_line();
        assert_eq!((line["rule"].as_str(), line["status"].as_u64()), (Some(rule), Some(status.into())), "{what}: {line}");
        assert_eq!(world.refused_by(rule).await, counted + 1, "{what}");
        assert_eq!(world.everything(), before, "{what}");
    }
    let lines = world.lines.lock().unwrap().join("\n");
    assert!(!MARKS.iter().any(|mark| lines.contains(mark)), "{lines}");
}

/// Guarantees G1, G3 and G4, through the route.
#[tokio::test]
async fn a_project_is_held_to_what_a_meeting_is() {
    let world = World::new().await;
    let good = project_file(&hour(10), &project(), &[full(1), full(2), full(3)]);
    let parts = Archive::of(&good);
    let behind = Archive { after: sound(b"ID3"), ..parts.clone() }.bytes();
    let unlisted = parts.with(&format!("meetings/{}.json", files::id(4)), &serde_json::to_vec(&full(4)).unwrap()).bytes();
    let mut missing = parts.clone();
    missing.entries.pop();
    let mut damaged = parts.clone();
    damaged.entries[4].data.truncate(20);
    let ids = |all: &[usize]| all.iter().map(|n| files::id(*n)).collect::<Vec<_>>();
    let listed = Manifest { exported_at: hour(10), ..manifest(KIND_PROJECT, ids(&[1, 2, 3])) };
    let mut confidential = project();
    confidential.template.confidential = true;
    let titled = titled(3, &format!("The {} review", EXCLUDED.to_uppercase()));
    let newer = Manifest { version: VERSION + 1, ..listed.clone() };
    let all = [bare(1), bare(2), bare(3)];
    // By hand: the app's writer refuses what its reader does.
    let of = |listed: &Manifest, last: &Value| {
        let text = |value: &Value| serde_json::to_vec(value).unwrap();
        let (one, two) = (json!(bare(1)), json!(bare(2)));
        let names = [1, 2, 3].map(|n| format!("meetings/{}.json", files::id(n)));
        zip_of(&[
            ("manifest.json", &text(&json!(listed))),
            ("project.json", &text(&json!(project()))),
            (&names[0], &text(&one)),
            (&names[1], &text(&two)),
            (&names[2], &text(last)),
        ])
    };
    let mut untitled = json!(bare(3));
    untitled.as_object_mut().unwrap().remove("title");
    let twice = of(&Manifest { meetings: ids(&[1, 2, 3, 3]), ..listed.clone() }, &json!(bare(3)));
    refused_whole(
        &world,
        vec![
            ("a recording", parts.with("recording.ogg", &sound(b"OggS")).bytes(), 422, "invalid_file", "unexpected_content"),
            ("one behind the archive", behind, 422, "invalid_file", "unexpected_content"),
            ("a meeting that is not listed", unlisted, 422, "invalid_file", "unexpected_content"),
            ("a confidential project", write(&listed, Some(&confidential), &all).unwrap(), 422, "confidential", "confidential"),
            ("an excluded title", listing(&listed, &[bare(1), bare(2), titled]), 422, "excluded_title", "excluded_title"),
            ("a transcript not ticked", listing(&listed, &[bare(1), bare(2), full(3)]), 422, "invalid_file", "transcript_not_ticked"),
            ("a password", khairan_format::protect(&good, "an invented password").unwrap(), 422, "protected_file", "protected"),
            ("a newer format", listing(&newer, &all), 422, "unsupported_format", "newer_format"),
            ("a meeting file", meeting_file(full(1)), 422, "invalid_file", "not_a_project"),
            ("a meeting that is missing", missing.bytes(), 422, "invalid_file", "invalid"),
            ("a meeting that does not open", damaged.bytes(), 422, "invalid_file", "invalid"),
            ("a meeting without a title", of(&listed, &untitled), 422, "invalid_file", "invalid"),
            ("another meeting under its name", of(&listed, &json!(bare(4))), 422, "invalid_file", "invalid"),
            ("a meeting listed twice", twice, 422, "invalid_file", "invalid"),
            ("half a file", good[..good.len() / 2].to_vec(), 422, "invalid_file", "invalid"),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_server_without_transcripts_takes_a_project_without_them() {
    let world = World::with(Setup { transcripts_allowed: false, ..Setup::default() }).await;
    let listed = manifest(KIND_PROJECT, vec![files::id(2), files::id(3)]);
    let said = listing(&files::ticked(listed.clone()), &[bare(2), bare(3)]);
    refused_whole(
        &world,
        vec![
            ("ticked", project_file(&hour(10), &project(), &[bare(2), full(3)]), 422, "transcript_forbidden", "transcript_forbidden"),
            ("not ticked", listing(&listed, &[bare(2), full(3)]), 422, "transcript_forbidden", "transcript_forbidden"),
            ("said and absent", said, 422, "transcript_forbidden", "transcript_forbidden"),
        ],
    )
    .await;
    statuses(&world.share_all(&world.ada, &listing(&listed, &[bare(2), bare(3)])).await, "taken");
}

/// The clock is what is said only when nothing else is wrong, however far ahead it is.
#[tokio::test]
async fn a_project_by_a_clock_that_is_ahead_is_refused_whole() {
    let world = World::new().await;
    let mut files = Vec::new();
    // The first is some minutes ahead still once the time of each file has passed.
    for seconds in [1_100, 23 * 3600, 25 * 3600, 24 * 20_000 * 3600] {
        let date = rfc3339(seconds);
        let titled = titled(3, &format!("The {EXCLUDED} review"));
        let excluded = project_file(&date, &project(), &[full(2), titled]);
        // The same clock dated the check of an action.
        let mut checked = full(3);
        checked.actions[0].check.as_mut().unwrap().checked_at.clone_from(&date);
        // By hand: a date too far ahead is one the app's writer refuses.
        let meetings = [full(2), checked];
        files.extend([
            ("two meetings", hand_made(&date, &project(), &meetings), 422, "clock_ahead", "clock_ahead"),
            ("no meeting", hand_made(&date, &project(), &[]), 422, "clock_ahead", "clock_ahead"),
            ("an excluded title as well", excluded, 422, "excluded_title", "excluded_title"),
        ]);
    }
    refused_whole(&world, files).await;
}

/// A project file that the app's writer does not look at, and might refuse.
fn hand_made(exported_at: &str, project: &SharedProject, meetings: &[SharedMeeting]) -> Vec<u8> {
    let listed = manifest(KIND_PROJECT, meetings.iter().map(|one| one.share_id.clone()).collect());
    let listed = Manifest { exported_at: exported_at.to_owned(), ..files::ticked(listed) };
    let mut entries = vec![
        ("manifest.json".to_owned(), serde_json::to_vec(&listed).unwrap()),
        ("project.json".to_owned(), serde_json::to_vec(project).unwrap()),
    ];
    entries.extend(meetings.iter().map(|one| (format!("meetings/{}.json", one.share_id), serde_json::to_vec(one).unwrap())));
    zip_of(&entries.iter().map(|(name, content)| (name.as_str(), content.as_slice())).collect::<Vec<_>>())
}

/// What the store refuses for one meeting, it refuses for the whole file, whichever it is.
#[tokio::test]
async fn one_meeting_that_cannot_be_kept_refuses_the_project() {
    let world = World::new().await;
    world.share(&world.bob, 2, &written(&hour(11), full(2))).await.shared("created");
    let bob = world.bob.actor;
    let other = world.data.run(move |store| store.transaction(Time::now(), |tx| Ok(tx.create_project(&bob, "Ocelot")?.project()))).await;
    let other = format!("/api/v1/projects/{}/meetings/{}", other.unwrap(), files::id(3));
    world.put(&world.bob, &other, "", &written(&hour(8), full(3))).await.shared("created");
    let before = world.everything();
    for (last, code) in [(2, "outdated"), (3, "conflict")] {
        for order in [[1, last], [last, 1]] {
            world.share_all(&world.bob, &project_file(&hour(10), &project(), &order.map(full))).await.refused(409, code);
            assert_eq!(world.everything(), before, "{code}");
        }
    }
    assert_eq!((world.refused_by("outdated").await, world.refused_by("conflict").await), (2, 2));
}

#[tokio::test]
async fn a_project_that_would_pass_2000_meetings_is_refused_whole() {
    let world = World::new().await;
    let (ada, project_id) = (world.ada.actor.person, world.project);
    world
        .database()
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1998)
             INSERT INTO shared_meeting SELECT printf('10000000-0000-4000-8000-%012d', i), printf('20000000-0000-4000-8000-%012d', i), '{ada}',
                    '{project_id}', '{zeroes}', 0, 0, 0, 0, NULL, NULL, NULL FROM n;",
            zeroes = "0".repeat(64),
        ))
        .unwrap();
    let before = world.everything();
    let file = |at, meetings: &[usize]| project_file(&hour(at), &project(), &meetings.iter().map(|n| full(*n)).collect::<Vec<_>>());
    world.share_all(&world.bob, &file(10, &[1, 2, 3])).await.refused(409, "limit_reached");
    assert_eq!(world.everything(), before);
    assert_eq!(statuses(&world.share_all(&world.bob, &file(10, &[1, 2])).await, "kept"), ["created"; 2]);
    // Those that are there are still updated.
    assert_eq!(statuses(&world.share_all(&world.bob, &file(11, &[1, 2])).await, "kept"), ["updated"; 2]);
}

/// Each meeting has room, and both do not: nothing is kept, and the answer says what is full.
#[tokio::test]
async fn a_project_without_room_for_all_of_it_is_refused_whole() {
    let size = u64::try_from(meeting_file(full(1)).len()).unwrap();
    let most = Some(size + size / 2);
    let storage = |project, person, server| StorageLimits { project, person, server };
    for (storage, reserve, limit, counted) in [
        (storage(most, None, None), 0, "project", "storage_project"),
        (storage(None, most, None), 0, "person", "storage_person"),
        (storage(None, None, most), 0, "server", "storage_server"),
        (storage(None, None, None), u64::MAX, "server", "disk_reserve"),
    ] {
        let world = World::with(Setup { storage, reserve, ..Setup::default() }).await;
        let before = world.everything();
        let refused = world.share_all(&world.ada, &project_file(&hour(10), &project(), &[full(1), full(2)])).await;
        refused.refused(409, "storage_full");
        assert_eq!(refused.json()["error"]["limit"], limit, "{counted}");
        assert_eq!((world.everything(), world.refused_by("storage_full").await), (before, 1), "{counted}");
        assert_eq!(world.metric(&format!("khairan_limits_reached_total{{limit=\"{counted}\"}}")).await, 1);
        // The template counts in none of them, and a disk that is nearly full refuses it as any file.
        let empty = world.share_all(&world.ada, &project_file(&hour(10), &project(), &[])).await;
        assert_eq!(empty.status, if reserve == 0 { 200 } else { 409 }, "{counted}");
        if reserve == 0 {
            statuses(&world.share_all(&world.ada, &project_file(&hour(10), &project(), &[full(1)])).await, "taken");
        }
    }
}

/// The rights come before a byte of the file, which is announced here and never sent.
#[tokio::test]
async fn who_may_not_share_a_project_is_told_before_sending_it() {
    let world = World::new().await;
    for (who, path, status, code) in [
        (&world.dan, world.whole(), 404, "not_found"),
        (&world.zoe, world.whole(), 404, "not_found"),
        (&world.ada, format!("/api/v1/projects/{}/file", files::id(404)), 404, "not_found"),
        (&world.ada, "/api/v1/projects/made-up/file".to_owned(), 404, "not_found"),
        (&world.cleo, world.whole(), 403, "forbidden"),
        (&Person { token: "made-up".to_owned(), ..world.ada.clone() }, world.whole(), 401, "unauthorized"),
    ] {
        let refused = answer(world.begin(who, "PUT", &path, "Content-Length: 1000000\r\nExpect: 100-continue\r\n").await).await;
        refused.refused(status, code);
        assert_eq!(refused.header("connection"), Some("close"), "{path}");
    }
    let announced = format!("Content-Length: {}\r\n", MAX_FILE_BYTES + 1);
    answer(world.begin(&world.ada, "PUT", &world.whole(), &announced).await).await.refused(413, "too_large");
    world.as_owner(|project| project.archive()).await;
    answer(world.begin(&world.ada, "PUT", &world.whole(), "Content-Length: 1000000\r\n").await).await.refused(409, "archived");
}

/// The rights that count are those of the transaction that writes: for the meetings, and for the template.
#[tokio::test]
async fn what_changed_while_a_project_was_sent_counts() {
    for (role, said) in [(None, Some((404, "not_found"))), (Some(Role::Reader), Some((403, "forbidden"))), (Some(Role::Contributor), None)]
    {
        let world = World::new().await;
        statuses(&world.share_all(&world.ada, &project_file(&hour(9), &with_context("Kept"), &[full(1)])).await, "taken");
        let (before, template) = (world.everything(), world.template(&world.cleo).await.body);
        let file = project_file(&hour(10), &project(), &[full(1), full(2)]);
        let (start, end) = file.split_at(file.len() / 2);
        let mut stream = world.begin(&world.ada, "PUT", &world.whole(), &format!("Content-Length: {}\r\n", file.len())).await;
        stream.write_all(start).await.unwrap();
        // Long enough to be past the first look at the rights.
        sleep(Duration::from_millis(200)).await;
        world.ada_becomes(role.unwrap_or(Role::Reader)).await;
        if role.is_none() {
            let (zoe, ada, project) = (world.zoe.actor, world.ada.actor.person, world.project);
            let removed = move |store: &khairan_server_store::Store| {
                store.transaction(Time::now(), |tx| tx.authorize(&zoe, project, Right::Manage)?.remove(ada))
            };
            world.data.run(removed).await.unwrap();
        }
        stream.write_all(end).await.unwrap();
        let answer = answer(stream).await;
        let after = world.everything();
        match said {
            Some((status, code)) => {
                answer.refused(status, code);
                assert_eq!((&after["meetings"], &after["files"]), (&before["meetings"], &before["files"]));
            }
            // A contributor by then: the meetings are shared, and the template is not theirs to set.
            None => assert_eq!(statuses(&answer, "kept"), ["updated", "created"]),
        }
        assert_eq!((&after["templates"], world.template(&world.cleo).await.body), (&before["templates"], template));
    }
}

/// The template is the owners': only their file sets or replaces it, with an event.
#[tokio::test]
async fn contributor_cannot_replace_template() {
    let world = World::new().await;
    let templates = |world: &World| world.everything()["events"].iter().filter(|action| *action == "template_taken").count();
    // There is none yet: a contributor does not set the first one either.
    let bobs = project_file(&hour(10), &with_context("As Bob would have it"), &[full(1)]);
    assert_eq!(statuses(&world.share_all(&world.bob, &bobs).await, "kept"), ["created"]);
    world.template(&world.bob).await.refused(404, "not_found");
    assert_eq!((templates(&world), world.everything()["templates"].len()), (0, 0));

    statuses(&world.share_all(&world.ada, &project_file(&hour(10), &with_context("As Ada has it"), &[])).await, "taken");
    let adas = world.template(&world.cleo).await.body;
    let (etag, files) = (world.synced("cleo").await, world.everything()["files"].clone());
    assert_eq!(statuses(&world.share_all(&world.bob, &bobs).await, "kept"), ["unchanged"]);
    statuses(&world.share_all(&world.bob, &project_file(&hour(12), &with_context("Again"), &[])).await, "kept");
    assert_eq!(world.template(&world.cleo).await.body, adas);
    assert_eq!((world.synced("cleo").await, world.everything()["files"].clone(), templates(&world)), (etag, files, 1));

    // Another owner's replaces it, and the file before it is gone.
    world.give(&world.zoe, Role::Owner).await;
    statuses(&world.share_all(&world.zoe, &project_file(&hour(11), &with_context("As Zoe has it"), &[])).await, "taken");
    let now = world.template(&world.cleo).await.body;
    assert_ne!(now, adas);
    assert_eq!((world.everything()["files"].len(), templates(&world)), (2, 2));
}

/// The app reads it as any project file, and a computer that has it asks for nothing more.
#[tokio::test]
#[expect(clippy::disallowed_methods, reason = "what the app does with it")]
async fn the_template_is_read_back_as_a_project_file_without_a_meeting() {
    let world = World::new().await;
    world.template(&world.cleo).await.refused(404, "not_found");
    let (without, before) = world.synced("cleo").await;
    assert_eq!(without["template_etag"], Value::Null);
    statuses(&world.share_all(&world.ada, &project_file(&hour(10), &project(), &[full(1)])).await, "taken");

    let given = world.template(&world.cleo).await;
    assert_eq!((given.status, given.header("content-type")), (200, Some("application/x-khairan")));
    let etag = digest(&given.body);
    assert_eq!(given.header("etag"), Some(format!("\"{etag}\"").as_str()));
    let file = khairan_format::read(&given.body).unwrap();
    assert_eq!((file.project, file.meetings), (Some(project()), vec![]));
    let listed = Manifest { exported_at: hour(10), ..manifest(KIND_PROJECT, vec![]) };
    assert_eq!(file.manifest, listed, "no transcript in it, though the meetings came with theirs");
    khairan_file::read(&given.body, &UploadRules::from(&rules_of_a_company())).unwrap();
    // `/sync` says the same, and has another `ETag` for it.
    let (with, after) = world.synced("cleo").await;
    assert_eq!(with["template_etag"], etag);
    assert_ne!(after, before);

    // Who has it already, or only asks what it is, reads nothing.
    let reads = |world: &World| world.everything()["events"].iter().filter(|action| *action == "template_fetched").count();
    assert_eq!(reads(&world), 1);
    let held = answer(world.begin(&world.cleo, "GET", &world.whole(), &format!("If-None-Match: \"{etag}\"\r\n")).await).await;
    assert_eq!((held.status, held.body.len(), held.header("etag")), (304, 0, given.header("etag")));
    let head = world.call(&world.cleo, "HEAD", &world.whole()).await;
    assert_eq!((head.status, head.body.len(), head.header("etag")), (200, 0, given.header("etag")));
    assert_eq!(reads(&world), 1);
    let other = answer(world.begin(&world.cleo, "GET", &world.whole(), "If-None-Match: \"sha256:00\"\r\n").await).await;
    assert_eq!((other.status, reads(&world)), (200, 2));

    // Not for who may not read the project, nor for who administers the server.
    for who in [&world.dan, &world.zoe] {
        world.template(who).await.refused(404, "not_found");
    }
    world.call(&world.cleo, "GET", "/api/v1/projects/made-up/file").await.refused(404, "not_found");
    assert_eq!(reads(&world), 2);
    // Sent back as it is, it is a project without a meeting.
    statuses(&world.share_all(&world.ada, &given.body).await, "taken");
    assert_eq!(world.template(&world.cleo).await.body, given.body);
}

/// What a template takes on the disk at most, which no limit counts: docs/design.md, section 4, says 250 kB.
#[tokio::test]
async fn the_longest_template_takes_so_much_and_no_more() {
    let world = World::new().await;
    // Characters of four bytes that compress badly, as many as a context may have.
    let mut state = 7_u32;
    let mut character = || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        char::from_u32(0x20000 + (state >> 15) % 0xA000).unwrap()
    };
    let context: String = (0..60_000).map(|_| character()).collect();
    statuses(&world.share_all(&world.ada, &project_file(&hour(10), &with_context(&context), &[])).await, "taken");
    let held = world.template(&world.cleo).await.body.len();
    assert!((100_000..250_000).contains(&held), "{held}");
    let longer = with_context(&(context + "x"));
    let refused = world.share_all(&world.ada, &hand_made(&hour(10), &longer, &[])).await;
    refused.refused(422, "invalid_file");
    assert_eq!(world.template(&world.cleo).await.body.len(), held);
}

/// As many meetings as a project may hold, which is as many as a file may.
#[tokio::test]
async fn the_largest_project_there_may_be_is_taken_at_once() {
    let world = World::new().await;
    let meetings: Vec<_> = (0..2_000).map(bare).collect();
    let answer = world.share_all(&world.bob, &project_file(&hour(10), &project(), &meetings)).await;
    assert_eq!(statuses(&answer, "kept"), vec!["created"; 2_000]);
    let body = answer.json();
    let ids: std::collections::HashSet<_> = body["meetings"].as_array().unwrap().iter().map(|one| one["id"].as_str().unwrap()).collect();
    assert!(ids.len() == 2_000 && ids.iter().all(|id| Id::parse(id).is_some()));
    assert_eq!(world.listed("cleo").await.len(), 2_000);
    world.share(&world.bob, 2_001, &meeting_file(bare(2_001))).await.refused(409, "limit_reached");
    world.passed.fetch_add(600, Ordering::SeqCst);
    assert_eq!(
        statuses(&world.share_all(&world.bob, &project_file(&hour(10), &project(), &meetings)).await, "kept"),
        vec!["unchanged"; 2_000]
    );
}
