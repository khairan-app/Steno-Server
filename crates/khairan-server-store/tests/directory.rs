#![cfg(test)]
//! What the identity provider last said of who is signed in (#84): how long it holds, what renews
//! or ends a sign-in, and how the provider's tokens are kept.

mod common;

use std::time::Duration;

use common::*;
use khairan_server_store::{Error, Held, Refresh, SignIn, Store, Word};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const QUARTER: Duration = Duration::from_secs(15 * 60);
const SECRET: &str = "made-up-refresh-token-of-the-provider";

fn says(administrator: bool) -> Word {
    Word::Says { administrator_by_group: Some(administrator), project_creator: false, groups: Vec::new() }
}

fn count(o: &TempDir, table: &str) -> i64 {
    raw(&o.data()).query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

fn who(subject: &'static str) -> SignIn<'static> {
    SignIn {
        issuer: "https://id.orbis.example",
        subject,
        name: subject,
        email: None,
        device_name: "",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    }
}

#[test]
fn a_sign_in_is_asked_about_once_in_the_interval() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let held = Held::Device(sign_in(&store, "ada").1.device);
    store.keep_provider_token(held, SECRET).unwrap();
    assert!(store.directory_due(at(15 * 60 - 1), held, QUARTER).unwrap().is_none());
    let due = store.directory_due(at(15 * 60), held, QUARTER).unwrap().unwrap();
    assert_eq!((due.subject.as_str(), due.token.as_deref()), ("ada", Some(SECRET)));
    assert!(store.directory_answered(at(15 * 60), held, says(false)).unwrap());
    assert!(store.directory_due(at(16 * 60), held, QUARTER).unwrap().is_none());
    // A clock put back is not a reason to wait longer.
    assert!(store.directory_due(at(0), held, QUARTER).unwrap().is_some());
}

#[test]
fn a_word_holds_for_a_day_at_most_and_the_app_is_refused_then() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, tokens) = sign_in(&store, "ada");
    let held = Held::Device(tokens.device);
    assert!(store.directory_answered(at(23 * HOUR), held, Word::Silent).unwrap());
    let Refresh::Rotated(last) = store.refresh(at(DAY - 60), &tokens.refresh_token).unwrap() else { panic!("refused too soon") };
    // The access token does not outlive the word.
    store.authenticate(at(DAY - 1), &last.access_token).unwrap();
    assert!(matches!(store.authenticate(at(DAY), &last.access_token), Err(Error::Unauthorized)));
    assert!(matches!(store.refresh(at(DAY), &last.refresh_token).unwrap(), Refresh::Refused));
    assert_audited(&store, &[("action", "sign_in_ended"), ("device", &tokens.device.to_string())]);
    assert_eq!(count(&tmp, "provider_token"), 0);
}

#[test]
fn a_new_word_counts_the_day_again_and_silence_does_not() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let held = Held::Device(sign_in(&store, "ada").1.device);
    assert!(store.directory_answered(at(20 * HOUR), held, says(false)).unwrap());
    assert!(store.directory_answered(at(40 * HOUR), held, Word::Silent).unwrap());
    assert!(!store.directory_answered(at(20 * HOUR + DAY), held, Word::Silent).unwrap());
    assert!(!store.directory_answered(at(20 * HOUR + DAY), held, says(false)).unwrap(), "what ended does not come back");
}

#[test]
fn a_clock_put_back_does_not_make_a_word_last() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, tokens) = sign_in(&store, "ada");
    let held = Held::Device(tokens.device);
    assert!(store.directory_answered(at(20 * HOUR), held, Word::Silent).unwrap());
    assert!(matches!(store.authenticate(at(HOUR), &tokens.access_token), Err(Error::Unauthorized)));
    assert!(matches!(store.refresh(at(HOUR), &tokens.refresh_token).unwrap(), Refresh::Refused));

    // Nor an access token that has not expired, asked about ten minutes after the hour it is now.
    let (_, young) = sign_in(&store, "bob");
    assert!(store.directory_answered(at(10 * 60), Held::Device(young.device), Word::Silent).unwrap());
    store.authenticate(at(5 * 60), &young.access_token).unwrap();
    assert!(matches!(store.authenticate(at(60), &young.access_token), Err(Error::Unauthorized)));
}

#[test]
fn a_refusal_ends_the_device_or_the_session_and_closes_nothing() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, tokens) = sign_in(&store, "ada");
    let opened = store.open_session(at(0), &who("ada")).unwrap();
    for held in [Held::Device(tokens.device), Held::Session(opened.session)] {
        store.keep_provider_token(held, SECRET).unwrap();
        assert!(!store.directory_answered(at(60), held, Word::Refused).unwrap());
        assert!(events(&store).pop().unwrap().contains("sign_in_ended"));
        assert!(store.directory_due(at(DAY), held, QUARTER).unwrap().is_none(), "nothing left to ask about");
        store.keep_provider_token(held, SECRET).unwrap();
    }
    assert_eq!(count(&tmp, "provider_token"), 0, "nothing is kept for what has ended");
    assert!(matches!(store.refresh(at(61), &tokens.refresh_token).unwrap(), Refresh::Refused), "not a closed account");
    assert!(matches!(store.session(at(61), &opened.token), Err(Error::Unauthorized)));
    store.open_session(at(62), &who("ada")).unwrap();
}

#[test]
fn a_new_word_changes_the_roles_the_directory_gives_and_says_so() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, tokens) = sign_in(&store, "ada");
    let actor = store.authenticate(at(1), &tokens.access_token).unwrap();
    let held = Held::Device(tokens.device);
    for (administrator, action) in [(true, "administrator_granted_by_group"), (false, "administrator_removed_by_group")] {
        let word = Word::Says { administrator_by_group: Some(administrator), project_creator: administrator, groups: Vec::new() };
        assert!(store.directory_answered(at(2), held, word).unwrap());
        let account = store.transaction(at(3), |tx| tx.account(&actor)).unwrap();
        assert_eq!((account.administrator, account.in_creator_group), (administrator, administrator));
        assert_audited(&store, &[("action", action)]);
    }
}

#[test]
fn every_way_a_sign_in_ends_deletes_its_token() {
    let o = Orbis::new();
    let (_, bob) = sign_in(&o.store, "bob");
    let cleo = o.store.open_session(at(0), &who("cleo")).unwrap();
    o.store.keep_provider_token(Held::Device(bob.device), SECRET).unwrap();
    o.store.keep_provider_token(Held::Session(cleo.session), SECRET).unwrap();
    o.close_account(&o.bob);
    o.store.transaction(at(7), |tx| tx.administrator(&o.zoe)?.revoke_devices(o.cleo.person)).unwrap();
    assert_eq!(count(&o.tmp, "provider_token"), 0);
}

#[test]
fn a_provider_token_is_encrypted_and_bound_to_its_sign_in() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (ada, bob) = (sign_in(&store, "ada").1.device, sign_in(&store, "bob").1.device);
    store.keep_provider_token(Held::Device(ada), SECRET).unwrap();
    store.keep_provider_token(Held::Device(bob), "another-made-up-token").unwrap();
    for name in ["server.db", "server.db-wal"] {
        let bytes = std::fs::read(tmp.data().join(name)).unwrap_or_default();
        assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()), "{name}");
    }
    // Moved to another's row by whoever can write the database, it opens nothing.
    let db = raw(&tmp.data());
    db.execute(
        "UPDATE provider_token SET sealed = (SELECT sealed FROM provider_token WHERE held_by = ?1) WHERE held_by = ?2",
        [ada.to_string(), bob.to_string()],
    )
    .unwrap();
    assert_eq!(store.directory_due(at(DAY), Held::Device(bob), QUARTER).unwrap().unwrap().token, None);
}

#[test]
fn what_is_too_long_to_be_a_provider_token_is_not_kept() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let held = Held::Device(sign_in(&store, "ada").1.device);
    store.keep_provider_token(held, &"t".repeat(16 * 1024)).unwrap();
    assert_eq!(count(&tmp, "provider_token"), 1);
    let other = Held::Device(sign_in(&store, "bob").1.device);
    store.keep_provider_token(other, &"t".repeat(16 * 1024 + 1)).unwrap();
    assert_eq!(count(&tmp, "provider_token"), 1);
}

#[test]
fn the_tokens_key_is_private_left_out_of_backups_and_may_be_lost() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let held = Held::Device(sign_in(&store, "ada").1.device);
    store.keep_provider_token(held, SECRET).unwrap();
    let key = tmp.data().join("directory.key");
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&key).unwrap().permissions()) & 0o777, 0o600);

    let backup = tmp.0.join("backup");
    khairan_server_store::Operator::open(&tmp.data()).unwrap().backup(at(1), &backup).unwrap();
    assert!(!backup.join("directory.key").exists());
    let kept: i64 = rusqlite::Connection::open(backup.join("server.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM provider_token", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 0);
    drop(store);

    for lost in [None, Some(&b"short"[..]), Some(&[7; 32][..])] {
        match lost {
            None => std::fs::remove_file(&key).unwrap(),
            Some(bytes) => std::fs::write(&key, bytes).unwrap(),
        }
        let store = Store::open(&tmp.data()).expect("the server starts");
        assert_eq!(store.directory_due(at(DAY), held, QUARTER).unwrap().unwrap().token, None);
    }
}
