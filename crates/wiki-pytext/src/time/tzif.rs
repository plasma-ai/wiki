//! The judge of a zone file: whether its TZif data can write stamps, as v1
//! judges the file a `timestamp.timezone` names before `zoneinfo` reads it.
//!
//! `zoneinfo` reads some TZif data otherwise than RFC 8536 specifies, and
//! reads some malformed data at all, where a strict reader refuses it or
//! reads it by the RFC. So a zone file writes stamps only where both read it
//! alike: a strict reader of RFC 8536 reads it, within that reader's limits
//! (the years -9999 to 9999), `zoneinfo` reads it as RFC 8536 does, and
//! Python's `datetime` holds its offsets.
//!
//! [`refusal`] is v1's `wiki.core._tzif.refusal`: the same checks in the
//! same order, each function under v1's name, so data with several defects
//! is refused for the one v1 names. An integer of the rule's arithmetic is
//! 128 bits wide, which holds every value Python's reaches.

use std::str;

use crate::time::datetime::CYCLE;

/// The bytes of a TZif header, which ends in the six counts of its block.
const HEADER: u64 = 44;

/// The seconds of a day.
const DAY: i128 = 86_400;

/// The seconds of a year of 365 days.
const YEAR: i128 = 365 * DAY;

/// The nanoseconds of a second, the unit of a moment of civil time.
const NANOS: i128 = 1_000_000_000;

/// The days of each month of a year of 365 days.
const MONTH_DAYS: [i128; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// The first instant the strict reader holds, -9999-01-02T01:59:59Z: a
/// transition before it is read there.
const FIRST: i64 = -377_705_023_201;

/// The last instant the strict reader holds, 9999-12-30T22:00:00Z: a
/// transition after it is read there.
const LAST: i64 = 253_402_207_200;

/// A first transition at or below this is over `2**63` seconds before the
/// last second of 9999, where `zoneinfo`'s 64-bit sums of an instant and an
/// offset wrap.
const EARLIEST: i64 = i64::MIN + 253_402_300_799;

/// The longest abbreviation a footer rule may spell.
const ABBREVIATION_MAX: usize = 255;

/// The leading bytes of a block's abbreviations, within which the
/// abbreviation of each local time type ends on a NUL.
const ABBREVIATION_WINDOW: usize = 256;

/// The strict reader's limit on a footer: its closing line break comes
/// within this many bytes of its opening one.
const FOOTER_MAX: usize = 1_024;

/// How far the two dates of a rule of daylight time stay from each other
/// and from either end of the year, for `zoneinfo` to give each instant the
/// type RFC 8536 gives it: `zoneinfo` takes an instant's type from the dates
/// of its year in UTC and its offset from those of its local year, which
/// differ only within an offset, short of 26 hours, of the end of a year.
const RULE_MARGIN: i128 = 3 * DAY;

/// How far past the last transition the rule's first change stays, for
/// `zoneinfo` to give it the rule's offset: it writes the offset of a local
/// time up to the last transition's wall-clock time by its table of
/// transitions, and may read a repeated hour of the rule at the fold of the
/// type before.
const TRANSITION_MARGIN: i128 = 4 * DAY;

/// Returns why the TZif data `data` cannot write stamps, or `None` where it
/// can.
///
/// The data cannot where `zoneinfo` finds no TZif data in it, where a strict
/// reader of RFC 8536 refuses it, or where `zoneinfo` reads it otherwise
/// than RFC 8536 specifies.
pub fn refusal(data: &[u8]) -> Option<UnusableError> {
    judge(data).err()
}

/// Reads the data block `zoneinfo` reads of the TZif data `data`, with its
/// footer rule.
///
/// # Errors
///
/// Returns the reason the data cannot write stamps, the one [`refusal`]
/// gives.
pub(in crate::time) fn judge(data: &[u8]) -> Result<Block<'_>, UnusableError> {
    check_headers(data)?;
    let block = read(data)?;
    check_reading(&block)?;
    Ok(block)
}

/// The reason TZif data cannot write stamps, in v1's words, each named after
/// what is wrong with the data.
///
/// v1 also refuses data whose last transition goes to a daylight time type
/// that `zoneinfo` looks past the transitions for, under the Python releases
/// that read past them. The oracle's interpreter is none of those and reads
/// such data as RFC 8536 does, so the engine reads it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UnusableError {
    /// `zoneinfo` finds no TZif data: no magic opens a header it reads, or
    /// the version byte is neither NUL nor an ASCII digit.
    #[error("it holds no TZif data")]
    NoData,
    /// The data ends before a part its headers count, or before a header.
    #[error("it is cut short")]
    Short,
    /// The strict reader refuses a count, an index, an abbreviation or an
    /// indicator.
    #[error("it is not valid TZif data")]
    Malformed,
    /// A local time type is a day or more from UTC, which Python's
    /// `datetime` does not hold.
    #[error("a local time type is a day or more from UTC")]
    Offset,
    /// The footer rule gives standard or daylight time a day or more from
    /// UTC.
    #[error("its footer rule is a day or more from UTC")]
    RuleOffset,
    /// The footer is no line between two line breaks, or its text is no
    /// rule.
    #[error("its footer is not a valid rule")]
    Footer,
    /// The footer rule gives another type than the last transition at its
    /// instant.
    #[error("its footer rule disagrees with its last transition")]
    Disagrees,
    /// The first header is of version 1 by the digit `1`, where `zoneinfo`
    /// reads the first block and RFC 8536 the second.
    #[error("its first header gives version 1 as a digit")]
    VersionOne,
    /// The second header is of a version below 2 over a footer rule, which
    /// `zoneinfo` does not read and RFC 8536 does.
    #[error("it holds a footer rule after a header of a version below 2")]
    VersionBelow,
    /// A transition is at an instant below the one before it, where
    /// `zoneinfo`'s bisection finds another type.
    #[error("its transitions are out of order")]
    Descending,
    /// A transition comes in the last 400 years the strict reader holds.
    #[error("a transition comes after 9599-12-30T22:00:00Z")]
    Late,
    /// The first transition is where `zoneinfo`'s 64-bit sums wrap.
    #[error("its first transition is too early for 64-bit arithmetic")]
    Early,
    /// The first local time type is daylight time, and the first that is
    /// not has another offset: `zoneinfo` gives the later one before the
    /// first transition.
    #[error("its first local time type is daylight time at another offset than standard time")]
    DaylightFirst,
    /// A transition sets the clock back by more than the time since the one
    /// before it, which puts `zoneinfo`'s tables of wall-clock times out of
    /// order.
    #[error("a transition sets the clock back past the one before it")]
    SetBack,
    /// Two transitions in a row set the clock back, and the local times the
    /// first repeats reach the smaller wall-clock time of the second.
    #[error("two transitions in a row set the clock back over the same local times")]
    SetBacks,
    /// One transition skips a local time and the one next to it repeats it,
    /// which RFC 8536 gives no one offset and `zoneinfo`'s tables give one.
    #[error("a local time is both skipped and repeated")]
    SkippedAndRepeated,
    /// `zoneinfo` gives a daylight time type an offset of a day or more from
    /// standard time, and fails at each instant of it.
    #[error("a daylight time type is a day or more from standard time")]
    DaylightDay,
    /// A date of the footer rule is a zero-based day, which `zoneinfo` reads
    /// one day early.
    #[error("its footer rule names a zero-based day")]
    RuleDay,
    /// A date of the footer rule is `J59`, which `zoneinfo` reads as 29
    /// February in a leap year.
    #[error("its footer rule names day J59")]
    RuleJ59,
    /// The footer rule puts daylight time a day or more from standard time,
    /// where `zoneinfo` fails at each instant of it.
    #[error("its footer rule puts daylight time a day or more from standard time")]
    RuleApart,
    /// The two dates of the footer rule come within three days of each
    /// other or of an end of the year.
    #[error(
        "its footer rule changes the clock within three days of another change or of a year's end"
    )]
    RuleMargin,
    /// The footer rule first changes the clock within four days of the last
    /// transition.
    #[error("its footer rule changes the clock within four days of its last transition")]
    RuleNear,
}

/// The data block `zoneinfo` reads, and its footer.
#[derive(Debug)]
pub(in crate::time) struct Block<'a> {
    /// The instant of each transition.
    times: Vec<i64>,
    /// The index of the local time type of each transition.
    indices: &'a [u8],
    /// The offset east of UTC of each local time type, in seconds.
    offsets: Vec<i32>,
    /// The daylight byte of each local time type.
    daylight: Vec<u8>,
    /// The abbreviation of each local time type.
    abbreviations: Vec<&'a [u8]>,
    /// The footer rule, `None` for an empty footer or none.
    rule: Option<Rule<'a>>,
}

impl Block<'_> {
    /// Returns the one offset `zoneinfo` gives every instant, in seconds
    /// east of UTC, where the block has no transition and no rule: that of
    /// its last local time type. RFC 8536 gives the first type's there.
    pub(in crate::time) fn lone_offset(&self) -> Option<i32> {
        if self.times.is_empty() && self.rule.is_none() {
            self.offsets.last().copied()
        } else {
            None
        }
    }

    /// Returns the table `zoneinfo` finds the offset of a local time in by
    /// the block's transitions.
    pub(in crate::time) fn walls(&self) -> Walls {
        let mut walls = Vec::with_capacity(self.times.len());
        let mut previous = 0;
        for (&time, &index) in self.times.iter().zip(self.indices) {
            let index = usize::from(index);
            let larger = self.offsets[previous].max(self.offsets[index]);
            walls.push(time + i64::from(larger));
            previous = index;
        }
        let standard = self.daylight.iter().position(|&flag| flag == 0);
        Walls {
            walls,
            offsets: self
                .indices
                .iter()
                .map(|&index| self.offsets[usize::from(index)])
                .collect(),
            before: self.offsets[standard.unwrap_or(0)],
        }
    }
}

/// The table `zoneinfo`'s C module finds the offset of a local time in by
/// the transitions, as `find_ttinfo` reads it for a local time whose `fold`
/// is 0: the wall-clock time of each transition at the larger of the
/// offsets before and after it, the offset before the first being type 0's.
///
/// A clock set forward and then back within the offsets of the two changes
/// makes a local time both skipped and repeated, and the table gives such a
/// time an offset no reading of RFC 8536's instants alone gives it.
#[derive(Debug, Clone)]
pub(in crate::time) struct Walls {
    /// The wall-clock time of each transition, in seconds since the epoch.
    walls: Vec<i64>,
    /// The offset each transition goes to, in seconds east of UTC.
    offsets: Vec<i32>,
    /// The offset before the first wall-clock time: that of the first type
    /// that is not daylight time, or of type 0 where every type is.
    before: i32,
}

impl Walls {
    /// The table of a zone with no transition.
    pub(in crate::time) const NONE: Self = Self {
        walls: Vec::new(),
        offsets: Vec::new(),
        before: 0,
    };

    /// Returns the offset `zoneinfo` gives the local time `local`, in
    /// seconds since the epoch, or `None` past the last wall-clock time,
    /// where it reads the footer rule.
    pub(in crate::time) fn offset(&self, local: i64) -> Option<i32> {
        let &last = self.walls.last()?;
        if local > last {
            return None;
        }
        let found = self.walls.partition_point(|&wall| wall <= local);
        Some(
            found
                .checked_sub(1)
                .map_or(self.before, |at| self.offsets[at]),
        )
    }
}

/// A footer rule: standard time, and daylight time between two dates.
#[derive(Debug, Clone, Copy)]
struct Rule<'a> {
    /// The abbreviation of standard time.
    abbreviation: &'a [u8],
    /// The offset of standard time east of UTC, in seconds.
    offset: i128,
    /// Daylight time, `None` for a rule of standard time alone.
    daylight: Option<Daylight<'a>>,
}

/// The daylight time of a footer rule, between two dates.
#[derive(Debug, Clone, Copy)]
struct Daylight<'a> {
    /// The abbreviation.
    abbreviation: &'a [u8],
    /// The offset east of UTC, in seconds.
    offset: i128,
    /// The date daylight time starts.
    start: Change,
    /// The date daylight time ends.
    end: Change,
}

/// The local time type a footer rule gives at an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuleType<'a> {
    /// The offset east of UTC, in seconds.
    offset: i128,
    /// Whether it is daylight time.
    daylight: bool,
    /// The abbreviation.
    abbreviation: &'a [u8],
}

/// A date of a footer rule and the local time it changes the clock at.
#[derive(Debug, Clone, Copy)]
struct Change {
    /// The date.
    date: ChangeDate,
    /// The local time of the change, in seconds after midnight.
    time: i128,
}

/// A date of a footer rule, in one of the three forms POSIX writes.
#[derive(Debug, Clone, Copy)]
enum ChangeDate {
    /// `Jn`: a day of the year from 1, which skips 29 February.
    Julian(i128),
    /// `n`: a zero-based day of the year.
    ZeroBased(i128),
    /// `Mm.w.d`: a weekday of a month.
    Month {
        /// The month, from 1.
        month: i128,
        /// The week of the month, 5 for its last.
        week: i128,
        /// The weekday, 0 for Sunday.
        weekday: i128,
    },
}

/// The six counts of a TZif header, which end it.
#[derive(Debug, Clone, Copy)]
struct Counts {
    /// The UT indicators.
    ut: u64,
    /// The standard time indicators.
    standard: u64,
    /// The leap seconds.
    leaps: u64,
    /// The transitions.
    times: u64,
    /// The local time types.
    types: u64,
    /// The bytes of the abbreviations.
    chars: u64,
}

impl Counts {
    /// Returns whether every count is one a signed 32-bit number holds.
    fn signed(&self) -> bool {
        [
            self.ut,
            self.standard,
            self.leaps,
            self.times,
            self.types,
            self.chars,
        ]
        .into_iter()
        .all(|count| count < 1 << 31)
    }
}

/// The text of a footer rule, read from the front.
#[derive(Debug)]
struct Text<'a> {
    /// The rule.
    text: &'a [u8],
    /// The place of the next character.
    at: usize,
}

impl<'a> Text<'a> {
    /// Returns a reader at the front of the rule `text`.
    fn new(text: &'a [u8]) -> Self {
        Self { text, at: 0 }
    }

    /// Returns the next character, `None` at the end.
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    /// Steps past the next character.
    fn bump(&mut self) {
        self.at += 1;
    }

    /// Steps past the next character, refusing the rule where it is not
    /// `char`.
    fn expect(&mut self, char: u8) -> Result<(), UnusableError> {
        if self.peek() != Some(char) {
            return Err(UnusableError::Footer);
        }
        self.bump();
        Ok(())
    }
}

/// Refuses data whose headers `zoneinfo` reads otherwise than RFC 8536.
///
/// `zoneinfo` reads a version of 1 for a NUL byte and the digit for an ASCII
/// digit, and fails on any other byte. A first header of version 1 has it
/// read the first block with no footer; any other has it read the second
/// block, and the footer after it where the second header is of version 2
/// or later. RFC 8536 reads the first block for a NUL byte alone, and the
/// footer after the second block whatever its version. Data that begins as
/// a TZif header begins, and ends before the version byte of either header,
/// is cut short.
fn check_headers(data: &[u8]) -> Result<(), UnusableError> {
    if !data.is_empty() && b"TZif".starts_with(data) {
        return Err(UnusableError::Short);
    }
    let first = version(data, 0).ok_or(UnusableError::NoData)?;
    if first == 1 {
        if data.get(4) != Some(&0) {
            return Err(UnusableError::VersionOne);
        }
        return Ok(());
    }
    // NOTE: Counts past a signed 32-bit number, or cut short, have `zoneinfo`
    // seek past the data, which the strict read refuses.
    let Some(counted) = counts(data, 0).filter(Counts::signed) else {
        return Ok(());
    };
    let second = HEADER + size(counted, 4);
    if tail(data, second).len() <= 4 {
        return Err(UnusableError::Short);
    }
    let later = version(data, second).ok_or(UnusableError::NoData)?;
    if later >= 2 {
        return Ok(());
    }
    let Some(counted) = counts(data, second) else {
        return Ok(());
    };
    let rest = tail(data, second + HEADER + size(counted, 8));
    if rest.starts_with(b"\n") && !rest.starts_with(b"\n\n") {
        return Err(UnusableError::VersionBelow);
    }
    Ok(())
}

/// Returns `data` from the place `at`, empty past its end, as Python slices
/// it.
fn tail(data: &[u8], at: u64) -> &[u8] {
    usize::try_from(at)
        .ok()
        .and_then(|at| data.get(at..))
        .unwrap_or_default()
}

/// Returns the version `zoneinfo` reads in the header at `at`, or `None`
/// where it finds none.
fn version(data: &[u8], at: u64) -> Option<u8> {
    match *tail(data, at).strip_prefix(b"TZif")?.first()? {
        0 => Some(1),
        byte @ b'0'..=b'9' => Some(byte - b'0'),
        _ => None,
    }
}

/// Returns the six counts of the header at `at`, or `None` where the data
/// ends first.
fn counts(data: &[u8], at: u64) -> Option<Counts> {
    let fields = tail(data, at + HEADER - 24).get(..24)?;
    let (fields, _) = fields.as_chunks::<4>();
    let mut read = fields
        .iter()
        .map(|&field| u64::from(u32::from_be_bytes(field)));
    Some(Counts {
        ut: read.next()?,
        standard: read.next()?,
        leaps: read.next()?,
        times: read.next()?,
        types: read.next()?,
        chars: read.next()?,
    })
}

/// Returns the bytes of the block `counts` count, with times of `time_size`
/// bytes.
fn size(counts: Counts, time_size: u64) -> u64 {
    let transition_bytes = counts.times * (time_size + 1);
    let leap_bytes = counts.leaps * (time_size + 4);
    transition_bytes + counts.types * 6 + counts.chars + leap_bytes + counts.standard + counts.ut
}

/// Reads the data block `zoneinfo` reads, refusing data a strict reader of
/// RFC 8536 refuses.
///
/// The strict reader reads the first block of data whose first version byte
/// is NUL, and else the second block and its footer, and holds the data to
/// every count and range the RFC gives, to the limits of its own types, and
/// a footer rule to the type of the last transition. Every offset stays
/// within a day of UTC, which Python's `datetime` holds.
fn read(data: &[u8]) -> Result<Block<'_>, UnusableError> {
    let counted = header(data, 0)?;
    if data.get(4) == Some(&0) {
        let (block, _) = block(tail(data, HEADER), counted, 4)?;
        return Ok(block);
    }
    let start = HEADER + size(counted, 4);
    let counted = header(data, start)?;
    let (mut block, rest) = block(tail(data, start + HEADER), counted, 8)?;
    let rule = footer(rest)?;
    if let Some(rule) = &rule {
        let daylight = rule.daylight.map(|daylight| daylight.offset);
        let mut offsets = [Some(rule.offset), daylight].into_iter().flatten();
        if offsets.any(|offset| offset.abs() >= DAY) {
            return Err(UnusableError::RuleOffset);
        }
        check_last_type(&block, rule)?;
    }
    block.rule = rule;
    Ok(block)
}

/// Returns the counts of the header at `at`, refusing counts that disagree.
///
/// [`check_headers`] has found the magic of each header within the data, so
/// only the counts remain.
fn header(data: &[u8], at: u64) -> Result<Counts, UnusableError> {
    let counted = counts(data, at).ok_or(UnusableError::Short)?;
    let agree = |count: u64| (count == 0) || (count == counted.types);
    if !agree(counted.ut)
        || !agree(counted.standard)
        || (counted.types == 0)
        || (counted.chars == 0)
    {
        return Err(UnusableError::Malformed);
    }
    Ok(counted)
}

/// Reads the data block that opens `rest`, with times of `time_size` bytes,
/// and returns it with the data after it.
fn block(rest: &[u8], counts: Counts, time_size: u8) -> Result<(Block<'_>, &[u8]), UnusableError> {
    let mut rest = rest;
    let wide = u64::from(time_size);
    let mut take = |size: u64| {
        let (part, after) = usize::try_from(size)
            .ok()
            .and_then(|size| rest.split_at_checked(size))
            .ok_or(UnusableError::Short)?;
        rest = after;
        Ok(part)
    };
    // Read the transitions and the type each names.
    let raw = take(counts.times * wide)?;
    let times = raw
        .chunks_exact(usize::from(time_size))
        .map(instant)
        .collect();
    let indices = take(counts.times)?;
    if indices
        .iter()
        .any(|&index| u64::from(index) >= counts.types)
    {
        return Err(UnusableError::Malformed);
    }
    // Read the local time types, each an offset, a daylight byte and the
    // start of its abbreviation. Python's `datetime` holds an offset
    // strictly within a day of UTC, and the strict reader within 25:59:59.
    let (records, _) = take(counts.types * 6)?.as_chunks::<6>();
    let offsets: Vec<i32> = records
        .iter()
        .map(|&[first, second, third, fourth, ..]| {
            i32::from_be_bytes([first, second, third, fourth])
        })
        .collect();
    if offsets
        .iter()
        .any(|&offset| i128::from(offset).abs() >= DAY)
    {
        return Err(UnusableError::Offset);
    }
    let daylight = records.iter().map(|record| record[4]).collect();
    // Each abbreviation runs from its start, on a character of UTF-8 text,
    // to a NUL within the abbreviation window.
    let text = take(counts.chars)?;
    if str::from_utf8(text).is_err() {
        return Err(UnusableError::Malformed);
    }
    let mut abbreviations = Vec::new();
    for start in records.iter().map(|record| usize::from(record[5])) {
        let named = text.get(start..).unwrap_or_default();
        let continuation = named
            .first()
            .is_some_and(|byte| (0x80..0xC0).contains(byte));
        let Some(length) = named.iter().position(|&byte| byte == 0) else {
            return Err(UnusableError::Malformed);
        };
        if continuation || (start + length >= ABBREVIATION_WINDOW) {
            return Err(UnusableError::Malformed);
        }
        abbreviations.push(&named[..length]);
    }
    // Leap seconds, which neither reader applies, then the indicators: a
    // standard indicator is 0 or 1, a UT indicator 1 only beside a standard
    // one.
    take(counts.leaps * (wide + 4))?;
    let standards = take(counts.standard)?;
    let uts = take(counts.ut)?;
    let malformed = if standards.is_empty() || uts.is_empty() {
        standards.iter().any(|&byte| byte > 1) || uts.iter().any(|&byte| byte != 0)
    } else {
        let mut pairs = standards.iter().zip(uts);
        pairs.any(|pair| !matches!(pair, (0, 0) | (1, 0 | 1)))
    };
    if malformed {
        return Err(UnusableError::Malformed);
    }
    let block = Block {
        times,
        indices,
        offsets,
        daylight,
        abbreviations,
        rule: None,
    };
    Ok((block, rest))
}

/// Returns the instant a time of TZif data holds, in four or eight bytes,
/// big-endian and signed.
fn instant(bytes: &[u8]) -> i64 {
    let sign = if bytes.first().is_some_and(|&byte| byte >= 0x80) {
        0xFF
    } else {
        0
    };
    let mut wide = [sign; 8];
    wide[8 - bytes.len()..].copy_from_slice(bytes);
    i64::from_be_bytes(wide)
}

/// Returns the rule of the footer `rest` opens with, `None` where it is
/// empty.
///
/// The footer is a line between two line breaks, the second within
/// [`FOOTER_MAX`] bytes of the first.
fn footer(rest: &[u8]) -> Result<Option<Rule<'_>>, UnusableError> {
    if rest.is_empty() {
        return Err(UnusableError::Short);
    }
    let end = rest
        .iter()
        .take(FOOTER_MAX + 1)
        .skip(1)
        .position(|&byte| byte == b'\n');
    let Some(length) = end.filter(|_| rest.starts_with(b"\n")) else {
        return Err(UnusableError::Footer);
    };
    if length == 0 {
        return Ok(None);
    }
    parse_rule(&rest[1..=length]).map(Some)
}

/// Refuses a footer rule that gives another type than the last transition
/// at its instant; a block with no transition has none to differ from.
///
/// A daylight type is one whose daylight byte is 1.
fn check_last_type(block: &Block<'_>, rule: &Rule<'_>) -> Result<(), UnusableError> {
    let (Some(&time), Some(&index)) = (block.times.last(), block.indices.last()) else {
        return Ok(());
    };
    let last = time.clamp(FIRST, LAST);
    let index = usize::from(index);
    let found = RuleType {
        offset: i128::from(block.offsets[index]),
        daylight: block.daylight[index] == 1,
        abbreviation: block.abbreviations[index],
    };
    if rule_type(rule, i128::from(last)) != found {
        return Err(UnusableError::Disagrees);
    }
    Ok(())
}

/// Parses the footer rule `text`, as POSIX writes the `TZ` variable.
///
/// An offset spells at most 24 hours, and the time of a change takes the
/// IANA extension, -167 to 167 hours. A rule of daylight time names both
/// dates. Every part that runs short of text fails on the part it misses.
fn parse_rule(text: &[u8]) -> Result<Rule<'_>, UnusableError> {
    let mut reader = Text::new(text);
    let name = abbreviation(&mut reader)?;
    let standard = offset(&mut reader)?;
    let mut daylight = None;
    let char = reader.peek();
    if is_abbreviation_character(char, false) || (char == Some(b'<')) {
        let other = abbreviation(&mut reader)?;
        let mut shifted = standard + 3_600;
        if reader.peek() != Some(b',') {
            shifted = offset(&mut reader)?;
        }
        reader.expect(b',')?;
        let start = change(&mut reader)?;
        reader.expect(b',')?;
        let end = change(&mut reader)?;
        daylight = Some(Daylight {
            abbreviation: other,
            offset: shifted,
            start,
            end,
        });
    }
    if reader.peek().is_some() {
        return Err(UnusableError::Footer);
    }
    Ok(Rule {
        abbreviation: name,
        offset: standard,
        daylight,
    })
}

/// Reads an abbreviation: three or more ASCII letters, or that many letters,
/// digits and signs between `<` and `>`.
fn abbreviation<'a>(reader: &mut Text<'a>) -> Result<&'a [u8], UnusableError> {
    let quoted = reader.peek() == Some(b'<');
    if quoted {
        reader.bump();
    }
    let start = reader.at;
    while is_abbreviation_character(reader.peek(), quoted) {
        if reader.at - start >= ABBREVIATION_MAX {
            return Err(UnusableError::Footer);
        }
        reader.bump();
    }
    let end = reader.at;
    if quoted {
        reader.expect(b'>')?;
    }
    if end - start < 3 {
        return Err(UnusableError::Footer);
    }
    Ok(&reader.text[start..end])
}

/// Returns whether `char` is a character of an abbreviation, one between
/// `<` and `>` where `quoted`.
fn is_abbreviation_character(char: Option<u8>, quoted: bool) -> bool {
    char.is_some_and(|char| {
        char.is_ascii_alphabetic() || (quoted && (char.is_ascii_digit() || b"+-".contains(&char)))
    })
}

/// Reads an offset, `[+-]h[h][:mm[:ss]]` west of UTC, and returns it in
/// seconds east of UTC.
fn offset(reader: &mut Text<'_>) -> Result<i128, UnusableError> {
    let sign = sign(reader);
    let hours = number(reader, 2, 0, 24)?;
    let seconds = clock(reader, hours)?;
    Ok(-sign * seconds)
}

/// Reads a date of a rule, and the local time it changes the clock at, by
/// default 02:00.
fn change(reader: &mut Text<'_>) -> Result<Change, UnusableError> {
    let date = match reader.peek() {
        Some(b'J') => {
            reader.bump();
            ChangeDate::Julian(number(reader, 3, 1, 365)?)
        }
        Some(b'M') => {
            reader.bump();
            let month = number(reader, 2, 1, 12)?;
            reader.expect(b'.')?;
            let week = digit(reader, 1, 5)?;
            reader.expect(b'.')?;
            let weekday = digit(reader, 0, 6)?;
            ChangeDate::Month {
                month,
                week,
                weekday,
            }
        }
        _ => ChangeDate::ZeroBased(number(reader, 3, 0, 365)?),
    };
    let mut time = 7_200;
    if reader.peek() == Some(b'/') {
        reader.bump();
        let sign = sign(reader);
        let hours = number(reader, 3, 0, 167)?;
        time = sign * clock(reader, hours)?;
    }
    Ok(Change { date, time })
}

/// Reads an optional sign, and returns -1 or 1.
fn sign(reader: &mut Text<'_>) -> i128 {
    let char = reader.peek();
    if matches!(char, Some(b'-' | b'+')) {
        reader.bump();
    }
    if char == Some(b'-') { -1 } else { 1 }
}

/// Reads the optional `:mm[:ss]` after `hours`, and returns the time in
/// seconds.
fn clock(reader: &mut Text<'_>, hours: i128) -> Result<i128, UnusableError> {
    let mut seconds = hours * 3_600;
    for unit in [60, 1] {
        if reader.peek() != Some(b':') {
            break;
        }
        reader.bump();
        seconds += unit * (10 * digit(reader, 0, 5)? + digit(reader, 0, 9)?);
    }
    Ok(seconds)
}

/// Reads a number of one to `digits` digits, from `least` to `most`.
fn number(
    reader: &mut Text<'_>,
    digits: usize,
    least: i128,
    most: i128,
) -> Result<i128, UnusableError> {
    let mut value = None;
    for _ in 0..digits {
        let Some(char) = reader.peek().filter(u8::is_ascii_digit) else {
            break;
        };
        value = Some(10 * value.unwrap_or(0) + i128::from(char - b'0'));
        reader.bump();
    }
    value
        .filter(|value| (least..=most).contains(value))
        .ok_or(UnusableError::Footer)
}

/// Reads one digit, from `least` to `most`.
fn digit(reader: &mut Text<'_>, least: i128, most: i128) -> Result<i128, UnusableError> {
    let value = reader
        .peek()
        .filter(u8::is_ascii_digit)
        .map(|char| i128::from(char - b'0'))
        .filter(|value| (least..=most).contains(value))
        .ok_or(UnusableError::Footer)?;
    reader.bump();
    Ok(value)
}

/// Returns the type `rule` gives at `instant`, as the strict reader gives
/// it.
fn rule_type<'a>(rule: &Rule<'a>, instant: i128) -> RuleType<'a> {
    let standard = RuleType {
        offset: rule.offset,
        daylight: false,
        abbreviation: rule.abbreviation,
    };
    let Some(daylight) = &rule.daylight else {
        return standard;
    };
    let moment = instant * NANOS;
    let (start, end) = daylight_span(rule.offset, daylight, year(moment));
    let inside = if start <= end {
        (start <= moment) && (moment < end)
    } else {
        !((end <= moment) && (moment < start))
    };
    if inside {
        return RuleType {
            offset: daylight.offset,
            daylight: true,
            abbreviation: daylight.abbreviation,
        };
    }
    standard
}

/// Returns the instant of the rule's first change after `instant`, `None`
/// where it has none.
///
/// `instant` is one the strict reader holds and no later than the 400 years
/// before its last, so the change is one it holds too.
fn next_change(rule: &Rule<'_>, instant: i128) -> Option<i128> {
    let daylight = rule.daylight.as_ref()?;
    let moment = instant * NANOS;
    let year = year(moment);
    let (start, end) = daylight_span(rule.offset, daylight, year);
    let (earlier, later) = (start.min(end), start.max(end));
    let change = if moment < earlier {
        earlier
    } else if moment < later {
        later
    } else {
        let (start, end) = daylight_span(rule.offset, daylight, year + 1);
        start.min(end)
    };
    // NOTE: A moment's whole seconds count toward the epoch, as the division
    // of two integers of Rust does.
    Some(change / NANOS)
}

/// Returns the moments in UTC `daylight` starts and ends in `year`, in
/// nanoseconds.
///
/// `offset` is standard time's. A start at the year's first moment whose
/// end, read in standard time, falls in another year is daylight time all
/// year: its end is the year's last moment.
fn daylight_span(offset: i128, daylight: &Daylight<'_>, year: i128) -> (i128, i128) {
    let start = change_moment(daylight.start, year, offset);
    let mut end = change_moment(daylight.end, year, daylight.offset);
    let first = days(year, 1, 1) * DAY * NANOS;
    if start == first {
        let least = days(-9999, 1, 1) * DAY * NANOS;
        let most = (days(10_000, 1, 1) * DAY * NANOS) - 1;
        let moved = (end + offset * NANOS).clamp(least, most);
        if self::year(moved) != year {
            end = days(year + 1, 1, 1) * DAY * NANOS - 1;
        }
    }
    (start, end)
}

/// Returns the moment in UTC of `change` in `year` at `offset`, held to that
/// year, in nanoseconds.
fn change_moment(change: Change, year: i128, offset: i128) -> i128 {
    let first = days(year, 1, 1) * DAY * NANOS;
    let last = days(year + 1, 1, 1) * DAY * NANOS - 1;
    let Some(date) = change_date(change.date, year) else {
        return last;
    };
    let shifted = change.time - offset;
    let (days, second) = (shifted.div_euclid(DAY), shifted.rem_euclid(DAY));
    let moment = ((date + days) * DAY + second) * NANOS;
    if self::year(moment) < year {
        return first;
    }
    if self::year(moment) > year {
        return last;
    }
    moment
}

/// Returns the day, counted from the epoch, `date` falls on in `year`,
/// `None` for none.
fn change_date(date: ChangeDate, year: i128) -> Option<i128> {
    let first = days(year, 1, 1);
    let leap = days(year + 1, 1, 1) - first == 366;
    match date {
        ChangeDate::Julian(day) => Some(first + day - 1 + i128::from(leap && (day >= 60))),
        ChangeDate::ZeroBased(day) => ((day != 365) || leap).then_some(first + day),
        ChangeDate::Month {
            month,
            week: 5,
            weekday: named,
        } => {
            let next_year = year + i128::from(month == 12);
            let next_month = month % 12 + 1;
            let end = days(next_year, next_month, 1) - 1;
            Some(end - (weekday(end) - named).rem_euclid(7))
        }
        ChangeDate::Month {
            month,
            week,
            weekday: named,
        } => {
            let start = days(year, month, 1);
            Some(start + (named - weekday(start)).rem_euclid(7) + 7 * (week - 1))
        }
    }
}

/// Returns the weekday of the day `day` counted from the epoch, 0 for
/// Sunday.
fn weekday(day: i128) -> i128 {
    (day + 4).rem_euclid(7)
}

/// Returns the year of the moment `moment`, in nanoseconds from the epoch.
fn year(moment: i128) -> i128 {
    civil_year(moment.div_euclid(DAY * NANOS))
}

/// Returns the days from the epoch to a date of the proleptic Gregorian
/// calendar.
fn days(year: i128, month: i128, day: i128) -> i128 {
    let year = year - i128::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let shift = if month > 2 { -3 } else { 9 };
    let of_year = (153 * (month + shift) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    days - 719_468
}

/// Returns the year of the day `day` counted from the epoch.
fn civil_year(day: i128) -> i128 {
    let day = day + 719_468;
    let era = day.div_euclid(146_097);
    let of_era = day - era * 146_097;
    let years = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * years + years / 4 - years / 100);
    let month = (5 * of_year + 2) / 153;
    years + era * 400 + i128::from(month >= 10)
}

/// Refuses data `zoneinfo` reads otherwise than RFC 8536 specifies.
///
/// `zoneinfo` reads some rules otherwise ([`check_rule`]). It finds an
/// instant's type by bisecting the transitions, which finds another where an
/// instant is below the one before it. It gives the first type that is not
/// daylight time before the first transition, where RFC 8536 gives the
/// first type. It finds the offset of a local time in tables of the
/// transitions' wall-clock times ([`check_walls`]), and gives each daylight
/// type an offset from standard time ([`daylight_offsets`]), failing on one
/// of a day or more. And it writes the offset of a local time up to the
/// last transition's wall-clock time by its transitions, not by the rule.
fn check_reading(block: &Block<'_>) -> Result<(), UnusableError> {
    if let Some(rule) = &block.rule {
        check_rule(rule)?;
    }
    let (Some(&first), Some(&last)) = (block.times.first(), block.times.last()) else {
        return Ok(());
    };
    if block.times.windows(2).any(|pair| pair[1] < pair[0]) {
        return Err(UnusableError::Descending);
    }
    // NOTE: The strict reader reads an instant past its last 400 years
    // before, so a transition in those last 400 years misreads it.
    if last > LAST - CYCLE {
        return Err(UnusableError::Late);
    }
    if first <= EARLIEST {
        return Err(UnusableError::Early);
    }
    // NOTE: `zoneinfo`'s C module takes the first type that is not daylight
    // time, or type 0 where every type is.
    let standard = block.daylight.iter().position(|&flag| flag == 0);
    if block.offsets[standard.unwrap_or(0)] != block.offsets[0] {
        return Err(UnusableError::DaylightFirst);
    }
    check_walls(block)?;
    if daylight_offsets(block)
        .into_iter()
        .any(|offset| offset.abs() >= DAY)
    {
        return Err(UnusableError::DaylightDay);
    }
    if let Some(rule) = &block.rule {
        let change = next_change(rule, i128::from(last.max(FIRST)));
        if change.is_some_and(|change| change - i128::from(last) <= TRANSITION_MARGIN) {
            return Err(UnusableError::RuleNear);
        }
    }
    Ok(())
}

/// Refuses a rule of daylight time `zoneinfo` reads otherwise.
///
/// `zoneinfo`'s C module reads a zero-based day `n` one day early, and `J59`
/// as 29 February in a leap year; it fails at each instant of daylight time
/// a day or more from standard time; and it finds the type of an instant by
/// the dates of its year in UTC and the offset it writes by those of its
/// local year, which give another type where the two dates lie within
/// [`RULE_MARGIN`] of each other or of an end of the year.
fn check_rule(rule: &Rule<'_>) -> Result<(), UnusableError> {
    let Some(daylight) = &rule.daylight else {
        return Ok(());
    };
    let mut spans = [(0, 0); 2];
    for (found, change) in spans.iter_mut().zip([daylight.start, daylight.end]) {
        *found = span(change).ok_or(UnusableError::RuleDay)?;
        if matches!(change.date, ChangeDate::Julian(59)) {
            return Err(UnusableError::RuleJ59);
        }
    }
    if (daylight.offset - rule.offset).abs() >= DAY {
        return Err(UnusableError::RuleApart);
    }
    let [start, end] = spans;
    let inside = |(earliest, latest): (i128, i128)| {
        (earliest > RULE_MARGIN) && (latest < YEAR - RULE_MARGIN)
    };
    let apart = (start.1 + RULE_MARGIN < end.0) || (end.1 + RULE_MARGIN < start.0);
    if !(inside(start) && inside(end) && apart) {
        return Err(UnusableError::RuleMargin);
    }
    Ok(())
}

/// Returns the earliest and the latest second of the year `change` falls
/// on, over every year, or `None` for a zero-based day, which `zoneinfo`
/// reads a day early.
fn span(change: Change) -> Option<(i128, i128)> {
    let days = match change.date {
        ChangeDate::ZeroBased(_) => return None,
        ChangeDate::Julian(day) => (day - 1, if day >= 60 { day } else { day - 1 }),
        ChangeDate::Month { month, week, .. } => {
            let months = usize::try_from(month - 1).unwrap_or_default();
            let before: i128 = MONTH_DAYS.iter().take(months).sum();
            let length = MONTH_DAYS.get(months).copied().unwrap_or_default();
            let spans = [0, 1].map(|leap| {
                let leap_in_month = if month == 2 { leap } else { 0 };
                let leap_before_month = if month > 2 { leap } else { 0 };
                let last = before + leap_before_month;
                let last = last
                    + if week == 5 {
                        length + leap_in_month
                    } else {
                        7 * week
                    };
                (last - 7, last - 1)
            });
            (spans[0].0.min(spans[1].0), spans[0].1.max(spans[1].1))
        }
    };
    Some((days.0 * DAY + change.time, days.1 * DAY + change.time))
}

/// Refuses transitions whose wall-clock times `zoneinfo`'s tables misread.
///
/// `zoneinfo`'s C module holds each transition at the larger and at the
/// smaller of the offsets before and after it, one table for each fold, the
/// offset before the first being type 0's. A transition that sets the clock
/// back past the one before puts a table out of order; and where two in a
/// row set it back, a local time the first repeats is looked up in the
/// table of the second fold if it reaches the second's smaller wall-clock
/// time, which finds the type of the second. A local time that one
/// transition skips and another repeats is refused too: RFC 8536's instants
/// give it no one offset, and the tables give it one. With the tables in
/// order, two such transitions are next to each other, so each transition is
/// checked against the one before it.
fn check_walls(block: &Block<'_>) -> Result<(), UnusableError> {
    let mut last: Option<(i128, i128)> = None;
    let mut previous = 0;
    let mut set_back = false;
    let mut set_forward = false;
    for (&time, &index) in block.times.iter().zip(block.indices) {
        let index = usize::from(index);
        let (one, other) = (block.offsets[previous], block.offsets[index]);
        let walls = (
            i128::from(time) + i128::from(one.max(other)),
            i128::from(time) + i128::from(one.min(other)),
        );
        if last.is_some_and(|last| (walls.0 < last.0) || (walls.1 < last.1)) {
            return Err(UnusableError::SetBack);
        }
        let sets_back = one > other;
        if set_back && sets_back && last.is_some_and(|last| last.0 > walls.1) {
            return Err(UnusableError::SetBacks);
        }
        let sets_forward = one < other;
        let turns = (set_forward && sets_back) || (set_back && sets_forward);
        if turns && last.is_some_and(|last| walls.1 < last.0) {
            return Err(UnusableError::SkippedAndRepeated);
        }
        last = Some(walls);
        previous = index;
        set_back = sets_back;
        set_forward = sets_forward;
    }
    Ok(())
}

/// Returns the offsets from standard time `zoneinfo` gives the daylight
/// types transitions find one for.
///
/// As `utcoff_to_dstoff` of its C module computes them: at the first
/// transition to the type after the first transition, its offset less that
/// of the type before it where that is standard time, or else, for any type
/// but the last, less that of the type after it where that is.
fn daylight_offsets(block: &Block<'_>) -> Vec<i128> {
    let mut found: Vec<(usize, i128)> = Vec::new();
    let offset = |index: usize| i128::from(block.offsets[index]);
    for at in 1..block.indices.len() {
        let index = usize::from(block.indices[at]);
        if (block.daylight[index] == 0) || found.iter().any(|&(known, _)| known == index) {
            continue;
        }
        let before = usize::from(block.indices[at - 1]);
        let mut shift = 0;
        if block.daylight[before] == 0 {
            shift = offset(index) - offset(before);
        }
        let has_next_type = index + 1 < block.offsets.len();
        if (shift == 0)
            && has_next_type
            && let Some(&after) = block.indices.get(at + 1)
        {
            let after = usize::from(after);
            if block.daylight[after] != 0 {
                continue;
            }
            shift = offset(index) - offset(after);
        }
        if shift != 0 {
            found.push((index, shift));
        }
    }
    found.into_iter().map(|(_, shift)| shift).collect()
}
