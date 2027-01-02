//! Moving a meeting to another project, through the real service on a loopback port: who may, every refusal of the
//! contract, and what the sync of each project then says.
#![cfg(test)]

mod common;
#[path = "common/files.rs"]
mod files;
#[path = "common/sharing.rs"]
mod sharing;

use files::{bare, full, meeting_file};
use khairan_server::http::Limits;
use khairan_server_store::{Id, Right, Role, StorageLimits, Store, Time};
use serde_json::{Value, json};
use sharing::*;
use tokio::io::AsyncWriteExt as _;

impl World {
    /// Another project, where Bob contributes and Dan reads.
    async fn other(&self, owner: &Person) -> Id {
        let (owner, bob, dan) = (owner.actor, self.bob.actor.person, self.dan.actor.person);
        let made = move |store: &Store| {
            store.transaction(Time::now(), |tx| {
                let project = tx.create_project(&owner, "Ocelot")?.project();
                for (who, role) in [(bob, Role::Contributor), (dan, Role::Reader)] {
                    tx.authorize(&owner, project, Right::Manage)?.grant(who, role)?;
                }
                Ok(project)
            })
        };
        self.data.run(made).await.unwrap()
    }

    async fn send(&self, who: &Person, entry: &str, body: &str) -> Answer {
        let headers = format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len());
        let mut stream = self.begin(who, "POST", &format!("/api/v1/meetings/{entry}/move"), &headers).await;
        stream.write_all(body.as_bytes()).await.unwrap();
        answer(stream).await
    }

    async fn take(&self, who: &Person, entry: &str, to: impl ToString) -> Answer {
        self.send(who, entry, &json!({ "project_id": to.to_string() }).to_string()).await
    }

    /// Bob's entry of this meeting.
    async fn bobs(&self, n: usize) -> String {
        self.share(&self.bob, n, &written(&hour(10), full(n))).await.shared("created")["id"].as_str().unwrap().to_owned()
    }

    fn project_of(&self, entry: &str) -> String {
        self.database().query_row("SELECT project_id FROM shared_meeting WHERE id = ?1", [entry], |r| r.get(0)).unwrap()
    }

    fn moves(&self) -> Vec<(String, String)> {
        self.events().into_iter().filter(|(action, _)| action.starts_with("meeting_moved")).collect()
    }

    /// The meetings of this project, as the sync tells a computer of this person that has not asked yet.
    async fn synced(&self, subject: &'static str, project: Id) -> Vec<Value> {
        let subscribed = move |store: &Store| {
            let person = sign_in(store, subject);
            store.transaction(Time::now(), |tx| tx.authorize(&person.actor, project, Right::Read)?.subscribe())?;
            Ok(person)
        };
        let person = self.data.run(subscribed).await.unwrap();
        let all = self.call(&person, "GET", "/api/v1/sync").await.json();
        let found = all["projects"].as_array().unwrap().iter().find(|one| one["id"] == project.to_string().as_str());
        found.unwrap()["meetings"].as_array().unwrap().clone()
    }
}

/// A meeting sent back and forth writes what its links cost each time: that counts with what the person shares.
#[tokio::test]
async fn a_meeting_moved_back_and_forth_is_stopped() {
    let limits = Limits { events_written: 10, ..Limits::default() };
    let world = World::with(Setup { limits, ..Setup::default() }).await;
    let other = world.other(&world.ada).await;
    let entry = world.bobs(1).await;
    let mut moved = 0;
    while world.take(&world.bob, &entry, if moved % 2 == 0 { other } else { world.project }).await.status == 204 {
        moved += 1;
        assert!(moved < 20, "nothing stops it");
    }
    assert_eq!(moved, 5, "an event in each project, after the one of the share");
    world.take(&world.bob, &entry, world.project).await.refused(429, "rate_limited");
    assert_eq!(world.project_of(&entry), other.to_string());
    assert_eq!(world.told_of("events_written"), [world.bob.id()]);
}

#[tokio::test]
async fn a_meeting_moves_with_its_id_its_file_and_who_shared_it() {
    let world = World::new().await;
    let other = world.other(&world.ada).await;
    let file = written(&hour(10), full(1));
    let entry = world.bobs(1).await;
    // Ada shared the same meeting here, and Dan, who reads the other project, there.
    let here = world.share(&world.ada, 1, &file).await.shared("created")["id"].clone();
    let (ada, dan) = (world.ada.actor, world.dan.actor.person);
    let joined =
        move |store: &Store| store.transaction(Time::now(), |tx| tx.authorize(&ada, other, Right::Manage)?.grant(dan, Role::Contributor));
    world.data.run(joined).await.unwrap();
    let there = world.put(&world.dan, &format!("/api/v1/projects/{other}/meetings/{}", files::id(1)), "", &file).await;
    let there = there.shared("created")["id"].clone();
    let listed = world.synced("cleo", world.project).await;
    let of = |listed: &[Value], id: &Value| listed.iter().find(|one| one["id"] == *id).unwrap().clone();
    let (mine, before) = (json!(entry), of(&listed, &json!(entry)));
    let mut adas = of(&listed, &here);
    assert_eq!((&before["same_as"], &adas["same_as"]), (&json!([here]), &json!([entry])));

    let moved = world.take(&world.bob, &entry, other).await;
    assert_eq!((moved.status, moved.body.len()), (204, 0));
    // Here, only Ada's is left, alone; there, it is Bob's still, beside Dan's.
    adas["same_as"] = json!([]);
    assert_eq!(world.synced("cleo", world.project).await, [adas]);
    let listed = world.synced("dan", other).await;
    let mut expected = before.clone();
    expected["same_as"] = json!([there]);
    assert_eq!((of(&listed, &mine), &of(&listed, &there)["same_as"]), (expected, &json!([entry])));
    assert_eq!(world.stored(&world.dan, &entry).await.body, file);
    world.stored(&world.cleo, &entry).await.refused(404, "not_found");

    // It is shared there from now on.
    world.share(&world.bob, 1, &file).await.refused(409, "conflict");
    let path = format!("/api/v1/projects/{other}/meetings/{}", files::id(1));
    let again = world.put(&world.bob, &path, "If-Match: *\r\n", &file).await.shared("unchanged");
    assert_eq!((again["id"].as_str(), &again["same_as"]), (Some(entry.as_str()), &json!([there])));

    // There already: nothing more happens.
    let bob = world.bob.id();
    let moves = ["meeting_moved_out", "meeting_moved_in"].map(|action| (action.to_owned(), bob.clone()));
    assert_eq!(world.take(&world.bob, &entry, other).await.status, 204);
    assert_eq!(world.moves(), moves);
}

/// What is said of a meeting one may not move does not depend on where it would go.
#[tokio::test]
async fn only_who_shared_it_moves_a_meeting_or_an_owner_once_they_left() {
    let world = World::new().await;
    let other = world.other(&world.ada).await;
    let entry = world.bobs(1).await;
    world.give(&world.zoe, Role::Contributor).await;
    for to in [other, world.project, Id::random().unwrap()] {
        for (who, status, code) in [
            (&world.ada, 403, "not_yours"),
            (&world.zoe, 403, "not_yours"),
            (&world.cleo, 403, "not_yours"),
            (&world.dan, 404, "not_found"),
        ] {
            world.take(who, &entry, to).await.refused(status, code);
        }
    }
    for missing in [files::id(404).as_str(), "made-up"] {
        world.take(&world.bob, missing, other).await.refused(404, "not_found");
    }
    world.close(&world.bob).await;
    world.take(&world.zoe, &entry, other).await.refused(403, "not_yours");
    assert_eq!((world.project_of(&entry), world.moves().len()), (world.project.to_string(), 0));
    assert_eq!(world.take(&world.ada, &entry, other).await.status, 204);
    let listed = &world.synced("dan", other).await[0];
    assert_eq!(
        (listed["shared_by"].as_str(), listed["sharer_left"].as_bool()),
        (Some("bob Orbis"), Some(true)),
        "it stays what Bob shared"
    );
}

/// A project one does not see is answered as one that does not exist, to the letter.
#[tokio::test]
async fn the_target_is_a_project_one_contributes_to() {
    let world = World::new().await;
    let entry = world.bobs(1).await;
    let zoe = world.zoe.actor;
    let hidden =
        world.data.run(move |store| store.transaction(Time::now(), |tx| Ok(tx.create_project(&zoe, "Secret ocelot")?.project()))).await;
    let mut said = Vec::new();
    for to in [hidden.unwrap().to_string(), files::id(404), "made-up".to_owned(), String::new()] {
        let refused = world.take(&world.bob, &entry, to).await;
        refused.refused(404, "not_found");
        said.push(refused.body);
    }
    said.dedup();
    assert_eq!(said.len(), 1);

    let other = world.other(&world.ada).await;
    let (ada, bob) = (world.ada.actor, world.bob.actor.person);
    let reads =
        move |store: &Store| store.transaction(Time::now(), |tx| tx.authorize(&ada, other, Right::Manage)?.grant(bob, Role::Reader));
    world.data.run(reads).await.unwrap();
    world.take(&world.bob, &entry, other).await.refused(403, "forbidden");

    for body in ["", "{}", "[]", "not JSON", "{\"project_id\":7}", "{\"project_id\":null}"] {
        world.send(&world.bob, &entry, body).await.refused(400, "invalid_request");
    }
    let nobody = Person { token: "made-up".to_owned(), ..world.bob.clone() };
    world.take(&nobody, &entry, other).await.refused(401, "unauthorized");
    assert_eq!((world.project_of(&entry), world.moves().len()), (world.project.to_string(), 0));
    // What a newer app adds is passed over.
    let body = json!({ "project_id": world.project.to_string(), "unknown": { "field": [] } }).to_string();
    assert_eq!(world.send(&world.bob, &entry, &body).await.status, 204);
}

#[tokio::test]
async fn a_meeting_leaves_an_archived_project_and_enters_none() {
    let world = World::new().await;
    let other = world.other(&world.ada).await;
    let (entry, ada) = (world.bobs(1).await, world.ada.actor);
    let archive = move |project, archived: bool| {
        move |store: &Store| {
            store.transaction(Time::now(), |tx| {
                let proof = tx.authorize(&ada, project, Right::Manage)?;
                if archived { proof.archive() } else { proof.reopen() }
            })
        }
    };
    world.data.run(archive(other, true)).await.unwrap();
    world.take(&world.bob, &entry, other).await.refused(409, "archived");
    assert_eq!(world.project_of(&entry), world.project.to_string());
    world.data.run(archive(other, false)).await.unwrap();
    world.data.run(archive(world.project, true)).await.unwrap();
    // It is where it is: nothing enters.
    assert_eq!(world.take(&world.bob, &entry, world.project).await.status, 204);
    assert_eq!(world.take(&world.bob, &entry, other).await.status, 204);
    world.take(&world.bob, &entry, world.project).await.refused(409, "archived");
}

#[tokio::test]
async fn a_project_of_2000_meetings_takes_no_other() {
    let world = World::new().await;
    let other = world.other(&world.ada).await;
    let (entry, ada) = (world.bobs(1).await, world.ada.id());
    let fill = |n: usize| {
        format!(
            "INSERT INTO shared_meeting SELECT printf('10000000-0000-4000-8000-%012d', i), printf('20000000-0000-4000-8000-%012d', i),
                    '{ada}', '{other}', '{zeroes}', 0, 0, 0, 0, NULL, NULL, NULL
             FROM (WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n}) SELECT i FROM n);",
            zeroes = "0".repeat(64)
        )
    };
    world.database().execute_batch(&fill(2_000)).unwrap();
    world.take(&world.bob, &entry, other).await.refused(409, "limit_reached");
    assert_eq!((world.project_of(&entry), world.moves().len()), (world.project.to_string(), 0));
    world.database().execute("DELETE FROM shared_meeting WHERE id = '10000000-0000-4000-8000-000000000001'", []).unwrap();
    assert_eq!(world.take(&world.bob, &entry, other).await.status, 204);
    // It is full again, and this one is in it already.
    assert_eq!(world.take(&world.bob, &entry, other).await.status, 204);
}

/// **Provisional**: the contract does not list `storage_full` for a move (docs/design.md, section 7). Only what
/// the project may hold is looked at, and not for a meeting that is there already.
#[tokio::test]
async fn a_full_project_takes_no_meeting_from_another() {
    let size = u64::try_from(meeting_file(full(1)).len()).unwrap();
    let most = Some(size + size / 2);
    let storage = StorageLimits { project: most, person: None, server: None };
    let world = World::with(Setup { storage, ..Setup::default() }).await;
    let other = world.other(&world.ada).await;
    let entry = world.bobs(1).await;
    let path = format!("/api/v1/projects/{other}/meetings/{}", files::id(2));
    let second = world.put(&world.bob, &path, "", &meeting_file(full(2))).await.shared("created")["id"].as_str().unwrap().to_owned();
    let refused = world.take(&world.bob, &entry, other).await;
    refused.refused(409, "storage_full");
    assert_eq!(refused.json()["error"]["limit"], "project");
    assert_eq!((world.project_of(&entry), world.moves().len()), (world.project.to_string(), 0));
    // Over the limit, as after the company lowered it, what is there is still there.
    world.database().execute("UPDATE shared_meeting SET size = size * 10", []).unwrap();
    assert_eq!(world.take(&world.bob, &entry, world.project).await.status, 204);
    assert_eq!(world.call(&world.bob, "DELETE", &format!("/api/v1/meetings/{second}")).await.status, 204);
    world.database().execute("UPDATE shared_meeting SET size = size / 10", []).unwrap();
    assert_eq!(world.take(&world.bob, &entry, other).await.status, 204);

    // What the person and the server hold does not change with a move: when they are full, it passes.
    let storage = StorageLimits { project: None, person: most, server: most };
    let world = World::with(Setup { storage, ..Setup::default() }).await;
    let (other, entry) = (world.other(&world.ada).await, world.bobs(1).await);
    world.database().execute("UPDATE shared_meeting SET size = size * 10", []).unwrap();
    assert_eq!(world.take(&world.bob, &entry, other).await.status, 204);
}

/// Guarantee G3: the word was excluded after the meeting was shared. It stays where it is, and enters nowhere.
#[tokio::test]
async fn move_rejects_excluded_title() {
    let mut world = World::new().await;
    let other = world.other(&world.ada).await;
    let odd = "A \"quoted\" \\ title,\"title\":\"Nothing\" and a kite\u{301}, émue";
    let mut entries = Vec::new();
    for (n, title) in [(1, "The annual review"), (2, odd), (3, "Another")] {
        let shared = world.share(&world.bob, n, &written(&hour(10), titled(n, title))).await.shared("created");
        entries.push(shared["id"].as_str().unwrap().to_owned());
    }
    // A long one, where the title is all that is read.
    let long = khairan_format::SharedMeeting { title: format!("{} review", "é".repeat(490)), ..full(4) };
    entries.push(world.share(&world.bob, 4, &written(&hour(10), long)).await.shared("created")["id"].as_str().unwrap().to_owned());
    for (excluded, moved) in
        [("ANNUAL", [false, true, true, true]), ("émue", [true, false, true, true]), ("review", [false, true, true, false])]
    {
        world.setup.excluded = excluded;
        world.start().await;
        for (entry, moved) in entries.iter().zip(moved) {
            // It is in the one or the other.
            let here = world.project_of(entry) == world.project.to_string();
            let (from, to) = if here { (world.project, other) } else { (other, world.project) };
            let (before, answer) = (world.moves().len(), world.take(&world.bob, entry, to).await);
            if moved {
                assert_eq!((answer.status, world.project_of(entry)), (204, to.to_string()), "{excluded}");
            } else {
                answer.refused(422, "excluded_title");
                let said = String::from_utf8_lossy(&answer.body).to_lowercase();
                assert!(!said.contains(&excluded.to_lowercase()), "{said}");
                assert_eq!((world.project_of(entry), world.moves().len()), (from.to_string(), before), "{excluded}");
                // Where it is, it stays.
                assert_eq!(world.take(&world.bob, entry, from).await.status, 204);
            }
        }
    }
    let fetched = || {
        let count = "SELECT count(*) FROM audit_event WHERE action = 'file_fetched'";
        world.database().query_row(count, [], |r| r.get::<_, i64>(0)).unwrap()
    };
    assert_eq!(fetched(), 0, "the server looked, and gave nothing to anybody");
    // One that is given is counted.
    assert_eq!(world.call(&world.bob, "GET", &format!("/api/v1/meetings/{}/file", entries[0])).await.status, 200);
    assert_eq!(fetched(), 1);
    let lines = world.lines.lock().unwrap().join("\n").to_lowercase();
    assert!(!["annual", "émue", "review", "quoted"].iter().any(|word| lines.contains(word)), "{lines}");
}

/// The owners of each project read that the meeting left, or came: neither learns of the other project.
#[tokio::test]
async fn each_project_has_an_event_that_does_not_name_the_other() {
    let world = World::new().await;
    let other = world.other(&world.zoe).await;
    let entry = world.share(&world.bob, 1, &written(&hour(10), bare(1))).await.shared("created")["id"].as_str().unwrap().to_owned();
    assert_eq!(world.take(&world.bob, &entry, other).await.status, 204);
    let db = world.database();
    for (action, project, unknown) in [("meeting_moved_out", world.project, other), ("meeting_moved_in", other, world.project)] {
        let sql = "SELECT json_array(actor, entry, share_id, project, person, group_id, role, source, session, target_device)
                   FROM audit_event WHERE action = ?1";
        let row: String = db.query_row(sql, [action], |r| r.get(0)).unwrap();
        let held = json!([world.bob.id(), entry, files::id(1), project.to_string(), null, null, null, null, null, null]);
        assert_eq!((serde_json::from_str::<Value>(&row).unwrap(), row.contains(&unknown.to_string())), (held, false), "{action}");
    }
}
