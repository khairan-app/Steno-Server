//! What the server takes in memory when people share files made to be heavy, one after the other and at
//! once: the program that is shipped, in a process of its own, and not this test's.
#![cfg(test)]

mod common;
#[path = "common/files.rs"]
mod files;

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::Folder;
use files::heavy_file;
use khairan_server_store::{Right, Role, SignIn, Store, Time};

/// The program to measure.
const SERVER: &str = "KHAIRAN_SERVER";
/// What its process may take at most, in MiB. It takes some 485 (docs/design.md, section 12): more is a change to look at,
/// before the 1 GB of docs/operating.md is too little.
const MOST: usize = 512;

struct Server {
    child: Child,
    address: SocketAddr,
    project: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    /// Shares a file of this shape as this person, and says how long the answer took. One dated ahead is refused
    /// for that, and is read twice to say so; any other is taken.
    fn share(&self, token: &str, n: usize, shape: &str, file: &[u8]) -> Duration {
        let start = Instant::now();
        let mut stream = TcpStream::connect(self.address).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
        let path = match shape.contains("project ") {
            true => format!("/api/v1/projects/{}/file", self.project),
            false => format!("/api/v1/projects/{}/meetings/{}", self.project, files::id(n)),
        };
        let length = file.len();
        write!(
            stream,
            "PUT {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nAuthorization: Bearer {token}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        stream.write_all(file).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        let (status, code) = if shape.starts_with("ahead ") { ("422", Some("clock_ahead")) } else { ("200", None) };
        let said = (head.split(' ').nth(1), body["error"]["code"].as_str());
        assert_eq!(said, (Some(status), code), "{shape}: {answer}");
        start.elapsed()
    }

    /// What its process holds now and held at most, in MiB. Only Linux tells the second.
    fn memory(&self) -> (usize, Option<usize>) {
        let pid = self.child.id().to_string();
        if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
            let of = |name: &str| {
                let line = status.lines().find_map(|line| line.strip_prefix(name)).unwrap();
                line.split_whitespace().next().unwrap().parse::<usize>().unwrap() / 1024
            };
            return (of("VmRSS:"), Some(of("VmHWM:")));
        }
        let out = Command::new("ps").args(["-o", "rss=", "-p", &pid]).output().unwrap();
        (String::from_utf8(out.stdout).unwrap().trim().parse::<usize>().unwrap() / 1024, None)
    }
}

/// Starts the program on a project that `people` contribute to, and gives back their tokens.
fn start(folder: &Folder, people: usize) -> (Server, Vec<String>) {
    let config = folder.site("127.0.0.1:0");
    let store = Store::open(&folder.0.join("data")).unwrap();
    let signed_in: Vec<_> = (0..people)
        .map(|n| {
            let name = format!("Invented {n}");
            let who = SignIn {
                issuer: "https://login.orbis.example",
                subject: &name,
                name: &name,
                email: None,
                device_name: "Khairan (Linux)",
                administrator_by_group: None,
                project_creator: false,
                groups: &[],
            };
            let (_, tokens) = store.sign_in(Time::now(), &who, Duration::from_secs(3600)).unwrap();
            (store.authenticate(Time::now(), &tokens.access_token).unwrap(), tokens.access_token)
        })
        .collect();
    let owner = signed_in[0].0;
    let project = store
        .transaction(Time::now(), |tx| {
            let project = tx.create_project(&owner, "Tamarin API")?.project();
            for (actor, _) in &signed_in[1..] {
                tx.authorize(&owner, project, Right::Manage)?.grant(actor.person, Role::Contributor)?;
            }
            Ok(project.to_string())
        })
        .unwrap();
    drop(store);
    let program = std::env::var(SERVER).unwrap_or_else(|_| panic!("{SERVER} names the program to measure"));
    let mut child = Command::new(program).args(["serve", "--config", &config]).stderr(Stdio::piped()).spawn().unwrap();
    let (mut first, mut log) = (String::new(), BufReader::new(child.stderr.take().unwrap()));
    log.read_line(&mut first).unwrap();
    // Read on, so that the log never fills.
    std::thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
    let line: serde_json::Value = serde_json::from_str(&first).unwrap_or_else(|_| panic!("{first}"));
    let address = line["address"].as_str().and_then(|address| address.parse().ok()).unwrap_or_else(|| panic!("{first}"));
    (Server { child, address, project }, signed_in.into_iter().map(|(_, token)| token).collect())
}

/// ```sh
/// cargo build --release
/// KHAIRAN_SERVER=$PWD/target/release/khairan-server cargo test --release -p khairan-server --test upload_memory -- --ignored --nocapture
/// ```
#[test]
#[ignore = "needs the program that is shipped: .github/image-test.sh runs it"]
fn files_made_to_be_heavy_take_so_much_memory_and_no_more() {
    let folder = Folder::new();
    let (server, tokens) = start(&folder, 40);
    // Each file is a new meeting, of the next person: no limit of one person is in the way.
    let mut people = tokens.iter().cycle().enumerate();
    let mut held = vec![server.memory().0];
    let long = |n: usize| heavy_file("long", n).0;
    let seen = |what: &str, held: &mut Vec<usize>, took: Duration| {
        let (now, most) = server.memory();
        held.push(now);
        println!("{what}: {took:?}, {now} MiB now, {most:?} at most");
    };
    println!("at rest: {} MiB", held[0]);
    for (n, token) in people.by_ref().take(30) {
        let took = server.share(token, n, "long", &long(n));
        seen("one long file", &mut held, took);
    }
    for (what, shape, together, times) in [
        ("two long files at once", "long", 2, 15),
        ("one of 200,000 sentences", "many", 1, 1),
        ("one of 200,000 sentences, by a clock that is ahead", "ahead many", 1, 1),
        ("one of 200,000 sentences of letters at random, 27 MB", "many letters", 1, 1),
        ("one with accents only", "accents", 1, 1),
        ("one of words that compress badly, 30 MB", "words", 1, 1),
        ("one of three letters, by a clock that is ahead", "ahead letters abc", 1, 1),
        ("three files of 30 MB at once", "letters abc", 3, 1),
        ("a project of one meeting of 200,000 sentences and a short one", "project many", 1, 1),
        ("the same of letters at random, 27 MB", "project many letters", 1, 1),
        ("the same, by a clock that is ahead", "ahead project many letters", 1, 1),
        ("a project of a year of meetings, 17 MB", "project year", 1, 1),
        ("the same, its short meeting said to be the largest", "lying project many letters", 1, 1),
        ("three projects of 27 MB at once", "project many letters", 3, 1),
        ("the same, their short meeting said to be the largest", "lying project many letters", 3, 1),
    ] {
        for _ in 0..times {
            let sent: Vec<_> = people.by_ref().take(together).map(|(n, token)| (n, token, heavy_file(shape, n).0)).collect();
            let start = Instant::now();
            std::thread::scope(|scope| {
                for (n, token, file) in &sent {
                    scope.spawn(|| server.share(token, *n, shape, file));
                }
            });
            seen(what, &mut held, start.elapsed());
        }
    }
    let most = server.memory().1.into_iter().chain(held).max().unwrap();
    println!("{most} MiB at most");
    assert!(most <= MOST, "{most} MiB, more than {MOST}: docs/design.md, section 12. On a Mac it always is");
}
