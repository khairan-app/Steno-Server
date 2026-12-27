//! The person lets the app sign in, on a page of the server's own, and one person's sign-ins are
//! counted: the real service, the fake provider, and somebody who presses, or who should not be
//! able to.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use provider::TokenEndpoint;
use serde_json::json;
use world::*;

/// The app's trip up to the page that asks.
async fn asked_to_sign_in(world: &World) -> Consent {
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    Consent::of(&world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await)
}

/// What the server's own page sends with a press, but the cookie.
const FROM_HERE: [(&str, &str); 2] = [("Origin", ORIGIN), ("Sec-Fetch-Site", "same-origin")];

async fn press(world: &World, request: &str, answer: &str, cookie: &str, from: &[(&str, &str)]) -> Answer {
    let mut headers = from.to_vec();
    if !cookie.is_empty() {
        headers.push(("Cookie", cookie));
    }
    world.post("/oauth/consent", &[("request", request), ("answer", answer)], &headers).await
}

fn told(answer: &Answer) -> (Option<String>, Option<String>) {
    (answer.sent("error"), answer.sent("code"))
}

fn lines_with(world: &World, part: &str) -> usize {
    world.lines.lock().unwrap().iter().filter(|line| line.contains(part)).count()
}

async fn events(world: &World) -> usize {
    let log = world.data.run(|store| {
        let mut out = Vec::new();
        store.export_audit(&mut out)?;
        Ok(String::from_utf8_lossy(&out).lines().count())
    });
    log.await.unwrap()
}

#[tokio::test]
async fn nothing_is_given_before_the_person_presses() {
    let world = world().await;
    let before = events(&world).await;
    let started = world.authorize(&[]).await;
    let callback = world.through_provider(&started).await;
    let back = world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await;
    // Nothing goes to the app.
    assert!(!back.head.contains("127.0.0.1") && !back.head.contains("code="), "{}", back.head);
    let asked = Consent::of(&back);
    let page = world.get(&asked.page(), &[("Cookie", &asked.cookie)]).await;
    page.assert_oauth_page();
    for said in ["Orbis", "Léa Martin", "value=\"allow\"", "value=\"refuse\""] {
        assert!(page.body.contains(said), "{said} not in {}", page.body);
    }
    assert!(!page.body.contains("127.0.0.1") && !page.body.contains("<script"), "{}", page.body);
    // Shown again when reloaded.
    assert_eq!(world.get(&asked.page(), &[("Cookie", &asked.cookie)]).await.body, page.body);
    assert_eq!((events(&world).await, world.people_signed_in().await), (before, 0));
    let accepted = world.press(&asked, "allow").await;
    let code = accepted.sent("code").unwrap();
    assert_eq!(accepted.sent("state").as_deref(), Some(STATE));
    assert_eq!(world.people_signed_in().await, 0, "no device before the app shows its verifier");
    assert_eq!(world.exchange(&code).await.status, 200);
    assert_eq!(world.people_signed_in().await, 1);
}

impl Answer {
    /// The page that asks: its form may go to this server, and on to where the app listens.
    fn assert_oauth_page(&self) {
        assert_eq!(self.status, 200, "{}", self.body);
        let policy = "default-src 'none'; style-src 'self'; img-src 'self'; base-uri 'none'; form-action 'self' http://127.0.0.1:49152; \
                      frame-ancestors 'none'";
        assert_eq!(self.header("content-security-policy"), Some(policy));
        assert_eq!(self.header("cache-control"), Some("no-store"));
        assert_eq!(self.header("referrer-policy"), Some("same-origin"));
        assert_eq!(self.header("x-content-type-options"), Some("nosniff"));
    }
}

#[tokio::test]
async fn the_page_speaks_the_browsers_language_and_shows_names_as_text() {
    let world = world_with(Setup { name: "Orbis <b> & \"co\"", ..USUAL }).await;
    world.fake.behave(|b| b.person["name"] = json!("<img src=x> \u{202e}Léa"));
    let asked = asked_to_sign_in(&world).await;
    let in_language = |language: &'static str| {
        let (world, asked) = (&world, &asked);
        async move { world.get(&asked.page(), &[("Cookie", &asked.cookie), ("Accept-Language", language)]).await.body }
    };
    let french = in_language("fr-FR,fr;q=0.9").await;
    assert!(french.contains("lang=\"fr\"") && french.contains("Autoriser</button>") && french.contains("Refuser</button>"), "{french}");
    let english = in_language("en-GB").await;
    assert!(english.contains("lang=\"en\"") && english.contains("Allow</button>") && english.contains("Refuse</button>"), "{english}");
    for page in [french, english] {
        assert!(page.contains("Orbis &lt;b&gt; &amp; &quot;co&quot;") && page.contains("<bdi>&lt;img src=x&gt; Léa</bdi>"), "{page}");
        assert!(!page.contains("<img") && !page.contains("<b>") && !page.contains('\u{202e}'), "{page}");
    }
    let style = world.get("/oauth/consent.css", &[]).await;
    assert_eq!((style.status, style.header("content-type")), (200, Some("text/css; charset=utf-8")));
    // Somebody the directory gives no name is told by their address, or as such.
    for (without, said) in [(vec!["name"], "lea.martin@orbis.example"), (vec!["name", "email"], "gives no name")] {
        world.fake.behave(|b| without.iter().for_each(|claim| b.claim_changes[*claim] = json!(null)));
        let asked = asked_to_sign_in(&world).await;
        let page = world.get(&asked.page(), &[("Cookie", &asked.cookie)]).await.body;
        assert!(page.contains(said), "{page}");
    }
}

#[tokio::test]
async fn another_browser_neither_sees_nor_presses() {
    let world = world().await;
    let asked = asked_to_sign_in(&world).await;
    let theirs = asked_to_sign_in(&world).await;
    let forged = format!("{CONSENT}={}", "a".repeat(43));
    for cookie in ["", theirs.cookie.as_str(), forged.as_str(), "unrelated=1"] {
        let headers: Vec<_> = (!cookie.is_empty()).then_some(("Cookie", cookie)).into_iter().collect();
        world.get(&asked.page(), &headers).await.assert_page(400);
        for answer in ["allow", "refuse"] {
            press(&world, &asked.request, answer, cookie, &FROM_HERE).await.assert_page(400);
        }
    }
    // It still waits for the browser that was asked.
    assert!(world.press(&asked, "allow").await.sent("code").is_some());
}

#[tokio::test]
async fn another_site_cannot_press_for_the_person() {
    let world = world().await;
    let asked = asked_to_sign_in(&world).await;
    for from in [
        &[][..],
        &[("Origin", "https://elsewhere.example")],
        &[("Origin", "null")],
        &[("Sec-Fetch-Site", "cross-site"), ("Origin", ORIGIN)],
        &[("Sec-Fetch-Site", "same-site")],
        &[("Sec-Fetch-Site", "none")],
        &[("Sec-Fetch-Site", "same-origin"), ("Origin", "https://elsewhere.example")],
        &[("Sec-Fetch-Site", "same-origin"), ("Sec-Fetch-Site", "cross-site")],
    ] {
        press(&world, &asked.request, "allow", &asked.cookie, from).await.assert_page(403);
    }
    assert!(lines_with(&world, "did not come from a page of this server") > 0);
    // What the page itself sends, with a browser that names no origin under its referrer policy too.
    let answer = press(&world, &asked.request, "allow", &asked.cookie, &[("Sec-Fetch-Site", "same-origin"), ("Origin", "null")]).await;
    assert!(answer.sent("code").is_some(), "{}", answer.head);
}

#[tokio::test]
async fn a_press_needs_the_value_of_the_form_and_one_of_its_answers() {
    let world = world().await;
    let asked = asked_to_sign_in(&world).await;
    let headers = [("Cookie", asked.cookie.as_str()), FROM_HERE[0], FROM_HERE[1]];
    for fields in [
        &[("answer", "allow")][..],
        &[("request", asked.request.as_str())],
        &[("request", asked.request.as_str()), ("answer", "maybe")],
        &[("request", asked.request.as_str()), ("answer", "allow"), ("answer", "refuse")],
        &[("request", "not-one-that-waits"), ("answer", "allow")],
    ] {
        world.post("/oauth/consent", fields, &headers).await.assert_page(400);
    }
    world.get("/oauth/consent", &headers).await.assert_page(400);
    // Nor a press by an address.
    let by_address = format!("{}&answer=allow", asked.page());
    assert_eq!(world.get(&by_address, &headers).await.status, 200);
    assert!(world.press(&asked, "allow").await.sent("code").is_some());
}

#[tokio::test]
async fn what_waits_is_answered_once() {
    let world = world().await;
    for answer in ["allow", "refuse"] {
        let asked = asked_to_sign_in(&world).await;
        assert_eq!(world.press(&asked, answer).await.status, 303);
        world.pass(2);
        // Pressed again later, or the back button: a sentence.
        for again in ["allow", "refuse"] {
            let second = world.press(&asked, again).await;
            second.assert_page(400);
            assert!(second.body.contains("no longer valid"), "{}", second.body);
        }
        let back = world.get(&asked.page(), &[("Cookie", &asked.cookie)]).await;
        back.assert_page(400);
    }
}

/// Firefox drops the first answer for the second when a double click sends the form twice.
#[tokio::test]
async fn a_double_click_has_one_answer() {
    let world = world().await;
    for (answer, other) in [("allow", "refuse"), ("refuse", "allow")] {
        let before = lines_with(&world, "the person refused");
        let asked = asked_to_sign_in(&world).await;
        let first = world.press(&asked, answer).await;
        world.pass(1);
        let second = world.press(&asked, answer).await;
        assert_eq!((second.status, second.header("location")), (303, first.header("location")));
        // Nothing for the other button, nor for another browser.
        world.press(&asked, other).await.assert_page(400);
        let theirs = asked_to_sign_in(&world).await;
        for cookie in ["", theirs.cookie.as_str()] {
            press(&world, &asked.request, answer, cookie, &FROM_HERE).await.assert_page(400);
        }
        if answer == "allow" {
            assert_eq!(world.exchange(&second.sent("code").unwrap()).await.status, 200);
        }
        assert_eq!(lines_with(&world, "the person refused") - before, usize::from(answer == "refuse"));
    }
    // Counted once each: ten a minute, whatever the clicks.
    world.pass(60);
    for _ in 0..10 {
        let asked = asked_to_sign_in(&world).await;
        for _ in 0..2 {
            assert!(world.press(&asked, "allow").await.sent("code").is_some());
        }
    }
}

#[tokio::test]
async fn a_page_left_more_than_five_minutes_says_so() {
    let world = world().await;
    let asked = asked_to_sign_in(&world).await;
    world.pass(299);
    assert!(world.press(&asked, "allow").await.sent("code").is_some());
    let asked = asked_to_sign_in(&world).await;
    world.pass(300);
    world.get(&asked.page(), &[("Cookie", &asked.cookie)]).await.assert_page(400);
    let late = world.press(&asked, "allow").await;
    late.assert_page(400);
    assert!(late.body.contains("waited too long"), "{}", late.body);
}

#[tokio::test]
async fn a_refusal_goes_back_to_the_app_and_is_logged() {
    let world = world().await;
    let before = events(&world).await;
    let asked = asked_to_sign_in(&world).await;
    let refused = world.press(&asked, "refuse").await;
    assert_eq!((refused.status, told(&refused)), (303, (Some("access_denied".to_owned()), None)), "{}", refused.head);
    assert_eq!(refused.sent("state").as_deref(), Some(STATE));
    assert_eq!(lines_with(&world, r#""event":"sign_in_not_completed","why":"the person refused"#), 1);
    assert!(world.scrape("/metrics").await.contains("khairan_sign_ins_refused_total 1\n"));
    assert_eq!(events(&world).await, before);
}

#[tokio::test]
async fn an_account_closed_before_the_press_gets_no_code() {
    let world = world().await;
    let (access, _) = world.sign_in().await;
    let asked = asked_to_sign_in(&world).await;
    let (actor, now) = (world.actor(&access).await.unwrap(), world.now());
    world.data.run(move |store| store.transaction(now, |tx| tx.administrator(&actor)?.close_account(actor.person))).await.unwrap();
    let before = events(&world).await;
    let answer = world.press(&asked, "allow").await;
    assert_eq!(told(&answer), (Some("access_denied".to_owned()), None), "{}", answer.head);
    assert_eq!(lines_with(&world, "this account is closed"), 1);
    assert_eq!(events(&world).await, before);
}

#[tokio::test]
async fn two_sign_ins_in_one_browser_can_both_be_answered() {
    let world = world().await;
    let first = asked_to_sign_in(&world).await;
    let started = world.authorize(&[("Cookie", &first.cookie)]).await;
    let callback = world.through_provider(&started).await;
    let cookies = format!("{}; {}", started.cookie().unwrap(), first.cookie);
    let second = Consent::of(&world.get(&callback, &[("Cookie", &cookies)]).await);
    // The browser keeps one cookie for both pages.
    assert_eq!(second.cookie, first.cookie);
    assert_ne!(second.request, first.request);
    for asked in [first, second] {
        let code = world.press(&asked, "allow").await.sent("code").unwrap();
        assert_eq!(world.exchange(&code).await.status, 200);
    }
}

/// Ten sign-ins of one person in a minute, the app's and the browser's together.
#[tokio::test]
async fn a_person_signs_in_ten_times_a_minute() {
    let world = world().await;
    let (_, refresh) = world.sign_in().await;
    for n in 1..10 {
        if n % 2 == 0 {
            world.sign_in().await;
        } else {
            assert!(browser(&world).await.set_cookie("__Host-khairan-session").is_some());
        }
    }
    let asked = asked_to_sign_in(&world).await;
    let over = world.press(&asked, "allow").await;
    assert_eq!((over.status, told(&over)), (303, (Some("temporarily_unavailable".to_owned()), None)), "{}", over.head);
    assert_eq!(over.header("retry-after"), Some("60"));
    for _ in 0..3 {
        let over = browser(&world).await;
        over.assert_page(429);
        assert!(over.body.contains("too often") && over.body.contains("1 min"), "{}", over.body);
        assert_eq!(over.header("retry-after"), Some("60"));
        assert_eq!(over.set_cookie("__Host-khairan-session"), None);
    }
    // Said once in the log, with the person and never an address.
    let said = r#""event":"limit_reached","limit":"sign_ins","person":""#;
    assert_eq!(lines_with(&world, said), 1, "{:?}", world.lines.lock().unwrap());
    assert!(world.scrape("/metrics").await.contains("khairan_limits_reached_total{limit=\"sign_ins\"} 4\n"));
    // A refresh is no sign-in, and somebody else is not touched.
    assert_eq!(world.refresh(&refresh, &[]).await.status, 200);
    world.fake.behave(|b| b.person = json!({ "sub": "9c1d", "name": "Bruno Petit", "groups": [] }));
    world.sign_in().await;
    assert!(browser(&world).await.set_cookie("__Host-khairan-session").is_some());
    world.fake.behave(|b| b.person = provider::lea());
    world.pass(60);
    world.sign_in().await;
}

#[tokio::test]
async fn a_person_signs_in_a_hundred_times_a_day() {
    let world = world().await;
    for n in 0..100 {
        if n % 10 == 0 {
            world.pass(60);
        }
        browser(&world).await.set_cookie("__Host-khairan-session").unwrap();
    }
    world.pass(60);
    let over = browser(&world).await;
    over.assert_page(429);
    assert!(over.header("retry-after").unwrap().parse::<u64>().unwrap() > 3600);
}

/// Somebody who has the provider refuse, or never presses, uses up nobody's share.
#[tokio::test]
async fn only_a_sign_in_that_is_accepted_for_the_person_counts() {
    let world = world().await;
    world.fake.behave(|b| b.token_endpoint = TokenEndpoint::Answers(400, "{\"error\":\"invalid_grant\"}"));
    for _ in 0..30 {
        assert_eq!(browser(&world).await.status, 403);
    }
    world.fake.behave(|b| b.token_endpoint = TokenEndpoint::Right);
    for _ in 0..30 {
        let asked = asked_to_sign_in(&world).await;
        world.press(&asked, "refuse").await;
    }
    for _ in 0..10 {
        world.sign_in().await;
    }
}

/// A browser's own sign-in, from the provider and back.
async fn browser(world: &World) -> Answer {
    let started = world.get("/sign-in", &[]).await;
    let callback = world.through_provider(&started).await;
    world.get(&callback, &[("Cookie", started.cookie().unwrap())]).await
}
