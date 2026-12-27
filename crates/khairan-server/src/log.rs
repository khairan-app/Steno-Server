//! The server's log: one JSON object a line, with a time, a level, the name of what happened and
//! its details.
//!
//! **A line holds ids, names of rules, counts, durations and statuses**, and nothing anybody wrote
//! (docs/design.md, section 9). The sink takes a [`Line`] and not a text, and a line takes numbers,
//! ids, the server's own words and a route's pattern: there is no method that takes what a request
//! carried. `tests/logs.rs` puts a marker in all of it and looks for it.

use std::fmt::{self, Write as _};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::MatchedPath;
use khairan_server_store::{Id, Time};
use serde_json::Value;

/// Where the log lines go, one call each.
pub type Log = Arc<dyn Fn(Line) + Send + Sync>;

/// One line of the log, being written. Printed, it is the JSON object.
#[derive(Debug)]
pub struct Line(String);

impl Line {
    /// What happened as it should.
    pub fn info(event: &'static str) -> Self {
        Self::new("info", event)
    }

    /// Something to look at, and the server goes on as before.
    pub fn warn(event: &'static str) -> Self {
        Self::new("warn", event)
    }

    /// Something the server could not do, or found broken.
    pub fn error(event: &'static str) -> Self {
        Self::new("error", event)
    }

    fn new(level: &str, event: &str) -> Self {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let now = Time::from_millis(i64::try_from(since.as_millis()).unwrap_or(i64::MAX));
        Self(format!("{{\"time\":\"{}\",\"level\":\"{level}\",\"event\":{}", now.rfc3339(), Value::from(event)))
    }

    fn value(mut self, key: &'static str, value: Value) -> Self {
        // Writing to a string cannot fail.
        let _ = write!(self.0, ",\"{key}\":{value}");
        self
    }

    pub fn number(self, key: &'static str, number: impl Into<u64>) -> Self {
        self.value(key, number.into().into())
    }

    /// A word of the server's own: a method, the name of a rule.
    pub fn word(self, key: &'static str, word: &'static str) -> Self {
        self.value(key, word.into())
    }

    pub fn id(self, key: &'static str, id: Id) -> Self {
        self.value(key, id.to_string().into())
    }

    pub fn address(self, key: &'static str, address: SocketAddr) -> Self {
        self.value(key, address.to_string().into())
    }

    /// The pattern of the route, as the code declares it, or `null` for a path no route names.
    pub fn pattern(self, route: Option<&MatchedPath>) -> Self {
        self.value("route", route.map(MatchedPath::as_str).into())
    }

    /// A sentence of this server's own, or an address of its configuration. **Never anything a
    /// request, the identity provider or a stored text carried.**
    pub fn said(self, key: &'static str, sentence: &str) -> Self {
        self.value(key, sentence.into())
    }
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}}}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_json_object_whatever_it_is_said() {
        let line = Line::warn("sign_in_refused").said("why", "a \"quoted\"\nline").number("n", 3_u32).to_string();
        assert!(!line.contains('\n'), "{line}");
        let read: Value = serde_json::from_str(&line).unwrap();
        assert_eq!((read["level"].as_str(), read["event"].as_str()), (Some("warn"), Some("sign_in_refused")));
        assert_eq!((read["why"].as_str(), read["n"].as_u64()), (Some("a \"quoted\"\nline"), Some(3)));
    }
}
