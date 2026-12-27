//! Somebody who left (#87): an administrator erases their name, or withdraws what they shared.

use std::sync::Arc;

use axum::Extension;
use axum::extract::{Path, State};
use khairan_server_store::Actor;
use serde_json::json;

use super::{Answer, Web, done, ok, path_id};

pub(super) async fn erase(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(person): Path<String>) -> Answer {
    let person = path_id(&person)?;
    let now = web.now();
    web.data.run(move |store| store.erase_person(now, &actor, person)).await?;
    Ok(done())
}

/// How much would be withdrawn: numbers, asked for one person when the question is put to the
/// administrator, never a title.
pub(super) async fn shared(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(person): Path<String>) -> Answer {
    let person = path_id(&person)?;
    let shared = web.run(move |tx| tx.administrator(&actor)?.shared_count(person)).await?;
    Ok(ok(&json!({ "meetings": shared.meetings, "projects": shared.projects })))
}

pub(super) async fn withdraw(State(web): State<Arc<Web>>, Extension(actor): Extension<Actor>, Path(person): Path<String>) -> Answer {
    let person = path_id(&person)?;
    let now = web.now();
    let meetings = web.data.run(move |store| store.withdraw_shared(now, &actor, person)).await?;
    Ok(ok(&json!({ "meetings": meetings })))
}
