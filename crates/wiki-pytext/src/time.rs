//! Timestamp formats, calendar arithmetic and time zones for wiki stamps.
//!
//! A [format](Format) defines how to write and parse local dates, times and
//! offsets. A [zone](TimeZone) maps between local time and UTC.

use jiff_core::civil;

mod datetime;
mod format;
mod zone;

pub use crate::time::datetime::DateTime;
pub use crate::time::datetime::OutOfRangeError;
pub use crate::time::datetime::StrptimeError;
pub use crate::time::datetime::UtcOffset;
pub use crate::time::format::Format;
pub use crate::time::format::InvalidFormatError;
pub use crate::time::zone::TimeZone;
pub use crate::time::zone::UnusableError;
pub use crate::time::zone::ZoneInfoError;
pub use crate::time::zone::tzpath;

const SECONDS_PER_HOUR: i32 = 60 * 60;
const SECONDS_PER_DAY: i32 = 24 * SECONDS_PER_HOUR;

/// The Gregorian calendar repeats every 400 years, including weekdays.
const CYCLE_YEARS: i16 = 400;

fn cycle_seconds() -> i64 {
    let days = civil::date(1 + CYCLE_YEARS, 1, 1).since(civil::date(1, 1, 1));
    i64::from(days) * i64::from(SECONDS_PER_DAY)
}
