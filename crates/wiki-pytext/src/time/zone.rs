//! UTC and named time zones loaded from the configured search path.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use jiff_core::Timestamp;
use jiff_core::civil;
use jiff_core::tz::AmbiguousOffset;
use jiff_core::tz::Offset;
use jiff_core::tz::tzif;

use crate::time;
use crate::time::SECONDS_PER_DAY;

/// System zone folders in search order.
const DEFAULT_TZPATH: &str =
    "/usr/share/zoneinfo:/usr/lib/zoneinfo:/usr/share/lib/zoneinfo:/etc/zoneinfo";

/// The zone used to write stamps and interpret stamps without an offset.
#[derive(Debug, Clone)]
pub struct TimeZone(Option<Arc<ZoneFile>>);

#[derive(Debug)]
struct ZoneFile {
    zone: tzif::TimeZone,
    data: Vec<u8>,
}

impl TimeZone {
    /// Coordinated Universal Time.
    pub const UTC: Self = Self(None);

    /// Loads the first zone file named `key` on `tzpath`.
    ///
    /// The key must be a relative path without empty, `.` or `..` components.
    ///
    /// # Errors
    ///
    /// Returns [`ZoneInfoError::InvalidKey`] for an invalid path,
    /// [`ZoneInfoError::NotFound`] if the search finds no file,
    /// [`ZoneInfoError::Unreadable`] if reading the file fails,
    /// or [`ZoneInfoError::Unusable`] for invalid data or unsupported offsets
    /// or transitions.
    pub fn load(key: &str, tzpath: &[PathBuf]) -> Result<Self, ZoneInfoError> {
        if key.split('/').any(|part| matches!(part, "" | "." | "..")) {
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
            Err(source) => match source.kind() {
                // A directory or an overlong name counts as an unknown zone.
                io::ErrorKind::IsADirectory | io::ErrorKind::InvalidFilename => {
                    return Err(not_found());
                }
                _ => return Err(ZoneInfoError::Unreadable { path, source }),
            },
        };
        let zone = parse(&data).map_err(|reason| ZoneInfoError::Unusable { path, reason })?;
        Ok(Self(Some(Arc::new(ZoneFile { zone, data }))))
    }

    /// Returns the file defining the zone, or `None` for fixed UTC.
    /// The rules can change while the name of the zone stays the same.
    pub fn tzif(&self) -> Option<&[u8]> {
        self.0.as_ref().map(|file| file.data.as_slice())
    }

    pub(super) fn offset_at(&self, instant: Timestamp) -> Offset {
        self.0
            .as_ref()
            .map_or(Offset::UTC, |file| file.zone.to_offset(instant))
    }

    pub(super) fn wall_offset(&self, local: civil::DateTime) -> i32 {
        let Some(file) = &self.0 else {
            return 0;
        };
        let zone = &file.zone;
        match zone.to_ambiguous_timestamp(local).offset() {
            AmbiguousOffset::Unambiguous { offset } => offset.seconds(),
            AmbiguousOffset::Gap { before, after } | AmbiguousOffset::Fold { before, after } => {
                // A recurring rule can imply a change just before it took
                // effect. Prefer the earlier offset in a real gap or fold,
                // but use the sole valid offset if the clock never moved.
                let valid = |offset| {
                    local
                        .to_timestamp(offset)
                        .is_ok_and(|instant| zone.to_offset(instant) == offset)
                };
                if !valid(before) && valid(after) {
                    after.seconds()
                } else {
                    before.seconds()
                }
            }
        }
    }
}

/// Check the invariants a stamp needs beyond decoding the zone file.
fn parse(data: &[u8]) -> Result<tzif::TimeZone, UnusableError> {
    let zone = tzif::TimeZone::parse(data)?;

    // Every offset we write must fit the offset accepted by the stamp reader.
    let too_large = |offset: Offset| offset.seconds().abs() >= SECONDS_PER_DAY;
    if zone.types.iter().any(|kind| too_large(kind.offset))
        || zone.posix_tz.as_ref().is_some_and(|rule| {
            too_large(rule.std_offset) || rule.dst.as_ref().is_some_and(|dst| too_large(dst.offset))
        })
    {
        return Err(UnusableError::Offset);
    }

    // Both UTC and wall-clock lookups require ordered, disjoint intervals.
    let table = &zone.transitions;
    if !table.timestamps.is_sorted()
        || table
            .civil_ends
            .iter()
            .zip(table.civil_starts.iter().skip(1))
            .any(|(end, start)| end > start)
    {
        return Err(UnusableError::Overlap);
    }
    // At the end of year 9999 the offset lookup uses the same date one
    // Gregorian cycle earlier. Both dates must follow the recurring rule.
    if table
        .timestamps
        .last()
        .is_some_and(|t| t.as_second() > Timestamp::MAX.as_second() - time::cycle_seconds())
    {
        return Err(UnusableError::Late);
    }
    Ok(zone)
}

/// A zone file cannot supply a consistent mapping between stamps and instants.
#[derive(Debug, thiserror::Error)]
pub enum UnusableError {
    /// The file cannot be decoded.
    #[error(transparent)]
    Malformed(#[from] tzif::ParseError),
    /// A UTC offset does not fit a stamp.
    #[error("an offset is a day or more from UTC")]
    Offset,
    /// The order of changes is ambiguous.
    #[error("clock changes overlap or are out of order")]
    Overlap,
    /// An explicit clock change prevents calendar arithmetic at the year limit.
    #[error("a clock change falls within the final calendar cycle through year 9999")]
    Late,
}

/// A failure to locate, read or interpret a named time zone.
#[derive(Debug, thiserror::Error)]
pub enum ZoneInfoError {
    /// The key is not a normalized relative path below a zone folder.
    #[error("no zone has the key {key:?}")]
    InvalidKey {
        /// The key.
        key: String,
    },
    /// No folder on the search path contains the requested zone file.
    #[error("no folder of the search path holds a zone file named {key:?}")]
    NotFound {
        /// The key.
        key: String,
    },
    /// Reading the zone file failed.
    #[error("cannot read the zone file {path:?}")]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// The operating system error.
        #[source]
        source: io::Error,
    },
    /// The zone file failed validation.
    #[error("cannot use the zone file {path:?}")]
    Unusable {
        /// The file.
        path: PathBuf,
        /// The first problem with the TZif data.
        #[source]
        reason: UnusableError,
    },
}

impl ZoneInfoError {
    /// Returns the reason to include in a settings error, or `None` for an
    /// unknown zone.
    pub fn reason(&self) -> Option<String> {
        match self {
            Self::InvalidKey { .. } | Self::NotFound { .. } => None,
            Self::Unreadable { source, .. } => Some(format!("it cannot be read: {source}")),
            Self::Unusable { reason, .. } => Some(reason.to_string()),
        }
    }
}

/// Returns the search path for named zones.
///
/// A nonempty `TZDIR` names one folder, even if it contains a colon.
/// Relative paths start at the working directory. An unset or empty value
/// selects the default system folders.
pub fn tzpath(variable: Option<&OsStr>) -> Vec<PathBuf> {
    match variable {
        Some(folder) if !folder.is_empty() => vec![PathBuf::from(folder)],
        _ => env::split_paths(DEFAULT_TZPATH).collect(),
    }
}
