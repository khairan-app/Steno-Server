//! `backup`, `check` and `restore` as the operator runs them, on the real binary.
#![cfg(test)]

mod common;

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::Folder;
use khairan_server_store::{Id, Operator, SignIn, Store, Time, Tokens};

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_khairan-server")).args(args).env_remove("KHAIRAN_OIDC_CLIENT_SECRET").output().unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
}

/// A running server, killed when the test ends.
struct Server(Child, SocketAddr);

impl Server {
    fn start(config: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_khairan-server"))
            .args(["serve", "--config", config])
            .env_remove("KHAIRAN_OIDC_CLIENT_SECRET")
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        BufReader::new(child.stderr.as_mut().unwrap()).read_line(&mut said).unwrap();
        let read = serde_json::from_str::<serde_json::Value>(&said).unwrap_or_default();
        let address = read["address"].as_str().filter(|_| read["event"] == "listening").and_then(|address| address.parse().ok());
        Self(child, address.unwrap_or_else(|| panic!("the server said: {said:?}")))
    }

    /// What the token endpoint answers to a refresh token.
    fn refresh(&self, token: &str) -> (String, serde_json::Value) {
        let body = format!("grant_type=refresh_token&client_id=khairan-app&refresh_token={token}");
        let mut stream = TcpStream::connect(self.1).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            stream,
            "POST /oauth/token HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n\
             Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        (head.split(' ').nth(1).unwrap().to_owned(), serde_json::from_str(body).unwrap())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_backup_taken_beside_the_server_is_checked_and_restored() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let server = Server::start(&config);
    let backup = folder.0.join("backup").display().to_string();

    assert_eq!(run(&["backup", &backup, "--config", &config]), (Some(0), format!("backup written to {backup}\n"), String::new()));
    let healthy = (Some(0), "nothing is damaged\n".to_owned(), String::new());
    assert_eq!(run(&["check", "--config", &config]), healthy);
    assert_eq!(run(&["check", &backup, "--config", &config]), healthy);
    let (code, _, said) = run(&["backup", &backup, "--config", &config]);
    assert_eq!((code, said.as_str()), (Some(1), "cannot write the backup: there is already something there\n"));
    // One event for the backup that was made, none for the one refused before it began.
    let log = run(&["audit", "export", "--config", &config]).1;
    assert_eq!(log.matches("\"action\":\"backup_made\"").count(), 1, "{log}");

    // The server has its data directory.
    let (code, _, said) = run(&["restore", &backup, "--config", &config]);
    assert_eq!((code, said.as_str()), (Some(1), "cannot restore: the data directory is in use by another process\n"));
    drop(server);

    let restored = folder.dir("restored", 0o700);
    let text = std::fs::read_to_string(&config).unwrap();
    let data = folder.0.join("data");
    let elsewhere = folder.file("restored.toml", &text.replace(data.to_str().unwrap(), restored.to_str().unwrap()), 0o600);
    let elsewhere = elsewhere.to_str().unwrap();
    let (code, out, said) = run(&["restore", &backup, "--config", elsewhere]);
    assert_eq!((code, said.as_str()), (Some(0), ""));
    for sentence in [
        "restored the backup of 20",
        "people removed from a project since then can read it again",
        "meetings withdrawn since then are back",
        "Ask the owners of the projects to look",
    ] {
        assert!(out.contains(sentence), "{sentence} not in {out}");
    }
    assert_eq!(run(&["check", "--config", elsewhere]), healthy);
    let server = Server::start(elsewhere);
    drop(server);

    std::fs::write(restored.join("files").join("0".repeat(64)), "nobody's").unwrap();
    let damaged = format!("file {}: nothing references it\n", "0".repeat(64));
    assert_eq!(run(&["check", "--config", elsewhere]), (Some(1), damaged.clone(), String::new()));
    std::fs::write(folder.0.join("backup").join("files").join("0".repeat(64)), "nobody's").unwrap();
    assert_eq!(run(&["check", &backup, "--config", &config]), (Some(1), damaged, String::new()));
}

/// A backup that cannot begin says why in a sentence.
#[test]
fn a_backup_of_a_server_never_started_or_of_an_earlier_version_is_refused_in_a_sentence() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let backup = folder.0.join("backup").display().to_string();
    let refused = |why: &str| {
        let answer = run(&["backup", &backup, "--config", &config]);
        assert_eq!(answer, (Some(1), String::new(), format!("cannot open the data directory: {why}\n")));
        assert!(!folder.0.join("backup").exists());
    };
    refused("there is no database: start the server once first");

    drop(Store::open(&folder.0.join("data")).unwrap());
    let db = rusqlite::Connection::open(folder.0.join("data").join("server.db")).unwrap();
    db.execute_batch("PRAGMA user_version = 0").unwrap();
    refused("the database is of an earlier version: start this server once first");
}

fn sign_in(store: &Store, subject: &str) -> (Id, Tokens) {
    let who = SignIn {
        issuer: "https://login.orbis.example",
        subject,
        name: subject,
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap()
}

/// Guarantee G8 across a restore, through the route the app uses.
#[test]
fn after_a_restore_a_closed_account_is_still_told_and_an_open_one_signs_in_again() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let data = folder.0.join("data");
    let store = Store::open(&data).unwrap();
    let [(_, bob), (cleo_id, cleo), (zoe_id, zoe)] = ["bob", "cleo", "zoe"].map(|who| sign_in(&store, who));
    Operator::open(&data).unwrap().bootstrap_administrator(Time::now(), zoe_id).unwrap();
    let zoe = store.authenticate(Time::now(), &zoe.access_token).unwrap();
    store.transaction(Time::now(), |tx| tx.administrator(&zoe)?.close_account(cleo_id)).unwrap();
    let server_id = store.server_id().to_string();
    drop(store);

    let backup = folder.0.join("backup").display().to_string();
    assert_eq!(run(&["backup", &backup, "--config", &config]).0, Some(0));
    let restored = folder.dir("restored", 0o700);
    let text = std::fs::read_to_string(&config).unwrap();
    let elsewhere = folder.file("restored.toml", &text.replace(data.to_str().unwrap(), restored.to_str().unwrap()), 0o600);
    let elsewhere = elsewhere.to_str().unwrap();
    assert_eq!(run(&["restore", &backup, "--config", elsewhere]).0, Some(0));
    let server = Server::start(elsewhere);

    let closed = serde_json::json!({ "error": "invalid_grant", "account": "closed",
                                     "server_id": server_id, "person_id": cleo_id.to_string() });
    assert_eq!(server.refresh(&cleo.refresh_token), ("400".to_owned(), closed));
    let plain = serde_json::json!({ "error": "invalid_grant" });
    assert_eq!(server.refresh(&bob.refresh_token), ("400".to_owned(), plain));
}
