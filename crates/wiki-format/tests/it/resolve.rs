//! YAML 1.1 scalar construction and the limits that affect quoting.

use wiki_format::ConstructError;
use wiki_format::ScalarTag;

/// Checks the decimal digit limit independently of signs, separators and the number base.
#[test]
fn decimal_limits_apply_to_each_integer_place() {
    let digits = "9".repeat(4_300);
    for suffix in ["", ":59"] {
        let value = format!("-{digits}{suffix}");
        assert_eq!(ScalarTag::construct(&value), Ok(ScalarTag::Int));
        let extra = format!("-{digits}_9{suffix}");
        assert_eq!(
            ScalarTag::construct(&extra),
            Err(ConstructError::TooManyDigits)
        );
        assert_eq!(wiki_format::quote(&extra), format!("'{extra}'"));
    }
    let separated = format!("-{}", "9_".repeat(4_300));
    assert_eq!(ScalarTag::construct(&separated), Ok(ScalarTag::Int));
    for prefix in ["0b", "0", "0x"] {
        let value = format!("{prefix}{}", "1".repeat(5_000));
        assert_eq!(ScalarTag::construct(&value), Ok(ScalarTag::Int), "{prefix}");
    }
    for suffix in [".5", ":59.5"] {
        let value = format!("{}{suffix}", "9".repeat(5_000));
        assert_eq!(
            ScalarTag::construct(&value),
            Ok(ScalarTag::Float),
            "{suffix}"
        );
    }
}

/// Checks that the 175th base-60 place overflows a float while the corresponding integer still fits.
#[test]
fn only_the_overflowing_float_needs_quotes() {
    let limit = format!("1{}", ":00".repeat(173));
    let last = format!("{limit}.5");
    let overflow = format!("{limit}:00.5");
    assert_eq!(ScalarTag::construct(&last), Ok(ScalarTag::Float));
    assert_eq!(
        ScalarTag::construct(&overflow),
        Err(ConstructError::FloatOverflow)
    );
    assert_eq!(
        ScalarTag::construct(&format!("{limit}:00")),
        Ok(ScalarTag::Int)
    );
    assert_eq!(wiki_format::quote(&last), last.as_str());
    assert_eq!(wiki_format::quote(&overflow), format!("'{overflow}'"));
}

/// Checks that timestamp errors name the offset first, then the calendar, then the clock.
#[test]
fn timestamp_validation_follows_loader_order() {
    for value in [
        "2000-02-29",
        "2001-01-01T23:59:59.123456789012Z",
        "2001-01-01 00:00:00 +23:59",
        "2001-01-01 00:00:00 -23:59",
    ] {
        assert_eq!(
            ScalarTag::construct(value),
            Ok(ScalarTag::Timestamp),
            "{value}"
        );
    }
    for (value, error) in [
        ("2001-02-30 24:00:00 +24", ConstructError::Offset),
        ("2001-01-01 00:00:00 +23:60", ConstructError::Offset),
        ("2001-01-01 00:00:00 -24", ConstructError::Offset),
        ("2001-02-30 24:00:00", ConstructError::Date),
        ("0000-01-01", ConstructError::Date),
        ("2001-13-01", ConstructError::Date),
        ("2001-01-00", ConstructError::Date),
        ("1900-02-29", ConstructError::Date),
        ("2001-01-01T24:00:00", ConstructError::Time),
        ("2001-01-01T23:60:00", ConstructError::Time),
        ("2001-01-01T23:59:60Z", ConstructError::Time),
    ] {
        assert_eq!(ScalarTag::construct(value), Err(error), "{value}");
    }
}

/// Checks the spellings where resolving a tag and constructing its value give different answers.
#[test]
fn a_resolved_tag_can_still_fail_construction() {
    for (value, tag, error) in [
        ("Yes\n", ScalarTag::Bool, ConstructError::UnreadBool),
        ("-.INF\n", ScalarTag::Float, ConstructError::UnreadFloat),
        (".nan\n", ScalarTag::Float, ConstructError::UnreadFloat),
        ("-0x__\n", ScalarTag::Int, ConstructError::NoDigits),
        ("0b_", ScalarTag::Int, ConstructError::NoDigits),
        ("<<", ScalarTag::Merge, ConstructError::NoConstructor),
        ("=", ScalarTag::Value, ConstructError::NoConstructor),
        ("&", ScalarTag::Yaml, ConstructError::NoConstructor),
    ] {
        assert_eq!(ScalarTag::resolve(value), tag, "{value:?}");
        assert_eq!(ScalarTag::construct(value), Err(error), "{value:?}");
    }
    for (value, tag) in [
        ("yes", ScalarTag::Bool),
        ("yes\n\n", ScalarTag::Str),
        ("-.Inf", ScalarTag::Float),
        (".NaN", ScalarTag::Float),
        ("0x1f\n", ScalarTag::Int),
        ("0_", ScalarTag::Int),
        ("~", ScalarTag::Null),
    ] {
        assert_eq!(ScalarTag::construct(value), Ok(tag), "{value:?}");
    }
}
