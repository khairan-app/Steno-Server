//! Which version this is and from when. The server calls nobody to learn whether a newer one
//! exists (guarantee G1): it can only say how long ago it was built (#97).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use khairan_server_store::{TEST_HOOKS, Time};

/// The date of the sources, set by `build.rs` from `SOURCE_DATE_EPOCH` or the commit, never from
/// the clock: the same sources give the same binary. `None` when the build had neither.
pub fn built_at() -> Option<Time> {
    let seconds = env!("KHAIRAN_BUILD_EPOCH").parse::<i64>().ok()?;
    Some(Time::from_millis(seconds.checked_mul(1000)?))
}

/// The line of the `version` command. A program built with what the tests need says so: `.github/workflows` refuse it.
pub fn line() -> String {
    let date = built_at().and_then(|built| built.rfc3339().get(..10).map(str::to_owned));
    let date = date.map_or_else(|| "build date unknown".to_owned(), |date| format!("built from sources of {date}"));
    let hooks = if TEST_HOOKS { ", with the hooks of its tests: not to be installed" } else { "" };
    format!("khairan-server {}, {date}{hooks}", env!("CARGO_PKG_VERSION"))
}

/// Whether the sources are more than `days` old at `now`. Never without a date of both.
pub(crate) fn older_than(built: Option<Time>, now: SystemTime, days: Option<u32>) -> bool {
    let (Some(built), Some(days)) = (built, days) else { return false };
    let built = UNIX_EPOCH + Duration::from_millis(u64::try_from(built.millis()).unwrap_or_default());
    now.duration_since(built).is_ok_and(|age| age > Duration::from_secs(u64::from(days) * 24 * 3600))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_is_told_from_the_two_dates_and_what_was_set_alone() {
        let built = Some(Time::from_millis(0));
        let day = |n: u64| UNIX_EPOCH + Duration::from_secs(n * 24 * 3600);
        assert!(!older_than(built, day(30), Some(30)));
        assert!(older_than(built, day(31), Some(30)));
        assert!(!older_than(built, day(10_000), None));
        assert!(!older_than(None, day(10_000), Some(1)));
    }
}
