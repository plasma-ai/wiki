//! The values the binary reads from its environment.

use std::env;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::io;
use std::ops::Range;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::LazyLock;

use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::time;
use wiki_pytext::unicode;

/// The one form `WIKI_FREEZE_TIME` takes, as v1 states it: an RFC 3339
/// date-time with a capital `T` and `Z`, no leap second, and at most the
/// microseconds of the clock it replaces.
pub(crate) static PINNED_INSTANT: LazyLock<Pattern> = LazyLock::new(|| {
    let text = concat!(
        r"[0-9]{4}-[0-9]{2}-[0-9]{2}",
        r"T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]{1,6})?",
        r"(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])",
    );
    Pattern::new(text, Flags::default()).expect("the gateway should compile the pinned instant")
});

/// The UTC years a `WIKI_FREEZE_TIME` instant may fall in: a zone shifts an
/// instant by under a day, so every rendering stays within the years 1000 to
/// 9999, where the calendar holds it and `%Y` is four digits.
const PINNED_YEARS: RangeInclusive<i64> = 1001..=9998;

/// Seconds in a day.
const DAY: i64 = 86_400;

/// The environment, read once at startup.
#[derive(Debug)]
pub(crate) struct Config {
    /// The user's home directory, when `HOME` names one, which `install`
    /// reads.
    pub(crate) home: Option<PathBuf>,
    /// The user's home directory as Python's `expanduser` reads `~`, which
    /// the resolution of a wiki's root reads: `HOME`, even empty, or the
    /// user's entry in the user database where `HOME` is not set.
    pub(crate) user_home: Option<PathBuf>,
    /// The user's config home, when `WIKI_CONFIG_DIR` names one in place of
    /// `.wiki` in the home directory.
    pub(crate) config_dir: Option<PathBuf>,
    /// The file the identity record is appended to, when `WIKI_TRACE` names
    /// one.
    pub(crate) trace: Option<PathBuf>,
    /// The folders a named zone's file is looked for in, as v1's `zoneinfo`
    /// reads them from `PYTHONTZPATH`.
    pub(crate) tzpath: Vec<PathBuf>,
    /// The folder for temporary files, which `TMPDIR` names.
    pub(crate) temp: PathBuf,
    /// The working folder, which a relative path is read from, or the error
    /// of its read: Python reads it only when it resolves such a path, so a
    /// command that resolves none runs in a folder that is gone, and one
    /// that resolves one prints the error's own text.
    pub(crate) cwd: Result<PathBuf, io::Error>,
    /// The value of `WIKI_FREEZE_TIME`, which [`Config::pinned_now`] judges
    /// as each command starts, as v1 does.
    pub(crate) freeze_time: Option<OsString>,
}

impl Config {
    /// Reads the environment variables the binary uses, and the working
    /// folder.
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the one place that reads the environment and the working folder"
    )]
    pub(crate) fn from_env() -> Self {
        Self {
            home: env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(PathBuf::from),
            // NOTE: On Unix, std reads `HOME` as Python does, and falls back
            // to `getpwuid_r` for the user's own entry as Python falls back
            // to `pwd.getpwuid`.
            user_home: env::home_dir(),
            config_dir: env::var_os("WIKI_CONFIG_DIR")
                .filter(|config_dir| !config_dir.is_empty())
                .map(PathBuf::from),
            trace: env::var_os("WIKI_TRACE")
                .filter(|trace| !trace.is_empty())
                .map(PathBuf::from),
            tzpath: time::tzpath(env::var_os("PYTHONTZPATH").as_deref()),
            temp: env::temp_dir(),
            cwd: env::current_dir(),
            freeze_time: env::var_os("WIKI_FREEZE_TIME"),
        }
    }

    /// Returns the instant `WIKI_FREEZE_TIME` fixes the clock at, in seconds
    /// since the epoch, or `None` where it is unset or holds only white
    /// space. The seconds are those of the instant's own; a fraction of one
    /// changes no stamp.
    ///
    /// # Errors
    ///
    /// Returns [`PinnedClockError`] for a value that is no RFC 3339 instant
    /// of [`PINNED_INSTANT`]'s form, names no date of the calendar, or falls
    /// outside [`PINNED_YEARS`] in UTC.
    pub(crate) fn pinned_now(&self) -> Result<Option<i64>, PinnedClockError> {
        let Some(value) = &self.freeze_time else {
            return Ok(None);
        };
        // NOTE: Python decodes the environment with `surrogateescape`, so a
        // value that is no UTF-8 holds a surrogate for each byte it cannot
        // decode, which no instant holds and its `repr` writes as `\udcXX`.
        let Some(value) = value.to_str() else {
            return Err(PinnedClockError {
                value: undecoded_repr(value),
            });
        };
        let value = text::strip(value);
        if value.is_empty() {
            return Ok(None);
        }
        let refused = || PinnedClockError {
            value: repr::py_repr(value),
        };
        // NOTE: The pattern fixes the form, and v1 then reads the value with
        // `datetime.fromisoformat`, which leaves only the calendar to judge.
        if PINNED_INSTANT.fullmatch(value).is_none() {
            return Err(refused());
        }
        let instant = utc_seconds(value).ok_or_else(refused)?;
        let first = days_from_civil(*PINNED_YEARS.start(), 1, 1) * DAY;
        let past = days_from_civil(*PINNED_YEARS.end() + 1, 1, 1) * DAY;
        if !(first..past).contains(&instant) {
            return Err(refused());
        }
        Ok(Some(instant))
    }
}

/// The refusal of a `WIKI_FREEZE_TIME` that is no instant v1 takes.
///
/// Its text is v1's, which names the value by its `repr`.
#[derive(Debug, thiserror::Error)]
#[error(
    "WIKI_FREEZE_TIME must be an RFC 3339 instant in the UTC years {} to {}, like 2026-01-02T03:04:05Z, got {value}.",
    PINNED_YEARS.start(),
    PINNED_YEARS.end()
)]
pub(crate) struct PinnedClockError {
    /// The `repr` of the value, as v1 reads it.
    value: String,
}

/// Returns the instant, in seconds since the epoch, that `value` names in the
/// form of [`PINNED_INSTANT`], or `None` where its date is not one of the
/// calendar.
fn utc_seconds(value: &str) -> Option<i64> {
    let number = |digits: Range<usize>| {
        value[digits]
            .bytes()
            .fold(0, |number, digit| number * 10 + i64::from(digit - b'0'))
    };
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    if !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    let local = days_from_civil(year, month, day) * DAY
        + number(11..13) * 3600
        + number(14..16) * 60
        + number(17..19);
    // The offset ends the text: `Z`, or a sign, the hours and the minutes.
    if value.ends_with('Z') {
        return Some(local);
    }
    let at = value.len() - 6;
    let offset = number(at + 1..at + 3) * 3600 + number(at + 4..at + 6) * 60;
    Some(if &value[at..=at] == "-" {
        local + offset
    } else {
        local - offset
    })
}

/// Returns the `repr` Python writes for a value of the environment that is
/// no UTF-8, once it is stripped: each byte that does not decode is the
/// surrogate `surrogateescape` reads it as.
fn undecoded_repr(value: &OsStr) -> String {
    let mut points = Vec::new();
    for chunk in value.as_encoded_bytes().utf8_chunks() {
        points.extend(chunk.valid().chars().map(u32::from));
        points.extend(chunk.invalid().iter().map(|&byte| 0xDC00 + u32::from(byte)));
    }
    let space =
        |point: &u32| char::from_u32(*point).is_some_and(|c| unicode::WHITESPACE.contains(c));
    let start = points
        .iter()
        .position(|point| !space(point))
        .unwrap_or(points.len());
    let end = points
        .iter()
        .rposition(|point| !space(point))
        .map_or(start, |last| last + 1);
    repr::py_repr_code_points(points[start..end].iter().copied())
}

/// Returns the number of days in `month` of `year`, in the Gregorian
/// calendar.
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0) && ((year % 100 != 0) || (year % 400 == 0)) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Returns the days from 1970-01-01 to a date of the Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    // NOTE: The year is counted from March, so the leap day ends it, and in
    // eras of 400 years, which the calendar repeats.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
