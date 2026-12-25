//! Timestamp formats, calendar arithmetic and time zones for wiki stamps.
//!
//! [`DateTime::strftime`] writes a stamp and [`DateTime::strptime`] reads it
//! using CPython 3.14's directive patterns. A [`TzInfo`] is UTC or a zone
//! loaded from a TZif file on the configured [search path](tzpath).

use jiff::civil;

mod datetime;
mod format;
pub mod tzif;
mod zone;

pub use crate::time::datetime::DateTime;
pub use crate::time::datetime::OutOfRangeError;
pub use crate::time::datetime::StrptimeError;
pub use crate::time::datetime::UtcOffset;
pub use crate::time::format::Directive;
pub use crate::time::format::Format;
pub use crate::time::format::InvalidFormatError;
pub use crate::time::zone::TzInfo;
pub use crate::time::zone::ZoneInfoError;
pub use crate::time::zone::tzpath;

const EPOCH: civil::DateTime = civil::datetime(1970, 1, 1, 0, 0, 0, 0);
const SECONDS_PER_HOUR: i32 = 60 * 60;
const SECONDS_PER_DAY: i32 = 24 * SECONDS_PER_HOUR;

/// The Gregorian calendar repeats every 400 years, including weekdays.
const CYCLE_YEARS: i16 = 400;

fn cycle_seconds() -> i64 {
    civil::date(1 + CYCLE_YEARS, 1, 1)
        .duration_since(civil::date(1, 1, 1))
        .as_secs()
}
