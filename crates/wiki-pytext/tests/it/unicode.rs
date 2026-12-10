//! Tests that hold the character tables to the oracle's interpreter.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use anyhow::Context as _;
use test_case::test_case;
use wiki_pytext::unicode;
use wiki_pytext::unicode::CharMap;
use wiki_pytext::unicode::CharSet;

use crate::support::TestResult;

/// What the oracle's interpreter makes of every code point, by table. The
/// comparison with v1, outside the repository, writes the file and holds it
/// to the interpreter.
const ORACLE: &str = include_str!("../fixtures/unicode.txt");

/// The code points, surrogates included: Python's `str` holds any of them.
const CODE_POINTS: RangeInclusive<u32> = 0..=0x10_FFFF;

/// Checks that the tables of the normalization crate are of the Unicode
/// version of the character tables.
#[test]
fn normalization_tables_are_of_the_version_of_the_character_tables() {
    let (major, minor, patch) = unicode_normalization::UNICODE_VERSION;
    assert_eq!(format!("{major}.{minor}.{patch}"), unicode::VERSION);
}

/// Checks that a set holds each of the 1,114,112 code points exactly when the
/// oracle's interpreter does, and lists the ranges the interpreter's answers
/// make.
#[test_case("WHITESPACE", &unicode::WHITESPACE; "whitespace")]
#[test_case("LINE_BREAK", &unicode::LINE_BREAK; "line_break")]
#[test_case("PRINTABLE", &unicode::PRINTABLE; "printable")]
#[test_case("ALPHA", &unicode::ALPHA; "alpha")]
#[test_case("ALNUM", &unicode::ALNUM; "alnum")]
#[test_case("DECIMAL", &unicode::DECIMAL; "decimal")]
#[test_case("IDENTIFIER_START", &unicode::IDENTIFIER_START; "identifier_start")]
#[test_case("IDENTIFIER_CONTINUE", &unicode::IDENTIFIER_CONTINUE; "identifier_continue")]
#[test_case("CASED", &unicode::CASED; "cased")]
#[test_case("CASE_IGNORABLE", &unicode::CASE_IGNORABLE; "case_ignorable")]
fn set_holds_the_code_points_the_oracle_holds(name: &str, set: &CharSet) -> TestResult {
    let stated = stated_ranges(name)?;
    let mut held = stated.iter().cloned().flatten().peekable();
    for point in CODE_POINTS {
        let expected = held.next_if_eq(&point).is_some();
        match char::from_u32(point) {
            Some(c) => assert_eq!(set.contains(c), expected, "U+{point:04X}"),
            None => assert!(!expected, "U+{point:04X} is no character"),
        }
    }
    assert_eq!(held.next(), None, "the oracle file lists {name} in order");
    let ranges = set
        .ranges()
        .iter()
        .map(|range| u32::from(*range.start())..=u32::from(*range.end()));
    assert!(ranges.eq(stated), "the ranges of {name}");
    Ok(())
}

/// Checks that a mapping maps each of the 1,114,112 code points to what the
/// oracle's interpreter maps it to, and lists the characters the interpreter
/// changes.
#[test_case("LOWER", &unicode::LOWER, text; "lower")]
#[test_case("CASEFOLD", &unicode::CASEFOLD, text; "casefold")]
#[test_case("DECIMAL_VALUE", &unicode::DECIMAL_VALUE, digit; "decimal_value")]
#[test_case("RE_LOWER", &unicode::RE_LOWER, character; "re_lower")]
#[test_case("RE_UPPER", &unicode::RE_UPPER, character; "re_upper")]
#[test_case("RE_CASES", &unicode::RE_CASES, characters; "re_cases")]
fn mapping_maps_the_code_points_as_the_oracle_does<V: Copy>(
    name: &str,
    map: &CharMap<V>,
    code_points: fn(V) -> Vec<u32>,
) -> TestResult {
    let stated = stated_entries(name)?;
    for point in CODE_POINTS {
        let expected = stated.get(&point);
        match char::from_u32(point) {
            Some(c) => assert_eq!(
                map.get(c).map(code_points).as_ref(),
                expected,
                "U+{point:04X}"
            ),
            None => assert_eq!(expected, None, "U+{point:04X} is no character"),
        }
    }
    let held = map.entries().iter().map(|&(c, _)| u32::from(c));
    assert!(held.eq(stated.keys().copied()), "the entries of {name}");
    Ok(())
}

/// Checks that each of the 1,114,112 code points normalizes to what the
/// oracle's interpreter normalizes it to.
#[test]
fn nfc_normalizes_the_code_points_as_the_oracle_does() -> TestResult {
    let stated = stated_entries("NFC")?;
    for point in CODE_POINTS {
        let expected = stated.get(&point);
        match char::from_u32(point) {
            Some(c) => {
                let normalized = text(&unicode::nfc(c.encode_utf8(&mut [0; 4])));
                assert_eq!(
                    &normalized,
                    expected.unwrap_or(&vec![point]),
                    "U+{point:04X}"
                );
            }
            None => assert_eq!(expected, None, "U+{point:04X} is no character"),
        }
    }
    Ok(())
}

/// Returns the code points of `text`.
fn text(text: &str) -> Vec<u32> {
    text.chars().map(u32::from).collect()
}

/// Returns the code point of `c`, as the one thing a mapping maps to.
fn character(c: char) -> Vec<u32> {
    vec![u32::from(c)]
}

/// Returns the code points of `characters`.
fn characters(characters: &[char]) -> Vec<u32> {
    characters.iter().copied().map(u32::from).collect()
}

/// Returns `digit`, as the one thing a mapping maps to.
fn digit(digit: u8) -> Vec<u32> {
    vec![u32::from(digit)]
}

/// Returns the ranges of code points the oracle file states for the set
/// `name`.
fn stated_ranges(name: &str) -> TestResult<Vec<RangeInclusive<u32>>> {
    stated_lines(name)?
        .map(|line| {
            let (first, last) = line.split_once("..").context("a range has two ends")?;
            Ok(code_point(first)?..=code_point(last)?)
        })
        .collect()
}

/// Returns what the oracle file states the table `name` maps each code point
/// it holds to.
fn stated_entries(name: &str) -> TestResult<BTreeMap<u32, Vec<u32>>> {
    stated_lines(name)?
        .map(|line| {
            let (point, mapped) = line.split_once(' ').context("an entry maps to something")?;
            let mapped = mapped
                .split(' ')
                .map(code_point)
                .collect::<TestResult<_>>()?;
            Ok((code_point(point)?, mapped))
        })
        .collect()
}

/// Returns the lines of the table `name` in the oracle file.
fn stated_lines(name: &str) -> TestResult<impl Iterator<Item = &'static str>> {
    let (_, rest) = ORACLE
        .split_once(&format!("\n[{name}]\n"))
        .with_context(|| format!("the oracle file should hold the table {name}"))?;
    let (lines, _) = rest.split_once("\n\n").unwrap_or((rest, ""));
    Ok(lines.split('\n').filter(|line| !line.is_empty()))
}

/// Returns the number a hexadecimal token of the oracle file states.
fn code_point(token: &str) -> TestResult<u32> {
    Ok(u32::from_str_radix(token, 16)?)
}
