//! Turn an indexed page into passages with original byte and line spans.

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
use crate::evidence::LineMap;
use crate::evidence::SourceSpan;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::search::page_meta;
use crate::settings::TimestampPolicy;

/// Prefer paragraph or turn boundaries after 160 words. At 256 words
/// carry up to 48 words from the preceding lines of the same section.
const TARGET: usize = 160;
const MAX_WORDS: usize = 256;
const OVERLAP: usize = 48;

/// Split even a single long line at a UTF-8 character boundary.
const MAX_BYTES: usize = 32 * 1024;

/// Cap overlapping bytes at the same fraction as overlapping words.
const OVERLAP_BYTES: usize = MAX_BYTES * OVERLAP / MAX_WORDS;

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
    pub(super) digest: [u8; 32],
    pub(super) event_us: Option<i64>,
    pub(super) created_us: Option<i64>,
    pub(super) updated_us: Option<i64>,
    pub(super) revision: RevisionSpec,
    pub(super) chunks: Vec<Chunk>,
    pub(super) anchors: Vec<ExtractedAnchor>,
    pub(super) wikilinks: Vec<ExtractedWikilink>,
}

/// Read once through the same link and regular-file checks as page search.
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
    let (meta, dates) = page_meta(relative.as_str(), frontmatter.as_ref(), policy);
    let revision = extract_revision_spec(frontmatter.as_ref());
    let mut chunks = split(&lines, first, dates.event_at);
    append_fields(
        &mut chunks,
        &lines,
        frontmatter.as_ref(),
        relative,
        dates.event_at,
    );
    let (anchors, wikilinks) = extract_anchors(body, &lines.lines[first..], MAX_BYTES);

    Ok(Page {
        title: meta.title,
        digest: Sha256::digest(&raw).into(),
        event_us: dates.event_at,
        created_us: dates.created_at,
        updated_us: dates.updated_at,
        revision,
        chunks,
        anchors,
        wikilinks,
    })
}

/// Keep each chunk within a single heading so its time applies to every line.
fn split(lines: &LineMap<'_>, first: usize, event: Option<i64>) -> Vec<Chunk> {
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
        let new_heading =
            lines.lines[start].enclosing_heading != lines.lines[index].enclosing_heading;
        let soft_break = words >= TARGET && (last + 1 < index || is_turn(line));
        let full = words + count > MAX_WORDS || lines.slice_lines(start, index).len() > MAX_BYTES;
        if start < index && (new_heading || soft_break || full) {
            append(&mut chunks, lines, start, last, event);
            let previous = start;
            start = index;
            words = 0;
            if !new_heading && !soft_break {
                for back in (previous + 1..=last).rev() {
                    let bytes = lines.lines[index].decoded_start - lines.lines[back].decoded_start;
                    if bytes > OVERLAP_BYTES || bytes + line.len() > MAX_BYTES {
                        break;
                    }
                    let extra = text::split(lines.slice_lines(back, back)).count();
                    if extra == 0 {
                        continue;
                    }
                    if words + extra > OVERLAP || words + extra + count > MAX_WORDS {
                        break;
                    }
                    words += extra;
                    start = back;
                }
            }
        }
        last = index;
        words += count;
    }
    if words > 0 {
        append(&mut chunks, lines, start, last, event);
    }
    chunks
}

/// Index each searchable field once, at its source location and page date.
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
        add(
            "title",
            stem.to_owned(),
            SourceSpan {
                byte_start: 0,
                byte_end: 0,
                line_start: 1,
                line_end: 1,
            },
        );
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
        let Some(range) = fm.field_span(key) else {
            continue;
        };
        let Some(first) = lines.line_index_for_decoded_offset(range.start) else {
            continue;
        };
        let Some(last) = lines.line_index_for_decoded_offset(range.end - 1) else {
            continue;
        };
        let field = if key == "name" { "title" } else { key };
        add(field, text, lines.span_for_lines(first, last));
    }
}

/// A multi-line chunk fits by construction. A single oversized line has
/// no embedded line endings, so its offsets translate directly to raw bytes.
fn append(
    chunks: &mut Vec<Chunk>,
    lines: &LineMap<'_>,
    first: usize,
    last: usize,
    event: Option<i64>,
) {
    let content = lines.slice_lines(first, last);
    let span = lines.span_for_lines(first, last);
    let heading = lines.heading_for_line(first);
    let event_us = heading
        .and_then(|h| h.date.as_ref().map(|(_, time)| *time))
        .or(event);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_keep_exact_byte_offsets_and_section_dates() -> anyhow::Result<()> {
        let body = format!(
            "{} walrus {}",
            "a".repeat(MAX_BYTES - 4),
            "色".repeat(20_000)
        );
        let raw = format!("\r\n## 2026-01-01\r\n{body}\r\n## 2026-02-01\r\nnext");
        let lines = LineMap::from_raw_bytes(raw.as_bytes()).expect("valid UTF-8");
        let chunks = split(&lines, 0, None);
        let mut recovered = String::new();
        for chunk in &chunks {
            let start = usize::try_from(chunk.span.byte_start)?;
            let end = usize::try_from(chunk.span.byte_end)?;
            assert_eq!(raw[start..end].replace("\r\n", "\n"), chunk.text);
            if chunk.span.line_start == 3 {
                recovered.push_str(&chunk.text);
                assert!(chunk.event_us.is_some());
                assert_eq!(chunk.event_us, chunks[0].event_us);
            }
        }
        assert_eq!(recovered, body);
        assert!(chunks.iter().any(|chunk| chunk.text.contains("walrus")));
        assert_ne!(
            chunks.last().expect("next section").event_us,
            chunks[0].event_us
        );
        Ok(())
    }
}
