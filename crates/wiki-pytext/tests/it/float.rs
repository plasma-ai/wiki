//! Tests for Python's float text and v1's word counts: the forms no draw is
//! sure to reach, each with the text CPython 3.14 writes.

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::float;

use crate::support;

/// Checks that a double is written as Python's `repr` and `.1f` write it:
/// in positional form with zeros after the point, in exponent form past
/// either bound, as the shortest digits where the even ones of that length do
/// not read back, and the infinities, the NaN and a negative zero.
#[test_case(0.0001, "0.0001", "0.0"; "zeros after the point")]
#[test_case(1e-5, "1e-05", "0.0"; "past four zeros after the point")]
#[test_case(1e16, "1e+16", "10000000000000000.0"; "past sixteen digits")]
#[test_case(123.0, "123.0", "123.0"; "a whole number")]
#[test_case(0.25, "0.25", "0.2"; "a tie rounded to even")]
#[test_case(1_000_000_000_000_000.2, "1000000000000000.2", "1000000000000000.2"; "the even one of two as close")]
#[test_case(2_f64.powi(-1017), "7.120236347223045e-307", "0.0"; "the shortest digits")]
#[test_case(5e-324, "5e-324", "0.0"; "the least subnormal")]
#[test_case(-0.0, "-0.0", "-0.0"; "a negative zero")]
#[test_case(f64::INFINITY, "inf", "inf"; "an infinity")]
#[test_case(f64::NEG_INFINITY, "-inf", "-inf"; "a negative infinity")]
#[test_case(f64::NAN, "nan", "nan"; "a nan")]
fn a_double_is_written_as_python_writes_it(value: f64, repr: &str, one_decimal: &str) {
    assert_eq!(
        (
            float::py_float_repr(value),
            float::format_one_decimal(value)
        ),
        (repr.to_owned(), one_decimal.to_owned())
    );
}

/// Checks that a word count is written as v1 writes it: bare below a
/// thousand, in each tier with a tie rounded to even, carried to the next
/// tier where its rounding reaches 1,000, and cut below the roll-over in the
/// top tier.
#[test_case(0, "0"; "none")]
#[test_case(999, "999"; "below a thousand")]
#[test_case(1_000, "1.0k"; "a thousand")]
#[test_case(1_050, "1.1k"; "above the tie as a double")]
#[test_case(1_250, "1.2k"; "a tie rounded to even")]
#[test_case(999_950, "1.0m"; "carried to the next tier")]
#[test_case(999_999_999_999_999, "999.9t"; "cut below the roll-over")]
#[test_case(u64::MAX, "18446744.0t"; "the most a count holds")]
fn a_word_count_is_written_as_v1_writes_it(count: u64, words: &str) {
    assert_eq!(float::format_words(count), words);
}

proptest! {
    /// Checks that no double and no count panics a writer, each of which
    /// cuts the digits of a double at its point, and that the text `repr`
    /// writes of a double reads back as that double, as Python's does.
    #[test]
    fn no_number_panics_a_writer(bits in any::<u64>(), count in any::<u64>()) {
        let value = f64::from_bits(bits);
        let repr = float::py_float_repr(value);
        support::ran((float::format_one_decimal(value), float::format_words(count)));
        let read: f64 = repr
            .parse()
            .map_err(|error| TestCaseError::fail(format!("{repr}: {error}")))?;
        prop_assert!(read.to_bits() == value.to_bits() || (read.is_nan() && value.is_nan()));
    }
}
