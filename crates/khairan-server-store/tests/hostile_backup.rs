#![cfg(test)]
//! A backup folder that somebody else laid out. A file of its own: it starts `mkfifo`, and a child
//! that is being started holds for an instant the lock another test of the same process has taken.

mod common;

use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;
use std::sync::mpsc::channel;
use std::time::Duration;

use common::*;
use khairan_server_store::{Damage, Error, Operator, check_backup, restore};

#[test]
fn a_pipe_or_a_link_in_place_of_a_database_file_is_refused_at_once() {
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
