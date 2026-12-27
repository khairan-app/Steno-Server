#![cfg(test)]
//! Backing up, restoring and checking: what a backup holds and leaves out, what `restore` refuses,
//! and what a restore does to the guarantees.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::*;
use khairan_server_store::{Damage, Error, Id, Operator, Refresh, Right, Role, Store, Tokens, Verification, check_backup, restore};

/// The server of the made-up company with one meeting of Bob's, and the tokens of a second computer
/// of Bob's and of Cleo's, whose account is closed.
struct World {
    orbis: Orbis,
    entry: Id,
    bob: Tokens,
    cleo: Tokens,
}

impl World {
    fn new() -> Self {
        let orbis = Orbis::new();
        let entry = orbis.share(&orbis.bob, Id::random().unwrap(), 10, "made-up minutes").unwrap().id;
        let bob = sign_in(&orbis.store, "bob").1;
        let cleo = sign_in(&orbis.store, "cleo").1;
        orbis.close_account(&orbis.cleo);
        Self { orbis, entry, bob, cleo }
    }

    fn folder(&self) -> PathBuf {
        self.orbis.tmp.0.join("backup")
    }

    fn back_up(&self) -> PathBuf {
        Operator::open(&self.orbis.tmp.data()).unwrap().backup(at(100), &self.folder()).unwrap();
        self.folder()
    }

    /// An empty data directory, as the operator makes one.
    fn empty(&self) -> PathBuf {
        let dir = self.orbis.tmp.0.join("restored");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }
}

fn every_file(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(every_file(&path));
        } else {
            files.push(path);
        }
    }
    files
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn a_backup_is_private_complete_and_passes_the_check() {
    let world = World::new();
    let folder = world.back_up();
    assert_eq!(names(&folder), ["complete", "files", "server.db", "token.key"]);
    assert_eq!(std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(std::fs::metadata(folder.join("files")).unwrap().permissions().mode() & 0o777, 0o700);
    for file in every_file(&folder) {
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "{file:?}");
    }
    assert_eq!(check_backup(&folder).unwrap(), []);
}

/// The events of the database of a data directory or of a backup: their action and interface.
fn logged(folder: &Path) -> Vec<(String, String, Option<String>)> {
    raw(folder)
        .prepare("SELECT action, interface, actor FROM audit_event ORDER BY seq")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn backups(folder: &Path) -> usize {
    logged(folder).iter().filter(|(action, ..)| action == "backup_made").count()
}

#[test]
fn a_backup_is_one_event_by_the_operator_in_the_log_and_in_the_copy() {
    let world = World::new();
    let before = logged(&world.orbis.tmp.data()).len();

    let folder = world.back_up();

    let live = logged(&world.orbis.tmp.data());
    assert_eq!(live.len(), before + 1);
    assert_eq!(live.last().unwrap(), &("backup_made".to_owned(), "admin".to_owned(), None));
    // So that a restored server says when its backup was made.
    assert_eq!(logged(&folder), live);
    let dir = world.empty();
    restore(at(200), &folder, &dir).unwrap();
    let restored = logged(&dir);
    assert_eq!(restored[restored.len() - 2].0, "backup_made");
    assert_eq!(restored.last().unwrap().0, "restored");
}

#[test]
fn without_its_event_there_is_no_backup() {
    let world = World::new();
    raw(&world.orbis.tmp.data())
        .execute_batch("CREATE TRIGGER no_event BEFORE INSERT ON audit_event BEGIN SELECT RAISE(ABORT, 'made-up failure'); END")
        .unwrap();

    let done = Operator::open(&world.orbis.tmp.data()).unwrap().backup(at(100), &world.folder());

    assert!(matches!(done, Err(Error::Database(_))), "{done:?}");
    assert!(!world.folder().exists());
    assert!(!world.orbis.tmp.data().join("last-backup").exists());
}

#[test]
fn a_backup_refused_before_it_began_writes_no_event() {
    let world = World::new();
    let operator = Operator::open(&world.orbis.tmp.data()).unwrap();
    std::fs::create_dir(world.folder()).unwrap();
    let inside = world.orbis.tmp.data().join("backup");
    let nowhere = world.orbis.tmp.0.join("not-there").join("backup");

    for to in [world.folder(), inside, nowhere] {
        assert!(operator.backup(at(100), &to).is_err(), "{to:?}");
    }

    assert_eq!(backups(&world.orbis.tmp.data()), 0);
}

#[test]
fn a_backup_that_fails_after_its_event_keeps_it() {
    let world = World::new();
    std::fs::remove_file(world.orbis.tmp.data().join("files").join(world.orbis.files().pop().unwrap())).unwrap();

    let done = Operator::open(&world.orbis.tmp.data()).unwrap().backup(at(100), &world.folder());

    assert!(matches!(done, Err(Error::Damaged(_))), "{done:?}");
    assert!(!world.folder().exists());
    assert_eq!(backups(&world.orbis.tmp.data()), 1);
}

#[test]
fn a_backup_holds_nothing_that_signs_anyone_in() {
    let world = World::new();
    let db = raw(&world.orbis.tmp.data());
    let hashes: Vec<Vec<u8>> =
        db.prepare("SELECT hash FROM token").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert!(hashes.len() >= 2);
    let folder = world.back_up();
    let secrets: Vec<&[u8]> = hashes
        .iter()
        .map(Vec::as_slice)
        .chain([&world.bob, &world.cleo].into_iter().flat_map(|t| [t.access_token.as_bytes(), t.refresh_token.as_bytes()]))
        .collect();
    for file in every_file(&folder) {
        let bytes = std::fs::read(&file).unwrap();
        for secret in &secrets {
            assert!(!bytes.windows(secret.len()).any(|w| w == *secret), "{file:?} holds a token or its hash");
        }
    }
    let copy = rusqlite::Connection::open(folder.join("server.db")).unwrap();
    let count = |sql: &str| copy.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM token"), 0);
    // The devices stay, to say whose a token was.
    assert!(count("SELECT count(*) FROM device") > 0);
    assert_eq!(count("SELECT count(*) FROM device WHERE revoked_at IS NULL"), 0);
    // The live server is untouched.
    assert!(world.orbis.store.authenticate(at(4), &world.bob.access_token).is_ok());
}

#[test]
fn a_backup_takes_a_new_folder_outside_the_data_directory() {
    let world = World::new();
    let operator = Operator::open(&world.orbis.tmp.data()).unwrap();
    std::fs::create_dir(world.folder()).unwrap();
    std::fs::write(world.folder().join("kept"), "the operator's").unwrap();
    assert!(matches!(operator.backup(at(100), &world.folder()), Err(Error::Exists)));
    assert_eq!(names(&world.folder()), ["kept"]);
    for inside in [world.orbis.tmp.data().join("backup"), world.orbis.tmp.data().join("files").join("backup")] {
        assert!(matches!(operator.backup(at(100), &inside), Err(Error::InsideDataDirectory)));
        assert!(!inside.exists());
    }
}

#[test]
fn a_backup_of_a_damaged_directory_fails_and_leaves_no_folder() {
    let world = World::new();
    let files = world.orbis.tmp.data().join("files");
    let file = files.join(world.orbis.files().pop().unwrap());
    let operator = Operator::open(&world.orbis.tmp.data()).unwrap();
    for damage in [Some("altered"), None] {
        match damage {
            Some(text) => std::fs::write(&file, text).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
        assert!(matches!(operator.backup(at(100), &world.folder()), Err(Error::Damaged(_))));
        assert!(!world.folder().exists());
    }
}

#[test]
fn a_restore_brings_the_server_back_with_everyone_signed_out() {
    let world = World::new();
    let folder = world.back_up();
    // Withdrawn after the backup: it comes back.
    world.orbis.withdraw(&world.orbis.bob, world.entry).unwrap();
    let dir = world.empty();

    assert_eq!(restore(at(200), &folder, &dir).unwrap(), at(100));

    assert_eq!(names(&dir), ["files", "lock", "server.db", "token.key"]);
    let store = Store::open(&dir).unwrap();
    assert_eq!(store.server_id(), world.orbis.store.server_id());
    for tokens in [&world.bob, &world.cleo] {
        assert!(matches!(store.authenticate(at(201), &tokens.access_token), Err(Error::Unauthorized)));
    }
    // An open account's token is a plain refusal; a closed one is still said to be closed (G8).
    assert!(matches!(store.refresh(at(201), &world.bob.refresh_token).unwrap(), Refresh::Refused));
    let Refresh::AccountClosed { server_id, person_id } = store.refresh(at(201), &world.cleo.refresh_token).unwrap() else {
        panic!("the closed account is not said");
    };
    assert_eq!((server_id, person_id), (world.orbis.store.server_id(), world.orbis.cleo.person));

    assert!(matches!(store.verify_audit().unwrap(), Verification::Intact { .. }));
    let last = events(&store).pop().unwrap();
    assert!(last.contains("\"action\":\"restored\"") && last.contains(&format!("\"backup_at_ms\":{}", 1_800_000_100_000_i64)), "{last}");

    let bob = store.authenticate(at(202), &sign_in(&store, "bob").1.access_token).unwrap();
    let (_, file) = store.read_meeting_file(at(203), &bob, world.entry).unwrap();
    assert_eq!(std::io::read_to_string(file).unwrap(), "made-up minutes");
}

#[test]
fn a_restore_signs_out_even_a_backup_that_still_holds_the_tokens() {
    let world = World::new();
    let folder = world.back_up();
    // As somebody would lay it out from a copy of the data directory: the database as it is.
    std::fs::remove_file(folder.join("server.db")).unwrap();
    let copy = folder.join("server.db");
    raw(&world.orbis.tmp.data()).execute("VACUUM INTO ?1", [copy.to_str().unwrap()]).unwrap();
    let dir = world.empty();

    restore(at(200), &folder, &dir).unwrap();

    let store = Store::open(&dir).unwrap();
    assert!(matches!(store.authenticate(at(201), &world.bob.access_token), Err(Error::Unauthorized)));
    assert!(matches!(store.refresh(at(201), &world.bob.refresh_token).unwrap(), Refresh::Refused));
}

#[test]
fn what_is_not_a_whole_backup_is_refused_and_nothing_is_written() {
    let world = World::new();
    let folder = world.back_up();
    let dir = world.empty();
    let refused = |what: &str, wanted: fn(&Error) -> bool| {
        let error = restore(at(200), &folder, &dir).unwrap_err();
        assert!(wanted(&error), "{what}: {error:?}");
        assert!(names(&dir).iter().all(|name| name == "lock"), "{what}: {:?}", names(&dir));
    };
    let file = folder.join("files").join(&names(&folder.join("files"))[0]);
    for (name, path, unfinished) in
        [("no marker", folder.join("complete"), true), ("no key", folder.join("token.key"), false), ("no file", file.clone(), false)]
    {
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        if unfinished {
            refused(name, |e| matches!(e, Error::NotABackup));
        } else {
            refused(name, |e| matches!(e, Error::Damaged(_)));
        }
        std::fs::write(&path, b"altered").unwrap();
        if unfinished {
            refused(name, |e| matches!(e, Error::NotABackup));
        } else {
            refused(name, |e| matches!(e, Error::Damaged(_)));
        }
        std::fs::write(&path, kept).unwrap();
    }

    let db = rusqlite::Connection::open(folder.join("server.db")).unwrap();
    db.execute("UPDATE audit_event SET at = at + 1 WHERE seq = 1", []).unwrap();
    refused("a changed log", |e| matches!(e, Error::Damaged(damage) if damage == &[Damage::Audit { at: 1 }]));
    db.execute("UPDATE audit_event SET at = at - 1 WHERE seq = 1", []).unwrap();
    db.execute_batch("PRAGMA user_version = 999").unwrap();
    refused("a newer schema", |e| matches!(e, Error::NewerDatabase));
}

#[test]
fn a_restore_takes_only_a_directory_that_holds_nothing_and_that_no_server_has() {
    let world = World::new();
    let folder = world.back_up();
    let dir = world.empty();
    std::fs::write(dir.join("kept"), "the operator's").unwrap();
    assert!(matches!(restore(at(200), &folder, &dir), Err(Error::NotEmpty)));
    assert!(dir.join("kept").exists() && !dir.join("server.db").exists());
    // The directory of the running server.
    assert!(matches!(restore(at(200), &folder, &world.orbis.tmp.data()), Err(Error::InUse)));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750)).unwrap();
    assert!(matches!(restore(at(200), &folder, &dir), Err(Error::UnsafeDirectory)));
}

/// What a power cut in the middle of a restore leaves.
#[test]
fn a_restore_that_did_not_finish_is_not_served() {
    let world = World::new();
    let dir = world.empty();
    std::fs::write(dir.join("restoring"), "").unwrap();
    assert!(matches!(Store::open(&dir), Err(Error::HalfRestored)));
    assert_eq!(names(&dir), ["lock", "restoring"]);
    assert!(matches!(Operator::open(&dir), Err(Error::HalfRestored)));
}

#[test]
fn the_check_names_each_damage_by_id_and_changes_nothing() {
    let world = World::new();
    let other = world.orbis.share(&world.orbis.ada, Id::random().unwrap(), 20, "other made-up minutes").unwrap();
    let data = world.orbis.tmp.data();
    let operator = Operator::open(&data).unwrap();
    assert_eq!(operator.check().unwrap(), []);

    let files = data.join("files");
    std::fs::write(files.join(other.file.to_string()), "altered").unwrap();
    let missing = world.orbis.files().into_iter().find(|name| *name != other.file.to_string()).unwrap();
    std::fs::remove_file(files.join(missing)).unwrap();
    std::fs::write(files.join("0".repeat(64)), "nobody's").unwrap();
    std::fs::write(files.join("Tamarin API.khairan"), "nobody's").unwrap();
    std::fs::write(data.join("token.key"), "short").unwrap();
    raw(&data).execute("UPDATE audit_event SET at = at + 1 WHERE seq = 2", []).unwrap();
    let before = names(&files);

    let damage = operator.check().unwrap();

    let lines: Vec<String> = damage.iter().map(ToString::to_string).collect();
    for expected in [
        format!("entry {}: the file is missing", world.entry),
        format!("entry {}: the file does not match its hash", other.id),
        format!("file {}: nothing references it", "0".repeat(64)),
        "an unfinished or unknown file: nothing references it".to_owned(),
        "the token key is missing or damaged".to_owned(),
        "the audit log does not verify: event 2 does not fit".to_owned(),
    ] {
        assert!(lines.contains(&expected), "{expected} not in {lines:#?}");
    }
    assert_eq!(lines.len(), 6);
    for line in &lines {
        assert!(!line.contains("Tamarin") && !line.contains("minutes"), "{line}");
    }
    assert_eq!(names(&files), before);
}

#[test]
fn a_backup_taken_while_meetings_come_and_go_passes_the_check() {
    let world = World::new();
    let orbis = &world.orbis;
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let project = orbis.store.transaction(at(7), |tx| {
                let project = tx.create_project(&orbis.ada, "Ocelot")?.project();
                tx.authorize(&orbis.ada, project, Right::Manage)?.grant(orbis.bob.person, Role::Contributor)?;
                Ok(project)
            });
            let project = project.unwrap();
            let share_id = Id::random().unwrap();
            let mut n = 0;
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                n += 1;
                let shared = orbis
                    .store
                    .transaction(at(8), |tx| {
                        tx.authorize(&orbis.bob, project, Right::Contribute)?.share(&file(share_id, n, &format!("draft {n}")))
                    })
                    .unwrap();
                // Updated a few times, then withdrawn.
                if n % 4 == 0 {
                    orbis
                        .store
                        .transaction(at(8), |tx| tx.authorize_entry(&orbis.bob, shared.id, Right::Read)?.withdraw(shared.id))
                        .unwrap();
                }
            }
        });
        for n in 0..5 {
            let folder = orbis.tmp.0.join(format!("backup-{n}"));
            Operator::open(&orbis.tmp.data()).unwrap().backup(at(100), &folder).unwrap();
            assert_eq!(check_backup(&folder).unwrap(), [], "backup {n}");
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
    });
}

#[test]
fn a_session_cookie_from_before_a_backup_opens_nothing_after_its_restore() {
    let world = World::new();
    let who = khairan_server_store::SignIn {
        issuer: "https://id.orbis.example",
        subject: "bob",
        name: "bob",
        email: None,
        device_name: "",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    let opened = world.orbis.store.open_session(at(99), &who).unwrap();
    world.orbis.store.session(at(99), &opened.token).unwrap();
    let folder = world.back_up();
    let copy = rusqlite::Connection::open(folder.join("server.db")).unwrap();
    assert_eq!(copy.query_row("SELECT count(*) FROM session", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    let dir = world.empty();
    restore(at(101), &folder, &dir).unwrap();

    let store = Store::open(&dir).unwrap();
    assert!(matches!(store.session(at(102), &opened.token), Err(Error::Unauthorized)));
    // The live server's is untouched.
    world.orbis.store.session(at(102), &opened.token).unwrap();
}
