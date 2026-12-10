//! Tests for the judge of a zone file: what the function differential
//! cannot show.
//!
//! The differential holds [`tzif::refusal`] to v1 on drawn zone files. These
//! tests pin v1's own cases of it, so the suite meets every reason and both
//! sides of each bound without a second engine: each zone file v1's tests
//! refuse, with v1's reason; each footer rule outside the grammar; and each
//! file v1's tests read, with the stamp v1 writes from it. Three rows more
//! reach what v1's tests leave to its other paths: a date in the last week
//! of a month, in December and elsewhere, and daylight time from a year's
//! first moment that ends inside the year. Fifteen hold the order of the
//! judge's checks, which v1's tests leave to one fault a file: each file has
//! the faults of two checks in a row, and is refused for the one v1 checks
//! first. Each answer is v1's under CPython 3.14.6.

use std::fs;

use test_case::test_case;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::tzif;
use wiki_pytext::time::tzif::UnusableError;

use crate::support::TestResult;

/// A day, in seconds.
const DAY: i64 = 86_400;

/// 2020-01-01T00:00:00Z.
const NEW_YEAR: i64 = 1_577_836_800;

/// 2020-03-06T00:00:00Z: two days before the second Sunday of March 2020,
/// the start of daylight time by the rule `M3.2.0`.
const MARCH_6: i64 = 1_583_452_800;

/// The start of Eastern daylight time in 2020, 2020-03-08T07:00:00Z.
const MARCH_8: i64 = 1_583_650_800;

/// The end of Eastern daylight time in 2020, 2020-11-01T06:00:00Z.
const NOVEMBER_1: i64 = 1_604_210_400;

/// 2001-09-09T01:46:40Z: the instant of a transition with no other meaning.
const TRANSITION: i64 = 1_000_000_000;

/// 9599-12-30T22:00:00Z: the last instant a transition may come at, 400
/// years before the last instant the strict reader holds.
const LAST_TRANSITION: i64 = 240_779_426_400;

/// The first instant a first transition may come at, `i64::MAX` seconds
/// before the last second of 9999.
const FIRST_TRANSITION: i64 = i64::MIN + 253_402_300_800;

/// -10000-07-01T00:00:00Z: a summer before the strict reader's first year.
const BEFORE_THE_FIRST_YEAR: i64 = -377_721_014_400;

/// 9600-01-01T00:00:00Z.
const YEAR_9600: i64 = 240_779_520_000;

/// 2021-06-01T00:00:00Z.
const JUNE_2021: i64 = 1_622_505_600;

/// 2021-04-08T00:00:00Z: two days before day `J100` of 2021.
const APRIL_8_2021: i64 = 1_617_840_000;

/// 2030-12-31T23:00:00Z.
const END_OF_2030: i64 = 1_924_988_400;

/// 1960-03-10T00:00:00Z.
const MARCH_1960: i64 = -309_657_600;

/// A rule of daylight time an hour east of UTC from the 100th to the 200th
/// day of the year, named as every type of the data that goes with it is.
const SUMMER_RULE: &[u8] = b"\nXYZ0ABC,J100/0,J200/0\n";

/// 2001-07-18T23:00:00Z: the end of daylight time by [`SUMMER_RULE`] in
/// 2001.
const SUMMER_END: i64 = 995_497_200;

/// Eastern Standard Time, its abbreviation starting the abbreviations.
const EST: (i32, u8, u8) = (-18_000, 0, 0);

/// The parts TZif data is written from, as v1's tests write it.
///
/// Data of version NUL is one header and a block of 32-bit times. A later
/// version adds a block of no transitions under the first header, then a
/// second header and the block of 64-bit times, and the footer.
#[derive(Debug, Clone)]
struct Tzif {
    /// Each transition's instant and the index of its type.
    transitions: Vec<(i64, u8)>,
    /// Each local time type's offset, daylight byte and abbreviation start.
    types: Vec<(i32, u8, u8)>,
    /// The abbreviations.
    chars: Vec<u8>,
    /// The footer, with its line breaks.
    footer: Vec<u8>,
    /// The version byte of the first header.
    version: u8,
    /// The version byte of the second header, the first's by default.
    later: Option<u8>,
    /// The standard indicators.
    standard: Vec<u8>,
    /// The UT indicators.
    ut: Vec<u8>,
}

impl Tzif {
    /// Returns the parts of data of version 2 with one type, UTC, no
    /// transition and an empty footer.
    fn new() -> Self {
        Self {
            transitions: Vec::new(),
            types: vec![(0, 0, 0)],
            chars: b"UTC\0".to_vec(),
            footer: b"\n\n".to_vec(),
            version: b'2',
            later: None,
            standard: Vec::new(),
            ut: Vec::new(),
        }
    }

    fn transitions(mut self, transitions: &[(i64, u8)]) -> Self {
        self.transitions = transitions.to_vec();
        self
    }

    fn types(mut self, types: &[(i32, u8, u8)]) -> Self {
        self.types = types.to_vec();
        self
    }

    fn chars(mut self, chars: &[u8]) -> Self {
        self.chars = chars.to_vec();
        self
    }

    fn footer(mut self, footer: &[u8]) -> Self {
        self.footer = footer.to_vec();
        self
    }

    fn version(mut self, version: u8) -> Self {
        self.version = version;
        self
    }

    fn later(mut self, later: u8) -> Self {
        self.later = Some(later);
        self
    }

    fn indicators(mut self, standard: &[u8], ut: &[u8]) -> Self {
        self.standard = standard.to_vec();
        self.ut = ut.to_vec();
        self
    }

    /// Returns the header of a block of `count` transitions.
    fn header(&self, version: u8, count: usize) -> Vec<u8> {
        let mut header = b"TZif".to_vec();
        header.push(version);
        header.extend([0; 15]);
        let counts = [
            self.ut.len(),
            self.standard.len(),
            0,
            count,
            self.types.len(),
            self.chars.len(),
        ];
        for count in counts {
            header.extend(u32::try_from(count).expect("a count fits").to_be_bytes());
        }
        header
    }

    /// Returns the block of the transitions `listed`, with times of four
    /// bytes or of eight.
    fn block(&self, listed: &[(i64, u8)], wide: bool) -> Vec<u8> {
        let mut block = Vec::new();
        for (instant, _) in listed {
            if wide {
                block.extend(instant.to_be_bytes());
            } else {
                block.extend(i32::try_from(*instant).expect("a time fits").to_be_bytes());
            }
        }
        block.extend(listed.iter().map(|(_, index)| index));
        for (offset, daylight, start) in &self.types {
            block.extend(offset.to_be_bytes());
            block.extend([daylight, start]);
        }
        block.extend(&self.chars);
        block.extend(&self.standard);
        block.extend(&self.ut);
        block
    }

    /// Returns the data.
    fn data(&self) -> Vec<u8> {
        if self.version == 0 {
            let mut data = self.header(0, self.transitions.len());
            data.extend(self.block(&self.transitions, false));
            return data;
        }
        let mut data = self.header(self.version, 0);
        data.extend(self.block(&[], false));
        data.extend(self.header(self.later.unwrap_or(self.version), self.transitions.len()));
        data.extend(self.block(&self.transitions, true));
        data.extend(&self.footer);
        data
    }
}

/// Returns the TZif data of a zone file that writes stamps: Eastern time,
/// standard from 2020's first instant, then by its rule.
fn clean() -> Vec<u8> {
    Tzif::new()
        .transitions(&[(NEW_YEAR, 0)])
        .types(&[EST])
        .chars(b"EST\0")
        .footer(b"\nEST5EDT,M3.2.0,M11.1.0\n")
        .data()
}

/// Returns the TZif data of a zone whose last transition is the first to a
/// daylight time type that is not the last type, from a standard time type
/// at the same offset: `zoneinfo` looks past the transitions for the type
/// after it, under the Python releases that read past them.
fn last_from_standard() -> Vec<u8> {
    Tzif::new()
        .transitions(&[(MARCH_6, 2), (MARCH_6 + 30 * DAY, 1)])
        .types(&[(0, 0, 0), (3_600, 1, 4), (3_600, 0, 8)])
        .chars(b"AAA\0BBB\0CCC\0")
        .data()
}

/// Returns the TZif data of such a zone whose last transition is from a
/// daylight time type.
fn last_from_daylight() -> Vec<u8> {
    Tzif::new()
        .transitions(&[(MARCH_6, 1), (MARCH_6 + 30 * DAY, 2)])
        .types(&[(0, 0, 0), (3_600, 1, 4), (7_200, 1, 8), (0, 0, 12)])
        .chars(b"AAA\0BBB\0CCC\0DDD\0")
        .data()
}

/// Returns the first `length` bytes of `data`.
fn cut(mut data: Vec<u8>, length: usize) -> Vec<u8> {
    data.truncate(length);
    data
}

/// Returns the place of the second header of `data`.
fn second_header(data: &[u8]) -> usize {
    data.windows(4)
        .rposition(|window| window == b"TZif")
        .expect("the data should hold a second header")
}

/// TZif data v1 refuses, with its reason.
struct Refused {
    name: &'static str,
    data: Vec<u8>,
    reason: UnusableError,
}

impl Refused {
    fn new(name: &'static str, data: Vec<u8>, reason: UnusableError) -> Self {
        Self { name, data, reason }
    }
}

/// Checks each zone file v1's tests refuse against v1's reason: data
/// `zoneinfo` finds no TZif data in, data whose headers it reads otherwise
/// than RFC 8536, data a strict reader refuses, an offset Python's
/// `datetime` does not hold, and transitions and footer rules `zoneinfo`
/// reads otherwise, a second either side of each bound with the table of
/// [`a_zone_file_v1_reads_writes_v1s_stamp`]; and files with the faults of
/// two checks in a row, refused for the one v1 checks first.
#[test]
fn a_zone_file_v1_refuses_is_refused_for_v1s_reason() {
    let rows = [
        Refused::new(
            "no tzif data",
            b"Not a zone file.\n".to_vec(),
            UnusableError::NoData,
        ),
        Refused::new("empty", Vec::new(), UnusableError::NoData),
        Refused::new(
            "version not a digit",
            Tzif::new().version(b'x').data(),
            UnusableError::NoData,
        ),
        Refused::new(
            "second version not a digit",
            Tzif::new().later(b'x').data(),
            UnusableError::NoData,
        ),
        Refused::new(
            "version one",
            Tzif::new().version(b'1').data(),
            UnusableError::VersionOne,
        ),
        Refused::new(
            "version below",
            Tzif::new()
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5\n")
                .later(0)
                .data(),
            UnusableError::VersionBelow,
        ),
        Refused::new(
            "cut before the version byte",
            b"TZif".to_vec(),
            UnusableError::Short,
        ),
        Refused::new("cut in the magic", b"TZ".to_vec(), UnusableError::Short),
        Refused::new("cut in its header", cut(clean(), 30), UnusableError::Short),
        Refused::new(
            "cut in its first block",
            cut(clean(), second_header(&clean()) - 1),
            UnusableError::Short,
        ),
        Refused::new(
            "cut before the second version byte",
            cut(clean(), second_header(&clean()) + 4),
            UnusableError::Short,
        ),
        Refused::new(
            "cut in a second header below version 2",
            cut(
                Tzif::new().later(0).data(),
                second_header(&Tzif::new().later(0).data()) + 30,
            ),
            UnusableError::Short,
        ),
        Refused::new("cut in its block", cut(clean(), 100), UnusableError::Short),
        Refused::new(
            "no footer",
            Tzif::new().footer(b"").data(),
            UnusableError::Short,
        ),
        Refused::new(
            "transition of a missing type",
            Tzif::new().transitions(&[(NEW_YEAR, 1)]).data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "ut indicators of another count",
            Tzif::new().indicators(b"", b"\0\0").data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "standard indicator past one",
            Tzif::new().indicators(b"\x02", b"").data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "ut indicator without a standard one",
            Tzif::new().indicators(b"\0", b"\x01").data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "ut indicator alone",
            Tzif::new().indicators(b"", b"\x01").data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "abbreviation without nul",
            Tzif::new().chars(b"UTC").data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "abbreviations not utf8",
            Tzif::new().chars(b"\xffUTC\0").data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "abbreviation inside a character",
            Tzif::new()
                .types(&[(0, 0, 1)])
                .chars(b"\xc3\xa9UTC\0")
                .data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "abbreviation past byte 255",
            Tzif::new()
                .chars(&[b"U".repeat(256).as_slice(), b"\0"].concat())
                .data(),
            UnusableError::Malformed,
        ),
        Refused::new(
            "offset a day east",
            Tzif::new().types(&[(86_400, 0, 0)]).data(),
            UnusableError::Offset,
        ),
        Refused::new(
            "offset a day west",
            Tzif::new().types(&[(-86_400, 0, 0)]).data(),
            UnusableError::Offset,
        ),
        Refused::new(
            "offset 26h",
            Tzif::new().types(&[(93_600, 0, 0)]).data(),
            UnusableError::Offset,
        ),
        Refused::new(
            "rule a day from utc",
            Tzif::new().footer(b"\nXXX-24\n").data(),
            UnusableError::RuleOffset,
        ),
        Refused::new(
            "rule daylight a day from utc",
            Tzif::new().footer(b"\nXXX-23YYY,M3.2.0,M11.1.0\n").data(),
            UnusableError::RuleOffset,
        ),
        Refused::new(
            "footer without a line break",
            Tzif::new().footer(b"UTC0\n").data(),
            UnusableError::Footer,
        ),
        Refused::new(
            "footer without an end",
            Tzif::new().footer(b"\nUTC0").data(),
            UnusableError::Footer,
        ),
        Refused::new(
            "footer disagrees",
            Tzif::new()
                .transitions(&[(MARCH_6, 0)])
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nCET-1\n")
                .data(),
            UnusableError::Disagrees,
        ),
        Refused::new(
            "footer disagrees with a daylight byte of 2",
            Tzif::new()
                .transitions(&[(MARCH_8, 1)])
                .types(&[EST, (-14_400, 2, 4)])
                .chars(b"EST\0EDT\0")
                .footer(b"\nEST5EDT,M3.2.0,M11.1.0\n")
                .data(),
            UnusableError::Disagrees,
        ),
        Refused::new(
            "descending",
            Tzif::new()
                .transitions(&[(MARCH_6 + 600, 0), (MARCH_6, 0)])
                .data(),
            UnusableError::Descending,
        ),
        Refused::new(
            "descending by a second",
            Tzif::new()
                .transitions(&[(MARCH_6 + 1, 0), (MARCH_6, 0)])
                .data(),
            UnusableError::Descending,
        ),
        Refused::new(
            "late",
            Tzif::new().transitions(&[(YEAR_9600, 0)]).data(),
            UnusableError::Late,
        ),
        Refused::new(
            "late by a second",
            Tzif::new().transitions(&[(LAST_TRANSITION + 1, 0)]).data(),
            UnusableError::Late,
        ),
        Refused::new(
            "early",
            Tzif::new().transitions(&[(i64::MIN, 0)]).data(),
            UnusableError::Early,
        ),
        Refused::new(
            "early by a second",
            Tzif::new()
                .transitions(&[(FIRST_TRANSITION - 1, 1), (TRANSITION, 2)])
                .types(&[(0, 0, 0), (7_200, 0, 4), (3_600, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::Early,
        ),
        Refused::new(
            "daylight first",
            Tzif::new()
                .transitions(&[(MARCH_6, 1)])
                .types(&[(3_600, 1, 0), (0, 0, 4)])
                .chars(b"XDT\0XST\0")
                .data(),
            UnusableError::DaylightFirst,
        ),
        Refused::new(
            "set back",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 600, 2)])
                .types(&[(0, 0, 0), (7_200, 0, 4), (-7_200, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SetBack,
        ),
        Refused::new(
            "set back past the larger wall clock time",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 600, 2)])
                .types(&[(36_000, 0, 0), (0, 0, 4), (3_600, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SetBack,
        ),
        Refused::new(
            "set backs that meet",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 3_600, 2)])
                .types(&[(7_200, 0, 0), (3_600, 0, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SetBacks,
        ),
        Refused::new(
            "set backs",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 5_400, 2)])
                .types(&[(7_200, 0, 0), (3_600, 0, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SetBacks,
        ),
        Refused::new(
            "skipped and repeated",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 1, 2)])
                .types(&[(0, 0, 0), (3_600, 0, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SkippedAndRepeated,
        ),
        Refused::new(
            "skipped and repeated at one instant",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6, 2)])
                .types(&[(0, 0, 0), (3_600, 0, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SkippedAndRepeated,
        ),
        Refused::new(
            "skipped and repeated for a second",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 3_599, 2)])
                .types(&[(0, 0, 0), (3_600, 0, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SkippedAndRepeated,
        ),
        Refused::new(
            "repeated and skipped",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 1, 2)])
                .types(&[(3_600, 0, 0), (0, 0, 4), (3_600, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SkippedAndRepeated,
        ),
        Refused::new(
            "daylight day",
            Tzif::new()
                .transitions(&[
                    (MARCH_6, 0),
                    (MARCH_6 + 30 * DAY, 1),
                    (MARCH_6 + 60 * DAY, 0),
                ])
                .types(&[(-7_200, 0, 0), (79_200, 1, 4)])
                .chars(b"AAA\0BBB\0")
                .data(),
            UnusableError::DaylightDay,
        ),
        Refused::new(
            "daylight day from the type after",
            Tzif::new()
                .transitions(&[
                    (MARCH_6, 0),
                    (MARCH_6 + 30 * DAY, 1),
                    (MARCH_6 + 60 * DAY, 2),
                ])
                .types(&[(43_200, 0, 0), (43_200, 1, 4), (-43_200, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::DaylightDay,
        ),
        Refused::new(
            "rule day",
            Tzif::new()
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,59,M11.1.0\n")
                .data(),
            UnusableError::RuleDay,
        ),
        Refused::new(
            "rule day past a short year",
            Tzif::new()
                .transitions(&[(JUNE_2021, 0)])
                .types(&[(-14_400, 1, 0)])
                .chars(b"EDT\0")
                .footer(b"\nEST5EDT,0,365\n")
                .data(),
            UnusableError::RuleDay,
        ),
        Refused::new(
            "rule all year west of utc",
            Tzif::new()
                .transitions(&[(JUNE_2021, 0)])
                .types(&[(-14_400, 1, 0)])
                .chars(b"EDT\0")
                .footer(b"\nXXX3EDT4,0/0,J365/23\n")
                .data(),
            UnusableError::RuleDay,
        ),
        Refused::new(
            "rule all year east of utc",
            Tzif::new()
                .transitions(&[(MARCH_6, 1)])
                .types(&[(0, 0, 0), (3_600, 1, 4)])
                .chars(b"+00\0+01\0")
                .footer(b"\nXXX-2<+01>-1,0/0,J365/23\n")
                .data(),
            UnusableError::RuleDay,
        ),
        Refused::new(
            "rule all year behind standard time from a year end",
            Tzif::new()
                .transitions(&[(END_OF_2030, 1)])
                .types(&[(3_600, 0, 0), (0, 1, 4)])
                .chars(b"+01\0+00\0")
                .footer(b"\n<+01>-1<+00>0,0/0,J365/23\n")
                .data(),
            UnusableError::RuleDay,
        ),
        Refused::new(
            "rule all year from a year start that ends inside the year",
            Tzif::new()
                .transitions(&[(MARCH_6, 1)])
                .types(&[(3_600, 0, 0), (0, 1, 4)])
                .chars(b"XXX\0YYY\0")
                .footer(b"\nXXX-1YYY0,0/0,J200\n")
                .data(),
            UnusableError::RuleDay,
        ),
        Refused::new(
            "rule j59",
            Tzif::new()
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M3.2.0,J59\n")
                .data(),
            UnusableError::RuleJ59,
        ),
        Refused::new(
            "rule apart",
            Tzif::new()
                .types(&[(-43_200, 0, 0)])
                .chars(b"AAA\0")
                .footer(b"\nAAA12BBB-12,M3.2.0,M11.1.0\n")
                .data(),
            UnusableError::RuleApart,
        ),
        Refused::new(
            "rule margin year end",
            Tzif::new()
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M1.1.0,M11.1.0\n")
                .data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "rule margin at a week 4 year end",
            Tzif::new()
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M3.2.0,M12.4.0/0\n")
                .data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "rule margin at the last week of a year after a transition",
            Tzif::new()
                .transitions(&[(MARCH_6, 0)])
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M3.2.0,M12.5.0\n")
                .data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "rule margin dates",
            Tzif::new()
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M3.2.0,M3.3.0\n")
                .data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "rule margin all year",
            Tzif::new()
                .transitions(&[(MARCH_6, 0)])
                .types(&[(7_200, 1, 0)])
                .chars(b"BBB\0")
                .footer(b"\nAAA-1BBB-2,J1/0,J365/26\n")
                .data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "rule margin at a year start",
            Tzif::new().footer(b"\nABC0XYZ,J4/0,J200\n").data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "rule margin at a year end",
            Tzif::new().footer(b"\nABC0XYZ,J100,J361/24\n").data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "rule margin between the dates",
            Tzif::new().footer(b"\nABC0XYZ,J100/0,J104/0\n").data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "rule near",
            Tzif::new()
                .transitions(&[(MARCH_6, 0)])
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M3.2.0,M11.1.0\n")
                .data(),
            UnusableError::RuleNear,
        ),
        Refused::new(
            "rule near before 1970",
            Tzif::new()
                .transitions(&[(MARCH_1960, 0)])
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M3.2.0,M11.1.0\n")
                .data(),
            UnusableError::RuleNear,
        ),
        Refused::new(
            "rule near at four days",
            Tzif::new()
                .transitions(&[(SUMMER_END - 4 * DAY, 1)])
                .types(&[(7_200, 0, 0), (3_600, 1, 0)])
                .chars(b"ABC\0")
                .footer(SUMMER_RULE)
                .data(),
            UnusableError::RuleNear,
        ),
        Refused::new(
            "rule offset and disagrees",
            Tzif::new()
                .transitions(&[(MARCH_6, 0)])
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nXXX-24\n")
                .data(),
            UnusableError::RuleOffset,
        ),
        Refused::new(
            "disagrees and rule day",
            Tzif::new()
                .transitions(&[(MARCH_6, 0)])
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nCET-1CEST,100,M10.5.0\n")
                .data(),
            UnusableError::Disagrees,
        ),
        Refused::new(
            "rule j59 then rule day",
            Tzif::new().footer(b"\nAAA0BBB,J59,100\n").data(),
            UnusableError::RuleJ59,
        ),
        Refused::new(
            "rule day then rule j59",
            Tzif::new().footer(b"\nAAA0BBB,100,J59\n").data(),
            UnusableError::RuleDay,
        ),
        Refused::new(
            "rule day and apart",
            Tzif::new()
                .types(&[(-43_200, 0, 0)])
                .chars(b"AAA\0")
                .footer(b"\nAAA12BBB-12,100,M11.1.0\n")
                .data(),
            UnusableError::RuleDay,
        ),
        Refused::new(
            "rule j59 and apart",
            Tzif::new()
                .types(&[(-43_200, 0, 0)])
                .chars(b"AAA\0")
                .footer(b"\nAAA12BBB-12,J59,M11.1.0\n")
                .data(),
            UnusableError::RuleJ59,
        ),
        Refused::new(
            "rule apart and margin",
            Tzif::new()
                .types(&[(-43_200, 0, 0)])
                .chars(b"AAA\0")
                .footer(b"\nAAA12BBB-12,M1.1.0,M11.1.0\n")
                .data(),
            UnusableError::RuleApart,
        ),
        Refused::new(
            "rule margin and descending",
            Tzif::new()
                .transitions(&[(MARCH_6 + 600, 0), (MARCH_6, 0)])
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M3.2.0,M3.3.0\n")
                .data(),
            UnusableError::RuleMargin,
        ),
        Refused::new(
            "descending and late",
            Tzif::new()
                .transitions(&[(LAST_TRANSITION + 2, 0), (LAST_TRANSITION + 1, 0)])
                .data(),
            UnusableError::Descending,
        ),
        Refused::new(
            "late and early",
            Tzif::new()
                .transitions(&[(FIRST_TRANSITION - 1, 0), (LAST_TRANSITION + 1, 0)])
                .data(),
            UnusableError::Late,
        ),
        Refused::new(
            "early and daylight first",
            Tzif::new()
                .transitions(&[(FIRST_TRANSITION - 1, 1)])
                .types(&[(3_600, 1, 0), (0, 0, 4)])
                .chars(b"XDT\0XST\0")
                .data(),
            UnusableError::Early,
        ),
        Refused::new(
            "daylight first and set back",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 600, 2)])
                .types(&[(3_600, 1, 0), (0, 0, 4), (-7_200, 0, 8)])
                .chars(b"XDT\0XST\0YST\0")
                .data(),
            UnusableError::DaylightFirst,
        ),
        Refused::new(
            "set back and set backs",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 600, 2)])
                .types(&[(7_200, 0, 0), (3_600, 0, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SetBack,
        ),
        Refused::new(
            "set back and daylight day",
            Tzif::new()
                .transitions(&[
                    (MARCH_6, 0),
                    (MARCH_6 + 30 * DAY, 1),
                    (MARCH_6 + 60 * DAY, 0),
                    (MARCH_6 + 60 * DAY + 600, 2),
                ])
                .types(&[(-7_200, 0, 0), (79_200, 1, 4), (-36_000, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            UnusableError::SetBack,
        ),
        Refused::new(
            "daylight day and rule near",
            Tzif::new()
                .transitions(&[
                    (APRIL_8_2021 - 60 * DAY, 0),
                    (APRIL_8_2021 - 30 * DAY, 1),
                    (APRIL_8_2021, 0),
                ])
                .types(&[(-7_200, 0, 0), (79_200, 1, 4)])
                .chars(b"AAA\0BBB\0")
                .footer(b"\nAAA2BBB,J100/0,J200/0\n")
                .data(),
            UnusableError::DaylightDay,
        ),
    ];
    let wrong: Vec<(&str, Option<UnusableError>)> = rows
        .iter()
        .map(|row| (row, tzif::refusal(&row.data)))
        .filter(|(row, refusal)| *refusal != Some(row.reason))
        .map(|(row, refusal)| (row.name, refusal))
        .collect();
    assert_eq!(wrong, []);
}

/// Checks that a footer rule outside the grammar POSIX gives the `TZ`
/// variable, with the IANA hours of a change, is no valid rule. `zoneinfo`
/// reads some of these rules, and a strict reader refuses every one.
#[test_case(b"UTC"; "no offset")]
#[test_case(b"UT0"; "abbreviation of two letters")]
#[test_case(b"<UT>0"; "quoted abbreviation of two characters")]
#[test_case(b"<UTC0"; "quoted abbreviation left open")]
#[test_case(&[b"U".repeat(256).as_slice(), b"0"].concat(); "abbreviation past 255 letters")]
#[test_case(b"UTC25"; "offset past 24 hours")]
#[test_case(b"UTC5:6"; "minutes of one digit")]
#[test_case(b"UTC5:60"; "minutes past 59")]
#[test_case(b"UTC5:30:"; "colon with no seconds")]
#[test_case(b"UTC0 "; "trailing space")]
#[test_case(b"EST5EDT"; "daylight time with no dates")]
#[test_case(b"EST5EDT4"; "daylight offset with no dates")]
#[test_case(b"EST5EDT,M3.2.0"; "one date")]
#[test_case(b"EST5EDT,M3.2.0,"; "comma with no second date")]
#[test_case(b"EST5EDT,J0,M11.1.0"; "julian day 0")]
#[test_case(b"EST5EDT,J366,M11.1.0"; "julian day past 365")]
#[test_case(b"EST5EDT,366,M11.1.0"; "zero based day past 365")]
#[test_case(b"EST5EDT,M13.1.0,M11.1.0"; "month past december")]
#[test_case(b"EST5EDT,M3.0.0,M11.1.0"; "week 0")]
#[test_case(b"EST5EDT,M3.6.0,M11.1.0"; "week past 5")]
#[test_case(b"EST5EDT,M3.2.7,M11.1.0"; "weekday past 6")]
#[test_case(b"EST5EDT,M3.2,M11.1.0"; "month and week alone")]
#[test_case(b"EST5EDT,X3,M11.1.0"; "no form of date")]
#[test_case(b"EST5EDT,M3.2.0/168,M11.1.0"; "time past 167 hours")]
#[test_case(b"EST5EDT,M3.2.0/,M11.1.0"; "slash with no time")]
#[test_case(b"EST5EDT,M3.2.0,M11.1.0x"; "text after the dates")]
fn a_footer_rule_outside_the_grammar_is_refused(rule: &[u8]) {
    let footer = [b"\n", rule, b"\n"].concat();
    let data = Tzif::new().footer(&footer).data();
    assert_eq!(tzif::refusal(&data), Some(UnusableError::Footer));
}

/// TZif data v1 reads, with the stamp v1 writes of an instant in it.
struct Stamped {
    name: &'static str,
    data: Vec<u8>,
    instant: i64,
    stamp: &'static str,
}

impl Stamped {
    fn new(name: &'static str, data: Vec<u8>, instant: i64, stamp: &'static str) -> Self {
        Self {
            name,
            data,
            instant,
            stamp,
        }
    }
}

/// Checks each zone file v1's tests read against the stamp v1 writes from
/// it: by a rule, by transitions alone and by both, a second inside each
/// bound of [`a_zone_file_v1_refuses_is_refused_for_v1s_reason`], and where
/// the last transition goes to a daylight time type `zoneinfo` looks past
/// the transitions for, which the oracle's interpreter reads as RFC 8536
/// does.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_zone_file_v1_reads_writes_v1s_stamp() -> TestResult {
    let rows = [
        Stamped::new(
            "rule of standard time",
            clean(),
            1_580_558_400,
            "2020-02-01 07:00-0500",
        ),
        Stamped::new(
            "rule of daylight time",
            clean(),
            1_593_604_800,
            "2020-07-01 08:00-0400",
        ),
        Stamped::new(
            "version 1",
            Tzif::new()
                .transitions(&[(NEW_YEAR, 0), (MARCH_8, 1), (NOVEMBER_1, 0)])
                .types(&[EST, (-14_400, 1, 4)])
                .chars(b"EST\0EDT\0")
                .version(0)
                .data(),
            1_593_604_800,
            "2020-07-01 08:00-0400",
        ),
        Stamped::new(
            "rule of the last weeks of two months",
            Tzif::new()
                .transitions(&[(NEW_YEAR, 0)])
                .types(&[(3_600, 0, 0)])
                .chars(b"CET\0")
                .footer(b"\nCET-1CEST,M3.5.0,M10.5.0/3\n")
                .data(),
            1_585_443_600,
            "2020-03-29 03:00+0200",
        ),
        Stamped::new(
            "quoted rule",
            Tzif::new()
                .transitions(&[(NEW_YEAR, 0)])
                .types(&[(10_800, 0, 0)])
                .chars(b"+03\0")
                .footer(b"\n<+03>-3\n")
                .data(),
            1_593_604_800,
            "2020-07-01 15:00+0300",
        ),
        Stamped::new(
            "transitions at one instant",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6, 2)])
                .types(&[(0, 0, 0), (3_600, 0, 4), (7_200, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            1_583_452_800,
            "2020-03-06 02:00+0200",
        ),
        Stamped::new(
            "set backs that do not overlap",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 7_200, 2)])
                .types(&[(7_200, 0, 0), (3_600, 0, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            1_583_454_600,
            "2020-03-06 01:30+0100",
        ),
        Stamped::new(
            "skip and repeat that only meet",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 3_600, 2)])
                .types(&[(0, 0, 0), (3_600, 0, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            1_583_454_600,
            "2020-03-06 01:30+0100",
        ),
        Stamped::new(
            "transition at the last instant",
            Tzif::new()
                .transitions(&[(LAST_TRANSITION, 1)])
                .types(&[(0, 0, 0), (-3_600, 0, 4)])
                .chars(b"AAA\0BBB\0")
                .data(),
            240_779_520_000,
            "9599-12-31 23:00-0100",
        ),
        Stamped::new(
            "first transition at the first instant",
            Tzif::new()
                .transitions(&[(FIRST_TRANSITION, 1), (TRANSITION, 2)])
                .types(&[(0, 0, 0), (7_200, 0, 4), (3_600, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            999_998_200,
            "2001-09-09 03:16+0200",
        ),
        Stamped::new(
            "offset a second short of a day",
            Tzif::new().types(&[(86_399, 0, 0)]).data(),
            1_593_604_800,
            "2020-07-02 11:59+235959",
        ),
        Stamped::new(
            "daylight a second short of a day from standard time",
            Tzif::new()
                .transitions(&[
                    (MARCH_6, 0),
                    (MARCH_6 + 30 * DAY, 1),
                    (MARCH_6 + 60 * DAY, 0),
                ])
                .types(&[(-7_200, 0, 0), (79_199, 1, 4)])
                .chars(b"AAA\0BBB\0")
                .data(),
            1_586_908_800,
            "2020-04-15 21:59+215959",
        ),
        Stamped::new(
            "daylight a day from standard time at the first transition",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 30 * DAY, 0)])
                .types(&[(-43_200, 0, 0), (43_200, 1, 4)])
                .chars(b"AAA\0BBB\0")
                .data(),
            1_583_539_200,
            "2020-03-07 12:00+1200",
        ),
        Stamped::new(
            "daylight a day from a daylight type after it",
            Tzif::new()
                .transitions(&[
                    (MARCH_6, 2),
                    (MARCH_6 + 30 * DAY, 1),
                    (MARCH_6 + 60 * DAY, 2),
                ])
                .types(&[(0, 0, 0), (43_200, 1, 4), (-43_200, 1, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            1_586_908_800,
            "2020-04-15 12:00+1200",
        ),
        Stamped::new(
            "last type of daylight a day from standard time after it",
            Tzif::new()
                .transitions(&[
                    (MARCH_6, 1),
                    (MARCH_6 + 30 * DAY, 2),
                    (MARCH_6 + 60 * DAY, 0),
                ])
                .types(&[(-43_200, 0, 0), (-39_600, 1, 4), (43_200, 1, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            1_586_908_800,
            "2020-04-15 12:00+1200",
        ),
        Stamped::new(
            "last transition to daylight time from standard time",
            last_from_standard(),
            1_593_604_800,
            "2020-07-01 13:00+0100",
        ),
        Stamped::new(
            "last transition to daylight time from daylight time",
            last_from_daylight(),
            1_593_604_800,
            "2020-07-01 14:00+0200",
        ),
        Stamped::new(
            "last transition to the last type of daylight time",
            Tzif::new()
                .transitions(&[(MARCH_6, 1), (MARCH_6 + 30 * DAY, 2)])
                .types(&[(0, 0, 0), (3_600, 0, 4), (3_600, 1, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            1_593_604_800,
            "2020-07-01 13:00+0100",
        ),
        Stamped::new(
            "last transition to daylight time from standard time at another offset",
            Tzif::new()
                .transitions(&[(MARCH_6, 2), (MARCH_6 + 30 * DAY, 1)])
                .types(&[(0, 0, 0), (3_600, 1, 4), (0, 0, 8)])
                .chars(b"AAA\0BBB\0CCC\0")
                .data(),
            1_593_604_800,
            "2020-07-01 13:00+0100",
        ),
        Stamped::new(
            "rule a second past a year start margin",
            Tzif::new().footer(b"\nABC0XYZ,J4/0:00:01,J200\n").data(),
            1_578_182_400,
            "2020-01-05 01:00+0100",
        ),
        Stamped::new(
            "rule at the default hour past a year start margin",
            Tzif::new().footer(b"\nABC0XYZ,J4,J200\n").data(),
            1_578_182_400,
            "2020-01-05 01:00+0100",
        ),
        Stamped::new(
            "rule a second before a year end margin",
            Tzif::new().footer(b"\nABC0XYZ,J100,J361/23:59:59\n").data(),
            1_608_984_000,
            "2020-12-26 13:00+0100",
        ),
        Stamped::new(
            "rule a second before a week 4 year end margin",
            Tzif::new()
                .types(&[EST])
                .chars(b"EST\0")
                .footer(b"\nEST5EDT,M3.2.0,M12.4.0/-0:00:01\n")
                .data(),
            1_608_984_000,
            "2020-12-26 08:00-0400",
        ),
        Stamped::new(
            "rule dates a second past the margin",
            Tzif::new()
                .footer(b"\nABC0XYZ,J100/0,J104/0:00:01\n")
                .data(),
            1_586_649_600,
            "2020-04-12 01:00+0100",
        ),
        Stamped::new(
            "rule a second past four days after the last transition",
            Tzif::new()
                .transitions(&[(SUMMER_END - 4 * DAY - 1, 1)])
                .types(&[(7_200, 0, 0), (3_600, 1, 0)])
                .chars(b"ABC\0")
                .footer(SUMMER_RULE)
                .data(),
            995_499_000,
            "2001-07-18 23:30+0000",
        ),
        Stamped::new(
            "last transition before the first year",
            Tzif::new()
                .transitions(&[(BEFORE_THE_FIRST_YEAR, 0)])
                .types(&[EST, (-14_400, 1, 4)])
                .chars(b"EST\0EDT\0")
                .footer(b"\nEST5EDT,M3.2.0,M11.1.0\n")
                .data(),
            1_593_604_800,
            "2020-07-01 08:00-0400",
        ),
    ];
    let format = Format::new("%Y-%m-%d %H:%M%z")?;
    let folder = tempfile::tempdir()?;
    let tzpath = [folder.path().to_owned()];
    let mut wrong = Vec::new();
    for row in &rows {
        assert_eq!(tzif::refusal(&row.data), None, "{}", row.name);
        fs::write(folder.path().join("Zone"), &row.data)?;
        let tz = TzInfo::zoneinfo("Zone", &tzpath)?;
        let stamp = DateTime::fromtimestamp(row.instant, &tz)?.strftime(&format)?;
        if stamp != row.stamp {
            wrong.push((row.name, stamp));
        }
    }
    assert_eq!(wrong, []);
    Ok(())
}
