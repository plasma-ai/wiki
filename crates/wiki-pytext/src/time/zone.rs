//! The zone a timestamp is written in: UTC, or a zone of `zoneinfo`, built
//! from its file.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::str;

use jiff::Timestamp;
use jiff::tz::Offset;
use jiff::tz::TimeZone;

use crate::time::datetime::CYCLE;

/// The search path the oracle's interpreter is built with, `sysconfig`'s
/// `TZPATH`, which is CPython's default on both hosts it runs on.
const DEFAULT_TZPATH: &str =
    "/usr/share/zoneinfo:/usr/lib/zoneinfo:/usr/share/lib/zoneinfo:/etc/zoneinfo";

/// The bytes of a TZif header, which ends in the six counts of its block.
const HEADER: usize = 44;

/// The seconds of a day, which an offset from UTC or from standard time
/// stays short of in Python's `datetime`.
const SECONDS_IN_A_DAY: i64 = 86_400;

/// The seconds of a year of 365 days, the shorter one.
const SECONDS_IN_A_YEAR: i64 = 365 * SECONDS_IN_A_DAY;

/// The days of each month of a year of 365 days.
const DAYS_IN_MONTH: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// The time the two dates of a rule of daylight time stay from each other
/// and from either end of the year, for `zoneinfo` to give each instant the
/// type jiff gives it: three days. The local year and the year in UTC differ
/// only within an offset of the end of a year, and an offset of jiff stays
/// short of 26 hours.
const RULE_MARGIN: i64 = 3 * SECONDS_IN_A_DAY;

/// The last instant Python's `datetime` holds, the last second of 9999 in
/// UTC: `fromtimestamp` refuses a later one before it asks the zone.
const LAST_INSTANT: i64 = 253_402_300_799;

/// The time after the last transition of a zone file within which the
/// first change of its rule is read otherwise by `zoneinfo`: four days.
/// Past the last transition `zoneinfo` takes an instant's type from the
/// rule, but writes the offset of a local time up to the last transition's
/// wall-clock time by its table of transitions, and may read a repeated
/// hour of the rule at the fold of the type before that transition. A
/// change later than two offsets, each short of 26 hours, and a repeated
/// hour, short of a day, after the last transition is past both.
const TRANSITION_MARGIN: i64 = 4 * SECONDS_IN_A_DAY;

/// The zone an aware datetime of v1 is in, the `tzinfo` v1 gives it: UTC, or
/// a zone of `zoneinfo`.
#[derive(Debug, Clone)]
pub struct TzInfo {
    zone: TimeZone,
}

impl TzInfo {
    /// UTC, Python's `datetime.UTC`.
    pub const UTC: Self = Self {
        zone: TimeZone::UTC,
    };

    /// Returns the zone of the key `key`, as `zoneinfo.ZoneInfo(key)` finds
    /// it on the search path `tzpath`: the file of that name in the first
    /// folder that holds one, read as the TZif data it holds.
    ///
    /// A key is a relative path that `os.path.normpath` leaves as it is and
    /// that stays inside the folder it is joined to, as `zoneinfo` checks it:
    /// no part of it is empty, `.` or `..`, but for a key that opens with
    /// `../_/`, which `zoneinfo`'s check reads as leaving its own stand-in
    /// for that folder, `_`, and coming back to it.
    ///
    /// # Errors
    ///
    /// Returns [`ZoneInfoError::InvalidKey`] for a key `zoneinfo` refuses,
    /// [`ZoneInfoError::NotFound`] for a key no folder holds a file of,
    /// [`ZoneInfoError::Unreadable`] for a file that does not read,
    /// [`ZoneInfoError::InvalidFile`] for one that holds no TZif data as
    /// `zoneinfo` reads its headers, [`ZoneInfoError::Unsupported`] for one
    /// `zoneinfo` reads otherwise than RFC 8536 in a way the engine does not
    /// follow, and [`ZoneInfoError::Unparsed`] for one jiff refuses, such as
    /// one shorter than its headers count. [`ZoneInfoError::Damaged`] guards
    /// the engine's own read of data jiff has read.
    pub fn zoneinfo(key: &str, tzpath: &[PathBuf]) -> Result<Self, ZoneInfoError> {
        if !is_key(key) {
            return Err(ZoneInfoError::InvalidKey {
                key: key.to_owned(),
            });
        }
        let path = tzpath
            .iter()
            .map(|folder| folder.join(key))
            .find(|path| path.is_file())
            .ok_or_else(|| ZoneInfoError::NotFound {
                key: key.to_owned(),
            })?;
        let data = fs::read(&path).map_err(|source| ZoneInfoError::Unreadable {
            path: path.clone(),
            source,
        })?;
        match headers(&data) {
            Headers::None => return Err(ZoneInfoError::InvalidFile { path }),
            Headers::Otherwise => return Err(ZoneInfoError::Unsupported { path }),
            Headers::Jiff => {}
        }
        let zone = TimeZone::tzif(key, &data).map_err(|source| ZoneInfoError::Unparsed {
            path: path.clone(),
            source,
        })?;
        let read = reading(&data).ok_or_else(|| ZoneInfoError::Damaged { path: path.clone() });
        let zone = match read? {
            Reading::Rfc => zone,
            Reading::Last(offset) => TimeZone::fixed(offset),
            Reading::Otherwise => return Err(ZoneInfoError::Unsupported { path }),
        };
        Ok(Self { zone })
    }

    /// Returns the zone, for the offset from UTC at an instant.
    pub(crate) fn zone(&self) -> &TimeZone {
        &self.zone
    }
}

/// How `zoneinfo` reads a zone file, beside RFC 8536, which jiff follows.
#[derive(Debug, Clone, Copy)]
enum Reading {
    /// As RFC 8536 does.
    Rfc,
    /// As the one offset of its last local time type at every instant.
    Last(Offset),
    /// Otherwise, in a way the engine does not follow.
    Otherwise,
}

/// The reason `zoneinfo` gives no zone for a key.
#[derive(Debug, thiserror::Error)]
pub enum ZoneInfoError {
    /// The key is no relative path `zoneinfo` takes.
    #[error("no zone has the key {key:?}")]
    InvalidKey {
        /// The key.
        key: String,
    },
    /// No folder of the search path holds a file of the key.
    #[error("no folder of the search path holds a zone file named {key:?}")]
    NotFound {
        /// The key.
        key: String,
    },
    /// The file of the key does not read. `zoneinfo` raises the `OSError` of
    /// the read, which v1 does not catch, so v1 prints Python's own error and
    /// not the line of a zone it does not know.
    #[error("cannot read the zone file {path:?}")]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// The error of the read.
        #[source]
        source: io::Error,
    },
    /// The file of the key holds no TZif data as `zoneinfo` reads its
    /// headers: a header opens with no TZif magic, or its version byte is
    /// neither NUL nor an ASCII digit, which `int` refuses. `zoneinfo`
    /// raises a `ValueError`, which v1 reads as a zone it does not know.
    #[error("the file {path:?} holds no zone")]
    InvalidFile {
        /// The file.
        path: PathBuf,
    },
    /// The file of the key holds TZif data jiff refuses, which `zoneinfo`
    /// may read, so the engine refuses it: such as a rule in its footer that
    /// gives another offset than its last transition, a name of fewer than
    /// three letters in that rule, an offset of 26 hours or more, or no
    /// abbreviation at all.
    #[error("the file {path:?} holds TZif data the engine does not read")]
    Unparsed {
        /// The file.
        path: PathBuf,
        /// What jiff refuses the data for.
        #[source]
        source: jiff::Error,
    },
    /// The file of the key holds data jiff reads, which the engine's own read
    /// of it, for how `zoneinfo` reads it, finds shorter than its headers
    /// count or with a rule in its footer that it does not parse. jiff
    /// refuses both first, as [`ZoneInfoError::Unparsed`], so this guards
    /// the engine's second read alone.
    #[error("the file {path:?} does not read a second time")]
    Damaged {
        /// The file.
        path: PathBuf,
    },
    /// The file of the key is one `zoneinfo` reads otherwise than RFC 8536,
    /// in a way the engine does not follow, so the engine refuses it. Its
    /// first header is of version 1 by the digit `1`, where `zoneinfo` reads
    /// the first block and jiff the second; or its second header is of a
    /// version below 2 and a rule follows the second block, which `zoneinfo`
    /// does not read and jiff does. Its first local time type is daylight
    /// time, and a later type that is not
    /// has another offset: `zoneinfo` gives that later type's offset to an
    /// instant before the first transition, and the first type's to the
    /// local time it writes near that transition. A transition sets the clock
    /// back by more than the time since the one before it, or two in a row
    /// set it back and the local times the first repeats reach the smaller
    /// wall-clock time of the second: `zoneinfo` finds an instant's type by
    /// the instant and the offset it writes by the local time, in a table
    /// that then finds another type. Or a daylight type is a day or more from
    /// standard time, by the transitions around it: `zoneinfo` fails at each
    /// instant of that type. Or the instant of a transition is below the one
    /// before it: `zoneinfo` bisects the instants for an instant's type, and
    /// finds another than jiff's search. Or the rule of its footer has
    /// daylight time, and a date of it is a zero-based day, which `zoneinfo`
    /// reads one day early, or `J59`, which it reads as 29 February in a
    /// leap year; or daylight time is a day or more from standard time,
    /// where `zoneinfo` fails at each instant of it; or the two dates are
    /// within three days of each other or of an end of the year in some
    /// year, where `zoneinfo` takes an instant's type from the dates of its
    /// year in UTC and its offset from those of its local year. Or the rule
    /// first changes the clock within four days of the last transition:
    /// `zoneinfo` writes the offset of a local time up to that transition's
    /// wall-clock time by its table of transitions, not by the rule. Or a
    /// transition comes after 9599-12-30T22:00:00Z, 400 years before jiff's
    /// last instant, where the engine reads an instant past that last one:
    /// it would give such an instant the type before the transition, where
    /// `zoneinfo` gives the type after it. Or a transition comes more than
    /// `i64::MAX` seconds before the last second of 9999: `zoneinfo` adds an
    /// offset to it and subtracts it from an instant in 64 bits, which wrap,
    /// so it writes another offset than the instant's. No file of the IANA
    /// database is such.
    #[error("the file {path:?} holds a zone that zoneinfo reads otherwise than RFC 8536")]
    Unsupported {
        /// The file.
        path: PathBuf,
    },
}

/// Returns the folders `zoneinfo` looks for the file of a zone in, in order:
/// the absolute paths of `variable`, the value of `PYTHONTZPATH`, split at
/// each `:`, or those of the interpreter's build where it is not set.
pub fn tzpath(variable: Option<&OsStr>) -> Vec<PathBuf> {
    let value = variable.unwrap_or_else(|| OsStr::new(DEFAULT_TZPATH));
    env::split_paths(value)
        .filter(|folder| folder.is_absolute())
        .collect()
}

/// Returns whether `zoneinfo` takes `key` as the key of a zone.
fn is_key(key: &str) -> bool {
    if key.starts_with('/') {
        return false;
    }
    let mut parts = key.split('/');
    // NOTE: `zoneinfo` resolves a key against a folder named `_` to see that
    // it stays inside, so `../_/` leaves that folder and comes back to it.
    if key.starts_with("../_/") {
        parts.nth(1);
    }
    parts.all(|part| !matches!(part, "" | "." | ".."))
}

/// What `zoneinfo` makes of the headers of TZif data, beside jiff, which
/// reads the second block and its footer for any version byte but NUL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Headers {
    /// No TZif data.
    None,
    /// Another block than jiff reads, or no footer where jiff reads a rule.
    Otherwise,
    /// What jiff reads, as far as the data holds it.
    Jiff,
}

/// Returns what `zoneinfo` makes of the headers of the data `data`, read as
/// `_TZifHeader.from_file` reads each, before any of the data after them.
/// The version of a header is 1 for a NUL byte and the digit for an ASCII
/// digit, and `int` refuses any other byte. A first header of version 1 has
/// `zoneinfo` read the first block with no footer; any other has it read
/// the second block, and the footer after it where the second header is of
/// version 2 or later.
fn headers(data: &[u8]) -> Headers {
    let Some(first) = version(data, 0) else {
        return Headers::None;
    };
    if first == 1 {
        return if data.get(4) == Some(&0) {
            Headers::Jiff
        } else {
            Headers::Otherwise
        };
    }
    // NOTE: Where the first header's counts do not read, or pass what
    // `zoneinfo` reads as a signed count, it never finds the second header
    // where jiff looks for it, and jiff refuses the data.
    let Some(second) = Counts::read(data, 0)
        .filter(Counts::signed)
        .and_then(|counts| counts.size(4))
        .and_then(|size| HEADER.checked_add(size))
    else {
        return Headers::Jiff;
    };
    let Some(later) = version(data, second) else {
        return Headers::None;
    };
    if later >= 2 {
        return Headers::Jiff;
    }
    let footer = Counts::read(data, second)
        .and_then(|counts| counts.size(8))
        .and_then(|size| second.checked_add(HEADER)?.checked_add(size));
    match footer.and_then(|footer| data.get(footer..)) {
        Some(rest) if rest.starts_with(b"\n") && !rest.starts_with(b"\n\n") => Headers::Otherwise,
        _ => Headers::Jiff,
    }
}

/// Returns the version `zoneinfo` reads from the header at `at` of `data`,
/// or `None` where no TZif magic opens it or its version byte is missing or
/// one `int` refuses.
fn version(data: &[u8], at: usize) -> Option<u8> {
    let header = data.get(at..)?;
    if !header.starts_with(b"TZif") {
        return None;
    }
    match *header.get(4)? {
        0 => Some(1),
        byte @ b'0'..=b'9' => Some(byte - b'0'),
        _ => None,
    }
}

/// Returns how `zoneinfo` reads the TZif data `data`, which jiff has read,
/// or `None` where this read finds the data shorter than its headers count
/// or a rule jiff does not read, which jiff refuses.
///
/// RFC 8536 gives the first local time type before the first transition,
/// and at every instant for data with no transition and no rule in its
/// footer. `zoneinfo` gives the first type that is not daylight time before
/// the first transition, or the first type where every type is daylight
/// time; and the last type where there is no transition and no rule. It
/// reads the block of version 1 data, and the second block of later data.
///
/// `zoneinfo` also reads four more things otherwise. It finds the offset of a
/// local time in two tables of the wall-clock times of the transitions, one
/// for each fold, which hold each transition at the larger and at the
/// smaller of the offsets before and after it. A transition that sets the
/// clock back by more than the time since the one before it puts a table out
/// of order, and two in a row whose repeated local times overlap have a local
/// time the first repeats looked up past the second: the offset written is
/// then another row's. It gives each daylight type an offset from
/// standard time, from the transitions around one of its own; one of a day or
/// more fails each datetime of that type. It bisects the instants of the
/// transitions for an instant's type, which finds another type than jiff
/// where an instant is below the one before it. And it reads some rules of
/// a footer otherwise, as [`rule_agrees`] gives, and a rule that changes
/// the clock within [`TRANSITION_MARGIN`] of the last transition.
///
/// The engine also refuses a transition later than 400 years before jiff's
/// last instant, since `DateTime::fromtimestamp` reads an instant past that
/// last one 400 years before; and a first transition more than `i64::MAX`
/// seconds before the last instant Python holds, where `zoneinfo`'s sums of
/// 64 bits wrap.
fn reading(data: &[u8]) -> Option<Reading> {
    let (block, time_size) = if *data.get(4)? == 0 {
        (HEADER, 4)
    } else {
        let skipped = Counts::read(data, 0)?.size(4)?;
        (HEADER.checked_add(skipped)?.checked_add(HEADER)?, 8)
    };
    let counts = Counts::read(data, block - HEADER)?;
    let times = data
        .get(block..)?
        .get(..counts.times.checked_mul(time_size)?)?;
    let indices = data.get(block + times.len()..)?.get(..counts.times)?;
    let table = data
        .get(block + times.len() + indices.len()..)?
        .get(..counts.types.checked_mul(6)?)?;
    let offset = |index: usize| {
        let bytes = table.get(index.checked_mul(6)?..)?.get(..4)?;
        Some(i32::from_be_bytes(bytes.try_into().ok()?))
    };
    let daylight = |index: usize| Some(*table.get(index.checked_mul(6)?.checked_add(4)?)? != 0);
    // NOTE: The footer follows the second block between two line breaks, and
    // a rule in it gives every offset after the last transition, or of a zone
    // with no transition.
    let rule = if time_size == 8 {
        let footer = counts.size(time_size)?.checked_add(block)?.checked_add(1)?;
        let rest = data.get(footer..)?;
        &rest[..rest
            .iter()
            .position(|&byte| byte == b'\n')
            .unwrap_or(rest.len())]
    } else {
        &[]
    };
    if !rule.is_empty() && !rule_agrees(rule)? {
        return Some(Reading::Otherwise);
    }
    if counts.times > 0 {
        let transitions: Vec<(i64, usize)> = times
            .chunks_exact(time_size)
            .zip(indices)
            .map(|(time, &index)| (instant(time), usize::from(index)))
            .collect();
        // NOTE: `zoneinfo` finds the type of an instant by bisecting the
        // instants of the transitions, and jiff by its own search, so the two
        // agree only where no instant is below the one before it.
        if transitions.windows(2).any(|pair| pair[1].0 < pair[0].0) {
            return Some(Reading::Otherwise);
        }
        // NOTE: `fromtimestamp` reads an instant past jiff's last 400 years
        // before, where a transition after that earlier instant would give
        // it the type before the transition, and `zoneinfo` gives the type
        // after it. jiff also moves a transition past its last instant to
        // that instant.
        let last = transitions.last()?.0;
        if last > Timestamp::MAX.as_second() - CYCLE {
            return Some(Reading::Otherwise);
        }
        // NOTE: `zoneinfo` adds an offset to each transition, and subtracts
        // the transition before an instant from the instant, in 64 bits: both
        // wrap for a transition more than `i64::MAX` seconds before the last
        // instant Python holds, so `zoneinfo` looks a local time up before
        // every transition, or writes the offset of the next type an hour
        // early.
        if transitions.first()?.0 <= i64::MIN + LAST_INSTANT {
            return Some(Reading::Otherwise);
        }
        // NOTE: This is the rule of `zoneinfo`'s C module, which the
        // interpreter loads. Its pure Python twin takes the type of the first
        // transition where every type is daylight time.
        let mut before = 0;
        for index in 0..counts.types {
            if !daylight(index)? {
                before = index;
                break;
            }
        }
        if offset(before)? != offset(0)? {
            return Some(Reading::Otherwise);
        }
        if !walls_agree(&transitions, offset)? {
            return Some(Reading::Otherwise);
        }
        for daylight_offset in daylight_offsets(&transitions, counts.types, offset, daylight)? {
            if daylight_offset.abs() >= SECONDS_IN_A_DAY {
                return Some(Reading::Otherwise);
            }
        }
        // NOTE: Only the rule's first change after the last transition can
        // come within the margin. The rule is read as a zone of its own,
        // since jiff's search of the file's transitions can give one at the
        // last instant again where two share it; a transition before jiff's
        // first instant is read from that first instant.
        if !rule.is_empty() {
            let rule = TimeZone::posix(str::from_utf8(rule).ok()?).ok()?;
            let after = Timestamp::from_second(last.max(Timestamp::MIN.as_second())).ok()?;
            if rule
                .following(after)
                .next()
                .is_some_and(|change| change.timestamp().as_second() - last <= TRANSITION_MARGIN)
            {
                return Some(Reading::Otherwise);
            }
        }
        return Some(Reading::Rfc);
    }
    if !rule.is_empty() {
        return Some(Reading::Rfc);
    }
    let last = offset(counts.types.checked_sub(1)?)?;
    Some(Reading::Last(Offset::from_seconds(last).ok()?))
}

/// Returns the instant a time of TZif data holds, in four or eight bytes,
/// big-endian and signed.
fn instant(bytes: &[u8]) -> i64 {
    let sign = if bytes.first().is_some_and(|&byte| byte >= 0x80) {
        0xFF
    } else {
        0
    };
    let mut wide = [sign; 8];
    wide[8 - bytes.len()..].copy_from_slice(bytes);
    i64::from_be_bytes(wide)
}

/// Returns whether the two tables of wall-clock times `zoneinfo` finds a
/// local time in give each local time the offset of its instant: each
/// transition of `transitions`, an instant and the index of its type, at the
/// larger and at the smaller of the offsets before and after it, the offset
/// before the first being type 0's, as `ts_to_local` of `zoneinfo`'s C
/// module builds them. They do where both are in order, and no transition
/// that sets the clock back follows another that does at a wall-clock time
/// below the end of the local times the other repeats: a local time the
/// first repeats is looked up in the table of the second fold, which finds
/// the type of the second. `None` where a type has no offset in the data.
fn walls_agree(
    transitions: &[(i64, usize)],
    offset: impl Fn(usize) -> Option<i32>,
) -> Option<bool> {
    let mut last: Option<[i128; 2]> = None;
    let mut previous = 0;
    let mut set_back = false;
    for &(time, index) in transitions {
        let (one, other) = (offset(previous)?, offset(index)?);
        let walls = [
            i128::from(time) + i128::from(one.max(other)),
            i128::from(time) + i128::from(one.min(other)),
        ];
        if last.is_some_and(|last| (walls[0] < last[0]) || (walls[1] < last[1])) {
            return Some(false);
        }
        let sets_back = one > other;
        if set_back && sets_back && last.is_some_and(|last| last[0] > walls[1]) {
            return Some(false);
        }
        last = Some(walls);
        previous = index;
        set_back = sets_back;
    }
    Some(true)
}

/// Returns the offsets from standard time, in seconds, that `zoneinfo`
/// gives the daylight types of `types` that `transitions` find one for, as
/// `utcoff_to_dstoff` of its C module computes them: at the first transition
/// to the type after the first transition, its offset less that of the type
/// before it where that is standard time, or else, for any type but the
/// last, less that of the type after it where that is. `zoneinfo` gives an
/// hour to a daylight type no transition finds one for. `None` where a type
/// has no offset in the data.
fn daylight_offsets(
    transitions: &[(i64, usize)],
    types: usize,
    offset: impl Fn(usize) -> Option<i32>,
    daylight: impl Fn(usize) -> Option<bool>,
) -> Option<Vec<i64>> {
    let mut offsets: Vec<(usize, i64)> = Vec::new();
    for (at, &(_, index)) in transitions.iter().enumerate().skip(1) {
        if !daylight(index)? || offsets.iter().any(|&(known, _)| known == index) {
            continue;
        }
        let own = i64::from(offset(index)?);
        let (_, before) = transitions[at - 1];
        let mut found = 0;
        if !daylight(before)? {
            found = own - i64::from(offset(before)?);
        }
        if found == 0
            && index + 1 < types
            && let Some(&(_, after)) = transitions.get(at + 1)
        {
            if daylight(after)? {
                continue;
            }
            found = own - i64::from(offset(after)?);
        }
        if found != 0 {
            offsets.push((index, found));
        }
    }
    Some(offsets.into_iter().map(|(_, found)| found).collect())
}

/// Returns whether `zoneinfo` gives each instant the offset jiff gives it by
/// the rule `rule`, the text of a footer, as POSIX writes the `TZ` variable.
/// `None` where it is no such rule, which jiff refuses too.
///
/// They agree on a rule of standard time alone. `zoneinfo`'s C module reads
/// a rule of daylight time otherwise in four ways: it reads a zero-based day
/// `n` one day early, and `J59` as 29 February in a leap year; it fails at
/// each instant of daylight time a day or more from standard time; and it
/// finds the type of an instant by the dates of its year in UTC, and the
/// offset it writes by those of its local year, which give another type
/// where the two dates change order between years or lie next to an end of
/// the year. So both dates must be `Mm.w.d`, or `Jn` other than `J59`,
/// daylight time less than a day from standard time, and the two dates more
/// than [`RULE_MARGIN`] from each other and from either end of the year, in
/// every year.
fn rule_agrees(rule: &[u8]) -> Option<bool> {
    let mut text = rule;
    abbreviation(&mut text)?;
    let standard = -clock(&mut text, 2)?;
    if text.is_empty() {
        return Some(true);
    }
    abbreviation(&mut text)?;
    // NOTE: POSIX writes an offset west of UTC, and daylight time is an hour
    // east of standard time where the rule gives no offset for it.
    let daylight = if text.starts_with(b",") {
        standard + 3_600
    } else {
        -clock(&mut text, 2)?
    };
    let mut spans = [None; 2];
    for span in &mut spans {
        text = text.strip_prefix(b",")?;
        *span = date(&mut text)?;
    }
    if !text.is_empty() {
        return None;
    }
    let [Some(start), Some(end)] = spans else {
        return Some(false);
    };
    let inside = |[earliest, latest]: [i64; 2]| {
        (earliest > RULE_MARGIN) && (latest < SECONDS_IN_A_YEAR - RULE_MARGIN)
    };
    let apart = (start[1] + RULE_MARGIN < end[0]) || (end[1] + RULE_MARGIN < start[0]);
    Some(((daylight - standard).abs() < SECONDS_IN_A_DAY) && inside(start) && inside(end) && apart)
}

/// Reads an abbreviation of a rule from the front of `text`: letters, or
/// any text between `<` and `>`.
fn abbreviation(text: &mut &[u8]) -> Option<()> {
    let length = if text.starts_with(b"<") {
        text.iter().position(|&byte| byte == b'>')? + 1
    } else {
        text.iter()
            .take_while(|byte| byte.is_ascii_alphabetic())
            .count()
    };
    if length == 0 {
        return None;
    }
    *text = &text[length..];
    Some(())
}

/// Reads a time of a rule from the front of `text`, `[+-]h[:mm[:ss]]` with
/// at most `digits` digits of hours, in seconds.
fn clock(text: &mut &[u8], digits: usize) -> Option<i64> {
    let sign = if text.starts_with(b"-") { -1 } else { 1 };
    if let Some(rest) = text.strip_prefix(b"-").or_else(|| text.strip_prefix(b"+")) {
        *text = rest;
    }
    let mut seconds = number(text, 1, digits)? * 3_600;
    for unit in [60, 1] {
        let Some(rest) = text.strip_prefix(b":") else {
            break;
        };
        *text = rest;
        seconds += number(text, 2, 2)? * unit;
    }
    Some(sign * seconds)
}

/// Reads a number of `fewest` to `most` digits from the front of `text`.
fn number(text: &mut &[u8], fewest: usize, most: usize) -> Option<i64> {
    let length = text
        .iter()
        .take(most)
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if length < fewest {
        return None;
    }
    let value = text[..length]
        .iter()
        .fold(0, |value, &digit| value * 10 + i64::from(digit - b'0'));
    *text = &text[length..];
    Some(value)
}

/// Reads a date of a rule and the local time it changes the clock at from
/// the front of `text`, and returns the earliest and the latest second of
/// the year it falls on over every year, or `None` inside for a date
/// `zoneinfo` reads otherwise than POSIX: a zero-based day, or `J59`.
fn date(text: &mut &[u8]) -> Option<Option<[i64; 2]>> {
    let days = if let Some(rest) = text.strip_prefix(b"M") {
        *text = rest;
        let month = usize::try_from(number(text, 1, 2)?).ok()?;
        *text = text.strip_prefix(b".")?;
        let week = number(text, 1, 1)?;
        *text = text.strip_prefix(b".")?;
        number(text, 1, 1)?;
        let before = DAYS_IN_MONTH
            .get(..month.checked_sub(1)?)?
            .iter()
            .sum::<i64>();
        let length = *DAYS_IN_MONTH.get(month - 1)?;
        let mut days = [i64::MAX, i64::MIN];
        for leap in [0, 1] {
            let before = before + if month > 2 { leap } else { 0 };
            let length = length + if month == 2 { leap } else { 0 };
            let last = if week == 5 { length } else { 7 * week };
            days = [
                days[0].min(before + last - 7),
                days[1].max(before + last - 1),
            ];
        }
        Some(days)
    } else if let Some(rest) = text.strip_prefix(b"J") {
        *text = rest;
        match number(text, 1, 3)? {
            59 => None,
            day => Some([day - 1, if day >= 60 { day } else { day - 1 }]),
        }
    } else {
        number(text, 1, 3)?;
        None
    };
    let mut time = 7_200;
    if let Some(rest) = text.strip_prefix(b"/") {
        *text = rest;
        time = clock(text, 3)?;
    }
    Some(days.map(|days| days.map(|day| day * SECONDS_IN_A_DAY + time)))
}

/// The six counts of a TZif header, which end it.
#[derive(Debug, Clone, Copy)]
struct Counts {
    /// The UT indicators.
    ut: usize,
    /// The standard time indicators.
    standard: usize,
    /// The leap seconds.
    leaps: usize,
    /// The transitions.
    times: usize,
    /// The local time types.
    types: usize,
    /// The bytes of the abbreviations.
    chars: usize,
}

impl Counts {
    /// Reads the counts of the header at `at` of `data`, or `None` where the
    /// data ends first.
    fn read(data: &[u8], at: usize) -> Option<Self> {
        let count = |index: usize| {
            let start = at.checked_add(HEADER - 4 * (6 - index))?;
            let bytes = data.get(start..)?.get(..4)?;
            usize::try_from(u32::from_be_bytes(bytes.try_into().ok()?)).ok()
        };
        Some(Self {
            ut: count(0)?,
            standard: count(1)?,
            leaps: count(2)?,
            times: count(3)?,
            types: count(4)?,
            chars: count(5)?,
        })
    }

    /// Returns whether `zoneinfo` reads each count as it is, as a signed
    /// 32-bit number.
    fn signed(&self) -> bool {
        [
            self.ut,
            self.standard,
            self.leaps,
            self.times,
            self.types,
            self.chars,
        ]
        .into_iter()
        .all(|count| i32::try_from(count).is_ok())
    }

    /// Returns the bytes of the block the counts are of, with times of
    /// `time_size` bytes, or `None` where the sum overflows.
    fn size(&self, time_size: usize) -> Option<usize> {
        [
            self.times.checked_mul(time_size + 1)?,
            self.types.checked_mul(6)?,
            self.chars,
            self.leaps.checked_mul(time_size + 4)?,
            self.standard,
            self.ut,
        ]
        .into_iter()
        .try_fold(0_usize, usize::checked_add)
    }
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;

    /// Checks that a text that is no rule is not read as one: jiff refuses
    /// each before this read, so no zone file reaches it.
    #[test_case(""; "no text")]
    #[test_case("XYZ"; "no offset")]
    #[test_case("XYZ5ABC"; "daylight time with no dates")]
    #[test_case("XYZ5ABC,M3.2.0"; "one date")]
    #[test_case("XYZ5ABC,M3.2.0,M11.1.0x"; "text after the dates")]
    #[test_case("XYZ5ABC,M13.1.0,M11.1.0"; "a month past December")]
    #[test_case("XYZ5ABC,M3.2.0,J100/1:5"; "a minute of one digit")]
    fn a_text_that_is_no_rule_is_not_read(rule: &str) {
        assert_eq!(rule_agrees(rule.as_bytes()), None);
    }
}
