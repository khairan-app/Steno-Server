//! The binary an operator starts.

use std::ffi::OsString;
use std::io::{self, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use khairan_server::api::app;
use khairan_server::config::{self, Config, SECRET_VARIABLE};
use khairan_server::data::{Data, maintain_daily};
use khairan_server::http::{Door, Info, Limits, Line, Log, panic_report, serve, serve_from, stop_signal};
use khairan_server::metrics::{self, Metrics};
use khairan_server::oauth;
use khairan_server::sign_in::{Provider, outbound};
use khairan_server::team_settings::{self, TeamSettings};
use khairan_server::version;
use khairan_server_outbound::ask_own_health;
use khairan_server_store::{Id, Operator, Person, ServedBy, Store, Time, Verification, check_backup, restore};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const USAGE: &str = "\
Usage: khairan-server <command>

Commands:
  serve --config <file>         Start the server
  check-config --config <file>  Read the configuration and report what is wrong, starting nothing
  admin list --config <file>    List the people who signed in
  admin bootstrap <person id> --config <file>
                                Make one of them the first administrator
  audit verify --config <file>  Check the audit log's chain
  audit export --config <file>  Print the audit log as JSON lines
  backup <new folder> --config <file>
                                Copy what the server keeps into a new folder, running or not
  restore <folder> --config <file>
                                Fill an empty data directory from a backup, server stopped
  check [<backup folder>] --config <file>
                                Look for damage in the data directory, or in a backup
  export-all <new folder> --config <file>
                                Write everything that was shared, as files the app opens alone
  health --config <file>        Ask the server running on this computer whether it answers
  version                       Print the version of this server
  help                          Print this help";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Serve(PathBuf),
    CheckConfig(PathBuf),
    ListPeople(PathBuf),
    Bootstrap(Id, PathBuf),
    VerifyAudit(PathBuf),
    ExportAudit(PathBuf),
    /// The new folder, then the configuration.
    Backup(PathBuf, PathBuf),
    Restore(PathBuf, PathBuf),
    /// Of a backup folder when there is one, of the data directory otherwise.
    Check(Option<PathBuf>, PathBuf),
    ExportAll(PathBuf, PathBuf),
    Health(PathBuf),
    Version,
    Help,
}

/// Reads the arguments that follow the program's name. An argument that is not known, or one too
/// many, is an error: a mistyped command must not look as if it had been obeyed.
fn parse(args: &[OsString]) -> Result<Command, String> {
    let [first, rest @ ..] = args else {
        return Err("a command is missing".into());
    };
    // An argument that is not UTF-8 matches no command and no option: its lossy form is only shown.
    let (command, rest) = match first.to_str() {
        Some("serve") => with_config("serve", rest, Command::Serve)?,
        Some("health") => with_config("health", rest, Command::Health)?,
        Some("check-config") => with_config("check-config", rest, Command::CheckConfig)?,
        Some("admin") => match rest.split_first().and_then(|(what, rest)| Some((what.to_str()?, rest))) {
            Some(("list", rest)) => with_config("admin list", rest, Command::ListPeople)?,
            Some(("bootstrap", rest)) => {
                // Named by id, never by an address: nothing an e-mail claims is trusted.
                let person = rest.split_first().and_then(|(id, rest)| Some((Id::parse(id.to_str()?)?, rest)));
                let Some((person, rest)) = person else { return Err("admin bootstrap needs the id that admin list shows".into()) };
                let (file, rest) = with_config("admin bootstrap", rest, |file| file)?;
                (Command::Bootstrap(person, file), rest)
            }
            _ => return Err("admin needs list or bootstrap".into()),
        },
        Some("audit") => match rest.split_first().and_then(|(what, rest)| Some((what.to_str()?, rest))) {
            Some(("verify", rest)) => with_config("audit verify", rest, Command::VerifyAudit)?,
            Some(("export", rest)) => with_config("audit export", rest, Command::ExportAudit)?,
            _ => return Err("audit needs verify or export".into()),
        },
        Some("backup") => with_folder("backup", rest, Command::Backup)?,
        Some("restore") => with_folder("restore", rest, Command::Restore)?,
        Some("export-all") => with_folder("export-all", rest, Command::ExportAll)?,
        Some("check") => match rest.first() {
            Some(first) if first != "--config" => with_folder("check", rest, |folder, file| Command::Check(Some(folder), file))?,
            _ => with_config("check", rest, |file| Command::Check(None, file))?,
        },
        Some("version" | "--version" | "-V") => (Command::Version, rest),
        Some("help" | "--help" | "-h") => (Command::Help, rest),
        _ => return Err(format!("unknown command: {}", first.to_string_lossy())),
    };
    match rest.first() {
        Some(extra) => Err(format!("unexpected argument: {}", extra.to_string_lossy())),
        None => Ok(command),
    }
}

/// Reads the `--config <file>` of a command, and gives what follows.
fn with_config<'a, T>(name: &str, args: &'a [OsString], command: fn(PathBuf) -> T) -> Result<(T, &'a [OsString]), String> {
    let [option, file, rest @ ..] = args else {
        return Err(format!("{name} needs --config <file>"));
    };
    if option != "--config" {
        return Err(format!("unexpected argument: {}", option.to_string_lossy()));
    }
    Ok((command(PathBuf::from(file)), rest))
}

/// Reads the folder of a command and then its `--config <file>`.
fn with_folder<'a>(
    name: &str,
    args: &'a [OsString],
    command: fn(PathBuf, PathBuf) -> Command,
) -> Result<(Command, &'a [OsString]), String> {
    let [folder, rest @ ..] = args else {
        return Err(format!("{name} needs a folder and --config <file>"));
    };
    // A forgotten folder must not make the option into one.
    if folder.as_encoded_bytes().starts_with(b"-") {
        return Err(format!("{name} needs a folder before {}", folder.to_string_lossy()));
    }
    let (file, rest) = with_config(name, rest, |file| file)?;
    Ok((command(PathBuf::from(folder), file), rest))
}

/// `eprintln` panics when standard error is closed.
fn write_line(line: Line) {
    let _ = writeln!(io::stderr(), "{line}");
}

/// The server's start. It writes to the log like the rest of its run, not the sentences of the
/// operator's commands.
fn start_from(file: PathBuf) -> ExitCode {
    let failed = |why: &str| write_line(Line::error("start_failed").said("why", why));
    let config = match read(file) {
        Ok(config) => config,
        Err(problems) => {
            problems.iter().for_each(|problem| failed(problem));
            return ExitCode::FAILURE;
        }
    };
    match start(config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            failed(&why);
            ExitCode::FAILURE
        }
    }
}

fn read(file: PathBuf) -> Result<Config, Vec<String>> {
    // A relative file is one typed on the command line, unlike the paths written inside it.
    let file = std::path::absolute(&file).unwrap_or(file);
    config::load(&file, std::env::var_os(SECRET_VARIABLE))
}

/// The configuration, or every problem it has, printed.
fn load(file: PathBuf) -> Option<Config> {
    read(file).map_err(|problems| problems.iter().for_each(|problem| eprintln!("{problem}"))).ok()
}

/// Serves until the stop signal. The store opens before the port does: nothing listens for a
/// server that cannot keep what it is sent.
fn start(config: Config) -> Result<(), String> {
    let team_settings = team_settings_of(&config)?.map(Arc::new);
    let mut store = Store::open(&config.data_dir).map_err(|e| format!("cannot open the data directory: {e}"))?;
    store.limit_storage(config.storage);
    let info = Info {
        rules: config.rules(team_settings.as_deref()),
        server_id: store.server_id().to_string(),
        name: config.name.clone(),
        public_url: config.public_url.clone(),
        policy: config.policy,
        team_settings,
        everyone_creates_projects: config.project_creators.is_none(),
        old_after_days: config.old_after_days,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| format!("cannot start: {e}"))?;
    let updated = store.updated_from_copy().is_some();
    // Dropping the runtime waits for the store's calls in progress: none is cut in the middle.
    runtime.block_on(listen(config, info, Data::new(store), updated))
}

async fn listen(config: Config, info: Info, data: Data, updated: bool) -> Result<(), String> {
    let stop = stop_signal().map_err(|e| format!("cannot catch the stop signal: {e}"))?;
    let cannot = |e: io::Error| format!("cannot listen on {}: {e}", config.listen);
    let listener = TcpListener::bind(config.listen).await.map_err(cannot)?;
    let address = listener.local_addr().map_err(cannot)?;
    // `eprintln` panics when standard error is closed.
    let log: Log = Arc::new(write_line);
    log(Line::info("listening").address("address", address).said("public_url", &info.public_url));
    if updated {
        let kept = "the database is kept as it was for 30 days, as server.db.before-update in the data directory";
        log(Line::info("database_updated").said("why", kept));
    }
    if let Some(team) = info.team_settings.as_deref() {
        let words = u64::try_from(team.excluded_titles()).unwrap_or(u64::MAX);
        log(Line::info("team_settings_loaded").number("excluded_titles", words));
        if let Some(why) = team.left_out() {
            log(Line::warn("team_settings_left_out").said("why", &why));
        }
    }
    let metrics = Arc::new(Metrics::default());
    let limits = Limits::default();
    if let Some(at) = config.metrics {
        let cannot = |e: io::Error| format!("metrics: cannot listen on {at}: {e}");
        let listener = TcpListener::bind(at).await.map_err(cannot)?;
        log(Line::info("metrics_listening").address("address", listener.local_addr().map_err(cannot)?));
        // Plain HTTP and no sign-in, as a scraper speaks. It ends with the process.
        let router = metrics::router(metrics.clone(), data.clone());
        tokio::spawn(serve(listener, router, None, Limits { connections: 16, ..limits }, std::future::pending()));
    }
    let client = outbound(&config, khairan_server_outbound::Limits::default()).map_err(|e| format!("identity_provider: {e}"))?;
    let provider = Provider::new(&config, client);
    let clock: oauth::Clock = Arc::new(SystemTime::now);
    let sign_in = oauth::router(&config, provider, data.clone(), log.clone(), clock.clone());
    let app = app(&info, data.clone(), sign_in, clock, &limits, log.clone(), metrics.clone());
    // Last of what can fail, so that the log says what the server served with, and before the
    // retention deletes anything.
    let rules = info.rules.clone();
    data.run(move |store| store.keep_rules(Time::now(), &rules)).await.map_err(|e| format!("cannot keep the policy: {e}"))?;
    tokio::spawn(maintain_daily(data, config.audit_retention_days, log.clone(), metrics));
    // The metrics have a listener of their own, which the proxy has nothing to do with.
    let door = Door::new(config.proxy_addresses, log);
    serve_from(door, listener, app, config.tls.map(TlsAcceptor::from), limits, stop).await;
    Ok(())
}

fn team_settings_of(config: &Config) -> Result<Option<TeamSettings>, String> {
    config.team_settings_file.as_deref().map(team_settings::load).transpose()
}

fn check_config(config: &Config) -> Result<(), String> {
    if let Some(team) = team_settings_of(config)? {
        print(format_args!("words of privacy.excluded_titles in effect: {}", team.excluded_titles()))?;
        if let Some(why) = team.left_out() {
            print(format_args!("{why}"))?;
        }
    }
    print(format_args!("the configuration is valid"))
}

/// The handle of the operator's commands on the data directory of this configuration.
fn operator(config: &Config) -> Result<Operator, String> {
    Operator::open(&config.data_dir).map_err(|e| format!("cannot open the data directory: {e}"))
}

/// A name or an address as it goes to the operator's terminal: nothing in it can move the cursor,
/// start a line or turn the text around.
fn shown(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

fn address(person: &Person) -> String {
    person.email.as_deref().map_or_else(|| "-".to_owned(), shown)
}

fn list_people(config: &Config) -> Result<(), String> {
    for person in operator(config)?.people().map_err(|e| format!("cannot list the people: {e}"))? {
        let role = match (person.administrator, person.by_group) {
            (false, _) => "member",
            (true, false) => "administrator",
            (true, true) => "administrator (by group)",
        };
        let account = if person.closed { "closed" } else { "open" };
        print(format_args!("{}  {role}  {account}  {}  {}", person.id, shown(name_of(&person)), address(&person)))?;
    }
    Ok(())
}

/// The command line is English: what the pages call « ancien membre ».
fn name_of(person: &Person) -> &str {
    person.name.as_deref().unwrap_or("former member")
}

fn bootstrap(config: &Config, person: Id) -> Result<(), String> {
    let named = operator(config)?.bootstrap_administrator(Time::now(), person).map_err(|e| match e {
        khairan_server_store::Error::Conflict => "there is already an administrator".to_owned(),
        khairan_server_store::Error::NotFound => "nobody with this id has signed in, or the account is closed".to_owned(),
        e => format!("cannot name the administrator: {e}"),
    })?;
    print(format_args!("{} ({}) is now an administrator", shown(name_of(&named)), address(&named)))
}

fn verify_audit(config: &Config) -> Result<(), String> {
    match operator(config)?.verify_audit().map_err(|e| format!("cannot read the audit log: {e}"))? {
        Verification::Intact { events } => print(format_args!("the audit log verifies: {events} events")),
        Verification::Broken { at } => Err(format!("the audit log does not verify: event {at} does not fit")),
    }
}

fn export_audit(config: &Config) -> Result<(), String> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    operator(config)?.export_audit(&mut out).map_err(|e| format!("the export was cut: {e}"))?;
    out.flush().map_err(|e| format!("the export was cut: {e}"))
}

fn backup(config: &Config, folder: &Path) -> Result<(), String> {
    operator(config)?.backup(Time::now(), folder).map_err(|e| match e.is_disk_full() {
        true => "cannot write the backup: the disk is full, and nothing was left of it".to_owned(),
        false => format!("cannot write the backup: {e}"),
    })?;
    print(format_args!("backup written to {}", folder.display()))
}

fn restore_from(config: &Config, folder: &Path) -> Result<(), String> {
    let made = restore(Time::now(), folder, &config.data_dir).map_err(|e| format!("cannot restore: {e}"))?;
    let made = made.rfc3339();
    print(format_args!(
        "restored the backup of {made}. Every computer is signed out.\n\
         This is the server as it was then: people removed from a project since then can read it again, accounts closed \
         since then are open again, and meetings withdrawn since then are back, as are meetings removed and projects \
         deleted since then. Names erased since then are back. Ask the owners of the projects to look at their members and their meetings.\n\
         Meetings shared since then are not here: the apps delete the copies they fetched of them."
    ))
}

fn export_all(config: &Config, folder: &Path) -> Result<(), String> {
    let server = ServedBy { name: &config.name, version: env!("CARGO_PKG_VERSION") };
    let done = operator(config)?.export_all(Time::now(), &server, folder).map_err(|e| match e.is_disk_full() {
        true => "cannot export: the disk is full, and nothing was left of the export".to_owned(),
        false => format!("cannot export: {e}"),
    })?;
    let of = |n: u64, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let (projects, meetings) = (of(done.projects, "project"), of(done.meetings, "meeting"));
    print(format_args!("exported {projects} and {meetings} to {}", folder.display()))?;
    print(format_args!("this folder holds everything that was shared: protect it as a backup"))
}

/// One line for each damage, on standard output, and a failure when there is any.
fn check(config: &Config, folder: Option<&Path>) -> Result<(), String> {
    let found = match folder {
        Some(folder) => check_backup(folder),
        None => operator(config)?.check(),
    };
    let found = found.map_err(|e| format!("cannot check: {e}"))?;
    for damage in &found {
        print(format_args!("{damage}"))?;
    }
    match found.len() {
        0 => print(format_args!("nothing is damaged")),
        _ => Err(String::new()),
    }
}

/// What a container asks of its own server. Silent when it answers.
fn health(config: &Config) -> Result<(), String> {
    // A server that listens on every address is asked on the loopback one.
    let address = match config.listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    let address = SocketAddr::new(address, config.listen.port());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("cannot start: {e}"))?;
    let asked = ask_own_health(address, config.tls.is_some(), Duration::from_secs(3));
    runtime.block_on(asked).map_err(|why| format!("not healthy at {address}: {why}"))
}

/// `println` panics when the reader has gone.
fn print(line: std::fmt::Arguments<'_>) -> Result<(), String> {
    writeln!(io::stdout(), "{line}").map_err(|e| format!("cannot write the answer: {e}"))
}

/// Runs a command that needs the configuration. Its failure is one sentence.
fn with(file: PathBuf, run: impl FnOnce(Config) -> Result<(), String>) -> ExitCode {
    let Some(config) = load(file) else { return ExitCode::FAILURE };
    match run(config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            // Empty when the command has said it all on standard output.
            if !why.is_empty() {
                let _ = writeln!(io::stderr(), "{why}");
            }
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|panic| write_line(panic_report(panic))));
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match parse(&args) {
        Ok(Command::Version) => println!("{}", version::line()),
        Ok(Command::Help) => println!("{USAGE}"),
        Ok(Command::CheckConfig(file)) => return with(file, |config| check_config(&config)),
        Ok(Command::Serve(file)) => return start_from(file),
        Ok(Command::ListPeople(file)) => return with(file, |config| list_people(&config)),
        Ok(Command::Bootstrap(person, file)) => return with(file, |config| bootstrap(&config, person)),
        Ok(Command::VerifyAudit(file)) => return with(file, |config| verify_audit(&config)),
        Ok(Command::ExportAudit(file)) => return with(file, |config| export_audit(&config)),
        Ok(Command::Backup(folder, file)) => return with(file, |config| backup(&config, &folder)),
        Ok(Command::Restore(folder, file)) => return with(file, |config| restore_from(&config, &folder)),
        Ok(Command::ExportAll(folder, file)) => return with(file, |config| export_all(&config, &folder)),
        Ok(Command::Health(file)) => return with(file, |config| health(&config)),
        Ok(Command::Check(folder, file)) => return with(file, |config| check(&config, folder.as_deref())),
        Err(reason) => {
            eprintln!("{reason}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_command_is_read_in_each_of_its_forms() {
        for form in ["version", "--version", "-V"] {
            assert_eq!(parse(&args(&[form])), Ok(Command::Version));
        }
        for form in ["help", "--help", "-h"] {
            assert_eq!(parse(&args(&[form])), Ok(Command::Help));
        }
        assert_eq!(parse(&args(&["serve", "--config", "a.toml"])), Ok(Command::Serve("a.toml".into())));
        assert_eq!(parse(&args(&["backup", "b", "--config", "a"])), Ok(Command::Backup("b".into(), "a".into())));
        assert_eq!(parse(&args(&["restore", "b", "--config", "a"])), Ok(Command::Restore("b".into(), "a".into())));
        assert_eq!(parse(&args(&["export-all", "b", "--config", "a"])), Ok(Command::ExportAll("b".into(), "a".into())));
        assert_eq!(parse(&args(&["check", "--config", "a"])), Ok(Command::Check(None, "a".into())));
        assert_eq!(parse(&args(&["check", "b", "--config", "a"])), Ok(Command::Check(Some("b".into()), "a".into())));
        let check = parse(&args(&["check-config", "--config", "a.toml"]));
        assert_eq!(check, Ok(Command::CheckConfig("a.toml".into())));
    }

    #[test]
    fn a_missing_unknown_or_extra_argument_is_an_error() {
        assert_eq!(parse(&[]), Err("a command is missing".into()));
        assert_eq!(parse(&args(&["start"])), Err("unknown command: start".into()));
        assert_eq!(parse(&args(&["version", "now"])), Err("unexpected argument: now".into()));
        assert_eq!(parse(&args(&["serve"])), Err("serve needs --config <file>".into()));
        assert_eq!(parse(&args(&["serve", "--config"])), Err("serve needs --config <file>".into()));
        assert_eq!(parse(&args(&["serve", "--conf", "a"])), Err("unexpected argument: --conf".into()));
        assert_eq!(parse(&args(&["serve", "--config", "a", "b"])), Err("unexpected argument: b".into()));
        assert_eq!(parse(&args(&["admin"])), Err("admin needs list or bootstrap".into()));
        assert_eq!(parse(&args(&["audit", "prune"])), Err("audit needs verify or export".into()));
        assert_eq!(parse(&args(&["backup"])), Err("backup needs a folder and --config <file>".into()));
        assert_eq!(parse(&args(&["backup", "--config", "a"])), Err("backup needs a folder before --config".into()));
        assert_eq!(parse(&args(&["restore", "there"])), Err("restore needs --config <file>".into()));
    }
}
