//! What needs the inside of the crate to be provoked: a full disk, a full database, and an update
//! to a version of the schema that does not exist.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, ErrorCode};

use super::*;

/// A folder of the test's own, removed when the test ends.
struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sign_in(store: &Store) -> Actor {
    let who = SignIn {
        issuer: "https://id.orbis.example",
        subject: "ada",
        name: "Ada",
        email: None,
        device_name: "Khairan",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
    store.authenticate(Time::now(), &tokens.access_token).unwrap()
}

struct Server {
    root: Root,
    store: Store,
    ada: Actor,
    project: Id,
}

impl Server {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("khairan-store-unit-{}", Id::random().unwrap()));
        fs::create_dir(&root).unwrap();
        let store = Store::open(&root.join("data")).unwrap();
        let ada = sign_in(&store);
        let project = store.transaction(Time::now(), |tx| Ok(tx.create_project(&ada, "Tamarin API")?.project())).unwrap();
        Self { root: Root(root), store, ada, project }
    }

    fn share(&self, share_id: Id, exported_at: i64, text: &str) -> Result<Shared, Error> {
        let facts = MeetingFacts {
            share_id,
            exported_at: Time::from_millis(exported_at),
            transcript: false,
            started_at: None,
            ended_at: None,
            lasted_until: None,
        };
        let file = CheckedMeeting::for_tests(facts, text.as_bytes().to_vec());
        self.store.transaction(Time::now(), |tx| tx.authorize(&self.ada, self.project, Right::Contribute)?.share(&file))
    }

    fn files(&self) -> Vec<String> {
        fs::read_dir(self.root.0.join("data").join("files")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
    }

    fn count(&self, sql: &str) -> i64 {
        self.store.db.lock().unwrap().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// The most pages the database may hold: the size it has is the closest to a full disk.
    fn limit_pages(&self, pages: i64) {
        self.store.db.lock().unwrap().query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(())).unwrap();
    }
}

#[test]
fn short_of_space_sharing_is_refused_and_reading_goes_on() {
    let mut server = Server::new();
    let share_id = Id::random().unwrap();
    let entry = server.share(share_id, 1, "made-up minutes").unwrap().id;
    let before = server.files();
    server.store.reserve = u64::MAX;

    assert!(matches!(server.share(Id::random().unwrap(), 1, "one more"), Err(Error::NoRoom)));
    assert!(matches!(server.share(share_id, 2, "a newer one"), Err(Error::NoRoom)));
    assert_eq!(server.files(), before);
    assert_eq!(server.count("SELECT count(*) FROM shared_meeting"), 1);

    // What writes no file goes on, and so do the reads and their events.
    server.share(share_id, 1, "made-up minutes").unwrap();
    server.store.read_meeting_file(Time::now(), &server.ada, entry).unwrap();
    assert_eq!(server.count("SELECT count(*) FROM audit_event WHERE action = 'file_fetched'"), 1);
    server.store.transaction(Time::now(), |tx| tx.authorize(&server.ada, server.project, Right::Read)?.withdraw(entry)).unwrap();
}

#[test]
fn what_cannot_be_logged_is_not_read_and_a_write_that_fails_leaves_nothing() {
    let server = Server::new();
    let entry = server.share(Id::random().unwrap(), 1, "made-up minutes").unwrap().id;
    server.limit_pages(server.count("PRAGMA page_count"));

    let full = |error: &Error| matches!(error, Error::Database(e) if e.sqlite_error_code() == Some(ErrorCode::DiskFull));
    let mut read = 0;
    let error = loop {
        match server.store.read_meeting_file(Time::now(), &server.ada, entry) {
            Ok(_) => read += 1,
            Err(error) => break error,
        }
        assert!(read < 1000, "the database never filled");
    };
    assert!(full(&error), "{error:?}");
    assert!(full(&server.store.read_meeting_file(Time::now(), &server.ada, entry).unwrap_err()));
    assert_eq!(server.count("SELECT count(*) FROM audit_event WHERE action = 'file_fetched'"), read);
    assert!(matches!(server.store.verify_audit().unwrap(), Verification::Intact { .. }));

    let before = server.files();
    assert!(full(&server.share(Id::random().unwrap(), 1, "one more").unwrap_err()));
    assert_eq!(server.files(), before);
    assert_eq!(server.count("SELECT count(*) FROM shared_meeting"), 1);

    server.limit_pages(1_000_000);
    server.store.read_meeting_file(Time::now(), &server.ada, entry).unwrap();
}

/// Takes a database back to version 2, before the same meeting recorded by several people was recognised.
fn as_version_2(database: &Path) {
    let back = "DROP TABLE same_meeting; ALTER TABLE shared_meeting DROP COLUMN lasted_until;
                DROP INDEX audit_event_other_entry; ALTER TABLE audit_event DROP COLUMN other_entry; PRAGMA user_version = 2;";
    Connection::open(database).unwrap().execute_batch(back).unwrap();
}

/// What was on the server before version 3 is not linked by the update: it is suggested to who shared it, and
/// looked at when one of the two is shared again. A backup of that version is checked and restored too.
#[test]
fn what_an_earlier_version_held_is_suggested_then_linked_at_the_next_share() {
    let server = Server::new();
    let (first, second) = (Id::random().unwrap(), Id::random().unwrap());
    let entries = [first, second].map(|share_id| server.share(share_id, 1, &format!("minutes of {share_id}")).unwrap().id);
    let undated = server.share(Id::random().unwrap(), 1, "without a date").unwrap().id;
    let (root, project) = (&server.root.0, server.project);
    let (backup, restored) = (root.join("backup"), root.join("restored"));
    // An hour for both, which the first has without its end.
    let times = format!("UPDATE shared_meeting SET started_at = 0, ended_at = 3600000 WHERE id <> '{undated}'");
    server.store.db.lock().unwrap().execute_batch(&times).unwrap();
    let data = root.join("data");
    Operator::open(&data).unwrap().backup(Time::now(), &backup).unwrap();
    drop(server.store);

    as_version_2(&data.join("server.db"));
    as_version_2(&backup.join("server.db"));
    assert_eq!(check_backup(&backup).unwrap(), []);
    fs::create_dir(&restored).unwrap();
    fs::set_permissions(&restored, fs::Permissions::from_mode(0o700)).unwrap();
    restore(Time::now(), &backup, &restored).unwrap();

    for data in [data, restored] {
        let store = Store::open(&data).unwrap();
        assert!(matches!(store.verify_audit().unwrap(), Verification::Intact { .. }));
        // A backup holds no sign-in.
        let ada = sign_in(&store);
        let related = |entry| {
            let found = store.transaction(Time::now(), |tx| tx.authorize_entry(&ada, entry, Right::Read)?.related(entry)).unwrap();
            found.iter().map(|one| (one.id, one.link)).collect::<Vec<_>>()
        };
        assert_eq!(related(entries[0]), [(entries[1], Link::Suggested)]);
        assert_eq!(related(undated), []);
        let facts = MeetingFacts {
            share_id: first,
            exported_at: Time::from_millis(2),
            transcript: false,
            started_at: Some(Time::from_millis(0)),
            ended_at: None,
            lasted_until: Some(Time::from_millis(3_600_000)),
        };
        let file = CheckedMeeting::for_tests(facts, b"a later version".to_vec());
        let again = store.transaction(Time::now(), |tx| tx.authorize(&ada, project, Right::Contribute)?.share(&file)).unwrap();
        assert_eq!(again.same_as, [entries[1]]);
        assert_eq!(related(entries[1]), [(entries[0], Link::Linked)]);
        assert!(matches!(store.verify_audit().unwrap(), Verification::Intact { .. }));
    }
}

/// The first share of the same file after the update gives the length that the update could not know, and the
/// meeting is compared with it: one by one and in a whole project.
#[test]
fn the_same_file_again_after_the_update_says_how_long_the_meeting_lasted() {
    for whole in [false, true] {
        let server = Server::new();
        let hour = Time::from_millis(3_600_000);
        let (first, second) = (Id::random().unwrap(), Id::random().unwrap());
        let file = |share_id: Id, ended_at, lasted_until| {
            let facts = MeetingFacts {
                share_id,
                exported_at: Time::from_millis(1),
                transcript: true,
                started_at: Some(Time::from_millis(0)),
                ended_at,
                lasted_until: Some(lasted_until),
            };
            CheckedMeeting::for_tests(facts, share_id.to_string().into_bytes())
        };
        // The first has no end, only a last sentence, which the version before did not look at.
        let before = [file(first, None, Time::from_millis(0)), file(second, Some(hour), hour)];
        let share = |store: &Store, who: &Actor, file: &CheckedMeeting| {
            store.transaction(Time::now(), |tx| tx.authorize(who, server.project, Right::Contribute)?.share(file)).unwrap()
        };
        let [first_entry, second_entry] = before.map(|file| share(&server.store, &server.ada, &file).id);
        let data = server.root.0.join("data");
        drop(server.store);
        as_version_2(&data.join("server.db"));

        let store = Store::open(&data).unwrap();
        let ada = sign_in(&store);
        let same = file(first, None, hour);
        let again = if whole {
            let file = CheckedProject::for_tests(b"template".to_vec(), vec![same]);
            store.share_project(Time::now, &ada, server.project, &file).unwrap().meetings.remove(0)
        } else {
            share(&store, &ada, &same)
        };
        assert_eq!(
            (again.id, again.status, again.same_as),
            (first_entry, Status::Unchanged, vec![second_entry]),
            "a whole project: {whole}"
        );
        assert!(matches!(store.verify_audit().unwrap(), Verification::Intact { .. }));
    }
}

/// A next version of the schema, made up: the tests give it, the binary does not hold it.
const NEXT: &str = "ALTER TABLE project ADD COLUMN made_up TEXT;";

fn next() -> Vec<&'static str> {
    db::MIGRATIONS.iter().copied().chain([NEXT]).collect()
}

#[test]
fn before_an_update_the_database_is_copied_and_the_copy_does_not_last() {
    let server = Server::new();
    let data = server.root.0.join("data");
    let copy = data.join("server.db.before-update");
    assert_eq!(server.store.updated_from_copy(), None);
    let Server { root: _root, store, .. } = server;
    drop(store);
    assert!(!copy.exists());

    let store = Store::open_with(&data, &next()).unwrap();

    assert_eq!(store.updated_from_copy(), Some(copy.as_path()));
    let kept = Connection::open(&copy).unwrap();
    let count = |sql: &str| kept.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("PRAGMA user_version"), i64::try_from(db::MIGRATIONS.len()).unwrap());
    assert_eq!(count("SELECT count(*) FROM project"), 1);
    assert_eq!(count("SELECT count(*) FROM token"), 0);
    drop(kept);
    assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o600);

    // It stays thirty days: what was withdrawn since must not stay in it for ever.
    let day = Duration::from_secs(24 * 3600);
    fs::write(data.join("server.db.before-update.partial"), "cut by a crash").unwrap();
    assert!(!store.drop_old_update_copy(SystemTime::now() + day * 29).unwrap());
    assert!(!data.join("server.db.before-update.partial").exists());
    assert!(copy.exists());
    assert!(store.drop_old_update_copy(SystemTime::now() + day * 31).unwrap());
    assert!(!copy.exists());
    assert!(!store.drop_old_update_copy(SystemTime::now() + day * 31).unwrap());
}

#[test]
fn an_update_cut_halfway_leaves_the_previous_schema() {
    let server = Server::new();
    let data = server.root.0.join("data");
    let Server { root: _root, store, .. } = server;
    drop(store);
    let mut broken: Vec<&str> = db::MIGRATIONS.to_vec();
    broken.push("ALTER TABLE project ADD COLUMN made_up TEXT; INSERT INTO nowhere VALUES (1);");

    for _ in 0..2 {
        assert!(matches!(Store::open_with(&data, &broken), Err(Error::Database(_))));
        let db = Connection::open(data.join("server.db")).unwrap();
        assert!(db.prepare("SELECT made_up FROM project").is_err());
        drop(db);
        assert!(data.join("server.db.before-update").exists());
    }
    Store::open(&data).unwrap();
}

#[test]
fn a_store_is_ready_while_it_reaches_what_it_keeps_and_has_room() {
    let mut server = Server::new();
    assert!(server.store.ready());
    server.store.reserve = u64::MAX;
    assert!(!server.store.ready(), "no room");
    server.store.reserve = 0;
    let files = server.root.0.join("data").join("files");
    fs::set_permissions(&files, fs::Permissions::from_mode(0o500)).unwrap();
    assert!(!server.store.ready(), "files that cannot be written");
    fs::set_permissions(&files, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(server.store.ready());
    fs::rename(server.root.0.join("data").join("server.db"), server.root.0.join("gone.db")).unwrap();
    assert!(!server.store.ready(), "a database that is no longer there");
}

/// A program being started has a copy of every open file until it runs.
#[test]
fn a_directory_given_back_is_free_even_while_a_program_is_being_started() {
    let Server { root, store, .. } = Server::new();
    let data = root.0.join("data");
    let copy = store._lock.0.try_clone().unwrap();
    assert!(matches!(Store::open(&data), Err(Error::InUse)));
    drop(store);
    assert!(Store::open(&data).is_ok());
    drop(copy);
}

/// The default: no limit, and nothing added up for a share.
#[test]
fn with_no_limit_set_the_statement_that_counts_is_never_run() {
    let mut server = Server::new();
    let share_id = Id::random().unwrap();
    let counted = || limits::COUNTED.with(Cell::get);
    let before = counted();
    server.share(share_id, 1, "made-up minutes").unwrap();
    server.share(share_id, 2, "longer made-up minutes").unwrap();
    server
        .store
        .transaction(Time::now(), |tx| {
            assert_eq!(tx.authorize(&server.ada, server.project, Right::Read)?.storage()?, None);
            assert_eq!(tx.my_storage(&server.ada)?, None);
            Ok(())
        })
        .unwrap();
    assert_eq!(counted(), before);
    server.store.limit_storage(StorageLimits { server: Some(1000), ..StorageLimits::default() });
    server.share(Id::random().unwrap(), 1, "one more").unwrap();
    assert_eq!(counted(), before + 1);
}
