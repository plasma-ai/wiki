//! The scans `lint` runs over the lines of a page.
//!
//! A scan reads a text split at its line feeds and names a line by its
//! number from 1. Except for [`control_characters`] and [`conflict_marker_lines`],
//! each scan reads the page as
//! [`crate::mask_code`] masks it, so code a page quotes is never taken for
//! what it shows.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::ops::RangeInclusive;

use wiki_pytext::text;

use crate::patterns;

/// Returns the opening and closing lines of conflicts in raw text, including
/// code blocks. A single conventional Git marker is enough. For a shorter
/// conflict-marker-size, require a complete group with matching widths so
/// an ordinary Markdown quotation or underline cannot block a write.
pub fn conflict_marker_lines(text: &str) -> Vec<usize> {
    let short = text.contains("< ") && text.contains("> ") && text.contains("\n=");
    if !short && !text.contains("<<<<<<<") && !text.contains(">>>>>>>") {
        return Vec::new();
    }
    let mut found = Vec::new();
    // A comparison or quotation inside a conflict may look like a marker
    // of another width. Each width keeps its own opening until it closes.
    let mut openings = [None; 7];
    for (number, line) in (1..).zip(text.split('\n')) {
        if patterns::CONFLICT_MARKER.match_start(line).is_some() {
            found.push(number);
        } else if short && let Some((marker, width)) = short_marker(line) {
            let opening = &mut openings[width];
            match (marker, *opening) {
                (b'<', None) => *opening = Some((number, false)),
                (b'=', Some((first, _))) => *opening = Some((first, true)),
                (b'>', Some((first, true))) => {
                    found.extend([first, number]);
                    *opening = None;
                }
                _ => {}
            }
        }
    }
    // Groups of different widths can overlap.
    found.sort_unstable();
    found
}

/// Reads a labelled opening or closing marker, or a bare separator.
pub(crate) fn short_marker(line: &str) -> Option<(u8, usize)> {
    let marker = *line.as_bytes().first()?;
    let run = match marker {
        b'<' | b'>' => {
            let (run, label) = line.split_once(' ')?;
            if text::strip(label).is_empty() {
                return None;
            }
            run
        }
        b'=' => line.strip_suffix('\r').unwrap_or(line),
        _ => return None,
    };
    (run.len() < 7 && run.bytes().all(|b| b == marker)).then_some((marker, run.len()))
}

/// The directive a region of no lint opens and closes with.
const NO_LINT: &str = "no-lint";

/// The well-formed regions of a page and the directives out of their place,
/// as [`parse_regions`] reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Regions<'t> {
    /// The well-formed regions, in the order their end directives come.
    pub regions: Vec<Region<'t>>,
    /// The directives out of their place: each nested start and each end
    /// with no start, in the order they come, and then each start that the
    /// page leaves open, in the order its directive first opens a region.
    pub errors: Vec<RegionError>,
}

/// A region of a page: the lines from a start directive to the end of the
/// same directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region<'t> {
    /// The directive, a word of lowercase letters and digits, or several
    /// joined by hyphens.
    pub directive: &'t str,
    /// The lines from the start directive's to the end directive's, each
    /// from 1.
    pub lines: RangeInclusive<usize>,
}

/// A directive out of its place.
///
/// Its message is v1's, which `lint` prints as a finding, so it keeps v1's
/// capital letter.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegionError {
    /// A start inside an open region of its directive.
    #[error("Nested '<!-- start: {directive} -->' (line {line})")]
    NestedStart {
        /// The directive.
        directive: String,
        /// The line of the start, from 1.
        line: usize,
    },
    /// An end with no open region of its directive.
    #[error("Dangling '<!-- end: {directive} -->' (line {line})")]
    DanglingEnd {
        /// The directive.
        directive: String,
        /// The line of the end, from 1.
        line: usize,
    },
    /// A start whose region the page leaves open.
    #[error("Dangling '<!-- start: {directive} -->' (line {line})")]
    DanglingStart {
        /// The directive.
        directive: String,
        /// The line of the start, from 1.
        line: usize,
    },
}

/// A character outside the text of a page, which [`control_characters`]
/// finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlCharacter {
    /// The line that holds it, from 1.
    pub line: usize,
    /// The character.
    pub character: char,
}

/// The state of one directive while [`parse_regions`] reads a page.
struct Open<'t> {
    /// The directive.
    directive: &'t str,
    /// The line of the start of its open region, or `None` where none is
    /// open.
    start: Option<usize>,
    /// Whether a start nested in the open region spoils it, so that its end
    /// closes no region.
    poisoned: bool,
}

/// Reads the regions of a page from its directives, `<!-- start: <directive>
/// [words] -->` and `<!-- end: <directive> -->`, each alone on its line.
///
/// Each directive pairs by itself, so the regions of two directives may
/// overlap. A start inside an open region of its directive is an error, and
/// it spoils that region, which then holds nothing. An end with no open
/// region, and a start still open at the end of the page, are errors too.
/// A directive must stand alone in both the source `text` and its code
/// mask `masked`. Removing an inline code span can leave a comment alone
/// on a line where it was part of an example.
pub fn parse_regions<'t>(masked: &'t str, text: &str) -> Regions<'t> {
    let mut regions = Vec::new();
    let mut errors = Vec::new();
    // Each directive met in a start, in the order of its first start, which
    // is the order of the starts left open at the end, and where each is.
    let mut opens: Vec<Open<'_>> = Vec::new();
    let mut places: HashMap<&str, usize> = HashMap::new();
    // A directive is an HTML comment, so a text that holds none holds no
    // directive.
    if !masked.contains("<!--") {
        return Regions { regions, errors };
    }
    let lines = masked.split('\n').zip(text.split('\n'));
    for (line_number, (line, raw)) in (1..).zip(lines) {
        if line != raw {
            continue;
        }
        let Some(matched) = patterns::REGION_DIRECTIVE.fullmatch(text::strip(line)) else {
            continue;
        };
        let kind = matched
            .get(1)
            .expect("the kind of a directive should take part in every match");
        let directive = matched
            .get(2)
            .expect("the name of a directive should take part in every match");
        let open = places.get(directive).map(|&at| &mut opens[at]);
        let start = open.as_ref().and_then(|open| open.start);
        if kind == "start" {
            match (open, start) {
                (Some(open), Some(_)) => {
                    errors.push(RegionError::NestedStart {
                        directive: directive.to_owned(),
                        line: line_number,
                    });
                    open.poisoned = true;
                }
                (Some(open), None) => open.start = Some(line_number),
                (None, _) => {
                    places.insert(directive, opens.len());
                    opens.push(Open {
                        directive,
                        start: Some(line_number),
                        poisoned: false,
                    });
                }
            }
        } else if let (Some(open), Some(start)) = (open, start) {
            if !open.poisoned {
                regions.push(Region {
                    directive,
                    lines: start..=line_number,
                });
            }
            open.poisoned = false;
            open.start = None;
        } else {
            errors.push(RegionError::DanglingEnd {
                directive: directive.to_owned(),
                line: line_number,
            });
        }
    }
    errors.extend(opens.iter().filter_map(|open| {
        let line = open.start?;
        Some(RegionError::DanglingStart {
            directive: open.directive.to_owned(),
            line,
        })
    }));
    Regions { regions, errors }
}

/// Returns the lines inside the well-formed regions of no lint of a page,
/// each from 1, its directives' lines among them.
///
/// `masked` and `text` are the mask and source [`parse_regions`] reads.
pub fn no_lint_lines(masked: &str, text: &str) -> BTreeSet<usize> {
    let Regions { regions, .. } = parse_regions(masked, text);
    regions
        .into_iter()
        .filter(|region| region.directive == NO_LINT)
        .flat_map(|region| region.lines)
        .collect()
}

/// Returns the lines of a page that hold a wikilink whose brackets a
/// formatter escaped, `\[\[` or `\[[`, each from 1.
///
/// Such an escape is never in what the tool writes, so it is the sign of a
/// formatter's damage. A `[` before it is the escape of a description, which
/// the tool writes, and is no damage. `masked` is the page as
/// [`parse_regions`] takes it.
pub fn escaped_wikilink_lines(masked: &str) -> Vec<usize> {
    // The escape holds a backslash before a bracket, so a text with no such
    // pair holds no line of one.
    if !masked.contains("\\[") {
        return Vec::new();
    }
    (1..)
        .zip(masked.split('\n'))
        .filter(|(_, line)| patterns::ESCAPED_WIKILINK.search(line).is_some())
        .map(|(line_number, _)| line_number)
        .collect()
}

/// Returns the lines of a page that end in a hyphen a line break split from
/// the rest of its word, each from 1.
///
/// Such a line ends in a word character and a hyphen, white space aside, and
/// the next line opens with a word character, white space aside: a folded
/// read would join the two halves with a space. A next line that opens with
/// `and `, `or ` or `nor ` holds the second word of a suspended hyphen
/// (`twenty- and thirty-class`) and is no break. `masked` is the page as
/// [`parse_regions`] takes it.
pub fn hyphen_dangle_lines(masked: &str) -> Vec<usize> {
    let lines: Vec<&str> = masked.split('\n').collect();
    let mut result = Vec::new();
    for (line_number, pair) in (1..).zip(lines.windows(2)) {
        // A line that does not end in a hyphen is none, before the pattern
        // runs.
        let stripped = text::rstrip(pair[0]);
        if !stripped.ends_with('-') || patterns::HYPHEN_DANGLE.search(stripped).is_none() {
            continue;
        }
        let following = text::lstrip(pair[1]);
        if patterns::WORD_START.match_start(following).is_some()
            && patterns::SUSPENDED_HYPHEN.match_start(following).is_none()
        {
            result.push(line_number);
        }
    }
    result
}

/// Returns the lines of a page where a list marker breaks a paragraph, each
/// from 1.
///
/// A line that opens with a bullet, `+ `, `- ` or `* `, after white space,
/// shows as an item of a list. Under a line of a paragraph it is either a
/// wrapped line that shows as an item or a list that opens with no blank
/// line before it, and either shows broken. A bullet is no break under a
/// blank line, another item, a heading, a quote, a row of a table, a
/// thematic break, a comment or the header of a block scalar, nor inside an
/// open list: under an item, opened since the last blank line, indented no
/// more than the bullet is, whose wrapped lines the paragraph line is.
///
/// `masked` is the page as [`parse_regions`] takes it, and `text` the page
/// it was masked from, with as many lines; a line `text` lacks reads as a
/// blank one. A marker counts only where it also opens the line of `text`,
/// since a blanked code span before it leaves a marker no reader shows; and
/// only a blank line of `text` closes a list, since a line that is a code
/// span alone is blanked and goes on with an item.
pub fn wrapped_marker_lines(masked: &str, text: &str) -> Vec<usize> {
    let lines: Vec<&str> = masked.split('\n').collect();
    let raw: Vec<&str> = text.split('\n').collect();
    let raw_line = |line_number: usize| raw.get(line_number - 1).copied().unwrap_or_default();
    let mut result = Vec::new();
    // The indents of the items opened since the last blank line.
    let mut open_items: Vec<usize> = Vec::new();
    for (line_number, line) in (1..).zip(lines.iter().copied()) {
        if text::strip(line).is_empty() {
            // A blank line of the mask that is no blank line of the page
            // goes on with an item.
            if text::strip(raw_line(line_number)).is_empty() {
                open_items.clear();
            }
            continue;
        }
        let stripped = text::lstrip(line);
        let indent = text::len(&line[..line.len() - stripped.len()]);
        let marker = patterns::LIST_MARKER.match_start(stripped).is_some()
            && patterns::LIST_MARKER
                .match_start(text::lstrip(raw_line(line_number)))
                .is_some();
        let in_open_list = open_items.iter().any(|item| *item <= indent);
        if marker
            && patterns::BULLET.match_start(stripped).is_some()
            && (line_number > 1)
            && !in_open_list
        {
            // Only a line of a paragraph above breaks the marker's line.
            let previous = text::strip(lines[line_number - 2]);
            let list_item = patterns::LIST_MARKER.match_start(previous).is_some();
            let block_start = ["#", ">", "|", "<!--"]
                .iter()
                .any(|opening| previous.starts_with(opening));
            let thematic_break = patterns::THEMATIC_BREAK.fullmatch(previous).is_some();
            let scalar_header = patterns::SCALAR_HEADER.fullmatch(previous).is_some();
            let structural = list_item || block_start || thematic_break || scalar_header;
            if !previous.is_empty() && !structural {
                result.push(line_number);
            }
        }
        if marker {
            open_items.push(indent);
        }
    }
    result
}

/// Returns the control characters of `text`, each with its line from 1, in
/// their order.
///
/// A tab and a line feed are text; any other C0 control, and the DEL, is
/// what a decoded backslash escape leaves where LaTeX stood, such as the
/// form feed of `\frac`. A line ends at a line feed alone, so a form feed
/// opens none. The whole text is read, code included, since an escape
/// decodes in code as in prose.
pub fn control_characters(text: &str) -> Vec<ControlCharacter> {
    // A text that holds none is the common case, which one search settles.
    if patterns::CONTENT_CONTROLS.search(text).is_none() {
        return Vec::new();
    }
    let mut result = Vec::new();
    for (line_number, line) in (1..).zip(text.split('\n')) {
        for found in patterns::CONTENT_CONTROLS.findall(line) {
            let character = found
                .chars()
                .next()
                .expect("a match of a class of characters should be one character");
            result.push(ControlCharacter {
                line: line_number,
                character,
            });
        }
    }
    result
}
