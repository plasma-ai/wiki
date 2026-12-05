//! The clock of a run, as v1's `_now` and `_utc_now` read it: one instant,
//! the one `WIKI_FREEZE_TIME` pins where it is set, written as a stamp in the
//! wiki's timestamp policy.
//!
//! Every read of the wall clock is [`now`]'s, so the pinned instant governs
//! each one; `clippy.toml` disallows the clock's other readers. A run reads
//! the clock where v1 does: `update` once, after the walk and the checks
//! that come before its plan, and every file it stamps carries that stamp.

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

/// Returns the wall clock's instant, in whole seconds since the epoch, the
/// second it falls in for an instant before the epoch.
fn clock_seconds() -> i64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "the one read of the wall clock, which a pinned instant replaces"
    )]
    let read = SystemTime::now();
    match read.duration_since(UNIX_EPOCH) {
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
