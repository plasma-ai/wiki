//! Unicode ranges and case folding for Python literals and character classes.

use std::fmt::Write as _;

use crate::re::translate::NOTHING;
use crate::re::tree::Category;
use crate::re::tree::Class;
use crate::re::tree::Member;
use crate::unicode;
use crate::unicode::CharMap;

/// Python folds class ranges within the Basic Multilingual Plane at
/// compile time. Ranges extending past it also need runtime case matching.
const LAST_BMP: u32 = 0xFFFF;

/// The surrogates: code points a pattern can name and no text holds.
const SURROGATES: (u32, u32) = (0xD800, 0xDFFF);

/// A set of code points: ranges in ascending order, no two of which overlap
/// or touch. It may hold surrogates, which are left out when it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CodeSet {
    ranges: Vec<(u32, u32)>,
}

impl CodeSet {
    /// Builds the set of the code points that `ranges` hold, in any order.
    fn new(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            match merged.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => merged.push((lo, hi)),
            }
        }
        Self { ranges: merged }
    }

    pub(super) fn contains(&self, code: u32) -> bool {
        let index = self.ranges.partition_point(|&(_, hi)| hi < code);
        self.ranges.get(index).is_some_and(|&(lo, _)| lo <= code)
    }

    pub(super) fn complement(&self) -> Self {
        let mut ranges = Vec::with_capacity(self.ranges.len() + 1);
        let mut next = 0;
        for &(lo, hi) in &self.ranges {
            if lo > next {
                ranges.push((next, lo - 1));
            }
            next = hi + 1;
        }
        if next <= u32::from(char::MAX) {
            ranges.push((next, u32::from(char::MAX)));
        }
        Self { ranges }
    }

    /// Returns the set without the code points of `other`.
    fn without(&self, other: &Self) -> Self {
        let mut ranges = Vec::with_capacity(self.ranges.len());
        let mut others = other.ranges.iter().copied().peekable();
        for &(lo, hi) in &self.ranges {
            let mut next = lo;
            while let Some(&(other_lo, other_hi)) = others.peek() {
                if other_lo > hi {
                    break;
                }
                if other_hi >= next {
                    if other_lo > next {
                        ranges.push((next, other_lo - 1));
                    }
                    next = other_hi + 1;
                }
                if other_hi > hi {
                    break;
                }
                others.next();
            }
            if next <= hi {
                ranges.push((next, hi));
            }
        }
        Self { ranges }
    }

    /// Writes the set as a native class, or as one character where it holds
    /// one.
    pub(super) fn write(&self, text: &mut String) {
        let held = self.without(&Self {
            ranges: vec![SURROGATES],
        });
        match held.ranges[..] {
            [] => text.push_str(NOTHING),
            [(lo, hi)] if lo == hi => {
                let _ = write!(text, r"\x{{{lo:X}}}");
            }
            _ => {
                text.push('[');
                for &(lo, hi) in &held.ranges {
                    let _ = write!(text, r"\x{{{lo:X}}}");
                    if hi > lo {
                        let _ = write!(text, r"-\x{{{hi:X}}}");
                    }
                }
                text.push(']');
            }
        }
    }
}

/// Returns the characters a literal matches: the character, or under the
/// ignore-case flag every character `_sre` compares equal to it.
pub(super) fn literal(code: u32, ignore_case: bool) -> CodeSet {
    if !(ignore_case && is_cased(code)) {
        return CodeSet::new(vec![(code, code)]);
    }
    let lowered = lower(code);
    let mut folded = vec![(lowered, lowered)];
    folded.extend(cases(lowered));
    unfolded(&CodeSet::new(folded))
}

/// Builds the class CPython's `_optimize_charset` and `_sre` match.
///
/// Ignore-case only changes a class with a cased member. Python compares
/// the lowercase input against folded literals, folded BMP ranges and
/// class escapes. A range extending past the BMP also matches the upper
/// case of the lowercase input, across the entire original range.
pub(super) fn members(class: &Class) -> CodeSet {
    let mut written = Vec::new();
    let mut folded = Vec::new();
    let mut narrow = Vec::new();
    let mut wide = Vec::new();
    let mut cased = false;
    for member in &class.members {
        match *member {
            Member::Literal(code) => {
                written.push((code, code));
                if class.ignore_case {
                    let lowered = lower(code);
                    folded.push((lowered, lowered));
                    folded.extend(cases(lowered));
                    cased |= is_cased(lowered);
                }
            }
            Member::Range(lo, hi) => {
                written.push((lo, hi));
                if !class.ignore_case {
                    continue;
                }
                if lo <= LAST_BMP {
                    narrow.push((lo, hi.min(LAST_BMP)));
                }
                if hi > LAST_BMP {
                    wide.push((lo, hi));
                    cased = true;
                } else {
                    cased |= holds_key(&unicode::RE_LOWER, lo, hi)
                        || holds_key(&unicode::RE_UPPER, lo, hi);
                }
            }
            Member::Category(named) => {
                let set = category(named);
                if class.ignore_case {
                    folded.extend(&set.ranges);
                }
                written.extend(set.ranges);
            }
        }
    }
    let set = if cased {
        // Overlapping ranges share their case variants. Fold their union
        // so even a class of many ranges scans the case tables only once.
        if !narrow.is_empty() {
            let lowered = image(&CodeSet::new(narrow), &unicode::RE_LOWER);
            for &(key, others) in unicode::RE_CASES.entries() {
                if lowered.contains(u32::from(key)) {
                    folded.extend(others.iter().map(|&c| (u32::from(c), u32::from(c))));
                }
            }
            folded.extend(lowered.ranges);
        }
        let wide = CodeSet::new(wide);
        for &(key, upper) in unicode::RE_UPPER.entries() {
            if wide.contains(u32::from(upper)) {
                folded.push((u32::from(key), u32::from(key)));
            }
        }
        folded.extend(wide.ranges);
        unfolded(&CodeSet::new(folded))
    } else {
        CodeSet::new(written)
    };
    if class.negated { set.complement() } else { set }
}

/// Returns the characters a class escape matches.
pub(super) fn category(named: Category) -> CodeSet {
    let (table, negated) = match named {
        Category::Digit => (&unicode::DECIMAL, false),
        Category::NotDigit => (&unicode::DECIMAL, true),
        Category::Space => (&unicode::WHITESPACE, false),
        Category::NotSpace => (&unicode::WHITESPACE, true),
        Category::Word => (&unicode::ALNUM, false),
        Category::NotWord => (&unicode::ALNUM, true),
    };
    let mut ranges: Vec<(u32, u32)> = table
        .ranges()
        .iter()
        .map(|range| (u32::from(*range.start()), u32::from(*range.end())))
        .collect();
    if matches!(named, Category::Word | Category::NotWord) {
        ranges.push((u32::from('_'), u32::from('_')));
    }
    let set = CodeSet::new(ranges);
    if negated { set.complement() } else { set }
}

/// Returns every character whose lowercase form belongs to `folded`.
fn unfolded(folded: &CodeSet) -> CodeSet {
    let mut changed = Vec::new();
    let mut ranges = Vec::new();
    for &(key, lowered) in unicode::RE_LOWER.entries() {
        changed.push((u32::from(key), u32::from(key)));
        if folded.contains(u32::from(lowered)) {
            ranges.push((u32::from(key), u32::from(key)));
        }
    }
    ranges.extend(folded.without(&CodeSet::new(changed)).ranges);
    CodeSet::new(ranges)
}

/// Maps the set through `map`, keeping code points with no mapping.
fn image(set: &CodeSet, map: &CharMap<char>) -> CodeSet {
    let mut changed = Vec::new();
    let mut ranges = Vec::new();
    for &(key, mapped) in map.entries() {
        if set.contains(u32::from(key)) {
            changed.push((u32::from(key), u32::from(key)));
            ranges.push((u32::from(mapped), u32::from(mapped)));
        }
    }
    ranges.extend(set.without(&CodeSet::new(changed)).ranges);
    CodeSet::new(ranges)
}

/// Checks whether `map` changes any code point in the inclusive range.
fn holds_key(map: &CharMap<char>, lo: u32, hi: u32) -> bool {
    let entries = map.entries();
    let index = entries.partition_point(|&(key, _)| u32::from(key) < lo);
    entries
        .get(index)
        .is_some_and(|&(key, _)| u32::from(key) <= hi)
}

/// Returns the lower case `_sre` compares `code` by.
fn lower(code: u32) -> u32 {
    char::from_u32(code)
        .and_then(|c| unicode::RE_LOWER.get(c))
        .map_or(code, u32::from)
}

/// Returns whether `_sre` reads `code` as a cased character: one that its
/// lower case or its upper case changes.
fn is_cased(code: u32) -> bool {
    char::from_u32(code)
        .is_some_and(|c| unicode::RE_LOWER.get(c).is_some() || unicode::RE_UPPER.get(c).is_some())
}

/// Returns the other characters a pattern matches for a character in lower
/// case.
fn cases(lowered: u32) -> impl Iterator<Item = (u32, u32)> {
    char::from_u32(lowered)
        .and_then(|c| unicode::RE_CASES.get(c))
        .unwrap_or_default()
        .iter()
        .map(|&c| (u32::from(c), u32::from(c)))
}
