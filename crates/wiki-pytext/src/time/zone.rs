//! The zone a timestamp is written in: UTC, or a zone of `zoneinfo`, built
//! from its file.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::PathBuf;

use jiff::tz::TimeZone;

/// The search path the oracle's interpreter is built with, `sysconfig`'s
/// `TZPATH`, which is CPython's default on both hosts it runs on.
const DEFAULT_TZPATH: &str =
    "/usr/share/zoneinfo:/usr/lib/zoneinfo:/usr/share/lib/zoneinfo:/etc/zoneinfo";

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
    /// [`ZoneInfoError::Unreadable`] for a file that does not read, and
    /// [`ZoneInfoError::InvalidFile`] for one that holds no zone.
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
        let zone = TimeZone::tzif(key, &data)
            .map_err(|source| ZoneInfoError::InvalidFile { path, source })?;
        Ok(Self { zone })
    }

    /// Returns the zone, for the offset from UTC at an instant.
    pub(crate) fn zone(&self) -> &TimeZone {
        &self.zone
    }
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
    /// The file of the key holds no zone: it is not TZif data.
    #[error("the file {} holds no zone", .path.display())]
    InvalidFile {
        /// The file.
        path: PathBuf,
        /// What the data holds that a zone does not.
        #[source]
        source: jiff::Error,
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
