//! Time for page stamps. `WIKI_FREEZE_TIME` pins the run to one second.
//! An update samples the clock once after the walk and before waiting on
//! Git, so every page in the plan gets the same timestamp.

use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use wiki_pytext::time::DateTime;
use wiki_pytext::time::TzInfo;

use crate::settings::TimestampPolicy;

/// Microseconds in one second, for converting Unix timestamps.
pub const MICROS_PER_SECOND: i64 = 1_000_000;
/// Length of a UTC day for date arithmetic, independent of local clock changes.
pub(crate) const MICROS_PER_DAY: i64 = 24 * 60 * 60 * MICROS_PER_SECOND;

/// Returns the current time in `zone`, rounded down to the second.
/// A pinned Unix timestamp replaces the wall clock.
///
/// # Panics
///
/// Panics if the instant is out of range for Python's `datetime` in UTC
/// or in `zone`. The CLI limits pinned years to 1001–9998 to allow for
/// any time zone offset.
pub fn now(pinned: Option<i64>, zone: &TzInfo) -> DateTime {
    let instant = pinned.unwrap_or_else(clock_seconds);
    DateTime::fromtimestamp(instant, zone)
        .expect("the instant of a run should fall in the years Python's datetime holds")
}

/// Formats the current instant in the wiki's time zone.
///
/// # Panics
///
/// Panics if [`now`] does.
pub fn utc_now(policy: &TimestampPolicy, pinned: Option<i64>) -> String {
    now(pinned, &policy.zone).strftime(&policy.format)
}

/// Returns the wall clock's instant, in whole seconds since the epoch.
fn clock_seconds() -> i64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "the one read of the wall clock, which a pinned instant replaces"
    )]
    let read = SystemTime::now();
    whole_seconds(read)
}

/// Rounds down across the epoch, so one tick before it falls in second -1.
fn whole_seconds(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_secs()).unwrap_or(i64::MAX),
        Err(before) => {
            let before = before.duration();
            let seconds = i64::try_from(before.as_secs()).unwrap_or(i64::MAX);
            if before.subsec_nanos() == 0 {
                -seconds
            } else {
                -seconds - 1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Checks that fractional seconds round down on both sides of the epoch.
    #[test]
    fn whole_seconds_follows_the_second_containing_the_time() {
        let second = Duration::from_secs(1);
        let tick = Duration::from_nanos(1);
        for (time, expected) in [
            (UNIX_EPOCH - second - tick, -2),
            (UNIX_EPOCH - second, -1),
            (UNIX_EPOCH - tick, -1),
            (UNIX_EPOCH, 0),
            (UNIX_EPOCH + second - tick, 0),
            (UNIX_EPOCH + second, 1),
        ] {
            assert_eq!(whole_seconds(time), expected, "{time:?}");
        }
    }
}
