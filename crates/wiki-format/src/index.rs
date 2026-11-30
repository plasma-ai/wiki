//! An index: its link rows, and the content its author wrote below them.
//!
//! An index is a frontmatter block, a heading, a run of link rows and the
//! delimiter, `***`, below which its author writes. A formatter may damage the
//! rows: it escapes their brackets and underscores with backslashes, and it
//! may rewrite the delimiter as a thematic break. The readers here take a
//! damaged index back as the index it was.

use std::borrow::Cow;

use wiki_pytext::text;

use crate::frontmatter::Frontmatter;
use crate::frontmatter::extract_frontmatter;
use crate::patterns;

/// One link row of an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// What the link points at.
    pub target: String,
    /// What the link shows.
    pub label: String,
    /// The description after the link, with a line break before each line
    /// that continues it; empty for none.
    pub desc: String,
}

/// What an index holds, as [`parse_index`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    /// The frontmatter block, or `None` where the index has none.
    pub frontmatter: Option<Frontmatter>,
    /// The link rows, in their order.
    pub links: Vec<Link>,
    /// The content below the delimiter, with any prose found above the first
    /// row before it, and with no line break at either end.
    pub user_content: String,
}

/// Reads one link row of an index, and a row a formatter escaped.
///
/// The line, stripped, is read as it is first, since a name may hold a real
/// backslash. Where that reads no row and the line opens with the shape a
/// formatter's escapes leave (`\[\[` or `\[[`), it is read again with each
/// escaped bracket and underscore undone, so an escaped row reads as the row
/// it was. A continuation of a description escapes inside its brackets
/// (`[\[`) and is read as no row. [`match_exact_link_row`] reads no escaped
/// row.
pub fn match_link_row(line: &str) -> Option<Link> {
    let stripped = text::strip(line);
    if let Some(link) = link_row(stripped) {
        return Some(link);
    }
    if !stripped.starts_with("\\[") {
        return None;
    }
    // An escape is a backslash and the one character it escapes, which stays.
    let candidate = patterns::FORMATTER_ESCAPE.sub_with(stripped, |escape| &escape.as_str()[1..]);
    link_row(&candidate)
}

/// Reads one link row of an index, stripped, as it is: a row a formatter
/// escaped is no row. [`match_link_row`] also reads an escaped one.
pub fn match_exact_link_row(line: &str) -> Option<Link> {
    link_row(text::strip(line))
}

/// Reads the text of an index.
///
/// The frontmatter block is the one [`extract_frontmatter`] finds. The rows
/// are the lines between it and the first line that is `delimiter`, with any
/// white space after it; a line that is no row continues the description of
/// the row above it, and blank lines inside a description are kept only where
/// a continuation follows them. The user content is everything after the
/// delimiter. Prose above the first row is neither a row nor a continuation:
/// it joins the user content, before it, without the first heading of the
/// first level and a blank line beside that heading.
///
/// An index with no delimiter, which a formatter may leave by rewriting it,
/// keeps its rows. Past the block, the blank lines that open the body, a
/// heading of the first level after them and the blank lines after that
/// heading, [`reclaim_link_run`] takes the run of rows that opens the body,
/// and the rest is the user content. Either way the user content has no line
/// break at either end.
pub fn parse_index(text: &str, delimiter: &str) -> Index {
    let lines: Vec<&str> = text.split('\n').collect();
    let (frontmatter, line_number) = match extract_frontmatter(&lines) {
        Some((frontmatter, line_number)) => (Some(frontmatter), line_number),
        None => (None, 0),
    };
    let marker = (line_number..lines.len()).find(|&i| text::rstrip(lines[i]) == delimiter);
    let Some(marker) = marker else {
        // No delimiter: the run of rows that opens the body is the link
        // block, and the rest is the user content.
        let mut body = skip_blank(&lines[line_number..]);
        if let Some(first) = body.first()
            && patterns::H1_LINE.match_start(first).is_some()
        {
            body = &body[1..];
        }
        let (links, body) = reclaim_link_run(skip_blank(body));
        return Index {
            frontmatter,
            links,
            user_content: text::strip_chars(&body.join("\n"), "\n").to_owned(),
        };
    };
    let mut user_content = text::strip_chars(&lines[marker + 1..].join("\n"), "\n").to_owned();
    // Read the rows, each with the lines that continue its description, and
    // hold the prose above the first row.
    let mut links = Vec::new();
    let mut current_link: Option<Link> = None;
    let mut preamble = Vec::new();
    let mut pending_blanks = 0;
    for &line in &lines[line_number..marker] {
        if let Some(link) = match_link_row(line) {
            links.extend(current_link.replace(link));
            pending_blanks = 0;
        } else if let Some(current) = &mut current_link {
            if text::strip(line).is_empty() {
                pending_blanks += 1;
                continue;
            }
            current.desc.push_str(&"\n".repeat(pending_blanks + 1));
            current.desc.push_str(text::rstrip(line));
            pending_blanks = 0;
        } else {
            preamble.push(line);
        }
    }
    links.extend(current_link);
    // Drop the first heading of the first level and a blank line beside it,
    // then the blank lines at either end of the prose, and put what is left
    // before the user content.
    if let Some(i) = preamble
        .iter()
        .position(|line| patterns::H1_LINE.match_start(line).is_some())
    {
        preamble.remove(i);
        if (i < preamble.len()) && text::strip(preamble[i]).is_empty() {
            preamble.remove(i);
        } else if (i > 0) && text::strip(preamble[i - 1]).is_empty() {
            preamble.remove(i - 1);
        }
    }
    let start = preamble
        .iter()
        .position(|line| !text::strip(line).is_empty())
        .unwrap_or(preamble.len());
    let end = preamble
        .iter()
        .rposition(|line| !text::strip(line).is_empty())
        .map_or(start, |last| last + 1);
    if start < end {
        let kept = preamble[start..end].join("\n");
        user_content = if user_content.is_empty() {
            kept
        } else {
            format!("{kept}\n\n{user_content}")
        };
    }
    Index {
        frontmatter,
        links,
        user_content,
    }
}

/// Takes the run of rows that opens the body of an index with no delimiter.
///
/// A formatter that rewrites the delimiter as a thematic break, or escapes
/// the rows, leaves an index whose rows a reader would take for user content.
/// Where `body`, the lines below the block and the heading, opens with rows,
/// escaped or not, the run of them is the link block: each row with the lines
/// directly below it, which continue its description, and the blank lines
/// between rows. A thematic break after a row ends the run and is dropped,
/// as the delimiter it stands for. The first other line ends the run, so a
/// body that opens with prose gives no row. Returns the rows and the lines
/// after the run, less the blank lines that open them.
pub fn reclaim_link_run<'s, 't>(body: &'s [&'t str]) -> (Vec<Link>, &'s [&'t str]) {
    let mut links = Vec::new();
    let mut current_link: Option<Link> = None;
    let mut consumed = 0;
    let mut pending_blanks = 0;
    for (i, &line) in body.iter().enumerate() {
        let stripped = text::strip(line);
        if stripped.is_empty() {
            pending_blanks += 1;
            continue;
        }
        if let Some(link) = match_link_row(line) {
            links.extend(current_link.replace(link));
            pending_blanks = 0;
            consumed = i + 1;
            continue;
        }
        let Some(current) = &mut current_link else {
            break;
        };
        if patterns::THEMATIC_BREAK.fullmatch(stripped).is_some() {
            consumed = i + 1;
            break;
        }
        if pending_blanks > 0 {
            break;
        }
        current.desc.push('\n');
        current.desc.push_str(text::rstrip(line));
        consumed = i + 1;
    }
    links.extend(current_link);
    (links, skip_blank(&body[consumed..]))
}

/// Writes the text of an index.
///
/// The text is the block, a blank line, `heading` as the heading of the
/// first level, a blank line, each row with a blank line after it, and
/// `delimiter`. Where there is user content, a blank line and the content
/// follow the delimiter. The text ends with one line break.
pub fn render_index(
    heading: &str,
    frontmatter: &Frontmatter,
    links: &[Link],
    user_content: &str,
    delimiter: &str,
) -> String {
    let mut parts = vec![
        Cow::Borrowed(frontmatter.as_str()),
        Cow::Borrowed(""),
        Cow::Owned(format!("# {heading}")),
        Cow::Borrowed(""),
    ];
    for link in links {
        parts.push(Cow::Owned(format_link(
            &link.target,
            &link.label,
            &link.desc,
        )));
        parts.push(Cow::Borrowed(""));
    }
    parts.push(Cow::Borrowed(delimiter));
    if !user_content.is_empty() {
        parts.push(Cow::Borrowed(""));
        parts.push(Cow::Borrowed(user_content));
    }
    parts.push(Cow::Borrowed(""));
    parts.join("\n")
}

/// Formats one link row of an index.
///
/// The row of a parent link, whose label is `..`, has no description. Every
/// other row has one, which is `...` when `description` is empty. A
/// description that opens with a line break keeps the break: a formatter wraps
/// a row too long to hold its description after `]]:`, and the row is then
/// written back as it was read.
pub fn format_link(target: &str, label: &str, description: &str) -> String {
    if label == ".." {
        return format!("[[{target}|{label}]]");
    }
    let description = if description.is_empty() {
        "..."
    } else {
        description
    };
    if description.starts_with('\n') {
        format!("[[{target}|{label}]]:{description}")
    } else {
        format!("[[{target}|{label}]]: {description}")
    }
}

/// Escapes each line of a description that a reader would take for the
/// structure of an index.
///
/// A description's later lines stand at column 0 among the rows, where a line
/// that is `delimiter` would end the rows and a line that reads as a row
/// would be read as one. A delimiter line takes a backslash before it, and a
/// line that [`match_link_row`] reads, an escaped one among them, takes one
/// inside its opening bracket (`[\[`), the shape of a continuation the reader
/// leaves alone. Each line is changed where its text, stripped, first stands,
/// and its white space is kept. The first line stands on the row itself and
/// is never escaped.
pub fn escape_desc(desc: &str, delimiter: &str) -> String {
    let mut lines = desc.split('\n');
    let mut escaped: Vec<Cow<'_, str>> = lines.next().map(Cow::Borrowed).into_iter().collect();
    for line in lines {
        let stripped = text::strip(line);
        if stripped == delimiter {
            escaped.push(Cow::Owned(line.replacen(
                stripped,
                &format!("\\{stripped}"),
                1,
            )));
        } else if match_link_row(stripped).is_some() {
            // A row opens with `[` or, escaped, with `\`: one byte either way.
            let opened = format!("[\\{}", &stripped[1..]);
            escaped.push(Cow::Owned(line.replacen(stripped, &opened, 1)));
        } else {
            escaped.push(Cow::Borrowed(line));
        }
    }
    escaped.join("\n")
}

/// Reads `line`, stripped, as a row of [`patterns::LINK_ROW`].
fn link_row(line: &str) -> Option<Link> {
    let found = patterns::LINK_ROW.match_start(line)?;
    Some(Link {
        target: found.get(1).unwrap_or_default().to_owned(),
        label: found.get(2).unwrap_or_default().to_owned(),
        desc: found.get(3).unwrap_or_default().to_owned(),
    })
}

/// Returns `lines` past the blank lines that open them.
fn skip_blank<'s, 't>(lines: &'s [&'t str]) -> &'s [&'t str] {
    let start = lines
        .iter()
        .position(|line| !text::strip(line).is_empty())
        .unwrap_or(lines.len());
    &lines[start..]
}
