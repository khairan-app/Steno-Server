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
    assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("khairan-server {}\n", env!("CARGO_PKG_VERSION")));
    assert!(out.stderr.is_empty());
}

#[test]
fn a_command_that_is_not_known_fails_and_says_so() {
    let out = run(&["start"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8(out.stderr).unwrap().starts_with("unknown command: start\n"));
}

/// A configuration that loads, and its path.
fn site(folder: &Folder) -> String {
    let data = folder.dir("data", 0o700);
    let secret = folder.file("secret", "made-up-client-secret\n", 0o600);
    let text = format!(
        "data_dir = \"{}\"\npublic_url = \"https://khairan.orbis.example\"\nname = \"Orbis\"\n\
         listen = \"127.0.0.1:8080\"\n[identity_provider]\nissuer = \"https://login.orbis.example\"\n\
         client_id = \"khairan-server\"\nclient_secret_file = \"{}\"\n[access]\nadmin_group = \"admins\"\n",
        data.display(),
        secret.display()
    );
    folder.file("config.toml", &text, 0o600).display().to_string()
}

#[test]
fn check_config_says_a_configuration_is_valid() {
    let folder = Folder::new();
    let out = run(&["check-config", "--config", &site(&folder)]);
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
            assert!(said.lines().any(|line| line.starts_with(key)), "{command}, {key}: {said}");
        }
    }
}

#[test]
fn serve_says_that_the_storage_is_not_wired_and_stops() {
    let folder = Folder::new();
    let out = run(&["serve", "--config", &site(&folder)]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stderr).unwrap().contains("storage is not wired"));
}
