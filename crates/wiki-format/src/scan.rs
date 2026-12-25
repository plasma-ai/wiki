//! Line-based checks for `lint`.
//!
//! Line numbers start at one and advance only at LF. Most checks read the
//! output of [`crate::mask_code`]. Conflict markers and control characters
//! matter even inside code, so those checks read the source.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::mem;
use std::ops::RangeInclusive;

use wiki_pytext::text;

use crate::patterns;

/// Git's default width, the minimum recognized by [`patterns::CONFLICT_MARKER`].
/// Shorter markers use their width as an array index.
pub(crate) const DEFAULT_MARKER_WIDTH: usize = 7;

const NO_LINT: &str = "no-lint";

/// Returns the opening and closing lines of conflicts in raw text.
///
/// A single conventional Git marker is enough. Shorter markers must form a
/// complete group of one width so a quote or underline cannot block a write.
pub fn conflict_marker_lines(text: &str) -> Vec<usize> {
    let short = text.contains("< ") && text.contains("> ") && text.contains("\n=");
    if !short && !text.contains("<<<<<<<") && !text.contains(">>>>>>>") {
        return Vec::new();
    }
    let mut found = Vec::new();
    // A comparison or quotation inside a conflict may look like a marker
    // of another width. Each width keeps its own opening until it closes.
    let mut openings = [None; DEFAULT_MARKER_WIDTH];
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
    (run.len() < DEFAULT_MARKER_WIDTH && run.bytes().all(|b| b == marker))
        .then_some((marker, run.len()))
}

/// The regions and directive errors found by [`parse_regions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Regions<'t> {
    /// Well-formed regions in order of their end directives.
    pub regions: Vec<Region<'t>>,
    /// Nested starts and unmatched ends in source order, then unclosed
    /// regions in the order each directive first opened a region.
    pub errors: Vec<RegionError>,
}

/// A region between matching directives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region<'t> {
    /// The directive, a word of lowercase letters and digits, or several
    /// joined by hyphens.
    pub directive: &'t str,
    /// One-based line numbers, including both directives.
    pub lines: RangeInclusive<usize>,
}

/// A misplaced directive, displayed verbatim as a lint finding.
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

/// A control character found by [`control_characters`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlCharacter {
    /// The line that holds it, from 1.
    pub line: usize,
    /// The character.
    pub character: char,
}

struct OpenRegion {
    line: usize,
    nested: bool,
}

/// Pairs `<!-- start: name [words] -->` and `<!-- end: name -->` directives.
///
/// Regions of different names can overlap. A nested start of the same name
/// invalidates the whole region until its next end. Unmatched starts and
/// ends are errors too. Each directive must stand alone on the same line
/// in `text` and `masked`, since removing inline code can expose an example.
pub fn parse_regions<'t>(masked: &'t str, text: &str) -> Regions<'t> {
    let mut regions = Vec::new();
    let mut errors = Vec::new();
    if !masked.contains("<!--") {
        return Regions { regions, errors };
    }
    // Keep each key after it closes so reopening it preserves error order.
    let mut order = Vec::new();
    let mut starts: HashMap<&str, Option<OpenRegion>> = HashMap::new();
    let lines = masked.split('\n').zip(text.split('\n'));
    for (line, (masked, raw)) in (1..).zip(lines) {
        if masked != raw {
            continue;
        }
        let Some(matched) = patterns::REGION_DIRECTIVE.fullmatch(text::strip(masked)) else {
            continue;
        };
        let kind = matched.get(1).expect("each directive has a start or end");
        let directive = matched.get(2).expect("each directive has a name");
        if kind == "start" {
            let start = starts.entry(directive).or_insert_with(|| {
                order.push(directive);
                None
            });
            if let Some(open) = start {
                errors.push(RegionError::NestedStart {
                    directive: directive.to_owned(),
                    line,
                });
                open.nested = true;
            } else {
                *start = Some(OpenRegion {
                    line,
                    nested: false,
                });
            }
        } else if let Some(open) = starts.get_mut(directive).and_then(Option::take) {
            if !open.nested {
                regions.push(Region {
                    directive,
                    lines: open.line..=line,
                });
            }
        } else {
            errors.push(RegionError::DanglingEnd {
                directive: directive.to_owned(),
                line,
            });
        }
    }
    for directive in order {
        if let Some(open) = &starts[directive] {
            errors.push(RegionError::DanglingStart {
                directive: directive.to_owned(),
                line: open.line,
            });
        }
    }
    Regions { regions, errors }
}

/// Returns the one-based lines in valid `no-lint` regions, directives included.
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

/// Returns the one-based lines with formatter escapes `\[\[` or `\[[`.
///
/// An opening `[` before the escape marks an intentional escape in an
/// index description. Pass the code mask as for [`parse_regions`].
pub fn escaped_wikilink_lines(masked: &str) -> Vec<usize> {
    if !masked.contains("\\[") {
        return Vec::new();
    }
    (1..)
        .zip(masked.split('\n'))
        .filter(|(_, line)| patterns::ESCAPED_WIKILINK.search(line).is_some())
        .map(|(line_number, _)| line_number)
        .collect()
}

/// Returns the one-based lines where a hyphenated word breaks across lines.
///
/// Folding inserts a space between the hyphen and the next word. A line
/// starting with `and `, `or ` or `nor ` allows a suspended hyphen instead
/// (`twenty- and thirty-class`). Pass the code mask as for [`parse_regions`].
pub fn hyphen_dangle_lines(masked: &str) -> Vec<usize> {
    let mut lines = masked.split('\n');
    let mut current = lines.next().unwrap_or_default();
    let mut result = Vec::new();
    for (line_number, next) in (1..).zip(lines) {
        let line = text::rstrip(current);
        current = next;
        if !line.ends_with('-') || !patterns::HYPHEN_DANGLE.is_match(line) {
            continue;
        }
        let following = text::lstrip(next);
        if patterns::WORD_START.match_start(following).is_some()
            && patterns::SUSPENDED_HYPHEN.match_start(following).is_none()
        {
            result.push(line_number);
        }
    }
    result
}

/// Returns the one-based lines where a bullet breaks a paragraph.
///
/// A bullet directly below prose may be a wrapped line or a list missing
/// its leading blank line. Within a list the prose can continue an earlier
/// item, so a bullet at the same or deeper indentation is valid.
///
/// A marker must open the line in both `masked` and its source `text`.
/// Masking inline code can expose a marker or make an item look blank.
/// Only blank source lines close lists. Missing source lines count as blank.
pub fn wrapped_marker_lines(masked: &str, text: &str) -> Vec<usize> {
    let mut source = text.split('\n');
    let mut result = Vec::new();
    let mut previous = "";
    let mut list_indent = None;
    for (line_number, line) in (1..).zip(masked.split('\n')) {
        let raw = source.next().unwrap_or_default();
        let above = mem::replace(&mut previous, line);
        let stripped = text::lstrip(line);
        if stripped.is_empty() {
            if text::strip(raw).is_empty() {
                list_indent = None;
            }
            continue;
        }
        if patterns::LIST_MARKER.match_start(stripped).is_none()
            || patterns::LIST_MARKER
                .match_start(text::lstrip(raw))
                .is_none()
        {
            continue;
        }
        // The shallowest item since the last blank line covers all deeper ones.
        let indent = text::len(&line[..line.len() - stripped.len()]);
        if list_indent.is_some_and(|open| open <= indent) {
            continue;
        }
        list_indent = Some(indent);
        if patterns::BULLET.match_start(stripped).is_some() && is_paragraph(above) {
            result.push(line_number);
        }
    }
    result
}

fn is_paragraph(line: &str) -> bool {
    let line = text::strip(line);
    !line.is_empty()
        && !line.starts_with(['#', '>', '|'])
        && !line.starts_with("<!--")
        && patterns::LIST_MARKER.match_start(line).is_none()
        && patterns::THEMATIC_BREAK.fullmatch(line).is_none()
        && patterns::SCALAR_HEADER.fullmatch(line).is_none()
}

/// Returns control characters in source order with one-based line numbers.
///
/// A C0 control other than tab or LF, or a DEL, can indicate a decoded
/// backslash escape even in code. For example, `\frac` can leave a form
/// feed, which does not advance the line number.
pub fn control_characters(text: &str) -> Vec<ControlCharacter> {
    let mut result = Vec::new();
    let mut line = 1;
    let mut previous = 0;
    for found in patterns::CONTENT_CONTROLS.finditer(text) {
        line += text[previous..found.start()].matches('\n').count();
        previous = found.end();
        let character = found
            .as_str()
            .chars()
            .next()
            .expect("the control character class matches one character");
        result.push(ControlCharacter { line, character });
    }
    result
}
