//! The line grammar for reading malformed YAML and editing source text.
//!
//! Positions are byte offsets on character boundaries.

use std::borrow::Cow;
use std::iter;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::frontmatter::BYTE_ORDER_MARK;
use crate::patterns;

/// Flow punctuation after which a quote can open a value.
const VALUE_STARTS: &str = "[{,:-?";

/// A quote that opens a quoted scalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quote {
    /// `'`, inside which `''` is a quote of the text.
    Single,
    /// `"`, inside which a backslash escapes the character after it.
    Double,
}

impl Quote {
    /// Returns the quote `c` is, or `None` for any other character.
    pub fn of(c: char) -> Option<Self> {
        match c {
            '\'' => Some(Self::Single),
            '"' => Some(Self::Double),
            _ => None,
        }
    }

    /// Returns the character of the quote.
    pub fn as_char(self) -> char {
        match self {
            Self::Single => '\'',
            Self::Double => '"',
        }
    }
}

/// The state of a multiline flow collection after one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlowDepth {
    /// How many flow collections are open.
    pub depth: usize,
    /// The opening quote of a scalar that continues on the next line.
    pub quote: Option<Quote>,
}

/// A literal or folded scalar whose body continues across lines.
#[derive(Debug, Clone, Copy)]
pub(super) struct BlockScalar {
    /// The indentation of the key that owns the scalar.
    parent: usize,
    /// The indentation given by the header or the first line of content.
    pub(super) indent: Option<usize>,
    /// Whether the value includes trailing blank lines.
    pub(super) keep_breaks: bool,
}

impl BlockScalar {
    /// Reads the scalar header, which can stand below its key.
    pub(super) fn open(value: &str, parent: usize) -> Option<Self> {
        let header = patterns::BLOCK_HEADER.fullmatch(text::strip(value))?;
        let indicators = header
            .get(1)
            .expect("the indicators should be a group of every match");
        let indent = header.get(2).map(|digit| {
            let width: usize = digit
                .parse()
                .expect("an indentation digit should read as a number");
            parent + width
        });
        Some(Self {
            parent,
            indent,
            keep_breaks: indicators.contains('+'),
        })
    }

    /// Tests a nonblank line, inferring indentation from the first such line.
    pub(super) fn continues(&mut self, indent: usize) -> bool {
        indent > self.parent && indent >= *self.indent.get_or_insert(indent)
    }
}

/// Counts the leading ASCII spaces. Other white space is scalar content.
pub(super) fn indentation(line: &str) -> usize {
    line.len() - text::lstrip_chars(line, " ").len()
}

/// Which spellings count as an empty field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nulls {
    /// Missing values and empty strings in either kind of quote.
    Blank,
    /// Missing values and plain lowercase `null`.
    Null,
}

impl Nulls {
    fn spellings(self) -> &'static [&'static str] {
        match self {
            Self::Blank => &["", "''", "\"\""],
            Self::Null => &["", "null"],
        }
    }
}

/// Which lines of a field's body are its comment lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comments {
    /// Every line that opens with `#` after its indentation, as beside a
    /// plain or quoted value.
    Any,
    /// The lines that open with `#` at column 0, as inside a block scalar,
    /// whose indented lines are content.
    Unindented,
}

/// Folds the body of a folded scalar (`>`) into paragraphs.
///
/// Strips each line, joins consecutive nonblank lines with spaces and
/// separates paragraphs by one newline.
pub fn fold_lines(text: &str) -> String {
    let mut folded = String::new();
    let mut separator = "";
    for line in text.split('\n').map(text::strip) {
        if line.is_empty() {
            if !folded.is_empty() {
                separator = "\n";
            }
            continue;
        }
        folded.push_str(separator);
        folded.push_str(line);
        separator = " ";
    }
    folded
}

/// Trims the line and removes comments starting at or after whitespace.
///
/// A `#` inside a quoted scalar stays literal, including continuations
/// of the scalar opened by `quote` on a previous line. A quote within
/// plain text such as `rock 'n roll` does not open a scalar.
pub fn uncommented(text: &str, quote: Option<Quote>) -> &str {
    line_content(text, &mut FlowDepth { depth: 0, quote })
}

/// Strips a comment and carries open collections and quotes to the next line.
pub(super) fn line_content<'a>(line: &'a str, flow: &mut FlowDepth) -> &'a str {
    let (next, end) = scan_flow(line, *flow);
    *flow = next;
    text::strip(&line[..end])
}

/// Returns the anchors and tags that open the value of a key line, each
/// followed by one space, or nothing where none does.
///
/// # Panics
///
/// Panics if `indicator` has no colon.
pub fn properties(indicator: &str) -> String {
    let Some(matched) = patterns::PROPERTIES_RUN.match_start(after_colon(indicator)) else {
        return String::new();
    };
    let run = matched
        .get(1)
        .expect("the group of the properties should take part in every match");
    let mut properties = text::split(run).collect::<Vec<_>>().join(" ");
    properties.push(' ');
    properties
}

/// Updates the flow collection depth and open quote after a line of text.
///
/// `[` and `{` open a level, and `]` and `}` close one. A quoted scalar can
/// continue from `from`, start the line or follow `[`, `{`, `,`, `:`, `-` or `?`.
/// Brackets inside quotes and comments do not affect the depth.
pub fn flow_depth(text: &str, from: FlowDepth) -> FlowDepth {
    scan_flow(text, from).0
}

/// Returns the state at the end of a line and the byte where its comment
/// starts, or the line's length if it has none.
fn scan_flow(text: &str, from: FlowDepth) -> (FlowDepth, usize) {
    let mut depth = from.depth;
    let mut index = 0;
    let mut prev = None;
    if let Some(quote) = from.quote {
        let Some(end) = flow_end(text, quote.as_char()) else {
            return (from, text.len());
        };
        index = end;
        prev = Some(quote.as_char());
    }
    while let Some(char) = text[index..].chars().next() {
        if let Some(quote) = Quote::of(char)
            && opens_value(prev)
        {
            let Some(close) = flow_close(text, index) else {
                return (
                    FlowDepth {
                        depth,
                        quote: Some(quote),
                    },
                    text.len(),
                );
            };
            index = close + char.len_utf8();
            prev = Some(char);
            continue;
        }
        if char == '#' && follows_space(text, index) {
            return (FlowDepth { depth, quote: None }, index);
        }
        if matches!(char, '[' | '{') {
            depth += 1;
        } else if matches!(char, ']' | '}') {
            // A bracket that closes no level leaves the depth at none.
            depth = depth.saturating_sub(1);
        }
        if !is_space(char) {
            prev = Some(char);
        }
        index += char.len_utf8();
    }
    (FlowDepth { depth, quote: None }, text.len())
}

/// Joins collection lines with spaces for search, or returns `None` if empty.
///
/// Skips leading tags and anchors, standalone comments and inline comments.
/// A `#` in a quoted item stays literal even when the item spans lines.
///
/// # Panics
///
/// Panics if the first line of `text` has no colon.
pub fn collection_text(text: &str) -> Option<String> {
    let (key_line, body) = text.split_once('\n').unwrap_or((text, ""));
    let value = without_properties(text::strip(after_colon(key_line)));
    let mut flow = FlowDepth::default();
    let mut parts = Vec::new();
    for line in iter::once(value).chain(body.split('\n')) {
        if flow.quote.is_none() && is_comment_line(line, Comments::Any) {
            continue;
        }
        let part = line_content(line, &mut flow);
        if !part.is_empty() {
            parts.push(part);
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Returns the value a line of a block opens, past its `- ` markers and its
/// key and colon. A comment line opens none.
pub fn line_value(line: &str) -> Cow<'_, str> {
    let stripped = text::strip(line);
    if stripped.starts_with('#') {
        return Cow::Borrowed("");
    }
    Cow::Borrowed(line_parts(stripped).1)
}

/// Returns the key's offset and the value of a stripped line. In `- k: |2`
/// the scalar's indentation is relative to the key, in `- |2` to the dash.
pub(super) fn line_parts(line: &str) -> (usize, &str) {
    let unmarked = patterns::ITEM_MARKERS
        .match_start(line)
        .map_or(line, |items| &line[items.end()..]);
    match patterns::KEY_PREFIX.match_start(unmarked) {
        Some(key) => (line.len() - unmarked.len(), &unmarked[key.end()..]),
        None => (0, unmarked),
    }
}

/// Tests a field's key line and body against the selected empty spellings.
///
/// Comments and node properties alone leave a field empty. Tags on explicit
/// values distinguish authored text such as `!!str null` from a reset.
/// A block scalar with an empty body is blank. Indented hashes in that body
/// are content, while comments at column zero are outside the scalar.
///
/// # Panics
///
/// Panics if `indicator` has no colon.
pub fn is_valueless(indicator: &str, body: &str, nulls: Nulls) -> bool {
    let properties = properties(indicator);
    let value = uncommented(after_colon(indicator), None);
    let value = without_properties(value);
    if patterns::BARE_BLOCK_HEADER.fullmatch(value).is_some() {
        return body
            .split('\n')
            .filter(|line| !line.starts_with('#'))
            .all(|line| text::strip(line).is_empty());
    }
    if properties.contains('!') && !Nulls::Blank.spellings().contains(&value) {
        return false;
    }
    // Every reset spelling fits on one line. Two nonempty parts fold with
    // a space between them, so even `null` over `null` is authored text.
    let mut parts = iter::once(value)
        .chain(body.split('\n').map(|line| uncommented(line, None)))
        .filter(|part| !part.is_empty());
    let first = parts.next().unwrap_or_default();
    nulls.spellings().contains(&first) && parts.next().is_none()
}

/// Classifies the line as the composer sees it, keeping the original for writes.
pub(super) fn is_comment_line(line: &str, comments: Comments) -> bool {
    let line = text::lstrip_chars(line, BYTE_ORDER_MARK);
    match comments {
        Comments::Any => text::lstrip(line).starts_with('#'),
        Comments::Unindented => line.starts_with('#'),
    }
}

/// Returns the comment lines of a field's body, each with a newline after
/// it, in their order.
///
/// The body splits at newlines alone, so a line separator of Unicode inside
/// a comment is the comment's text.
pub fn comment_lines(body: &str, comments: Comments) -> String {
    let lines = body
        .split('\n')
        .filter(|line| is_comment_line(line, comments));
    lines.map(|line| format!("{line}\n")).collect()
}

/// Returns the comments of a plain scalar. Quotes anywhere in it are text,
/// even after a dash or at the start of a continuation line.
pub(super) fn plain_comments(indicator: &str, body: &str) -> (String, String) {
    let comment = |line: &str| {
        line.match_indices('#')
            .find_map(|(at, _)| (at == 0 || line[..at].ends_with([' ', '\t'])).then_some(at))
    };
    let value = after_colon(indicator);
    let tail = comment(value).map_or_else(String::new, |at| format!(" {}", &value[at..]));
    let mut comments = String::new();
    for line in body.split('\n') {
        let content = text::lstrip_chars(line, BYTE_ORDER_MARK);
        if let Some(at) = comment(content) {
            // An inline comment becomes a standalone one at the same indent.
            let indent = line.len() - text::lstrip_chars(content, " \t").len();
            comments.push_str(&line[..indent]);
            comments.push_str(&content[at..]);
            comments.push('\n');
        }
    }
    (tail, comments)
}

/// Returns the comment at the end of the key line `indicator` and the
/// comments of its `body`, including those after a continued value.
///
/// The comment keeps the space before it, so it follows a value written in
/// its place, and the lines keep their indentation and newlines. A `#`
/// inside a quoted value is text, so the comment starts past the closing
/// quote.
///
/// # Panics
///
/// Panics if `indicator` has no colon.
pub fn field_comments(indicator: &str, body: &str) -> (String, String) {
    let value = after_colon(indicator);
    let body_has_hash = body.contains('#');
    if !value.contains('#') && !body_has_hash {
        return (String::new(), String::new());
    }
    // The quote that opens the value is read past its anchors and tags.
    let stripped = without_properties(text::lstrip(value));
    let (mut flow, end) = scan_flow(stripped, FlowDepth::default());
    let tail = if end == stripped.len() {
        String::new()
    } else {
        format!(" {}", &stripped[end..])
    };
    let mut comments = String::new();
    if !body_has_hash {
        return (tail, comments);
    }
    let mut block = BlockScalar::open(stripped, 0);
    let mut bare = text::strip(&stripped[..end]).is_empty();
    for line in body.split('\n') {
        let content = line.strip_suffix('\r').unwrap_or(line);
        let indent = indentation(content);
        if indent == content.len() {
            continue;
        }
        // An indented hash belongs to a block scalar only at body depth.
        if block.as_mut().is_some_and(|block| block.continues(indent)) {
            continue;
        }
        block = None;
        if flow.quote.is_none() && is_comment_line(line, Comments::Any) {
            comments.push_str(line);
            comments.push('\n');
            continue;
        }
        if bare {
            block = BlockScalar::open(line, 0);
            bare = false;
        }
        let (next, end) = scan_flow(content, flow);
        if end < content.len() {
            // An inline comment becomes a standalone one at the same indent.
            comments.push_str(&line[..indent]);
            comments.push_str(&line[end..]);
            comments.push('\n');
        }
        flow = next;
    }
    (tail, comments)
}

/// Returns the zero-based line before which new fields are inserted.
///
/// This is normally the closing fence. A document end marker (`...`, with
/// an optional comment) and the comment lines below it stay outside every
/// field.
///
/// # Panics
///
/// Panics where `lines` is empty: a text split at its newlines is one line
/// at least.
pub fn end_line(lines: &[&str]) -> usize {
    end_line_by(lines.len(), |index| lines[index])
}

/// Finds the closing fence or document end in split lines or an indexed block.
pub(super) fn end_line_by<'a>(count: usize, line: impl Fn(usize) -> &'a str) -> usize {
    let end = count
        .checked_sub(1)
        .expect("a text split at its newlines should be one line at least");
    let unmarked = |index| text::lstrip_chars(line(index), BYTE_ORDER_MARK);
    let marker = (1..end).rev().find(|&index| {
        patterns::COMMENT_LINE
            .match_start(unmarked(index))
            .is_none()
    });
    if let Some(index) = marker
        && patterns::DOCUMENT_END
            .fullmatch(text::rstrip_chars(unmarked(index), "\r"))
            .is_some()
    {
        return index;
    }
    end
}

/// Returns the key `line` opens under the line grammar, without its quotes,
/// or `None` where it opens none.
pub fn key_of(line: &str) -> Option<&str> {
    let matched = patterns::KEY_LINE.match_start(line)?;
    (1..=3).find_map(|group| matched.get(group))
}

/// Returns the byte offset of the first unescaped closing quote, if any.
///
/// A doubled `''` inside a single-quoted scalar, and a character after a
/// backslash inside a double-quoted one, are text and close nothing. The
/// character at `start` opens the scalar, and `None` is also the answer
/// where `start` is the end of `value`.
///
/// # Panics
///
/// Panics if `start` is beyond the end of `value` or inside a UTF-8 character.
pub fn closing_quote(value: &str, start: usize) -> Option<usize> {
    let mut chars = value[start..].chars();
    let quote = chars.next()?;
    quote_ends(chars.as_str(), quote)
        .next()
        .map(|end| start + end)
}

/// Returns the closing quote's byte offset in a flow collection, if any.
///
/// A closing quote must precede a blank, `,`, `]`, `}`, `:` or the end of
/// the text. The apostrophe in `'Bob's #1 hit'` is literal, so the `#`
/// remains part of the scalar.
///
/// # Panics
///
/// Panics if `start` is beyond the end of `value` or inside a UTF-8 character.
pub fn flow_close(value: &str, start: usize) -> Option<usize> {
    let mut chars = value[start..].chars();
    let quote = chars.next()?;
    flow_end(chars.as_str(), quote).map(|end| start + end)
}

fn flow_end(body: &str, quote: char) -> Option<usize> {
    quote_ends(body, quote).find(|&end| {
        body[end..]
            .chars()
            .next()
            .is_none_or(|after| matches!(after, ' ' | '\t' | ',' | ']' | '}' | ':'))
    })
}

/// Returns the byte offset of the last quote that can end a scalar on this line.
///
/// Only blanks and an optional comment may follow the quote. Thus the
/// last quote in `'Bob's Page'` closes the scalar. Escapes and doubled
/// quotes work as in [`closing_quote`]. Empty input returns `None`.
pub fn quote_close(value: &str) -> Option<usize> {
    let mut chars = value.chars();
    let quote = chars.next()?;
    scalar_end(chars.as_str(), quote)
}

/// Returns the offset after the closing quote on a continuation line.
pub(super) fn scalar_end(body: &str, quote: char) -> Option<usize> {
    quote_ends(body, quote)
        .filter(|&end| patterns::QUOTE_TAIL.fullmatch(&body[end..]).is_some())
        .last()
}

/// Yields byte offsets just past unescaped quotes in text after an opener.
/// The opening and closing quotes have equal width, so each offset also
/// points to the start of that quote when measured from the opening quote.
fn quote_ends(body: &str, quote: char) -> impl Iterator<Item = usize> {
    let mut chars = body.char_indices().peekable();
    iter::from_fn(move || {
        while let Some((index, c)) = chars.next() {
            if quote == '"' && c == '\\' {
                chars.next();
                continue;
            }
            if c != quote {
                continue;
            }
            if c == '\'' && chars.next_if(|&(_, next)| next == '\'').is_some() {
                continue;
            }
            return Some(index + c.len_utf8());
        }
        None
    })
}

/// Returns the text after the first colon of a key line.
///
/// # Panics
///
/// Panics where `line` holds no colon.
pub(super) fn after_colon(line: &str) -> &str {
    line.split_once(':')
        .expect("a key line should hold the colon after its key")
        .1
}

/// Skips a leading run of tags and anchors, including their trailing spaces.
pub(super) fn without_properties(text: &str) -> &str {
    patterns::PROPERTIES_THEN_SPACE_OR_END
        .match_start(text)
        .map_or(text, |properties| &text[properties.end()..])
}

/// A quote can open a value at the start of a line or after flow punctuation.
fn opens_value(prev: Option<char>) -> bool {
    prev.is_none_or(|prev| VALUE_STARTS.contains(prev))
}

/// Returns whether the character at `index` of `text` opens it or follows
/// white space, as a `#` that opens a comment does.
fn follows_space(text: &str, index: usize) -> bool {
    index == 0 || text[..index].chars().next_back().is_some_and(is_space)
}

/// Returns whether `c` is white space, as `str.isspace` reads a character.
fn is_space(c: char) -> bool {
    unicode::WHITESPACE.contains(c)
}
