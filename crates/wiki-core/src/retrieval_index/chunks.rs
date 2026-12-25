//! Passage extraction with original byte and line spans.

use std::borrow::Cow;
use std::path::Path;

use sha2::Digest as _;
use sha2::Sha256;
use wiki_format::Frontmatter;
use wiki_pytext::path::PurePath;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::anchors::ExtractedAnchor;
use crate::anchors::ExtractedWikilink;
use crate::anchors::RevisionSpec;
use crate::anchors::extract_anchors;
use crate::anchors::extract_revision_spec;
use crate::evidence::HeadingRecord;
use crate::evidence::LineMap;
use crate::evidence::SourceSpan;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::retrieval_index::PageDigest;
use crate::search::page_meta;
use crate::settings::TimestampPolicy;

/// Prefer a paragraph or speaker boundary once a passage reaches the target.
const TARGET_WORDS: usize = 160;

/// A hard break can repeat whole lines from the same section to keep
/// terms on opposite sides of the break searchable together.
const MAX_WORDS: usize = 256;
const OVERLAP_WORDS: usize = 48;

/// Split even a single long line at a UTF-8 character boundary.
const MAX_BYTES: usize = 32 * 1024;

/// Cap overlapping bytes at the same fraction as overlapping words.
const OVERLAP_BYTES: usize = MAX_BYTES * OVERLAP_WORDS / MAX_WORDS;

pub(super) struct Chunk {
    pub(super) span: SourceSpan,
    pub(super) heading: String,
    pub(super) heading_span: Option<SourceSpan>,
    pub(super) event_us: Option<i64>,
    pub(super) field: Option<&'static str>,
    pub(super) text: String,
}

pub(super) struct Page {
    pub(super) title: String,
    pub(super) digest: PageDigest,
    pub(super) event_us: Option<i64>,
    pub(super) created_us: Option<i64>,
    pub(super) updated_us: Option<i64>,
    pub(super) revision: RevisionSpec,
    pub(super) chunks: Vec<Chunk>,
    pub(super) anchors: Vec<ExtractedAnchor>,
    pub(super) wikilinks: Vec<ExtractedWikilink>,
}

/// Reads a page through the same file checks as page search.
pub(super) fn extract(
    root: &Path,
    relative: &RelativePath,
    policy: &TimestampPolicy,
) -> Result<Page, ReadError> {
    let raw = read::read_bytes(root, relative)?;
    let lines = LineMap::from_raw_bytes(&raw).map_err(|start| ReadError::Decode {
        path: relative.clone(),
        start,
    })?;
    let (frontmatter, body) = wiki_format::parse_page(&lines.text);
    let first = if body.is_empty() {
        lines.lines.len()
    } else {
        lines
            .line_index_for_decoded_offset(lines.text.len() - body.len())
            .expect("the body contains at least one line")
    };
    let frontmatter = frontmatter.as_ref();
    let meta = page_meta(relative.as_str(), frontmatter, policy);
    let revision = extract_revision_spec(frontmatter);
    let mut chunks = split_body(&lines, first, meta.event_at);
    append_fields(&mut chunks, &lines, frontmatter, relative, meta.event_at);
    let (anchors, wikilinks) = extract_anchors(body, &lines.lines[first..], MAX_BYTES);

    Ok(Page {
        title: meta.title,
        digest: Sha256::digest(&raw).into(),
        event_us: meta.event_at,
        created_us: meta.created_at,
        updated_us: meta.updated_at,
        revision,
        chunks,
        anchors,
        wikilinks,
    })
}

/// Keeps each chunk within one heading so its date applies to every line.
fn split_body(lines: &LineMap<'_>, first: usize, event: Option<i64>) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut start = first;
    let mut last = first;
    let mut words = 0;
    for index in first..lines.lines.len() {
        let line = lines.slice_lines(index, index);
        let count = text::split(line).count();
        // Blank lines separate paragraphs but only belong inside a passage.
        if count == 0 {
            continue;
        }
        if words == 0 {
            start = index;
        }
        let soft_break = words >= TARGET_WORDS && (last + 1 < index || is_turn(line));
        let boundary = !lines.same_section(start, index) || soft_break;
        let full = words + count > MAX_WORDS || lines.slice_lines(start, index).len() > MAX_BYTES;
        if start < index && (boundary || full) {
            append_body(&mut chunks, lines, start, last, event);
            (start, words) = if boundary {
                (index, 0)
            } else {
                overlap(lines, start, last, index, count)
            };
        }
        last = index;
        words += count;
    }
    if words > 0 {
        append_body(&mut chunks, lines, start, last, event);
    }
    chunks
}

/// Returns the next passage's starting line and the number of words it
/// reuses. Both limits leave room for the incoming line.
fn overlap(
    lines: &LineMap<'_>,
    first: usize,
    last: usize,
    next: usize,
    next_words: usize,
) -> (usize, usize) {
    let next_line = lines.lines[next];
    let next_bytes = next_line.decoded_end - next_line.decoded_start;
    let byte_limit = OVERLAP_BYTES.min(MAX_BYTES.saturating_sub(next_bytes));
    let word_limit = OVERLAP_WORDS.min(MAX_WORDS.saturating_sub(next_words));
    let mut start = next;
    let mut words = 0;
    // Excluding the first line ensures each passage starts farther along.
    for index in (first + 1..=last).rev() {
        if next_line.decoded_start - lines.lines[index].decoded_start > byte_limit {
            break;
        }
        let count = text::split(lines.slice_lines(index, index)).count();
        if count == 0 {
            continue;
        }
        if words + count > word_limit {
            break;
        }
        start = index;
        words += count;
    }
    (start, words)
}

/// Indexes each searchable field once, at its source location and page date.
/// A filename is searchable even on an empty page, but has no source bytes.
fn append_fields(
    chunks: &mut Vec<Chunk>,
    lines: &LineMap<'_>,
    frontmatter: Option<&Frontmatter>,
    path: &RelativePath,
    event_us: Option<i64>,
) {
    let stem = PurePath::stem_of(path.as_str());
    let name = frontmatter.and_then(|fm| fm.name().ok().flatten());
    let title = frontmatter.and_then(|fm| fm.title().ok());
    let mut add = |field, text: String, span| {
        chunks.push(Chunk {
            span,
            heading: String::new(),
            heading_span: None,
            event_us,
            field: Some(field),
            text,
        });
    };
    if name.as_deref() != Some(stem) && title.as_deref() != Some(stem) {
        add("title", stem.to_owned(), SourceSpan::FILENAME);
    }
    let Some(fm) = frontmatter else { return };
    let desc = fm.desc().ok().flatten().map(Cow::into_owned);
    let tags = fm.read_field("tags").ok().flatten().map(Cow::into_owned);
    let name = name.filter(|name| Some(name) != title.as_ref());
    for (key, value) in [
        ("title", title),
        ("name", name),
        ("desc", desc),
        ("tags", tags),
    ] {
        let Some(text) = value.filter(|value| !value.is_empty()) else {
            continue;
        };
        let Some(span) = fm
            .field_span(key)
            .and_then(|range| lines.span_for_field(range))
        else {
            continue;
        };
        let field = if key == "name" { "title" } else { key };
        add(field, text, span);
    }
}

/// A multi-line chunk fits by construction. A single oversized line has
/// no embedded line endings, so its offsets translate directly to raw bytes.
fn append_body(
    chunks: &mut Vec<Chunk>,
    lines: &LineMap<'_>,
    first: usize,
    last: usize,
    event: Option<i64>,
) {
    let content = lines.slice_lines(first, last);
    let span = lines.span_for_lines(first, last);
    let heading = lines.heading_for_line(first);
    let event_us = heading.and_then(HeadingRecord::timestamp).or(event);
    // Each chunk indexes its enclosing heading, including those starting
    // far below it. A heading-only hit cites that line in the original file.
    let (heading, heading_span) = if let Some(heading) = heading {
        let line = heading.line_number - 1;
        let source = lines.slice_lines(line, line);
        let text = &source[..source.floor_char_boundary(MAX_BYTES)];
        (text, Some(lines.span_for_lines(line, line)))
    } else {
        ("", None)
    };
    let mut offset = 0;
    while offset < content.len() {
        let mut end = content.floor_char_boundary((offset + MAX_BYTES).min(content.len()));
        // Keep a term searchable across a byte boundary. Only a term that
        // fills the whole window has to split at a character boundary.
        if end < content.len()
            && let Some((_, tail)) =
                content[offset..end].rsplit_once(|ch| unicode::WHITESPACE.contains(ch))
        {
            end -= tail.len();
        }
        chunks.push(Chunk {
            span: SourceSpan {
                byte_start: span.byte_start + offset as u64,
                byte_end: if end == content.len() {
                    span.byte_end
                } else {
                    span.byte_start + end as u64
                },
                line_start: span.line_start,
                line_end: span.line_end,
            },
            heading: heading.to_owned(),
            heading_span,
            event_us,
            field: None,
            text: content[offset..end].to_owned(),
        });
        offset = end;
    }
}

fn is_turn(line: &str) -> bool {
    let line = text::lower(text::strip(line));
    [
        "system:",
        "from:",
        "user:",
        "**user**",
        "assistant:",
        "**assistant**",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix))
}
