//! The configuration file, as an operator writes it: what is refused, and in which words.
#![cfg(test)]

mod common;

use std::ffi::OsString;
use std::net::IpAddr;

use common::{Folder, chmod};
use khairan_server::config::{Config, SECRET_VARIABLE, load};

const SECRET: &str = "made-up-client-secret-5f3a";

/// A folder holding a data directory, a secret file and a configuration that loads.
struct Site {
    folder: Folder,
    text: String,
}

impl Site {
    fn new() -> Self {
        let folder = Folder::new();
        let data = folder.dir("data", 0o700);
        let secret = folder.file("secret", &format!("{SECRET}\n"), 0o600);
        let text = format!(
            r#"data_dir = "{}"
public_url = "https://khairan.orbis.example"
name = "Orbis"
listen = "0.0.0.0:8080"

[reverse_proxy]
addresses = ["10.0.0.2"]

[identity_provider]
issuer = "https://login.orbis.example"
client_id = "khairan-server"
client_secret_file = "{}"

[access]
admin_group = "khairan-admins"
"#,
            data.display(),
            secret.display()
        );
        Self { folder, text }
    }

    /// Replaces `from`, which must be there: a change that changes nothing would test nothing.
    fn with(mut self, from: &str, to: &str) -> Self {
        assert!(self.text.contains(from), "not in the configuration: {from}");
        self.text = self.text.replacen(from, to, 1);
        self
    }

    fn without_line(mut self, start: &str) -> Self {
        assert!(self.text.lines().any(|line| line.starts_with(start)), "no line: {start}");
        self.text = self.text.lines().filter(|line| !line.starts_with(start)).map(|line| format!("{line}\n")).collect();
        self
    }

    fn load_with(&self, variable: Option<&str>) -> Result<Config, Vec<String>> {
        let path = self.folder.file("khairan.toml", &self.text, 0o600);
        load(&path, variable.map(OsString::from))
    }

    fn load(&self) -> Result<Config, Vec<String>> {
        self.load_with(None)
    }

    /// The problems, which must name each of the keys.
    fn refused(&self, keys: &[&str]) -> Vec<String> {
        let problems = self.load().expect_err("the configuration was accepted");
        for key in keys {
            let start = format!("{key}: ");
            assert!(problems.iter().any(|p| p.starts_with(&start)), "nothing about {key} in {problems:#?}");
        }
        assert!(!problems.iter().any(|p| p.contains(SECRET)), "a secret is printed: {problems:#?}");
        problems
    }
}

#[test]
fn a_minimal_configuration_loads_with_the_contract_defaults() {
    let config = Site::new().load().unwrap();
    assert_eq!(config.public_url, "https://khairan.orbis.example");
    assert_eq!(config.name, "Orbis");
    assert_eq!(config.policy.min_sync_interval_s, 1800);
    assert_eq!(config.policy.max_file_bytes, 33_554_432);
    assert!(config.policy.transcripts_allowed);
    assert_eq!(config.audit_retention_days, 365);
    assert_eq!(config.identity_provider.groups_claim, "groups");
    assert_eq!(config.identity_provider.client_secret.expose(), SECRET);
    assert_eq!(config.allowed_groups, None);
    assert_eq!(config.project_creators, None);
    assert!(config.tls.is_none());
    assert_eq!(config.proxy_addresses, ["10.0.0.2".parse::<IpAddr>().unwrap()]);
}

#[test]
fn a_build_is_called_old_only_when_the_operator_says_after_how_long() {
    assert_eq!(Site::new().load().unwrap().old_after_days, None);
    let after = |days: &str| Site::new().with("[access]", &format!("[version]\nold_after_days = {days}\n\n[access]"));
    assert_eq!(after("180").load().unwrap().old_after_days, Some(180));
    for days in ["0", "-1", "36501", "\"180\""] {
        after(days).refused(&["version.old_after_days"]);
    }
}

#[test]
fn a_configuration_file_that_a_group_or_others_can_write_is_refused() {
    // Whoever writes it chooses the identity provider, so who is signed in as whom.
    let site = Site::new();
    let path = site.folder.file("khairan.toml", &site.text, 0o600);
    for mode in [0o620, 0o602, 0o664, 0o646] {
        chmod(&path, mode);
        let problems = load(&path, None).expect_err("a configuration that others can write was accepted");
        let shown = path.display();
        assert_eq!(problems, [format!("{shown}: a group or others can write to it: chmod go-w {shown}")], "{mode:o}");
    }
    for mode in [0o600, 0o640, 0o644] {
        chmod(&path, mode);
        load(&path, None).unwrap();
    }
}

#[test]
fn an_authority_file_that_a_group_or_others_can_write_is_refused() {
    // Whoever writes it chooses whom the server believes.
    for mode in [0o620, 0o602, 0o664] {
        let site = Site::new();
        let path = authority(&site, "authority.pem", mode);
        let problems = site.with("client_id = ", &ca_file(&path)).refused(&["identity_provider.ca_file"]);
        let shown = path.display();
        assert_eq!(problems, [format!("identity_provider.ca_file: a group or others can write to it: chmod go-w {shown}")]);
    }
}

/// A made-up authority in a file of `site`.
fn authority(site: &Site, name: &str, mode: u32) -> std::path::PathBuf {
    let made = rcgen::generate_simple_self_signed(vec!["id.orbis.example".to_owned()]).unwrap();
    site.folder.file(name, &made.cert.pem(), mode)
}

fn ca_file(path: &std::path::Path) -> String {
    format!("ca_file = \"{}\"\nclient_id = ", path.display())
}

/// What loading says of a file in a folder: how the problem starts, the folder, and the outcome.
type Said = (String, std::path::PathBuf, Result<(), Vec<String>>);

/// Each file the server believes, in the folder `above` of a new site.
fn from_folder(above: &str, mode: u32) -> Vec<Said> {
    let load_of = |site: Site| site.load().map(|_config| ());
    let mut said = Vec::new();

    let site = Site::new();
    let folder = site.folder.dir(above, mode);
    let file = site.folder.file(&format!("{above}/khairan.toml"), &site.text, 0o600);
    let problems = load(&file, None).map(|_config| ());
    said.push((format!("{}: ", file.display()), folder, problems));

    let site = Site::new();
    let folder = site.folder.dir(above, mode);
    let file = site.folder.file(&format!("{above}/secret"), SECRET, 0o600);
    let line = format!("{above}/secret\"");
    let site = site.with("/secret\"", &format!("/{line}"));
    said.push((format!("identity_provider.client_secret_file: {} ", file.display()), folder, load_of(site)));

    let site = Site::new();
    let folder = site.folder.dir(above, mode);
    let file = authority(&site, &format!("{above}/authority.pem"), 0o644);
    let site = site.with("client_id = ", &ca_file(&file));
    said.push((format!("identity_provider.ca_file: {} ", file.display()), folder, load_of(site)));
    said
}

#[test]
fn a_file_in_a_folder_that_others_can_write_is_refused_with_what_to_do() {
    for (above, mode) in [("open", 0o777), ("open", 0o707), ("shared", 0o1777)] {
        for (start, folder, said) in from_folder(above, mode) {
            let shown = folder.display();
            let todo = match mode & 0o1000 {
                // Never advise to close a folder such as /tmp.
                0 => format!("chmod o-w {shown}"),
                _ => "move it to a folder of its own".to_owned(),
            };
            let expected = format!("{start}is inside {shown}, which others can write to: {todo}");
            assert_eq!(said.expect_err("accepted"), [expected], "{mode:o}");
        }
    }
}

/// Q51 refuses the folders that others can write to, not a group's.
#[test]
fn a_file_in_a_folder_that_a_group_can_write_is_accepted() {
    for (_, _, said) in from_folder("team", 0o775) {
        said.unwrap();
    }
}

#[test]
fn a_link_does_not_hide_where_a_file_is() {
    // The link sits in a closed folder and leads into an open one, then the other way round.
    let site = Site::new();
    site.folder.dir("open", 0o777);
    site.folder.file("open/secret", SECRET, 0o600);
    std::os::unix::fs::symlink(site.folder.0.join("open/secret"), site.folder.0.join("link")).unwrap();
    site.with("/secret\"", "/link\"").refused(&["identity_provider.client_secret_file"]);

    let site = Site::new();
    let open = site.folder.dir("open", 0o777);
    std::os::unix::fs::symlink(site.folder.0.join("secret"), open.join("link")).unwrap();
    site.with("/secret\"", "/open/link\"").refused(&["identity_provider.client_secret_file"]);
}

#[test]
fn an_unknown_key_is_named_wherever_it_is() {
    Site::new().with("name = ", "nmae = \"x\"\nname = ").refused(&["nmae"]);
    Site::new().with("client_id = ", "clientid = \"x\"\nclient_id = ").refused(&["identity_provider.clientid"]);
    Site::new().with("[access]", "[acces]\nadmin_group = \"x\"\n[access]").refused(&["acces"]);
}

#[test]
fn every_problem_is_reported_at_once() {
    Site::new()
        .with("name = \"Orbis\"", "name = 3")
        .with("listen = \"0.0.0.0:8080\"", "listen = \"everywhere\"")
        .without_line("client_id")
        .with("[access]", "[policy]\nmin_sync_interval_s = 60\n[access]")
        .refused(&["name", "listen", "identity_provider.client_id", "policy.min_sync_interval_s"]);
}

#[test]
fn a_server_name_that_reads_otherwise_than_it_is_written_is_refused() {
    Site::new().with("name = \"Orbis\"", "name = \"Orbis\\u202E\"").refused(&["name"]);
}

#[test]
fn a_secret_in_the_file_is_refused_and_never_repeated() {
    for line in [format!("client_secret = \"{SECRET}\""), format!("Client_Secret = \"{SECRET}\""), format!("secret = \"{SECRET}\"")] {
        let problems = Site::new().with("client_id = ", &format!("{line}\nclient_id = ")).load().expect_err("a secret was accepted");
        assert!(problems.iter().any(|p| p.contains("never goes in the configuration file")), "{problems:#?}");
        assert!(!problems.iter().any(|p| p.contains(SECRET)), "{problems:#?}");
    }
}

#[test]
fn a_file_that_is_not_toml_is_reported_without_its_text() {
    // The parser's own report quotes the line at fault, which may be the one with a secret.
    let problems = Site::new().with("client_id = ", &format!("client_secret = \"{SECRET}\nclient_id = ")).refused(&[]);
    assert!(problems[0].contains("line "), "{problems:#?}");
}

#[test]
fn the_secret_is_hidden_from_debug() {
    let config = Site::new().load().unwrap();
    let shown = format!("{config:?}");
    assert!(!shown.contains(SECRET), "{shown}");
    assert!(shown.contains("Secret(hidden)"), "{shown}");
}

#[test]
fn the_secret_comes_from_the_variable_or_from_a_file_never_both() {
    let site = Site::new().without_line("client_secret_file");
    assert_eq!(site.load_with(Some(SECRET)).unwrap().identity_provider.client_secret.expose(), SECRET);
    let problems = site.refused(&["identity_provider.client_secret_file"]);
    assert!(problems.iter().any(|p| p.contains(SECRET_VARIABLE)), "{problems:#?}");
    assert!(site.load_with(Some("")).is_err());
    assert!(Site::new().load_with(Some("another")).is_err());
}

#[test]
fn a_secret_file_that_others_can_reach_is_refused() {
    for mode in [0o640, 0o604, 0o620, 0o602] {
        let site = Site::new();
        chmod(&site.folder.0.join("secret"), mode);
        site.refused(&["identity_provider.client_secret_file"]);
    }
}

#[test]
fn a_secret_file_that_is_empty_too_big_or_not_a_file_is_refused() {
    for content in ["\n".to_owned(), "x".repeat(10_000)] {
        let site = Site::new();
        site.folder.file("secret", &content, 0o600);
        site.refused(&["identity_provider.client_secret_file"]);
    }
    Site::new().with("/secret\"", "/data\"").refused(&["identity_provider.client_secret_file"]);
}

#[test]
fn plain_http_outside_the_loopback_needs_a_declared_proxy() {
    let bare = |listen: &str| Site::new().without_line("[reverse_proxy]").without_line("addresses").with("0.0.0.0:8080", listen).load();
    for listen in ["0.0.0.0:8080", "192.0.2.10:8080", "[::]:8080", "[::ffff:127.0.0.1]:8080"] {
        let problems = bare(listen).expect_err("plain HTTP was accepted");
        assert!(problems.iter().any(|p| p.starts_with("listen: ")), "{listen}: {problems:#?}");
    }
    for listen in ["127.0.0.1:8080", "[::1]:8080"] {
        bare(listen).unwrap();
    }
}

#[test]
fn a_proxy_without_addresses_is_declared_and_believed_by_nobody() {
    let config = Site::new().without_line("addresses").load().unwrap();
    assert!(config.proxy_addresses.is_empty());
    Site::new().with("\"10.0.0.2\"", "\"proxy.orbis.example\"").refused(&["reverse_proxy.addresses"]);
}

#[test]
fn the_public_url_is_an_https_origin() {
    for url in [
        "http://khairan.orbis.example",
        "https://",
        "https://khairan.orbis.example/",
        "https://khairan.orbis.example/api",
        "https://khairan.orbis.example?x=1",
        "https://khairan.orbis.example#x",
        "https://lea@khairan.orbis.example",
        "https://khairan.orbis.example:0",
        "https://khairan.orbis.example:443",
        "https://[2001:db8::1]:443",
        "https://khairan.orbis.example:08443",
        "https://khairan.orbis.example:65536",
        "https://khairan.orbis.example:+443",
        "https://khairan orbis.example",
        "https://Khairan.orbis.example",
        "https://khairan..orbis.example",
        "https://[not-an-address]",
        "khairan.orbis.example",
    ] {
        Site::new().with("https://khairan.orbis.example", url).refused(&["public_url"]);
    }
    for url in ["https://khairan.orbis.example:8443", "https://192.0.2.10", "https://[2001:db8::1]:8443"] {
        assert_eq!(Site::new().with("https://khairan.orbis.example", url).load().unwrap().public_url, url);
    }
}

#[test]
fn plain_http_in_the_public_url_is_for_development_on_the_loopback_only() {
    let with = |url: &str, switch: &str| {
        Site::new().with("https://khairan.orbis.example", url).with("name = ", &format!("{switch}name = ")).load()
    };
    for url in ["http://127.0.0.1", "http://[::1]:8080"] {
        assert!(with(url, "").is_err(), "{url} without the switch");
        with(url, "insecure_development = true\n").unwrap();
    }
    for url in ["http://127.0.0.1:80", "http://localhost", "http://127.0.0.2", "http://192.0.2.10", "http://127.0.0.1.orbis.example"] {
        assert!(with(url, "insecure_development = true\n").is_err(), "{url}");
    }
}

#[test]
fn missing_identity_provider_settings_are_each_named() {
    Site::new()
        .without_line("[identity_provider]")
        .without_line("issuer")
        .without_line("client_id")
        .without_line("client_secret_file")
        .refused(&["identity_provider.issuer", "identity_provider.client_id", "identity_provider.client_secret_file"]);
    Site::new().with("https://login.orbis.example", "http://login.orbis.example").refused(&["identity_provider.issuer"]);
    Site::new().with("\"khairan-server\"", "\"\"").refused(&["identity_provider.client_id"]);
}

#[test]
fn a_server_whose_provider_sends_no_group_names_no_admin_group() {
    let config = Site::new().without_line("admin_group").load().unwrap();
    assert_eq!(config.admin_group, None);
    Site::new().with("\"khairan-admins\"", "\"\"").refused(&["access.admin_group"]);
}

#[test]
fn other_hosts_of_the_provider_are_hosts_with_an_optional_port() {
    assert!(Site::new().load().unwrap().identity_provider.other_hosts.is_empty());
    let with = |list: &str| Site::new().with("client_id = ", &format!("other_hosts = {list}\nclient_id = "));
    let config = with("[\"keys.orbis.example\", \"token.orbis.example:8443\"]").load().unwrap();
    assert_eq!(config.identity_provider.other_hosts, ["keys.orbis.example", "token.orbis.example:8443"]);
    for bad in ["https://keys.orbis.example", "keys.orbis.example/jwks", "*.orbis.example", "a@b.example", ""] {
        with(&format!("[\"{bad}\"]")).refused(&["identity_provider.other_hosts"]);
    }
}

#[test]
fn a_certificate_authority_of_the_company_is_read_from_a_file() {
    assert!(Site::new().load().unwrap().identity_provider.authorities.is_empty());
    let with = |content: &str, mode: u32| {
        let site = Site::new();
        let path = site.folder.file("authority.pem", content, mode);
        site.with("client_id = ", &format!("ca_file = \"{}\"\nclient_id = ", path.display()))
    };
    let made = rcgen::generate_simple_self_signed(vec!["id.orbis.example".to_owned()]).unwrap();
    assert_eq!(with(&made.cert.pem(), 0o644).load().unwrap().identity_provider.authorities.len(), 1);
    with("not a certificate", 0o644).refused(&["identity_provider.ca_file"]);
    with("-----BEGIN CERTIFICATE-----\nbm90aGluZw==\n-----END CERTIFICATE-----\n", 0o644).refused(&["identity_provider.ca_file"]);
    // Whoever writes it chooses whom the server believes.
    with(&made.cert.pem(), 0o646).refused(&["identity_provider.ca_file"]);
}

#[test]
fn no_key_turns_certificate_verification_off() {
    for key in ["insecure_skip_verify = true", "verify_tls = false", "tls_verify = false"] {
        let name = format!("identity_provider.{}", key.split(' ').next().unwrap());
        Site::new().with("client_id = ", &format!("{key}\nclient_id = ")).refused(&[&name]);
    }
}

#[test]
fn a_data_directory_that_others_can_read_is_refused() {
    for mode in [0o750, 0o705, 0o770, 0o777] {
        let site = Site::new();
        chmod(&site.folder.0.join("data"), mode);
        site.refused(&["data_dir"]);
    }
}

#[test]
fn a_data_directory_inside_a_world_writable_place_is_refused() {
    let site = Site::new();
    site.folder.dir("open", 0o777);
    site.folder.dir("open/data", 0o700);
    // Sticky or not: anybody can still create a neighbour, or the directory before the operator.
    let sticky = Site::new();
    sticky.folder.dir("open", 0o1777);
    sticky.folder.dir("open/data", 0o700);
    for site in [site, sticky] {
        site.with("/data\"", "/open/data\"").refused(&["data_dir"]);
    }
}

#[test]
fn a_link_does_not_hide_where_the_data_directory_is() {
    let site = Site::new();
    site.folder.dir("open", 0o777);
    site.folder.dir("open/data", 0o700);
    std::os::unix::fs::symlink(site.folder.0.join("open/data"), site.folder.0.join("link")).unwrap();
    site.with("/data\"", "/link\"").refused(&["data_dir"]);
}

#[test]
fn a_data_directory_that_is_missing_relative_or_a_file_is_refused() {
    Site::new().with("/data\"", "/nothing\"").refused(&["data_dir"]);
    Site::new().with("/data\"", "/secret\"").refused(&["data_dir"]);
    let site = Site::new();
    let line = format!("data_dir = \"{}\"", site.folder.0.join("data").display());
    site.with(&line, "data_dir = \"data\"").refused(&["data_dir"]);
}

#[test]
fn values_out_of_bounds_are_refused() {
    for (table, key, value) in [
        ("policy", "min_sync_interval_s", "1799"),
        ("policy", "min_sync_interval_s", "86401"),
        ("policy", "max_file_bytes", "33554433"),
        ("policy", "max_file_bytes", "0"),
        ("policy", "max_file_bytes", "-1"),
        ("policy", "transcripts_allowed", "\"no\""),
        ("audit_log", "retention_days", "0"),
    ] {
        Site::new().with("[access]", &format!("[{table}]\n{key} = {value}\n[access]")).refused(&[&format!("{table}.{key}")]);
    }
    for name in ["", "two\\nlines", &"x".repeat(121)] {
        Site::new().with("\"Orbis\"", &format!("\"{name}\"")).refused(&["name"]);
    }
    // An empty list would read as "nobody" as well as "everybody".
    Site::new().with("[access]", "[access]\nallowed_groups = []").refused(&["access.allowed_groups"]);
}

#[test]
fn who_may_create_projects_is_everyone_some_groups_or_the_administrators_alone() {
    let creators = |value: &str| {
        let site = Site::new().with("[access]", &format!("[access]\nproject_creators = {value}"));
        site.load().unwrap().project_creators
    };
    assert_eq!(creators("[\"team-leads\"]"), Some(vec!["team-leads".to_owned()]));
    assert_eq!(creators("[]"), Some(Vec::new()));
    Site::new().with("[access]", "[access]\nproject_creators = [\"\"]").refused(&["access.project_creators"]);
}

#[test]
fn a_certificate_and_its_key_replace_the_proxy() {
    let tls = |site: &Site, key_mode: u32| {
        let made = rcgen::generate_simple_self_signed(vec!["khairan.orbis.example".to_owned()]).unwrap();
        let cert = site.folder.file("cert.pem", &made.cert.pem(), 0o644);
        let key = site.folder.file("key.pem", &made.signing_key.serialize_pem(), key_mode);
        format!("[tls]\ncertificate_file = \"{}\"\nkey_file = \"{}\"\n", cert.display(), key.display())
    };

    let site = Site::new().without_line("[reverse_proxy]").without_line("addresses");
    let table = tls(&site, 0o600);
    let site = site.with("[identity_provider]", &format!("{table}[identity_provider]"));
    assert!(site.load().unwrap().tls.is_some());

    let both = Site::new();
    let table = tls(&both, 0o600);
    both.with("[identity_provider]", &format!("{table}[identity_provider]")).refused(&["tls"]);

    let readable = Site::new().without_line("[reverse_proxy]").without_line("addresses");
    let table = tls(&readable, 0o644);
    readable.with("[identity_provider]", &format!("{table}[identity_provider]")).refused(&["tls.key_file"]);

    let unmatched = Site::new().without_line("[reverse_proxy]").without_line("addresses");
    let table = tls(&unmatched, 0o600);
    let other = rcgen::generate_simple_self_signed(vec!["khairan.orbis.example".to_owned()]).unwrap();
    unmatched.folder.file("key.pem", &other.signing_key.serialize_pem(), 0o600);
    unmatched.with("[identity_provider]", &format!("{table}[identity_provider]")).refused(&["tls"]);

    Site::new()
        .without_line("[reverse_proxy]")
        .without_line("addresses")
        .with("[identity_provider]", "[tls]\ncertificate_file = \"/nothing\"\n[identity_provider]")
        .refused(&["tls.certificate_file", "tls.key_file"]);
}

#[test]
fn the_example_file_loads_with_its_commented_keys_too() {
    let example = include_str!("../../../docs/khairan-server.example.toml");
    let site = Site::new();
    let here = site.folder.0.display().to_string();
    let adapted = |text: &str| {
        text.replace("/var/lib/khairan-server", &format!("{here}/data"))
            .replace("/etc/khairan-server/client-secret", &format!("{here}/secret"))
    };
    let path = site.folder.file("example.toml", &adapted(example), 0o600);
    load(&path, None).unwrap();

    // A line starting with `#` and no space is an option left out: its name must exist too.
    let all: String = example
        .lines()
        .map(|line| match line.strip_prefix('#') {
            Some(option) if !option.is_empty() && !option.starts_with(' ') => format!("{option}\n"),
            _ => format!("{line}\n"),
        })
        .collect();
    let path = site.folder.file("all.toml", &adapted(&all), 0o600);
    let problems = load(&path, None).expect_err("TLS files of the example do not exist here");
    assert!(!problems.iter().any(|p| p.contains("not a key")), "{problems:#?}");
}

/// How long a sign-in lasts is also how long a person removed from the directory can still read.
#[test]
fn a_sign_in_lasts_a_week_unless_said_otherwise_and_ninety_days_at_most() {
    assert_eq!(Site::new().load().unwrap().sign_in_days, 7);
    let with = |days: &str| Site::new().with("[access]\n", &format!("[access]\nsign_in_days = {days}\n"));
    for days in [1, 90] {
        assert_eq!(with(&days.to_string()).load().unwrap().sign_in_days, days);
    }
    for bad in ["0", "91", "-1", "1.5", "\"7\""] {
        with(bad).refused(&["access.sign_in_days"]);
    }
}

#[test]
fn the_metrics_are_off_until_their_table_is_there() {
    assert_eq!(Site::new().load().unwrap().metrics, None);
    let on = Site::new().with("[access]", "[metrics]\n[access]").load().unwrap();
    assert_eq!(on.metrics, Some("127.0.0.1:9090".parse().unwrap()), "loopback unless another is written");
    let written = Site::new().with("[access]", "[metrics]\nlisten = \"10.0.0.5:9100\"\n[access]").load().unwrap();
    assert_eq!(written.metrics, Some("10.0.0.5:9100".parse().unwrap()));
    Site::new().with("[access]", "[metrics]\nlisten = \"0.0.0.0:8080\"\n[access]").refused(&["metrics.listen"]);
    Site::new().with("[access]", "[metrics]\nlisten = \"everywhere\"\n[access]").refused(&["metrics.listen"]);
    Site::new().with("[access]", "[metrics]\npath = \"/m\"\n[access]").refused(&["metrics.path"]);
}

#[test]
fn no_storage_limit_is_set_unless_the_operator_sets_one_in_megabytes() {
    let none = Site::new().load().unwrap().storage;
    assert_eq!((none.project, none.person, none.server), (None, None, None));
    let site = Site::new().with("[access]", "[policy]\nmax_project_mb = 2048\nmax_person_mb = 32\nmax_server_mb = 100000\n\n[access]");
    let set = site.load().unwrap().storage;
    assert_eq!((set.project, set.person, set.server), (Some(2_147_483_648), Some(33_554_432), Some(104_857_600_000)));
}

#[test]
fn a_storage_limit_that_cannot_hold_one_file_of_the_largest_size_is_refused_and_says_why() {
    for key in ["max_project_mb", "max_person_mb", "max_server_mb"] {
        for value in ["31", "0", "-1", "\"1 GB\""] {
            let site = Site::new().with("[access]", &format!("[policy]\n{key} = {value}\n\n[access]"));
            let problems = site.refused(&[&format!("policy.{key}")]);
            assert!(problems.iter().any(|p| p.contains("32 MB") || p.contains("whole number")), "{problems:#?}");
        }
        let site = Site::new().with("[access]", &format!("[policy]\n{key} = 31\n\n[access]"));
        let problems = site.refused(&[&format!("policy.{key}")]);
        assert!(problems.iter().any(|p| p.contains("cannot hold one file of the largest size")), "{problems:#?}");
        // The largest size is the operator's: under a smaller one, less is enough.
        let site = Site::new().with("[access]", &format!("[policy]\nmax_file_bytes = 1048576\n{key} = 1\n\n[access]"));
        site.load().unwrap();
    }
}
