//! What an operator can graph, in Prometheus's text form. Off unless the configuration says so,
//! and then on a port of its own, with one path.
//!
//! A label is a route's pattern, a status or a word of this code: never a person, a project, a
//! meeting, an address, nor a path as it was asked.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::extract::{MatchedPath, State};
use axum::http::header;
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use khairan_server_store::{Time, Usage};

use crate::data::Data;
use crate::limits::Reached;

/// The upper bounds of the duration's buckets, in seconds.
const BUCKETS: [f64; 4] = [0.005, 0.05, 0.5, 5.0];

/// Set on the answer to a sign-in that did not let the person in.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SignInRefused;

/// Set on the answer to a file that was not shared: the rule that refused it, a word of this code.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShareRefused(pub(crate) &'static str);

/// The counts since the server started.
#[derive(Debug, Default)]
pub struct Metrics {
    seen: Mutex<Seen>,
}

#[derive(Debug, Default)]
struct Seen {
    requests: BTreeMap<(String, u16), u64>,
    durations: BTreeMap<String, Durations>,
    sign_ins_refused: u64,
    shares_refused: BTreeMap<&'static str, u64>,
    limits: BTreeMap<&'static str, u64>,
    /// Whether the chain held when it was last looked at, and when that was.
    audit: Option<(bool, Time)>,
}

#[derive(Debug, Default)]
struct Durations {
    /// How many took no longer than each of [`BUCKETS`].
    within: [u64; BUCKETS.len()],
    count: u64,
    seconds: f64,
}

impl Metrics {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn request(&self, route: Option<&MatchedPath>, response: &Response, took: Duration) {
        // The patterns are the ones written in this code: there are as many series as routes.
        let route = route.map_or("unmatched", MatchedPath::as_str).to_owned();
        let seconds = took.as_secs_f64();
        let mut seen = self.seen();
        *seen.requests.entry((route.clone(), response.status().as_u16())).or_default() += 1;
        let durations = seen.durations.entry(route).or_default();
        durations.count += 1;
        durations.seconds += seconds;
        for (within, bound) in durations.within.iter_mut().zip(BUCKETS) {
            *within += u64::from(seconds <= bound);
        }
        if let Some(Reached { limit, .. }) = response.extensions().get() {
            *seen.limits.entry(limit).or_default() += 1;
        }
        if let Some(ShareRefused(rule)) = response.extensions().get() {
            *seen.shares_refused.entry(rule).or_default() += 1;
        }
        if response.extensions().get::<SignInRefused>().is_some() {
            seen.sign_ins_refused += 1;
        }
    }

    pub(crate) fn audit_checked(&self, intact: bool) {
        self.seen().audit = Some((intact, Time::now()));
    }

    fn written(&self, usage: Option<Usage>, stored: Option<u64>, limit: Option<u64>) -> String {
        let seen = self.seen();
        let mut out = String::new();
        family(&mut out, "khairan_requests_total", "counter");
        for ((route, status), count) in &seen.requests {
            let _ = writeln!(out, "khairan_requests_total{{route=\"{route}\",status=\"{status}\"}} {count}");
        }
        let name = "khairan_request_duration_seconds";
        family(&mut out, name, "histogram");
        for (route, durations) in &seen.durations {
            for (within, bound) in durations.within.iter().zip(BUCKETS) {
                let _ = writeln!(out, "{name}_bucket{{route=\"{route}\",le=\"{bound}\"}} {within}");
            }
            let _ = writeln!(out, "{name}_bucket{{route=\"{route}\",le=\"+Inf\"}} {}", durations.count);
            let _ = writeln!(out, "{name}_sum{{route=\"{route}\"}} {}", durations.seconds);
            let _ = writeln!(out, "{name}_count{{route=\"{route}\"}} {}", durations.count);
        }
        family(&mut out, "khairan_sign_ins_refused_total", "counter");
        let _ = writeln!(out, "khairan_sign_ins_refused_total {}", seen.sign_ins_refused);
        family(&mut out, "khairan_shares_refused_total", "counter");
        for (rule, count) in &seen.shares_refused {
            let _ = writeln!(out, "khairan_shares_refused_total{{rule=\"{rule}\"}} {count}");
        }
        family(&mut out, "khairan_limits_reached_total", "counter");
        for (limit, count) in &seen.limits {
            let _ = writeln!(out, "khairan_limits_reached_total{{limit=\"{limit}\"}} {count}");
        }
        if let Some((intact, at)) = seen.audit {
            gauge(&mut out, "khairan_audit_chain_intact", u64::from(intact));
            gauge(&mut out, "khairan_audit_chain_checked_timestamp_seconds", at.millis() / 1000);
        }
        // What the storage limits count: each entry's size, two of the same bytes twice.
        if let Some(stored) = stored {
            gauge(&mut out, "khairan_stored_bytes", stored);
        }
        if let Some(limit) = limit {
            gauge(&mut out, "khairan_stored_limit_bytes", limit);
        }
        if let Some(usage) = usage {
            gauge(&mut out, "khairan_database_bytes", usage.database_bytes);
            gauge(&mut out, "khairan_files_bytes", usage.files_bytes);
            gauge(&mut out, "khairan_free_bytes", usage.free_bytes);
            if let Some(at) = usage.last_backup {
                gauge(&mut out, "khairan_last_backup_timestamp_seconds", at.millis() / 1000);
            }
        }
        out
    }
}

fn family(out: &mut String, name: &str, kind: &str) {
    let _ = writeln!(out, "# TYPE {name} {kind}");
}

fn gauge(out: &mut String, name: &str, value: impl std::fmt::Display) {
    family(out, name, "gauge");
    let _ = writeln!(out, "{name} {value}");
}

/// What the metrics port serves: `GET /metrics`, and nothing else. Its requests are neither logged
/// nor counted.
pub fn router(metrics: Arc<Metrics>, data: Data) -> Router {
    Router::new().route("/metrics", get(scrape)).with_state((metrics, data))
}

async fn scrape(State((metrics, data)): State<(Arc<Metrics>, Data)>) -> Response {
    // The counts are still worth having when the disk cannot be looked at.
    let usage = data.run(|store| store.usage()).await.ok();
    let held = data.run(|store| Ok((store.stored_bytes()?, store.storage_limits().server))).await.ok();
    let (stored, limit) = held.map_or((None, None), |(stored, limit)| (Some(stored), limit));
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], metrics.written(usage, stored, limit)).into_response()
}
