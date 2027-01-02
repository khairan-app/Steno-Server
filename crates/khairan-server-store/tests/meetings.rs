#![cfg(test)]
//! Shared meetings: who reads them, who changes them, what stays on disk and what the log says.

mod common;

use std::os::unix::fs::PermissionsExt;

use common::*;
use khairan_server_store::{Actor, Error, Id, Right, Role, Status, Store};

fn new_id() -> Id {
    Id::random().unwrap()
}

#[test]
fn every_read_is_audited() {
    for o in Orbis::both() {
        let share_id = new_id();
        let shared = o.share(&o.bob, share_id, 1, "made-up minutes").unwrap();
        assert_audited(&o.store, &[("action", "meeting_shared"), ("entry", &shared.id.to_string())]);
        let before = events(&o.store).len();
        assert_eq!(o.read(&o.cleo, shared.id).unwrap(), b"made-up minutes");
        assert_eq!(events(&o.store).len(), before + 1);
        assert_audited(
            &o.store,
            &[
                ("action", "file_fetched"),
                ("actor", &o.cleo.person.to_string()),
                ("device", &o.cleo.device.unwrap().to_string()),
                ("interface", "app"),
                ("project", &o.project.to_string()),
                ("entry", &shared.id.to_string()),
                ("share_id", &share_id.to_string()),
            ],
        );
    }
}

#[test]
fn admin_non_member_cannot_read() {
    for o in Orbis::both() {
        let entry = o.share(&o.bob, new_id(), 1, "made-up minutes").unwrap().id;
        assert!(matches!(o.read(&o.zoe, entry), Err(Error::NotFound)));
        for right in [Right::Read, Right::Contribute, Right::Manage] {
            let proof = o.store.transaction(at(2), |tx| tx.authorize_entry(&o.zoe, entry, right).map(|_| ()));
            assert!(matches!(proof, Err(Error::NotFound)));
        }
        for listed in [false, true] {
            let projects = o.store.transaction(at(2), |tx| {
                let projects = if listed { tx.member_projects(&o.zoe)? } else { tx.subscribed_projects(&o.zoe)? };
                Ok(projects.len())
            });
            assert_eq!(projects.unwrap(), 0);
        }
    }
}

#[test]
fn what_opens_one_project_gives_no_entry_of_another() {
    let o = Orbis::new();
    let other = o.store.transaction(at(2), |tx| Ok(tx.create_project(&o.ada, "Sapajou")?.project())).unwrap();
    let text = file(new_id(), 1, "made-up minutes of another project");
    let shared = o.store.transaction(at(3), |tx| tx.authorize(&o.ada, other, Right::Contribute)?.share(&text)).unwrap();
    // Cleo reads the first project, and asks it for the entry of the other.
    let asked = o.store.transaction(at(4), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.meeting(shared.id).map(|_| ()));
    assert!(matches!(asked, Err(Error::NotFound)), "{asked:?}");
}

#[test]
fn a_removed_person_reads_nothing_more() {
    let o = Orbis::new();
    let entry = o.share(&o.bob, new_id(), 1, "made-up minutes").unwrap().id;
    o.read(&o.cleo, entry).unwrap();
    o.store.transaction(at(5), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.remove(o.cleo.person)).unwrap();
    let before = events(&o.store).len();
    assert!(matches!(o.read(&o.cleo, entry), Err(Error::NotFound)));
    assert_eq!(events(&o.store).len(), before);
}

#[test]
fn a_read_that_is_rolled_back_gives_no_bytes_and_leaves_no_event() {
    let o = Orbis::new();
    let entry = o.share(&o.bob, new_id(), 1, "made-up minutes").unwrap().id;
    let db = raw(&o.tmp.data());
    db.execute_batch("CREATE TRIGGER deny BEFORE INSERT ON audit_event BEGIN SELECT RAISE(ABORT, 'no'); END").unwrap();
    let before = events(&o.store);
    assert!(matches!(o.read(&o.cleo, entry), Err(Error::Database(_))));
    assert_eq!(events(&o.store), before);
}

#[test]
fn a_second_share_of_the_same_meeting_updates_ones_own_entry() {
    let o = Orbis::new();
    let share_id = new_id();
    let first = o.share(&o.bob, share_id, 10, "first").unwrap();
    assert_eq!(first.status, Status::Created);
    let same = o.share(&o.bob, share_id, 10, "first").unwrap();
    assert_eq!((same.status, same.id), (Status::Unchanged, first.id));
    for older in [9, 10] {
        assert!(matches!(o.share(&o.bob, share_id, older, "other"), Err(Error::Outdated)));
    }
    let second = o.share(&o.bob, share_id, 11, "second").unwrap();
    assert_eq!((second.status, second.id), (Status::Updated, first.id));
    // The bytes that were replaced are gone at once.
    assert_eq!(o.files(), [second.file.to_string()]);
    assert_eq!(o.read(&o.cleo, first.id).unwrap(), b"second");
}

#[test]
fn nobody_replaces_or_blocks_the_entry_of_another_and_only_an_owner_removes_it() {
    for o in Orbis::both() {
        let share_id = new_id();
        let bobs = o.share(&o.bob, share_id, 100, "bob's minutes").unwrap();
        // Ada has the file, so its share id: she gets an entry of her own, whatever its date.
        let adas = o.share(&o.ada, share_id, 1, "a changed copy").unwrap();
        assert_eq!(adas.status, Status::Created);
        assert_ne!(adas.id, bobs.id);
        assert_eq!(o.read(&o.cleo, bobs.id).unwrap(), b"bob's minutes");
        assert!(matches!(o.withdraw(&o.cleo, bobs.id), Err(Error::NotYours)));
        assert!(matches!(o.withdraw(&o.dan, bobs.id), Err(Error::NotFound)));
        let takeover = o.store.transaction(at(5), |tx| {
            tx.authorize_entry(&o.ada, bobs.id, Right::Manage)?.replace(bobs.id, &file(share_id, 200, "taken over"))
        });
        assert!(matches!(takeover, Err(Error::NotYours)));
    }
}

#[test]
fn a_person_made_a_reader_withdraws_what_they_shared_and_no_longer_changes_it() {
    let o = Orbis::new();
    let share_id = new_id();
    let entry = o.share(&o.bob, share_id, 1, "bob's minutes").unwrap().id;
    o.store.transaction(at(5), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.grant(o.bob.person, Role::Reader)).unwrap();
    assert!(matches!(o.share(&o.bob, share_id, 2, "changed"), Err(Error::Forbidden)));
    let replaced =
        o.store.transaction(at(6), |tx| tx.authorize_entry(&o.bob, entry, Right::Read)?.replace(entry, &file(share_id, 2, "changed")));
    assert!(matches!(replaced, Err(Error::Forbidden)));
    o.withdraw(&o.bob, entry).unwrap();
    assert!(o.files().is_empty());
}

#[test]
fn an_owner_takes_over_what_a_person_who_left_had_shared() {
    for o in Orbis::both() {
        let share_id = new_id();
        let entry = o.share(&o.bob, share_id, 1, "bob's minutes").unwrap().id;
        o.close_account(&o.bob);
        let replace = |share_id| {
            o.store
                .transaction(at(7), |tx| tx.authorize_entry(&o.ada, entry, Right::Manage)?.replace(entry, &file(share_id, 2, "corrected")))
        };
        assert!(matches!(replace(new_id()), Err(Error::InvalidInput(_))));
        assert_eq!(replace(share_id).unwrap().status, Status::Updated);
        let meeting = o.store.transaction(at(7), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.meeting(entry)).unwrap();
        assert_eq!((meeting.shared_by.as_deref().unwrap(), meeting.sharer_left), ("bob", true));
        o.withdraw(&o.ada, entry).unwrap();
        assert!(o.files().is_empty());
    }
}

#[test]
fn an_entry_is_in_one_project() {
    let o = Orbis::new();
    let share_id = new_id();
    o.share(&o.ada, share_id, 1, "minutes").unwrap();
    let elsewhere = o.store.transaction(at(3), |tx| tx.create_project(&o.ada, "Ocelot")?.share(&file(share_id, 2, "minutes")));
    assert!(matches!(elsewhere, Err(Error::Conflict)));
    // The entry is reached through its own project only.
    let entry = o.share(&o.ada, share_id, 1, "minutes").unwrap().id;
    let through = o.store.transaction(at(3), |tx| {
        let other = tx.create_project(&o.dan, "Lynx")?;
        other.withdraw(entry)
    });
    assert!(matches!(through, Err(Error::NotFound)));
}

#[test]
fn the_same_bytes_are_one_file_until_no_entry_uses_it() {
    let o = Orbis::new();
    let share_id = new_id();
    let bobs = o.share(&o.bob, share_id, 1, "the same").unwrap();
    let adas = o.share(&o.ada, share_id, 1, "the same").unwrap();
    assert_eq!(o.files(), [bobs.file.to_string()]);
    o.withdraw(&o.bob, bobs.id).unwrap();
    assert_eq!(o.read(&o.cleo, adas.id).unwrap(), b"the same");
    o.withdraw(&o.ada, adas.id).unwrap();
    assert!(o.files().is_empty());
    assert_audited(&o.store, &[("action", "meeting_withdrawn"), ("entry", &adas.id.to_string())]);
}

#[test]
fn a_share_that_is_rolled_back_or_cannot_be_written_leaves_nothing() {
    let o = Orbis::new();
    let rolled_back: Result<(), Error> = o.store.transaction(at(3), |tx| {
        tx.authorize(&o.bob, o.project, Right::Contribute)?.share(&file(new_id(), 1, "minutes"))?;
        Err(Error::Conflict)
    });
    assert!(rolled_back.is_err());
    assert!(o.files().is_empty());

    let dir = o.tmp.data().join("files");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let full = o.share(&o.bob, new_id(), 1, "minutes");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(full, Err(Error::Io(_))));
    assert!(o.files().is_empty());
    let entries: i64 = raw(&o.tmp.data()).query_row("SELECT count(*) FROM shared_meeting", [], |r| r.get(0)).unwrap();
    assert_eq!(entries, 0);
}

#[test]
fn at_start_unused_files_go_and_used_ones_stay() {
    let o = Orbis::new();
    let shared = o.share(&o.bob, new_id(), 1, "minutes").unwrap();
    let dir = o.tmp.data().join("files");
    std::fs::write(dir.join("tmp-00"), "cut before the rename").unwrap();
    std::fs::write(dir.join("0".repeat(64)), "renamed, never committed").unwrap();
    let data = o.tmp.data();
    let Orbis { store, tmp, .. } = o;
    drop(store);
    Store::open(&data).unwrap();
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left, [shared.file.to_string().as_str()]);
    drop(tmp);
}

#[test]
fn a_project_is_listed_with_what_the_sync_needs() {
    let o = Orbis::new();
    let share_id = new_id();
    let shared = o.share(&o.bob, share_id, 1, "minutes").unwrap();
    let subscribed = || {
        o.store.transaction(at(4), |tx| {
            let proofs = tx.subscribed_projects(&o.cleo)?;
            proofs.iter().map(|p| Ok((p.info()?, p.meetings()?))).collect::<Result<Vec<_>, Error>>()
        })
    };
    assert!(subscribed().unwrap().is_empty());
    o.store.transaction(at(4), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.subscribe()).unwrap();
    let projects = subscribed().unwrap();
    let (project, meetings) = &projects[0];
    assert_eq!((project.name.as_str(), project.role, project.subscribed), ("Tamarin API", Role::Reader, true));
    let meeting = &meetings[0];
    assert_eq!((meeting.id, meeting.share_id, meeting.file), (shared.id, share_id, shared.file));
    assert_eq!((meeting.shared_by.as_deref().unwrap(), meeting.sharer_left, meeting.transcript), ("bob", false, false));
    o.store.transaction(at(5), |tx| tx.authorize(&o.cleo, o.project, Right::Read)?.unsubscribe()).unwrap();
    assert!(subscribed().unwrap().is_empty());
}

#[test]
fn a_project_holds_2000_entries_at_most() {
    let o = Orbis::new();
    let db = raw(&o.tmp.data());
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
         INSERT INTO shared_meeting SELECT 'e' || i, 's' || i, ?1, ?2, '', 0, 0, 0, 0, NULL, NULL, NULL FROM n",
        [o.ada.person.to_string(), o.project.to_string()],
    )
    .unwrap();
    assert!(matches!(o.share(&o.bob, new_id(), 1, "one more"), Err(Error::LimitReached)));
    assert!(o.files().is_empty());
}

/// What is printed may end up in a log.
#[test]
fn no_name_is_printed() {
    let o = Orbis::new();
    o.share(&o.bob, new_id(), 1, "made-up minutes").unwrap();
    let printed = o
        .store
        .transaction(at(4), |tx| {
            let project = tx.authorize(&o.cleo, o.project, Right::Read)?;
            Ok(format!("{:?} {:?} {:?}", project.info()?, project.meetings()?, tx.devices(&o.cleo)?))
        })
        .unwrap();
    for text in ["Tamarin", "bob", "Khairan"] {
        assert!(!printed.contains(text), "{text} in {printed}");
    }
    let who = khairan_server_store::SignIn {
        issuer: "https://id.orbis.example",
        subject: "ada",
        name: "Ada Orbis",
        email: Some("ada@orbis.example"),
        device_name: "laptop",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    assert!(!format!("{who:?}").contains("orbis"));
}

/// What the upload asks before it takes a file is what sharing answers with one.
#[test]
fn what_may_be_shared_is_told_before_the_file() {
    for o in Orbis::both() {
        let (id, other) = (new_id(), new_id());
        let entry = o.share(&o.bob, id, 1, "made up").unwrap().id;
        let asked = |who: &Actor, project, replace_only| {
            o.store.transaction(at(4), |tx| tx.authorize(who, project, Right::Contribute)?.may_share(id, replace_only))
        };
        assert!(asked(&o.bob, o.project, true).is_ok() && asked(&o.ada, o.project, false).is_ok());
        assert!(matches!(asked(&o.ada, o.project, true), Err(Error::NotShared)));
        assert!(matches!(asked(&o.cleo, o.project, false), Err(Error::Forbidden)));
        let bobs = o.store.transaction(at(4), |tx| Ok(tx.create_project(&o.bob, "Ocelot")?.project())).unwrap();
        assert!(matches!(asked(&o.bob, bobs, false), Err(Error::Conflict)));

        let replaced =
            |who: &Actor, entry| o.store.transaction(at(4), |tx| tx.authorize_entry(who, entry, Right::Read)?.may_replace(entry));
        assert_eq!(replaced(&o.bob, entry).unwrap(), id);
        for who in [&o.ada, &o.cleo] {
            assert!(matches!(replaced(who, entry), Err(Error::NotYours)));
        }
        assert!(matches!(replaced(&o.ada, other), Err(Error::NotFound)));
        // Nothing of it is written.
        assert_eq!(raw(&o.tmp.data()).query_row("SELECT count(*) FROM shared_meeting", [], |r| r.get::<_, i64>(0)).unwrap(), 1);

        o.close_account(&o.bob);
        assert_eq!(replaced(&o.ada, entry).unwrap(), id);
        assert!(matches!(replaced(&o.cleo, entry), Err(Error::NotYours)));
        o.store.transaction(at(7), |tx| tx.authorize(&o.ada, o.project, Right::Manage)?.archive()).unwrap();
        assert!(matches!(asked(&o.ada, o.project, false), Err(Error::Archived)));
        assert!(matches!(replaced(&o.ada, entry), Err(Error::Archived)));
    }
}

#[test]
fn a_share_names_the_other_entries_of_the_same_meeting() {
    let o = Orbis::new();
    let id = new_id();
    let first = o.share(&o.bob, id, 1, "made up").unwrap();
    o.share(&o.bob, new_id(), 1, "another meeting").unwrap();
    let second = o.share(&o.ada, id, 1, "made up").unwrap();
    assert_eq!((first.same_as, &second.same_as, second.share_id), (vec![], &vec![first.id], id));
    assert_eq!(o.share(&o.bob, id, 2, "later").unwrap().same_as, [second.id]);
    assert_eq!(o.share(&o.bob, id, 2, "later").unwrap().same_as, [second.id]);
    // At most as many as the contract lists.
    let project = o.project;
    raw(&o.tmp.data())
        .execute_batch(&format!(
            "PRAGMA foreign_keys = OFF;
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 150)
             INSERT INTO shared_meeting SELECT printf('10000000-0000-4000-8000-%012d', i), '{id}', printf('20000000-0000-4000-8000-%012d', i),
                    '{project}', '{zeroes}', 0, 0, 0, 0, NULL, NULL, NULL FROM n;",
            zeroes = "0".repeat(64),
        ))
        .unwrap();
    assert_eq!(o.share(&o.ada, id, 1, "made up").unwrap().same_as.len(), khairan_server_store::SAME_MEETING);
}
