//! Search evidence, its original source coordinates and FTS5 highlights.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

use serde::Serialize;

use crate::temporal::ResolvedDate;

mod body;
mod budget;
mod conversation;
mod source;

pub(crate) use body::extract_body_passages;
pub(crate) use budget::clip_around;
pub use budget::enforce_byte_budget;
pub(crate) use conversation::ConversationEvidence;
pub(crate) use conversation::ConversationOptions;
pub(crate) use conversation::ConversationTerm;
pub(crate) use conversation::build_conversation_passages;
pub(crate) use source::HeadingRecord;
pub(crate) use source::HeadingTracker;
pub(crate) use source::LineMap;
pub(crate) use source::LineRecord;
pub(crate) use source::is_closing_fence;
pub(crate) use source::opening_fence;
pub(crate) use source::parse_atx_heading;

/// Original-file byte and physical-line coordinates of an evidence passage.
///
/// Byte offsets are half-open (`[byte_start, byte_end)`) against the original
/// UTF-8 file on disk (before CRLF normalization). Line numbers are 1-based
/// and inclusive (`line_start..=line_end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SourceSpan {
    /// First physical line number (1-based, inclusive).
    pub line_start: usize,
    /// Last physical line number (1-based, inclusive).
    pub line_end: usize,
    /// Start byte offset in the original file (inclusive).
    pub byte_start: u64,
    /// End byte offset in the original file (exclusive).
    pub byte_end: u64,
}

impl SourceSpan {
    /// A filename match has no source bytes in the page.
    pub(crate) const FILENAME: Self = Self {
        byte_start: 0,
        byte_end: 0,
        line_start: 1,
        line_end: 1,
    };
}

/// Structured page metadata surfaced alongside retrieval evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PageMeta {
    /// Display title (frontmatter `title`/`name` or page stem).
    pub title: String,
    /// Normalized event date (`YYYY-MM-DD`) when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_date: Option<String>,
    /// Event timestamp in UTC microseconds when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_at: Option<i64>,
    /// Document `created` timestamp in UTC microseconds when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    /// Document `updated` timestamp in UTC microseconds when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

impl PageMeta {
    /// Falls back to creation time when the page supplies no event date.
    pub(crate) fn timestamp(&self) -> Option<i64> {
        self.event_at.or(self.created_at)
    }
}

/// One extracted evidence passage within a matching page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    /// Source coordinates in the original file.
    pub span: SourceSpan,
    /// Nearest enclosing Markdown heading text (with leading `#` marks kept).
    pub heading: Option<String>,
    /// 1-based line number of [`Self::heading`].
    pub heading_line: Option<usize>,
    /// Event date associated with this passage (heading date, else page date).
    pub event_date: Option<String>,
    /// Event timestamp in UTC microseconds associated with this passage.
    pub event_at: Option<i64>,
    /// Displayed excerpt or matching metadata field. Clipping preserves
    /// the original source coordinates in [`Self::span`].
    pub text: String,
    /// Byte range of the match in the displayed text, empty for context.
    pub(crate) anchor: Range<usize>,
    /// Indexed field name for a metadata match. The page index calls its
    /// heading column `"headings"`, the passage index `"heading"`.
    pub match_field: Option<String>,
    /// Speaker attribution (`"user"`, `"assistant"`, `"mixed"`, etc.) when
    /// opt-in `--conversation` turn reconstruction is enabled.
    pub role: Option<String>,
    /// Deterministic relative temporal anchors resolved against this passage's
    /// timestamp when `--resolve-dates` is enabled.
    pub resolved_dates: Vec<ResolvedDate>,
}

impl Passage {
    /// Body text and dialogue both inherit the closest dated heading.
    fn from_body(
        span: SourceSpan,
        heading: Option<&HeadingRecord>,
        meta: &PageMeta,
        text: String,
        anchor: Range<usize>,
        role: Option<&str>,
    ) -> Self {
        let (event_date, event_at) = match heading.and_then(|h| h.date.as_ref()) {
            Some((date, time)) => (Some(date.clone()), Some(*time)),
            None => (meta.event_date.clone(), meta.event_at),
        };
        Self {
            span,
            heading: heading.map(|h| h.text.clone()),
            heading_line: heading.map(|h| h.line_number),
            event_date,
            event_at,
            text,
            anchor,
            match_field: None,
            role: role.map(str::to_owned),
            resolved_dates: Vec::new(),
        }
    }
}

/// A ranked page hit carrying metadata and one or more evidence passages.
#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceHit {
    /// Page path below the wiki root, as spelled on disk.
    pub path: String,
    /// Page BM25 or the combined relevance of the best passage, comparable
    /// within one query.
    pub score: f64,
    /// Relevance in `[0.0, 1.0]`. Pages use relative BM25 and term coverage.
    /// Passages use the strongest available score before support penalties.
    pub normalized_score: f64,
    /// Page metadata.
    pub meta: PageMeta,
    /// Extracted evidence passages, best first.
    pub passages: Vec<Passage>,
}

/// FTS5 tokenizes past NUL, but `highlight()` and `snippet()` stop copying at
/// that byte. Use a one-byte separator in the index and cite the original text.
pub(crate) fn fts_text(source: &str) -> Cow<'_, str> {
    if source.contains('\0') {
        Cow::Owned(source.replace('\0', " "))
    } else {
        Cow::Borrowed(source)
    }
}

/// Chooses highlight markers absent from all the columns being highlighted.
#[must_use]
pub(crate) fn choose_sentinels(columns: &[&str]) -> (String, String) {
    // SQLite scans the growing highlight on each append.
    // Prefer the one-byte ASCII start and end of text markers.
    for suffix in 0_u32.. {
        let (start, end) = if suffix == 0 {
            ("\x02".to_owned(), "\x03".to_owned())
        } else {
            (format!("\x02{suffix}:"), format!("\x03{suffix}:"))
        };
        if columns
            .iter()
            .all(|text| !text.contains(&start) && !text.contains(&end))
        {
            return (start, end);
        }
    }
    unreachable!("unbounded sentinel counter should find a collision-free marker")
}

/// Recovers half-open byte ranges in the original text from FTS5 highlights.
#[must_use]
pub(crate) fn locate_highlighted_spans(
    mut highlighted: &str,
    start_sentinel: &str,
    end_sentinel: &str,
) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut offset = 0;
    while let Some((prefix, rest)) = highlighted.split_once(start_sentinel)
        && let Some((matched, suffix)) = rest.split_once(end_sentinel)
    {
        let start = offset + prefix.len();
        offset = start + matched.len();
        spans.push((start, offset));
        highlighted = suffix;
    }
    spans
}

/// Centers a short excerpt on the least repeated match, breaking ties by
/// source order. A frequent subject can otherwise displace the detail.
pub(crate) fn match_anchor(source: &str, matches: &[(usize, usize)]) -> Range<usize> {
    let terms = matches.iter().filter_map(|&(start, end)| {
        let span = start..end;
        Some((source.get(span.clone())?, span))
    });
    let mut counts = BTreeMap::new();
    for (term, _) in terms.clone() {
        *counts.entry(term).or_insert(0_usize) += 1;
    }
    terms
        .min_by_key(|(term, _)| counts[term])
        .map_or(0..0, |(_, span)| span)
}
