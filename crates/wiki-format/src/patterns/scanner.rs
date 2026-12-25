//! Byte scanners for common Markdown patterns.
//!
//! These patterns run on every page or line. Scanning avoids backtracking
//! for lookarounds and backreferences while preserving Python's `re` matches.
//! The delimiters are ASCII, so the returned byte offsets always fall on
//! UTF-8 character boundaries.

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
        for (start, first) in text.match_indices(r"\[") {
            if text[..start].ends_with('[') {
                continue;
            }
            let rest = &text[start + first.len()..];
            let second = rest.strip_prefix('\\').unwrap_or(rest);
            if let Some(after) = second.strip_prefix('[') {
                return Some(start..text.len() - after.len());
            }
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

    /// Returns group 1, the opening fence without its indentation.
    pub fn match_start(self, text: &str) -> Option<Range<usize>> {
        let bytes = text.as_bytes();
        let indent = run(bytes, b' ');
        let mark = *bytes.get(indent)?;
        if indent > 3 || !matches!(mark, b'`' | b'~') {
            return None;
        }
        let width = run(&bytes[indent..], mark);
        let end = indent + width;
        // The lookahead accepts newlines, so even a backtick on a later
        // line rules out a backtick fence when passed multiline text.
        if width < 3 || (mark == b'`' && bytes[end..].contains(&b'`')) {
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

    /// Returns nonoverlapping spans in source order.
    ///
    /// Group 1 is the opening run of backticks.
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
    /// The next search always starts outside a run of backticks.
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
            let ticks = run(&self.bytes[start..], b'`');
            self.from = start + ticks;
            if let Some(end) = closing(self.bytes, self.from, ticks) {
                self.from = end;
                return Some(start..end);
            }
        }
    }
}

/// Finds the end of the first equally long run before a blank line.
/// A longer run is indivisible, so its suffix cannot close the span.
fn closing(bytes: &[u8], mut at: usize, ticks: usize) -> Option<usize> {
    loop {
        match *bytes.get(at)? {
            b'`' => {
                let length = run(&bytes[at..], b'`');
                at += length;
                if length == ticks {
                    return Some(at);
                }
            }
            b'\n' => {
                at += 1;
                while matches!(bytes.get(at), Some(b' ' | b'\t')) {
                    at += 1;
                }
                if bytes.get(at) == Some(&b'\n') {
                    return None;
                }
            }
            _ => at += 1,
        }
    }
}

fn run(bytes: &[u8], byte: u8) -> usize {
    bytes.iter().take_while(|&&other| other == byte).count()
}
