//! The zone a timestamp is written in: UTC, or a zone of `zoneinfo`, built
//! from its file.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::PathBuf;

use jiff::tz::Offset;
use jiff::tz::TimeZone;

/// The search path the oracle's interpreter is built with, `sysconfig`'s
/// `TZPATH`, which is CPython's default on both hosts it runs on.
const DEFAULT_TZPATH: &str =
    "/usr/share/zoneinfo:/usr/lib/zoneinfo:/usr/share/lib/zoneinfo:/etc/zoneinfo";

/// The bytes of a TZif header, which ends in the six counts of its block.
const HEADER: usize = 44;

/// The seconds of a day, which an offset from UTC or from standard time
/// stays short of in Python's `datetime`.
const SECONDS_IN_A_DAY: i64 = 86_400;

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
    /// count. jiff refuses every file shorter than its headers count, as
    /// [`ZoneInfoError::Unparsed`], so this guards the engine's second read
    /// alone.
    #[error("the file {path:?} is shorter than its headers count")]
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
    /// instant of that type. No file of the IANA database is such.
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
/// or `None` where this read finds the data shorter than its headers count,
/// which jiff refuses.
///
/// RFC 8536 gives the first local time type before the first transition,
/// and at every instant for data with no transition and no rule in its
/// footer. `zoneinfo` gives the first type that is not daylight time before
/// the first transition, or the first type where every type is daylight
/// time; and the last type where there is no transition and no rule. It
/// reads the block of version 1 data, and the second block of later data.
///
/// `zoneinfo` also reads two more things otherwise. It finds the offset of a
/// local time in two tables of the wall-clock times of the transitions, one
/// for each fold, which hold each transition at the larger and at the
/// smaller of the offsets before and after it. A transition that sets the
/// clock back by more than the time since the one before it puts a table out
/// of order, and two in a row whose repeated local times overlap have a local
/// time the first repeats looked up past the second: the offset written is
/// then another row's. And it gives each daylight type an offset from
/// standard time, from the transitions around one of its own; one of a day or
/// more fails each datetime of that type.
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
    if counts.times > 0 {
        let transitions: Vec<(i64, usize)> = times
            .chunks_exact(time_size)
            .zip(indices)
            .map(|(time, &index)| (instant(time), usize::from(index)))
            .collect();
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
        return Some(Reading::Rfc);
    }
    // NOTE: The footer follows the second block between two line breaks,
    // and a rule in it gives every offset of a zone with no transition, to
    // `zoneinfo` as to jiff.
    let footer = counts.size(time_size)?.checked_add(block)?;
    if (time_size == 8) && (*data.get(footer.checked_add(1)?)? != b'\n') {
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
