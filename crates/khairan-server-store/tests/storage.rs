#![cfg(test)]
//! The data directory and the database: what is created, refused, kept and migrated.

mod common;

use std::os::unix::fs::PermissionsExt;

use common::*;
use khairan_server_store::{Error, Store};

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_new_data_directory_and_its_files_are_private() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    sign_in(&store, "ada");
    assert_eq!(mode(&tmp.data()), 0o700);
    assert_eq!(mode(&tmp.data().join("files")), 0o700);
    for entry in std::fs::read_dir(tmp.data()).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            assert_eq!(mode(&entry.path()), 0o600, "{:?}", entry.file_name());
        }
    }
}

#[test]
fn a_data_directory_others_can_read_is_refused() {
    let tmp = TempDir::new();
    std::fs::create_dir(tmp.data()).unwrap();
    for open in [0o750, 0o705, 0o701] {
        std::fs::set_permissions(tmp.data(), std::fs::Permissions::from_mode(open)).unwrap();
        assert!(matches!(Store::open(&tmp.data()), Err(Error::UnsafeDirectory)), "{open:o}");
    }
    assert_eq!(std::fs::read_dir(tmp.data()).unwrap().count(), 0);
}

#[test]
fn a_database_opened_twice_is_refused() {
    let tmp = TempDir::new();
    let first = Store::open(&tmp.data()).unwrap();
    assert!(matches!(Store::open(&tmp.data()), Err(Error::InUse)));
    drop(first);
    // The lock file is still there: only holding it counts.
    assert!(tmp.data().join("lock").exists());
    Store::open(&tmp.data()).unwrap();
}

#[test]
fn the_server_id_is_made_once() {
    let tmp = TempDir::new();
    let id = Store::open(&tmp.data()).unwrap().server_id();
    assert_eq!(Store::open(&tmp.data()).unwrap().server_id(), id);
    assert_ne!(Store::open(&tmp.0.join("other")).unwrap().server_id(), id);
}

#[test]
fn a_database_of_a_newer_version_is_refused_and_left_as_it_is() {
    let tmp = TempDir::new();
    drop(Store::open(&tmp.data()).unwrap());
    raw(&tmp.data()).execute_batch("PRAGMA user_version = 999; PRAGMA journal_mode = DELETE").unwrap();
    std::fs::write(tmp.data().join("files").join("kept"), "made by the newer version").unwrap();
    let before = std::fs::read(tmp.data().join("server.db")).unwrap();

    assert!(matches!(Store::open(&tmp.data()), Err(Error::NewerDatabase)));

    assert_eq!(std::fs::read(tmp.data().join("server.db")).unwrap(), before);
    assert!(tmp.data().join("files").join("kept").exists());
}

#[test]
fn a_database_without_its_key_is_refused() {
    let tmp = TempDir::new();
    drop(Store::open(&tmp.data()).unwrap());
    std::fs::remove_file(tmp.data().join("token.key")).unwrap();
    assert!(matches!(Store::open(&tmp.data()), Err(Error::MissingKey)));
    assert!(!tmp.data().join("token.key").exists());

    std::fs::write(tmp.data().join("token.key"), "short").unwrap();
    assert!(matches!(Store::open(&tmp.data()), Err(Error::MissingKey)));
}

#[test]
fn files_without_their_database_are_not_swept_away() {
    let tmp = TempDir::new();
    drop(Store::open(&tmp.data()).unwrap());
    let kept = tmp.data().join("files").join("0".repeat(64));
    std::fs::write(&kept, "a shared file").unwrap();
    std::fs::remove_file(tmp.data().join("server.db")).unwrap();
    for _ in 0..2 {
        assert!(matches!(Store::open(&tmp.data()), Err(Error::Corrupt(_))));
        assert!(kept.exists());
    }
}
