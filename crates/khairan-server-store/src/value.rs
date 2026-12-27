//! The few values everything is made of: ids, times, hashes.

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use sha2::{Digest, Sha256};

use crate::Error;

/// A random UUID. It is all that leaves a caller's hands about an object: never a name.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Id([u8; 16]);

impl Id {
    pub fn random() -> Result<Self, Error> {
        let mut bytes: [u8; 16] = random()?;
        // Version 4, variant of RFC 9562: the app reads these as UUIDs.
        bytes[6] = bytes[6] & 0x0f | 0x40;
        bytes[8] = bytes[8] & 0x3f | 0x80;
        Ok(Self(bytes))
    }

    /// Reads an id that comes from outside, in its one form: lowercase, with hyphens.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 36 {
            return None;
        }
        let groups: Vec<&str> = text.split('-').collect();
        if !groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12]) {
            return None;
        }
        unhex(&groups.concat()).map(Self)
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digits = hex(&self.0);
        let group = |range| digits.get(range).ok_or(fmt::Error);
        write!(f, "{}-{}-{}-{}-{}", group(0..8)?, group(8..12)?, group(12..16)?, group(16..20)?, group(20..32)?)
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl ToSql for Id {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        a.assign_transient_text(self.to_string())
    }
}

impl FromSql for Id {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Self::parse(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

/// A moment in UTC, in milliseconds since 1970: the one form times are stored in. The clock is
/// always passed in by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Time(i64);

impl Time {
    pub fn from_millis(millis: i64) -> Self {
        Self(millis)
    }

    pub fn millis(self) -> i64 {
        self.0
    }

    /// The system clock. A clock set before 1970 reads as 1970: every token is then still valid,
    /// which only a host in that state could cause.
    pub fn now() -> Self {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self(i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
    }

    pub(crate) fn plus(self, duration: Duration) -> Self {
        Self(self.0.saturating_add(i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)))
    }

    pub(crate) fn minus(self, duration: Duration) -> Self {
        Self(self.0.saturating_sub(i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)))
    }
}

impl ToSql for Time {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        a.assign_int(self.0)
    }
}

impl FromSql for Time {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        value.as_i64().map(Self)
    }
}

/// The SHA-256 of a stored file: its name, and what its `etag` is made of.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileHash([u8; 32]);

impl FileHash {
    pub(crate) fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }
}

impl fmt::Display for FileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

impl fmt::Debug for FileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl ToSql for FileHash {
    fn to_sql(&self, a: Assign<'_>) -> rusqlite::Result<()> {
        a.assign_transient_text(self.to_string())
    }
}

impl FromSql for FileHash {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        unhex(value.as_str()?).map(Self).ok_or(FromSqlError::InvalidType)
    }
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
    Ok(bytes)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().flat_map(|b| [b >> 4, b & 15]).filter_map(|n| char::from_digit(u32::from(n), 16)).collect()
}

/// Exactly `2 * N` lowercase hex digits, or nothing.
pub(crate) fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digit = |d: u8| match d {
        b'0'..=b'9' => Some(d - b'0'),
        b'a'..=b'f' => Some(d - b'a' + 10),
        _ => None,
    };
    let text = text.as_bytes();
    if text.len() != 2 * N {
        return None;
    }
    let mut bytes = [0; N];
    for (byte, [high, low]) in bytes.iter_mut().zip(text.as_chunks::<2>().0) {
        *byte = digit(*high)? << 4 | digit(*low)?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_a_version_4_uuid_read_in_one_form_only() {
        let id = Id::random().unwrap();
        let text = id.to_string();
        assert_eq!(Id::parse(&text), Some(id));
        assert_eq!((text.len(), &text[14..15]), (36, "4"));
        assert!("89ab".contains(&text[19..20]));
        let given = "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21";
        assert_eq!(Id::parse(given).map(|id| id.to_string()).as_deref(), Some(given));
        for other in [
            "6B1F0C9E-2F4A-4C55-9A51-0A9D7E3B4C21",
            "6b1f0c9e2f4a4c559a510a9d7e3b4c21",
            "6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c2",
            "6b1f0c9e-2f4a-4c559-a51-0a9d7e3b4c21",
            "{6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c}",
            "",
        ] {
            assert_eq!(Id::parse(other), None, "{other}");
        }
    }
}
