//! Tests for quoted values in diagnostics.

use test_case::test_case;
use wiki_pytext::repr;

/// Checks that Python's quote choice and escape widths keep diagnostic values unambiguous.
#[test_case("", "''"; "empty string")]
#[test_case("l'été", r#""l'été""#; "switch quotes")]
#[test_case(r#"it's "quoted"\ok"#, r#"'it\'s "quoted"\\ok'"#; "both quotes and backslash")]
#[test_case("😀\n\r\t\0\x7f\u{a0}\u{2028}\u{e0001}", r"'😀\n\r\t\x00\x7f\xa0\u2028\U000e0001'"; "printable and escaped code points")]
fn quoted_values_preserve_the_text(value: &str, expected: &str) {
    assert_eq!(repr::py_repr(value), expected);
}
