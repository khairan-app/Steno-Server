#![cfg(test)]
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use khairan_server_store::{Actor, CheckedMeeting, Error, Id, MeetingFacts, Operator, Right, Role, Shared, SignIn, Store, Time, Tokens};
use rusqlite::Connection;

/// A folder of the test's own, removed when the test ends.
pub(crate) struct TempDir(pub(crate) PathBuf);

impl TempDir {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!("khairan-store-test-{}", Id::random().unwrap()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    /// Where the store of a test lives: not there yet, so that the store creates it.
    pub(crate) fn data(&self) -> PathBuf {
        self.0.join("data")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);

/// A made-up moment: the tests move their clock from there.
pub(crate) fn at(seconds: i64) -> Time {
    Time::from_millis(1_800_000_000_000 + seconds * 1000)
}

/// The database beside the store, as someone with access to the host would open it.
pub(crate) fn raw(data: &Path) -> Connection {
    Connection::open(data.join("server.db")).unwrap()
}

/// A person of the made-up company signs in on a computer.
pub(crate) fn sign_in(store: &Store, subject: &str) -> (Id, Tokens) {
    let who = SignIn {
        issuer: "https://id.orbis.example",
        subject,
        name: subject,
        email: Some("someone@orbis.example"),
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    store.sign_in(at(0), &who, WEEK).unwrap()
}

/// The audit log as it is exported, one line per event.
pub(crate) fn events(store: &Store) -> Vec<String> {
    let mut out = Vec::new();
    store.export_audit(&mut out).unwrap();
    String::from_utf8(out).unwrap().lines().map(str::to_owned).collect()
}

/// The last event of the log holds each of these `"key":"value"` pairs.
pub(crate) fn assert_audited(store: &Store, pairs: &[(&str, &str)]) {
    let last = events(store).pop().expect("the log is empty");
    for (key, value) in pairs {
        assert!(last.contains(&format!("\"{key}\":\"{value}\"")), "no {key}={value} in {last}");
    }
}

/// Ada owns a project of the made-up company; Bob, Cleo and Dan are a contributor, a reader and
/// nobody. Zoe administers the server and belongs to no project.
pub(crate) struct Orbis {
    pub(crate) tmp: TempDir,
    pub(crate) store: Store,
    pub(crate) project: Id,
    pub(crate) ada: Actor,
    pub(crate) bob: Actor,
    pub(crate) cleo: Actor,
    pub(crate) dan: Actor,
    pub(crate) zoe: Actor,
}

impl Orbis {
    pub(crate) fn new() -> Self {
        let tmp = TempDir::new();
        let store = Store::open(&tmp.data()).unwrap();
        let person = |name: &str| store.authenticate(at(0), &sign_in(&store, name).1.access_token).unwrap();
        let [ada, bob, cleo, dan, zoe] = ["ada", "bob", "cleo", "dan", "zoe"].map(person);
        Operator::open(&tmp.data()).unwrap().bootstrap_administrator(at(1), zoe.person).unwrap();
        let project = store
            .transaction(at(1), |tx| {
                let project = tx.create_project(&ada, "Tamarin API")?.project();
                for (who, role) in [(bob, Role::Contributor), (cleo, Role::Reader)] {
                    tx.authorize(&ada, project, Right::Manage)?.grant(who.person, role)?;
                }
                Ok(project)
            })
            .unwrap();
        Self { tmp, store, project, ada, bob, cleo, dan, zoe }
    }

    /// The same company, Ada, Bob and Cleo holding their role through a group of the directory and
    /// no longer by name.
    pub(crate) fn by_group() -> Self {
        let o = Self::new();
        for (name, who, role) in [("ada", o.ada, Role::Owner), ("bob", o.bob, Role::Contributor), ("cleo", o.cleo, Role::Reader)] {
            let value = format!("orbis-{name}s-team");
            o.store
                .transaction(at(1), |tx| {
                    let group = tx.administrator(&o.zoe)?.add_group(&value, &value)?;
                    tx.authorize(&o.ada, o.project, Right::Manage)?.grant_group(group, role)
                })
                .unwrap();
            let groups = [value];
            let signed = SignIn {
                issuer: "https://id.orbis.example",
                subject: name,
                name,
                email: Some("someone@orbis.example"),
                device_name: "Khairan (Linux)",
                administrator_by_group: None,
                project_creator: false,
                groups: &groups,
            };
            o.store.sign_in(at(1), &signed, WEEK).unwrap();
            raw(&o.tmp.data()).execute("DELETE FROM project_grant WHERE person_id = ?1", [who.person.to_string()]).unwrap();
        }
        o
    }

    /// Every role given by name, then every role given by a group: the rules are the same.
    pub(crate) fn both() -> [Self; 2] {
        [Self::new(), Self::by_group()]
    }

    pub(crate) fn may(&self, who: &Actor, right: Right) -> Result<(), Error> {
        self.store.transaction(at(2), |tx| tx.authorize(who, self.project, right).map(|_| ()))
    }

    pub(crate) fn share(&self, who: &Actor, share_id: Id, exported_at: i64, text: &str) -> Result<Shared, Error> {
        self.store.transaction(at(3), |tx| tx.authorize(who, self.project, Right::Contribute)?.share(&file(share_id, exported_at, text)))
    }

    pub(crate) fn read(&self, who: &Actor, entry: Id) -> Result<Vec<u8>, Error> {
        let (_, file) = self.store.read_meeting_file(at(4), who, entry)?;
        Ok(std::io::read_to_string(file).unwrap().into_bytes())
    }

    pub(crate) fn withdraw(&self, who: &Actor, entry: Id) -> Result<(), Error> {
        self.store.transaction(at(5), |tx| tx.authorize_entry(who, entry, Right::Read)?.withdraw(entry))
    }

    pub(crate) fn close_account(&self, who: &Actor) {
        self.store.transaction(at(6), |tx| tx.administrator(&self.zoe)?.close_account(who.person)).unwrap();
    }

    /// The names of the files the server holds.
    pub(crate) fn files(&self) -> Vec<String> {
        let dir = std::fs::read_dir(self.tmp.data().join("files")).unwrap();
        dir.map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
    }
}

pub(crate) fn file(share_id: Id, exported_at: i64, text: &str) -> CheckedMeeting {
    let facts =
        MeetingFacts { share_id, exported_at: at(exported_at), transcript: false, started_at: None, ended_at: None, lasted_until: None };
    CheckedMeeting::for_tests(facts, text.as_bytes().to_vec())
}
