//! The binary serving, from its start to its stop.
#![cfg(test)]

mod common;

use std::fs;
use std::io::{Read as _, Write as _};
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

/// The next line of the log. Byte by byte: a buffer would take the lines after it, and lose them.
fn next_line(child: &mut Child) -> String {
    let stderr = child.stderr.as_mut().unwrap();
    let (mut line, mut byte) = (Vec::new(), [0]);
    while !line.ends_with(b"\n") && stderr.read(&mut byte).unwrap() == 1 {
        line.push(byte[0]);
    }
    String::from_utf8(line).unwrap()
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
        let said = next_line(&mut child);
        let read = serde_json::from_str::<serde_json::Value>(&said).unwrap_or_default();
        let address = read["address"].as_str().filter(|_| read["event"] == "listening").and_then(|address| address.parse().ok());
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
    assert!(server.said.ends_with("\"public_url\":\"https://khairan.orbis.example\"}\n"), "{}", server.said);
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

/// One line of the log, an error with its sentence.
fn fails_in_one_sentence(config: &str, start_of_it: &str) {
    let out = command(&["serve", "--config", config]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8(out.stderr).unwrap();
    let read: serde_json::Value = serde_json::from_str(&said).unwrap_or_else(|_| panic!("{said}"));
    assert_eq!((said.lines().count(), read["level"].as_str(), read["event"].as_str()), (1, Some("error"), Some("start_failed")));
    assert!(read["why"].as_str().is_some_and(|why| why.starts_with(start_of_it)), "{said}");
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
        groups: &[],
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
    let proxy = fs::read_to_string(&config).unwrap() + "[reverse_proxy]\naddresses = [\"127.0.0.1\"]\n";
    fs::write(&config, proxy).unwrap();
    let health = || command(&["health", "--config", &config]).output().unwrap();

    let out = health();
    assert_eq!((out.status.code(), String::from_utf8(out.stderr).unwrap().as_str()), (Some(0), ""));
    server.stop();
    let out = health();
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.code() == Some(1) && said.starts_with("not healthy at 127.0.0.1:"), "{said}");
}

/// Q50: with addresses in `[reverse_proxy]`, the server is reached through them only. This computer
/// keeps its health checks, and nothing else.
#[test]
fn with_a_declared_proxy_this_computer_gets_its_health_checks_and_nothing_else() {
    let folder = Folder::new();
    // A listener on every IPv6 address is reached over IPv4 as `::ffff:127.0.0.1`.
    for listen in ["127.0.0.1:0", "[::]:0"] {
        let serving = |addresses: &str| {
            let config = folder.site(listen);
            let text = fs::read_to_string(&config).unwrap() + &format!("[reverse_proxy]\naddresses = [{addresses}]\n");
            fs::write(&config, text).unwrap();
            let mut server = Server::start(&config);
            server.address.set_ip("127.0.0.1".parse().unwrap());
            server
        };
        let status = |server: &Server, path: &str| server.get(path).split(' ').nth(1).unwrap().to_owned();

        // The proxy is elsewhere.
        let server = serving("\"192.0.2.1\", \"2001:db8::1\"");
        for path in ["/healthz", "/readyz"] {
            assert_eq!(status(&server, path), "200", "{listen} {path}");
        }
        for path in ["/api/v1/server", "/", "/oauth/authorize", "/web/api/me", "/nothing"] {
            assert_eq!(status(&server, path), "403", "{listen} {path}");
        }
        let (_, said) = server.stop();
        let refused: Vec<&str> = said.lines().filter(|line| line.contains("\"event\":\"connection_refused\"")).collect();
        // One line for all of them, which says what to do and holds no address.
        assert_eq!(refused.len(), 1, "{listen}: {said}");
        assert!(refused[0].contains("reverse_proxy.addresses") && !refused[0].contains("127.0.0"), "{}", refused[0]);

        // The proxy is one of several, on this computer.
        let server = serving("\"192.0.2.1\", \"127.0.0.1\"");
        assert_eq!(status(&server, "/api/v1/server"), "200", "{listen}");
        assert!(!server.stop().1.contains("connection_refused"), "{listen}");
    }
}

/// Without its table, no line says that anything else listens; with it, a second port answers
/// `/metrics` and the server's own does not.
#[test]
fn the_metrics_have_their_own_port_when_they_are_asked_for() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    let (_, said) = Server::start(&config).stop();
    assert!(!said.contains("metrics"), "{said}");

    let with = fs::read_to_string(&config).unwrap() + "[metrics]\nlisten = \"127.0.0.1:0\"\n";
    let mut server = Server::start(&folder.file("metrics.toml", &with, 0o600).display().to_string());
    let line = next_line(&mut server.child);
    assert!(server.get("/metrics").starts_with("HTTP/1.1 404"));
    let read: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(read["event"], "metrics_listening", "{line}");
    let at: SocketAddr = read["address"].as_str().unwrap().parse().unwrap();
    assert!(at.ip().is_loopback() && at.port() != server.address.port(), "{line}");
    let server_port = std::mem::replace(&mut server.address, at);
    let answer = server.get("/metrics");
    assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("khairan_free_bytes "), "{answer}");
    server.address = server_port;
    assert_eq!(server.stop().0.code(), Some(0));
}

/// What the server runs with is in the log, and only that: a start that failed wrote nothing.
#[test]
fn a_rule_changed_between_two_starts_is_in_the_log_once_the_server_serves_with_it() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    assert_eq!(Server::start(&config).stop().0.code(), Some(0));
    let changed = |listen: &str| {
        let path = folder.site(listen);
        let text = fs::read_to_string(&path).unwrap() + "sign_in_days = 30\n";
        fs::write(&path, text).unwrap();
        path
    };
    let exported = |config: &str| {
        let out = command(&["audit", "export", "--config", config]).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    fails_in_one_sentence(&changed(&taken.local_addr().unwrap().to_string()), "cannot listen on 127.0.0.1:");
    assert_eq!(exported(&config), "");

    assert_eq!(Server::start(&changed("127.0.0.1:0")).stop().0.code(), Some(0));
    let log = exported(&config);
    assert_eq!(log.lines().count(), 1, "{log}");
    let event: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
    assert_eq!(event["action"], "policy_changed");
    assert_eq!(
        (event["policy"].as_str(), event["policy_was"].as_str(), event["policy_now"].as_str()),
        (Some("sign_in_days"), Some("7"), Some("30"))
    );
}

/// How many, zero included, by the start and by `check-config`, and none of them: a key written wrong shows.
#[test]
fn the_start_says_how_many_words_exclude_a_title() {
    for (text, count) in [
        ("[privacy]\nexcluded_titles = [\"Zanzibar\", \"Review\", \"***\"]\n", Some(2)),
        ("[privacy]\nexcluded_title = [\"Zanzibar\"]\n", Some(0)),
        // No file of team settings: nothing to say.
        ("", None),
    ] {
        let folder = Folder::new();
        let mut config = fs::read_to_string(folder.site("127.0.0.1:0")).unwrap();
        if count.is_some() {
            let file = folder.file("team.toml", text, 0o600);
            config += &format!("\n[policy]\nteam_settings_file = \"{}\"\n", file.display());
        }
        let config = folder.file("with-team.toml", &config, 0o600).display().to_string();

        let said = String::from_utf8(command(&["check-config", "--config", &config]).output().unwrap().stdout).unwrap();
        let words = count.map(|count| format!("words of privacy.excluded_titles in effect: {count}\n")).unwrap_or_default();
        assert_eq!(said, format!("{words}the configuration is valid\n"));

        let (status, log) = Server::start(&config).stop();
        assert_eq!(status.code(), Some(0));
        let loaded: Vec<_> = log.lines().filter(|line| line.contains("team_settings_loaded")).collect();
        assert_eq!(loaded.len(), usize::from(count.is_some()), "{log}");
        assert!(loaded.iter().all(|line| line.ends_with(&format!("\"excluded_titles\":{}}}", count.unwrap_or_default()))), "{log}");
        assert!(!log.contains("Zanzibar"), "{log}");
    }
}

/// Said once, by the start and by `check-config`; a file that cannot be handed out stops the start
/// with one sentence, and no other command.
#[test]
fn the_team_settings_are_checked_at_start_and_what_is_left_out_is_said() {
    let folder = Folder::new();
    let file = folder.0.join("team.toml");
    let with_file = |text: &str| {
        fs::write(&file, text).unwrap();
        let path = folder.site("127.0.0.1:0");
        let written = fs::read_to_string(&path).unwrap() + &format!("\n[policy]\nteam_settings_file = \"{}\"\n", file.display());
        fs::write(&path, written).unwrap();
        path
    };
    let checked = |config: &str| command(&["check-config", "--config", config]).output().unwrap();

    let config = with_file("[privacy]\naudio_retention_days = 5\n");
    let out = checked(&config);
    let said = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{said}");
    assert!(said.contains("privacy.audio_retention_days, not handed out") && said.ends_with("the configuration is valid\n"), "{said}");
    let mut server = Server::start(&config);
    assert!(next_line(&mut server.child).contains("\"event\":\"team_settings_loaded\""));
    let line = next_line(&mut server.child);
    assert!(line.contains("\"event\":\"team_settings_left_out\"") && line.contains("privacy.audio_retention_days"), "{line}");
    assert_eq!(server.stop().0.code(), Some(0));

    // Another file at the next start is in the log.
    assert_eq!(Server::start(&with_file("[profile]\nteam = \"Orbis\"\n")).stop().0.code(), Some(0));
    let log = String::from_utf8(command(&["audit", "export", "--config", &config]).output().unwrap().stdout).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("\"policy\":\"team_settings\""), "{log}");

    for (text, why) in [
        ("\nsteno_format = 2\n", "line 2: steno_format must be 1 or absent"),
        ("[privacy]\nexcluded_titles = \"Orbis\"\n", "line 2: privacy.excluded_titles must be a list of texts"),
    ] {
        with_file(text);
        let out = checked(&config);
        let expected = format!("policy.team_settings_file: {}: {why}\n", file.display());
        assert_eq!((out.status.success(), String::from_utf8(out.stderr).unwrap()), (false, expected.clone()));
        fails_in_one_sentence(&config, expected.trim_end());
    }
    assert!(command(&["audit", "verify", "--config", &config]).output().unwrap().status.success());
}
