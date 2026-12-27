//! Generated link rows and authored prose in an index.
//!
//! The delimiter (usually `***`) separates the rows from the prose. A
//! Markdown formatter can escape the links or change the delimiter to
//! another thematic break. [`IndexDelimiter`] records how the reader
//! located the boundary and whether rewriting the index is safe.

use std::iter;

use wiki_pytext::text;

use crate::PLACEHOLDER;
use crate::frontmatter;
use crate::frontmatter::Frontmatter;
use crate::index::boundary::Descriptions;
use crate::patterns;
use crate::scan;
use crate::scan::DEFAULT_MARKER_WIDTH;

mod boundary;

/// What the folder listing says about a disputed row's target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexChild {
    /// The child's description, empty for an asset or a page with none.
    Listed(String),
    /// Several listed children match the target.
    Ambiguous,
    /// The target is outside the listing.
    Unlisted,
}

/// One link row of an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// What the link points at.
    pub target: String,
    /// What the link shows.
    pub label: String,
    /// The description, including line breaks before continuations.
    /// An empty string means the row has no description.
    pub desc: String,
}

/// An index read by [`parse_index`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    /// The optional frontmatter block.
    pub frontmatter: Option<Frontmatter>,
    /// The link rows in source order.
    pub links: Vec<Link>,
    /// Prose above the first row followed by the text below the delimiter,
    /// without leading or trailing line breaks.
    pub user_content: String,
}

/// Where the generated rows end, in zero-based lines after the frontmatter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexDelimiter {
    /// The delimiter as written.
    Literal(usize),
    /// A formatter's replacement for the delimiter.
    Rewritten(usize),
    /// A break could put authored text on either side of the delimiter.
    /// A reader stops at the break, but a writer must leave the file alone.
    Ambiguous(usize),
    /// There is no delimiter to split on.
    Missing,
}

impl Index {
    /// Returns the zero-based line of a literal delimiter after the frontmatter.
    ///
    /// A formatter's thematic break can end the rows before a literal
    /// delimiter in the author's prose. In that case this returns `None`.
    pub fn delimiter_line(body: &[&str], delimiter: &str) -> Option<usize> {
        match Descriptions::RowsOnly.boundary(body, delimiter) {
            IndexDelimiter::Literal(line) => Some(line),
            _ => None,
        }
    }
}

/// Reads a link row, including one escaped by a Markdown formatter.
///
/// Only links starting with `\[[` or `\[\[` need their brackets and
/// underscores unescaped. Other links can contain real backslashes.
/// Descriptions keep their escapes. A continuation starting with `[\[`
/// never counts as a row.
pub fn match_link_row(line: &str) -> Option<Link> {
    let line = text::strip(line);
    if !line.starts_with("\\[") {
        return link_row(line);
    }
    // The link ends in `]:` before a description even with escaped brackets.
    let end = line.find("]:").map_or(line.len(), |i| i + "]:".len());
    let (link, desc) = line.split_at(end);
    let mut candidate = patterns::FORMATTER_ESCAPE.sub_with(link, |escape| &escape.as_str()[1..]);
    candidate.to_mut().push_str(desc);
    link_row(&candidate)
}

fn link_row(line: &str) -> Option<Link> {
    let found = patterns::LINK_ROW.match_start(line)?;
    Some(Link {
        target: found.get(1).expect("each link row has a target").to_owned(),
        label: found.get(2).expect("each link row has a label").to_owned(),
        desc: found.get(3).unwrap_or_default().to_owned(),
    })
}

/// Reads the frontmatter, link rows and authored text of an index.
///
/// [`crate::extract_frontmatter`] identifies the optional frontmatter.
/// Rows run from the first link to the delimiter or its replacement.
/// Other lines continue the preceding description, including blank lines
/// between paragraphs. Prose before the first row joins the content below
/// the delimiter, minus the first top-level heading and an adjacent blank
/// line. The combined text has no leading or trailing line breaks.
///
/// Without a delimiter, [`reclaim_link_run`] recovers only the opening
/// rows after any leading blank lines and optional heading.
pub fn parse_index(text: &str, delimiter: &str) -> Index {
    read_index(text, delimiter, Descriptions::RowsOnly).0
}

/// Reads an index using child descriptions to identify a damaged delimiter.
///
/// Only disputed rows need the lookup. A break can belong to a child's
/// description even when it looks like the end of the listing.
pub fn parse_index_with(
    text: &str,
    delimiter: &str,
    mut child: impl FnMut(&str) -> IndexChild,
) -> (Index, IndexDelimiter) {
    read_index(text, delimiter, Descriptions::Listing(&mut child))
}

/// Finds the boundary between rows and prose using exact targets in a merge base.
///
/// A break just below the heading can end an empty listing. Escaped rows
/// can indicate a rewritten delimiter even when it touches the preceding
/// paragraph or the prose contains example rows.
pub fn index_boundary(
    body: &[&str],
    delimiter: &str,
    mut child: impl FnMut(&str) -> Option<String>,
) -> IndexDelimiter {
    Descriptions::MergeBase(&mut child).boundary(body, delimiter)
}

fn read_index(
    text: &str,
    delimiter: &str,
    descriptions: Descriptions<'_>,
) -> (Index, IndexDelimiter) {
    let lines: Vec<&str> = text.split('\n').collect();
    let (frontmatter, start) = match frontmatter::extract_frontmatter(&lines) {
        Some((frontmatter, start)) => (Some(frontmatter), start),
        None => (None, 0),
    };
    let body = &lines[start..];
    let boundary = descriptions.boundary(body, delimiter);
    let (links, preamble, prose) = match boundary {
        IndexDelimiter::Literal(at)
        | IndexDelimiter::Rewritten(at)
        | IndexDelimiter::Ambiguous(at) => {
            let (links, preamble) = read_rows(&body[..at]);
            (links, preamble, &body[at + 1..])
        }
        IndexDelimiter::Missing => {
            let (links, rest) = reclaim_link_run(opening_rows(body));
            (links, Vec::new(), rest)
        }
    };
    let index = Index {
        frontmatter,
        links,
        user_content: user_content(preamble, prose),
    };
    (index, boundary)
}

fn read_rows<'t>(lines: &[&'t str]) -> (Vec<Link>, Vec<&'t str>) {
    // Every row has a pipe between target and label. Estimating the row
    // count limits spare capacity when a map keeps many indexes in memory.
    let capacity = lines.iter().filter(|line| line.contains('|')).count();
    let mut links = Vec::with_capacity(capacity);
    let mut preamble = Vec::new();
    let mut pending_blanks = 0;
    for &line in lines {
        if let Some(link) = match_link_row(line) {
            links.push(link);
            pending_blanks = 0;
        } else if let Some(current) = links.last_mut() {
            if text::strip(line).is_empty() {
                pending_blanks += 1;
                continue;
            }
            current
                .desc
                .extend(iter::repeat_n('\n', pending_blanks + 1));
            current.desc.push_str(text::rstrip(line));
            pending_blanks = 0;
        } else {
            preamble.push(line);
        }
    }
    (links, preamble)
}

fn user_content(mut preamble: Vec<&str>, prose: &[&str]) -> String {
    // Prefer the blank after the heading when there is one on both sides.
    if let Some(i) = preamble
        .iter()
        .position(|line| patterns::H1_LINE.match_start(line).is_some())
    {
        preamble.remove(i);
        if preamble
            .get(i)
            .is_some_and(|line| text::strip(line).is_empty())
        {
            preamble.remove(i);
        } else if i > 0 && text::strip(preamble[i - 1]).is_empty() {
            preamble.remove(i - 1);
        }
    }
    while preamble
        .last()
        .is_some_and(|line| text::strip(line).is_empty())
    {
        preamble.pop();
    }
    let preamble = skip_blank(&preamble);
    // Only trim line feeds below the delimiter. Spaces can be significant.
    let prose = prose.join("\n");
    let prose = prose.trim_matches('\n');
    if preamble.is_empty() {
        return prose.to_owned();
    }
    let mut content = preamble.join("\n");
    if !prose.is_empty() {
        content.push_str("\n\n");
        content.push_str(prose);
    }
    content
}

/// Returns the body past the leading blank lines and an optional heading.
fn opening_rows<'s, 't>(body: &'s [&'t str]) -> &'s [&'t str] {
    let body = skip_blank(body);
    if let Some((first, rest)) = body.split_first()
        && patterns::H1_LINE.match_start(first).is_some()
    {
        return skip_blank(rest);
    }
    body
}

/// Recovers the opening run of link rows when an index lacks its delimiter.
///
/// Pass the lines below the heading. Blank lines may separate rows, but
/// only directly adjacent lines can continue a description. A thematic
/// break after a row counts as a replacement delimiter and is consumed.
/// The first other line starts the returned prose, with leading blank lines
/// removed. A body that starts with prose yields no rows.
pub fn reclaim_link_run<'s, 't>(mut body: &'s [&'t str]) -> (Vec<Link>, &'s [&'t str]) {
    let mut links = Vec::new();
    let mut gap = false;
    while let Some((&line, rest)) = body.split_first() {
        let stripped = text::strip(line);
        if stripped.is_empty() {
            gap = true;
            body = rest;
            continue;
        }
        if let Some(link) = match_link_row(line) {
            links.push(link);
            gap = false;
            body = rest;
            continue;
        }
        let Some(current) = links.last_mut() else {
            break;
        };
        if patterns::THEMATIC_BREAK.fullmatch(stripped).is_some() {
            body = rest;
            break;
        }
        if gap || current.label == ".." {
            break;
        }
        current.desc.push('\n');
        current.desc.push_str(text::rstrip(line));
        body = rest;
    }
    (links, skip_blank(body))
}

/// Writes an index with a blank line between each part and one final LF.
///
/// The frontmatter, top-level heading, link rows and delimiter precede
/// any nonempty user content.
pub fn render_index(
    heading: &str,
    frontmatter: &Frontmatter,
    links: &[Link],
    user_content: &str,
    delimiter: &str,
) -> String {
    let mut out = format!("{}\n\n# {heading}\n\n", frontmatter.as_str());
    for link in links {
        out.push_str(&format_link(&link.target, &link.label, &link.desc));
        out.push_str("\n\n");
    }
    out.push_str(delimiter);
    if !user_content.is_empty() {
        out.push_str("\n\n");
        out.push_str(user_content);
    }
    out.push('\n');
    out
}

/// Formats one link row of an index.
///
/// Parent links (`..`) omit the description. Other links use `...` for an
/// empty description. A leading line break keeps a wrapped description
/// directly below `]]:`. Thematic breaks between paragraphs need escaping
/// even in retained descriptions, since sorting can put any row last.
pub fn format_link(target: &str, label: &str, description: &str) -> String {
    if label == ".." {
        return format!("[[{target}|{label}]]");
    }
    let description = if description.is_empty() {
        PLACEHOLDER
    } else {
        description
    };
    let space = if description.starts_with('\n') {
        ""
    } else {
        " "
    };
    let mut lines = description.split_inclusive('\n');
    let first = lines.next().unwrap_or_default();
    let mut row = format!("[[{target}|{label}]]:{space}{first}");
    let mut gap = false;
    for line in lines {
        let stripped = text::rstrip(line);
        if gap && patterns::THEMATIC_BREAK.fullmatch(stripped).is_some() {
            row.push('\\');
        }
        row.push_str(line);
        gap = stripped.is_empty();
    }
    row
}

/// Escapes continuation lines that could change the structure of an index.
///
/// The first line shares the link row and needs no escape. Later lines
/// keep their whitespace and take a backslash before a delimiter, a
/// thematic break between paragraphs, a conflict marker or a region
/// directive. For links, the backslash goes inside the opening brackets
/// (`[\[`) so [`match_link_row`] cannot mistake them for escaped rows.
pub fn escape_desc(desc: &str, delimiter: &str) -> String {
    let mut lines = desc.split('\n');
    let first = lines.next().unwrap_or_default();
    let mut escaped = String::with_capacity(desc.len());
    escaped.push_str(first);
    // Keep the first line's LF so marker numbers still refer to the description.
    let markers = scan::conflict_marker_lines(&desc[first.len()..]);
    let mut gap = false;
    for (number, line) in (2..).zip(lines) {
        escaped.push('\n');
        let stripped = text::strip(line);
        if stripped == delimiter
            || (gap && patterns::THEMATIC_BREAK.fullmatch(stripped).is_some())
            || markers.binary_search(&number).is_ok()
            || patterns::REGION_DIRECTIVE.fullmatch(stripped).is_some()
        {
            escaped.push_str(&line.replacen(stripped, &format!("\\{stripped}"), 1));
        } else if match_link_row(stripped).is_some() {
            // Both possible first characters (`[` and `\`) occupy one byte.
            let opened = format!("[\\{}", &stripped[1..]);
            escaped.push_str(&line.replacen(stripped, &opened, 1));
        } else {
            escaped.push_str(line);
        }
        gap = stripped.is_empty();
    }
    escaped
}

/// Escapes short conflict markers that form a group across rows or sections.
///
/// Only continuation lines can form markers. Escape the separator when it
/// falls in a row. If it falls in frontmatter or prose, escape the closing
/// or opening marker in the rows so the surrounding text stays intact.
pub fn escape_row_conflicts(
    frontmatter: Option<&Frontmatter>,
    links: &mut [Link],
    user_content: &str,
) {
    if !links.iter().any(|link| link.desc.contains('\n')) {
        return;
    }
    let block = frontmatter.map_or("", Frontmatter::as_str);
    let (mut opened, from_block) = conflict_side(block.split('\n'), b'<');
    let (closed, into_prose) = conflict_side(user_content.rsplit('\n'), b'>');
    // Every separator between an opening and a later closing line can
    // complete a conflict, even when several underlines have the same width.
    let mut remaining = closed.map(usize::from);
    for link in links.iter() {
        for line in link.desc.split('\n').skip(1) {
            if let Some((b'>', width)) = scan::short_marker(line) {
                remaining[width] += 1;
            }
        }
    }
    for link in links {
        let mut escapes = Vec::new();
        for (number, line) in link.desc.split('\n').enumerate().skip(1) {
            let Some((marker, width)) = scan::short_marker(line) else {
                continue;
            };
            let escape = match marker {
                b'<' => {
                    opened[width] = true;
                    into_prose[width]
                }
                b'>' => {
                    remaining[width] -= 1;
                    from_block[width]
                }
                _ => opened[width] && remaining[width] > 0,
            };
            if escape {
                escapes.push(number);
            }
        }
        if escapes.is_empty() {
            continue;
        }
        let mut escaped = String::with_capacity(link.desc.len() + escapes.len());
        let mut escapes = escapes.into_iter().peekable();
        for (number, line) in link.desc.split_inclusive('\n').enumerate() {
            if escapes.next_if_eq(&number).is_some() {
                escaped.push('\\');
            }
            escaped.push_str(line);
        }
        link.desc = escaped;
    }
}

type MarkerWidths = [bool; DEFAULT_MARKER_WIDTH];

/// Scans from the outer edge of the index toward its rows. Records which
/// widths have one end of a conflict and which also have a separator.
fn conflict_side<'a>(
    lines: impl Iterator<Item = &'a str>,
    end: u8,
) -> (MarkerWidths, MarkerWidths) {
    let mut found = MarkerWidths::default();
    let mut separated = MarkerWidths::default();
    for (marker, width) in lines.filter_map(scan::short_marker) {
        if marker == end {
            found[width] = true;
        } else if marker == b'=' {
            separated[width] = found[width];
        }
    }
    (found, separated)
}

fn skip_blank<'s, 't>(lines: &'s [&'t str]) -> &'s [&'t str] {
    let start = lines
        .iter()
        .take_while(|line| text::strip(line).is_empty())
        .count();
    &lines[start..]
}
