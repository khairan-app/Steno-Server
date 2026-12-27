//! The app signs in: the real service on a loopback port, the fake provider, and somebody who plays
//! the app and its browser, honestly or not.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::time::{SystemTime, UNIX_EPOCH};

use khairan_server_store::{Error, Right};
use provider::{Discovery, NOW, SECRET, TokenEndpoint};
use serde_json::json;
use world::*;

#[tokio::test]
async fn an_app_signs_in_refreshes_and_signs_out() {
    let world = world().await;
    // The API reads the system's clock: the tokens made here must be good by it.
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    let started = world.authorize(&[]).await;
    assert_eq!(started.status, 303, "{}", started.body);
    assert!(started.header("location").unwrap().starts_with(&world.fake.issuer));
    let cookie = started.header("set-cookie").unwrap();
    assert!(cookie.starts_with(&format!("{COOKIE}=")), "{cookie}");
    for attribute in ["; Path=/", "; Secure", "; HttpOnly", "; SameSite=Lax", "; Max-Age=600"] {
        assert!(cookie.contains(attribute), "{cookie}");
    }

    let callback = world.through_provider(&started).await;
    let asked = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    assert!(asked.set_cookie(COOKIE).unwrap().contains("Max-Age=0"));
    let kept = asked.set_cookie(CONSENT).unwrap();
    for attribute in ["; Path=/", "; Secure", "; HttpOnly", "; SameSite=Lax", "; Max-Age=300"] {
        assert!(kept.contains(attribute), "{kept}");
    }
    assert!(asked.body.is_empty());
    let back = world.press(&Consent::of(&asked), "allow").await;
    assert_eq!(back.status, 303, "{}", back.body);
    assert!(back.header("location").unwrap().starts_with(&format!("{REDIRECT}?")));
    assert_eq!(back.sent("state").as_deref(), Some(STATE));
    assert!(back.body.is_empty());
    // Nobody is recorded until the app has shown its verifier.
    assert_eq!(world.people_signed_in().await, 0);

    let tokens = world.exchange(&back.sent("code").unwrap()).await;
    assert_eq!(tokens.status, 200, "{}", tokens.body);
    assert_eq!(tokens.header("cache-control"), Some("no-store"));
    assert_eq!(tokens.header("content-type"), Some("application/json"));
    let body = tokens.json();
    assert_eq!((body["token_type"].as_str(), body["expires_in"].as_u64()), (Some("Bearer"), Some(900)));
    assert_eq!(body["device_id"].as_str().map(str::len), Some(36));
    let (access, refresh) = pair(&tokens);
    assert!(world.opens(&access).await);
    let me = world.get("/api/v1/me", &[("Authorization", &format!("Bearer {access}"))]).await;
    assert_eq!(me.status, 200, "{}", me.body);

    let rotated = world.refresh(&refresh, &[]).await;
    assert_eq!(rotated.status, 200, "{}", rotated.body);
    assert_eq!(rotated.json()["device_id"], body["device_id"]);
    let (next_access, next_refresh) = pair(&rotated);
    assert!(world.opens(&next_access).await && !world.opens(&access).await);

    let signed_out = world.post("/oauth/revoke", &[("token", &next_refresh)], &[]).await;
    assert_eq!((signed_out.status, signed_out.body.as_str()), (200, ""));
    assert!(!world.opens(&next_access).await);
    world.refresh(&next_refresh, &[]).await.assert_oauth(400, "invalid_grant");
    assert_eq!(world.post("/oauth/revoke", &[("token", "nothing-known")], &[]).await.status, 200);
    world.post("/oauth/revoke", &[], &[]).await.assert_oauth(400, "invalid_request");
}

#[tokio::test]
async fn a_reused_refresh_token_revokes_the_device() {
    let world = world().await;
    let (_, first) = world.sign_in().await;
    let (access, second) = pair(&world.refresh(&first, &[]).await);
    world.refresh(&first, &[]).await.assert_oauth(400, "invalid_grant");
    world.refresh(&second, &[]).await.assert_oauth(400, "invalid_grant");
    assert!(!world.opens(&access).await);
}

/// Someone starts a sign-in and has another person finish it: the code would reach that person's
/// app, signed in as whoever started. Only the browser that started a trip ends it.
#[tokio::test]
async fn only_the_browser_that_started_a_sign_in_ends_it() {
    let world = world().await;
    let theirs = world.authorize(&[]).await;
    let callback = world.through_provider(&theirs).await;
    let another = world.authorize(&[]).await;
    let forged = format!("{COOKIE}={}", "a".repeat(43));
    for cookie in [None, Some(another.cookie().unwrap()), Some(forged.as_str()), Some("unrelated=1")] {
        let headers: Vec<_> = cookie.map(|cookie| ("Cookie", cookie)).into_iter().collect();
        let answer = world.get(&callback, &headers).await;
        answer.assert_page(400);
        assert_eq!(answer.header("set-cookie"), None);
    }
    assert_eq!(world.fake.seen(|s| s.token_requests), 0);
    // Nor did those attempts take the trip from who started it, who then ends it once.
    let cookies = format!("unrelated=1; {}", theirs.cookie().unwrap());
    assert_eq!(world.get(&callback, &[("Cookie", &cookies)]).await.status, 303);
    world.get(&callback, &[("Cookie", &cookies)]).await.assert_page(400);
}

#[tokio::test]
async fn a_sign_in_that_takes_more_than_ten_minutes_is_started_again() {
    let world = world().await;
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    world.pass(600);
    world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await.assert_page(400);
}

#[tokio::test]
async fn a_client_or_a_redirect_address_that_is_not_the_apps_is_never_redirected_to() {
    let world = world().await;
    let ask = |fields: Vec<(&str, &str)>| format!("/oauth/authorize?{}", form(&fields));
    let mut refused = vec![
        ask(changed(asked(), "client_id", "another-app")),
        format!("{}&client_id=khairan-app", ask(asked())),
        format!("{}&{}", ask(asked()), form(&[("redirect_uri", "http://elsewhere.example/callback")])),
        ask(asked().into_iter().filter(|(name, _)| *name != "redirect_uri").collect()),
        format!("{}&x=%zz", ask(asked())),
    ];
    for address in [
        "http://127.0.0.1.elsewhere.example:49152/callback",
        "http://127.0.0.1.elsewhere.example/callback",
        "http://localhost:49152/callback",
        "http://[::1]:49152/callback",
        "http://lea@127.0.0.1:49152/callback",
        "http://127.0.0.1:49152@elsewhere.example/callback",
        "https://127.0.0.1:49152/callback",
        "HTTP://127.0.0.1:49152/callback",
        "http://127.0.0.1/callback",
        "http://127.0.0.1:/callback",
        "http://127.0.0.1:0/callback",
        "http://127.0.0.1:65536/callback",
        "http://127.0.0.1:049152/callback",
        "http://127.0.0.1:+80/callback",
        "http://127.0.0.1:49152/callback/",
        "http://127.0.0.1:49152/callback?to=elsewhere",
        "http://127.0.0.1:49152/callback#part",
        "http://127.0.0.1:49152/other",
    ] {
        refused.push(ask(changed(asked(), "redirect_uri", address)));
    }
    for target in &refused {
        let answer = world.get(target, &[]).await;
        answer.assert_page(400);
        assert_eq!(answer.header("set-cookie"), None, "{target}");
    }
    assert_eq!(world.fake.seen(|s| s.discovery_reads), 0);
}

#[tokio::test]
async fn any_other_mistake_goes_back_to_the_app_as_oauth_says() {
    let world = world().await;
    let ask = |fields: Vec<(&str, &str)>| format!("/oauth/authorize?{}", form(&fields));
    let long = "s".repeat(1025);
    let without = |name: &str| ask(asked().into_iter().filter(|(n, _)| *n != name).collect());
    for (target, error, with_state) in [
        (ask(changed(asked(), "response_type", "token")), "unsupported_response_type", true),
        (without("response_type"), "invalid_request", true),
        (ask(changed(asked(), "code_challenge_method", "plain")), "invalid_request", true),
        (without("code_challenge_method"), "invalid_request", true),
        (without("code_challenge"), "invalid_request", true),
        (ask(changed(asked(), "code_challenge", "too-short")), "invalid_request", true),
        (ask(changed(asked(), "code_challenge", &"*".repeat(43))), "invalid_request", true),
        (format!("{}&scope=a&scope=b", ask(asked())), "invalid_request", true),
        (without("state"), "invalid_request", false),
        (ask(changed(asked(), "state", "")), "invalid_request", false),
        (ask(changed(asked(), "state", &long)), "invalid_request", false),
        (ask(changed(asked(), "state", "a\r\nb")), "invalid_request", false),
        (format!("{}&state=another", ask(asked())), "invalid_request", false),
    ] {
        let answer = world.get(&target, &[]).await;
        assert_eq!(answer.status, 303, "{target}");
        assert!(answer.header("location").unwrap().starts_with(&format!("{REDIRECT}?")), "{target}");
        assert_eq!(answer.sent("error").as_deref(), Some(error), "{target}");
        assert_eq!(answer.sent("state").is_some(), with_state, "{target}");
        assert_eq!(answer.header("set-cookie"), None);
    }
    // A state no request of the app holds is not even read.
    let huge = world.get(&ask(changed(asked(), "state", &"s".repeat(100 * 1024))), &[]).await;
    assert!((400..500).contains(&huge.status), "{}", huge.head);
    assert_eq!(huge.header("location"), None);
}

/// A company's name reaches the page as text, whatever it holds, in the reader's language.
#[tokio::test]
async fn the_page_is_in_french_or_english_and_escapes_the_name() {
    let world = world_with(Setup { name: "Orbis <b> & \"co\"", ..USUAL }).await;
    let page = |language: &'static str| {
        let headers = if language.is_empty() { Vec::new() } else { vec![("Accept-Language", language)] };
        let world = &world;
        async move { world.get("/oauth/authorize", &headers).await }
    };
    for (language, word) in [
        ("", "lang=\"en\""),
        ("de-DE, de;q=0.9", "lang=\"en\""),
        ("fr-FR,fr;q=0.9,en;q=0.8", "lang=\"fr\""),
        ("en-GB,en;q=0.9,fr;q=0.8", "lang=\"en\""),
        ("de, fr;q=0.5", "lang=\"fr\""),
        ("en;q=0.2, fr;q=0.7", "lang=\"fr\""),
    ] {
        let answer = page(language).await;
        answer.assert_page(400);
        assert!(answer.body.contains(word), "{language}: {}", answer.body);
        assert!(answer.body.contains("Orbis &lt;b&gt; &amp; &quot;co&quot;"), "{}", answer.body);
    }
}

#[tokio::test]
async fn a_code_is_worthless_without_its_verifier_its_address_and_its_client() {
    let world = world().await;
    let other = "another-verifier-of-somebody-else-000000000";
    for (name, value) in [("code_verifier", other), ("redirect_uri", "http://127.0.0.1:49153/callback"), ("client_id", "another-app")] {
        let code = world.code().await;
        let answer = world.post("/oauth/token", &changed(exchange_of(&code), name, value), &[]).await;
        let expected = if name == "client_id" { "invalid_client" } else { "invalid_grant" };
        answer.assert_oauth(400, expected);
        if name != "client_id" {
            // Presented wrongly, it is spent.
            world.exchange(&code).await.assert_oauth(400, "invalid_grant");
        }
    }
    assert_eq!(world.people_signed_in().await, 0);
}

#[tokio::test]
async fn a_code_serves_once_and_a_second_use_revokes_what_the_first_gave() {
    let world = world().await;
    let code = world.code().await;
    let (access, refresh) = pair(&world.exchange(&code).await);
    world.exchange(&code).await.assert_oauth(400, "invalid_grant");
    assert!(!world.opens(&access).await);
    world.refresh(&refresh, &[]).await.assert_oauth(400, "invalid_grant");
}

#[tokio::test]
async fn a_code_lasts_one_minute() {
    let world = world().await;
    let code = world.code().await;
    world.pass(60);
    world.exchange(&code).await.assert_oauth(400, "invalid_grant");
}

#[tokio::test]
async fn a_token_request_that_is_not_as_oauth_says_is_refused() {
    let world = world().await;
    let code = world.code().await;
    let good = form(&exchange_of(&code));
    for content_type in ["application/json", "text/plain", "multipart/form-data"] {
        world.send("POST", "/oauth/token", &[("Content-Type", content_type)], &good).await.assert_oauth(400, "invalid_request");
    }
    world.send("POST", "/oauth/token", &[], &good).await.assert_oauth(400, "invalid_request");
    let kind = [("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")];
    for body in [format!("{good}&code={code}"), format!("{good}&grant_type=refresh_token"), "grant_type=%ff".to_owned()] {
        world.send("POST", "/oauth/token", &kind, &body).await.assert_oauth(400, "invalid_request");
    }
    for name in ["grant_type", "code", "redirect_uri", "client_id", "code_verifier", "device_name"] {
        let fields: Vec<_> = exchange_of(&code).into_iter().filter(|(n, _)| *n != name).collect();
        world.post("/oauth/token", &fields, &[]).await.assert_oauth(400, "invalid_request");
    }
    let long = "d".repeat(201);
    for (name, value) in [("code_verifier", "short"), ("device_name", long.as_str()), ("device_name", "")] {
        world.post("/oauth/token", &changed(exchange_of(&code), name, value), &[]).await.assert_oauth(400, "invalid_request");
    }
    world.post("/oauth/token", &[("grant_type", "password")], &[]).await.assert_oauth(400, "unsupported_grant_type");
    let large = format!("{good}&padding={}", "p".repeat(70 * 1024));
    assert_eq!(world.send("POST", "/oauth/token", &kind, &large).await.status, 413);
    assert_eq!(world.get("/oauth/token", &[]).await.status, 405);
    // None of this spent the code.
    assert_eq!(world.send("POST", "/oauth/token", &kind, &good).await.status, 200);
}

#[tokio::test]
async fn a_closed_account_is_said_to_its_refresh_token_as_the_contract_says() {
    let world = world().await;
    let (access, refresh) = world.sign_in().await;
    // Lea is in the group that administers the server, and closes her own account.
    let (actor, now) = (world.actor(&access).await.unwrap(), world.now());
    world.data.run(move |store| store.transaction(now, |tx| tx.administrator(&actor)?.close_account(actor.person))).await.unwrap();
    let answer = world.refresh(&refresh, &[]).await;
    answer.assert_oauth(400, "invalid_grant");
    assert_eq!(
        answer.json(),
        json!({ "error": "invalid_grant", "account": "closed", "server_id": world.server_id,
                "person_id": actor.person.to_string() })
    );
    // And she cannot sign in again: the app is told at her press, and gets no code.
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    let answer = world.finish(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    assert_eq!((answer.sent("error").as_deref(), answer.sent("code")), (Some("access_denied"), None), "{}", answer.head);
}

#[tokio::test]
async fn the_administrator_group_is_followed_at_each_sign_in() {
    let world = world().await;
    // Somebody else, outside the group, makes a project.
    world.fake.behave(|b| b.claim_changes = json!({ "sub": "9c1d", "groups": ["staff"] }));
    let (theirs, now) = (world.actor(&world.sign_in().await.0).await.unwrap(), world.now());
    let project = world.data.run(move |store| store.transaction(now, |tx| Ok(tx.create_project(&theirs, "Atlas")?.project())));
    let project = project.await.unwrap();
    world.fake.behave(|b| b.claim_changes = json!({}));

    let (access, _) = world.sign_in().await;
    assert!(world.administers(&access).await);
    // G6: the role the group gives opens no project.
    let actor = world.actor(&access).await.unwrap();
    let read = world.data.run(move |store| store.transaction(now, |tx| tx.authorize(&actor, project, Right::Read).map(|_| ())));
    assert!(matches!(read.await, Err(Error::NotFound)));
    world.fake.behave(|b| b.claim_changes = json!({ "groups": ["staff"] }));
    assert!(!world.administers(&world.sign_in().await.0).await);
}

#[tokio::test]
async fn a_sign_in_lasts_what_the_configuration_says() {
    let world = world_with(Setup { access: "sign_in_days = 1", ..USUAL }).await;
    let (_, refresh) = world.sign_in().await;
    world.pass(24 * 3600 - 1);
    let (_, refresh) = pair(&world.refresh(&refresh, &[]).await);
    world.pass(1);
    world.refresh(&refresh, &[]).await.assert_oauth(400, "invalid_grant");
}

#[tokio::test]
async fn a_sign_in_the_provider_or_the_configuration_refuses_goes_back_to_the_app() {
    let world = world_with(Setup { access: "allowed_groups = [\"board\"]", ..USUAL }).await;
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    let answer = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    assert_eq!(answer.sent("error").as_deref(), Some("access_denied"), "{}", answer.head);
    assert_eq!(answer.sent("state").as_deref(), Some(STATE));
    assert_eq!(answer.sent("code"), None);
    assert!(world.lines.lock().unwrap().iter().any(|line| line.contains("access.allowed_groups")));
    // The trip is gone whatever happened.
    world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await.assert_page(400);
}

#[tokio::test]
async fn a_provider_that_is_down_is_told_to_the_app() {
    let world = world().await;
    world.fake.behave(|b| b.discovery = Discovery::Down);
    let answer = world.authorize(&[]).await;
    assert_eq!(answer.sent("error").as_deref(), Some("temporarily_unavailable"), "{}", answer.head);
    assert_eq!(answer.header("set-cookie"), None);
}

#[tokio::test]
async fn starting_sign_ins_is_limited_for_each_client_address() {
    let world = world().await;
    let from = |address: &'static str| [("X-Forwarded-For", address)];
    for _ in 0..3_000 {
        assert_eq!(world.authorize(&from("2001:db8::1")).await.status, 303);
    }
    // The same /64 is the same client.
    let limited = world.authorize(&from("2001:db8::ffff:2")).await;
    limited.assert_page(429);
    assert_eq!(limited.header("retry-after"), Some("60"));
    assert_eq!(limited.header("set-cookie"), None);
    assert_eq!(world.authorize(&from("192.0.2.1")).await.status, 303);
    world.pass(60);
    assert_eq!(world.authorize(&from("2001:db8::1")).await.status, 303);
}

/// A company's offices often reach the server through one address, and come back on the same
/// morning.
#[tokio::test]
async fn an_office_behind_one_address_signs_in_within_two_minutes() {
    let world = world().await;
    let office = [("X-Forwarded-For", "192.0.2.1")];
    let mut started = Vec::new();
    for person in 0..200 {
        if person % 4 == 0 {
            world.pass(1);
        }
        let trip = world.authorize(&office).await;
        assert_eq!(trip.status, 303, "person {person}");
        started.push(trip);
    }
    for (person, trip) in started.iter().enumerate() {
        world.fake.behave(|b| b.claim_changes["sub"] = json!(format!("person-{person}")));
        let callback = world.through_provider(trip).await;
        let back = world.finish(&callback, &[("Cookie", trip.cookie().unwrap()), office[0]]).await;
        let code = back.sent("code").unwrap_or_else(|| panic!("person {person}: {}", back.head));
        let tokens = world.post("/oauth/token", &exchange_of(&code), &office).await;
        assert_eq!(tokens.status, 200, "person {person}: {}", tokens.body);
        if person % 4 == 0 {
            world.pass(1);
        }
    }
    assert_eq!(world.people_signed_in().await, 200);
}

/// One machine of the office that hammers the server does not stop the others.
#[tokio::test]
async fn what_is_wrong_is_limited_and_what_is_right_never_is() {
    let world = world().await;
    let (_, mut refresh) = world.sign_in().await;
    let office = [("X-Forwarded-For", "192.0.2.1")];
    let guess = |n: usize| {
        let world = &world;
        async move {
            match n % 2 {
                0 => world.refresh("r.guessed", &office).await,
                _ => world.post("/oauth/token", &exchange_of("guessed"), &office).await,
            }
        }
    };
    for n in 0..20 {
        guess(n).await.assert_oauth(400, "invalid_grant");
    }
    for n in 0..100 {
        let limited = guess(n).await;
        limited.assert_oauth(429, "temporarily_unavailable");
        assert_eq!(limited.header("retry-after"), Some("60"));
        if n % 10 == 0 {
            let answer = world.refresh(&refresh, &office).await;
            assert_eq!(answer.status, 200, "{}", answer.body);
            refresh = pair(&answer).1;
        }
    }
    // A right code too.
    let code = world.code().await;
    assert_eq!(world.post("/oauth/token", &exchange_of(&code), &office).await.status, 200);
    // Another address has its own count.
    world.refresh("r.guessed", &[("X-Forwarded-For", "192.0.2.2")]).await.assert_oauth(400, "invalid_grant");
}

/// Twenty colleagues whose sign-in ended are not twenty guesses.
#[tokio::test]
async fn a_token_or_a_code_of_the_server_that_opens_nothing_is_not_counted() {
    let world = world().await;
    let code = world.code().await;
    let (_, replaced) = pair(&world.exchange(&code).await);
    let (_, current) = pair(&world.refresh(&replaced, &[]).await);
    // Replaced, then revoked with its device; then a code that was used.
    for _ in 0..30 {
        world.refresh(&replaced, &[]).await.assert_oauth(400, "invalid_grant");
        world.refresh(&current, &[]).await.assert_oauth(400, "invalid_grant");
        world.exchange(&code).await.assert_oauth(400, "invalid_grant");
    }
    world.refresh("r.guessed", &[]).await.assert_oauth(400, "invalid_grant");
}

/// Without a declared proxy, a client chooses nothing about whom it is counted as.
#[tokio::test]
async fn a_forged_forwarded_address_changes_nothing() {
    let world = world_with(Setup { proxy: "", ..USUAL }).await;
    for n in 0..20 {
        let address = format!("192.0.2.{n}");
        world.refresh("r.guessed", &[("X-Forwarded-For", &address)]).await.assert_oauth(400, "invalid_grant");
    }
    world.refresh("r.guessed", &[("X-Forwarded-For", "203.0.113.9")]).await.assert_oauth(429, "temporarily_unavailable");
}

/// An operator who forgot `reverse_proxy.addresses` has everyone counted as one.
#[tokio::test]
async fn a_forwarded_address_from_an_undeclared_proxy_is_said_once() {
    let warnings = |world: &World| {
        let lines = world.lines.lock().unwrap();
        assert!(!lines.iter().any(|line| line.contains("203.0.113.")), "{lines:?}");
        lines.iter().filter(|line| line.contains("reverse_proxy.addresses")).count()
    };
    let forwarded = [("X-Forwarded-For", "203.0.113.9")];
    let world = world_with(Setup { proxy: "", ..USUAL }).await;
    world.authorize(&[]).await;
    assert_eq!(warnings(&world), 0);
    for _ in 0..3 {
        world.authorize(&forwarded).await;
        world.refresh("r.guessed", &forwarded).await;
    }
    assert_eq!(warnings(&world), 1);

    let declared = world_with(USUAL).await;
    declared.authorize(&forwarded).await;
    assert_eq!(warnings(&declared), 0);
}

#[tokio::test]
async fn a_provider_that_fails_at_the_callback_is_not_a_refusal() {
    for (mode, error) in [
        (TokenEndpoint::Answers(503, ""), "temporarily_unavailable"),
        (TokenEndpoint::Answers(400, "{\"error\":\"invalid_grant\"}"), "access_denied"),
    ] {
        let world = world().await;
        let started = world.authorize(&[]).await;
        let callback = world.through_provider(&started).await;
        world.fake.behave(|b| b.token_endpoint = mode);
        let answer = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
        assert_eq!(answer.sent("error").as_deref(), Some(error), "{}", answer.head);
        assert_eq!(answer.sent("state").as_deref(), Some(STATE));
    }
}

#[tokio::test]
async fn the_log_holds_no_secret_and_nothing_of_a_person() {
    let world = world().await;
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    let cookie = started.cookie().unwrap().to_owned();
    world.get(&callback, &[]).await;
    let asked = Consent::of(&world.get(&callback, &[("Cookie", &cookie)]).await);
    world.get(&asked.page(), &[("Cookie", &asked.cookie)]).await;
    let back = world.press(&asked, "allow").await;
    let code = back.sent("code").unwrap();
    let (access, refresh) = pair(&world.exchange(&code).await);
    let (next_access, next_refresh) = pair(&world.refresh(&refresh, &[]).await);
    world.exchange(&code).await;
    world.refresh(&refresh, &[]).await;
    world.post("/oauth/revoke", &[("token", &next_refresh)], &[]).await;
    world.fake.behave(|b| b.claim_changes = json!({ "aud": "another" }));
    let started_again = world.authorize(&[]).await;
    let callback_again = world.through_provider(&started_again).await;
    world.get(&callback_again, &[("Cookie", started_again.cookie().unwrap())]).await;

    let lines = world.lines.lock().unwrap().join("\n");
    assert!(lines.contains(r#""route":"/oauth/token""#) && lines.contains("audience"), "{lines}");
    let provider_code = world.fake.seen(|s| s.last_code.clone());
    let cookie_value = cookie.split_once('=').unwrap().1;
    let secrets = [
        STATE,
        VERIFIER,
        challenge(),
        &code,
        &access,
        &refresh,
        &next_access,
        &next_refresh,
        cookie_value,
        &provider_code,
        "Léa",
        "lea.martin",
        "7f3a",
        "49152",
        &asked.request,
        asked.cookie.split_once('=').unwrap().1,
        SECRET,
    ];
    for secret in secrets {
        assert!(!lines.contains(secret), "{secret} in {lines}");
    }
}

/// The lines that say a limit was reached, for that limit.
fn told(world: &World, limit: &str) -> Vec<String> {
    let said = format!(r#""event":"limit_reached","limit":"{limit}""#);
    world.lines.lock().unwrap().iter().filter(|line| line.contains(&said)).cloned().collect()
}

/// A device that asks for new tokens again and again writes each time: it is held to ten a minute.
#[tokio::test]
async fn a_device_refreshes_ten_times_a_minute() {
    let world = world().await;
    let (_, mut refresh) = world.sign_in().await;
    for _ in 0..10 {
        refresh = pair(&world.refresh(&refresh, &[]).await).1;
    }
    for _ in 0..3 {
        let limited = world.refresh(&refresh, &[]).await;
        limited.assert_oauth(429, "temporarily_unavailable");
        assert!(limited.header("retry-after").unwrap().parse::<u64>().unwrap() >= 1);
    }
    let said = told(&world, "token_refresh");
    assert!(said.len() == 1 && said[0].contains(r#""device":""#) && said[0].contains(r#""level":"warn""#), "{said:?}");
    // Somebody else's device is not held back, and this one is let through a minute later.
    let (_, other) = world.sign_in().await;
    assert_eq!(world.refresh(&other, &[]).await.status, 200);
    world.pass(60);
    assert_eq!(world.refresh(&refresh, &[]).await.status, 200);
}
