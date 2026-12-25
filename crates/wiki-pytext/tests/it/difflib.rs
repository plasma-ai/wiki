//! Tests for Python's line matching and unified diffs with an empty line terminator.

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::difflib;

/// Checks that tied matches favor the earliest old line and that empty ranges start at zero.
#[test_case(&[], &["new"], &["@@ -0,0 +1 @@", "+new"]; "insert into empty")]
#[test_case(&["old"], &[], &["@@ -1 +0,0 @@", "-old"]; "delete last line")]
#[test_case(&["a", "b", "a"], &["b", "a", "b"], &["@@ -1,3 +1,3 @@", "+b", " a", " b", "-a"]; "two equally long matches")]
#[test_case(&["a ", ""], &["a", ""], &["@@ -1,2 +1,2 @@", "-a ", "+a", " "]; "trailing space and blank context")]
fn unified_diffs_preserve_lines(before: &[&str], after: &[&str], hunk: &[&str]) {
    let expected = [&["--- ", "+++ "][..], hunk].concat();
    assert_eq!(difflib::unified_diff(before, after), expected);
}

/// Checks that three lines of context on each side join changes six lines apart.
#[test_case(&["a", "b", "c", "d", "e", "f"], &[
    "@@ -1,8 +1,8 @@", "-old", "+new", " a", " b", " c", " d", " e", " f", "-end", "+finish",
]; "touching context")]
#[test_case(&["a", "b", "c", "d", "e", "f", "g"], &[
    "@@ -1,4 +1,4 @@", "-old", "+new", " a", " b", " c",
    "@@ -6,4 +6,4 @@", " e", " f", " g", "-end", "+finish",
]; "one omitted line")]
fn context_controls_hunk_boundaries(middle: &[&str], expected: &[&str]) {
    let before = [&["old"], middle, &["end"]].concat();
    let after = [&["new"], middle, &["finish"]].concat();
    assert_eq!(&difflib::unified_diff(&before, &after)[2..], expected);
}

/// Checks that frequent lines extend a nearby match even when they cannot start one.
#[test_case(199, 4, false, 0; "short sequence")]
#[test_case(200, 3, false, 0; "at the frequency limit")]
#[test_case(200, 4, false, 4; "past the frequency limit")]
#[test_case(200, 4, true, 0; "unique neighbor")]
#[test_case(300, 4, false, 0; "limit grows with length")]
#[test_case(300, 5, false, 5; "past the higher limit")]
fn popular_lines_need_a_neighbor(length: usize, repeats: usize, neighbor: bool, removed: usize) {
    let mut before = vec!["x"; repeats];
    if neighbor {
        before.push("unique");
    }
    let mut after = vec!["other"; length - before.len()];
    after.extend_from_slice(&before);
    let diff = difflib::unified_diff(&before, &after);
    assert_eq!(diff.iter().filter(|line| *line == "-x").count(), removed);
    assert_eq!(diff.iter().filter(|line| *line == "+x").count(), removed);
}

proptest! {
    /// Checks that repeated lines never hide a change, even in long inputs.
    #[test]
    fn a_diff_is_empty_only_for_equal_sequences(
        before in prop::collection::vec("[ab ]{0,3}", 0..250),
        after in prop::collection::vec("[ab ]{0,3}", 0..250),
    ) {
        let before: Vec<_> = before.iter().map(String::as_str).collect();
        let after: Vec<_> = after.iter().map(String::as_str).collect();
        prop_assert!(difflib::unified_diff(&before, &before).is_empty());
        prop_assert_eq!(difflib::unified_diff(&before, &after).is_empty(), before == after);
    }
}
