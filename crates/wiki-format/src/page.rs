//! A page: its frontmatter block and the content below it.

use std::borrow::Cow;

use wiki_pytext::text;

use crate::frontmatter::Frontmatter;
use crate::markdown;

/// Splits the text of a page into its borrowed frontmatter slice (with its
/// line count) and its body slice without allocating a line vector or cloning
/// the block.
///
/// Returns `(None, text)` when no closing frontmatter fence is present,
/// matching [`crate::extract_frontmatter`].
pub fn split_page(text: &str) -> (Option<(&str, usize)>, &str) {
    let Some(first_end) = text.find('\n') else {
        return (None, text);
    };
    if text::strip(text::lstrip_chars(&text[..first_end], "\u{feff}")) != "---" {
        return (None, text);
    }
    let mut pos = first_end + 1;
    let mut line_count = 1_usize;
    loop {
        line_count += 1;
        let rest = &text[pos..];
        let (line, line_end, has_next) = match rest.find('\n') {
            Some(offset) => (&rest[..offset], pos + offset, true),
            None => (rest, text.len(), false),
        };
        if text::rstrip(line) == "---" {
            let block = &text[..line_end];
            let body = if has_next { &text[line_end + 1..] } else { "" };
            return (Some((block, line_count)), body);
        }
        if !has_next {
            return (None, text);
        }
        pos = line_end + 1;
    }
}

/// Reads the text of a page as its frontmatter block and its content.
///
/// The block is the one [`crate::extract_frontmatter`] finds, and the
/// content is every line after it. A page with no block is all content.
pub fn parse_page(text: &str) -> (Option<Frontmatter>, &str) {
    let (frontmatter, body) = split_page(text);
    (
        frontmatter.map(|(block, _)| Frontmatter::new(block.to_owned())),
        body,
    )
}

/// Writes `# <name>` in place of the line of the heading
/// [`markdown::find_heading`] finds in `content`, a heading outside the fenced
/// code blocks; content with no heading is returned as it is.
pub fn replace_heading<'c>(content: &'c str, name: &str) -> Cow<'c, str> {
    let Some(heading) = markdown::find_heading(content) else {
        return Cow::Borrowed(content);
    };
    let mut line_start = 0_usize;
    for _ in 0..heading.line {
        let Some(offset) = content[line_start..].find('\n') else {
            return Cow::Borrowed(content);
        };
        line_start += offset + 1;
    }
    let line_end = content[line_start..]
        .find('\n')
        .map_or(content.len(), |offset| line_start + offset);
    if content[line_start..line_end].strip_prefix("# ") == Some(name) {
        return Cow::Borrowed(content);
    }
    let mut out = String::with_capacity(content.len() - (line_end - line_start) + 2 + name.len());
    out.push_str(&content[..line_start]);
    out.push_str("# ");
    out.push_str(name);
    out.push_str(&content[line_end..]);
    Cow::Owned(out)
}

/// Writes the text of a page: the block, a line break, and the content.
///
/// It undoes [`parse_page`]: a page whose block is followed by a line break
/// is written as it was read.
pub fn render_page(frontmatter: &Frontmatter, content: &str) -> String {
    format!("{}\n{content}", frontmatter.as_str())
}

/// Counts the words of the body of a page or an index: everything below the
/// frontmatter block, its heading and an index's rows among them.
pub fn body_words(text: &str) -> usize {
    let (_, body) = split_page(text);
    text::split(body).count()
}
