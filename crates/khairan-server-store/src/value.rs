//! The few values everything is made of: ids, times, hashes.

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use sha2::{Digest, Sha256};

use crate::Error;

/// A random UUID. It is all that leaves a caller's hands about an object: never a name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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

    /// The one form the API writes times in: RFC 3339, in UTC, with milliseconds only when there
    /// are some.
    pub fn rfc3339(self) -> String {
        let (days, millis) = (self.0.div_euclid(86_400_000), self.0.rem_euclid(86_400_000));
        // Howard Hinnant's civil_from_days: years that start in March make February the last month.
        let day = days + 719_468;
        let (era, day_of_era) = (day.div_euclid(146_097), day.rem_euclid(146_097));
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_from_march = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
        let month = if month_from_march < 10 { month_from_march + 3 } else { month_from_march - 9 };
        let year = year_of_era + era * 400 + i64::from(month <= 2);

        let (hours, minutes, seconds) = (millis / 3_600_000, millis / 60_000 % 60, millis / 1000 % 60);
        let fraction = match millis % 1000 {
            0 => String::new(),
            some => format!(".{some:03}"),
        };
        format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{seconds:02}{fraction}Z")
    }

    /// The moment an RFC 3339 text says, in any time zone, cut to the millisecond. `None` for
    /// anything else.
    pub fn from_rfc3339(text: &str) -> Option<Self> {
        let number = |digits: &str| -> Option<i64> { digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().ok()).flatten() };
        let (date, rest) = (text.get(..10)?, text.get(10..)?);
        let (year, month, day) = (number(date.get(..4)?)?, number(date.get(5..7)?)?, number(date.get(8..)?)?);
        let rest = rest.strip_prefix(['T', 't', ' '])?;
        let (time, rest) = (rest.get(..8)?, rest.get(8..)?);
        let (hour, minute, second) = (number(time.get(..2)?)?, number(time.get(3..5)?)?, number(time.get(6..)?)?);
        let separated = [&date[4..5], &date[7..8]] == ["-"; 2] && [&time[2..3], &time[5..6]] == [":"; 2];
        let (fraction, zone) = match rest.strip_prefix('.') {
            Some(rest) => rest.split_at(rest.find(|c: char| !c.is_ascii_digit()).filter(|digits| *digits > 0)?),
            None => ("", rest),
        };
        let offset = if matches!(zone, "Z" | "z") {
            0
        } else {
            let (hours, minutes) = zone.get(1..)?.split_once(':').filter(|(hours, minutes)| hours.len() == 2 && minutes.len() == 2)?;
            let minutes = number(hours).filter(|hours| *hours <= 23)? * 60 + number(minutes).filter(|minutes| *minutes <= 59)?;
            match zone.as_bytes().first()? {
                b'+' => minutes,
                b'-' => -minutes,
                _ => return None,
            }
        };
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            2 => 28 + i64::from(leap),
            4 | 6 | 9 | 11 => 30,
            1..=12 => 31,
            _ => return None,
        };
        // A leap second is the last one of its minute: no day here has one more.
        let valid = separated && (1..=days).contains(&day) && hour <= 23 && minute <= 59 && second <= 60;
        // Howard Hinnant's days_from_civil, the other way round from `rfc3339`.
        let year = year - i64::from(month <= 2);
        let (era, year_of_era) = (year.div_euclid(400), year.rem_euclid(400));
        let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
        let days = era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year - 719_468;
        let seconds = days * 86_400 + hour * 3600 + (minute - offset) * 60 + second.min(59);
        let millis = fraction.bytes().chain(*b"000").take(3).fold(0, |millis, digit| millis * 10 + i64::from(digit - b'0'));
        valid.then_some(Self(seconds * 1000 + millis))
    }

    /// The day alone, in UTC, as `2026-03-03`.
    pub fn day(self) -> String {
        let mut day = self.rfc3339();
        day.truncate(10);
        day
    }

    pub fn plus(self, duration: Duration) -> Self {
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
    /// Also how the server makes the `etag` of what is not a stored file.
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    /// For bytes hashed a piece at a time.
    pub(crate) fn from_digest(digest: [u8; 32]) -> Self {
        Self(digest)
    }

    /// The name the server gives a file, read back.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        unhex(text).map(Self)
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

/// Characters that break a line or change how the rest of it reads.
pub fn is_unclean(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// A name from outside as it is kept and shown: one line of `most` characters at most, holding
/// nothing [`is_unclean`] names. Empty when there was nothing else.
pub fn cleaned(text: &str, most: usize) -> String {
    let visible: String = text
        .chars()
        .filter(|c| c.is_whitespace() || c.is_control() || !is_unclean(*c))
        .map(|c| if c.is_control() || c.is_whitespace() { ' ' } else { c })
        .collect();
    let words: Vec<&str> = visible.split_whitespace().collect();
    words.join(" ").chars().take(most).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_written_as_rfc_3339() {
        for (millis, written) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400_000, "2000-02-29T00:00:00Z"),
            (1_797_000_000_000, "2026-12-11T14:40:00Z"),
            (4_102_444_799_007, "2099-12-31T23:59:59.007Z"),
            (-1, "1969-12-31T23:59:59.999Z"),
        ] {
            assert_eq!(Time::from_millis(millis).rfc3339(), written);
        }
    }

    #[test]
    fn a_time_is_read_from_rfc_3339_in_any_zone() {
        for (written, millis) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-02-29T00:00:00Z", 951_782_400_000),
            ("2026-12-11T14:40:00Z", 1_797_000_000_000),
            ("2026-12-11t15:40:00+01:00", 1_797_000_000_000),
            ("2026-12-11 09:10:00-05:30", 1_797_000_000_000),
            ("2026-12-11T14:40:00.5z", 1_797_000_000_500),
            ("2026-12-11T14:40:00.0079999999999999999999999999999999Z", 1_797_000_000_007),
            ("2016-12-31T23:59:60Z", 1_483_228_799_000),
            ("0000-01-01T00:00:00Z", -62_167_219_200_000),
            ("2100-03-01T00:00:00Z", 4_107_542_400_000),
        ] {
            assert_eq!(Time::from_rfc3339(written), Some(Time(millis)), "{written}");
        }
        for day in -400_000..400_000 {
            let time = Time(day * 86_400_000 + 1_234);
            if (0..=9999).contains(&time.rfc3339().split('-').next().unwrap().parse().unwrap_or(-1)) {
                assert_eq!(Time::from_rfc3339(&time.rfc3339()), Some(time));
            }
        }
        for other in [
            "",
            "2026-12-11",
            "2026-12-11T14:40Z",
            "2026-12-11T14:40:00",
            "2026-12-11T14:40:00.Z",
            "2026-12-11T14:40:00+1:00",
            "2026-12-11T14:40:00+0100",
            "2026-12-11T14:40:00+24:00",
            "2026-12-11T14:40:00Z ",
            "2026-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-00-01T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2026-12-11T24:00:00Z",
            "2026-12-11T14:60:00Z",
            "2026/12/11T14:40:00Z",
            "+026-12-11T14:40:00Z",
            "2026-12-11T14:40:00é1:00",
            "é026-12-11T14:40:00Z",
        ] {
            assert_eq!(Time::from_rfc3339(other), None, "{other}");
        }
    }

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
