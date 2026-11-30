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
    /// [`ZoneInfoError::InvalidFile`] for one that holds no zone jiff reads,
    /// and [`ZoneInfoError::Unsupported`] for one `zoneinfo` reads otherwise
    /// than RFC 8536.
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
        let zone = TimeZone::tzif(key, &data).map_err(|source| ZoneInfoError::InvalidFile {
            path: path.clone(),
            source,
        })?;
        let zone = match reading(&data) {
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
    /// Otherwise before its first transition.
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
    /// The file of the key does not read.
    #[error("cannot read the zone file {}", .path.display())]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// The error of the read.
        #[source]
        source: io::Error,
    },
    /// The file of the key holds no zone jiff reads: it is not TZif data, or
    /// it is data jiff refuses and `zoneinfo` reads, such as a rule in its
    /// footer that gives another offset than its last transition, a name of
    /// fewer than three letters in that rule, an offset of 26 hours or more,
    /// or no abbreviation at all.
    #[error("the file {} holds no zone", .path.display())]
    InvalidFile {
        /// The file.
        path: PathBuf,
        /// What the data holds that a zone does not.
        #[source]
        source: jiff::Error,
    },
    /// The file of the key gives an offset before its first transition that
    /// `zoneinfo` reads otherwise than RFC 8536: its first local time type
    /// is daylight time, and a later type that is not has another offset.
    /// `zoneinfo` gives that later type's offset to an instant before the
    /// transition, and the first type's to the local time it writes near the
    /// transition, so the engine refuses the file rather than take one of
    /// the two. No file of the IANA database is such.
    #[error(
        "the file {} gives an offset before its first transition that zoneinfo reads otherwise",
        .path.display()
    )]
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

/// Returns how `zoneinfo` reads the TZif data `data`, which jiff has read.
///
/// RFC 8536 gives the first local time type before the first transition,
/// and at every instant for data with no transition and no rule in its
/// footer. `zoneinfo` gives the first type that is not daylight time before
/// the first transition, or the first type where every type is daylight
/// time; and the last type where there is no transition and no rule. It
/// reads the block of version 1 data, and the second block of later data.
///
/// # Panics
///
/// Panics for data shorter than its headers count, which jiff does not read.
fn reading(data: &[u8]) -> Reading {
    let counts = |at: usize| {
        let count = |index: usize| {
            let start = at + HEADER - 4 * (6 - index);
            let bytes = data[start..start + 4]
                .try_into()
                .expect("a count is four bytes");
            usize::try_from(u32::from_be_bytes(bytes)).expect("a count fits a usize")
        };
        // NOTE: TZif's counts are, in order: UT indicators, standard time
        // indicators, leap seconds, transitions, types and the bytes of the
        // abbreviations.
        (count(0), count(1), count(2), count(3), count(4), count(5))
    };
    let (block, time_size) = if data[4] == 0 {
        (HEADER, 4)
    } else {
        let (ut, standard, leaps, times, types, chars) = counts(0);
        let skipped = times * 5 + types * 6 + chars + leaps * 8 + standard + ut;
        (HEADER + skipped + HEADER, 8)
    };
    let (ut, standard, leaps, times, types, chars) = counts(block - HEADER);
    let table = &data[block + times * (time_size + 1)..][..types * 6];
    let offset = |index: usize| {
        let bytes = table[index * 6..index * 6 + 4]
            .try_into()
            .expect("an offset is four bytes");
        Offset::from_seconds(i32::from_be_bytes(bytes)).expect("jiff reads only offsets it holds")
    };
    if times > 0 {
        // NOTE: This is the rule of `zoneinfo`'s C module, which the
        // interpreter loads. Its pure Python twin takes the type of the first
        // transition where every type is daylight time.
        let before = (0..types)
            .find(|index| table[index * 6 + 4] == 0)
            .unwrap_or(0);
        if offset(before) == offset(0) {
            return Reading::Rfc;
        }
        return Reading::Otherwise;
    }
    // NOTE: The footer follows the second block between two line breaks,
    // and a rule in it gives every offset of a zone with no transition, to
    // `zoneinfo` as to jiff.
    let footer = block + types * 6 + chars + leaps * 12 + standard + ut;
    if (time_size == 8) && (data[footer + 1] != b'\n') {
        return Reading::Rfc;
    }
    Reading::Last(offset(types - 1))
}
