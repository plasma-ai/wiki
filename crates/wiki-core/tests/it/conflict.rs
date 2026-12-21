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

/// Checks that a complete no-lint region in prose can protect a conflict example.
#[test_case("<!-- start: no-lint -->\n<<<<<<< HEAD\n<!-- end: no-lint -->", false ; "example")]
#[test_case("<!-- start: no-lint -->\n<<<<<<< HEAD", true ; "unfinished region")]
#[test_case("<!-- start: no-lint -->\n<<<<<<<\n<!-- end: no-lint -->\n>>>>>>>", true ; "one marker outside")]
#[test_case("```\n<!-- start: no-lint -->\n<<<<<<< HEAD\n<!-- end: no-lint -->\n```", true ; "directives inside code")]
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
