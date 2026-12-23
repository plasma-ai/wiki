//! Turn an indexed page into passages with original byte and line spans.

use std::borrow::Cow;
use std::path::Path;

use sha2::Digest as _;
use sha2::Sha256;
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

/// Prefer paragraph or turn boundaries after 160 words. At 256 words
/// carry up to 48 words from the preceding lines of the same section.
const TARGET: usize = 160;
const MAX_WORDS: usize = 256;
const OVERLAP: usize = 48;

/// Split even a single long line at a UTF-8 character boundary.
const MAX_BYTES: usize = 32 * 1024;

pub(super) struct Chunk {
    pub(super) span: SourceSpan,
    pub(super) heading: String,
    pub(super) heading_line: Option<usize>,
    pub(super) event_us: Option<i64>,
    pub(super) role: Option<&'static str>,
    pub(super) text: String,
}

pub(super) struct Page {
    pub(super) title: String,
    pub(super) tags: String,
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
pub(super) fn extract(root: &Path, relative: &RelativePath) -> Result<Page, ReadError> {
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
    let (meta, dates) = page_meta(relative.as_str(), frontmatter.as_ref());
    let tags = frontmatter
        .as_ref()
        .and_then(|fm| fm.read_field("tags").ok().flatten())
        .map(Cow::into_owned)
        .unwrap_or_default();
    let revision = extract_revision_spec(frontmatter.as_ref());
    let chunks = split(&lines, first, dates.event_at);
    let (anchors, wikilinks) = extract_anchors(body, first + 1);

    Ok(Page {
        title: meta.title,
        tags,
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
    let mut words = 0;
    for index in first..lines.lines.len() {
        let line = lines.slice_lines(index, index);
        let count = text::split(line).count();
        let new_heading =
            lines.lines[start].enclosing_heading != lines.lines[index].enclosing_heading;
        let soft_break = words >= TARGET && (count == 0 || is_turn(line));
        let full = words + count > MAX_WORDS || lines.slice_lines(start, index).len() > MAX_BYTES;
        if start < index && (new_heading || soft_break || full) {
            append(&mut chunks, lines, start, index - 1, event);
            let previous = start;
            start = index;
            words = 0;
            if !new_heading && !soft_break {
                while start > previous + 1 {
                    let next = words + text::split(lines.slice_lines(start - 1, start - 1)).count();
                    if next > OVERLAP
                        || next + count > MAX_WORDS
                        || lines.slice_lines(start - 1, index).len() > MAX_BYTES
                    {
                        break;
                    }
                    words = next;
                    start -= 1;
                }
            }
        }
        words += count;
    }
    if start < lines.lines.len() {
        append(&mut chunks, lines, start, lines.lines.len() - 1, event);
    }
    // An empty body can still match a title or a tag.
    if chunks.is_empty() {
        let end = lines.lines.last().map_or(0, |line| line.raw_end);
        chunks.push(Chunk {
            span: SourceSpan {
                byte_start: end,
                byte_end: end,
                line_start: first + 1,
                line_end: first + 1,
            },
            heading: String::new(),
            heading_line: None,
            event_us: event,
            role: None,
            text: String::new(),
        });
    }
    chunks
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
    if text::strip(content).is_empty() {
        return;
    }
    let span = lines.span_for_lines(first, last);
    let heading = lines.heading_for_line(first);
    let event_us = heading
        .and_then(|h| h.date.as_ref().map(|(_, time)| *time))
        .or(event);
    let role = text::split_lines(content).take(4).find_map(speaker);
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
            heading: heading.map_or_else(String::new, |h| {
                h.text[..h.text.floor_char_boundary(MAX_BYTES)].to_owned()
            }),
            heading_line: heading.map(|h| h.line_number),
            event_us,
            role,
            text: content[offset..end].to_owned(),
        });
        offset = end;
    }
}

/// The speaker of a labeled conversation turn.
fn speaker(line: &str) -> Option<&'static str> {
    let line = text::lower(text::strip(line));
    if line.starts_with("user:") || line.starts_with("**user**") {
        Some("user")
    } else if line.starts_with("assistant:") || line.starts_with("**assistant**") {
        Some("assistant")
    } else {
        None
    }
}

fn is_turn(line: &str) -> bool {
    let line = text::lower(text::strip(line));
    line.starts_with("system:") || line.starts_with("from:") || speaker(&line).is_some()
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
