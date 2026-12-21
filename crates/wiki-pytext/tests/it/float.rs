//! Tests for Python float spellings and abbreviated word counts.

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::float;

/// Checks that Python chooses the nearest even spelling only if it still round trips.
#[test_case(1_000_000_000_000_000.2, "1000000000000000.2"; "two equally close decimals")]
#[test_case(2_f64.powi(-1017), "7.120236347223045e-307"; "nearest digits would change the value")]
#[test_case(5e-324, "5e-324"; "smallest subnormal")]
#[test_case(f64::MAX, "1.7976931348623157e+308"; "largest finite double")]
fn representation_uses_the_shortest_round_tripping_decimal(value: f64, expected: &str) {
    assert_eq!(float::py_float_repr(value), expected);
}

/// Checks that fixed and shortest forms agree on signed zero and special values.
#[test_case(-0.0, "-0.0"; "negative zero")]
#[test_case(f64::INFINITY, "inf"; "positive infinity")]
#[test_case(f64::NEG_INFINITY, "-inf"; "negative infinity")]
#[test_case(-f64::NAN, "nan"; "negative nan")]
fn special_values_use_python_spelling(value: f64, expected: &str) {
    assert_eq!(float::py_float_repr(value), expected);
    assert_eq!(float::format_one_decimal(value), expected);
}

/// Checks that counts round after division, carry into the next tier and truncate in the last.
#[test_case(999, "999"; "unscaled")]
#[test_case(1_000, "1.0k"; "first tier")]
#[test_case(1_050, "1.1k"; "binary quotient above halfway")]
#[test_case(1_250, "1.2k"; "halfway rounds down to even")]
#[test_case(1_750, "1.8k"; "halfway rounds up to even")]
#[test_case(999_949, "999.9k"; "just below promotion")]
#[test_case(999_950, "1.0m"; "rounding promotes thousands")]
#[test_case(999_950_000, "1.0b"; "rounding promotes millions")]
#[test_case(999_950_000_000, "1.0t"; "rounding promotes billions")]
#[test_case(999_999_999_999_999, "999.9t"; "no higher tier")]
#[test_case(u64::MAX, "18446744.0t"; "maximum count")]
fn counts_round_at_tier_boundaries(count: u64, expected: &str) {
    assert_eq!(float::format_words(count), expected);
}

proptest! {
    /// Checks that decimal output preserves every finite float bit, including the sign of zero.
    #[test]
    fn decimal_text_preserves_finite_values(bits in any::<u64>()) {
        let value = f64::from_bits(bits);
        if value.is_finite() {
            let written = float::py_float_repr(value);
            prop_assert_eq!(written.parse::<f64>().map(f64::to_bits), Ok(bits), "{}", written);
        }
    }
}
