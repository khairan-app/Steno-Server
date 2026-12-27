//! The threat model names the tests that hold each of its rows: a name that is no test any more
//! would leave a line that says more than is checked.
#![cfg(test)]

use std::path::{Path, PathBuf};

#[test]
fn every_test_the_threat_model_names_is_there() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let design = read(&root.join("docs/design.md"));
    let table = design.split_once("### Threats and mitigations\n").unwrap().1.split_once("\n### ").unwrap().0;
    let rust = sources(&root.join("crates"), "rs");
    let pages = sources(&root.join("web/e2e"), "ts");

    let mut named = 0;
    for row in table.lines().filter(|line| line.starts_with('|')).skip(2) {
        let held = row.trim_end_matches('|').rsplit('|').next().unwrap().trim();
        assert!(!held.is_empty(), "nothing said: {row}");
        // What CI runs is named by its path.
        if held.starts_with("CI:") {
            continue;
        }
        for name in held.split('`').skip(1).step_by(2) {
            let found = if name.contains(' ') {
                pages.iter().any(|text| text.contains(&format!("test('{name}'")))
            } else {
                rust.iter().any(|text| is_a_test(text, name))
            };
            assert!(found, "no test is called `{name}`: {row}");
            named += 1;
        }
    }
    assert!(named > 100, "the table was not read: {named}");
}

/// A function of that name under a test attribute.
fn is_a_test(source: &str, name: &str) -> bool {
    source.match_indices(&format!("fn {name}(")).any(|(at, _)| {
        let before: Vec<_> = source[..at].lines().rev().take(4).collect();
        before.iter().any(|line| line.trim_start().starts_with("#[test") || line.trim_start().starts_with("#[tokio::test"))
    })
}

fn sources(folder: &Path, extension: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path: PathBuf = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|found| found == extension) {
                found.push(read(&path));
            }
        }
    }
    found
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|why| panic!("{path:?}: {why}"))
}
