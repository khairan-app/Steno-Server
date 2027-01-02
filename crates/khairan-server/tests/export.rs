//! What `export.json` says, as the operator's command writes it.
#![cfg(test)]

mod common;

use std::process::Command;
use std::time::Duration;

use common::Folder;
use khairan_server_store::{Actor, CheckedMeeting, Id, MeetingFacts, Operator, Right, Role, SignIn, Store, Time};
use serde_json::{Value, json};

fn sign_in(store: &Store, subject: &str, name: &str, groups: &[String]) -> Actor {
    let email = format!("{subject}@orbis.example");
    let who = SignIn {
        issuer: "https://login.orbis.example",
        subject,
        name,
        email: Some(&email),
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups,
    };
    let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
    store.authenticate(Time::now(), &tokens.access_token).unwrap()
}

/// Every name of a field, wherever it is.
fn keys(value: &Value, into: &mut std::collections::BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                into.insert(key.clone());
                keys(value, into);
            }
        }
        Value::Array(elements) => elements.iter().for_each(|e| keys(e, into)),
        _ => {}
    }
}

#[test]
fn export_json_says_who_may_read_what_and_nothing_else() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let data = folder.0.join("data");
    let store = Store::open(&data).unwrap();
    let ada = sign_in(&store, "ada", "Ada \"the\" Lovelace 🚀", &[]);
    let bob = sign_in(&store, "bob", "Bob", &[]);
    let zoe = sign_in(&store, "zoe", "Zoe", &[]);
    Operator::open(&data).unwrap().bootstrap_administrator(Time::now(), zoe.person).unwrap();

    let name = "The \"Tamarin\" \\ API 🐒";
    let (project, group, empty_group) = store
        .transaction(Time::now(), |tx| {
            let project = tx.create_project(&ada, name)?.project();
            let group = tx.administrator(&zoe)?.add_group("orbis-engineers", "Engineers")?;
            let empty = tx.administrator(&zoe)?.add_group("orbis-managers", "Managers")?;
            tx.authorize(&ada, project, Right::Manage)?.grant(bob.person, Role::Reader)?;
            tx.authorize(&ada, project, Right::Manage)?.grant_group(group, Role::Contributor)?;
            tx.authorize(&ada, project, Right::Manage)?.grant_group(empty, Role::Reader)?;
            Ok((project, group, empty))
        })
        .unwrap();
    // Bob and Cleo are in the engineers: Bob has a role by name too, Cleo through the group only.
    let engineers = ["orbis-engineers".to_owned()];
    let bob = sign_in(&store, "bob", "Bob", &engineers);
    let cleo = sign_in(&store, "cleo", "Cleo", &engineers);

    let share_id = Id::random().unwrap();
    let facts = MeetingFacts {
        share_id,
        exported_at: Time::from_millis(1_800_000_000_000),
        transcript: true,
        started_at: Some(Time::from_millis(1_799_990_000_000)),
        ended_at: None,
        lasted_until: None,
    };
    let entry = store
        .transaction(Time::now(), |tx| {
            let file = CheckedMeeting::for_tests(facts, b"made-up minutes".to_vec());
            Ok(tx.authorize(&bob, project, Right::Contribute)?.share(&file)?.id)
        })
        .unwrap();
    let archived = store
        .transaction(Time::now(), |tx| {
            let archived = tx.create_project(&ada, "Archived")?.project();
            tx.authorize(&ada, archived, Right::Manage)?.archive()?;
            tx.administrator(&zoe)?.close_account(cleo.person)?;
            Ok(archived)
        })
        .unwrap();
    // A name as the server does not keep one today: the file stays JSON.
    let db = rusqlite::Connection::open(data.join("server.db")).unwrap();
    db.execute("UPDATE person SET name = 'Bob\nwith two\tlines' WHERE id = ?1", [bob.person.to_string()]).unwrap();

    let to = folder.0.join("export");
    let out = Command::new(env!("CARGO_BIN_EXE_khairan-server"))
        .args(["export-all", to.to_str().unwrap(), "--config", &config])
        .env_remove("KHAIRAN_OIDC_CLIENT_SECRET")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let said = format!(
        "exported 2 projects and 1 meeting to {}\nthis folder holds everything that was shared: protect it as a backup\n",
        to.display()
    );
    assert_eq!(String::from_utf8(out.stdout).unwrap(), said);

    let listed: Value = serde_json::from_slice(&std::fs::read(to.join("export.json")).unwrap()).unwrap();
    assert_eq!(listed["version"], 1);
    assert_eq!(listed["server_name"], "Orbis");
    assert_eq!(listed["server_version"], env!("CARGO_PKG_VERSION"));
    assert!(listed["made_at"].as_str().unwrap().ends_with('Z'));
    let found = |id: Id| listed["projects"].as_array().unwrap().iter().find(|p| p["id"] == id.to_string()).unwrap().clone();

    let old = found(archived);
    assert_eq!((&old["archived"], &old["meetings"], &old["groups"]), (&json!(true), &json!([]), &json!([])));

    let shown = found(project);
    assert_eq!((&shown["name"], &shown["archived"]), (&json!(name), &json!(false)));
    let engineers = json!({ "id": group.to_string(), "name": "Engineers" });
    assert_eq!(
        shown["groups"],
        json!([
            { "id": group.to_string(), "name": "Engineers", "role": "contributor" },
            { "id": empty_group.to_string(), "name": "Managers", "role": "reader" },
        ])
    );
    let member = |actor: &Actor| shown["members"].as_array().unwrap().iter().find(|m| m["id"] == actor.person.to_string()).unwrap().clone();
    assert_eq!(
        member(&ada),
        json!({ "id": ada.person.to_string(), "name": "Ada \"the\" Lovelace 🚀", "email": "ada@orbis.example",
                "account_closed": false, "role": "owner", "direct_role": "owner", "ends_at": null, "through_groups": [] })
    );
    // The role is the highest of the two.
    let lines = "Bob\nwith two\tlines";
    assert_eq!(
        member(&bob),
        json!({ "id": bob.person.to_string(), "name": lines, "email": "bob@orbis.example",
                "account_closed": false, "role": "contributor", "direct_role": "reader", "ends_at": null, "through_groups": [engineers] })
    );
    assert_eq!(
        member(&cleo),
        json!({ "id": cleo.person.to_string(), "name": "Cleo", "email": "cleo@orbis.example",
                "account_closed": true, "role": "contributor", "direct_role": null, "ends_at": null, "through_groups": [engineers] })
    );
    assert_eq!(shown["members"].as_array().unwrap().len(), 3);

    let meeting = &shown["meetings"][0];
    let uploaded = meeting["uploaded_at"].as_str().unwrap();
    assert!(uploaded.ends_with('Z'), "{uploaded}");
    assert_eq!(
        meeting,
        &json!({
            "entry_id": entry.to_string(), "share_id": share_id.to_string(),
            "file": format!("projects/{project}/{entry}.khairan"),
            "shared_by": { "id": bob.person.to_string(), "name": lines, "email": "bob@orbis.example", "account_closed": false },
            "uploaded_at": uploaded, "exported_at": "2027-01-15T08:00:00Z", "started_at": "2027-01-15T05:13:20Z",
            "ended_at": null, "transcript": true, "same_as": [],
        })
    );
    assert_eq!(std::fs::read(to.join(meeting["file"].as_str().unwrap())).unwrap(), b"made-up minutes");

    // A new field is looked at here: nothing of a credential or of a device ever gets in.
    let mut written = std::collections::BTreeSet::new();
    keys(&listed, &mut written);
    let expected = [
        "account_closed",
        "archived",
        "direct_role",
        "email",
        "ended_at",
        "ends_at",
        "entry_id",
        "exported_at",
        "file",
        "groups",
        "id",
        "made_at",
        "meetings",
        "members",
        "name",
        "projects",
        "role",
        "same_as",
        "server_name",
        "server_version",
        "share_id",
        "shared_by",
        "started_at",
        "template",
        "through_groups",
        "transcript",
        "uploaded_at",
        "version",
    ];
    assert_eq!(written.into_iter().collect::<Vec<_>>(), expected);
}
