//! Python-compatible float formatting and abbreviated word counts.

use std::ops::Range;

/// Python's `repr` uses fixed notation for these base-ten exponents.
const FIXED_EXPONENTS: Range<i32> = -4..16;

/// Word counts roll over to the next suffix when rounded to this many units.
const TIER_STEP: u64 = 1_000;
const TIERS: [(&str, u64); 4] = [
    ("k", TIER_STEP),
    ("m", TIER_STEP.pow(2)),
    ("b", TIER_STEP.pow(3)),
    ("t", TIER_STEP.pow(4)),
];

/// Returns the shortest round-tripping decimal chosen by Python's `repr`.
///
/// Ties go to the nearest even decimal. Fixed notation retains `.0` for
/// integers and preserves `-0.0`. Scientific notation always includes a sign
/// and at least two exponent digits. Nonfinite values use `inf`, `-inf` or `nan`.
pub fn py_float_repr(value: f64) -> String {
    if !value.is_finite() {
        return format_one_decimal(value);
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let scientific = shortest_decimal(value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("a finite number in scientific notation should have an exponent");
    let exponent: i32 = exponent
        .parse()
        .expect("the exponent should be a decimal integer");
    if !FIXED_EXPONENTS.contains(&exponent) {
        return format!("{sign}{mantissa}e{exponent:+03}");
    }

    let digits = mantissa.replace('.', "");
    let point = exponent + 1;
    let places = usize::try_from(point.unsigned_abs())
        .expect("the fixed-notation decimal position should fit usize");
    if point <= 0 {
        let width = digits.len() + places;
        format!("{sign}0.{digits:0>width$}")
    } else if places >= digits.len() {
        format!("{sign}{digits:0<places$}.0")
    } else {
        let (whole, fraction) = digits.split_at(places);
        format!("{sign}{whole}.{fraction}")
    }
}

/// Rust's shortest decimal may break a tie toward an odd digit. Round to
/// even at the same precision, but only keep that result if it round trips.
fn shortest_decimal(value: f64) -> String {
    let shortest = format!("{value:e}");
    let places = shortest
        .split_once('e')
        .and_then(|(mantissa, _)| mantissa.split_once('.'))
        .map_or(0, |(_, fraction)| fraction.len());
    let nearest = format!("{value:.places$e}");
    if nearest.parse() == Ok(value) {
        nearest
    } else {
        shortest
    }
}

/// Formats the exact double to one decimal place, rounding ties to even
/// like Python's `.1f`. Nonfinite values use `inf`, `-inf` or `nan`.
pub fn format_one_decimal(value: f64) -> String {
    if value.is_nan() {
        "nan".to_owned()
    } else {
        format!("{value:.1}")
    }
}

/// Abbreviates a word count, e.g. `950`, `15.2k` or `1.0m`.
///
/// Python rounds the binary quotient to one decimal place. For example,
/// 1,050 gives `1.1k` because the double lies just above 1.05, while 1,250
/// gives `1.2k` because the exact tie rounds to even. If rounding reaches
/// the next tier, the count moves up or truncates at the highest tier.
pub fn format_words(count: u64) -> String {
    let Some(tier) = TIERS.iter().rposition(|&(_, scale)| count >= scale) else {
        return count.to_string();
    };
    let (suffix, scale) = TIERS[tier];
    let rounded = format_one_decimal(quotient(count, scale));
    let units: f64 = rounded
        .parse()
        .expect("a formatted word count should parse as a double");
    if units < TIER_STEP as f64 {
        return format!("{rounded}{suffix}");
    }
    if let Some(&(suffix, scale)) = TIERS.get(tier + 1) {
        let promoted = format_one_decimal(quotient(count, scale));
        return format!("{promoted}{suffix}");
    }
    // At the top tier, divide by the number of words in one tenth.
    // Multiplying the count by ten first could overflow.
    let tenths = count / (scale / 10);
    format!("{}{suffix}", format_one_decimal(quotient(tenths, 10)))
}

/// Python divides integers with a single rounding to the nearest double.
/// Below 2^53 both operands are exact. Larger counts are only used to detect
/// rollover, which is certain even in the top tier.
#[expect(
    clippy::cast_precision_loss,
    reason = "integer operands are exact or only used to detect rollover"
)]
fn quotient(numerator: u64, denominator: u64) -> f64 {
    numerator as f64 / denominator as f64
}
