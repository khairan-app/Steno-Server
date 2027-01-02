#![cfg(test)]
//! `export-all`: everything the server holds, in files the app opens without it. What `export.json`
//! says is tested in the server's crate, which can read it.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::*;
use khairan_server_store::{Damage, Error, Exported, FileHash, FileOf, Id, Operator, Right, Role, ServedBy};

const SERVER: ServedBy<'static> = ServedBy { name: "Orbis", version: "0.0.0-test" };

fn export(o: &Orbis) -> (PathBuf, Result<Exported, Error>) {
    let to = o.tmp.0.join("export");
    let done = Operator::open(&o.tmp.data()).unwrap().export_all(at(100), &SERVER, &to);
    (to, done)
}

fn every_path(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(every_path(&path));
        }
        found.push(path);
    }
    found
}

#[test]
fn each_file_is_the_stored_one_under_its_project_and_entry() {
    let o = Orbis::new();
    // Two people shared the same file into the same project: both come out.
    let share_id = Id::random().unwrap();
    let one = o.share(&o.ada, share_id, 1, "made-up minutes").unwrap();
    let two = o.share(&o.bob, share_id, 1, "made-up minutes").unwrap();
    let three = o.share(&o.bob, Id::random().unwrap(), 1, "other minutes").unwrap();
    let empty = o.store.transaction(at(3), |tx| Ok(tx.create_project(&o.ada, "Nothing yet")?.project())).unwrap();

    let (to, done) = export(&o);

    let done = done.unwrap();
    assert_eq!((done.projects, done.meetings), (2, 3));
    for shared in [one, two, three] {
        let bytes = std::fs::read(to.join("projects").join(o.project.to_string()).join(format!("{}.khairan", shared.id))).unwrap();
        assert_eq!(FileHash::of(&bytes), shared.file);
        assert_eq!(bytes, std::fs::read(o.tmp.data().join("files").join(shared.file.to_string())).unwrap());
    }
    let listed = std::fs::read_to_string(to.join("export.json")).unwrap();
    assert!(listed.contains(&empty.to_string()), "a project without a meeting is listed: {listed}");
    // The database it was made from is gone.
    let mut names: Vec<_> = std::fs::read_dir(&to).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["export.json", "projects"]);
    for path in every_path(&to).into_iter().chain([to.clone()]) {
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, if path.is_dir() { 0o700 } else { 0o600 }, "{path:?}");
    }
}

#[test]
fn no_credential_leaves() {
    let o = Orbis::new();
    o.share(&o.ada, Id::random().unwrap(), 1, "made-up minutes").unwrap();
    let tokens = sign_in(&o.store, "bob").1;
    let db = raw(&o.tmp.data());
    let hashes: Vec<Vec<u8>> =
        db.prepare("SELECT hash FROM token").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    let devices: Vec<String> =
        db.prepare("SELECT id FROM device").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert!(!hashes.is_empty() && !devices.is_empty());
    let key = std::fs::read(o.tmp.data().join("token.key")).unwrap();
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>().into_bytes();
    let mut secrets = vec![tokens.access_token.into_bytes(), tokens.refresh_token.into_bytes(), hex(&key), key];
    secrets.extend(hashes.iter().map(|h| hex(h)));
    secrets.extend(hashes);
    secrets.extend(devices.into_iter().map(String::into_bytes));

    let (to, done) = export(&o);

    done.unwrap();
    for file in every_path(&to).into_iter().filter(|p| p.is_file()) {
        let bytes = std::fs::read(&file).unwrap();
        for secret in &secrets {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret), "{file:?} holds a credential");
        }
    }
}

#[test]
fn the_export_is_one_event_by_the_operator() {
    let o = Orbis::new();
    o.share(&o.ada, Id::random().unwrap(), 1, "made-up minutes").unwrap();
    let before = events(&o.store).len();

    export(&o).1.unwrap();

    assert_eq!(events(&o.store).len(), before + 1);
    assert_audited(&o.store, &[("action", "everything_exported"), ("interface", "admin")]);
}

#[test]
fn without_its_event_nothing_is_exported() {
    let o = Orbis::new();
    o.share(&o.ada, Id::random().unwrap(), 1, "made-up minutes").unwrap();
    raw(&o.tmp.data())
        .execute_batch("CREATE TRIGGER no_event BEFORE INSERT ON audit_event BEGIN SELECT RAISE(ABORT, 'made-up failure'); END")
        .unwrap();

    let (to, done) = export(&o);

    assert!(matches!(done, Err(Error::Database(_))), "{done:?}");
    assert!(!to.exists());
}

#[test]
fn a_file_that_does_not_match_its_hash_leaves_no_folder() {
    let o = Orbis::new();
    let entry = o.share(&o.ada, Id::random().unwrap(), 1, "made-up minutes").unwrap();
    std::fs::write(o.tmp.data().join("files").join(entry.file.to_string()), "altered").unwrap();

    let (to, done) = export(&o);

    let Err(Error::Damaged(damage)) = done else { panic!("{done:?}") };
    assert_eq!(damage, [Damage::AlteredFile { of: FileOf::Entry(entry.id) }]);
    assert!(!to.exists());
}

#[test]
fn it_takes_a_new_folder_outside_the_data_directory() {
    let o = Orbis::new();
    let operator = Operator::open(&o.tmp.data()).unwrap();
    let before = events(&o.store).len();
    let there = o.tmp.0.join("there");
    std::fs::create_dir(&there).unwrap();
    std::fs::write(there.join("kept"), "the operator's").unwrap();
    assert!(matches!(operator.export_all(at(100), &SERVER, &there), Err(Error::Exists)));
    assert_eq!(std::fs::read_to_string(there.join("kept")).unwrap(), "the operator's");
    for inside in [o.tmp.data().join("export"), o.tmp.data().join("files").join("export")] {
        assert!(matches!(operator.export_all(at(100), &SERVER, &inside), Err(Error::InsideDataDirectory)));
        assert!(!inside.exists());
    }
    // Refused before anything: nothing was exported, so the log says nothing.
    assert_eq!(events(&o.store).len(), before);
    // Beside a running server: `o.store` holds the directory all along.
    assert!(o.may(&o.ada, Right::Read).is_ok());
}

/// The export is read from a copy, where nothing has removed what ended since the server was last
/// asked anything.
#[test]
fn a_role_that_ended_is_not_in_it_and_one_that_has_not_says_when_it_will() {
    let o = Orbis::new();
    o.store
        .transaction(at(10), |tx| {
            tx.authorize(&o.ada, o.project, Right::Manage)?.grant_until(o.bob.person, Role::Contributor, at(500))?;
            tx.authorize(&o.ada, o.project, Right::Manage)?.grant_until(o.cleo.person, Role::Reader, at(50))
        })
        .unwrap();

    let (to, done) = export(&o);

    done.unwrap();
    let listed = std::fs::read_to_string(to.join("export.json")).unwrap();
    assert!(!listed.contains(&o.cleo.person.to_string()), "{listed}");
    let bob = format!("\"direct_role\":\"contributor\",\"ends_at\":\"{}\"", at(500).rfc3339());
    assert!(listed.contains(&bob), "{listed}");
    assert!(listed.contains("\"direct_role\":\"owner\",\"ends_at\":null"), "{listed}");

    // The server's own data is as it was: it removes the role itself, and says so.
    let rows: i64 = raw(&o.tmp.data())
        .query_row("SELECT count(*) FROM project_grant WHERE person_id = ?1", [o.cleo.person.to_string()], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    let ended = || events(&o.store).iter().filter(|line| line.contains("\"action\":\"role_ended\"")).count();
    assert_eq!(ended(), 0);
    o.store.transaction(at(101), |_| Ok(())).unwrap();
    assert_eq!(ended(), 1);
}
