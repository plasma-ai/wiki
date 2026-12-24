//! The clock of a run, as v1's `_now` and `_utc_now` read it: one instant,
//! the one `WIKI_FREEZE_TIME` pins where it is set, written as a stamp in the
//! wiki's timestamp policy.
//!
//! Every read of the wall clock is [`now`]'s, so the pinned instant governs
//! each one; `clippy.toml` disallows the clock's other readers. A run reads
//! the clock where v1 does, up to steps that take no stamp: `update` once,
//! after its walk and before it waits on git, where v1 reads it after the
//! walk and the settings restore; every file it stamps carries that stamp.

use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use wiki_pytext::time::DateTime;
use wiki_pytext::time::TzInfo;

use crate::settings::TimestampPolicy;

/// Returns the current instant in `zone`, as v1's `_now` does: the instant
/// `pinned` names, in seconds since the epoch, where `WIKI_FREEZE_TIME` pins
/// the clock, and else the clock's, to the second.
///
/// A stamp writes no fraction of a second, so the second the instant falls
/// in is all of it a stamp reads.
///
/// # Panics
///
/// Panics where the instant falls outside the years Python's `datetime`
/// holds, in UTC or in `zone`. The command line pins no instant outside the
/// years 1001 to 9998, so a zone's offset of less than a day leaves it
/// inside.
pub fn now(pinned: Option<i64>, zone: &TzInfo) -> DateTime {
    let instant = pinned.unwrap_or_else(clock_seconds);
    DateTime::fromtimestamp(instant, zone)
        .expect("the instant of a run should fall in the years Python's datetime holds")
}

/// Returns the stamp of the current instant, as v1's `_utc_now` does: the
/// instant [`now`] gives in the zone of `policy`, written in its format.
///
/// # Panics
///
/// Panics where [`now`] does.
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

/// Returns `time` in whole seconds since the epoch: the second it falls in,
/// which for a time before the epoch is the one before it.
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
