//! The line grammar of a frontmatter block: how a line reads by its shape
//! alone, with no strict reader.
//!
//! v1 reads a block through this grammar where its parser rejects the block,
//! and reads a field's value, its comments and its quotes through it wherever
//! it edits the field. Each function ports one of v1's under its name, less
//! the underscores it opens with, and takes v1's steps in v1's order. A
//! position is a byte offset on a character boundary.

use std::borrow::Cow;
use std::iter;

use wiki_pytext::re::Pattern;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::patterns;

/// The characters after which a quote opens a quoted scalar: where a value
/// starts in flow text.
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

/// Where a walk of flow text stands at the end of a line: how deep its flow
/// collections nest, and the quote whose scalar the line leaves open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FlowDepth {
    /// How many flow collections are open.
    pub depth: usize,
    /// The quote of a quoted scalar that is open, which the next line
    /// continues.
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

/// The spellings in which a field's value reads as no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nulls {
    /// Nothing, and the empty text in either quote: a field a writer fills.
    Blank,
    /// Nothing, and the word `null`: a field that resets its value.
    Null,
}

impl Nulls {
    /// Returns the spellings.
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
/// Lines that hold more than white space join with a space, each stripped,
/// and a run of the others breaks a paragraph, which a newline marks.
pub fn fold_lines(text: &str) -> String {
    let mut paragraphs = Vec::new();
    let mut current = Vec::new();
    for line in text.split('\n') {
        let stripped = text::strip(line);
        if !stripped.is_empty() {
            current.push(stripped);
        } else if !current.is_empty() {
            paragraphs.push(current.join(" "));
            current.clear();
        }
    }
    if !current.is_empty() {
        paragraphs.push(current.join(" "));
    }
    paragraphs.join("\n")
}

/// Returns `text` stripped, without the comment that opens it or follows
/// white space in it.
///
/// A `#` inside a quoted scalar, one that opens where a value starts, closed
/// or not, is text, and a quote inside a plain value (`rock 'n roll`) opens
/// nothing. `quote` is the quote of a scalar a line above left open: the
/// text up to its close is the scalar's, a `#` included.
pub fn uncommented(text: &str, quote: Option<Quote>) -> &str {
    let (_, end) = scan_flow(text, FlowDepth { depth: 0, quote });
    text::strip(&text[..end])
}

/// Returns the anchors and tags that open the value of a key line, each
/// followed by one space, or nothing where none does.
///
/// # Panics
///
/// Panics where `indicator` holds no colon: a key line holds the one after
/// its key.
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

/// Returns how deep the flow collections nest after `text`, and the quote it
/// leaves open, from where the line above left them.
///
/// `[` and `{` open a level and `]` and `}` close one. A quoted scalar, one
/// that opens where a value starts (the start of the line, or after `[`,
/// `{`, `,`, `:`, `-` or `?`) or the one `from` leaves open, is text up to
/// its closing quote, and a `#` after white space ends the line as a
/// comment.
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
        let Some(close) = flow_close(&format!("{}{text}", quote.as_char()), 0) else {
            return (from, text.len());
        };
        // The quote put before the text is one byte, so where it closes the
        // joined text is where `text` goes on after the close.
        index = close;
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

/// Joins the lines of a collection field into one text: the value on its
/// key line, then the lines below it, or `None` where nothing is left.
///
/// Comment lines and the comments after text are left out, though a `#`
/// inside a quoted item is text, the quote carried across the lines it
/// wraps over, and so are the anchors and tags before the collection. The
/// rest joins with single spaces, so the search index reads every item
/// wherever the lines of the collection break.
///
/// # Panics
///
/// Panics where the first line of `text` holds no colon: a key line holds
/// the one after its key.
pub fn collection_text(text: &str) -> Option<String> {
    let (key_line, body) = text.split_once('\n').unwrap_or((text, ""));
    let value = removed(
        &patterns::PROPERTIES_THEN_SPACE_OR_END,
        Cow::Borrowed(text::strip(after_colon(key_line))),
    );
    let mut kept = Vec::new();
    let mut quote = None;
    for line in iter::once(&*value).chain(body.split('\n')) {
        if quote.is_none() && is_comment_line(line, Comments::Any) {
            continue;
        }
        kept.push(uncommented(line, quote));
        quote = flow_depth(line, FlowDepth { depth: 0, quote }).quote;
    }
    let kept: Vec<&str> = kept.into_iter().filter(|line| !line.is_empty()).collect();
    (!kept.is_empty()).then(|| kept.join(" "))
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

/// Returns whether the key line `indicator` of a field and its `body` hold
/// no value.
///
/// A comment is no value: `null # why` resets as `null` does, `| # note` is
/// an empty block scalar as `|` is, and a body of comment lines is no body.
/// Neither is an anchor or a tag over nothing (`&c` alone anchors a null,
/// `!!str` alone tags an empty text), while a tag over a spelled value makes
/// it text (`!!str null` is the word). The field holds no value where what
/// is left, on the key line or continued in the body, is one of the
/// spellings of `nulls`, or where a block scalar's header has no body: its
/// indented lines are content, comments among them, and a comment at column
/// 0 ends it.
///
/// # Panics
///
/// Panics where `indicator` holds no colon: a key line holds the one after
/// its key.
pub fn is_valueless(indicator: &str, body: &str, nulls: Nulls) -> bool {
    let properties = properties(indicator);
    let value = uncommented(after_colon(indicator), None);
    let value = removed(
        &patterns::PROPERTIES_THEN_SPACE_OR_END,
        Cow::Borrowed(value),
    );
    if patterns::BARE_BLOCK_HEADER.fullmatch(&value).is_some() {
        let content: String = body
            .split('\n')
            .filter(|line| !line.starts_with('#'))
            .collect();
        return text::strip(&content).is_empty();
    }
    if properties.contains('!') && !matches!(&*value, "" | "''" | "\"\"") {
        return false;
    }
    // The key line's text and the body fold into one plain scalar, so `null`
    // over `null` is the text "null null", not the null.
    let content: Vec<&str> = body
        .split('\n')
        .map(|line| uncommented(line, None))
        .collect();
    let content = content.join(" ");
    let folded: Vec<&str> = [&*value, text::strip(&content)]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    nulls.spellings().contains(&folded.join(" ").as_str())
}

/// Classifies the line as the composer sees it, keeping the original for writes.
pub(super) fn is_comment_line(line: &str, comments: Comments) -> bool {
    let line = text::lstrip_chars(line, "\u{feff}");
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
        let content = text::lstrip_chars(line, "\u{feff}");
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
/// Panics where `indicator` holds no colon: a key line holds the one after
/// its key.
pub fn field_comments(indicator: &str, body: &str) -> (String, String) {
    let value = after_colon(indicator);
    let body_has_hash = body.contains('#');
    if !value.contains('#') && !body_has_hash {
        return (String::new(), String::new());
    }
    // The quote that opens the value is read past its anchors and tags.
    let stripped = removed(
        &patterns::PROPERTIES_THEN_SPACE_OR_END,
        Cow::Borrowed(text::lstrip(value)),
    );
    let (mut flow, end) = scan_flow(&stripped, FlowDepth::default());
    let tail = if end == stripped.len() {
        String::new()
    } else {
        format!(" {}", &stripped[end..])
    };
    let mut comments = String::new();
    if !body_has_hash {
        return (tail, comments);
    }
    let mut block = BlockScalar::open(&stripped, 0);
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

/// Returns the line of a block, split at its newlines, before which fields
/// are added: its closing fence, or the end of a document above it.
///
/// A `...` that ends the document, with a comment after it or none, and the
/// comment lines below it stay the last lines of the block, outside every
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
    // The walk stops at the first line, so a block of one line starts there.
    let mut index = end.saturating_sub(1);
    let unmarked = |index| text::lstrip_chars(line(index), "\u{feff}");
    while index > 0
        && patterns::COMMENT_LINE
            .match_start(unmarked(index))
            .is_some()
    {
        index -= 1;
    }
    let marker = text::rstrip_chars(unmarked(index), "\r");
    if index > 0 && patterns::DOCUMENT_END.fullmatch(marker).is_some() {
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

/// Returns where the quote closes that closes the quoted scalar opening at
/// `start` of `value`, or `None` where none does.
///
/// A doubled `''` inside a single-quoted scalar, and a character after a
/// backslash inside a double-quoted one, are text and close nothing. The
/// character at `start` opens the scalar, and `None` is also the answer
/// where `start` is the end of `value`.
///
/// # Panics
///
/// Panics where `start` is past the end of `value` or inside a character: a
/// position is a byte offset on a character boundary.
pub fn closing_quote(value: &str, start: usize) -> Option<usize> {
    let quote_char = value[start..].chars().next()?;
    let mut index = start + quote_char.len_utf8();
    while let Some(char) = value[index..].chars().next() {
        if quote_char == '"' && char == '\\' {
            index += 1 + escaped_len(value, index);
            continue;
        }
        if char == quote_char {
            if quote_char == '\'' && value[index + 1..].starts_with('\'') {
                index += 2;
                continue;
            }
            return Some(index);
        }
        index += char.len_utf8();
    }
    None
}

/// Returns where the quoted scalar that opens at `start` of flow text
/// `value` closes, or `None` where it does not.
///
/// Inside a flow collection a quote closes the scalar only where the end of
/// the text, a blank, `,`, `]`, `}` or `:` follows it. A quote that more
/// text follows (the apostrophe of `'Bob's #1 hit'`) is text, so the `#`
/// after it opens no comment.
///
/// # Panics
///
/// Panics where `start` is past the end of `value` or inside a character: a
/// position is a byte offset on a character boundary.
pub fn flow_close(value: &str, start: usize) -> Option<usize> {
    let mut index = start;
    loop {
        let close = closing_quote(value, index)?;
        let after = value[close..].chars().nth(1);
        if after.is_none_or(|after| matches!(after, ' ' | '\t' | ',' | ']' | '}' | ':')) {
            return Some(close);
        }
        index = close;
    }
}

/// Returns where the quote closes that closes the scalar opening `value`, or
/// `None` where none does.
///
/// A quote closes the scalar only where blanks alone, or blanks and a
/// comment, follow it on the line: no reading closes a quoted scalar inside
/// its text, so the apostrophe of `'Bob's Page'` is text and the last quote
/// closes it. A doubled `''` and a backslash's escape are text, as in
/// [`closing_quote`]. An empty `value` opens no scalar, and none closes.
pub fn quote_close(value: &str) -> Option<usize> {
    let quote_char = value.chars().next()?;
    let mut index = quote_char.len_utf8();
    let mut close = None;
    while let Some(char) = value[index..].chars().next() {
        if quote_char == '"' && char == '\\' {
            index += 1 + escaped_len(value, index);
            continue;
        }
        if char == quote_char {
            if quote_char == '\'' && value[index + 1..].starts_with('\'') {
                index += 2;
                continue;
            }
            let after = &value[index + char.len_utf8()..];
            if patterns::QUOTE_TAIL.fullmatch(after).is_some() {
                close = Some(index);
            }
        }
        index += char.len_utf8();
    }
    close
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

/// Returns `text` without the matches of `pattern`, as `re.sub` with an
/// empty replacement gives it: as it is where nothing matches.
fn removed<'a>(pattern: &Pattern, text: Cow<'a, str>) -> Cow<'a, str> {
    match pattern.sub_with(&text, |_| "") {
        Cow::Borrowed(_) => text,
        Cow::Owned(rest) => Cow::Owned(rest),
    }
}

/// Returns whether a quote opens a quoted scalar after `prev`, the last
/// character of a line that is not white space, or none where a value
/// starts.
fn opens_value(prev: Option<char>) -> bool {
    prev.is_none_or(|prev| VALUE_STARTS.contains(prev))
}

/// Returns whether the character at `index` of `text` opens it or follows
/// white space, as a `#` that opens a comment does.
fn follows_space(text: &str, index: usize) -> bool {
    index == 0 || text[..index].chars().next_back().is_some_and(is_space)
}

/// Returns how many bytes the character after the backslash at `index` of
/// `value` spans, or none at the end of `value`.
fn escaped_len(value: &str, index: usize) -> usize {
    value[index + 1..].chars().next().map_or(0, char::len_utf8)
}

/// Returns whether `c` is white space, as `str.isspace` reads a character.
fn is_space(c: char) -> bool {
    unicode::WHITESPACE.contains(c)
}
