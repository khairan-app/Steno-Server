#![cfg(test)]
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use khairan_server_store::{Id, SignIn, Store, Time, Tokens};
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
    };
    store.sign_in(at(0), &who, WEEK).unwrap()
}
