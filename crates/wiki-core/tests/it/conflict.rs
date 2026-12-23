//! Tests for merge markers and the hint left by the merge driver.

use test_case::test_case;
use wiki_core::conflict;

/// Checks that only Git's opening and closing lines count, including long markers.
#[test]
fn markers_start_at_column_one_and_end_at_a_space_or_line_break() {
    let text = concat!(
        "<<<<<< HEAD\n",
        "<<<<<<< HEAD\n",
        "||||||| base\n",
        "=======\n",
        ">>>>>>>branch\n",
        " >>>>>>> branch\n",
        ">>>>>>>>>> branch\n",
        "<<<<<<<\n",
        ">>>>>>>",
    );
    assert_eq!(conflict::conflict_marker_lines(text), [2, 7, 8, 9]);
}

/// Checks that short markers need both labels and a matching separator.
#[test_case("<<<< HEAD\nA\n====\nB\n>>>> topic", &[1, 5]; "short conflict")]
#[test_case("< left\n=\n< 20 ms\n> right", &[1, 4]; "comparison after the separator")]
#[test_case("<<<< left\n< example\n=\n> end\n====\n>>>> right", &[1, 2, 4, 6]; "nested widths")]
#[test_case("< 20 ms\n=\n> ", &[]; "empty quotation")]
#[test_case("<<<< HEAD\nA\n===\nB\n>>>> topic", &[]; "different separator")]
#[test_case("<<<< HEAD\nA\n====\nB\n>>> topic", &[]; "different closing width")]
#[test_case("<<<< HEAD\nA\n>>>> topic", &[]; "ordinary text")]
fn short_markers_need_a_complete_group(page: &str, expected: &[usize]) {
    assert_eq!(conflict::conflict_marker_lines(page), expected);
}

/// Checks that a complete no-lint region in prose can protect a conflict example.
#[test_case("<!-- start: no-lint -->\n<<<<<<< HEAD\n<!-- end: no-lint -->", false ; "example")]
#[test_case("<!-- start: no-lint -->\n<<<<<<< HEAD", true ; "unfinished region")]
#[test_case("<!-- start: no-lint -->\n<<<<<<<\n<!-- end: no-lint -->\n>>>>>>>", true ; "one marker outside")]
#[test_case("```\n<!-- start: no-lint -->\n<<<<<<< HEAD\n<!-- end: no-lint -->\n```", true ; "directives inside code")]
#[test_case("`x` <!-- start: no-lint -->\n<<<<<<< HEAD\n<!-- end: no-lint --> `y`", true ; "code beside directives")]
fn only_markers_in_suppressed_prose_are_safe(text: &str, conflicted: bool) {
    assert_eq!(conflict::is_conflicted(text), conflicted);
}

/// Checks that a resolved file can still carry hints in frontmatter and prose.
#[test]
fn leftover_hints_are_located_by_their_complete_tail() {
    let text = concat!(
        "---\n",
        "<!-- redo the merge, and delete this line when resolving -->\n",
        "name: topic\n",
        "---\n",
        "delete this line when resolving --\n",
        "<!-- delete this line when resolving -->",
    );
    assert!(!conflict::is_conflicted(text));
    assert_eq!(conflict::merge_hint_lines(text), [2, 6]);
}
