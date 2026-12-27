//! A company of 2,000 people who all start their computer at nine, behind one gateway, so from one
//! address: nothing of what they do then is refused. One person after the other: what is bounded
//! here is what each may do, and what they share, not how many are served at the same instant.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use khairan_server_store::SignIn;
use provider::NOW;
use world::*;

const PEOPLE: usize = 2_000;

#[tokio::test]
#[ignore = "4,000 durable writes and more take a minute on macOS: CI runs it, by name"]
async fn nobody_of_a_company_is_refused_at_nine() {
    let world = world().await;
    // The app's door looks at the real time: the provider's and the server's clocks follow it.
    world.pass(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs().saturating_sub(NOW));
    let now = world.now();
    let signed_in = world.data.run(move |store| {
        (0..PEOPLE)
            .map(|n| {
                let subject = format!("person-{n}");
                let who = SignIn {
                    issuer: "https://login.orbis.example",
                    subject: &subject,
                    name: &subject,
                    email: None,
                    device_name: "Khairan",
                    administrator_by_group: None,
                    project_creator: false,
                    groups: &[],
                };
                Ok(store.sign_in(now, &who, Duration::from_secs(7 * 24 * 3600))?.1.refresh_token)
            })
            .collect::<Result<Vec<_>, khairan_server_store::Error>>()
    });

    let tokens = signed_in.await.unwrap();
    // Each application asks for new tokens, then for its manifest.
    for token in tokens {
        let refreshed = world.refresh(&token, &[]).await;
        assert_eq!(refreshed.status, 200, "{}", refreshed.body);
        let bearer = format!("Bearer {}", pair(&refreshed).0);
        let synced = world.get("/api/v1/sync", &[("Authorization", &bearer)]).await;
        assert_eq!(synced.status, 200, "{}", synced.body);
    }

    // And were their sign-ins all over, they would all start one within the same minute.
    let first = world.authorize(&[]).await;
    let cookie = first.cookie().unwrap().to_owned();
    let callback = world.through_provider(&first).await;
    for n in 1..PEOPLE {
        assert_eq!(world.authorize(&[]).await.status, 303, "{n}");
    }
    assert!(world.finish(&callback, &[("Cookie", &cookie)]).await.sent("code").is_some(), "the first to start still ends");
    assert!(!world.lines.lock().unwrap().iter().any(|line| line.contains("limit_reached")));
}
