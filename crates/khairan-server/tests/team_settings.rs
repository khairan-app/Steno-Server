//! The file of `policy.team_settings_file`: what is refused at start, and what is handed out.
#![cfg(test)]

mod common;

use std::path::PathBuf;

use common::Folder;
use khairan_server::team_settings::{TeamSettings, load};

const ORBIS: &str = include_str!("team-settings.toml");

fn written(folder: &Folder, text: &[u8]) -> PathBuf {
    let path = folder.0.join("team.toml");
    std::fs::write(&path, text).unwrap();
    path
}

fn loaded(text: &str) -> TeamSettings {
    load(&written(&Folder::new(), text.as_bytes())).unwrap()
}

fn refused(text: &[u8]) -> String {
    let folder = Folder::new();
    let path = written(&folder, text);
    let why = load(&path).expect_err("the file was accepted");
    let start = format!("policy.team_settings_file: {}: ", path.display());
    why.strip_prefix(&start).unwrap_or_else(|| panic!("the key and the file are not named: {why}")).to_owned()
}

#[test]
fn what_cannot_be_handed_out_is_refused_with_its_line() {
    assert!(refused(b"[profile]\nteam = \n").starts_with("line 2: is not valid TOML: "));
    assert_eq!(refused(b"# Orbis\nteam = \"\xff\"\n"), "line 2: is not UTF-8 text");
    for format in ["2", "0", "\"1\"", "1.0", "true"] {
        let text = format!("# Orbis\nsteno_format = {format}\n");
        assert_eq!(refused(text.as_bytes()), "line 2: steno_format must be 1 or absent", "{format}");
    }
    for text in ["\n\n[company_ai]\nblock = true\n", "# a\n# b\ncompany_ai.block = true\n", "\n\ncompany_ai = 1\n"] {
        assert_eq!(refused(text.as_bytes()), "line 3: [company_ai] is reserved for the company's AI: remove it", "{text}");
    }
}

/// Passed over, such a list would let every title in (guarantee G3). The app refuses the whole file too:
/// « a value of the wrong type » in its contract.
#[test]
fn excluded_titles_that_are_not_a_list_of_texts_are_refused_with_their_line() {
    let list = "privacy.excluded_titles must be a list of texts";
    for (text, line) in [
        ("[privacy]\nexcluded_titles = \"zanzibar\"\n", 2),
        ("# a\n\n[privacy]\nexcluded_titles = true\n", 4),
        ("\nprivacy.excluded_titles = { zanzibar = true }\n", 2),
        ("privacy = { excluded_titles = 3 }\n", 1),
        ("[privacy.excluded_titles]\nzanzibar = true\n", 1),
        ("[privacy]\n\n[[privacy.excluded_titles]]\nword = \"zanzibar\"\n", 3),
        // The line of the one that is no text.
        ("[privacy]\nexcluded_titles = [\n  \"zanzibar\",\n  2026,\n]\n", 4),
        ("[privacy]\nexcluded_titles = [[\"zanzibar\"]]\n", 2),
    ] {
        assert_eq!(refused(text.as_bytes()), format!("line {line}: {list}"), "{text}");
    }
    for text in ["\nprivacy = \"zanzibar\"\n", "\nprivacy = []\n", "\n[[privacy]]\nexcluded_titles = [\"zanzibar\"]\n"] {
        assert_eq!(refused(text.as_bytes()), "line 2: privacy must be a table", "{text}");
    }
    for text in ["", "[privacy]\n", "[privacy]\nexcluded_titles = []\n", "[privacy]\nexcluded_titles = [\"\", 'zanzibar']\n"] {
        loaded(text);
    }
}

/// Zero shows a key written wrong, which is not refused: a newer app may know it.
#[test]
fn the_words_that_can_exclude_a_title_are_counted() {
    for (text, count) in [
        ("", 0),
        ("[privacy]\nexcluded_titles = []\n", 0),
        ("[privacy]\nexcluded_titles = [\"RH\", \"RH paie\", \"Entretien annuel\"]\n", 3),
        // Punctuation, an emoji, nothing: none excludes a title.
        ("[privacy]\nexcluded_titles = [\"***\", \"🔒\", \"\", \" \", \"🔒 RH\"]\n", 1),
        ("[Privacy]\nexcluded_titles = [\"RH\"]\n", 0),
        ("[privacy]\nexcluded-titles = [\"RH\"]\n", 0),
        ("[privacy]\nexcluded_title = [\"RH\"]\n", 0),
        ("excluded_titles = [\"RH\"]\n", 0),
    ] {
        assert_eq!(loaded(text).excluded_titles(), count, "{text}");
    }
}

#[test]
fn a_file_past_what_the_app_accepts_is_refused_as_written_or_as_handed_out() {
    let padding = |bytes: usize| format!("#{}\n", "x".repeat(bytes - 2));
    loaded(&padding(1_048_576));
    assert_eq!(refused(padding(1_048_577).as_bytes()), "is larger than 1048576 bytes");
    // Short as written, longer once every list has its spaces.
    let compact = format!("words=[{}]", "1,".repeat(500_000));
    assert!(refused(compact.as_bytes()).starts_with("is larger than 1048576 bytes once written again"));
}

#[test]
fn a_missing_file_a_relative_path_and_a_file_anybody_can_write_are_refused() {
    let folder = Folder::new();
    let open = written(&folder, b"");
    common::chmod(&open, 0o646);
    assert!(load(&open).unwrap_err().ends_with("anybody can write to it: chmod o-w"));
    let missing = Folder::new().0.join("none.toml");
    assert!(load(&missing).unwrap_err().contains("none.toml: cannot be read: "));
    assert!(load("team.toml".as_ref()).unwrap_err().ends_with("team.toml: must be an absolute path"));
}

#[test]
fn the_retention_is_left_out_whatever_its_value_and_the_operator_is_told() {
    for value in ["0", "1", "36500", "-1", "\"never\"", "[1]", "{ days = 1 }"] {
        for key in ["transcript_retention_days", "audio_retention_days"] {
            let told = loaded(&format!("[privacy]\n{key} = {value}\n")).left_out().unwrap();
            assert!(told.starts_with(&format!("the team settings hold privacy.{key}, not handed out")), "{told}");
            assert_eq!(loaded(&format!("[privacy]\n{key} = {value}\n")).digest(), loaded("[privacy]\n").digest(), "{key} = {value}");
        }
    }
    let both = loaded(ORBIS).left_out().unwrap();
    assert!(both.contains("privacy.audio_retention_days and privacy.transcript_retention_days"), "{both}");
    assert_eq!(loaded("privacy = { audio_retention_days = 3 }\n").digest(), loaded("[privacy]\n").digest());
    assert_eq!(loaded("privacy.transcript_retention_days = 3\n").digest(), loaded("[privacy]\n").digest());
    assert_eq!(loaded("[privacy]\nexcluded_titles = []\n").left_out(), None);
}

/// The digest is of the bytes handed out: comments, line endings and the order of keys change none.
#[test]
fn what_is_handed_out_changes_only_with_what_the_file_says() {
    let digest = loaded(ORBIS).digest();
    assert_eq!(loaded(ORBIS).digest(), digest);
    assert_eq!(loaded(&ORBIS.replace('\n', "\r\n")).digest(), digest);
    assert_eq!(loaded(&ORBIS.replace("ask ada", "ask bob")).digest(), digest);
    assert_eq!(loaded(&ORBIS.replace("steno_format = 1\n", "")).digest(), digest);
    assert_eq!(loaded(&ORBIS.replace("team = \"Orbis\"\nlanguage = \"fr\"", "language = \"fr\"\nteam = \"Orbis\"")).digest(), digest);
    assert_ne!(loaded(&ORBIS.replace("Brindille", "Glycine")).digest(), digest);
}
