//! Unicode character sets and mappings for Python's `str`, `re` and `unicodedata`.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::ops::RangeInclusive;

use unicode_normalization::IsNormalized;
use unicode_normalization::UnicodeNormalization as _;

mod tables;

/// The version of the Unicode tables this module holds.
pub const VERSION: &str = tables::VERSION;

/// The characters `str.isspace` accepts: what `str.strip` and `str.split`
/// take for white space, and what `\s` matches in a `str` pattern.
pub static WHITESPACE: CharSet = CharSet::new(tables::WHITESPACE);

/// The characters `str.splitlines` ends a line at.
pub static LINE_BREAK: CharSet = CharSet::new(tables::LINE_BREAK);

/// The characters `str.isprintable` accepts, which `repr` writes as they are.
pub static PRINTABLE: CharSet = CharSet::new(tables::PRINTABLE);

/// The characters `str.isalpha` accepts.
pub static ALPHA: CharSet = CharSet::new(tables::ALPHA);

/// The characters `str.isalnum` accepts. `\w` matches these and `_` in a
/// `str` pattern.
pub static ALNUM: CharSet = CharSet::new(tables::ALNUM);

/// The characters `str.isdecimal` accepts, which `\d` matches in a `str`
/// pattern.
pub static DECIMAL: CharSet = CharSet::new(tables::DECIMAL);

/// Characters that can start a Python identifier, including `_`.
pub static IDENTIFIER_START: CharSet = CharSet::new(tables::IDENTIFIER_START);

/// Characters allowed after the first character of a Python identifier.
pub static IDENTIFIER_CONTINUE: CharSet = CharSet::new(tables::IDENTIFIER_CONTINUE);

/// Cased characters used to determine the lowercase form of Greek sigma.
pub static CASED: CharSet = CharSet::new(tables::CASED);

/// Characters ignored when looking for a cased letter on either side of sigma.
pub static CASE_IGNORABLE: CharSet = CharSet::new(tables::CASE_IGNORABLE);

/// Lowercase mappings for individual characters outside any context.
pub static LOWER: CharMap<&str> = CharMap::new(tables::LOWER);

/// Character mappings used by `str.casefold`.
pub static CASEFOLD: CharMap<&str> = CharMap::new(tables::CASEFOLD);

/// The numeric value of each [`DECIMAL`] digit.
pub static DECIMAL_VALUE: CharMap<u8> = CharMap::new(tables::DECIMAL_VALUE);

/// Lowercase mappings used by `re.IGNORECASE`.
pub static RE_LOWER: CharMap<char> = CharMap::new(tables::RE_LOWER);

/// Uppercase mappings used by `re.IGNORECASE`.
///
/// Each mapping keeps only the first character of `str.upper`, e.g. `S` for
/// U+00DF where the full uppercase form is `SS`.
pub static RE_UPPER: CharMap<char> = CharMap::new(tables::RE_UPPER);

/// Additional matches under `re.IGNORECASE`, such as the long s for `s`.
pub static RE_CASES: CharMap<&[char]> = CharMap::new(tables::RE_CASES);

/// A set of characters.
#[derive(Debug)]
pub struct CharSet {
    /// One bit per ASCII character avoids a binary search on the common path.
    ascii: u128,
    ranges: &'static [RangeInclusive<char>],
}

impl CharSet {
    /// Wraps ranges in ascending order, no two of which overlap or touch.
    const fn new(ranges: &'static [RangeInclusive<char>]) -> Self {
        let mut ascii = 0;
        let mut index = 0;
        while index < ranges.len() {
            // `u32::from` is not const, and a `char` always fits a `u32`.
            let mut point = *ranges[index].start() as u32;
            while point < u128::BITS && point <= *ranges[index].end() as u32 {
                ascii |= 1 << point;
                point += 1;
            }
            index += 1;
        }
        Self { ascii, ranges }
    }

    /// Returns whether the set holds `c`.
    pub fn contains(&self, c: char) -> bool {
        if c.is_ascii() {
            return self.ascii >> u32::from(c) & 1 == 1;
        }
        self.ranges
            .binary_search_by(|range| {
                if *range.end() < c {
                    Ordering::Less
                } else if *range.start() > c {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .is_ok()
    }

    /// Returns the set as ranges in ascending order, no two of which overlap
    /// or touch.
    pub fn ranges(&self) -> &'static [RangeInclusive<char>] {
        self.ranges
    }
}

/// A sparse mapping from characters to values.
///
/// A case mapping omits characters it leaves unchanged.
#[derive(Debug)]
pub struct CharMap<V: 'static> {
    entries: &'static [(char, V)],
}

impl<V: Copy> CharMap<V> {
    /// Entries must have unique keys in ascending order.
    const fn new(entries: &'static [(char, V)]) -> Self {
        Self { entries }
    }

    /// Returns the value for `c`, or `None` if it has no mapping.
    pub fn get(&self, c: char) -> Option<V> {
        let index = self
            .entries
            .binary_search_by_key(&c, |&(key, _)| key)
            .ok()?;
        Some(self.entries[index].1)
    }

    /// Returns all entries in ascending character order.
    pub fn entries(&self) -> &'static [(char, V)] {
        self.entries
    }
}

/// Returns `text` in Normalization Form C like `unicodedata.normalize('NFC', text)`.
pub fn nfc(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    match unicode_normalization::is_nfc_quick(text.chars()) {
        IsNormalized::Yes => Cow::Borrowed(text),
        IsNormalized::No | IsNormalized::Maybe => Cow::Owned(text.nfc().collect()),
    }
}

/// Returns `text` in Normalization Form D like `unicodedata.normalize('NFD', text)`.
pub fn nfd(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    match unicode_normalization::is_nfd_quick(text.chars()) {
        IsNormalized::Yes => Cow::Borrowed(text),
        IsNormalized::No | IsNormalized::Maybe => Cow::Owned(text.nfd().collect()),
    }
}
