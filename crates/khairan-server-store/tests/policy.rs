//! A rule of the company that the operator changed in the configuration is an event of the log,
//! written when the server starts with another value than the last time (#40).
#![cfg(test)]

mod common;

use common::*;
use khairan_server_store::{Creators, Rules, StorageLimits, Store, restore};

fn rules() -> Rules {
    Rules {
        transcripts_allowed: true,
        min_sync_interval_s: 1800,
        project_creators: Creators::Everyone,
        audit_retention_days: 365,
        sign_in_days: 7,
        max_file_bytes: 33_554_432,
        storage: StorageLimits::default(),
        allowed_groups: None,
        admin_group: None,
        team_settings: None,
    }
}

fn start_with(store: &Store, rules: &Rules) {
    store.keep_rules(at(1), rules).unwrap();
}

/// What each event of a change says: the rule, what it was and what it is.
fn changes(store: &Store) -> Vec<(String, String, String)> {
    let part = |line: &str, key: &str| {
        let after = line.split_once(&format!("\"{key}\":\"")).unwrap_or_else(|| panic!("no {key} in {line}")).1;
        after.split_once('"').unwrap().0.to_owned()
    };
    let lines = events(store).into_iter().filter(|line| line.contains("\"action\":\"policy_changed\""));
    lines.map(|line| (part(&line, "policy"), part(&line, "policy_was"), part(&line, "policy_now"))).collect()
}

fn said(of: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
    of.iter().map(|(a, b, c)| ((*a).to_owned(), (*b).to_owned(), (*c).to_owned())).collect()
}

#[test]
fn the_first_start_writes_none_and_a_change_is_written_once() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    start_with(&store, &rules());
    start_with(&store, &rules());
    assert_eq!(changes(&store), []);
    let changed = Rules {
        transcripts_allowed: false,
        min_sync_interval_s: 3600,
        project_creators: Creators::Administrators,
        audit_retention_days: 30,
        sign_in_days: 1,
        max_file_bytes: 1_000_000,
        allowed_groups: Some(vec!["orbis-staff".to_owned()]),
        admin_group: Some("orbis-admins".to_owned()),
        team_settings: Some("ab".repeat(32)),
        storage: StorageLimits { project: Some(100_000_000), person: Some(50_000_000), server: Some(900_000_000) },
    };
    start_with(&store, &changed);
    start_with(&store, &changed);
    assert_eq!(
        changes(&store),
        said(&[
            ("transcripts_allowed", "yes", "no"),
            ("min_sync_interval_s", "1800", "3600"),
            ("project_creators", "everyone", "administrators"),
            ("audit_retention_days", "365", "30"),
            ("sign_in_days", "7", "1"),
            ("max_file_bytes", "33554432", "1000000"),
            ("allowed_groups", "everyone", "some_groups"),
            ("admin_group", "none", "one_group"),
            ("team_settings", "none", "some"),
            ("max_project_bytes", "none", "100000000"),
            ("max_person_bytes", "none", "50000000"),
            ("max_server_bytes", "none", "900000000"),
        ])
    );
}

/// Which groups may create projects is said by a word: their names stay out of the log, and a list
/// that changed is said all the same.
#[test]
fn a_list_of_groups_that_changes_is_said_without_a_name() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let groups = |names: &[&str]| Rules { project_creators: Creators::Groups(names.iter().map(|n| (*n).to_owned()).collect()), ..rules() };
    start_with(&store, &groups(&["orbis-leads"]));
    start_with(&store, &groups(&["orbis-leads", "orbis-heads"]));
    // The same ones in another order are no change.
    start_with(&store, &groups(&["orbis-heads", "orbis-leads"]));
    assert_eq!(changes(&store), said(&[("project_creators", "some_groups", "some_groups")]));
    assert!(!events(&store).join("\n").contains("orbis-"));
}

/// Who may sign in and who administers change what people can do: another list of the same length,
/// or another group, is said, the same groups in another order are not, and no name of one is logged.
#[test]
fn who_signs_in_and_who_administers_are_rules_too() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let with = |allowed: &[&str], admin: Option<&str>| Rules {
        allowed_groups: Some(allowed.iter().map(|n| (*n).to_owned()).collect()),
        admin_group: admin.map(str::to_owned),
        ..rules()
    };
    start_with(&store, &with(&["orbis-staff", "orbis-guests"], Some("orbis-admins")));
    start_with(&store, &with(&["orbis-guests", "orbis-staff"], Some("orbis-admins")));
    assert_eq!(changes(&store), []);
    start_with(&store, &with(&["orbis-staff", "orbis-interns"], Some("orbis-ops")));
    start_with(&store, &with(&["orbis-staff", "orbis-interns"], None));
    start_with(&store, &rules());
    assert_eq!(
        changes(&store),
        said(&[
            ("allowed_groups", "some_groups", "some_groups"),
            ("admin_group", "one_group", "one_group"),
            ("admin_group", "one_group", "none"),
            ("allowed_groups", "some_groups", "everyone"),
        ])
    );
    assert!(!events(&store).join("\n").contains("orbis-"));
}

/// A restored log ends at the backup, and so do the rules it was written under: what differs from
/// them is written again, since the event of that change is gone with the rest.
#[test]
fn a_restored_server_says_what_differs_from_the_backup() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    start_with(&store, &rules());
    drop(store);
    let backup = tmp.0.join("backup");
    khairan_server_store::Operator::open(&tmp.data()).unwrap().backup(at(2), &backup).unwrap();
    let restored = tmp.0.join("restored");
    std::fs::create_dir(&restored).unwrap();
    std::fs::set_permissions(&restored, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    restore(at(3), &backup, &restored).unwrap();
    let store = Store::open(&restored).unwrap();
    start_with(&store, &Rules { sign_in_days: 30, ..rules() });
    assert_eq!(changes(&store), said(&[("sign_in_days", "7", "30")]));
}

#[test]
fn team_settings_added_changed_and_removed_are_each_an_event() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let with = |digest: Option<&str>| Rules { team_settings: digest.map(|d| d.repeat(32)), ..rules() };
    for digest in [None, Some("ab"), Some("ab"), Some("cd"), None] {
        start_with(&store, &with(digest));
    }
    assert_eq!(
        changes(&store),
        said(&[("team_settings", "none", "some"), ("team_settings", "some", "some"), ("team_settings", "some", "none")])
    );
}
