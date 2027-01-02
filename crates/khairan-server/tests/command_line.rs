//! The binary as an operator runs it.
#![cfg(test)]

mod common;

use common::Folder;
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_khairan-server")).args(args).env_remove("KHAIRAN_OIDC_CLIENT_SECRET").output().unwrap()
}

#[test]
fn version_prints_the_version_and_nothing_else() {
    let out = run(&["version"]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("{}\n", khairan_server::version::line()));
    assert!(out.stderr.is_empty());
}

/// The tests turn on the store's feature `test-hooks`, for this program too. The CI and the release look for the end of
/// this line in what is installed, where it must not be.
#[test]
fn a_program_built_with_the_hooks_of_the_tests_says_so() {
    let said = String::from_utf8(run(&["version"]).stdout).unwrap();
    assert!(said.ends_with(", with the hooks of its tests: not to be installed\n"), "{said}");
}

#[test]
fn a_command_that_is_not_known_fails_and_says_so() {
    let out = run(&["start"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8(out.stderr).unwrap().starts_with("unknown command: start\n"));
}

#[test]
fn check_config_says_a_configuration_is_valid() {
    let folder = Folder::new();
    let out = run(&["check-config", "--config", &folder.site("127.0.0.1:8080")]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "the configuration is valid\n");
}

#[test]
fn check_config_and_serve_print_every_problem_and_fail() {
    let folder = Folder::new();
    let path = folder.file("config.toml", "nmae = 1\n", 0o600).display().to_string();
    for command in ["check-config", "serve"] {
        let out = run(&[command, "--config", &path]);
        assert_eq!(out.status.code(), Some(1));
        let said = String::from_utf8(out.stderr).unwrap();
        for key in ["nmae: ", "data_dir: ", "public_url: ", "identity_provider.issuer: "] {
            // A command says a plain sentence; the server's start writes it to its log.
            let start = if command == "serve" { format!("\"why\":\"{key}") } else { key.to_owned() };
            let found = said.lines().any(|line| if command == "serve" { line.contains(&start) } else { line.starts_with(&start) });
            assert!(found, "{command}, {key}: {said}");
        }
    }
}

#[test]
fn export_all_needs_a_new_folder_and_says_why_it_failed() {
    let folder = Folder::new();
    let config = folder.site("127.0.0.1:0");
    drop(khairan_server_store::Store::open(&folder.0.join("data")).unwrap());
    let taken = folder.dir("taken", 0o700).display().to_string();

    let out = run(&["export-all", &taken, "--config", &config]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8(out.stderr).unwrap(), "cannot export: there is already something there\n");
    assert!(out.stdout.is_empty());

    let out = run(&["export-all", "--config", &config]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr).unwrap().starts_with("export-all needs a folder before --config\n"));
}
