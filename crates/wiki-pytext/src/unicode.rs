//! What Python makes of one character: the sets and mappings that `str`, `re`
//! and `unicodedata` read from the Unicode tables of the oracle's interpreter.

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

/// The characters `str.isidentifier` accepts at the start of a text, `_`
/// among them.
pub static IDENTIFIER_START: CharSet = CharSet::new(tables::IDENTIFIER_START);

/// The characters `str.isidentifier` accepts after the first.
pub static IDENTIFIER_CONTINUE: CharSet = CharSet::new(tables::IDENTIFIER_CONTINUE);

/// The characters `str.lower` and `str.title` read as cased letters: a
/// capital sigma after one is lowered to the final sigma.
pub static CASED: CharSet = CharSet::new(tables::CASED);

/// The characters `str.lower` reads past when it looks for a cased letter
/// before or after a capital sigma.
pub static CASE_IGNORABLE: CharSet = CharSet::new(tables::CASE_IGNORABLE);

/// What `str.lower` writes for each character it changes, when the character
/// stands alone.
pub static LOWER: CharMap<&str> = CharMap::new(tables::LOWER);

/// What `str.casefold` writes for each character it changes.
pub static CASEFOLD: CharMap<&str> = CharMap::new(tables::CASEFOLD);

/// The digit `int` reads each character of [`DECIMAL`] as.
pub static DECIMAL_VALUE: CharMap<u8> = CharMap::new(tables::DECIMAL_VALUE);

/// The lower case `re` compares a character by under `IGNORECASE`, for each
/// character it changes.
pub static RE_LOWER: CharMap<char> = CharMap::new(tables::RE_LOWER);

/// The upper case `re` reads for a character under `IGNORECASE`, for each
/// character it changes. It is the first character of what `str.upper`
/// writes (`S` for U+00DF, where `str.upper` writes `SS`), so it is no table
/// for `str.upper`.
pub static RE_UPPER: CharMap<char> = CharMap::new(tables::RE_UPPER);

/// The other characters a `str` pattern matches under `IGNORECASE` for a
/// character in lower case, such as the long s for `s`.
pub static RE_CASES: CharMap<&[char]> = CharMap::new(tables::RE_CASES);

/// A set of characters.
#[derive(Debug)]
pub struct CharSet {
    /// The ASCII characters of the set, one bit each. Most text is ASCII, and
    /// a shift answers for it several times faster than a search of the
    /// ranges.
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
            while point < 0x80 && point <= *ranges[index].end() as u32 {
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

/// A mapping of characters.
///
/// It holds only the characters Python maps to something. A case mapping does
/// not hold a character it leaves as it is.
#[derive(Debug)]
pub struct CharMap<V: 'static> {
    entries: &'static [(char, V)],
}

impl<V: Copy> CharMap<V> {
    /// Wraps entries in ascending order of their characters, each character
    /// once.
    const fn new(entries: &'static [(char, V)]) -> Self {
        Self { entries }
    }

    /// Returns what `c` maps to, or `None` when the mapping does not hold it.
    pub fn get(&self, c: char) -> Option<V> {
        let index = self
            .entries
            .binary_search_by_key(&c, |&(key, _)| key)
            .ok()?;
        Some(self.entries[index].1)
    }

    /// Returns each character the mapping holds with what it maps to, in
    /// ascending order of the characters.
    pub fn entries(&self) -> &'static [(char, V)] {
        self.entries
    }
}

/// Returns `text` in Normalization Form C, as `unicodedata.normalize` returns
/// it for `'NFC'`.
pub fn nfc(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    match unicode_normalization::is_nfc_quick(text.chars()) {
        IsNormalized::Yes => Cow::Borrowed(text),
        IsNormalized::No | IsNormalized::Maybe => Cow::Owned(text.nfc().collect()),
    }
}

/// Returns `text` in Normalization Form D, as `unicodedata.normalize` returns
/// it for `'NFD'`.
pub fn nfd(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    match unicode_normalization::is_nfd_quick(text.chars()) {
        IsNormalized::Yes => Cow::Borrowed(text),
        IsNormalized::No | IsNormalized::Maybe => Cow::Owned(text.nfd().collect()),
    }
}

#[cfg(test)]
mod tests {
    use std::ops::RangeInclusive;

    use super::CharMap;
    use super::CharSet;

    /// Checks that one range can include the last ASCII and first non-ASCII characters.
    #[test]
    fn membership_spans_the_ascii_boundary() {
        static RANGES: [RangeInclusive<char>; 2] = ['a'..='z', '\u{7f}'..='\u{80}'];
        let set = CharSet::new(&RANGES);
        assert!(set.contains('z'));
        assert!(!set.contains('~'));
        assert!(set.contains('\u{7f}'));
        assert!(set.contains('\u{80}'));
        assert!(!set.contains('\u{81}'));
    }

    /// Checks that a sparse mapping can include both ends of the Unicode scalar range.
    #[test]
    fn mappings_include_the_first_and_last_scalar() {
        let map = CharMap::new(&[('\0', 'a'), (char::MAX, 'z')]);
        assert_eq!(map.get('\0'), Some('a'));
        assert_eq!(map.get('a'), None);
        assert_eq!(map.get(char::MAX), Some('z'));
    }
}
