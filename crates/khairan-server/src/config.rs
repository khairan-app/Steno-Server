//! The configuration file. It is refused as a whole when anything in it is unknown, wrong or unsafe,
//! with every problem at once, and no problem ever repeats a value that could be a secret.

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File};
use std::io::Read as _;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use khairan_server_store::{Creators, Rules, StorageLimits, is_read_only, is_unclean};
use tokio_rustls::rustls::pki_types::pem::PemObject as _;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{self, ServerConfig};
use toml::{Table, Value};

use crate::team_settings::TeamSettings;

/// The environment variable that holds the identity provider's client secret.
pub const SECRET_VARIABLE: &str = "KHAIRAN_OIDC_CLIENT_SECRET";

/// The contract's largest shared file, 32 MB.
const LARGEST_FILE: u64 = 32 * 1024 * 1024;

/// A configuration that passed every check.
#[derive(Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    /// `https://host[:port]`, or a loopback `http://` origin in development.
    pub public_url: String,
    pub name: String,
    pub listen: SocketAddr,
    /// Set when TLS ends here; otherwise a proxy ends it, or nothing does on the loopback.
    pub tls: Option<Arc<ServerConfig>>,
    /// The only addresses a forwarded client address is to be believed from.
    pub proxy_addresses: Vec<IpAddr>,
    pub identity_provider: IdentityProvider,
    /// Its members manage the server; `None` when the provider sends no group.
    pub admin_group: Option<String>,
    /// The groups allowed to sign in; `None` lets everyone the provider knows.
    pub allowed_groups: Option<Vec<String>>,
    /// The groups whose members may create projects, besides the administrators; `None` lets
    /// everyone, an empty list only the administrators.
    pub project_creators: Option<Vec<String>>,
    pub policy: Policy,
    /// How much a project, a person and the server may hold (`[policy] max_…_mb`); none by default.
    pub storage: StorageLimits,
    /// Read by `serve` and `check-config` only, so that a broken file stops no other command.
    pub team_settings_file: Option<PathBuf>,
    pub audit_retention_days: u32,
    /// How long a sign-in of the app lasts before the person goes through the provider again.
    pub sign_in_days: u32,
    /// Where the metrics are served; `None`, the default, serves them nowhere.
    pub metrics: Option<SocketAddr>,
    /// After how many days the administrators are told that this build is old; `None`, never.
    pub old_after_days: Option<u32>,
}

impl Config {
    /// What the server runs with: what the log says when it changes, and what the administrators read.
    pub fn rules(&self, team_settings: Option<&TeamSettings>) -> Rules {
        Rules {
            transcripts_allowed: self.policy.transcripts_allowed,
            min_sync_interval_s: self.policy.min_sync_interval_s,
            project_creators: match &self.project_creators {
                None => Creators::Everyone,
                Some(groups) if groups.is_empty() => Creators::Administrators,
                Some(groups) => Creators::Groups(groups.clone()),
            },
            audit_retention_days: self.audit_retention_days,
            sign_in_days: self.sign_in_days,
            max_file_bytes: self.policy.max_file_bytes,
            storage: self.storage,
            allowed_groups: self.allowed_groups.clone(),
            admin_group: self.admin_group.clone(),
            team_settings: team_settings.map(TeamSettings::digest),
        }
    }
}

#[derive(Debug)]
pub struct IdentityProvider {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Secret,
    pub groups_claim: String,
    /// Hosts, besides the issuer's, that the provider answers from.
    pub other_hosts: Vec<String>,
    /// Certificate authorities trusted in addition to the system's.
    pub authorities: Vec<CertificateDer<'static>>,
}

/// What `GET /api/v1/server` announces.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub transcripts_allowed: bool,
    pub min_sync_interval_s: u64,
    pub max_file_bytes: u64,
}

/// A value that is never shown.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(hidden)")
    }
}

/// TLS 1.2 and 1.3 with `aws-lc-rs`, the one provider of this server, for HTTP/1.1.
pub fn tls_config(certificates: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> Result<ServerConfig, rustls::Error> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .with_no_client_auth()
        .with_single_cert(certificates, key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

/// Reads and checks the file, and what it points at. `secret_variable` is the value of
/// [`SECRET_VARIABLE`]. Each problem starts with the key it is about.
pub fn load(path: &Path, secret_variable: Option<OsString>) -> Result<Config, Vec<String>> {
    // Whoever can write this file chooses the identity provider.
    let text = only_its_owner_writes(path)
        .and_then(|()| read_file(path, 64 * 1024, false))
        .and_then(|bytes| closed_above(path).map(|()| bytes))
        .and_then(text_of);
    let text = text.map_err(|why| vec![format!("{}: {why}", path.display())])?;
    let table = text.parse::<Table>().map_err(|error| {
        // Not the parser's own report: it quotes the line at fault, which may hold a secret.
        let before = error.span().and_then(|span| text.get(..span.start)).unwrap_or_default();
        let line = before.split('\n').count();
        let column = before.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
        vec![format!("{}: line {line}, column {column}: {}", path.display(), error.message())]
    })?;
    read_config(table, secret_variable)
}

fn read_config(table: Table, secret_variable: Option<OsString>) -> Result<Config, Vec<String>> {
    let mut problems = Vec::new();
    let p = &mut problems;
    let mut root = Section { name: "", keys: table };

    let development = root.boolean(p, "insecure_development").unwrap_or(false);
    let data_dir = root.required(p, "data_dir").and_then(|dir| root.check(p, "data_dir", data_directory(&dir)));
    let public_url =
        root.required(p, "public_url").and_then(|url| root.check(p, "public_url", public_origin(&url, development).map(|()| url)));
    let name = root.required(p, "name").and_then(|name| {
        let name = one_line(name, 120).and_then(|name| match name.chars().any(is_unclean) {
            true => Err("holds a character that hides or turns text around".to_owned()),
            false => Ok(name),
        });
        root.check(p, "name", name)
    });
    let listen = root.required(p, "listen").and_then(|listen| {
        let address = listen.parse::<SocketAddr>().map_err(|_error| "must be an address and a port, as 127.0.0.1:8080");
        root.check(p, "listen", address.map_err(str::to_owned))
    });

    let tls_table = root.section(p, "tls");
    let has_tls = tls_table.is_some();
    let tls = tls_table.and_then(|table| read_tls(p, table));

    let proxy = root.section(p, "reverse_proxy");
    let has_proxy = proxy.is_some();
    let mut proxy_addresses = Vec::new();
    if let Some(mut proxy) = proxy {
        for address in proxy.list(p, "addresses").unwrap_or_default() {
            let parsed = address.parse::<IpAddr>().map_err(|_error| "must list IP addresses".to_owned());
            proxy_addresses.extend(proxy.check(p, "addresses", parsed));
        }
        proxy.finish(p);
    }

    if has_tls && has_proxy {
        p.push("tls: give a certificate here or declare [reverse_proxy], not both".to_owned());
    }
    if !has_tls && !has_proxy && listen.is_some_and(|listen: SocketAddr| !listen.ip().is_loopback()) {
        p.push(
            "listen: plain HTTP is only served on a loopback address: add [tls], or declare the proxy that ends TLS \
             in [reverse_proxy]"
                .to_owned(),
        );
    }

    let mut provider = root.section(p, "identity_provider").unwrap_or_else(|| Section::empty("identity_provider"));
    let issuer = provider.required(p, "issuer").and_then(|issuer| provider.check(p, "issuer", https_issuer(&issuer).map(|()| issuer)));
    let client_id = provider.required(p, "client_id").and_then(|id| provider.check(p, "client_id", one_line(id, 256)));
    let groups_claim = match provider.string(p, "groups_claim") {
        Some(claim) => provider.check(p, "groups_claim", one_line(claim, 256)),
        None => Some("groups".to_owned()),
    };
    let mut other_hosts = Vec::new();
    for host in provider.list(p, "other_hosts").unwrap_or_default() {
        let checked = match host_of(&host) {
            Some(_) => Ok(host),
            None => Err("must list hosts, as keys.orbis.example or keys.orbis.example:8443".to_owned()),
        };
        other_hosts.extend(provider.check(p, "other_hosts", checked));
    }
    let mut authorities = Vec::new();
    if let Some(path) = provider.string(p, "ca_file") {
        authorities = provider.check(p, "ca_file", authority_file(Path::new(&path))).unwrap_or_default();
    }
    let secret_file = provider.string(p, "client_secret_file");
    let secret = client_secret(secret_file, secret_variable);
    let client_secret = provider.check(p, "client_secret_file", secret);
    provider.finish(p);

    let mut access = root.section(p, "access").unwrap_or_else(|| Section::empty("access"));
    let admin_group = access.string(p, "admin_group").and_then(|group| access.check(p, "admin_group", one_line(group, 256)));
    let allowed_groups = access.list(p, "allowed_groups").and_then(|groups| {
        let groups: Result<Vec<_>, _> = groups.into_iter().map(|group| one_line(group, 256)).collect();
        // An empty list could mean nobody as well as everybody.
        let groups = groups.and_then(|groups| match groups.is_empty() {
            true => Err("is empty: name the groups, or remove the key to let everyone sign in".to_owned()),
            false => Ok(groups),
        });
        access.check(p, "allowed_groups", groups)
    });
    let project_creators = access.list(p, "project_creators").and_then(|groups| {
        let groups: Result<Vec<_>, _> = groups.into_iter().map(|group| one_line(group, 256)).collect();
        access.check(p, "project_creators", groups)
    });
    let sign_in_days = access.number(p, "sign_in_days", 1, 90).and_then(|days| u32::try_from(days).ok()).unwrap_or(7);
    access.finish(p);

    let mut policy = root.section(p, "policy").unwrap_or_else(|| Section::empty("policy"));
    let transcripts_allowed = policy.boolean(p, "transcripts_allowed").unwrap_or(true);
    let min_sync_interval_s = policy.number(p, "min_sync_interval_s", 1800, 86_400).unwrap_or(1800);
    let max_file_bytes = policy.number(p, "max_file_bytes", 1, LARGEST_FILE).unwrap_or(LARGEST_FILE);
    let largest = max_file_bytes;
    let storage = StorageLimits {
        project: storage_limit(p, &mut policy, "max_project_mb", largest),
        person: storage_limit(p, &mut policy, "max_person_mb", largest),
        server: storage_limit(p, &mut policy, "max_server_mb", largest),
    };
    let team_settings_file = policy.string(p, "team_settings_file").map(PathBuf::from);
    policy.finish(p);

    let mut audit = root.section(p, "audit_log").unwrap_or_else(|| Section::empty("audit_log"));
    let retention = audit.number(p, "retention_days", 1, 36_500).unwrap_or(365);
    let audit_retention_days = u32::try_from(retention).unwrap_or(365);
    audit.finish(p);

    let mut version = root.section(p, "version").unwrap_or_else(|| Section::empty("version"));
    let old_after_days = version.number(p, "old_after_days", 1, 36_500).and_then(|days| u32::try_from(days).ok());
    version.finish(p);

    let metrics = root.section(p, "metrics").and_then(|mut table| {
        let written = table.string(p, "listen").unwrap_or_else(|| "127.0.0.1:9090".to_owned());
        let address = written.parse::<SocketAddr>().map_err(|_error| "must be an address and a port, as 127.0.0.1:9090");
        let address = address.and_then(|address| match Some(address) == listen && address.port() != 0 {
            true => Err("is the address of the server: the metrics have a port of their own"),
            false => Ok(address),
        });
        let address = table.check(p, "listen", address.map_err(str::to_owned));
        table.finish(p);
        address
    });
    root.finish(p);

    let (
        true,
        Some(data_dir),
        Some(public_url),
        Some(name),
        Some(listen),
        Some(issuer),
        Some(client_id),
        Some(client_secret),
        Some(groups_claim),
    ) = (problems.is_empty(), data_dir, public_url, name, listen, issuer, client_id, client_secret, groups_claim)
    else {
        return Err(problems);
    };
    Ok(Config {
        data_dir,
        public_url,
        name,
        listen,
        tls,
        proxy_addresses,
        identity_provider: IdentityProvider { issuer, client_id, client_secret, groups_claim, other_hosts, authorities },
        admin_group,
        allowed_groups,
        project_creators,
        policy: Policy { transcripts_allowed, min_sync_interval_s, max_file_bytes },
        storage,
        team_settings_file,
        audit_retention_days,
        sign_in_days,
        metrics,
        old_after_days,
    })
}

/// The unit of the storage limits, the one of "32 MB".
const MEGABYTE: u64 = 1024 * 1024;

/// A limit written in megabytes, in bytes. One that could not take the largest file the server
/// accepts is a mistake, of unit as often as not.
fn storage_limit(p: &mut Vec<String>, policy: &mut Section, key: &str, largest_file: u64) -> Option<u64> {
    // Up to a petabyte: far past any disk, and far from what a number can hold.
    let bytes = policy.number(p, key, 0, 1_000_000_000)?.saturating_mul(MEGABYTE);
    let enough = match bytes < largest_file {
        true => Err(format!(
            "cannot hold one file of the largest size the server takes ({} MB): give at least {}, or remove the key for no limit",
            largest_file.div_ceil(MEGABYTE),
            largest_file.div_ceil(MEGABYTE)
        )),
        false => Ok(bytes),
    };
    policy.check(p, key, enough)
}

fn read_tls(p: &mut Vec<String>, mut table: Section) -> Option<Arc<ServerConfig>> {
    let certificates = table.required(p, "certificate_file").and_then(|path| {
        let read = certificate_file(Path::new(&path));
        table.check(p, "certificate_file", read)
    });
    let key = table.required(p, "key_file").and_then(|path| {
        let read = read_file(Path::new(&path), 64 * 1024, true)
            .and_then(|pem| PrivateKeyDer::from_pem_slice(&pem).map_err(|_error| "holds no PEM private key".to_owned()));
        table.check(p, "key_file", read)
    });
    table.finish(p);
    match tls_config(certificates?, key?) {
        Ok(config) => Some(Arc::new(config)),
        Err(error) => {
            p.push(format!("tls: the certificate and the key cannot be used: {error}"));
            None
        }
    }
}

fn certificate_file(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    let pem = read_file(path, 1024 * 1024, false)?;
    let all: Result<Vec<_>, _> = CertificateDer::pem_slice_iter(&pem).collect();
    all.ok().filter(|all| !all.is_empty()).ok_or_else(|| "holds no PEM certificate".to_owned())
}

/// The company's own authorities. Whoever writes this file chooses whom the server believes.
fn authority_file(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    only_its_owner_writes(path)?;
    let all = certificate_file(path)?;
    closed_above(path).map_err(|why| format!("{} {why}", path.display()))?;
    let mut roots = rustls::RootCertStore::empty();
    for certificate in &all {
        roots.add(certificate.clone()).map_err(|_error| "holds a certificate that cannot be used".to_owned())?;
    }
    Ok(all)
}

/// One table of the file. A key is removed as it is read: what is left at the end is unknown.
struct Section {
    name: &'static str,
    keys: Table,
}

impl Section {
    fn empty(name: &'static str) -> Self {
        Self { name, keys: Table::new() }
    }

    fn path(&self, key: &str) -> String {
        let dot = if self.name.is_empty() { "" } else { "." };
        format!("{}{dot}{}", self.name, key.escape_debug())
    }

    fn problem(&self, p: &mut Vec<String>, key: &str, why: &str) {
        p.push(format!("{}: {why}", self.path(key)));
    }

    fn check<T>(&self, p: &mut Vec<String>, key: &str, result: Result<T, String>) -> Option<T> {
        result.map_err(|why| self.problem(p, key, &why)).ok()
    }

    fn take<T>(&mut self, p: &mut Vec<String>, key: &str, kind: &str, as_kind: fn(Value) -> Option<T>) -> Option<T> {
        let value = self.keys.remove(key)?;
        let read = as_kind(value);
        if read.is_none() {
            self.problem(p, key, &format!("must be {kind}"));
        }
        read
    }

    fn string(&mut self, p: &mut Vec<String>, key: &str) -> Option<String> {
        self.take(p, key, "a string", |value| match value {
            Value::String(string) => Some(string),
            _ => None,
        })
    }

    fn required(&mut self, p: &mut Vec<String>, key: &str) -> Option<String> {
        if !self.keys.contains_key(key) {
            self.problem(p, key, "is missing");
        }
        self.string(p, key)
    }

    fn boolean(&mut self, p: &mut Vec<String>, key: &str) -> Option<bool> {
        self.take(p, key, "true or false", |value| value.as_bool())
    }

    fn number(&mut self, p: &mut Vec<String>, key: &str, least: u64, most: u64) -> Option<u64> {
        let value = self.keys.remove(key)?;
        let number = value.as_integer().and_then(|n| u64::try_from(n).ok()).filter(|n| (least..=most).contains(n));
        if number.is_none() {
            self.problem(p, key, &format!("must be a whole number from {least} to {most}"));
        }
        number
    }

    fn list(&mut self, p: &mut Vec<String>, key: &str) -> Option<Vec<String>> {
        self.take(p, key, "a list of strings", |value| match value {
            Value::Array(values) => values.into_iter().map(|v| v.as_str().map(str::to_owned)).collect(),
            _ => None,
        })
    }

    fn section(&mut self, p: &mut Vec<String>, key: &'static str) -> Option<Self> {
        let keys = self.take(p, key, "a table", |value| match value {
            Value::Table(table) => Some(table),
            _ => None,
        });
        keys.map(|keys| Self { name: key, keys })
    }

    fn finish(self, p: &mut Vec<String>) {
        for key in self.keys.keys() {
            let why = if key.to_ascii_lowercase().contains("secret") {
                "a secret never goes in the configuration file: use identity_provider.client_secret_file or the \
                 environment variable"
            } else {
                "is not a key of this file"
            };
            self.problem(p, key, why);
        }
    }
}

fn one_line(value: String, most: usize) -> Result<String, String> {
    if value.trim().is_empty() || value.chars().count() > most || value.chars().any(char::is_control) {
        return Err(format!("must be one line of 1 to {most} characters"));
    }
    Ok(value)
}

/// `host[:port]` in the one form a browser and the app write it. Returns the host.
fn host_of(authority: &str) -> Option<&str> {
    let (host, port) = if authority.starts_with('[') {
        let (host, port) = authority.split_at(authority.find(']')? + 1);
        host.strip_prefix('[')?.strip_suffix(']')?.parse::<Ipv6Addr>().ok()?;
        (host, if port.is_empty() { None } else { Some(port.strip_prefix(':')?) })
    } else {
        let (host, port) = authority.split_once(':').map_or((authority, None), |(host, port)| (host, Some(port)));
        let label = |label: &str| !label.is_empty() && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if host.len() > 253 || !host.split('.').all(label) {
            return None;
        }
        (host, port)
    };
    let port_is_valid = |port: &str| port.bytes().all(|b| b.is_ascii_digit()) && !port.starts_with('0') && port.parse::<u16>().is_ok();
    port.is_none_or(port_is_valid).then_some(host)
}

fn public_origin(url: &str, development: bool) -> Result<(), String> {
    // The app compares origins, and an origin leaves out its scheme's own port.
    if url.ends_with(if url.starts_with("https://") { ":443" } else { ":80" }) {
        return Err("writes out the port its scheme already means: leave it out".to_owned());
    }
    if url.strip_prefix("https://").and_then(host_of).is_some() {
        return Ok(());
    }
    match url.strip_prefix("http://").and_then(host_of) {
        Some("127.0.0.1" | "[::1]") if development => Ok(()),
        _ => Err("must be https://host[:port], in lowercase, without path, query or user name (http://127.0.0.1 or \
                  http://[::1] with insecure_development = true)"
            .to_owned()),
    }
}

fn https_issuer(issuer: &str) -> Result<(), String> {
    let plain = !issuer.contains(|c: char| c == '?' || c == '#' || c.is_whitespace() || c.is_control());
    let authority = issuer.strip_prefix("https://").map(|rest| rest.split('/').next().unwrap_or_default());
    match authority.and_then(host_of) {
        Some(_) if plain => Ok(()),
        _ => Err("must be an https:// address, without query or user name".to_owned()),
    }
}

fn client_secret(file: Option<String>, variable: Option<OsString>) -> Result<Secret, String> {
    let value = match (file, variable) {
        (Some(_), Some(_)) => return Err(format!("the secret is given twice: here and in {SECRET_VARIABLE}")),
        (None, None) => return Err(format!("is missing: give it, or set {SECRET_VARIABLE}")),
        (Some(file), None) => {
            let file = Path::new(&file);
            let bytes = read_file(file, 4096, true)?;
            closed_above(file).map_err(|why| format!("{} {why}", file.display()))?;
            text_of(bytes)?
        }
        (None, Some(variable)) => variable.into_string().map_err(|_value| format!("{SECRET_VARIABLE} is not text"))?,
    };
    let value = value.trim_end_matches(['\n', '\r']);
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err("the secret is empty or is not one line".to_owned());
    }
    Ok(Secret(value.to_owned()))
}

fn text_of(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_bytes| "is not UTF-8 text".to_owned())
}

/// Reads a regular file of `most` bytes at most. A `private` one is refused when anybody but its
/// owner can read or change it.
pub(crate) fn read_file(path: &Path, most: u64, private: bool) -> Result<Vec<u8>, String> {
    let unreadable = |error: std::io::Error| format!("cannot be read: {error}");
    if !path.is_absolute() {
        return Err("must be an absolute path".to_owned());
    }
    // Before opening: opening a pipe would wait for a writer.
    if !fs::metadata(path).map_err(unreadable)?.is_file() {
        return Err("is not a file".to_owned());
    }
    let file = File::open(path).map_err(unreadable)?;
    if private && file.metadata().map_err(unreadable)?.permissions().mode() & 0o077 != 0 {
        return Err("can be reached by others than its owner: chmod 600".to_owned());
    }
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes).map_err(unreadable)?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > most) {
        return Err(format!("is larger than {most} bytes"));
    }
    Ok(bytes)
}

/// A file whose content the server believes is its owner's to change. A file that is not there is
/// said by who reads it.
fn only_its_owner_writes(path: &Path) -> Result<(), String> {
    match fs::metadata(path) {
        Ok(file) if file.permissions().mode() & 0o022 != 0 => {
            Err(format!("a group or others can write to it: chmod go-w {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Nor can others put another file in its place, from a folder above it. A group that can write
/// there still can (Q51).
fn closed_above(file: &Path) -> Result<(), String> {
    let unreadable = |error: std::io::Error| format!("cannot be read: {error}");
    // As written and as resolved: a link may sit in one place and lead to another.
    let resolved = fs::canonicalize(file).map_err(unreadable)?;
    for folder in file.ancestors().skip(1).chain(resolved.ancestors().skip(1)) {
        if folder.as_os_str().is_empty() {
            continue;
        }
        let mode = fs::metadata(folder).map_err(unreadable)?.permissions().mode();
        // Asked for each folder: a mount may start at any of them.
        if mode & 0o002 != 0 && others_write(mode, is_read_only(folder).map_err(unreadable)?) {
            // A sticky folder is a shared one, as /tmp: closing it would break the system.
            let todo = match mode & 0o1000 {
                0 => format!("chmod o-w {}", folder.display()),
                _ => "move it to a folder of its own".to_owned(),
            };
            return Err(format!("is inside {}, which others can write to: {todo}", folder.display()));
        }
    }
    Ok(())
}

/// Whether others can write into a folder. On a read-only mount nobody can, whatever its mode says:
/// Kubernetes mounts a `ConfigMap` or a `Secret` as a folder of mode 0777 or 1777.
fn others_write(mode: u32, read_only: bool) -> bool {
    mode & 0o002 != 0 && !read_only
}

/// The data directory must exist, be its owner's alone, and sit where nobody can swap it.
fn data_directory(dir: &str) -> Result<PathBuf, String> {
    let dir = PathBuf::from(dir);
    if !dir.is_absolute() {
        return Err("must be an absolute path".to_owned());
    }
    let unreadable = |error: std::io::Error| format!("cannot be used: {error} (create it with mode 700)");
    let metadata = fs::metadata(&dir).map_err(unreadable)?;
    if !metadata.is_dir() {
        return Err("is not a directory".to_owned());
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err("can be reached by others than its owner: chmod 700".to_owned());
    }
    // As written and as resolved: a link may sit in one place and lead to another.
    let resolved = fs::canonicalize(&dir).map_err(unreadable)?;
    for parent in dir.ancestors().skip(1).chain(resolved.ancestors().skip(1)) {
        if fs::metadata(parent).map_err(unreadable)?.permissions().mode() & 0o002 != 0 {
            return Err(format!("is inside {}, which anybody can write to", parent.display()));
        }
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn others_write_into_a_folder_by_its_mode_unless_its_mount_is_read_only() {
        for mode in [0o700, 0o755, 0o775, 0o2775, 0o1755] {
            assert!(!others_write(mode, false), "{mode:o}");
        }
        for mode in [0o777, 0o707, 0o1777, 0o2777, 0o3777] {
            assert!(others_write(mode, false), "{mode:o}");
            assert!(!others_write(mode, true), "{mode:o} on a read-only mount");
        }
    }
}
