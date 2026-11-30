//! What a strict YAML reader makes of a scalar that states no tag.
//!
//! The Python tool reads a block through PyYAML, a loader of YAML 1.1. Its
//! resolver gives a scalar with no tag the tag of the first pattern its text
//! matches, or a string's, and its constructor then builds a value under
//! that tag, or raises. The engine keeps a scalar as its text and builds
//! nothing: [`ScalarTag::resolve`] is the resolver, and [`ScalarTag::construct`] answers
//! whether the constructor would raise.

use wiki_pytext::re::Match;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;

use crate::patterns;

/// The most decimal digits Python's `int` reads from a text: the default of
/// `sys.get_int_max_str_digits()`. A base that is a power of two has no
/// limit.
const INT_MAX_STR_DIGITS: usize = 4_300;

/// The first power of 60 that is no double: `60**174` is past `2**1024`, so
/// Python raises where it multiplies a float by it.
const SEXAGESIMAL_FLOAT_LIMIT: usize = 174;

/// The tag a strict YAML reader resolves a scalar to where the text states
/// none.
///
/// The variants are the loader's eight implicit resolvers, in its order, and
/// the tag of every other scalar, a string's.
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
    /// Resolves the text of a scalar whose tag the loader reads from the text.
    ///
    /// This is `Resolver.resolve` of the loader for a scalar node whose tag
    /// may be left out where it is written plain: a plain scalar with no
    /// tag, and a scalar of any style under the non-specific tag `!`. A
    /// quoted scalar with no tag is a string, and a scalar that states
    /// another tag has that tag, so neither is resolved.
    ///
    /// The first character of `value` selects the patterns it is put to, in
    /// the loader's order, and the first one that matches gives the tag.
    /// Each pattern ends at `$`, so one line break after the text it takes
    /// still matches: the block scalar `! |` over `12` is an integer.
    pub fn resolve(value: &str) -> Self {
        // NOTE: No pattern of a resolver takes a line break, and each runs
        // from `^` to `$` outside the multiline flag, so a text with a line
        // break before its last character matches none. The gateway runs
        // such a text on the backtracking engine, whose stack has a bound,
        // and the text of a block scalar has none.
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

    /// Resolves the text of a scalar as [`Self::resolve`] does and checks that
    /// a strict loader builds a value from it, as the value of a key.
    ///
    /// This is what `yaml.safe_load` makes of the scalar once it is scanned:
    /// the resolver gives it a tag, and the constructor of that tag builds
    /// an object from the text or raises. The function builds nothing and
    /// returns the tag. A string is built from any text, and so are a null
    /// and, on one line, a boolean and a float that is not sexagesimal.
    ///
    /// # Errors
    ///
    /// Returns the [`ConstructError`] that names why the loader raises:
    ///
    /// - [`ConstructError::NoDigits`] for an integer whose base prefix no
    ///   digit follows.
    /// - [`ConstructError::TooManyDigits`] for a decimal or sexagesimal
    ///   integer with a run of more than 4,300 digits.
    /// - [`ConstructError::FloatOverflow`] for a sexagesimal float of 175
    ///   places or more.
    /// - [`ConstructError::Date`], [`ConstructError::Time`] and
    ///   [`ConstructError::Offset`] for a timestamp no calendar, clock or
    ///   time zone holds.
    /// - [`ConstructError::NoConstructor`] for the merge key, the value key
    ///   and a key of YAML itself.
    /// - [`ConstructError::UnreadBool`] and [`ConstructError::UnreadFloat`]
    ///   for a boolean, an infinity or a NaN with a line break after it.
    pub fn construct(value: &str) -> Result<Self, ConstructError> {
        let tag = Self::resolve(value);
        match tag {
            Self::Null | Self::Str => {}
            Self::Bool => construct_bool(value)?,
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

    /// Returns the pattern of the tag, which the loader asks
    /// `regexp.match(value)` of; `None` for a string, the tag of what no
    /// pattern takes.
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
/// its doc comment names the Python class. [`Self::is_rejection`] tells the
/// classes a caller of the loader expects from the two it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ConstructError {
    /// An integer has a base prefix, `0b` or `0x`, and only underscores
    /// after it. Python's `int` raises `ValueError` on the empty text.
    #[error("an integer with no digit after its base prefix")]
    NoDigits,
    /// A decimal integer, or one place of a sexagesimal integer, has more
    /// than 4,300 digits, where Python's `int` raises `ValueError`. An
    /// integer in base 2, 8 or 16 has no limit.
    #[error("an integer of more than 4300 decimal digits")]
    TooManyDigits,
    /// A sexagesimal float has 175 places or more, so the loader multiplies
    /// a float by a power of 60 that is no double, and Python raises
    /// `OverflowError`.
    #[error("a sexagesimal float of more than 174 places")]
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

impl ConstructError {
    /// Returns whether the error is one a caller of the loader expects: an
    /// error of the loader's own or Python's `ValueError`, which the Python
    /// tool takes for a value it cannot write plain.
    ///
    /// The two others, the `OverflowError` of [`Self::FloatOverflow`] and
    /// the `KeyError` of [`Self::UnreadBool`], pass through that reading as
    /// errors of the program.
    pub const fn is_rejection(self) -> bool {
        match self {
            Self::NoDigits
            | Self::TooManyDigits
            | Self::Date
            | Self::Time
            | Self::Offset
            | Self::NoConstructor
            | Self::UnreadFloat => true,
            Self::FloatOverflow | Self::UnreadBool => false,
        }
    }
}

/// Checks a boolean as `construct_yaml_bool` of the loader builds one: it
/// looks the lowered text up among its six words, which a text with a line
/// break after the word is not.
fn construct_bool(value: &str) -> Result<(), ConstructError> {
    if value.ends_with('\n') {
        return Err(ConstructError::UnreadBool);
    }
    Ok(())
}

/// Checks an integer as `construct_yaml_int` of the loader builds one, in
/// its order: the underscores and the sign go, and the form of what is left
/// selects the base Python's `int` reads it in.
fn construct_int(value: &str) -> Result<(), ConstructError> {
    let value = value.replace('_', "");
    let value = value.strip_prefix(['+', '-']).unwrap_or(&value);
    if value == "0" {
        Ok(())
    } else if let Some(digits) = value.strip_prefix("0b") {
        digit_count(digits).map(drop)
    } else if let Some(digits) = value.strip_prefix("0x") {
        digit_count(digits).map(drop)
    } else if value.starts_with('0') {
        digit_count(value).map(drop)
    } else if value.contains(':') {
        value.split(':').try_for_each(decimal)
    } else {
        decimal(value)
    }
}

/// Checks a run of decimal digits as Python's `int` reads one: at most
/// [`INT_MAX_STR_DIGITS`] of them.
fn decimal(digits: &str) -> Result<(), ConstructError> {
    if digit_count(digits)? > INT_MAX_STR_DIGITS {
        return Err(ConstructError::TooManyDigits);
    }
    Ok(())
}

/// Counts the digits of a run that Python's `int` reads, which needs one.
///
/// `int` passes over white space at either end, and the one such character
/// a resolved scalar holds is a last line break; every other character of
/// `digits` is a digit of its base, as the resolver's pattern leaves it.
fn digit_count(digits: &str) -> Result<usize, ConstructError> {
    match digits.strip_suffix('\n').unwrap_or(digits).len() {
        0 => Err(ConstructError::NoDigits),
        count => Ok(count),
    }
}

/// Checks a float as `construct_yaml_float` of the loader builds one, in its
/// order: the underscores, the case and the sign go, then the two words it
/// knows, then a sexagesimal number, and Python's `float` reads the rest.
fn construct_float(value: &str) -> Result<(), ConstructError> {
    let value = text::lower(&value.replace('_', ""));
    let value = value.strip_prefix(['+', '-']).unwrap_or(&value);
    if (value == ".inf") || (value == ".nan") {
        Ok(())
    } else if value.contains(':') {
        // The loader multiplies the place after the n-th colon from the end
        // by `60**n`, an integer, whatever digits the place holds.
        if value.matches(':').count() >= SEXAGESIMAL_FLOAT_LIMIT {
            return Err(ConstructError::FloatOverflow);
        }
        Ok(())
    } else if value.starts_with(".inf") || value.starts_with(".nan") {
        Err(ConstructError::UnreadFloat)
    } else {
        Ok(())
    }
}

/// Checks a timestamp as `construct_yaml_timestamp` of the loader builds
/// one, in its order: a date alone is a `date`; a time's offset becomes a
/// `timezone` first, and the whole a `datetime`, which checks the date
/// before the time. The fraction is cut to six digits, so it never raises.
fn construct_timestamp(value: &str) -> Result<(), ConstructError> {
    let parts = patterns::TIMESTAMP_REGEXP
        .match_start(value)
        .expect("a text the resolver takes for a timestamp should hold the parts of one");
    let year = number(&parts, "year");
    let month = number(&parts, "month");
    let day = number(&parts, "day");
    if parts.name("hour").is_none() {
        return date(year, month, day);
    }
    let hour = number(&parts, "hour");
    let minute = number(&parts, "minute");
    let second = number(&parts, "second");
    if parts.name("tz_sign").is_some() {
        let minutes = number(&parts, "tz_hour") * 60 + number(&parts, "tz_minute");
        if minutes >= 24 * 60 {
            return Err(ConstructError::Offset);
        }
    }
    date(year, month, day)?;
    if (hour > 23) || (minute > 59) || (second > 59) {
        return Err(ConstructError::Time);
    }
    Ok(())
}

/// Returns the number a named group of digits spells, or 0 for a group that
/// took no part in the match. A group of [`patterns::TIMESTAMP_REGEXP`]
/// holds at most four digits.
fn number(parts: &Match<'_, '_>, name: &str) -> u32 {
    parts
        .name(name)
        .unwrap_or_default()
        .bytes()
        .fold(0, |number, digit| number * 10 + u32::from(digit - b'0'))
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
