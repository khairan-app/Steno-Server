//! What the server takes for a company of a given size, measured by hand on the binary itself:
//!
//! ```text
//! export KHAIRAN_COMPANY="$PWD/target/tmp/company-500" KHAIRAN_PEOPLE=500
//! cargo test --release -p khairan-server-store a_year_of_a_company -- --ignored --nocapture
//! cargo test --release -p khairan-server --test sizing -- --ignored --nocapture
//! ```
//!
//! The second within 15 minutes of the first, whose access tokens last that long. The folder is left
//! behind, to look at its size. The figures are in docs/operating.md, « What to plan ».
#![cfg(test)]

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// The requests in flight at once.
const AT_ONCE: usize = 16;
/// The files asked for, whatever the size of the company.
const FILES: usize = 3_000;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The resident memory in MB and the processor time in seconds of a process, as `ps` says them.
fn used(process: u32) -> (u64, f64) {
    let out = Command::new("ps").args(["-o", "rss=,time=", "-p", &process.to_string()]).output().unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    let (rss, time) = said.trim().split_once(' ').unwrap();
    let seconds = time.trim().split(':').fold(0.0, |total, part| total * 60.0 + part.replace(',', ".").parse::<f64>().unwrap());
    (rss.parse::<u64>().unwrap() / 1024, seconds)
}

/// One request, and how long its whole answer took.
fn get(address: SocketAddr, path: &str, token: &str) -> Duration {
    let start = Instant::now();
    let mut stream = TcpStream::connect(address).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: khairan.orbis.example\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 200"), "{path}: {}", String::from_utf8_lossy(&answer[..answer.len().min(300)]));
    start.elapsed()
}

/// Asks for all of `requests`, [`AT_ONCE`] at a time, and says what it took.
fn ask(what: &str, server: &Server, address: SocketAddr, requests: &[(String, &str)]) {
    let next = AtomicUsize::new(0);
    let done = AtomicBool::new(false);
    let (_, before) = used(server.0.id());
    let start = Instant::now();
    let (mut taken, peak) = thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            let mut peak = 0;
            while !done.load(Ordering::Relaxed) {
                peak = peak.max(used(server.0.id()).0);
                thread::sleep(Duration::from_millis(100));
            }
            peak
        });
        let askers: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                scope.spawn(|| {
                    let mut taken = Vec::new();
                    while let Some((path, token)) = requests.get(next.fetch_add(1, Ordering::Relaxed)) {
                        taken.push(get(address, path, token));
                    }
                    taken
                })
            })
            .collect();
        let taken: Vec<Duration> = askers.into_iter().flat_map(|a| a.join().unwrap()).collect();
        done.store(true, Ordering::Relaxed);
        (taken, watcher.join().unwrap())
    });
    let ran = start.elapsed();
    let (_, after) = used(server.0.id());
    taken.sort_unstable();
    println!(
        "{what}: {} in {ran:.1?}, {:.0} a second; median {:.1?}, p99 {:.1?}; {:.1} ms of processor each; memory up to {peak} MB",
        taken.len(),
        taken.len() as f64 / ran.as_secs_f64(),
        taken[taken.len() / 2],
        taken[taken.len() * 99 / 100],
        (after - before) * 1000.0 / taken.len() as f64,
    );
}

#[test]
#[ignore = "a measure, run by hand in a release build"]
fn what_the_server_takes_for_a_company() {
    // Without a company to serve, there is nothing to measure: `cargo test -- --ignored` goes on.
    let Some(root) = std::env::var_os("KHAIRAN_COMPANY").map(PathBuf::from) else { return };
    let secret = root.join("secret");
    fs::write(&secret, "made-up-client-secret\n").unwrap();
    let config = root.join("config.toml");
    let text = format!(
        "data_dir = \"{}\"\npublic_url = \"https://khairan.orbis.example\"\nname = \"Orbis\"\nlisten = \"127.0.0.1:0\"\n\
         [identity_provider]\nissuer = \"https://login.orbis.example\"\nclient_id = \"khairan-server\"\n\
         client_secret_file = \"{}\"\n",
        root.join("data").display(),
        secret.display()
    );
    fs::write(&config, text).unwrap();
    for file in [&secret, &config] {
        fs::set_permissions(file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    }
    let command = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_khairan-server"));
        command.args(args).arg("--config").arg(&config).env_remove("KHAIRAN_OIDC_CLIENT_SECRET");
        command
    };

    let start = Instant::now();
    let mut server = Server(command(&["serve"]).stderr(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap());
    // The log is read to its end by a thread of its own: a full pipe would stop the server.
    let mut log = std::io::BufReader::new(server.0.stderr.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut log, &mut first).unwrap();
    let address: SocketAddr = serde_json::from_str::<serde_json::Value>(&first).unwrap()["address"].as_str().unwrap().parse().unwrap();
    thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
    get(address, "/api/v1/server", "none");
    println!("started in {:.1?}", start.elapsed());
    // Past what the start does on the side: the first look after the log.
    thread::sleep(Duration::from_secs(5));
    println!("memory at rest: {} MB", used(server.0.id()).0);

    let tokens = fs::read_to_string(root.join("tokens")).unwrap();
    let people: Vec<(&str, Vec<&str>)> = tokens
        .lines()
        .map(|line| {
            let mut words = line.split(' ');
            (words.next().unwrap(), words.collect())
        })
        .collect();
    let syncs: Vec<(String, &str)> = people.iter().map(|(token, _)| ("/api/v1/sync".to_owned(), *token)).collect();
    ask("every computer asks what there is", &server, address, &syncs);
    let files: Vec<(String, &str)> = (0..FILES)
        .map(|n| {
            let (token, entries) = &people[n % people.len()];
            (format!("/api/v1/meetings/{}/file", entries[(n / people.len()) % entries.len()]), *token)
        })
        .collect();
    ask("meetings received", &server, address, &files);
    println!("memory afterwards: {} MB", used(server.0.id()).0);

    let folder = root.join("backup");
    let _ = fs::remove_dir_all(&folder);
    let folder = folder.to_str().unwrap();
    let (verify, backup) = (["audit", "verify"], ["backup", folder]);
    let mut commands = vec![("audit verify", verify)];
    // A backup flushes each file to the disk: with a million of them it takes hours.
    if std::env::var_os("KHAIRAN_WITHOUT_BACKUP").is_none() {
        commands.push(("backup", backup));
    }
    for (what, args) in &commands {
        let start = Instant::now();
        assert!(command(args).stdout(Stdio::null()).status().unwrap().success(), "{what}");
        println!("{what}: {:.1?}", start.elapsed());
    }
    for file in ["server.db", "server.db-wal"] {
        println!("{file}: {} MB", fs::metadata(root.join("data").join(file)).map_or(0, |m| m.len()) / 1_000_000);
    }
}
