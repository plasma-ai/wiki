//! Checks zone files before using them to interpret wiki stamps.
//!
//! Python's `zoneinfo` accepts some files that Jiff rejects and interprets
//! others differently. The first discrepancy determines the settings error.
//! Check the headers and binary records first, then the footer rule, then
//! the transition table and its handoff to the rule.

use std::cmp::Ordering;

use jiff::Timestamp;
use jiff::civil;

use crate::time;
use crate::time::EPOCH;
use crate::time::SECONDS_PER_DAY;
use crate::time::tzif::rule::Rule;

mod read;
mod rule;

/// Returns the first reason a TZif file cannot supply a wiki's time zone.
///
/// A usable file must parse under RFC 8536, give offsets within Python's
/// `datetime` range and pass the compatibility checks for `zoneinfo`.
pub fn refusal(data: &[u8]) -> Option<UnusableError> {
    parse(data).err()
}

pub(super) fn parse(data: &[u8]) -> Result<Block<'_>, UnusableError> {
    let block = read::parse(data)?;
    if let Some(rule) = &block.rule {
        let last = block
            .times
            .last()
            .zip(block.indices.last())
            .map(|(&time, &index)| (time, block.types[usize::from(index)]));
        rule.check(last)?;
    }
    block.check_transitions()?;
    Ok(block)
}

/// A reason a TZif file cannot supply a wiki's time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UnusableError {
    /// A header lacks the TZif signature or a valid version byte.
    #[error("it holds no TZif data")]
    NoData,
    /// A header or one of its sections is truncated.
    #[error("it is cut short")]
    Short,
    /// A count, index, abbreviation or indicator is invalid.
    #[error("it is not valid TZif data")]
    Malformed,
    /// A local time type exceeds Python's UTC offset range.
    #[error("a local time type is a day or more from UTC")]
    Offset,
    /// A standard or daylight offset in the footer is a day or more from UTC.
    #[error("its footer rule is a day or more from UTC")]
    RuleOffset,
    /// The footer lacks its enclosing newlines or contains an invalid rule.
    #[error("its footer is not a valid rule")]
    Footer,
    /// The footer and final transition disagree on the offset, daylight
    /// status or abbreviation at that instant.
    #[error("its footer rule disagrees with its last transition")]
    Disagrees,
    /// With a digit `1` in the first header, `zoneinfo` reads the first
    /// block and RFC 8536 selects the second.
    #[error("its first header gives version 1 as a digit")]
    VersionOne,
    /// A second header below version 2 makes `zoneinfo` ignore a footer rule.
    #[error("it holds a footer rule after a header of a version below 2")]
    VersionBelow,
    /// Decreasing transition times invalidate `zoneinfo`'s binary search.
    #[error("its transitions are out of order")]
    Descending,
    /// A transition falls in the last Gregorian cycle of Jiff's range.
    #[error("a transition comes after 9599-12-30T22:00:00Z")]
    Late,
    /// The first transition can overflow `zoneinfo`'s 64-bit arithmetic.
    #[error("its first transition is too early for 64-bit arithmetic")]
    Early,
    /// Type zero is daylight time and has a different offset from the
    /// first standard type.
    #[error("its first local time type is daylight time at another offset than standard time")]
    DaylightFirst,
    /// A backward change puts a wall-clock table out of order.
    #[error("a transition sets the clock back past the one before it")]
    SetBack,
    /// Consecutive backward changes repeat some of the same local times.
    #[error("two transitions in a row set the clock back over the same local times")]
    SetBacks,
    /// Adjacent transitions both skip and repeat a local time.
    #[error("a local time is both skipped and repeated")]
    SkippedAndRepeated,
    /// A daylight shift inferred by `zoneinfo` is at least a day.
    #[error("a daylight time type is a day or more from standard time")]
    DaylightDay,
    /// The footer uses a zero-based day, which `zoneinfo` reads one day early.
    #[error("its footer rule names a zero-based day")]
    RuleDay,
    /// The footer uses `J59`, which `zoneinfo` reads as February 29 in a
    /// leap year.
    #[error("its footer rule names day J59")]
    RuleJ59,
    /// The daylight shift in the footer is at least a day.
    #[error("its footer rule puts daylight time a day or more from standard time")]
    RuleApart,
    /// The rule changes the clock within three days of another change
    /// or the start or end of the year.
    #[error(
        "its footer rule changes the clock within three days of another change or of a year's end"
    )]
    RuleMargin,
    /// The footer rule first changes the clock within four days of the last
    /// transition.
    #[error("its footer rule changes the clock within four days of its last transition")]
    RuleNear,
}

/// The block selected by the version headers. Each transition has one
/// instant and a one-byte index into the local time types.
#[derive(Debug)]
pub(super) struct Block<'a> {
    times: Vec<i64>,
    indices: &'a [u8],
    types: Vec<LocalType<'a>>,
    rule: Option<Rule<'a>>,
}

impl Block<'_> {
    /// With neither transitions nor a footer rule, `zoneinfo` uses the last
    /// type everywhere. RFC 8536 specifies the first.
    pub(super) fn lone_offset(&self) -> Option<i32> {
        if self.times.is_empty() && self.rule.is_none() {
            self.types.last().map(|kind| kind.offset)
        } else {
            None
        }
    }

    fn check_transitions(&self) -> Result<(), UnusableError> {
        let (Some(&first), Some(&last)) = (self.times.first(), self.times.last()) else {
            return Ok(());
        };
        if !self.times.is_sorted() {
            return Err(UnusableError::Descending);
        }
        // DateTime::fromtimestamp looks back one calendar cycle to read the
        // last instants of year 9999. Both dates must use the same rule.
        if last > Timestamp::MAX.as_second() - time::cycle_seconds() {
            return Err(UnusableError::Late);
        }
        // zoneinfo subtracts the preceding transition from a timestamp
        // in signed 64-bit arithmetic, even at the final second of 9999.
        let last_second = civil::DateTime::MAX.duration_since(EPOCH).as_secs();
        if first <= i64::MIN + last_second {
            return Err(UnusableError::Early);
        }
        // Before the table, zoneinfo picks the first standard type, while
        // RFC 8536 uses type zero. All-daylight files use type zero in both.
        if let Some(standard) = self.types.iter().find(|kind| kind.daylight == 0)
            && standard.offset != self.types[0].offset
        {
            return Err(UnusableError::DaylightFirst);
        }
        self.check_walls()?;
        self.check_daylight_shifts()?;
        if let Some(rule) = &self.rule {
            rule.check_first_change(last)?;
        }
        Ok(())
    }

    /// Returns the two local times of each transition, one for each fold.
    fn wall_times(&self) -> impl Iterator<Item = WallTime> {
        let mut before = self.types[0].offset;
        self.times
            .iter()
            .zip(self.indices)
            .map(move |(&time, &index)| {
                let after = self.types[usize::from(index)].offset;
                let wall = WallTime {
                    earlier: time + i64::from(before.min(after)),
                    later: time + i64::from(before.max(after)),
                    direction: after.cmp(&before),
                    offset: after,
                };
                before = after;
                wall
            })
    }

    /// Both fold tables must stay sorted for binary search. Once sorted,
    /// only adjacent changes can skip and repeat the same local time.
    fn check_walls(&self) -> Result<(), UnusableError> {
        let mut walls = self.wall_times();
        let Some(mut previous) = walls.next() else {
            return Ok(());
        };
        for wall in walls {
            if wall.earlier < previous.earlier || wall.later < previous.later {
                return Err(UnusableError::SetBack);
            }
            if wall.earlier < previous.later {
                match (previous.direction, wall.direction) {
                    (Ordering::Less, Ordering::Less) => return Err(UnusableError::SetBacks),
                    (Ordering::Less, Ordering::Greater) | (Ordering::Greater, Ordering::Less) => {
                        return Err(UnusableError::SkippedAndRepeated);
                    }
                    _ => {}
                }
            }
            previous = wall;
        }
        Ok(())
    }

    /// Mirrors `zoneinfo`'s `utcoff_to_dstoff`. Starting at the second
    /// transition, the first nonzero shift fixes each daylight type. Try
    /// the preceding standard type first. Only types other than the last
    /// can fall back to the following transition.
    fn check_daylight_shifts(&self) -> Result<(), UnusableError> {
        let mut known = [false; u8::MAX as usize + 1];
        for (at, &index) in self.indices.iter().enumerate().skip(1) {
            let index = usize::from(index);
            let kind = self.types[index];
            if kind.daylight == 0 || known[index] {
                continue;
            }
            let before = self.types[usize::from(self.indices[at - 1])];
            let mut shift = kind.shift_from(before);
            if shift == 0
                && index + 1 < self.types.len()
                && let Some(&after) = self.indices.get(at + 1)
            {
                shift = kind.shift_from(self.types[usize::from(after)]);
            }
            if shift.abs() >= SECONDS_PER_DAY {
                return Err(UnusableError::DaylightDay);
            }
            known[index] = shift != 0;
        }
        Ok(())
    }

    /// A local time with `fold=0` keeps the previous offset until the later
    /// of the two wall times. Validation ensures type zero gives the right
    /// offset before the first change.
    pub(super) fn walls(&self) -> Walls {
        let (times, offsets) = self
            .wall_times()
            .map(|wall| (wall.later, wall.offset))
            .unzip();
        Walls {
            times,
            offsets,
            before: self.types[0].offset,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct LocalType<'a> {
    /// Seconds east of UTC.
    offset: i32,
    /// Keep the raw byte. The footer tests for 1 and the shift calculation
    /// treats any nonzero value as daylight time.
    daylight: u8,
    abbreviation: &'a [u8],
}

impl LocalType<'_> {
    fn shift_from(self, other: Self) -> i32 {
        if other.daylight == 0 {
            self.offset - other.offset
        } else {
            0
        }
    }
}

struct WallTime {
    earlier: i64,
    later: i64,
    direction: Ordering,
    offset: i32,
}

/// The `fold=0` lookup table used by Python's `zoneinfo`.
#[derive(Debug, Clone)]
pub(super) struct Walls {
    times: Vec<i64>,
    offsets: Vec<i32>,
    before: i32,
}

impl Walls {
    pub(super) const NONE: Self = Self {
        times: Vec::new(),
        offsets: Vec::new(),
        before: 0,
    };

    /// Returns the offset in seconds east of UTC. Beyond the final wall time
    /// the caller must consult the zone's footer rule.
    pub(super) fn offset(&self, local: i64) -> Option<i32> {
        if local > *self.times.last()? {
            return None;
        }
        let count = self.times.partition_point(|&time| time <= local);
        Some(match count {
            0 => self.before,
            _ => self.offsets[count - 1],
        })
    }
}
