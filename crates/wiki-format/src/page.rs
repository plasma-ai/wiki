//! A page's frontmatter block and the content below it.

use std::borrow::Cow;

use wiki_pytext::text;

use crate::frontmatter;
use crate::frontmatter::Frontmatter;
use crate::markdown;

/// Default text for a description that the author has yet to supply.
pub const PLACEHOLDER: &str = "...";

/// Returns whether a field or section contains authored text.
/// Callers decide which whitespace is significant before this check.
pub fn is_authored(text: &str) -> bool {
    !text.is_empty() && text != PLACEHOLDER
}

/// Borrows the frontmatter block, its line count and the body of a page.
///
/// Returns `(None, text)` when no closing frontmatter fence is present,
/// matching [`crate::extract_frontmatter`].
pub fn split_page(text: &str) -> (Option<(&str, usize)>, &str) {
    let Some((lines, end)) = frontmatter::block_size(text.split('\n')) else {
        return (None, text);
    };
    let (block, rest) = text.split_at(end);
    (
        Some((block, lines)),
        rest.strip_prefix('\n').unwrap_or_default(),
    )
}

/// Reads a page as an optional frontmatter block and the content below it.
///
/// The block is the one [`crate::extract_frontmatter`] finds, and the
/// content is every line after it. A page with no block is all content.
pub fn parse_page(text: &str) -> (Option<Frontmatter>, &str) {
    let (frontmatter, body) = split_page(text);
    (frontmatter.map(|(block, _)| Frontmatter::new(block)), body)
}

/// Replaces the entire line found by [`crate::find_heading`] with `# <name>`.
///
/// Returns the original content if the heading is absent or already matches.
pub fn replace_heading<'c>(content: &'c str, name: &str) -> Cow<'c, str> {
    const PREFIX: &str = "# ";

    let Some((_, line)) = markdown::heading_line(content) else {
        return Cow::Borrowed(content);
    };
    if line.strip_prefix(PREFIX) == Some(name) {
        return Cow::Borrowed(content);
    }
    let range = content
        .substr_range(line)
        .expect("the heading is a line of the page");
    let mut out = String::with_capacity(content.len() - line.len() + PREFIX.len() + name.len());
    out.push_str(&content[..range.start]);
    out.push_str(PREFIX);
    out.push_str(name);
    out.push_str(&content[range.end..]);
    Cow::Owned(out)
}

/// Writes the frontmatter block, a line break and the content.
///
/// This reverses [`parse_page`] when the block has a trailing line break.
pub fn render_page(frontmatter: &Frontmatter, content: &str) -> String {
    format!("{}\n{content}", frontmatter.as_str())
}

/// Counts words below the frontmatter, including headings and index rows.
pub fn body_words(text: &str) -> usize {
    let (_, body) = split_page(text);
    text::split(body).count()
}
