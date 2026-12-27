//! Whitespace, character classes and case conversion for wiki text.
//!
//! [`len`] counts Unicode code points. [`offset`] converts a character index to a
//! byte offset for slicing.

use std::borrow::Cow;

use crate::unicode;

/// Greek capital sigma has two lowercase forms depending on context.
const CAPITAL_SIGMA: char = '\u{3A3}';
const SMALL_SIGMA: char = '\u{3C3}';
const FINAL_SIGMA: char = '\u{3C2}';

/// Strips leading and trailing Python whitespace.
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Strips leading Python whitespace.
pub fn lstrip(text: &str) -> &str {
    text.trim_start_matches(is_space)
}

/// Strips trailing Python whitespace.
pub fn rstrip(text: &str) -> &str {
    text.trim_end_matches(is_space)
}

/// Splits on runs of Python whitespace and omits empty words.
pub fn split(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_space).filter(|word| !word.is_empty())
}

/// Splits wiki lines at `\n` alone. A final `\n` adds no empty line.
pub fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split_terminator('\n')
}

/// Converts `text` to lowercase using Python's Unicode tables.
///
/// A capital sigma takes the final form if a cased letter precedes it and
/// none follows it, skipping case-ignorable characters in both directions.
pub fn lower(text: &str) -> String {
    let mut lowered = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        if c == CAPITAL_SIGMA {
            let before = &text[..at];
            let after = &text[at + CAPITAL_SIGMA.len_utf8()..];
            let is_final =
                cased_past_ignorable(before.chars().rev()) && !cased_past_ignorable(after.chars());
            lowered.push(if is_final { FINAL_SIGMA } else { SMALL_SIGMA });
        } else {
            match unicode::LOWER.get(c) {
                Some(mapped) => lowered.push_str(mapped),
                None => lowered.push(c),
            }
        }
    }
    lowered
}

/// Folds `text` for case-insensitive comparison.
pub fn casefold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.chars() {
        match unicode::CASEFOLD.get(c) {
            Some(mapped) => folded.push_str(mapped),
            None => folded.push(c),
        }
    }
    folded
}

/// Tests for a nonempty string of letters.
pub fn isalpha(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| unicode::ALPHA.contains(c))
}

/// Tests for a nonempty string of letters and numbers.
pub fn isalnum(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| unicode::ALNUM.contains(c))
}

/// Tests whether `text` is a valid Python identifier.
pub fn isidentifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| unicode::IDENTIFIER_START.contains(c))
        && chars.all(|c| unicode::IDENTIFIER_CONTINUE.contains(c))
}

/// Tests whether every character is printable. The empty string is printable.
pub fn isprintable(text: &str) -> bool {
    text.chars().all(|c| unicode::PRINTABLE.contains(c))
}

/// Removes common indentation.
///
/// Only spaces and tabs count toward indentation, and they must match
/// exactly. Lines consisting entirely of Python whitespace become empty.
pub fn dedent(text: &str) -> String {
    let mut lines: Vec<_> = text
        .split('\n')
        .map(|line| if line.chars().all(is_space) { "" } else { line })
        .collect();
    // The lexicographic extremes share exactly the prefix common to all lines.
    let nonblank = lines.iter().copied().filter(|line| !line.is_empty());
    let first = nonblank.clone().min().unwrap_or("");
    let last = nonblank.max().unwrap_or("");
    let margin = first
        .bytes()
        .zip(last.bytes())
        .take_while(|&(one, other)| one == other && matches!(one, b' ' | b'\t'))
        .count();
    for line in &mut lines {
        if !line.is_empty() {
            *line = &line[margin..];
        }
    }
    lines.join("\n")
}

/// Converts `\r\n` and bare `\r` to `\n`.
///
/// Borrows the input exactly when it contains no carriage returns.
pub fn universal_newlines(text: &str) -> Cow<'_, str> {
    let Some((first, rest)) = text.split_once('\r') else {
        return Cow::Borrowed(text);
    };
    let mut normalized = String::with_capacity(text.len());
    normalized.push_str(first);
    for line in rest.split('\r') {
        normalized.push('\n');
        normalized.push_str(line.strip_prefix('\n').unwrap_or(line));
    }
    Cow::Owned(normalized)
}

/// Returns the number of Unicode code points in `text`.
pub fn len(text: &str) -> usize {
    text.chars().count()
}

/// Converts a code point index to a byte offset, clamped to the end of `text`.
pub fn offset(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(at, _)| at)
}

fn is_space(c: char) -> bool {
    unicode::WHITESPACE.contains(c)
}

/// Tests the first character outside [`unicode::CASE_IGNORABLE`] for case.
fn cased_past_ignorable(mut chars: impl Iterator<Item = char>) -> bool {
    chars
        .find(|&c| !unicode::CASE_IGNORABLE.contains(c))
        .is_some_and(|c| unicode::CASED.contains(c))
}
