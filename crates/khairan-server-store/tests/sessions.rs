#![cfg(test)]
//! A browser's session: what opens it, how long it holds, and what ends it.

mod common;

use common::*;
use khairan_server_store::{Error, Interface, MOST_SIGNED_IN, SESSION_IDLE, SESSION_LIFETIME, SignIn, Store};

const HOUR: i64 = 3600;

fn who(subject: &'static str) -> SignIn<'static> {
    SignIn {
        issuer: "https://id.orbis.example",
        subject,
        name: subject,
        email: Some("someone@orbis.example"),
        device_name: "",
        administrator_by_group: None,
        project_creator: false,
        groups: &[],
    }
}

#[test]
fn a_session_is_a_person_on_the_web_without_a_device() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let opened = store.open_session(at(0), &who("ada")).unwrap();
    let actor = store.session(at(1), &opened.token).unwrap();
    assert_eq!((actor.person, actor.device, actor.session), (opened.person, None, Some(opened.session)));
    assert_eq!(actor.interface, Interface::Web);
    assert_audited(&store, &[("action", "signed_in"), ("interface", "web"), ("session", &opened.session.to_string())]);
    // Signing in again is another session: nothing is reused.
    let again = store.open_session(at(2), &who("ada")).unwrap();
    assert!(again.token != opened.token && again.session != opened.session && again.person == opened.person);
}

#[test]
fn only_the_hash_of_a_session_is_kept() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let opened = store.open_session(at(0), &who("ada")).unwrap();
    assert!(opened.token.len() >= 64);
    assert!(!format!("{opened:?}").contains(&opened.token));
    let kept: Vec<u8> = raw(&tmp.data()).query_row("SELECT hash FROM session", [], |r| r.get(0)).unwrap();
    assert_eq!(kept.len(), 32);
    for name in ["server.db", "server.db-wal"] {
        let bytes = std::fs::read(tmp.data().join(name)).unwrap_or_default();
        assert!(!bytes.windows(opened.token.len()).any(|w| w == opened.token.as_bytes()), "{name}");
    }
    for unknown in ["", "nothing", &"a".repeat(64), &"a".repeat(10_000)] {
        assert!(matches!(store.session(at(1), unknown), Err(Error::Unauthorized)));
    }
}

#[test]
fn a_session_ends_after_two_idle_hours_and_twelve_in_any_case() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    assert_eq!((SESSION_IDLE.as_secs(), SESSION_LIFETIME.as_secs()), (2 * 3600, 12 * 3600));

    let idle = store.open_session(at(0), &who("ada")).unwrap();
    store.session(at(2 * HOUR - 1), &idle.token).unwrap();
    assert!(matches!(store.session(at(4 * HOUR - 1), &idle.token), Err(Error::Unauthorized)));

    let busy = store.open_session(at(0), &who("bob")).unwrap();
    for hour in 1..12 {
        store.session(at(hour * HOUR), &busy.token).unwrap();
    }
    assert!(matches!(store.session(at(12 * HOUR), &busy.token), Err(Error::Unauthorized)));
    // The next sign-in sweeps what ended.
    store.open_session(at(13 * HOUR), &who("cleo")).unwrap();
    let kept: i64 = raw(&tmp.data()).query_row("SELECT count(*) FROM session", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 1);
}

#[test]
fn last_seen_is_written_at_most_once_a_minute() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let opened = store.open_session(at(0), &who("ada")).unwrap();
    let seen = || -> i64 { raw(&tmp.data()).query_row("SELECT last_seen_at FROM session", [], |r| r.get(0)).unwrap() };
    let first = seen();
    store.session(at(59), &opened.token).unwrap();
    assert_eq!(seen(), first);
    store.session(at(60), &opened.token).unwrap();
    assert_eq!(seen(), first + 60_000);
}

#[test]
fn a_person_sees_their_sessions_and_ends_any_of_them() {
    let o = Orbis::new();
    let first = o.store.open_session(at(10), &who("ada")).unwrap();
    let second = o.store.open_session(at(20), &who("ada")).unwrap();
    let other = o.store.open_session(at(20), &who("bob")).unwrap();
    let actor = o.store.session(at(21), &second.token).unwrap();
    let listed = o.store.transaction(at(21), |tx| tx.sessions(&actor)).unwrap();
    assert_eq!(listed.iter().map(|s| (s.id, s.current)).collect::<Vec<_>>(), [(second.session, true), (first.session, false)]);

    let foreign = o.store.transaction(at(22), |tx| tx.end_session(&actor, other.session));
    assert!(matches!(foreign, Err(Error::NotFound)));
    o.store.session(at(22), &other.token).unwrap();

    o.store.transaction(at(23), |tx| tx.end_session(&actor, first.session)).unwrap();
    assert!(matches!(o.store.session(at(23), &first.token), Err(Error::Unauthorized)));
    assert_audited(&o.store, &[("action", "signed_out"), ("interface", "web"), ("session", &first.session.to_string())]);

    // Ending one's own stops what was already on its way.
    o.store.transaction(at(24), |tx| tx.end_session(&actor, second.session)).unwrap();
    let late = o.store.transaction(at(24), |tx| tx.authorize(&actor, o.project, khairan_server_store::Right::Read).map(|_| ()));
    assert!(matches!(late, Err(Error::Unauthorized)));
}

#[test]
fn closing_an_account_and_revoking_devices_end_the_sessions() {
    let o = Orbis::new();
    let bob = o.store.open_session(at(10), &who("bob")).unwrap();
    o.store.transaction(at(11), |tx| tx.administrator(&o.zoe)?.revoke_devices(o.bob.person)).unwrap();
    assert!(matches!(o.store.session(at(12), &bob.token), Err(Error::Unauthorized)));
    let log = events(&o.store).join("\n");
    let ended = format!("\"session\":\"{}\"", bob.session);
    assert!(
        log.lines().any(|line| line.contains("signed_out") && line.contains(&ended) && line.contains("\"as_administrator\":1")),
        "{log}"
    );

    let cleo = o.store.open_session(at(20), &who("cleo")).unwrap();
    o.close_account(&o.cleo);
    assert!(matches!(o.store.session(at(21), &cleo.token), Err(Error::Unauthorized)));
    assert!(matches!(o.store.open_session(at(22), &who("cleo")), Err(Error::AccountClosed)));
    let kept: i64 = raw(&o.tmp.data()).query_row("SELECT count(*) FROM session", [], |r| r.get(0)).unwrap();
    assert_eq!(kept, 0);
}

#[test]
fn what_the_group_said_at_the_last_sign_in_is_kept() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let creator = |yes| SignIn { project_creator: yes, ..who("ada") };
    for said in [true, false, true] {
        let opened = store.open_session(at(0), &creator(said)).unwrap();
        let actor = store.session(at(1), &opened.token).unwrap();
        let account = store.transaction(at(1), |tx| tx.account(&actor)).unwrap();
        assert_eq!(account.in_creator_group, said);
    }
}

#[test]
fn the_group_that_administers_counts_for_a_browser() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let opened = store.open_session(at(0), &SignIn { administrator_by_group: Some(true), ..who("ada") }).unwrap();
    let actor = store.session(at(1), &opened.token).unwrap();
    assert!(store.transaction(at(1), |tx| tx.account(&actor)).unwrap().administrator);
    assert!(events(&store).join("\n").contains("\"interface\":\"web\",\"action\":\"administrator_granted_by_group\""));
}

#[test]
fn a_session_left_behind_for_a_closed_account_opens_nothing() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let opened = store.open_session(at(0), &who("ada")).unwrap();
    // Closed by a path that does not end sessions: the session still asks about the account.
    raw(&tmp.data()).execute("UPDATE person SET closed_at = 1", []).unwrap();
    assert!(matches!(store.session(at(1), &opened.token), Err(Error::Unauthorized)));
}

/// Twenty browsers: the one seen longest ago makes room, and a sign-in is never refused.
#[test]
fn a_person_keeps_twenty_sessions() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let other = store.open_session(at(0), &who("bob")).unwrap();
    let opened: Vec<_> = (0..i64::from(MOST_SIGNED_IN) + 2).map(|n| store.open_session(at(n), &who("ada")).unwrap()).collect();
    let open = |token: &str| store.session(at(100), token).is_ok();
    assert!(!open(&opened[0].token) && !open(&opened[1].token));
    assert!(opened[2..].iter().all(|session| open(&session.token)));
    assert!(open(&other.token), "somebody else's");
    let ended = events(&store).iter().filter(|line| line.contains("\"signed_out\"")).count();
    assert_eq!(ended, 2);
}

/// And twenty computers: the one that came longest ago is signed out, as the log says.
#[test]
fn a_person_keeps_twenty_devices() {
    let tmp = TempDir::new();
    let store = Store::open(&tmp.data()).unwrap();
    let (_, other) = sign_in(&store, "bob");
    let signed_in: Vec<_> = (0..MOST_SIGNED_IN + 2).map(|_| sign_in(&store, "ada").1).collect();
    let open = |token: &str| store.authenticate(at(1), token).is_ok();
    assert!(!open(&signed_in[0].access_token) && !open(&signed_in[1].access_token));
    assert!(signed_in[2..].iter().all(|tokens| open(&tokens.access_token)));
    assert!(open(&other.access_token), "somebody else's");
    let revoked = events(&store).iter().filter(|line| line.contains("\"device_revoked\"")).count();
    assert_eq!(revoked, 2);
}
