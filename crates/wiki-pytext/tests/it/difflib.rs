//! Tests for Python's diff of two sequences of lines: the edge of the rule
//! for popular lines, and that no sequences make a diff panic.

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::difflib;
use wiki_pytext::difflib::Match;
use wiki_pytext::difflib::SequenceMatcher;

/// Lines that repeat, among them lines that differ in white space alone, so
/// that a long sequence holds popular lines.
const LINES: &[&str] = &["", " ", "a", "a ", " a", "a\t", "b", "---", "- item"];

/// Checks the edge of the rule for popular lines, with CPython 3.14's
/// blocks: a line of the second sequence is left out of its index where the
/// sequence holds 200 lines or more and the line more than
/// `len // 100 + 1` of them, so a line that only it could match is matched
/// in 199 lines and not in 200, and is matched in 200 that hold it three
/// times.
#[test_case(199, 4, Some(195); "below the length")]
#[test_case(200, 4, None; "at the length")]
#[test_case(200, 3, Some(197); "at the length, not more than one percent")]
fn a_line_is_popular_from_two_hundred_lines(length: usize, repeats: usize, at: Option<usize>) {
    let numbered: Vec<String> = (0..length - repeats)
        .map(|number| format!("line {number}"))
        .collect();
    let b: Vec<&str> = numbered
        .iter()
        .map(String::as_str)
        .chain((0..repeats).map(|_| "x"))
        .collect();
    let matched = at.map(|b| Match { a: 0, b, size: 1 });
    let end = Match {
        a: 1,
        b: length,
        size: 0,
    };
    assert_eq!(
        SequenceMatcher::new(&["x"], &b).get_matching_blocks(),
        matched.into_iter().chain([end]).collect::<Vec<_>>()
    );
}

proptest! {
    /// Checks that no two sequences make a diff panic, short or past the
    /// length from which lines are popular, and that the diff is empty
    /// exactly where the sequences are equal.
    #[test]
    fn no_sequences_make_a_diff_panic(
        a in prop::collection::vec(prop::sample::select(LINES), 0..260),
        b in prop::collection::vec(prop::sample::select(LINES), 0..260),
    ) {
        let diff = difflib::unified_diff(&a, &b);
        prop_assert_eq!(diff.is_empty(), a == b);
        prop_assert!(difflib::unified_diff(&a, &a).is_empty());
    }
}
