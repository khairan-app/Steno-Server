//! Signing in with the company's identity provider, and every way it can go wrong.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
mod provider;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::Folder;
use khairan_server::config::load;
use khairan_server::sign_in::{CALLBACK_PATH, Failure, Identity, Provider, Return, outbound};
use khairan_server_outbound::{Limits, Resolve};
use provider::{CLIENT_ID, Discovery, Fake, HOST, KEYS_HOST, Key, NOW, SECRET, Signature, TokenEndpoint, lea};
use serde_json::{Value, json};

struct World {
    fake: Fake,
    server: Provider,
    _folder: Folder,
}

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// A server configured for the provider; `keys` adds lines to its tables.
struct Keys<'a> {
    identity_provider: &'a str,
    access: &'a str,
    trust_the_authority: bool,
}

const USUAL: Keys<'static> = Keys { identity_provider: "", access: "admin_group = \"khairan-admins\"", trust_the_authority: true };

async fn world_with(key: Key, keys: Keys<'_>) -> World {
    let fake = provider::start(key).await;
    let folder = Folder::new();
    let data = folder.dir("data", 0o700);
    let authority = folder.file("authority.pem", &fake.authority_pem, 0o644);
    let ca_file = match keys.trust_the_authority {
        true => format!("ca_file = \"{}\"", authority.display()),
        false => String::new(),
    };
    let text = format!(
        r#"data_dir = "{}"
public_url = "https://khairan.orbis.example"
name = "Orbis"
listen = "127.0.0.1:8080"

[identity_provider]
issuer = "{}"
client_id = "{CLIENT_ID}"
{ca_file}
{}

[access]
{}
"#,
        data.display(),
        fake.issuer,
        keys.identity_provider.replace("{port}", fake.issuer.rsplit(':').next().unwrap()),
        keys.access,
    );
    let path = folder.file("config.toml", &text, 0o600);
    let config = load(&path, Some(SECRET.into())).unwrap();
    let loopback: Resolve = Arc::new(|_host: &str, port| Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))]));
    let limits = Limits { total: Duration::from_secs(2), ..Limits::default() };
    let client = outbound(&config, limits).unwrap().resolving_with(loopback);
    World { server: Provider::new(&config, client), fake, _folder: folder }
}

async fn world() -> World {
    world_with(Key::ec("first"), USUAL).await
}

impl World {
    /// The whole trip, at `now`, with `tamper` changing what the browser brings back.
    async fn trip(&self, now: u64, tamper: impl FnOnce(&mut Vec<(String, String)>)) -> Result<Identity, Failure> {
        let trip = self.server.begin(at(now)).await?;
        let mut back: Vec<_> = self.fake.browse(trip.url()).await.into_iter().collect();
        tamper(&mut back);
        let value = |name: &str| back.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
        let returned = Return { state: value("state"), code: value("code"), error: value("error") };
        self.server.finish(trip, returned, at(now)).await
    }

    async fn sign_in(&self) -> Result<Identity, Failure> {
        self.trip(NOW, |_| {}).await
    }

    async fn claims(&self, changes: Value) -> Result<Identity, Failure> {
        self.fake.behave(|b| b.claim_changes = changes);
        self.sign_in().await
    }
}

/// The failure, checked for what neither the browser nor the log may hold.
fn refused(result: Result<Identity, Failure>, in_log: &str) -> String {
    let failure = result.expect_err("signed in");
    assert_eq!(failure.for_browser(), "Signing in did not work.");
    let log = failure.for_log().to_owned();
    assert!(log.contains(in_log), "{log}");
    for secret in ["made-up-code", SECRET, "Léa", "Martin", "lea.", "eyJ", "7f3a"] {
        assert!(!log.contains(secret), "{secret} in {log}");
    }
    assert!(!log.contains('\n'), "{log}");
    log
}

#[tokio::test]
async fn a_person_signs_in() {
    for key in [Key::rsa("first"), Key::ec("first")] {
        let world = world_with(key, USUAL).await;
        let lea = world.sign_in().await.unwrap();
        assert_eq!(lea.issuer, world.fake.issuer);
        assert_eq!(lea.subject, "7f3a");
        assert_eq!(format!("{lea:?}"), "Identity(hidden)");
        assert_eq!(lea.name.as_deref(), Some("Léa Martin"));
        let email = lea.email.unwrap();
        assert_eq!((email.address.as_str(), email.verified), ("lea.martin@orbis.example", true));
        assert_eq!(lea.groups, ["staff", "khairan-admins"]);
        assert!(lea.may_administer_server);
    }
}

#[tokio::test]
async fn the_trip_to_the_provider_carries_fresh_random_values() {
    let world = world().await;
    let parameters = |url: &str| -> Vec<(String, String)> {
        let query = url.split_once('?').unwrap().1;
        query.split('&').map(|p| p.split_once('=').unwrap()).map(|(k, v)| (k.to_owned(), v.to_owned())).collect()
    };
    let first = world.server.begin(at(NOW)).await.unwrap();
    let second = world.server.begin(at(NOW)).await.unwrap();
    let get = |url: &str, name: &str| parameters(url).into_iter().find(|(k, _)| k == name).unwrap().1;
    for name in ["state", "nonce", "code_challenge"] {
        let (a, b) = (get(first.url(), name), get(second.url(), name));
        assert!(a.len() >= 43, "{name}: {a}");
        assert_ne!(a, b, "{name}");
    }
    assert_eq!(get(first.url(), "state"), first.state());
    assert_eq!(get(first.url(), "scope"), "openid%20profile%20email");
    let redirect = format!("https%3A%2F%2Fkhairan.orbis.example{}", CALLBACK_PATH.replace('/', "%2F"));
    assert_eq!(get(first.url(), "redirect_uri"), redirect);
    assert!(!first.url().contains(SECRET));
    // Nothing secret of the trip is shown if it ends up in a log.
    let shown = format!("{first:?}");
    assert!(!shown.contains(first.state()), "{shown}");
}

#[tokio::test]
async fn the_groups_scope_is_asked_only_of_a_provider_that_has_it() {
    let world = world().await;
    world.fake.behave(|b| b.discovery_changes = json!({ "scopes_supported": ["openid", "groups"] }));
    let trip = world.server.begin(at(NOW)).await.unwrap();
    assert!(trip.url().contains("scope=openid%20profile%20email%20groups&"), "{}", trip.url());
}

#[tokio::test]
async fn the_secret_goes_in_the_form_when_the_provider_takes_it_no_other_way() {
    let world = world().await;
    world.fake.behave(|b| {
        b.discovery_changes = json!({ "token_endpoint_auth_methods_supported": ["client_secret_post"] });
    });
    world.sign_in().await.unwrap();
}

#[tokio::test]
async fn a_token_that_is_not_signed_by_the_provider_is_refused() {
    for signature in [Signature::OtherKey, Signature::None, Signature::PublicKeyAsSecret] {
        for key in [Key::rsa("first"), Key::ec("first")] {
            let world = world_with(key, USUAL).await;
            world.fake.behave(|b| b.signature = signature);
            refused(world.sign_in().await, "identity token");
        }
    }
}

#[tokio::test]
async fn a_token_signed_with_another_algorithm_than_its_keys_is_refused() {
    // An RSA key checks every RSA signature: only what the provider says of it rules one out.
    let world = world_with(Key::rsa("first"), USUAL).await;
    world.fake.behave(|b| b.declared_algorithm = Some("RS512"));
    refused(world.sign_in().await, "another algorithm");
}

#[tokio::test]
async fn a_key_published_for_encryption_checks_no_signature() {
    let world = world().await;
    world.fake.behave(|b| b.declared_use = Some("enc"));
    refused(world.sign_in().await, "does not publish");
}

#[tokio::test]
async fn a_token_that_is_not_for_this_server_from_this_provider_is_refused() {
    let world = world().await;
    let issuer = world.fake.issuer.clone();
    for (changes, about) in [
        (json!({ "aud": "another-client" }), "audience"),
        (json!({ "aud": [CLIENT_ID, "another-client"], "azp": CLIENT_ID }), "audience"),
        (json!({ "aud": [] }), "audience"),
        (json!({ "aud": null }), "audience"),
        (json!({ "azp": "another-client" }), "authorized party"),
        (json!({ "iss": "https://login.elsewhere.example" }), "issuer"),
        (json!({ "iss": format!("{issuer}/") }), "issuer"),
        (json!({ "iss": null }), "issuer"),
        (json!({ "nonce": "another" }), "nonce"),
        (json!({ "nonce": null }), "nonce"),
        (json!({ "sub": null }), "subject"),
        (json!({ "sub": "two\nlines" }), "subject"),
        (json!({ "sub": "x".repeat(256) }), "subject"),
    ] {
        refused(world.claims(changes).await, about);
    }
    world.claims(json!({ "aud": [CLIENT_ID], "azp": CLIENT_ID })).await.unwrap();
}

#[tokio::test]
async fn a_token_out_of_its_time_is_refused_with_a_minute_of_tolerance() {
    let world = world().await;
    for (changes, about) in [
        (json!({ "exp": NOW - 61 }), "expired"),
        (json!({ "exp": null }), "expired"),
        (json!({ "exp": "tomorrow" }), "expired"),
        (json!({ "iat": NOW + 61 }), "future"),
        (json!({ "iat": null }), "future"),
        (json!({ "nbf": NOW + 61 }), "future"),
    ] {
        refused(world.claims(changes).await, about);
    }
    world.claims(json!({ "exp": NOW - 59, "iat": NOW + 59, "nbf": NOW + 59 })).await.unwrap();
}

#[tokio::test]
async fn a_return_with_another_state_is_refused_before_the_code_is_used() {
    let world = world().await;
    for tamper in [Some("another"), Some(""), None] {
        let result = world
            .trip(NOW, |back| {
                back.retain(|(key, _)| key != "state");
                back.extend(tamper.map(|state| ("state".to_owned(), state.to_owned())));
            })
            .await;
        refused(result, "state");
    }
    assert_eq!(world.fake.seen(|s| s.token_requests), 0);
}

#[tokio::test]
async fn a_code_works_once() {
    let world = world().await;
    world.sign_in().await.unwrap();
    let used = world.fake.seen(|s| s.last_code.clone());
    let again = world
        .trip(NOW, |back| {
            back.iter_mut().filter(|(key, _)| key == "code").for_each(|(_, value)| value.clone_from(&used));
        })
        .await;
    refused(again, "invalid_grant");
}

#[tokio::test]
async fn a_refusal_of_the_person_at_the_provider_is_said_in_the_log() {
    let world = world().await;
    let denied = |error: &'static str| {
        world.trip(NOW, move |back| {
            back.retain(|(key, _)| key == "state");
            back.push(("error".to_owned(), error.to_owned()));
        })
    };
    refused(denied("access_denied").await, "access_denied");
    // What the browser brings is not written as it is.
    let log = refused(denied("x\nrequest made-up-code").await, "provider");
    assert!(!log.contains("request"), "{log}");
}

#[tokio::test]
async fn a_discovery_document_of_another_issuer_is_refused() {
    let world = world().await;
    world.fake.behave(|b| b.discovery_changes = json!({ "issuer": "https://login.elsewhere.example" }));
    refused(world.sign_in().await, "issuer");
}

#[tokio::test]
async fn a_discovery_document_that_points_to_another_host_is_refused_with_the_key_to_add() {
    let world = world().await;
    let port = world.fake.issuer.rsplit(':').next().unwrap().to_owned();
    let elsewhere = format!("https://{KEYS_HOST}:{port}");
    // Each a few seconds after the last, past what a failure is kept.
    let mut now = NOW;
    let mut later = || {
        now += 6;
        now
    };
    for member in ["authorization_endpoint", "token_endpoint", "jwks_uri"] {
        world.fake.behave(|b| b.discovery_changes = json!({ member: format!("{elsewhere}/keys") }));
        let log = refused(world.trip(later(), |_| {}).await, "identity_provider.other_hosts");
        assert!(log.contains(&format!("{KEYS_HOST}:{port}")), "{log}");
    }
    for address in [format!("http://{HOST}:{port}/keys"), "nonsense".to_owned()] {
        world.fake.behave(|b| b.discovery_changes = json!({ "jwks_uri": address }));
        refused(world.trip(later(), |_| {}).await, "https");
    }
    assert_eq!(world.fake.seen(|s| (s.key_reads, s.token_requests)), (0, 0));
}

#[tokio::test]
async fn another_host_of_the_provider_is_reached_once_configured() {
    let keys = Keys { identity_provider: "other_hosts = [\"keys.orbis.example:{port}\"]", ..USUAL };
    let world = world_with(Key::ec("first"), keys).await;
    let port = world.fake.issuer.rsplit(':').next().unwrap().to_owned();
    let elsewhere = format!("https://{KEYS_HOST}:{port}/keys");
    world.fake.behave(|b| b.discovery_changes = json!({ "jwks_uri": elsewhere }));
    world.sign_in().await.unwrap();
}

#[tokio::test]
async fn a_redirect_too_much_or_too_slow_is_given_up_on() {
    for (mode, about) in [
        (Discovery::Redirect, "redirect"),
        (Discovery::TooLarge, "too large"),
        (Discovery::NeverEnds, "too long"),
        (Discovery::Down, "503"),
    ] {
        let world = world().await;
        world.fake.behave(|b| b.discovery = mode);
        let log = refused(world.sign_in().await, about);
        assert!(log.contains(HOST), "{log}");
        // A failure is kept a few seconds only, counted from when the reading ended.
        world.fake.behave(|b| b.discovery = Discovery::Right);
        world.fake.behave(|b| b.claim_changes = json!({ "iat": NOW + 10, "exp": NOW + 300 }));
        world.trip(NOW + 10, |_| {}).await.unwrap();
    }
}

/// Otherwise every person, and every stranger, who asks to sign in would send it one more request.
#[tokio::test]
async fn a_provider_that_is_down_is_not_asked_by_each_sign_in() {
    let world = world().await;
    world.fake.behave(|b| b.discovery = Discovery::Down);
    let begin = |now| world.server.begin(at(now));
    let (first, second, third) = tokio::join!(begin(NOW), begin(NOW), begin(NOW));
    assert!(first.is_err() && second.is_err() && third.is_err());
    assert!(begin(NOW + 4).await.is_err());
    assert_eq!(world.fake.seen(|s| s.discovery_reads), 1);
    assert!(begin(NOW + 6).await.is_err());
    assert_eq!(world.fake.seen(|s| s.discovery_reads), 2);
}

/// The failure counts from when it happened, not from when the slow reading started.
#[tokio::test]
async fn a_provider_that_hangs_is_left_alone_after_it_was_given_up_on() {
    let world = world().await;
    world.fake.behave(|b| b.discovery = Discovery::NeverEnds);
    assert!(world.server.begin(at(NOW)).await.is_err());
    // The reading took the client's two seconds: this is four seconds after it ended.
    assert!(world.server.begin(at(NOW + 6)).await.is_err());
    assert_eq!(world.fake.seen(|s| s.discovery_reads), 1);
}

/// The app is told to try again, or that the person was refused: not the same thing.
#[tokio::test]
async fn a_provider_that_fails_is_told_apart_from_one_that_refuses() {
    let asked = |mode| async move {
        let world = world().await;
        world.fake.behave(|b| b.token_endpoint = mode);
        world.sign_in().await.expect_err("signed in").is_temporary()
    };
    for mode in [
        TokenEndpoint::Answers(500, ""),
        TokenEndpoint::Answers(503, "{\"error\":\"invalid_grant\"}"),
        TokenEndpoint::Answers(429, ""),
        TokenEndpoint::Answers(302, ""),
        TokenEndpoint::Answers(200, "<html>"),
        TokenEndpoint::Answers(200, "{}"),
        TokenEndpoint::NeverAnswers,
    ] {
        assert!(asked(mode).await);
    }
    for mode in [TokenEndpoint::Answers(400, "{\"error\":\"invalid_grant\"}"), TokenEndpoint::Answers(401, "")] {
        assert!(!asked(mode).await);
    }

    // The browser's return says which of the two the provider meant.
    for (error, temporary) in [("access_denied", false), ("server_error", true), ("temporarily_unavailable", true)] {
        let world = world().await;
        let failed = world.trip(NOW, |back| back.push(("error".to_owned(), error.to_owned()))).await;
        assert_eq!(failed.expect_err("signed in").is_temporary(), temporary, "{error}");
    }

    // A token that does not verify is a refusal; keys that cannot be read are not.
    let world = world().await;
    world.fake.behave(|b| b.signature = Signature::OtherKey);
    assert!(!world.sign_in().await.expect_err("signed in").is_temporary());
    world.fake.behave(|b| (b.signature, b.discovery, b.key) = (Signature::Right, Discovery::Down, Key::ec("second")));
    assert!(world.trip(NOW + 61, |_| {}).await.expect_err("signed in").is_temporary());
}

#[tokio::test]
async fn a_provider_behind_an_unknown_authority_is_refused() {
    let world = world_with(Key::ec("first"), Keys { trust_the_authority: false, ..USUAL }).await;
    let log = refused(world.sign_in().await, "identity_provider.ca_file");
    assert!(log.contains(HOST), "{log}");
}

#[tokio::test]
async fn the_provider_is_read_once_and_again_after_an_hour() {
    let world = world().await;
    // Nothing is read at start: a provider that is down does not stop the server.
    assert_eq!(world.fake.seen(|s| s.discovery_reads), 0);
    for now in [NOW, NOW + 3599] {
        world.fake.behave(|b| b.claim_changes = json!({ "iat": now, "exp": now + 300 }));
        world.trip(now, |_| {}).await.unwrap();
    }
    assert_eq!(world.fake.seen(|s| (s.discovery_reads, s.key_reads)), (1, 1));
    world.fake.behave(|b| b.claim_changes = json!({ "iat": NOW + 3601, "exp": NOW + 3900 }));
    world.trip(NOW + 3601, |_| {}).await.unwrap();
    assert_eq!(world.fake.seen(|s| (s.discovery_reads, s.key_reads)), (2, 2));
}

#[tokio::test]
async fn rotated_keys_are_read_again_at_most_once_a_minute() {
    let world = world().await;
    world.sign_in().await.unwrap();
    world.fake.behave(|b| b.key = Key::ec("second"));
    for _ in 0..3 {
        refused(world.trip(NOW + 59, |_| {}).await, "key");
    }
    assert_eq!(world.fake.seen(|s| s.key_reads), 1);
    world.trip(NOW + 61, |_| {}).await.unwrap();
    assert_eq!(world.fake.seen(|s| s.key_reads), 2);
}

#[tokio::test]
async fn groups_are_a_list_a_string_or_absent() {
    let world = world().await;
    for (groups, expected) in
        [(json!(["staff", "design"]), vec!["staff", "design"]), (json!("staff"), vec!["staff"]), (json!(null), vec![]), (json!([]), vec![])]
    {
        let person = world.claims(json!({ "groups": groups })).await.unwrap();
        assert_eq!(person.groups, expected);
        assert!(!person.may_administer_server);
    }
    for unreadable in [json!(3), json!({ "staff": true }), json!([1, 2]), json!(vec!["g"; 1001])] {
        refused(world.claims(json!({ "groups": unreadable })).await, "groups");
    }
    // A group that is not one clean line matches nothing, and is never made to look like another.
    let person = world.claims(json!({ "groups": ["khairan-admins\n", "x".repeat(257), "staff"] })).await.unwrap();
    assert_eq!(person.groups, ["staff"]);
    assert!(!person.may_administer_server);
}

#[tokio::test]
async fn groups_left_out_for_being_too_many_are_an_error_and_not_no_group() {
    let world = world().await;
    for changes in [
        json!({ "groups": null, "_claim_names": { "groups": "src1" }, "_claim_sources": { "src1": {} } }),
        json!({ "groups": null, "hasgroups": true }),
        json!({ "hasgroups": "true" }),
    ] {
        refused(world.claims(changes).await, "too many groups");
    }
    world.claims(json!({ "_claim_names": { "photo": "src1" } })).await.unwrap();
}

#[tokio::test]
async fn the_groups_claim_and_the_allowed_groups_are_the_configured_ones() {
    let keys = Keys { identity_provider: "groups_claim = \"roles\"", access: "allowed_groups = [\"meeting-people\", \"design\"]", ..USUAL };
    let world = world_with(Key::ec("first"), keys).await;
    let person = world.claims(json!({ "roles": ["design", "khairan-admins"] })).await.unwrap();
    assert_eq!(person.groups, ["design", "khairan-admins"]);
    // No admin group is configured: nobody is an administrator by their groups.
    assert!(!person.may_administer_server);
    for roles in [json!(["staff"]), json!(null), json!(["Design"])] {
        refused(world.claims(json!({ "roles": roles })).await, "allowed_groups");
    }
    refused(world.claims(json!({ "roles": null, "_claim_names": { "roles": "src1" } })).await, "too many groups");
}

#[tokio::test]
async fn what_the_provider_says_about_a_person_is_cleaned_and_only_displayed() {
    let world = world().await;
    world.fake.behave(|b| {
        b.person = json!({ "sub": "9c1e", "preferred_username": " tom\r\n\u{202e}berger\u{0}",
                           "email": "lea.martin@orbis.example", "email_verified": "true" });
    });
    let tom = world.sign_in().await.unwrap();
    assert_eq!(tom.name.as_deref(), Some("tom berger"));
    // Only a JSON `true` says verified, and the same address gives no one else's identity.
    assert!(!tom.email.unwrap().verified);
    assert_eq!(tom.subject, "9c1e");

    let long = json!({ "sub": "9c1e", "name": "é".repeat(5000), "email": "\n" });
    world.fake.behave(|b| b.person = long);
    let person = world.sign_in().await.unwrap();
    assert_eq!(person.name.unwrap().chars().count(), 200);
    assert!(person.email.is_none());

    world.fake.behave(|b| b.person = lea());
    let unverified = world.claims(json!({ "email_verified": false })).await.unwrap();
    assert!(!unverified.email.unwrap().verified);
}
