//! A page: its frontmatter block and the content below it.

use std::borrow::Cow;

use wiki_pytext::text;

use crate::frontmatter;
use crate::frontmatter::Frontmatter;
use crate::markdown;

/// Reads the text of a page as its frontmatter block and its content.
///
/// The block is the one [`frontmatter::extract_frontmatter`] finds, and the
/// content is every line after it. A page with no block is all content.
pub fn parse_page(text: &str) -> (Option<Frontmatter>, &str) {
    let lines: Vec<&str> = text.split('\n').collect();
    let Some((frontmatter, line_number)) = frontmatter::extract_frontmatter(&lines) else {
        return (None, text);
    };
    // The content is the text after the line break that ends the block, and
    // nothing where the block ends the text.
    let content = text.splitn(line_number + 1, '\n').nth(line_number);
    (Some(frontmatter), content.unwrap_or_default())
}

/// Writes `# <name>` in place of the line of the heading
/// [`markdown::find_heading`] finds in `content`, a heading outside the fenced
/// code blocks; content with no heading is returned as it is.
pub fn replace_heading<'c>(content: &'c str, name: &str) -> Cow<'c, str> {
    let Some(heading) = markdown::find_heading(content) else {
        return Cow::Borrowed(content);
    };
    let replaced = format!("# {name}");
    let mut lines: Vec<&str> = content.split('\n').collect();
    lines[heading.line] = &replaced;
    Cow::Owned(lines.join("\n"))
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
    let (_, body) = parse_page(text);
    text::split(body).count()
}
