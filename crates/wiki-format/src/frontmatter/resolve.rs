//! YAML 1.1 scalar resolution and validation compatible with PyYAML.
//!
//! The reader keeps scalar text and its resolved tag. The writer also checks
//! whether a safe loader could construct a value from that text, so it can
//! quote otherwise invalid dates, numbers and reserved keys.

use wiki_pytext::json::INT_MAX_STR_DIGITS;
use wiki_pytext::re::Pattern;

use crate::patterns;

/// Place n from the right (starting at zero) is multiplied by `60**n`.
/// Python raises when that integer no longer fits a double. The first such
/// power is `60**174`, which exceeds `2**1024`.
const MAX_SEXAGESIMAL_PLACES: usize = 174;

/// The implicit tag of a YAML scalar.
///
/// The loader tries eight implicit resolvers in order. Unmatched scalars
/// fall back to strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarTag {
    /// A boolean, `tag:yaml.org,2002:bool`.
    Bool,
    /// A float, `tag:yaml.org,2002:float`.
    Float,
    /// An integer, `tag:yaml.org,2002:int`.
    Int,
    /// The merge key `<<`, `tag:yaml.org,2002:merge`.
    Merge,
    /// A null, `tag:yaml.org,2002:null`.
    Null,
    /// A date, or a date and a time, `tag:yaml.org,2002:timestamp`.
    Timestamp,
    /// The value key `=`, `tag:yaml.org,2002:value`.
    Value,
    /// A key of YAML itself, `tag:yaml.org,2002:yaml`. No plain scalar opens
    /// with `!`, `&` or `*`, so only a quoted scalar under the non-specific
    /// tag `!` resolves to it.
    Yaml,
    /// A string, `tag:yaml.org,2002:str`.
    Str,
}

impl ScalarTag {
    /// Resolves a plain scalar or a scalar with the non-specific tag `!`.
    ///
    /// Untagged quoted scalars are strings. Explicit tags other than `!`
    /// bypass resolution. For an implicit tag the first character selects
    /// candidate patterns in loader order, and the first match wins.
    ///
    /// Each pattern ends in `$`, so a single final newline still matches.
    /// For example, a block scalar `! |` containing `12` resolves to an integer.
    pub fn resolve(value: &str) -> Self {
        // No resolver matches an internal newline. Reject it before sending
        // an unbounded block scalar to the bounded backtracking engine.
        if value.strip_suffix('\n').unwrap_or(value).contains('\n') {
            return Self::Str;
        }
        let resolvers: &[Self] = match value.chars().next() {
            None | Some('~') => &[Self::Null],
            Some('y' | 'Y' | 't' | 'T' | 'f' | 'F' | 'o' | 'O') => &[Self::Bool],
            Some('n' | 'N') => &[Self::Bool, Self::Null],
            Some('-' | '+') => &[Self::Float, Self::Int],
            Some('0'..='9') => &[Self::Float, Self::Int, Self::Timestamp],
            Some('.') => &[Self::Float],
            Some('<') => &[Self::Merge],
            Some('=') => &[Self::Value],
            Some('!' | '&' | '*') => &[Self::Yaml],
            Some(_) => &[],
        };
        resolvers
            .iter()
            .copied()
            .find(|tag| {
                tag.pattern()
                    .is_some_and(|pattern| pattern.match_start(value).is_some())
            })
            .unwrap_or(Self::Str)
    }

    /// Resolves a scalar and checks whether a safe loader can construct it.
    ///
    /// Returns the tag from [`Self::resolve`] without allocating the converted
    /// value. This checks the scalar in value position, where tags such as
    /// the merge key have no constructor.
    ///
    /// # Errors
    ///
    /// - [`ConstructError::NoDigits`] for an integer with no digits after its prefix.
    /// - [`ConstructError::TooManyDigits`] for a decimal or sexagesimal
    ///   integer with a run of more than 4,300 digits.
    /// - [`ConstructError::FloatOverflow`] for a sexagesimal float of 175
    ///   places or more.
    /// - [`ConstructError::Date`], [`ConstructError::Time`] and
    ///   [`ConstructError::Offset`] for an invalid date, time or UTC offset.
    /// - [`ConstructError::NoConstructor`] for the merge key, the value key
    ///   and a key of YAML itself.
    /// - [`ConstructError::UnreadBool`] and [`ConstructError::UnreadFloat`]
    ///   for a boolean, an infinity or a NaN with a line break after it.
    pub fn construct(value: &str) -> Result<Self, ConstructError> {
        let tag = Self::resolve(value);
        match tag {
            Self::Bool if value.ends_with('\n') => return Err(ConstructError::UnreadBool),
            Self::Bool | Self::Null | Self::Str => {}
            Self::Int => construct_int(value)?,
            Self::Float => construct_float(value)?,
            Self::Timestamp => construct_timestamp(value)?,
            Self::Merge | Self::Value | Self::Yaml => return Err(ConstructError::NoConstructor),
        }
        Ok(tag)
    }

    /// Returns the tag in YAML's spelling, such as `tag:yaml.org,2002:str`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "tag:yaml.org,2002:bool",
            Self::Float => "tag:yaml.org,2002:float",
            Self::Int => "tag:yaml.org,2002:int",
            Self::Merge => "tag:yaml.org,2002:merge",
            Self::Null => "tag:yaml.org,2002:null",
            Self::Timestamp => "tag:yaml.org,2002:timestamp",
            Self::Value => "tag:yaml.org,2002:value",
            Self::Yaml => "tag:yaml.org,2002:yaml",
            Self::Str => "tag:yaml.org,2002:str",
        }
    }

    /// Strings are the fallback and have no resolver pattern.
    fn pattern(self) -> Option<&'static Pattern> {
        let pattern = match self {
            Self::Bool => &patterns::IMPLICIT_BOOL,
            Self::Float => &patterns::IMPLICIT_FLOAT,
            Self::Int => &patterns::IMPLICIT_INT,
            Self::Merge => &patterns::IMPLICIT_MERGE,
            Self::Null => &patterns::IMPLICIT_NULL,
            Self::Timestamp => &patterns::IMPLICIT_TIMESTAMP,
            Self::Value => &patterns::IMPLICIT_VALUE,
            Self::Yaml => &patterns::IMPLICIT_YAML,
            Self::Str => return None,
        };
        Some(pattern)
    }
}

/// Why a strict loader builds no value from a scalar it has resolved.
///
/// Each variant stands for one error the loader's constructor raises, and
/// its doc comment names the Python class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ConstructError {
    /// An integer has a base prefix, `0b` or `0x`, and only underscores
    /// after it. Python's `int` raises `ValueError` on the empty text.
    #[error("an integer with no digit after its base prefix")]
    NoDigits,
    /// A decimal integer, or one place of a sexagesimal integer, has more
    /// than 4,300 digits, where Python's `int` raises `ValueError`. An
    /// integer in base 2, 8 or 16 has no limit.
    #[error("an integer of more than {} decimal digits", INT_MAX_STR_DIGITS)]
    TooManyDigits,
    /// With 175 or more sexagesimal places, the power of 60 exceeds the
    /// range of a double and Python raises `OverflowError`.
    #[error("a sexagesimal float of more than {} places", MAX_SEXAGESIMAL_PLACES)]
    FloatOverflow,
    /// A timestamp names a date no calendar has, such as the year 0, a 13th
    /// month or the 30th of February. `datetime` raises `ValueError`.
    #[error("a timestamp with a date no calendar has")]
    Date,
    /// A timestamp names an hour past 23, or a minute or a second past 59.
    /// `datetime` raises `ValueError`.
    #[error("a timestamp with a time no clock shows")]
    Time,
    /// A timestamp is a day or more from UTC. `timezone` raises
    /// `ValueError`.
    #[error("a timestamp a day or more from UTC")]
    Offset,
    /// The scalar resolves to the merge key, the value key or a key of YAML
    /// itself, and the safe loader holds no constructor for those tags. It
    /// raises `ConstructorError`, an error of its own.
    #[error("a scalar of a tag the loader has no constructor for")]
    NoConstructor,
    /// A boolean has a line break after its word. The loader looks the
    /// whole text up among its six words, and Python raises `KeyError`.
    #[error("a boolean with a line break after it")]
    UnreadBool,
    /// An infinity or a NaN has a line break after it. The loader then
    /// hands the text to Python's `float`, which reads neither spelling and
    /// raises `ValueError`.
    #[error("an infinity or a NaN with a line break after it")]
    UnreadFloat,
}

/// Resolution checks the syntax. Construction ignores signs, underscores
/// and the optional final newline when counting digits.
fn construct_int(value: &str) -> Result<(), ConstructError> {
    let value = value.strip_prefix(['+', '-']).unwrap_or(value);
    if let Some(digits) = value
        .strip_prefix("0b")
        .or_else(|| value.strip_prefix("0x"))
        && digits.bytes().all(|byte| matches!(byte, b'_' | b'\n'))
    {
        return Err(ConstructError::NoDigits);
    }
    // A leading zero selects zero itself or a power-of-two base. Python's
    // digit limit applies only to decimal runs, one per sexagesimal place.
    if !value.starts_with('0')
        && value
            .split(':')
            .any(|place| place.bytes().filter(u8::is_ascii_digit).count() > INT_MAX_STR_DIGITS)
    {
        return Err(ConstructError::TooManyDigits);
    }
    Ok(())
}

fn construct_float(value: &str) -> Result<(), ConstructError> {
    // The number of colons is the exponent of the leftmost place.
    if value.matches(':').count() >= MAX_SEXAGESIMAL_PLACES {
        return Err(ConstructError::FloatOverflow);
    }
    // A trailing newline passes the resolver but prevents the loader's
    // special-case lookup. Python's float parser rejects the leading dot.
    if let Some(word) = value.strip_suffix('\n') {
        let word = word.strip_prefix(['+', '-']).unwrap_or(word);
        if word.eq_ignore_ascii_case(".inf") || word.eq_ignore_ascii_case(".nan") {
            return Err(ConstructError::UnreadFloat);
        }
    }
    Ok(())
}

/// The loader builds the time zone first, then validates the calendar date
/// before the clock. It truncates fractional seconds to six digits.
fn construct_timestamp(value: &str) -> Result<(), ConstructError> {
    let parts = patterns::TIMESTAMP_REGEXP
        .match_start(value)
        .expect("a resolved timestamp should match the constructor pattern");
    let number = |name| {
        parts.name(name).map_or(0, |digits| {
            digits
                .parse::<u32>()
                .expect("a timestamp component should have at most four digits")
        })
    };
    // The offset is a duration. Check its total, even for values like +23:60.
    if parts.name("tz_sign").is_some() {
        let minutes = number("tz_hour") * 60 + number("tz_minute");
        if minutes >= 24 * 60 {
            return Err(ConstructError::Offset);
        }
    }
    date(number("year"), number("month"), number("day"))?;
    if number("hour") >= 24 || number("minute") >= 60 || number("second") >= 60 {
        return Err(ConstructError::Time);
    }
    Ok(())
}

/// Checks a date as Python's `date` does: a year from 1, a month from 1 to
/// 12, and a day the month has in that year of the Gregorian calendar.
fn date(year: u32, month: u32, day: u32) -> Result<(), ConstructError> {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if (year == 0) || !(1..=days).contains(&day) {
        return Err(ConstructError::Date);
    }
    Ok(())
}
