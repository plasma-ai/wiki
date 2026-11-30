//! Hand scanners: the patterns that look around the text they match.
//!
//! A lookaround or a backreference puts a pattern on the backtracking engine
//! of the regex gateway, which costs several times what Python's `re` does.
//! Each of these three runs on every line or every page a command reads, so
//! it is a scan written by hand, with the operations the engine calls on the
//! pattern. An operation returns what the operation of `re` of the same name
//! returns for the pattern's text, on any text: a position is a byte offset.
//!
//! Every character a pattern here names is an ASCII one, and no byte of
//! another character of a UTF-8 text is an ASCII byte. So each scan reads
//! bytes, and every offset it returns is on a character boundary.

use std::ops::Range;

/// The pattern `(?<!\[)\\\[\\?\[`: a wikilink whose brackets a formatter
/// escaped, `\[[` or `\[\[`, with no `[` before it.
pub static ESCAPED_WIKILINK: EscapedWikilink = EscapedWikilink;

/// The pattern ``^ {0,3}(`{3,}(?=[^`]*$)|~{3,})``: the fence that opens a code
/// block, a run of three or more backticks or tildes after at most three
/// spaces, where no backtick follows a run of backticks.
pub static FENCE_OPEN: FenceOpen = FenceOpen;

/// The pattern
/// ``(?<!`)(`+)(?!`)(?:[^`\n]|\n(?![ \t]*\n)|(?!\1(?!`))`+(?!`))+?\1(?!`)``:
/// an inline code span, from a run of backticks to the next run of the same
/// length, with something between them and no blank line.
pub static CODE_SPAN: CodeSpan = CodeSpan;

/// The scanner of [`ESCAPED_WIKILINK`].
#[derive(Debug, Clone, Copy)]
pub struct EscapedWikilink;

impl EscapedWikilink {
    /// Returns the text of the pattern.
    pub fn as_str(self) -> &'static str {
        r"(?<!\[)\\\[\\?\["
    }

    /// Returns the span of the first match in `text`.
    pub fn search(self, text: &str) -> Option<Range<usize>> {
        let bytes = text.as_bytes();
        let mut from = 0;
        while let Some(found) = text[from..].find(r"\[") {
            let start = from + found;
            let rest = &bytes[start + 2..];
            let length = if rest.starts_with(br"\[") {
                4
            } else if rest.starts_with(b"[") {
                3
            } else {
                0
            };
            let behind = start.checked_sub(1).map(|before| bytes[before]);
            if (length != 0) && (behind != Some(b'[')) {
                return Some(start..start + length);
            }
            from = start + 1;
        }
        None
    }
}

/// The scanner of [`FENCE_OPEN`].
#[derive(Debug, Clone, Copy)]
pub struct FenceOpen;

impl FenceOpen {
    /// Returns the text of the pattern.
    pub fn as_str(self) -> &'static str {
        r"^ {0,3}(`{3,}(?=[^`]*$)|~{3,})"
    }

    /// Returns the span of the fence where `text` opens with a match: group 1
    /// of the pattern. The match itself runs from the start of `text` to the
    /// end of the fence.
    pub fn match_start(self, text: &str) -> Option<Range<usize>> {
        let bytes = text.as_bytes();
        let indent = run(bytes, 0, b' ');
        let mark = *bytes.get(indent)?;
        if (indent > 3) || !matches!(mark, b'`' | b'~') {
            return None;
        }
        let end = indent + run(bytes, indent, mark);
        // The lookahead reads to the end of the text, not of the line: `[^`]`
        // takes a newline, so a backtick on any later line ends the match.
        if (end - indent < 3) || ((mark == b'`') && bytes[end..].contains(&b'`')) {
            return None;
        }
        Some(indent..end)
    }
}

/// The scanner of [`CODE_SPAN`].
#[derive(Debug, Clone, Copy)]
pub struct CodeSpan;

impl CodeSpan {
    /// Returns the text of the pattern.
    pub fn as_str(self) -> &'static str {
        r"(?<!`)(`+)(?!`)(?:[^`\n]|\n(?![ \t]*\n)|(?!\1(?!`))`+(?!`))+?\1(?!`)"
    }

    /// Returns the span of every match in `text`, in order, no two of which
    /// overlap. Group 1 of the pattern is the run of backticks a match opens
    /// with.
    pub fn finditer(self, text: &str) -> CodeSpans<'_> {
        CodeSpans {
            bytes: text.as_bytes(),
            from: 0,
        }
    }
}

/// The matches of [`CODE_SPAN`] in one text.
#[derive(Debug, Clone)]
#[must_use = "an iterator finds nothing until it is read"]
pub struct CodeSpans<'t> {
    bytes: &'t [u8],
    /// Where the search for the next match starts: never inside a run of
    /// backticks.
    from: usize,
}

impl Iterator for CodeSpans<'_> {
    type Item = Range<usize>;

    fn next(&mut self) -> Option<Range<usize>> {
        loop {
            let found = self.bytes[self.from..]
                .iter()
                .position(|byte| *byte == b'`')?;
            let start = self.from + found;
            let ticks = run(self.bytes, start, b'`');
            if let Some(end) = closing(self.bytes, start + ticks, ticks) {
                self.from = end;
                return Some(start..end);
            }
            // The look-behind refuses a match that starts inside the run, so
            // the next one starts at a later run.
            self.from = start + ticks;
        }
    }
}

/// Returns the end of the code span that a run of `ticks` backticks opens
/// before `from`: the end of the first run of that length after `from`.
///
/// The pattern takes what lies between the two runs one item at a time, and
/// each position has one item at most: a character that is no backtick and no
/// newline, a newline that no blank line follows, or a whole run of another
/// length. So the first run of the length closes the span, and the span has
/// no end where a blank line or the end of the text comes first.
fn closing(bytes: &[u8], from: usize, ticks: usize) -> Option<usize> {
    let mut at = from;
    loop {
        match *bytes.get(at)? {
            b'`' => {
                let length = run(bytes, at, b'`');
                at += length;
                if length == ticks {
                    return Some(at);
                }
            }
            b'\n' => {
                at += 1;
                let blank = at
                    + bytes[at..]
                        .iter()
                        .take_while(|byte| matches!(**byte, b' ' | b'\t'))
                        .count();
                if bytes.get(blank) == Some(&b'\n') {
                    return None;
                }
            }
            _ => at += 1,
        }
    }
}

/// Returns how many bytes equal to `byte` stand in a row from `from` on.
fn run(bytes: &[u8], from: usize, byte: u8) -> usize {
    bytes[from..]
        .iter()
        .take_while(|other| **other == byte)
        .count()
}
