//! Python's `str` for text the engine does not control: the methods v1 calls
//! on a page, a name, a setting or the output of git, each as the oracle's
//! interpreter answers it.
//!
//! A position that slices a text is a byte offset, and a length is a count
//! of code points, as Python counts it: [`len`] and [`offset`] turn one into
//! the other.

use std::borrow::Cow;
use std::iter;
use std::mem;

use crate::unicode;

/// The capital sigma, which `str.lower` lowers by what stands around it to
/// one of the two small sigmas.
const CAPITAL_SIGMA: char = '\u{3A3}';
const SMALL_SIGMA: char = '\u{3C3}';
const FINAL_SIGMA: char = '\u{3C2}';

/// Returns `text` without the white space at either end, as `str.strip`
/// does with no argument.
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Returns `text` without the white space at its start, as `str.lstrip`
/// does with no argument.
pub fn lstrip(text: &str) -> &str {
    text.trim_start_matches(is_space)
}

/// Returns `text` without the white space at its end, as `str.rstrip` does
/// with no argument.
pub fn rstrip(text: &str) -> &str {
    text.trim_end_matches(is_space)
}

/// Returns `text` without the characters of `chars` at either end, as
/// `str.strip` does with an argument.
pub fn strip_chars<'a>(text: &'a str, chars: &str) -> &'a str {
    text.trim_matches(|c| chars.contains(c))
}

/// Returns `text` without the characters of `chars` at its start, as
/// `str.lstrip` does with an argument.
pub fn lstrip_chars<'a>(text: &'a str, chars: &str) -> &'a str {
    text.trim_start_matches(|c| chars.contains(c))
}

/// Returns `text` without the characters of `chars` at its end, as
/// `str.rstrip` does with an argument.
pub fn rstrip_chars<'a>(text: &'a str, chars: &str) -> &'a str {
    text.trim_end_matches(|c| chars.contains(c))
}

/// Returns the words of `text`, the runs between its white space, as
/// `str.split` gives them with no separator: no word is empty.
pub fn split(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_space).filter(|word| !word.is_empty())
}

/// Returns the lines of `text` without their ends, as `str.splitlines`
/// gives them: a line ends at any character of [`unicode::LINE_BREAK`], and
/// at `\r\n` as one end. A line end at the end of the text opens no other
/// line.
pub fn splitlines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(end) = rest.find(|c| unicode::LINE_BREAK.contains(c)) else {
            return Some(mem::take(&mut rest));
        };
        let (line, after) = rest.split_at(end);
        let mut chars = after.chars();
        chars.next();
        rest = after.strip_prefix("\r\n").unwrap_or(chars.as_str());
        Some(line)
    })
}

/// Returns the lines of `text` split at `\n` alone, as v1's `split_lines`
/// gives them: a final `\n` ends the last line without opening another, and
/// no other character ends a line.
pub fn split_lines(text: &str) -> impl Iterator<Item = &str> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    (!text.is_empty())
        .then(|| body.split('\n'))
        .into_iter()
        .flatten()
}

/// Returns `text` with each tab replaced by the spaces up to the next column
/// that is a multiple of `tabsize`, as `str.expandtabs` does. A column is
/// counted in code points from the start of the text or of the last `\n` or
/// `\r`; a tab size of 0 removes every tab.
pub fn expandtabs(text: &str, tabsize: usize) -> Cow<'_, str> {
    if !text.contains('\t') {
        return Cow::Borrowed(text);
    }
    let mut expanded = String::with_capacity(text.len());
    let mut column = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                if tabsize > 0 {
                    let spaces = tabsize - column % tabsize;
                    expanded.extend(iter::repeat_n(' ', spaces));
                    column += spaces;
                }
            }
            '\n' | '\r' => {
                expanded.push(c);
                column = 0;
            }
            _ => {
                expanded.push(c);
                column += 1;
            }
        }
    }
    Cow::Owned(expanded)
}

/// Returns `text` in lower case, as `str.lower` writes it: each character
/// as it lowers by itself, but for a capital sigma, which lowers to the
/// final sigma where a cased letter comes before it and none after it, with
/// case-ignorable characters between them read past.
pub fn lower(text: &str) -> String {
    let mut lowered = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        if c == CAPITAL_SIGMA {
            let before = &text[..at];
            let after = &text[at + CAPITAL_SIGMA.len_utf8()..];
            let ends =
                cased_past_ignorable(before.chars().rev()) && !cased_past_ignorable(after.chars());
            lowered.push(if ends { FINAL_SIGMA } else { SMALL_SIGMA });
        } else {
            match unicode::LOWER.get(c) {
                Some(mapped) => lowered.push_str(mapped),
                None => lowered.push(c),
            }
        }
    }
    lowered
}

/// Returns `text` folded for a comparison that ignores case, as
/// `str.casefold` writes it.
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

/// Returns whether `text` holds a character and only letters, as
/// `str.isalpha` does.
pub fn isalpha(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| unicode::ALPHA.contains(c))
}

/// Returns whether `text` holds a character and only letters and digits, as
/// `str.isalnum` does.
pub fn isalnum(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| unicode::ALNUM.contains(c))
}

/// Returns whether `text` is an identifier, as `str.isidentifier` does: a
/// character that may start one, then characters that may continue one.
pub fn isidentifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| unicode::IDENTIFIER_START.contains(c))
        && chars.all(|c| unicode::IDENTIFIER_CONTINUE.contains(c))
}

/// Returns whether every character of `text` is printable, as
/// `str.isprintable` does: the empty text is.
pub fn isprintable(text: &str) -> bool {
    text.chars().all(|c| unicode::PRINTABLE.contains(c))
}

/// Returns `text` with the margin its lines share removed, as
/// `textwrap.dedent` of the oracle's interpreter writes it.
///
/// The margin is the run of spaces and tabs at the start of every line that
/// is not white space alone, so a space and a tab are two margins. A line of
/// white space alone, which is any character `str.isspace` accepts, is
/// written empty.
pub fn dedent(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let written = || {
        lines
            .iter()
            .copied()
            .filter(|line| !line.is_empty() && !isspace(line))
    };
    // The margin the first and the last of those lines in code-point order
    // share is the margin every line between them shares, which is how
    // Python measures it.
    let first = written().min().unwrap_or("");
    let last = written().max().unwrap_or("");
    let margin = first
        .bytes()
        .zip(last.bytes())
        .take_while(|&(one, other)| one == other && matches!(one, b' ' | b'\t'))
        .count();
    let kept: Vec<&str> = lines
        .iter()
        .map(|line| {
            if line.is_empty() || isspace(line) {
                ""
            } else {
                &line[margin..]
            }
        })
        .collect();
    kept.join("\n")
}

/// Returns `text` as a read in text mode returns it: each `\r\n` and each
/// other `\r` written as `\n`.
pub fn universal_newlines(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Returns the length of `text` as Python's `len` counts it, in code points.
pub fn len(text: &str) -> usize {
    text.chars().count()
}

/// Returns the byte offset in `text` of the code point at `index`, or the
/// length of `text` in bytes where `index` is past its last code point, as
/// a slice of Python's clamps it.
pub fn offset(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(at, _)| at)
}

/// Returns whether `c` is white space, as `str.isspace` reads a character.
fn is_space(c: char) -> bool {
    unicode::WHITESPACE.contains(c)
}

/// Returns whether `text` holds a character and only white space, as
/// `str.isspace` does.
fn isspace(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_space)
}

/// Returns whether the first character of `chars` that is not case
/// ignorable is a cased letter.
fn cased_past_ignorable(mut chars: impl Iterator<Item = char>) -> bool {
    chars
        .find(|&c| !unicode::CASE_IGNORABLE.contains(c))
        .is_some_and(|c| unicode::CASED.contains(c))
}
