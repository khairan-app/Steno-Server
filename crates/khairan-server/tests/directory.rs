//! The provider is asked again about whoever uses the server (#84): at the app's refresh, and in a
//! browser at the first request after a while.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use khairan_server_store::{Right, Role};
use provider::TokenEndpoint;
use serde_json::json;
use world::*;

const LATER: u64 = 15 * 60;
const DAY: u64 = 24 * 3600;

/// A provider that gives refresh tokens and changes them at each use.
async fn asking() -> World {
    let world = world().await;
    world.fake.behave(|b| {
        b.discovery_changes = json!({ "scopes_supported": ["openid", "offline_access"] });
        (b.refresh_tokens, b.rotates) = (true, true);
    });
    world
}

/// The next refresh of the app, which must work.
async fn renew(world: &World, tokens: &mut (String, String)) {
    let answer = world.refresh(&tokens.1, &[]).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    *tokens = pair(&answer);
}

async fn refused(world: &World, tokens: &(String, String)) {
    let answer = world.refresh(&tokens.1, &[]).await;
    answer.assert_oauth(400, "invalid_grant");
    assert!(!answer.body.contains("closed"), "{}", answer.body);
    assert!(!world.opens(&tokens.0).await);
}

fn asked(world: &World) -> usize {
    world.fake.seen(|seen| seen.refreshes)
}

async fn logged(world: &World, action: &str) -> usize {
    let log = world.data.run(|store| {
        let mut out = Vec::new();
        store.export_audit(&mut out)?;
        Ok(String::from_utf8(out).unwrap())
    });
    log.await.unwrap().matches(&format!("\"action\":\"{action}\"")).count()
}

/// The cookie of a browser that signed in.
async fn browser(world: &World) -> String {
    let started = world.get("/sign-in", &[]).await;
    let callback = world.through_provider(&started).await;
    let back = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    back.set_cookie("__Host-khairan-session").unwrap().to_owned()
}

async fn me(world: &World, cookie: &str) -> Answer {
    world.get("/web/api/me", &[("Cookie", cookie)]).await
}

#[tokio::test]
async fn the_scope_to_ask_again_is_asked_only_when_the_provider_lists_it() {
    for (world, listed) in [(asking().await, true), (world().await, false)] {
        world.sign_in().await;
        let scope = world.fake.seen(|seen| seen.last_scope.clone());
        assert_eq!(scope.split(' ').any(|s| s == "offline_access"), listed, "{scope}");
    }
}

#[tokio::test]
async fn a_change_of_group_applies_at_the_refresh_after_a_while() {
    let world = asking().await;
    let mut tokens = world.sign_in().await;
    assert!(world.administers(&tokens.0).await);
    world.fake.behave(|b| b.person["groups"] = json!(["staff"]));
    renew(&world, &mut tokens).await;
    assert_eq!(asked(&world), 0, "too soon to ask again");
    world.pass(LATER);
    renew(&world, &mut tokens).await;
    assert_eq!(asked(&world), 1);
    assert!(!world.administers(&tokens.0).await);
    assert_eq!(logged(&world, "administrator_removed_by_group").await, 1);
    // The provider's token changed, and the new one was kept.
    world.pass(LATER);
    renew(&world, &mut tokens).await;
    assert_eq!((asked(&world), logged(&world, "sign_in_ended").await), (2, 0));
}

#[tokio::test]
async fn a_refusal_of_the_provider_ends_the_sign_in_of_the_app_and_of_the_browser() {
    let world = asking().await;
    let tokens = world.sign_in().await;
    let cookie = browser(&world).await;
    world.fake.seen(|_| ());
    world.pass(LATER);
    world.fake.behave(|b| b.token_endpoint = TokenEndpoint::Answers(400, r#"{"error":"invalid_grant"}"#));
    refused(&world, &tokens).await;
    assert_eq!(me(&world, &cookie).await.status, 401);
    assert_eq!(logged(&world, "sign_in_ended").await, 2);
}

#[tokio::test]
async fn who_left_the_allowed_groups_or_became_someone_else_is_signed_out() {
    for change in [json!({ "groups": [] }), json!({ "sub": "another" })] {
        let world = world_with(Setup { access: "allowed_groups = [\"staff\"]", ..USUAL }).await;
        world.fake.behave(|b| {
            b.discovery_changes = json!({ "scopes_supported": ["offline_access"] });
            (b.refresh_tokens, b.rotates) = (true, true);
        });
        let tokens = world.sign_in().await;
        world.pass(LATER);
        world.fake.behave(|b| {
            for (key, value) in change.as_object().unwrap() {
                b.claim_changes[key] = value.clone();
            }
        });
        refused(&world, &tokens).await;
    }
}

/// A provider that fails, is busy or answers nonsense has refused nobody: its last word holds, for
/// a day at most since it was given.
#[tokio::test]
async fn silence_keeps_the_last_word_for_one_day() {
    for silence in [
        TokenEndpoint::Answers(500, ""),
        TokenEndpoint::Answers(429, r#"{"error":"invalid_grant"}"#),
        TokenEndpoint::Answers(200, "<html>a wrong page</html>"),
        TokenEndpoint::Answers(400, r#"{"error":"invalid_client"}"#),
        TokenEndpoint::Answers(404, "not found"),
    ] {
        let world = asking().await;
        let mut tokens = world.sign_in().await;
        world.fake.behave(|b| b.token_endpoint = silence);
        world.pass(LATER);
        renew(&world, &mut tokens).await;
        assert!(world.administers(&tokens.0).await);
        world.pass(DAY - LATER - 60);
        renew(&world, &mut tokens).await;
        world.pass(60);
        refused(&world, &tokens).await;
        assert_eq!(logged(&world, "sign_in_ended").await, 1);
    }
}

/// A renewed token that does not pass is not believed: it renews nothing, and says nothing of the
/// person either, so nobody is signed out for it.
#[tokio::test]
async fn a_token_that_does_not_pass_is_silence() {
    let now = |later: u64| provider::NOW + later;
    for change in [
        json!({ "aud": "another-client" }),
        json!({ "iss": "https://elsewhere.example" }),
        json!({ "iat": now(10 * DAY) }),
        json!({ "_claim_names": { "groups": "elsewhere" } }),
    ] {
        let world = asking().await;
        let mut tokens = world.sign_in().await;
        // The clock of the made-up provider is set as it moves, and the change on top of it.
        let pass = |seconds| {
            world.pass(seconds);
            world.fake.behave(|b| {
                for (key, value) in change.as_object().unwrap() {
                    b.claim_changes[key] = value.clone();
                }
            });
        };
        pass(LATER);
        renew(&world, &mut tokens).await;
        assert!(world.administers(&tokens.0).await, "{change}");
        pass(DAY - LATER);
        refused(&world, &tokens).await;
    }
}

/// The provider signs with a new key before its list says so, or the list kept here is older.
#[tokio::test]
async fn a_key_that_is_not_published_yet_signs_nobody_out() {
    let world = asking().await;
    let mut first = world.sign_in().await;
    let mut second = world.sign_in().await;
    world.pass(LATER);
    let next = provider::Key::ec("next");
    world.fake.behave(|b| b.unpublished = Some(next.clone()));
    renew(&world, &mut first).await;
    renew(&world, &mut second).await;
    assert_eq!((asked(&world), logged(&world, "sign_in_ended").await), (2, 0), "each was asked about");
    world.pass(LATER);
    world.fake.behave(|b| {
        (b.key, b.unpublished) = (next, None);
        b.person["groups"] = json!(["staff"]);
    });
    renew(&world, &mut first).await;
    renew(&world, &mut second).await;
    assert!(!world.administers(&first.0).await && !world.administers(&second.0).await);
}

/// Monday morning: nothing is kept of the provider's documents and it is slow to answer. A sign-in
/// that would end without its word waits for it.
#[tokio::test]
async fn a_sign_in_that_would_end_waits_for_a_slow_provider() {
    let world = asking().await;
    let mut tokens = world.sign_in().await;
    world.fake.behave(|b| b.token_endpoint = TokenEndpoint::Late);
    world.pass(3 * DAY);
    renew(&world, &mut tokens).await;
    assert_eq!((asked(&world), logged(&world, "sign_in_ended").await), (1, 0));
}

#[tokio::test]
async fn a_provider_that_gives_nothing_to_ask_with_means_signing_in_once_a_day() {
    let world = world().await;
    let mut tokens = world.sign_in().await;
    world.pass(DAY - 60);
    renew(&world, &mut tokens).await;
    world.pass(60);
    refused(&world, &tokens).await;
    assert_eq!(asked(&world), 0);
}

#[tokio::test]
async fn an_answer_without_an_identity_token_changes_nothing_and_renews_nothing() {
    let world = asking().await;
    world.fake.behave(|b| b.refresh_identity = false);
    let mut tokens = world.sign_in().await;
    world.fake.behave(|b| b.person["groups"] = json!(["staff"]));
    world.pass(LATER);
    renew(&world, &mut tokens).await;
    assert!(world.administers(&tokens.0).await);
    world.pass(LATER);
    renew(&world, &mut tokens).await;
    assert_eq!(asked(&world), 2, "the changed token of the provider was kept");
    world.pass(DAY - 2 * LATER);
    refused(&world, &tokens).await;
}

/// The person had a weekend: the provider is asked before anything is decided from the old word.
#[tokio::test]
async fn a_word_older_than_a_day_is_renewed_by_a_provider_that_still_vouches() {
    let world = asking().await;
    let mut tokens = world.sign_in().await;
    world.pass(3 * DAY);
    renew(&world, &mut tokens).await;
    assert_eq!(asked(&world), 1);
}

#[tokio::test]
async fn two_requests_of_one_browser_at_once_ask_once() {
    let world = asking().await;
    let cookie = browser(&world).await;
    world.pass(LATER);
    let (one, two, three) = tokio::join!(me(&world, &cookie), me(&world, &cookie), me(&world, &cookie));
    assert_eq!((one.status, two.status, three.status), (200, 200, 200));
    assert_eq!(asked(&world), 1);
}

/// The provider takes its time: nobody waits long, and it is not asked by every request after.
#[tokio::test]
async fn a_provider_that_does_not_answer_is_not_waited_for_by_everybody() {
    let world = asking().await;
    let mut tokens = world.sign_in().await;
    let cookie = browser(&world).await;
    world.fake.behave(|b| b.token_endpoint = TokenEndpoint::NeverAnswers);
    world.pass(LATER);
    let started = std::time::Instant::now();
    renew(&world, &mut tokens).await;
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    let started = std::time::Instant::now();
    assert_eq!(me(&world, &cookie).await.status, 200);
    assert!(started.elapsed().as_secs() < 1, "{:?}", started.elapsed());
}

#[tokio::test]
async fn the_providers_token_is_in_no_log_and_not_readable_on_disk() {
    let world = asking().await;
    let mut tokens = world.sign_in().await;
    world.pass(LATER);
    renew(&world, &mut tokens).await;
    world.pass(LATER);
    world.fake.behave(|b| b.token_endpoint = TokenEndpoint::Answers(500, "made-up-provider-refresh-2"));
    renew(&world, &mut tokens).await;
    let lines = world.lines.lock().unwrap().join("\n");
    assert!(lines.contains("directory_not_asked"), "{lines}");
    assert!(!lines.contains("made-up-provider-refresh"), "{lines}");
    for file in std::fs::read_dir(world.folder().join("data")).unwrap().flatten().filter(|f| f.path().is_file()) {
        let bytes = std::fs::read(file.path()).unwrap();
        assert!(!bytes.windows(24).any(|w| w == b"made-up-provider-refresh"), "{:?}", file.file_name());
    }
}

#[tokio::test]
async fn a_group_left_at_the_provider_takes_the_role_at_the_refresh_after_a_while() {
    let world = asking().await;
    world.fake.behave(|b| b.person["groups"] = json!(["khairan-admins", "orbis-engineers"]));
    let mut tokens = world.sign_in().await;
    let me = world.actor(&tokens.0).await.unwrap();
    let at = world.now();
    world
        .data
        .run(move |store| {
            store.transaction(at, |tx| {
                let project = tx.create_project(&me, "Tamarin API")?.project();
                let group = tx.administrator(&me)?.add_group("orbis-engineers", "Engineers")?;
                tx.authorize(&me, project, Right::Manage)?.grant_group(group, Role::Reader)
            })
        })
        .await
        .unwrap();
    // Nothing was kept of the group before it was chosen: the next word of the provider brings it.
    world.pass(LATER);
    renew(&world, &mut tokens).await;
    assert_eq!(logged(&world, "role_gained_by_group").await, 0, "they own the project");
    assert_eq!(groups_of(&world, &tokens.0).await, ["Engineers"]);
    world.fake.behave(|b| b.person["groups"] = json!(["khairan-admins"]));
    world.pass(LATER);
    renew(&world, &mut tokens).await;
    assert_eq!(groups_of(&world, &tokens.0).await, Vec::<String>::new());
}

async fn groups_of(world: &World, access: &str) -> Vec<String> {
    let (me, now) = (world.actor(access).await.unwrap(), world.now());
    let groups = world.data.run(move |store| store.transaction(now, |tx| tx.my_groups(&me))).await.unwrap();
    groups.into_iter().filter_map(|g| g.name).collect()
}
