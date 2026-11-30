//! Python's text of a float: its `repr`, its one-decimal fixed form, and v1's
//! abbreviation of a word count, which divides and rounds as Python does.

use std::iter;

/// The tiers of [`format_words`], from the highest: the suffix and the count
/// it stands for.
const TIERS: [(&str, u64); 4] = [
    ("t", 1_000_000_000_000),
    ("b", 1_000_000_000),
    ("m", 1_000_000),
    ("k", 1_000),
];

/// The bits of a double's significand, with the one a normal double leaves
/// implicit.
const SIGNIFICAND_BITS: u32 = 53;

/// Returns the text Python's `repr` writes for `value`.
///
/// The digits are the fewest that read back as `value`, and of those the
/// closest to it, the even one of two as close. The text is positional where the decimal point falls
/// after at most 16 digits and before at most 4 zeros after the point, with
/// `.0` after a whole number; elsewhere it is `d.ddde+XX`, with a sign and
/// at least two digits in the exponent. An infinity is `inf` or `-inf`, a
/// NaN `nan`, and a negative zero `-0.0`.
pub fn py_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    // Rust's exponent form gives the fewest digits that read back, but of two
    // as close it may take the odd one, so the digits are those of the value
    // rounded half to even to that many wherever those read back too.
    let shortest = format!("{:e}", value.abs());
    let places = shortest
        .split_once('e')
        .map_or(0, |(mantissa, _)| mantissa.len().saturating_sub(2));
    let nearest = format!("{:.places$e}", value.abs());
    let chosen = if nearest.parse() == Ok(value.abs()) {
        nearest
    } else {
        shortest
    };
    let (mantissa, exponent) = chosen
        .split_once('e')
        .expect("the exponent form of a finite double should hold an exponent");
    let digits = mantissa.replace('.', "");
    let exponent: i32 = exponent
        .parse()
        .expect("the exponent of a finite double should be a decimal integer");
    // The point falls after this many of the digits: past them, or before
    // them where it is not positive.
    let point = exponent + 1;
    let mut repr = String::with_capacity(digits.len() + 8);
    if value.is_sign_negative() {
        repr.push('-');
    }
    if (-4 < point) && (point <= 16) {
        let places = usize::try_from(point.unsigned_abs()).expect("16 places fit usize");
        if point <= 0 {
            repr.push_str("0.");
            repr.extend(iter::repeat_n('0', places));
            repr.push_str(&digits);
        } else if let Some(zeros) = places.checked_sub(digits.len()) {
            repr.push_str(&digits);
            repr.extend(iter::repeat_n('0', zeros));
            repr.push_str(".0");
        } else {
            repr.push_str(&digits[..places]);
            repr.push('.');
            repr.push_str(&digits[places..]);
        }
    } else {
        repr.push_str(&digits[..1]);
        if digits.len() > 1 {
            repr.push('.');
            repr.push_str(&digits[1..]);
        }
        let sign = if exponent < 0 { '-' } else { '+' };
        repr.push_str(&format!("e{sign}{:02}", exponent.unsigned_abs()));
    }
    repr
}

/// Returns `value` with one digit after the point, as Python's `.1f` writes
/// it: the exact value of the double, rounded half to even.
///
/// An infinity is `inf` or `-inf`, and a NaN `nan`.
pub fn format_one_decimal(value: f64) -> String {
    if value.is_nan() {
        "nan".to_owned()
    } else if value.is_infinite() {
        if value > 0.0 { "inf" } else { "-inf" }.to_owned()
    } else {
        // Rust's fixed form writes the exact value of the double and rounds
        // half to even, as Python's does.
        format!("{value:.1}")
    }
}

/// Returns a word count with the suffix of its tier, as v1's
/// `wiki.util.str.format_words` writes it: `950`, `15.2k`, `1.0m`.
///
/// The count is divided by its tier's size as Python divides two integers,
/// to the double nearest the exact quotient, and written with one decimal
/// from the exact value of that double: 1,050 is `1.1k`, since its double
/// lies above 1.05, and 1,250 is `1.2k`, a tie rounded to even. A count
/// whose quotient rounds to 1,000 is written in the next tier up, and one in
/// the top tier is cut to one decimal below the roll-over instead.
pub fn format_words(count: u64) -> String {
    for (tier, (suffix, threshold)) in TIERS.iter().enumerate() {
        if count >= *threshold {
            let scaled = quotient(count, *threshold);
            // Promote into the next tier when the rounding would carry this
            // one to 1,000.
            if round_one_decimal(scaled) >= 1_000.0 {
                if let Some((upper_suffix, upper_threshold)) =
                    tier.checked_sub(1).map(|upper| TIERS[upper])
                {
                    let upper = format_one_decimal(quotient(count, upper_threshold));
                    return format!("{upper}{upper_suffix}");
                }
                // The top tier has none above it, so the count is cut below
                // the roll-over.
                let tenths = u128::from(count) * 10 / u128::from(*threshold);
                let tenths = u64::try_from(tenths)
                    .expect("a count's tenths of the top tier should fit 64 bits");
                return format!("{}{suffix}", format_one_decimal(quotient(tenths, 10)));
            }
            return format!("{}{suffix}", format_one_decimal(scaled));
        }
    }
    count.to_string()
}

/// Returns `value` rounded to one decimal as Python's `round(value, 1)` does:
/// the double of its one-decimal text.
fn round_one_decimal(value: f64) -> f64 {
    format_one_decimal(value)
        .parse()
        .expect("the one-decimal text of a finite double should read back")
}

/// Returns the double nearest `numerator / denominator`, ties to even, as
/// Python's `/` gives it for two integers.
///
/// The denominator is a tier's size or 10, so it is exact as a double. A
/// numerator below 2**53 is too, and then one division rounds once. A
/// numerator past that is divided as an integer, and the quotient is rounded
/// to the bits of a double from what the division leaves.
fn quotient(numerator: u64, denominator: u64) -> f64 {
    debug_assert!(
        (1..=TIERS[0].1).contains(&denominator),
        "the denominator should be a tier's size or 10"
    );
    if numerator < (1 << SIGNIFICAND_BITS) {
        #[expect(
            clippy::cast_precision_loss,
            reason = "both operands are below 2**53, so each is exact as a double"
        )]
        return numerator as f64 / denominator as f64;
    }
    // Scaled by 2**64, the quotient of a numerator of 2**53 or more by a
    // denominator below 2**40 holds more than 53 bits.
    let scaled = u128::from(numerator) << 64;
    let whole = scaled / u128::from(denominator);
    let exact = scaled % u128::from(denominator) == 0;
    let shift = u128::BITS - whole.leading_zeros() - SIGNIFICAND_BITS;
    let mut significand = whole >> shift;
    let rest = whole & ((1 << shift) - 1);
    let half = 1 << (shift - 1);
    if rest > half || (rest == half && (!exact || significand & 1 == 1)) {
        significand += 1;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a significand of at most 2**53 is exact as a double"
    )]
    let significand = significand as f64;
    let exponent = i32::try_from(shift).expect("a shift of a 128-bit quotient fits 32 bits") - 64;
    significand * power_of_two(exponent)
}

/// Returns 2 to the power `exponent`, for an exponent of a normal double.
fn power_of_two(exponent: i32) -> f64 {
    let biased =
        u64::try_from(exponent + 1023).expect("the exponent should be one of a normal double");
    f64::from_bits(biased << 52)
}
