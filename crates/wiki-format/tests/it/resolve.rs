//! Tests for the resolver of a scalar: what the function differential cannot
//! show.
//!
//! The differential holds the tag of a value, and the class of the error a
//! loader raises on it, to PyYAML on drawn values. These tests pin the rest:
//! both sides of each limit, the cause an error names where one Python class
//! stands for several, which errors a caller of the loader expects, the
//! order of the checks of a timestamp, and that no text panics.

use proptest::prelude::*;
use wiki_format::ConstructError;
use wiki_format::ScalarTag;

/// A value with what a strict loader makes of it.
struct Built {
    name: &'static str,
    value: String,
    built: Result<ScalarTag, ConstructError>,
}

impl Built {
    fn new(name: &'static str, value: &str, built: Result<ScalarTag, ConstructError>) -> Self {
        Self {
            name,
            value: value.to_owned(),
            built,
        }
    }
}

/// Returns the names of the rows a loader makes something else of.
fn wrong(rows: &[Built]) -> Vec<&'static str> {
    rows.iter()
        .filter(|row| ScalarTag::construct(&row.value) != row.built)
        .map(|row| row.name)
        .collect()
}

/// Checks both sides of each limit of the constructor: 4,300 decimal digits
/// in one run, which a base that is a power of two does not have and a float
/// does not have, the 175 places of a sexagesimal float, and an offset of a
/// day.
#[test]
fn construct_holds_both_sides_of_each_limit() {
    let nines = "9".repeat(4_300);
    let places = ":00".repeat(173);
    let rows = [
        Built::new("4300 digits", &nines, Ok(ScalarTag::Int)),
        Built::new(
            "4301 digits",
            &format!("{nines}9"),
            Err(ConstructError::TooManyDigits),
        ),
        Built::new(
            "4300 digits, signed, with underscores",
            &format!("-{}", "9_".repeat(4_300)),
            Ok(ScalarTag::Int),
        ),
        Built::new(
            "4300 digits in a first place",
            &format!("{nines}:59"),
            Ok(ScalarTag::Int),
        ),
        Built::new(
            "4301 digits in a first place",
            &format!("{nines}9:59"),
            Err(ConstructError::TooManyDigits),
        ),
        Built::new(
            "5000 binary digits",
            &format!("0b{}", "1".repeat(5_000)),
            Ok(ScalarTag::Int),
        ),
        Built::new(
            "5000 octal digits",
            &format!("0{}", "7".repeat(5_000)),
            Ok(ScalarTag::Int),
        ),
        Built::new(
            "5000 hexadecimal digits",
            &format!("0x{}", "f".repeat(5_000)),
            Ok(ScalarTag::Int),
        ),
        Built::new(
            "5000 digits of a float",
            &format!("{}.5", "9".repeat(5_000)),
            Ok(ScalarTag::Float),
        ),
        Built::new(
            "5000 digits of a sexagesimal float",
            &format!("{}:59.5", "9".repeat(5_000)),
            Ok(ScalarTag::Float),
        ),
        Built::new(
            "174 places of a float",
            &format!("1{places}.5"),
            Ok(ScalarTag::Float),
        ),
        Built::new(
            "175 places of a float",
            &format!("1{places}:00.5"),
            Err(ConstructError::FloatOverflow),
        ),
        Built::new(
            "175 places of an integer",
            &format!("1{places}:00"),
            Ok(ScalarTag::Int),
        ),
        Built::new(
            "a minute less than a day ahead",
            "2001-01-01 00:00:00 +23:59",
            Ok(ScalarTag::Timestamp),
        ),
        Built::new(
            "a minute less than a day behind",
            "2001-01-01 00:00:00 -23:59",
            Ok(ScalarTag::Timestamp),
        ),
        Built::new(
            "a day ahead",
            "2001-01-01 00:00:00 +24:00",
            Err(ConstructError::Offset),
        ),
        Built::new(
            "a day ahead, in minutes",
            "2001-01-01 00:00:00 +23:60",
            Err(ConstructError::Offset),
        ),
        Built::new(
            "a day behind",
            "2001-01-01 00:00:00 -24",
            Err(ConstructError::Offset),
        ),
    ];
    assert_eq!(wrong(&rows), Vec::<&str>::new());
}

/// Checks the cause each error names, and the order of a timestamp's
/// checks: the offset, then the date, then the time.
#[test]
fn construct_names_the_cause_of_each_error() {
    let rows = [
        Built::new("binary prefix", "0b_", Err(ConstructError::NoDigits)),
        Built::new("hexadecimal prefix", "-0x__", Err(ConstructError::NoDigits)),
        Built::new("a zero and an underscore", "0_", Ok(ScalarTag::Int)),
        Built::new("year 0", "0000-01-01", Err(ConstructError::Date)),
        Built::new("month 13", "2001-13-01", Err(ConstructError::Date)),
        Built::new("day 0", "2001-01-00", Err(ConstructError::Date)),
        Built::new(
            "the 29th of February in 1900",
            "1900-02-29",
            Err(ConstructError::Date),
        ),
        Built::new(
            "the 29th of February in 2000",
            "2000-02-29",
            Ok(ScalarTag::Timestamp),
        ),
        Built::new("hour 24", "2001-01-01 24:00:00", Err(ConstructError::Time)),
        Built::new(
            "second 60",
            "2001-01-01T23:59:60Z",
            Err(ConstructError::Time),
        ),
        Built::new(
            "a bad offset before a bad date",
            "2001-02-30 24:00:00 +24",
            Err(ConstructError::Offset),
        ),
        Built::new(
            "a bad date before a bad time",
            "2001-02-30 24:00:00",
            Err(ConstructError::Date),
        ),
        Built::new(
            "a fraction of any length",
            "2001-01-01 00:00:00.123456789012",
            Ok(ScalarTag::Timestamp),
        ),
        Built::new("the merge key", "<<", Err(ConstructError::NoConstructor)),
        Built::new("the value key", "=", Err(ConstructError::NoConstructor)),
        Built::new("a key of YAML", "&", Err(ConstructError::NoConstructor)),
        Built::new(
            "a boolean and a line break",
            "Yes\n",
            Err(ConstructError::UnreadBool),
        ),
        Built::new(
            "an infinity and a line break",
            "-.INF\n",
            Err(ConstructError::UnreadFloat),
        ),
        Built::new(
            "a NaN and a line break",
            ".nan\n",
            Err(ConstructError::UnreadFloat),
        ),
        Built::new("an integer and a line break", "0x1f\n", Ok(ScalarTag::Int)),
        Built::new("a boolean", "yes", Ok(ScalarTag::Bool)),
        Built::new("an infinity", ".inf", Ok(ScalarTag::Float)),
        Built::new("a signed infinity", "-.Inf", Ok(ScalarTag::Float)),
        Built::new("a NaN", ".NaN", Ok(ScalarTag::Float)),
        Built::new("a tilde", "~", Ok(ScalarTag::Null)),
        Built::new(
            "a prefix and a line break",
            "0x_\n",
            Err(ConstructError::NoDigits),
        ),
    ];
    assert_eq!(wrong(&rows), Vec::<&str>::new());
}

/// An error with whether a caller of the loader expects it.
struct Expected {
    error: ConstructError,
    rejection: bool,
}

/// Checks which errors a caller of the loader expects: those of the
/// loader's own and Python's `ValueError`, and not the `OverflowError` of a
/// sexagesimal float or the `KeyError` of a boolean before a line break.
#[test]
fn a_caller_expects_the_errors_of_the_loader_and_value_errors() {
    let rows = [
        Expected {
            error: ConstructError::NoDigits,
            rejection: true,
        },
        Expected {
            error: ConstructError::TooManyDigits,
            rejection: true,
        },
        Expected {
            error: ConstructError::FloatOverflow,
            rejection: false,
        },
        Expected {
            error: ConstructError::Date,
            rejection: true,
        },
        Expected {
            error: ConstructError::Time,
            rejection: true,
        },
        Expected {
            error: ConstructError::Offset,
            rejection: true,
        },
        Expected {
            error: ConstructError::NoConstructor,
            rejection: true,
        },
        Expected {
            error: ConstructError::UnreadBool,
            rejection: false,
        },
        Expected {
            error: ConstructError::UnreadFloat,
            rejection: true,
        },
    ];
    let wrong: Vec<ConstructError> = rows
        .iter()
        .filter(|row| row.error.is_rejection() != row.rejection)
        .map(|row| row.error)
        .collect();
    assert_eq!(wrong, Vec::new());
}

/// The pieces a drawn value is made of: the texts the resolvers' patterns
/// name, a line break, and whatever else a text holds.
fn value() -> impl Strategy<Value = String> {
    let marks = vec![
        "0", "1", "9", "59", "60", "_", ":", ".", "-", "+", "0b", "0x", "e+", "inf", "NaN", "yes",
        "Off", "null", "~", "<<", "=", "!", "T", "Z", " ", "\t", "\n", "2001", "-02-30",
    ];
    let piece = prop_oneof![
        6 => prop::sample::select(marks).prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..12).prop_map(|pieces| pieces.concat())
}

proptest! {
    /// Checks that any text resolves and is put to the constructor without a
    /// panic, that the tag a loader builds under is the one the text resolves
    /// to, that only a text a pattern takes raises, and that a text with a
    /// line break before its last character is a string.
    #[test]
    fn any_text_resolves_and_constructs(value in value()) {
        let tag = ScalarTag::resolve(&value);
        match ScalarTag::construct(&value) {
            Ok(built) => prop_assert_eq!(built, tag),
            Err(error) => {
                prop_assert!(!matches!(tag, ScalarTag::Str | ScalarTag::Null), "{tag:?}: {error}");
            }
        }
        let inside = value.strip_suffix('\n').unwrap_or(&value);
        if inside.contains('\n') {
            prop_assert_eq!(tag, ScalarTag::Str);
        }
    }
}
