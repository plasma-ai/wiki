//! Tests for the boundaries of the rewrite after a clean index merge.

use test_case::test_case;
use wiki_core::merge::canonicalize_index;

use crate::support::TestResult;

/// Checks that an ambiguous target or an unknown end of the link block
/// prevents the entire rewrite, including a change of heading.
#[test_case("[[b|b]]: B.\n\n[[a|a]]: A.\n"; "missing delimiter")]
#[test_case("[[café|z]]: First.\n\n[[cafe\u{301}|a]]: Second.\n\n***\n"; "equivalent targets")]
#[test_case("[[a|z]]: First.\n\n[[a|a]]: Second.\n\n***\n"; "repeated target")]
fn an_ambiguous_index_keeps_its_original_bytes(rows: &str) -> TestResult {
    let text = format!("---\nname: new\n---\n\n# old\n\n{rows}");
    assert_eq!(canonicalize_index(&text)?, text);
    Ok(())
}

/// Checks that sorting keeps a continuation with its row and leaves the
/// heading's spacing, line endings and authored text outside the rows alone.
#[test]
fn only_the_reordered_rows_are_rendered() -> TestResult {
    let head = "---\nname: guide\n---\r\n\r\n# guide  \r\n\r\n";
    let body = "***\r\n\r\n[[z|z]]: In the prose.\r\n\r\n# Notes";
    let source = format!(
        "{head}[[a|a]]: A.\r\n\r\n[[b|[x] b]]: B\r\ncontinued.\r\n\r\n[[_index|..]]\r\n\r\n{body}"
    );
    let expected =
        format!("{head}[[_index|..]]\n\n[[b|[x] b]]: B\ncontinued.\n\n[[a|a]]: A.\n\n{body}");
    assert_eq!(canonicalize_index(&source)?, expected);
    Ok(())
}

/// Checks that a missing title falls back to the name and a title after
/// repeated byte order marks still wins over it.
#[test_case("name: guide\n", "guide"; "name only")]
#[test_case("name: guide\n\u{feff}\u{feff}\ntitle: [a]\n", "[a]"; "marked title")]
fn the_heading_follows_the_merged_block(fields: &str, heading: &str) -> TestResult {
    let source = format!("---\n{fields}---\n\n# old\n\n***\n");
    let expected = format!("---\n{fields}---\n\n# {heading}\n\n***\n");
    assert_eq!(canonicalize_index(&source)?, expected);
    Ok(())
}
