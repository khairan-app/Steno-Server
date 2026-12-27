//! The binary as an operator runs it.
#![cfg(test)]

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_khairan-server")).args(args).output().unwrap()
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
    let out = run(&["serve"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8(out.stderr).unwrap().starts_with("unknown command: serve\n"));
}
