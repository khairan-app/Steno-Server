//! What needs the inside of the crate to be provoked: a full disk and a full database.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use rusqlite::ErrorCode;

use super::*;

/// A folder of the test's own, removed when the test ends.
struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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
        let who = SignIn { issuer: "https://id.orbis.example", subject: "ada", name: "Ada", email: None, device_name: "Khairan" };
        let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
        let ada = store.authenticate(Time::now(), &tokens.access_token).unwrap();
        let project = store.transaction(Time::now(), |tx| Ok(tx.create_project(&ada, "Tamarin API")?.project())).unwrap();
        Self { root: Root(root), store, ada, project }
    }

    fn share(&self, share_id: Id, exported_at: i64, text: &str) -> Result<Shared, Error> {
        let facts =
            MeetingFacts { share_id, exported_at: Time::from_millis(exported_at), transcript: false, started_at: None, ended_at: None };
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
