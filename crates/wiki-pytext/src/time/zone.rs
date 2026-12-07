//! The zone a timestamp is written in: UTC, or a zone of `zoneinfo`, built
//! from its file.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::PathBuf;

use jiff::tz::Offset;
use jiff::tz::TimeZone;

use crate::codec;
use crate::time::tzif;
use crate::time::tzif::UnusableError;
use crate::time::tzif::Walls;

/// The search path the oracle's interpreter is built with, `sysconfig`'s
/// `TZPATH`, which is CPython's default on both hosts it runs on.
const DEFAULT_TZPATH: &str =
    "/usr/share/zoneinfo:/usr/lib/zoneinfo:/usr/share/lib/zoneinfo:/etc/zoneinfo";

/// The zone an aware datetime of v1 is in, the `tzinfo` v1 gives it: UTC, or
/// a zone of `zoneinfo`.
#[derive(Debug, Clone)]
pub struct TzInfo {
    zone: TimeZone,
    walls: Walls,
}

impl TzInfo {
    /// UTC, Python's `datetime.UTC`.
    pub const UTC: Self = Self {
        zone: TimeZone::UTC,
        walls: Walls::NONE,
    };

    /// Returns the zone of the key `key`, as v1 gives the zone a
    /// `timestamp.timezone` names: the file of that name in the first folder
    /// of the search path `tzpath` that holds one, where `zoneinfo.ZoneInfo`
    /// finds it, judged by [`tzif::refusal`] and then read as the TZif data
    /// it holds.
    ///
    /// A key is a relative path that `os.path.normpath` leaves as it is and
    /// that stays inside the folder it is joined to, as `zoneinfo` checks it:
    /// no part of it is empty, `.` or `..`, but for a key that opens with
    /// `../_/`, which `zoneinfo`'s check reads as leaving its own stand-in
    /// for that folder, `_`, and coming back to it.
    ///
    /// The zone gives each instant the offset `zoneinfo` gives it. That is
    /// RFC 8536's for data the judge takes, but for data with no transition
    /// and no rule in its footer, where `zoneinfo` gives the last local time
    /// type at every instant and RFC 8536 the first. It gives each local
    /// time the offset `zoneinfo` gives it too, by its table of the
    /// transitions' wall-clock times.
    ///
    /// # Errors
    ///
    /// Returns [`ZoneInfoError::InvalidKey`] for a key `zoneinfo` refuses,
    /// [`ZoneInfoError::NotFound`] for a key no folder holds a file of,
    /// [`ZoneInfoError::Unreadable`] for a file that does not read,
    /// [`ZoneInfoError::Unusable`] for a file whose data cannot write
    /// stamps, with v1's reason, and [`ZoneInfoError::Unparsed`] for data the
    /// judge takes and jiff refuses.
    pub fn zoneinfo(key: &str, tzpath: &[PathBuf]) -> Result<Self, ZoneInfoError> {
        if !is_key(key) {
            return Err(ZoneInfoError::InvalidKey {
                key: key.to_owned(),
            });
        }
        let not_found = || ZoneInfoError::NotFound {
            key: key.to_owned(),
        };
        let path = tzpath
            .iter()
            .map(|folder| folder.join(key))
            .find(|path| path.is_file())
            .ok_or_else(not_found)?;
        let data = match fs::read(&path) {
            Ok(data) => data,
            // NOTE: A folder, or a name too long for a file, holds no zone,
            // as v1 reads the error of either.
            Err(source) if is_no_file(&source) => return Err(not_found()),
            Err(source) => return Err(ZoneInfoError::Unreadable { path, source }),
        };
        let block = match tzif::judge(&data) {
            Ok(block) => block,
            Err(reason) => return Err(ZoneInfoError::Unusable { path, reason }),
        };
        let zone = match block.lone_offset() {
            Some(offset) => Offset::from_seconds(offset).map(TimeZone::fixed),
            None => TimeZone::tzif(key, &data),
        };
        // NOTE: jiff's own words for data it refuses are left behind: they
        // are no part of what v1 says of a zone file.
        let Ok(zone) = zone else {
            return Err(ZoneInfoError::Unparsed { path });
        };
        Ok(Self {
            zone,
            walls: block.walls(),
        })
    }

    /// Returns the zone, for the offset from UTC at an instant, and at a
    /// local time past the last transition.
    pub(crate) fn zone(&self) -> &TimeZone {
        &self.zone
    }

    /// Returns the offset `zoneinfo` gives the local time `local`, in
    /// seconds since the epoch, with a `fold` of 0, by its table of the
    /// transitions; `None` past the last, where the zone's rule gives it as
    /// [`Self::zone`] reads it.
    pub(crate) fn wall_offset(&self, local: i64) -> Option<i32> {
        self.walls.offset(local)
    }
}

/// The reason v1 gives no zone for a key: `zoneinfo` finds no zone file for
/// it, or the file it finds cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ZoneInfoError {
    /// The key is no relative path `zoneinfo` takes.
    #[error("no zone has the key {key:?}")]
    InvalidKey {
        /// The key.
        key: String,
    },
    /// No folder of the search path holds a file of the key. A folder of
    /// that name, or a name too long for a file, is no file either.
    #[error("no folder of the search path holds a zone file named {key:?}")]
    NotFound {
        /// The key.
        key: String,
    },
    /// The file of the key does not read.
    #[error("cannot read the zone file {path:?}")]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// The error of the read.
        #[source]
        source: io::Error,
    },
    /// The file of the key holds data that cannot write stamps.
    #[error("cannot use the zone file {path:?}")]
    Unusable {
        /// The file.
        path: PathBuf,
        /// Why the data cannot write stamps, in v1's words.
        #[source]
        reason: UnusableError,
    },
    /// The file of the key holds data the judge takes and jiff refuses, so
    /// the engine has no zone to read it as. The judge is a strict reader of
    /// RFC 8536 within jiff's limits, so no data is known to be such; the
    /// variant keeps the engine from a panic on data that would be.
    #[error("cannot read the zone file {path:?} as TZif data")]
    Unparsed {
        /// The file.
        path: PathBuf,
    },
}

impl ZoneInfoError {
    /// Returns why the zone file of the key cannot be used, as v1's settings
    /// error words it between its parentheses, or `None` for a key no zone
    /// file is found for, which v1 calls a zone it does not know.
    ///
    /// A file that does not read gives `it cannot be read: ` and the
    /// platform's text for the error, Python's `strerror`.
    pub fn reason(&self) -> Option<String> {
        match self {
            Self::InvalidKey { .. } | Self::NotFound { .. } => None,
            Self::Unreadable { source, .. } => {
                let text = source
                    .raw_os_error()
                    .map_or_else(|| source.to_string(), codec::strerror);
                Some(format!("it cannot be read: {text}"))
            }
            Self::Unusable { reason, .. } => Some(reason.to_string()),
            Self::Unparsed { .. } => Some(UnusableError::Malformed.to_string()),
        }
    }
}

/// Returns the folders `zoneinfo` looks for the file of a zone in, in order:
/// the absolute paths of `variable`, the value of `PYTHONTZPATH`, split at
/// each `:`, or those of the interpreter's build where it is not set. A
/// relative path is left out without the warning `zoneinfo` writes for it
/// (D18).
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

/// Returns whether the error `error` of a read is one of a path that holds
/// no file: a folder, or a name too long for a file.
fn is_no_file(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::IsADirectory | io::ErrorKind::InvalidFilename
    )
}
