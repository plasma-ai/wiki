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
/// Panics where [`now`] does. A zone whose offset is a day or more, which
/// `%z` does not write, is no zone a policy holds: the settings refuse its
/// file.
pub fn utc_now(policy: &TimestampPolicy, pinned: Option<i64>) -> String {
    now(pinned, &policy.zone)
        .strftime(&policy.format)
        .expect("the zone of a policy should have an offset of less than a day")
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

    use test_case::test_case;

    use super::*;

    /// Checks that an unpinned run reads the second of the wall clock it
    /// runs in.
    #[test]
    fn an_unpinned_run_reads_the_wall_clock() {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test brackets the clock's read with reads of its own"
        )]
        let (before, read, after) = (
            whole_seconds(SystemTime::now()),
            now(None, &TzInfo::UTC),
            whole_seconds(SystemTime::now()),
        );
        let read = read
            .timestamp_micros()
            .expect("a time in UTC should be aware")
            / 1_000_000;
        assert!((before..=after).contains(&read), "{before} {read} {after}");
    }

    /// Checks that a time is read as the second it falls in, on either
    /// side of the epoch.
    #[test_case(Duration::ZERO, false, 0 ; "the epoch")]
    #[test_case(Duration::from_millis(1_500), false, 1 ; "after the epoch")]
    #[test_case(Duration::from_secs(2), true, -2 ; "a whole second before the epoch")]
    #[test_case(Duration::from_millis(1_500), true, -2 ; "a fraction before the epoch")]
    fn a_time_reads_as_the_second_it_falls_in(since: Duration, before: bool, seconds: i64) {
        let time = if before {
            UNIX_EPOCH - since
        } else {
            UNIX_EPOCH + since
        };
        assert_eq!(whole_seconds(time), seconds);
    }
}
