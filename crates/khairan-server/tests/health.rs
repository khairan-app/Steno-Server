//! What the server says of its own state to whoever asks, without a token: that its process
//! answers, and that it can work. Yes or no, and nothing else.
#![cfg(test)]

mod common;
#[path = "common/provider.rs"]
#[allow(dead_code, reason = "each test binary uses a part of the fake provider")]
mod provider;
#[path = "common/world.rs"]
mod world;

use std::time::Duration;

use common::chmod;
use world::world;

#[tokio::test]
async fn ready_says_yes_or_no_and_is_looked_at_once_a_second() {
    let world = world().await;
    let ready = world.get("/readyz", &[]).await;
    assert_eq!((ready.status, ready.body.as_str()), (200, "ok"));

    // The files cannot be written any more: the process still answers.
    let files = world.folder().join("data").join("files");
    chmod(&files, 0o500);
    // Anybody can ask, as often as they like: the store is not asked each time.
    assert_eq!(world.get("/readyz", &[]).await.status, 200);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let not = world.get("/readyz", &[]).await;
    chmod(&files, 0o700);
    assert_eq!(not.status, 503);
    assert_eq!(not.json(), serde_json::json!({ "error": { "code": "unavailable", "message": "the server is unavailable" } }));
    assert_eq!(world.get("/healthz", &[]).await.status, 200);
}
