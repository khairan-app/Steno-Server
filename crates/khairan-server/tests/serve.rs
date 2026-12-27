//! The binary serving, from its start to its stop.
#![cfg(test)]

mod common;

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use common::Folder;
use khairan_server_store::{SignIn, Store, Verification};

fn command(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_khairan-server"));
    command.args(args).env_remove("KHAIRAN_OIDC_CLIENT_SECRET");
    command
}

/// A running server, killed if the test ends before stopping it.
struct Server {
    child: Child,
    address: SocketAddr,
    said: String,
}

impl Server {
    fn start(config: &str) -> Self {
        let mut child = command(&["serve", "--config", config]).stderr(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut said = String::new();
        BufReader::new(child.stderr.as_mut().unwrap()).read_line(&mut said).unwrap();
        let address = said.strip_prefix("listening on ").and_then(|rest| rest.split(',').next()?.parse().ok());
        let address = address.unwrap_or_else(|| panic!("the server said: {said:?}"));
        Self { child, address, said }
    }

    fn get(&self, path: &str) -> String {
        let mut stream = TcpStream::connect(self.address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nConnection: close\r\n\r\n").unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    fn stop(mut self) -> (ExitStatus, String) {
        let kill = Command::new("kill").args(["-s", "TERM", &self.child.id().to_string()]).status().unwrap();
        assert!(kill.success());
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(started.elapsed() < Duration::from_secs(5), "the server did not stop");
            std::thread::sleep(Duration::from_millis(20));
        };
        let mut rest = String::new();
        self.child.stderr.take().unwrap().read_to_string(&mut rest).unwrap();
        (status, rest)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn server_id(answer: &str) -> String {
    let body = answer.split("\r\n\r\n").nth(1).unwrap();
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    body["server_id"].as_str().unwrap().to_owned()
}

#[test]
fn it_serves_stops_cleanly_and_keeps_its_id() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let server = Server::start(&config);
    assert_eq!(server.said, format!("listening on {}, reached at https://khairan.orbis.example\n", server.address));
    let first = server_id(&server.get("/api/v1/server"));
    assert_eq!(first.len(), 36);
    // The sign-in routes are there: asked for nothing, they answer their own page.
    let page = server.get("/oauth/authorize");
    assert!(page.starts_with("HTTP/1.1 400") && page.contains("Signing in to Orbis did not work."), "{page}");
    let (status, said) = server.stop();
    assert_eq!(status.code(), Some(0), "{said}");

    let again = Server::start(&config);
    assert_eq!(server_id(&again.get("/api/v1/server")), first);
    assert_eq!(again.stop().0.code(), Some(0));
}

fn fails_in_one_sentence(config: &str, start_of_it: &str) {
    let out = command(&["serve", "--config", config]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.starts_with(start_of_it) && said.lines().count() == 1, "{said}");
}

#[test]
fn a_port_or_a_data_directory_that_is_taken_is_one_sentence() {
    let folder = Folder::new();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    fails_in_one_sentence(&folder.site(&taken.local_addr().unwrap().to_string()), "cannot listen on 127.0.0.1:");

    let server = Server::start(&folder.site("127.0.0.1:0"));
    fails_in_one_sentence(&folder.site("127.0.0.1:0"), "cannot open the data directory: ");
    assert_eq!(server.stop().0.code(), Some(0));
}

#[test]
fn the_audit_log_is_checked_and_exported_beside_the_running_server() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let store = Store::open(&folder.0.join("data")).unwrap();
    for subject in ["ada", "bob"] {
        sign_in(&store, subject);
    }
    drop(store);
    let server = Server::start(&config);

    let out = command(&["audit", "verify", "--config", &config]).output().unwrap();
    assert_eq!((out.status.code(), String::from_utf8(out.stdout).unwrap().as_str()), (Some(0), "the audit log verifies: 2 events\n"));
    let out = command(&["audit", "export", "--config", &config]).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let lines = String::from_utf8(out.stdout).unwrap();
    assert_eq!(lines.lines().count(), 2);
    assert!(lines.lines().all(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["action"] == "signed_in"));

    // A reader that left is one sentence, not a panic.
    let mut child = command(&["audit", "export", "--config", &config]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(!said.contains("panic"), "{said}");

    let db = rusqlite::Connection::open(folder.0.join("data").join("server.db")).unwrap();
    db.execute("UPDATE audit_event SET at = at + 1 WHERE seq = 2", []).unwrap();
    let out = command(&["audit", "verify", "--config", &config]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8(out.stderr).unwrap(), "the audit log does not verify: event 2 does not fit\n");
    assert_eq!(server.stop().0.code(), Some(0));
}

fn sign_in(store: &Store, subject: &str) -> khairan_server_store::Id {
    let who = SignIn {
        issuer: "https://login.orbis.example",
        subject,
        name: subject,
        email: Some("someone@orbis.example"),
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
    };
    store.sign_in(khairan_server_store::Time::now(), &who, Duration::from_secs(60)).unwrap().0
}

#[test]
fn the_operator_names_the_first_administrator_beside_the_running_server() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let store = Store::open(&folder.0.join("data")).unwrap();
    // A name that would repaint the operator's terminal, as a provider could send it.
    let ada = sign_in(&store, "ada");
    let db = rusqlite::Connection::open(folder.0.join("data").join("server.db")).unwrap();
    db.execute("UPDATE person SET name = 'A' || char(27) || '[2Jda' || char(10) || char(8238) || 'x'", []).unwrap();
    drop(store);
    let server = Server::start(&config);
    let run = |args: &[&str]| {
        let out = command(&[args, &["--config", &config]].concat()).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
    };

    let listed = format!("{ada}  member  open  A[2Jdax  someone@orbis.example\n");
    assert_eq!(run(&["admin", "list"]), (Some(0), listed, String::new()));
    let (code, _, said) = run(&["admin", "bootstrap", "ada@orbis.example"]);
    assert_eq!((code, said.lines().next()), (Some(2), Some("admin bootstrap needs the id that admin list shows")));
    let (code, _, said) = run(&["admin", "bootstrap", "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21"]);
    assert_eq!((code, said.as_str()), (Some(1), "nobody with this id has signed in, or the account is closed\n"));
    let (code, out, _) = run(&["admin", "bootstrap", &ada.to_string()]);
    assert_eq!((code, out.as_str()), (Some(0), "A[2Jdax (someone@orbis.example) is now an administrator\n"));
    assert!(run(&["admin", "list"]).1.contains("  administrator  open  "));
    let (code, _, said) = run(&["admin", "bootstrap", &ada.to_string()]);
    assert_eq!((code, said.as_str()), (Some(1), "there is already an administrator\n"));
    assert_eq!(run(&["audit", "verify"]).0, Some(0));
    assert_eq!(server.stop().0.code(), Some(0));
}

/// The test stands for the server, which writes while the operator's command runs in another
/// process: the chain has one head, and both go through it.
#[test]
fn a_bootstrap_while_the_server_writes_leaves_the_chain_whole() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let store = Store::open(&folder.0.join("data")).unwrap();
    let ada = sign_in(&store, "ada").to_string();
    let mut child = command(&["admin", "bootstrap", &ada, "--config", &config]).stdout(Stdio::null()).spawn().unwrap();
    let mut written = 1;
    let status = loop {
        sign_in(&store, &format!("person-{written}"));
        written += 1;
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
    };
    assert!(status.success());
    assert!(matches!(store.verify_audit().unwrap(), Verification::Intact { events } if events == written + 1), "{written}");
}

/// The health check of a container: it asks the running server, on the address it listens on.
#[test]
fn health_says_whether_the_server_answers() {
    let folder = Folder::new();
    let server = Server::start(&folder.site("127.0.0.1:0"));
    // The port the system gave: `health` reads it from the configuration.
    let config = folder.site(&format!("0.0.0.0:{}", server.address.port()));
    let proxy = std::fs::read_to_string(&config).unwrap() + "[reverse_proxy]\naddresses = [\"127.0.0.1\"]\n";
    std::fs::write(&config, proxy).unwrap();
    let health = || command(&["health", "--config", &config]).output().unwrap();

    let out = health();
    assert_eq!((out.status.code(), String::from_utf8(out.stderr).unwrap().as_str()), (Some(0), ""));
    server.stop();
    let out = health();
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.code() == Some(1) && said.starts_with("not healthy at 127.0.0.1:"), "{said}");
}
