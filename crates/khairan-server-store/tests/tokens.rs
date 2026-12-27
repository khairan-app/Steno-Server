#![cfg(test)]
//! Tokens: what is kept of them, how they rotate, and what a refusal says.

mod common;

use common::*;
use khairan_server_store::{Error, Held, Refresh, SignIn, Store, Tokens, Word};

fn rotated(refresh: Refresh) -> Tokens {
    match refresh {
        Refresh::Rotated(tokens) => tokens,
        other => panic!("not rotated: {other:?}"),
    }
}

#[test]
fn a_signed_in_person_is_recognised_until_the_access_token_expires() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (person, tokens) = sign_in(&store, "ada");
    let actor = store.authenticate(at(899), &tokens.access_token).unwrap();
    assert_eq!((actor.person, actor.device), (person, Some(tokens.device)));
    assert!(matches!(store.authenticate(at(900), &tokens.access_token), Err(Error::Unauthorized)));
    for wrong in ["", "a.0000", &tokens.refresh_token, &"x".repeat(100_000)] {
        assert!(matches!(store.authenticate(at(0), wrong), Err(Error::Unauthorized)));
    }
}

#[test]
fn the_same_issuer_and_subject_are_the_same_person() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (ada, _) = sign_in(&store, "ada");
    assert_eq!(sign_in(&store, "ada").0, ada);
    // Same e-mail address, another subject: the address is never a key.
    assert_ne!(sign_in(&store, "bob").0, ada);
    let other = SignIn {
        issuer: "https://id.example",
        subject: "ada",
        name: "Ada",
        email: None,
        device_name: "Khairan (macOS)",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    assert_ne!(store.sign_in(at(0), &other, WEEK).unwrap().0, ada);
}

#[test]
fn oversized_identities_are_refused() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let long = "x".repeat(3000);
    for (issuer, subject) in [(long.as_str(), "ada"), ("https://id.orbis.example", long.as_str()), ("", "ada")] {
        let who = SignIn {
            issuer,
            subject,
            name: "Ada",
            email: None,
            device_name: "Khairan (Linux)",
            administrator_by_group: None,
            project_creator: false,
            groups: &[],
        };
        assert!(matches!(store.sign_in(at(0), &who, WEEK), Err(Error::InvalidInput(_))));
    }
}

#[test]
fn no_token_is_kept_in_the_database_and_none_is_printed() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, tokens) = sign_in(&store, "ada");
    let printed = format!("{tokens:?}");
    assert!(!printed.contains(&tokens.access_token) && !printed.contains(&tokens.refresh_token));
    drop(store);
    for file in std::fs::read_dir(tmp.data()).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            for token in [&tokens.access_token, &tokens.refresh_token] {
                let secret = token.split('.').nth(if token.starts_with('r') { 2 } else { 1 }).unwrap();
                assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()), "{path:?}");
            }
        }
    }
}

#[test]
fn a_refresh_rotates_both_tokens() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, first) = sign_in(&store, "ada");
    let second = rotated(store.refresh(at(60), &first.refresh_token).unwrap());
    assert_ne!(second.refresh_token, first.refresh_token);
    assert_eq!(second.device, first.device);
    assert!(matches!(store.authenticate(at(60), &first.access_token), Err(Error::Unauthorized)));
    store.authenticate(at(60), &second.access_token).unwrap();
}

#[test]
fn a_reused_refresh_token_revokes_the_device() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, first) = sign_in(&store, "ada");
    let second = rotated(store.refresh(at(1), &first.refresh_token).unwrap());
    assert!(matches!(store.refresh(at(2), &first.refresh_token).unwrap(), Refresh::Refused));
    assert!(matches!(store.refresh(at(3), &second.refresh_token).unwrap(), Refresh::Refused));
    assert!(matches!(store.authenticate(at(3), &second.access_token), Err(Error::Unauthorized)));
}

#[test]
fn two_requests_with_one_refresh_token_cannot_both_succeed() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, first) = sign_in(&store, "ada");
    let gate = std::sync::Barrier::new(2);
    let answers = std::thread::scope(|scope| {
        let request = || {
            gate.wait();
            store.refresh(at(1), &first.refresh_token).unwrap()
        };
        let (a, b) = (scope.spawn(request), scope.spawn(request));
        [a.join().unwrap(), b.join().unwrap()]
    });
    let mut winners = answers.into_iter().filter_map(|a| if let Refresh::Rotated(t) = a { Some(t) } else { None });
    let winner = winners.next().unwrap();
    assert!(winners.next().is_none());
    // The second request was a reuse: the device is revoked, so even the winner's tokens are.
    assert!(matches!(store.refresh(at(2), &winner.refresh_token).unwrap(), Refresh::Refused));
}

#[test]
fn rotation_does_not_extend_the_maximum_lifetime() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, first) = sign_in(&store, "ada");
    let week = 7 * 24 * 3600;
    // The identity provider vouched again just before: the end is the sign-in's own.
    let word = Word::Says { administrator_by_group: None, project_creator: false, groups: Vec::new() };
    assert!(store.directory_answered(at(week - 2), Held::Device(first.device), word).unwrap());
    let second = rotated(store.refresh(at(week - 1), &first.refresh_token).unwrap());
    assert!(matches!(store.refresh(at(week), &second.refresh_token).unwrap(), Refresh::Refused));
    // Nor does the access token taken in the last second live its fifteen minutes.
    assert!(matches!(store.authenticate(at(week), &second.access_token), Err(Error::Unauthorized)));
}

#[test]
fn a_device_whose_sign_in_reached_its_end_is_no_longer_listed() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, old) = sign_in(&store, "ada");
    let later = at(7 * 24 * 3600);
    let who = SignIn {
        issuer: "https://id.orbis.example",
        subject: "ada",
        name: "Ada",
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    let (_, new) = store.sign_in(later, &who, WEEK).unwrap();
    let ada = store.authenticate(later, &new.access_token).unwrap();
    let listed = store.transaction(later, |tx| tx.devices(&ada)).unwrap();
    assert_eq!(listed.iter().map(|d| (d.id, d.current)).collect::<Vec<_>>(), [(new.device, true)]);
    assert_ne!(old.device, new.device);
}

#[test]
fn a_token_that_was_not_signed_here_is_a_plain_refusal() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, tokens) = sign_in(&store, "ada");
    raw(&tmp.data()).execute("UPDATE person SET closed_at = 1", []).unwrap();

    let elsewhere = TempDir::new();
    let (_, foreign) = sign_in(&Store::open(&elsewhere.data()).unwrap(), "ada");
    let mut altered = tokens.refresh_token.clone();
    let last = altered.pop().unwrap();
    altered.push(if last == '0' { '1' } else { '0' });
    // The signature of one token on the device of another.
    let mut spliced: Vec<&str> = tokens.refresh_token.split('.').collect();
    spliced[1] = foreign.refresh_token.split('.').nth(1).unwrap();

    for wrong in [&altered, &spliced.join("."), &foreign.refresh_token, &tokens.access_token, "r...", "", &"r.".repeat(10_000)] {
        assert!(matches!(store.refresh(at(1), wrong).unwrap(), Refresh::Forged), "{wrong:.20}");
    }
}

#[test]
fn a_closed_account_is_said_to_every_token_that_was_issued() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (ada, first) = sign_in(&store, "ada");
    let second = rotated(store.refresh(at(1), &first.refresh_token).unwrap());
    let (_, signed_out) = sign_in(&store, "ada");
    store.revoke_token(at(2), &signed_out.refresh_token).unwrap();
    raw(&tmp.data()).execute("UPDATE person SET closed_at = 1", []).unwrap();

    let years_later = at(100_000_000);
    for token in [&first, &second, &signed_out] {
        match store.refresh(years_later, &token.refresh_token).unwrap() {
            Refresh::AccountClosed { server_id, person_id } => assert_eq!((server_id, person_id), (store.server_id(), ada)),
            other => panic!("{other:?}"),
        }
    }
    assert!(matches!(store.authenticate(at(2), &second.access_token), Err(Error::Unauthorized)));
    let who = SignIn {
        issuer: "https://id.orbis.example",
        subject: "ada",
        name: "Ada",
        email: None,
        device_name: "Khairan (Linux)",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    };
    assert!(matches!(store.sign_in(at(3), &who, WEEK), Err(Error::AccountClosed)));
}

/// Anybody who kept an old token can send it without end: it must cost a read, not a turn among the
/// writers. Here another process holds the database for writing all along.
#[test]
fn a_genuine_token_that_opens_nothing_is_answered_without_writing() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, signed_out) = sign_in(&store, "ada");
    store.revoke_token(at(1), &signed_out.refresh_token).unwrap();
    let (_, ended) = sign_in(&store, "bob");
    let (cleo, closed) = sign_in(&store, "cleo");
    raw(&tmp.data()).execute("UPDATE person SET closed_at = 1 WHERE id = ?1", [cleo.to_string()]).unwrap();

    let writer = raw(&tmp.data());
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let after = at(8 * 24 * 3600);
    for token in [&signed_out, &ended] {
        assert!(matches!(store.refresh(after, &token.refresh_token).unwrap(), Refresh::Refused));
    }
    assert!(matches!(store.refresh(after, &closed.refresh_token).unwrap(), Refresh::AccountClosed { .. }));
    store.revoke_token(after, &signed_out.refresh_token).unwrap();
    store.code_reused(after, signed_out.device).unwrap();
}

#[test]
fn signing_out_revokes_the_device() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, tokens) = sign_in(&store, "ada");
    store.revoke_token(at(1), &tokens.refresh_token).unwrap();
    store.revoke_token(at(1), "nonsense").unwrap();
    assert!(matches!(store.authenticate(at(1), &tokens.access_token), Err(Error::Unauthorized)));
    assert!(matches!(store.refresh(at(1), &tokens.refresh_token).unwrap(), Refresh::Refused));
}
