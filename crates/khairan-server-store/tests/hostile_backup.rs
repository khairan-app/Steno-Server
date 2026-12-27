#![cfg(test)]
//! A backup folder that somebody else laid out. A file of its own: it starts `mkfifo`, and a child
//! that is being started holds for an instant the lock another test of the same process has taken.

mod common;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;
use std::sync::mpsc::channel;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use common::*;
use khairan_server_store::{Damage, Error, Id, Operator, check_backup, restore};

/// The tests of this file take their turn, for the same reason.
static TURN: Mutex<()> = Mutex::new(());

#[test]
fn a_pipe_or_a_link_in_place_of_a_database_file_is_refused_at_once() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let orbis = Orbis::new();
    let folder = orbis.tmp.0.join("backup");
    Operator::open(&orbis.tmp.data()).unwrap().backup(at(100), &folder).unwrap();
    let dir = orbis.tmp.0.join("restored");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let elsewhere = orbis.tmp.0.join("elsewhere");
    std::fs::copy(folder.join("server.db"), &elsewhere).unwrap();

    for name in ["server.db", "server.db-journal", "server.db-wal", "server.db-shm"] {
        for link in [false, true] {
            let path = folder.join(name);
            if name == "server.db" {
                std::fs::remove_file(&path).unwrap();
            }
            if link {
                symlink(&elsewhere, &path).unwrap();
            } else {
                assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
            }
            // On a thread of its own: what is tested may never come back.
            let (sent, answers) = channel();
            let (from, to) = (folder.clone(), dir.clone());
            std::thread::spawn(move || {
                let both = (check_backup(&from), restore(at(200), &from, &to).map(drop));
                // Sent nowhere once the test has given up waiting.
                let _ = sent.send(both);
            });
            let (checked, restored) = answers.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("{name}, link {link}: held"));
            assert!(matches!(&checked, Ok(damage) if damage == &[Damage::Database]), "{name}, link {link}: {checked:?}");
            assert!(matches!(&restored, Err(Error::Damaged(damage)) if damage == &[Damage::Database]), "{name}, link {link}");
            assert!(std::fs::read_dir(&dir).unwrap().all(|e| e.unwrap().file_name() == "lock"), "{name}, link {link}");
            std::fs::remove_file(&path).unwrap();
            if name == "server.db" {
                std::fs::copy(&elsewhere, &path).unwrap();
            }
        }
    }
    assert_eq!(check_backup(&folder).unwrap(), []);
}

#[test]
fn a_pipe_in_place_of_the_marker_the_key_or_a_meeting_does_not_hold_the_command() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let orbis = Orbis::new();
    orbis.share(&orbis.bob, Id::random().unwrap(), 10, "made-up minutes").unwrap();
    let folder = orbis.tmp.0.join("backup");
    Operator::open(&orbis.tmp.data()).unwrap().backup(at(100), &folder).unwrap();
    let file = std::fs::read_dir(folder.join("files")).unwrap().next().unwrap().unwrap().path();

    for path in [folder.join("complete"), folder.join("token.key"), file] {
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
        let (sent, answers) = channel();
        let from = folder.clone();
        std::thread::spawn(move || {
            let _ = sent.send(matches!(check_backup(&from), Err(Error::NotABackup)) || check_backup(&from).is_ok_and(|d| !d.is_empty()));
        });
        let refused = answers.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("{path:?}: held"));
        assert!(refused, "{path:?}");
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, kept).unwrap();
    }
    assert_eq!(check_backup(&folder).unwrap(), []);
}
