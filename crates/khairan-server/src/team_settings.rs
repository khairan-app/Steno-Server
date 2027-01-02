//! The team settings of `policy.team_settings_file`, in the app's own format (contract, sections 4
//! and 13). The server reads the file once and writes it again: what it hands out holds no comment
//! and nothing of how long a computer keeps anything (#91).

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use axum::body::Bytes;
use khairan_server_store::FileHash;
use toml::Table;
use toml::de::DeTable;

use crate::config::read_file;
use crate::excluded_titles::ExcludedTitles;

/// The highest `steno_format` this server hands out.
pub(crate) const FORMAT: u32 = 1;
/// What the app accepts of team settings, in bytes.
const LARGEST: u64 = 1024 * 1024;
/// The keys of `[privacy]` that are not handed out: shortening them deletes.
const RETENTION: [&str; 2] = ["audio_retention_days", "transcript_retention_days"];

/// A file that passed every check, as it is handed out.
#[derive(Debug)]
pub struct TeamSettings {
    pub(crate) body: Bytes,
    pub(crate) hash: FileHash,
    left_out: Vec<&'static str>,
    excluded_titles: ExcludedTitles,
}

impl TeamSettings {
    /// The digest of the bytes handed out.
    pub fn digest(&self) -> String {
        self.hash.to_string()
    }

    /// A meeting of this title is confidential: it holds a word of `privacy.excluded_titles`.
    pub(crate) fn exclude(&self, title: &str) -> bool {
        self.excluded_titles.hold(title)
    }

    /// How many words of `privacy.excluded_titles` can exclude a title. Zero may be a key written wrong,
    /// which is not refused: a newer app may know it.
    pub fn excluded_titles(&self) -> usize {
        self.excluded_titles.count
    }

    /// The keys of the file that are not handed out.
    pub(crate) fn kept_back(&self) -> Vec<String> {
        self.left_out.iter().map(|key| format!("privacy.{key}")).collect()
    }

    /// The bytes handed out, as text.
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// What to tell the operator when the file holds what is not handed out.
    pub fn left_out(&self) -> Option<String> {
        let keys = self.kept_back();
        (!keys.is_empty()).then(|| {
            let keys = keys.join(" and ");
            format!("the team settings hold {keys}, not handed out: a server never changes how long a computer keeps anything")
        })
    }
}

/// Reads and checks the file. The problem starts with the key and the file it is about.
pub fn load(path: &Path) -> Result<TeamSettings, String> {
    read(path).map_err(|why| format!("policy.team_settings_file: {}: {why}", path.display()))
}

fn read(path: &Path) -> Result<TeamSettings, String> {
    // Whoever writes this file chooses settings of every connected computer.
    if fs::metadata(path).is_ok_and(|file| file.permissions().mode() & 0o002 != 0) {
        return Err("anybody can write to it: chmod o-w".to_owned());
    }
    let bytes = read_file(path, LARGEST, false)?;
    let text = std::str::from_utf8(&bytes).map_err(|error| {
        let before = bytes.get(..error.valid_up_to()).unwrap_or_default();
        format!("line {}: is not UTF-8 text", 1 + before.iter().filter(|b| **b == b'\n').count())
    })?;
    let line = |at: usize| 1 + text.bytes().take(at).filter(|b| *b == b'\n').count();
    let not_toml = |error: toml::de::Error| {
        let at = error.span().map_or(0, |span| span.start);
        format!("line {}: is not valid TOML: {}", line(at), error.message())
    };
    let mut table: Table = text.parse().map_err(not_toml)?;
    // Read a second time for the line of a key: a table does not keep it.
    let spanned = DeTable::parse(text).map_err(not_toml)?;
    let at_key = |key: &str| line(spanned.get_ref().get_key_value(key).map_or(0, |(key, _)| key.span().start));

    if table.contains_key("company_ai") {
        return Err(format!("line {}: [company_ai] is reserved for the company's AI: remove it", at_key("company_ai")));
    }
    match table.get("steno_format") {
        None => {
            table.insert("steno_format".to_owned(), i64::from(FORMAT).into());
        }
        Some(format) if format.as_integer() == Some(i64::from(FORMAT)) => {}
        Some(_) => return Err(format!("line {}: steno_format must be {FORMAT} or absent", at_key("steno_format"))),
    }
    let excluded_titles = excluded_titles(spanned.get_ref()).map_err(|(at, why)| format!("line {}: {why}", line(at)))?;
    let mut left_out = Vec::new();
    if let Some(privacy) = table.get_mut("privacy").and_then(toml::Value::as_table_mut) {
        left_out.extend(RETENTION.into_iter().filter(|key| privacy.remove(*key).is_some()));
    }

    // The keys come out sorted, so one file gives the same bytes at every start.
    let body = toml::to_string(&table).map_err(|error| format!("cannot be written again: {error}"))?;
    if u64::try_from(body.len()).map_or(true, |len| len > LARGEST) {
        return Err(format!("is larger than {LARGEST} bytes once written again, which the app refuses"));
    }
    Ok(TeamSettings { hash: FileHash::of(body.as_bytes()), body: body.into(), left_out, excluded_titles })
}

/// The words of `privacy.excluded_titles`. Written as anything but a list of texts, they would protect
/// nothing (guarantee G3), and the app refuses such a file whole: where that is, and why, quoting nothing.
fn excluded_titles(keys: &DeTable<'_>) -> Result<ExcludedTitles, (usize, &'static str)> {
    let Some((key, privacy)) = keys.get_key_value("privacy") else { return Ok(ExcludedTitles::new([])) };
    let privacy = privacy.get_ref().as_table().ok_or((key.span().start, "privacy must be a table"))?;
    let Some((key, words)) = privacy.get_key_value("excluded_titles") else { return Ok(ExcludedTitles::new([])) };
    let why = "privacy.excluded_titles must be a list of texts";
    let words = words.get_ref().as_array().ok_or((key.span().start, why))?;
    let words: Result<Vec<_>, _> = words.iter().map(|word| word.get_ref().as_str().ok_or((word.span().start, why))).collect();
    Ok(ExcludedTitles::new(words?))
}
