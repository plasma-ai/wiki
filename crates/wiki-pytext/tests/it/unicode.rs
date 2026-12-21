//! Tests against the Unicode 16.0 answers from Python 3.14.

use std::ops::RangeInclusive;

use anyhow::Context as _;
use test_case::test_case;
use wiki_pytext::unicode;
use wiki_pytext::unicode::CharMap;
use wiki_pytext::unicode::CharSet;

use crate::support::TestResult;

/// Checks that normalization and classification agree on the Unicode version.
#[test]
fn character_data_matches_the_reference_version() {
    assert_eq!(unicode_normalization::UNICODE_VERSION, (16, 0, 0));
    assert_eq!(unicode::VERSION, "16.0.0");
}

/// Checks that membership and the ranges used to build regex classes agree with Python.
#[test_case("WHITESPACE", &unicode::WHITESPACE; "whitespace")]
#[test_case("LINE_BREAK", &unicode::LINE_BREAK; "line break")]
#[test_case("PRINTABLE", &unicode::PRINTABLE; "printable")]
#[test_case("ALPHA", &unicode::ALPHA; "letters")]
#[test_case("ALNUM", &unicode::ALNUM; "letters and numbers")]
#[test_case("DECIMAL", &unicode::DECIMAL; "decimal digits")]
#[test_case("IDENTIFIER_START", &unicode::IDENTIFIER_START; "identifier start")]
#[test_case("IDENTIFIER_CONTINUE", &unicode::IDENTIFIER_CONTINUE; "identifier continuation")]
#[test_case("CASED", &unicode::CASED; "cased")]
#[test_case("CASE_IGNORABLE", &unicode::CASE_IGNORABLE; "case ignorable")]
fn classes_match_python_for_every_scalar(name: &str, set: &CharSet) -> TestResult {
    let ranges = table(name)?
        .map(|row| {
            let (first, last) = row.split_once("..").context("missing range end")?;
            Ok(character(first)?..=character(last)?)
        })
        .collect::<TestResult<Vec<RangeInclusive<char>>>>()?;
    let mut members = ranges.iter().cloned().flatten().peekable();
    for c in '\0'..=char::MAX {
        assert_eq!(set.contains(c), members.next_if_eq(&c).is_some(), "{c:?}");
    }
    assert_eq!(members.next(), None);
    assert_eq!(set.ranges(), ranges);
    Ok(())
}

/// Checks that each mapping changes exactly the characters Python changes.
#[test_case("LOWER", &unicode::LOWER, str::to_owned; "lowercase")]
#[test_case("CASEFOLD", &unicode::CASEFOLD, str::to_owned; "case folding")]
#[test_case("DECIMAL_VALUE", &unicode::DECIMAL_VALUE, |value| String::from(char::from(value)); "decimal values")]
#[test_case("RE_LOWER", &unicode::RE_LOWER, String::from; "regex lowercase")]
#[test_case("RE_UPPER", &unicode::RE_UPPER, String::from; "regex uppercase")]
#[test_case("RE_CASES", &unicode::RE_CASES, |cases| cases.iter().collect(); "regex alternatives")]
fn mappings_match_python_for_every_scalar<V: Copy>(
    name: &str,
    map: &CharMap<V>,
    render: fn(V) -> String,
) -> TestResult {
    let mut expected = mappings(name)?.into_iter().peekable();
    let mut entries = map.entries().iter();
    for c in '\0'..=char::MAX {
        let mapped = expected.next_if(|&(key, _)| key == c);
        if mapped.is_some() {
            let entry = entries.next().map(|&(key, value)| (key, render(value)));
            assert_eq!(entry, mapped, "{c:?}");
        }
        assert_eq!(
            map.get(c).map(render),
            mapped.map(|(_, value)| value),
            "{c:?}"
        );
    }
    assert_eq!(expected.next(), None);
    assert!(entries.next().is_none());
    Ok(())
}

/// Checks that NFC preserves unchanged scalars and reproduces every canonical replacement.
#[test]
fn nfc_matches_python_for_every_scalar() -> TestResult {
    let mut expected = mappings("NFC")?.into_iter().peekable();
    for c in '\0'..=char::MAX {
        let mut bytes = [0; 4];
        let input: &str = c.encode_utf8(&mut bytes);
        let mapped = expected.next_if(|&(key, _)| key == c);
        let output = mapped.as_ref().map_or(input, |(_, value)| value.as_str());
        assert_eq!(unicode::nfc(input), output, "{c:?}");
    }
    assert_eq!(expected.next(), None);
    Ok(())
}

/// Checks that canonical ordering works across character boundaries in both directions.
#[test_case("e\u{301}", "é", "e\u{301}"; "accented name")]
#[test_case("Å", "Å", "A\u{30a}"; "canonical equivalent")]
#[test_case("ﬃ", "ﬃ", "ﬃ"; "compatibility ligature is preserved")]
#[test_case("\u{344}", "\u{308}\u{301}", "\u{308}\u{301}"; "combining marks excluded from composition")]
#[test_case("a\u{315}\u{300}", "à\u{315}", "a\u{300}\u{315}"; "combining marks out of order")]
#[test_case("각", "각", "\u{1100}\u{1161}\u{11a8}"; "hangul syllable")]
fn normalization_reorders_and_combines(input: &str, composed: &str, decomposed: &str) {
    assert_eq!(unicode::nfc(input), composed);
    assert_eq!(unicode::nfd(input), decomposed);
}

/// Reads the ordered rows of one table from the interpreter fixture.
fn table(name: &str) -> TestResult<impl Iterator<Item = &'static str>> {
    let (_, rest) = include_str!("../fixtures/unicode.txt")
        .split_once(&format!("\n[{name}]\n"))
        .with_context(|| format!("missing {name} in the Unicode fixture"))?;
    Ok(rest.split('\n').take_while(|row| !row.is_empty()))
}

/// Reads the character and the sequence of code points it maps to.
fn mappings(name: &str) -> TestResult<Vec<(char, String)>> {
    table(name)?
        .map(|row| {
            let (key, values) = row.split_once(' ').context("missing mapping")?;
            let values = values
                .split(' ')
                .map(character)
                .collect::<TestResult<_>>()?;
            Ok((character(key)?, values))
        })
        .collect()
}

/// Converts a hexadecimal code point to a Unicode scalar.
fn character(token: &str) -> TestResult<char> {
    Ok(char::try_from(u32::from_str_radix(token, 16)?)?)
}
