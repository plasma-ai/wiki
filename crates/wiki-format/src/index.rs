//! An index: its link rows, and the content its author wrote below them.
//!
//! An index is a frontmatter block, a heading, a run of link rows and the
//! delimiter, `***`, below which its author writes. A formatter may damage the
//! rows: it escapes their brackets and underscores with backslashes, and it
//! may rewrite the delimiter as a thematic break. The readers here take a
//! damaged index back as the index it was.

use std::borrow::Cow;
use std::collections::HashSet;
use std::iter;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::frontmatter;
use crate::frontmatter::Frontmatter;
use crate::patterns;
use crate::scan;

/// An index reader without a listing can only check the shape of a row.
type Lookup<'a> = dyn FnMut(&str) -> IndexChild + 'a;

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
    /// Returns the zero-based line of the delimiter in the body after the
    /// frontmatter. A formatter's thematic break between paragraphs can
    /// end the rows before a literal delimiter in the author's prose.
    pub fn delimiter_line(body: &[&str], delimiter: &str) -> Option<usize> {
        match boundary(body, delimiter, None, false) {
            IndexDelimiter::Literal(line) => Some(line),
            _ => None,
        }
    }
}

/// Reads one link row of an index, and a row a formatter escaped.
///
/// The line, stripped, is read as it is first, since a name may hold a real
/// backslash. Where that reads no row and the line opens with the shape a
/// formatter's escapes leave (`\[\[` or `\[[`), it is read again with each
/// escaped bracket and underscore in the link undone. The description keeps
/// its escapes. A continuation of a description escapes inside its brackets
/// (`[\[`) and is read as no row.
pub fn match_link_row(line: &str) -> Option<Link> {
    let stripped = text::strip(line);
    if let Some(link) = link_row(stripped) {
        return Some(link);
    }
    if !stripped.starts_with("\\[") {
        return None;
    }
    // The link ends in `]:` before a description even with escaped brackets.
    let end = stripped.find("]:").map_or(stripped.len(), |i| i + 2);
    let (link, desc) = stripped.split_at(end);
    // An escape is a backslash and the one character it escapes, which stays.
    let mut candidate = patterns::FORMATTER_ESCAPE.sub_with(link, |escape| &escape.as_str()[1..]);
    candidate.to_mut().push_str(desc);
    link_row(&candidate)
}

/// Reads the text of an index.
///
/// The frontmatter block is the one [`frontmatter::extract_frontmatter`] finds.
/// The rows are the lines between it and the delimiter or the thematic
/// break a formatter put in its place. A line that is no row continues the
/// description of the row above it, and blank lines inside a description are
/// kept only where a continuation follows them. The user content is everything
/// after the delimiter. Prose above the first row is neither a row nor a
/// continuation: it joins the user content, before it, without the first
/// heading of the first level and a blank line beside that heading.
///
/// An index with no delimiter keeps its rows. Past the opening blank lines
/// and an optional heading, [`reclaim_link_run`] takes the opening row run,
/// and the rest is the user content. Either way the user content has no line
/// break at either end.
pub fn parse_index(text: &str, delimiter: &str) -> Index {
    read_index(text, delimiter, None).0
}

/// Reads an index as [`parse_index`] does, using child descriptions to
/// distinguish a break inside a row from a damaged delimiter. Only
/// disputed rows need the lookup.
pub fn parse_index_with(
    text: &str,
    delimiter: &str,
    mut child: impl FnMut(&str) -> IndexChild,
) -> (Index, IndexDelimiter) {
    read_index(text, delimiter, Some(&mut child))
}

/// Reads an index with or without access to the listing.
fn read_index(
    text: &str,
    delimiter: &str,
    child: Option<&mut Lookup<'_>>,
) -> (Index, IndexDelimiter) {
    let lines: Vec<&str> = text.split('\n').collect();
    let (frontmatter, line_number) = match frontmatter::extract_frontmatter(&lines) {
        Some((frontmatter, line_number)) => (Some(frontmatter), line_number),
        None => (None, 0),
    };
    let body = &lines[line_number..];
    let aliases = child.is_some();
    let boundary = boundary(body, delimiter, child, aliases);
    let marker = match boundary {
        IndexDelimiter::Literal(i)
        | IndexDelimiter::Rewritten(i)
        | IndexDelimiter::Ambiguous(i) => i,
        IndexDelimiter::Missing => {
            // No delimiter: the run of rows that opens the body is the link
            // block, and the rest is the user content.
            let (links, body) = reclaim_link_run(opening_rows(body));
            let user_content = text::strip_chars(&body.join("\n"), "\n").to_owned();
            return (
                Index {
                    frontmatter,
                    links,
                    user_content,
                },
                boundary,
            );
        }
    };
    let mut user_content = text::strip_chars(&body[marker + 1..].join("\n"), "\n").to_owned();
    // Read the rows, each with the lines that continue its description, and
    // hold the prose above the first row.
    let mut links = Vec::new();
    let mut current_link: Option<Link> = None;
    let mut preamble = Vec::new();
    let mut pending_blanks = 0;
    for &line in &body[..marker] {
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
    (
        Index {
            frontmatter,
            links,
            user_content,
        },
        boundary,
    )
}

/// Finds the boundary between rows and prose. If a formatter rewrote the
/// delimiter at the end of the rows, a later delimiter in prose cannot
/// extend the last row's description. A break just below the heading can
/// end an empty listing. An escaped opening row points to formatter damage
/// even where the break is attached or the prose holds an example row.
/// An exact match in the merge base supplies the row's description.
pub fn index_boundary(
    body: &[&str],
    delimiter: &str,
    mut child: impl FnMut(&str) -> Option<String>,
) -> IndexDelimiter {
    let mut lookup = |target: &str| child(target).map_or(IndexChild::Unlisted, IndexChild::Listed);
    boundary(body, delimiter, Some(&mut lookup), false)
}

/// Finds the boundary with or without access to the listing. Only a
/// folder listing resolves Unicode aliases. The merge base uses exact targets.
fn boundary(
    body: &[&str],
    delimiter: &str,
    mut child: Option<&mut Lookup<'_>>,
    aliases: bool,
) -> IndexDelimiter {
    let (marker, fallback) = match body.iter().position(|line| text::rstrip(line) == delimiter) {
        Some(line) => (line, IndexDelimiter::Literal(line)),
        None => (body.len(), IndexDelimiter::Missing),
    };
    let before = skip_blank(&body[..marker]);
    let mut rows = opening_rows(before);
    let Some((&first, rest)) = rows.split_first() else {
        return fallback;
    };
    // A rule just below the heading can end an empty listing.
    let has_heading = rows.len() < before.len();
    if has_heading && fallback != IndexDelimiter::Missing && thematic_break(first) {
        return leading_break(marker - rows.len(), rest, child);
    }
    // With a literal delimiter the reader takes rows after a preface too.
    // Without one, only the opening run can be reclaimed from the prose.
    let opening = loop {
        let Some((&line, rest)) = rows.split_first() else {
            return fallback;
        };
        if let Some(row) = match_link_row(line) {
            break row;
        }
        if fallback == IndexDelimiter::Missing {
            return fallback;
        }
        rows = rest;
    };
    // A parent has no description. Prose before the next row means the
    // delimiter is missing and the later break belongs to the author.
    if opening.label == ".." {
        let next = skip_blank(&rows[1..]);
        if let Some((&line, rest)) = next.split_first()
            && match_link_row(line).is_none()
        {
            if fallback != IndexDelimiter::Missing && thematic_break(line) {
                return leading_break(marker - next.len(), rest, child);
            }
            return IndexDelimiter::Missing;
        }
    }
    let start = marker - rows.len();
    let escaped = text::lstrip(rows[0]).starts_with("\\[");
    let mut unique = None;
    let mut lines = rows.iter().enumerate().skip(1);
    while let Some((i, _)) = lines
        .find(|&(i, line)| (escaped || text::strip(rows[i - 1]).is_empty()) && thematic_break(line))
    {
        // Read up to the next possible row or the literal delimiter.
        let at = start + i;
        let next = lines.find_map(|(i, line)| {
            if !text::strip(rows[i - 1]).is_empty() {
                return None;
            }
            Some((i, described_row(line)?))
        });
        let end = next.as_ref().map_or(marker, |(i, _)| start + i);
        match disputed(&body[..end], at, fallback, escaped, delimiter, &mut child) {
            Break::Description => continue,
            Break::Boundary(boundary) => return boundary,
            Break::CheckNext => {}
        }
        let Some((i, row)) = next else {
            return IndexDelimiter::Ambiguous(at);
        };
        // A repeated target cannot confirm where the listing ends:
        // accepting it could replace the only copy of an asset description.
        let unique = unique.get_or_insert_with(|| {
            let mut targets = HashSet::new();
            rows.iter()
                .filter_map(|line| match_link_row(line))
                .all(|link| {
                    let target = if aliases {
                        unicode::nfc(&link.target).into_owned()
                    } else {
                        link.target
                    };
                    targets.insert(target)
                })
        });
        // Only a complete, unescaped row can confirm the listing.
        let complete = skip_blank(&rows[i + 1..])
            .first()
            .is_none_or(|line| match_link_row(line).is_some());
        if !*unique || !complete || !rows[i].starts_with("[[") {
            return IndexDelimiter::Ambiguous(at);
        }
        // Without a listing the reader has only the row's shape. When
        // one is available, require the following child's own words.
        if let Some(lookup) = child.as_mut()
            && !matches!(lookup(&row.target), IndexChild::Listed(desc)
                if !desc.is_empty() && desc != "..." && text::split(&desc).eq(text::split(&row.desc)))
        {
            return IndexDelimiter::Ambiguous(at);
        }
    }
    fallback
}

/// Checks a rule after the heading or parent row. A row between the rule
/// and the literal delimiter may hold a file's only description.
fn leading_break(at: usize, rest: &[&str], child: Option<&mut Lookup<'_>>) -> IndexDelimiter {
    if let Some(lookup) = child
        && rest
            .iter()
            .filter_map(|line| described_row(line))
            .any(|row| match lookup(&row.target) {
                IndexChild::Listed(desc) => desc.is_empty() || desc == "...",
                IndexChild::Ambiguous => true,
                IndexChild::Unlisted => false,
            })
    {
        return IndexDelimiter::Ambiguous(at);
    }
    IndexDelimiter::Rewritten(at)
}

/// Returns whether the line is a thematic break at the left margin.
fn thematic_break(line: &str) -> bool {
    line.starts_with(['-', '_', '*'])
        && patterns::THEMATIC_BREAK
            .fullmatch(text::rstrip(line))
            .is_some()
}

/// Reads a row with a description or the colon before a wrapped description.
fn described_row(line: &str) -> Option<Link> {
    let row = match_link_row(line)?;
    (!row.desc.is_empty() || text::rstrip(line).ends_with(':')).then_some(row)
}

/// What the row before a thematic break says about the break.
enum Break {
    /// The child's description includes the break.
    Description,
    /// Only the next row could confirm that the listing continues.
    CheckNext,
    /// The reader stops here.
    Boundary(IndexDelimiter),
}

/// Checks both readings of a row against the child's description.
fn disputed(
    body: &[&str],
    at: usize,
    fallback: IndexDelimiter,
    escaped: bool,
    delimiter: &str,
    child: &mut Option<&mut Lookup<'_>>,
) -> Break {
    let (start, link) = body[..at]
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, line)| Some((i, match_link_row(line)?)))
        .expect("a disputed break follows at least the opening row");
    let lines = iter::once(link.desc.as_str()).chain(body[start + 1..].iter().copied());
    let desc = match child.as_mut().map(|lookup| lookup(&link.target)) {
        Some(IndexChild::Ambiguous) => return Break::Boundary(IndexDelimiter::Ambiguous(at)),
        Some(IndexChild::Listed(desc)) => Some(desc),
        Some(IndexChild::Unlisted) | None => None,
    };
    if let Some(desc) = desc
        .as_deref()
        .filter(|desc| !desc.is_empty() && *desc != "...")
    {
        // A row can hold the original description or the escapes the
        // writer added. Ignore a formatter's wrapping in either spelling.
        let rendered = escape_desc(text::strip(desc), delimiter);
        for candidate in [desc, &rendered] {
            let mut words = (start..)
                .zip(lines.clone())
                .flat_map(|(i, line)| text::split(line).map(move |word| (i, word)));
            if text::split(candidate)
                .all(|word| words.next().is_some_and(|(_, found)| found == word))
            {
                let Some((end, _)) = words.next() else {
                    return Break::Description;
                };
                if end >= at && thematic_break(body[end]) {
                    return Break::Boundary(IndexDelimiter::Rewritten(end));
                }
            }
        }
    }
    // Without a literal delimiter, keep reclaiming only the opening
    // run unless the child itself identifies the replacement break.
    if fallback == IndexDelimiter::Missing {
        // Reclaiming the opening run would split a retained description
        // at its first blank line and put the escaped break in the prose.
        if body[start + 1..at].iter().any(|line| {
            text::strip(line)
                .strip_prefix('\\')
                .is_some_and(thematic_break)
        }) {
            return Break::Boundary(IndexDelimiter::Ambiguous(at));
        }
        return Break::Boundary(fallback);
    }
    if escaped || lines.take(at - start).flat_map(text::split).eq(["..."]) {
        return Break::Boundary(IndexDelimiter::Rewritten(at));
    }
    if child.is_none() || matches!(desc.as_deref(), Some("" | "...")) {
        Break::CheckNext
    } else {
        Break::Boundary(IndexDelimiter::Ambiguous(at))
    }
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
        // A parent row has no description to continue.
        if pending_blanks > 0 || current.label == ".." {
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
/// written back as it was read. Escape a thematic break between paragraphs
/// even in a retained row: pruning or sorting can make it the last row.
pub fn format_link(target: &str, label: &str, description: &str) -> String {
    if label == ".." {
        return format!("[[{target}|{label}]]");
    }
    let description = if description.is_empty() {
        "..."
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

/// Escapes each line of a description that a reader would take for the
/// structure of an index.
///
/// A description's later lines stand at column 0 among the rows, where a line
/// that is `delimiter` would end the rows and a line that reads as a row
/// would be read as one. Delimiters, thematic breaks between paragraphs,
/// conflict markers and region directives take a backslash before them. A
/// line that [`match_link_row`] reads, an escaped one among them, takes one
/// inside its opening bracket (`[\[`), the shape of a continuation the reader
/// leaves alone. Each line is changed where its text, stripped, first stands,
/// and its white space is kept. The first line stands on the row itself and
/// is never escaped.
pub fn escape_desc(desc: &str, delimiter: &str) -> String {
    let mut lines = desc.split('\n');
    let first = lines.next().unwrap_or_default();
    let mut escaped = vec![Cow::Borrowed(first)];
    let markers = crate::conflict_marker_lines(&desc[first.len()..]);
    let mut gap = false;
    for (index, line) in lines.enumerate() {
        let stripped = text::strip(line);
        if stripped == delimiter
            || (gap && patterns::THEMATIC_BREAK.fullmatch(stripped).is_some())
            || markers.binary_search(&(index + 2)).is_ok()
            || patterns::REGION_DIRECTIVE.fullmatch(stripped).is_some()
        {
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
        gap = stripped.is_empty();
    }
    escaped.join("\n")
}

/// Escapes short conflicts that form only when descriptions stand together
/// between the frontmatter and the prose. The first line of each description
/// stands on its link row, so only continuation lines can form a marker.
///
/// Escape a separator in the rows. For a separator in the block or the
/// prose, escape the closing or opening line in the rows instead.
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
        for (number, line) in link.desc.split_inclusive('\n').enumerate() {
            if escapes.binary_search(&number).is_ok() {
                escaped.push('\\');
            }
            escaped.push_str(line);
        }
        link.desc = escaped;
    }
}

/// Returns the marker widths with one end of a conflict, and those with a
/// separator too. Read from the outer edge of the index toward its rows.
fn conflict_side<'a>(lines: impl Iterator<Item = &'a str>, end: u8) -> ([bool; 7], [bool; 7]) {
    let mut found = [false; 7];
    let mut separated = [false; 7];
    for (marker, width) in lines.filter_map(scan::short_marker) {
        if marker == end {
            found[width] = true;
        } else if marker == b'=' {
            separated[width] = found[width];
        }
    }
    (found, separated)
}

/// Reads `line`, stripped, as a row of [`patterns::LINK_ROW`].
fn link_row(line: &str) -> Option<Link> {
    let found = patterns::LINK_ROW.match_start(line)?;
    Some(Link {
        target: found
            .get(1)
            .expect("the target of a link row should take part in every match")
            .to_owned(),
        label: found
            .get(2)
            .expect("the label of a link row should take part in every match")
            .to_owned(),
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
