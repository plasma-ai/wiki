//! UTC and named time zones loaded from the configured search path.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::PathBuf;

use jiff::Timestamp;
use jiff::civil;
use jiff::tz::AmbiguousOffset;
use jiff::tz::Offset;
use jiff::tz::TimeZone;

use crate::codec;
use crate::time::EPOCH;
use crate::time::tzif;
use crate::time::tzif::UnusableError;
use crate::time::tzif::Walls;

/// CPython's default Unix `TZPATH`.
const DEFAULT_TZPATH: &str =
    "/usr/share/zoneinfo:/usr/lib/zoneinfo:/usr/share/lib/zoneinfo:/etc/zoneinfo";

/// The time zone of an aware datetime, either UTC or a named zone.
#[derive(Debug, Clone)]
pub struct TzInfo {
    zone: TimeZone,
    walls: Walls,
    tzif: Vec<u8>,
}

impl TzInfo {
    /// UTC, Python's `datetime.UTC`.
    pub const UTC: Self = Self {
        zone: TimeZone::UTC,
        walls: Walls::NONE,
        tzif: Vec::new(),
    };

    /// Loads the first zone file named `key` on `tzpath`.
    ///
    /// The key must be a relative path without empty, `.` or `..` components.
    /// The file must pass [`tzif::refusal`]. As in Python's `zoneinfo`, a
    /// zone with no transitions or footer rule uses its last local time
    /// type, even when it differs from the first type specified by RFC 8536.
    ///
    /// # Errors
    ///
    /// Returns [`ZoneInfoError::InvalidKey`] for an invalid path,
    /// [`ZoneInfoError::NotFound`] if the search finds no file,
    /// [`ZoneInfoError::Unreadable`] if reading the file fails,
    /// [`ZoneInfoError::Unusable`] if its data fails validation, or
    /// [`ZoneInfoError::Unparsed`] if Jiff rejects the validated data.
    pub fn zoneinfo(key: &str, tzpath: &[PathBuf]) -> Result<Self, ZoneInfoError> {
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
        let block = match tzif::parse(&data) {
            Ok(block) => block,
            Err(reason) => return Err(ZoneInfoError::Unusable { path, reason }),
        };
        let zone = match block.lone_offset() {
            Some(offset) => Offset::from_seconds(offset).map(TimeZone::fixed),
            None => TimeZone::tzif(key, &data),
        };
        let Ok(zone) = zone else {
            return Err(ZoneInfoError::Unparsed { path });
        };
        Ok(Self {
            zone,
            walls: block.walls(),
            tzif: data,
        })
    }

    /// Returns the zone file used to interpret local stamps, empty for UTC.
    /// The rules can change while the name of the zone stays the same.
    pub fn tzif(&self) -> &[u8] {
        &self.tzif
    }

    pub(super) fn offset_at(&self, instant: Timestamp) -> Offset {
        self.zone.to_offset(instant)
    }

    /// Returns seconds east of UTC for a local time with Python's `fold=0`.
    /// After the last explicit transition Jiff applies the footer rule.
    pub(super) fn wall_offset(&self, local: civil::DateTime) -> i32 {
        let seconds = local.duration_since(EPOCH).as_secs();
        if let Some(offset) = self.walls.offset(seconds) {
            return offset;
        }
        match self.zone.to_ambiguous_timestamp(local).offset() {
            AmbiguousOffset::Unambiguous { offset }
            | AmbiguousOffset::Gap { before: offset, .. }
            | AmbiguousOffset::Fold { before: offset, .. } => offset.seconds(),
        }
    }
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
    /// Jiff rejected the file after validation succeeded.
    #[error("cannot read the zone file {path:?} as TZif data")]
    Unparsed {
        /// The file.
        path: PathBuf,
    },
}

impl ZoneInfoError {
    /// Returns the reason to include in a settings error, or `None` for an
    /// unknown zone.
    ///
    /// Read failures include the platform's `strerror` message.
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
