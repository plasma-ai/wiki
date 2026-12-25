//! Entity mentions, wikilinks, revisions and topics for passage search and maps.

use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ops::Range;

use wiki_format::CommentBlock;
use wiki_format::FieldValue;
use wiki_format::Frontmatter;
use wiki_format::ScalarStyle;
use wiki_format::ScalarTag;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::evidence::LineRecord;
use crate::evidence::is_closing_fence;
use crate::evidence::opening_fence;
use crate::lint;

mod mentions;
mod topics;

pub(crate) use crate::anchors::topics::extract_topic_terms;

/// Entity categories in the order used to sort mentions on a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum AnchorKind {
    /// Explicit Markdown wikilink (`[[target]]` or `[[target|alias]]`).
    Wikilink,
    /// Email address (`alice@example.com`).
    Email,
    /// Social or operational handle (`@oncall-eng`).
    Handle,
    /// Hyphenated or underscored technical identifier (`service-router`).
    Identifier,
    /// Ticket or issue identifier (`PROJ-1234`, `INC-902`).
    Ticket,
    /// Multi-word proper-name phrase (`Sarah Chen`, `Project Phoenix`).
    Proper,
}

impl AnchorKind {
    /// Returns the stable machine-readable kind name stored in `entities.kind`.
    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Wikilink => "wikilink",
            Self::Email => "email",
            Self::Handle => "handle",
            Self::Identifier => "identifier",
            Self::Ticket => "ticket",
            Self::Proper => "proper",
        }
    }
}

/// All occurrences of one entity on a physical line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtractedAnchor {
    /// Entity category.
    pub(crate) kind: AnchorKind,
    /// Normalized lookup key (NFC lowercase).
    pub(crate) normalized: String,
    /// Original display spelling.
    pub(crate) display: String,
    /// 1-based physical line number inside the source file.
    pub(crate) line: usize,
    /// Original byte ranges used to locate this name in body chunks.
    pub(crate) occurrences: Vec<Range<u64>>,
}

/// One wikilink discovered in page prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtractedWikilink {
    /// Target page path (fragment `#...` stripped).
    pub(crate) page_target: String,
    /// Original byte range used to locate this link in body chunks.
    pub(crate) bytes: Range<u64>,
}

/// Explicit revision-chain metadata read from page frontmatter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RevisionSpec {
    /// Stable logical identifier for this memory/document version (`memory_id`).
    pub(crate) memory_id: Option<String>,
    /// Explicit list of older `memory_id` values superseded by this page.
    pub(crate) supersedes: Vec<String>,
}

/// Trims surrounding whitespace, normalizes to NFC and lowercases the result.
#[must_use]
pub(crate) fn normalize_entity_name(value: &str) -> String {
    let nfc = unicode::nfc(text::strip(value));
    text::lower(&nfc)
}

/// Reads a page's revision ID and the IDs it supersedes.
#[must_use]
pub(crate) fn extract_revision_spec(frontmatter: Option<&Frontmatter>) -> RevisionSpec {
    let Some(frontmatter) = frontmatter else {
        return RevisionSpec::default();
    };
    // A quoted or explicitly string-tagged "null" is still a valid ID.
    let field = |key| match frontmatter.block().field(key) {
        Some(FieldValue::Scalar(value)) if value.tag == ScalarTag::Null.as_str() => None,
        field => field,
    };
    let memory_id = match field("memory_id") {
        Some(FieldValue::Scalar(value)) => Some(text::strip(&value.text)),
        _ => None,
    }
    .filter(|id| !id.is_empty())
    .map(str::to_owned);
    // Only a plain scalar is shorthand for comma-separated IDs. Quoted
    // scalars and sequence items can contain commas of their own.
    let supersedes = match field("supersedes") {
        Some(FieldValue::Scalar(value)) if value.style == ScalarStyle::Plain => {
            revision_ids(value.text.split(','))
        }
        Some(FieldValue::Scalar(value)) => revision_ids([value.text.as_str()]),
        Some(FieldValue::Collection) => {
            let ids = frontmatter
                .scalar_sequence("supersedes")
                .unwrap_or_default();
            revision_ids(ids.iter().map(String::as_str))
        }
        None => Vec::new(),
    };
    RevisionSpec {
        memory_id,
        supersedes,
    }
}

/// Keeps each nonempty ID once in its original order.
fn revision_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    ids.into_iter()
        .map(text::strip)
        .filter(|id| !id.is_empty() && seen.insert(*id))
        .map(str::to_owned)
        .collect()
}

/// Extracts one mention per entity per line and one edge per page link.
///
/// Transcript fences (bare tildes or `~~~text`) still yield tickets and names.
/// Only prose contributes wikilinks.
#[must_use]
pub(crate) fn extract_anchors(
    body: &str,
    records: &[LineRecord],
    max_bytes: usize,
) -> (Vec<ExtractedAnchor>, Vec<ExtractedWikilink>) {
    let mut anchors = Vec::new();
    let mut wikilinks = Vec::new();
    let mut fence: Option<(u8, usize, bool)> = None;
    let mut in_comment = CommentBlock::for_mask(body);

    let (masked, suppressed) = lint::link_prose(body);
    let columns = LazyCell::new(|| wiki_format::prose_columns(body));
    let lines = text::split_lines(body).zip(masked.split('\n'));
    for (offset, (raw, prose)) in lines.enumerate() {
        let source = &records[offset];
        let line = if let Some((marker, length, transcript)) = fence {
            if is_closing_fence(raw, marker, length) {
                fence = None;
                continue;
            }
            if !transcript {
                continue;
            }
            raw
        } else if !in_comment(offset, raw)
            && let Some((marker, length)) = opening_fence(raw)
        {
            let trimmed = raw.trim_start_matches(' ');
            let info = text::lower(text::strip(&trimmed[length..]));
            let transcript = marker == b'~' && (info == "text" || info.is_empty());
            fence = Some((marker, length, transcript));
            continue;
        } else {
            prose
        };
        // A no-lint region can contain either end of a fence.
        if suppressed.contains(&(offset + 1)) {
            continue;
        }

        let split = raw.len() > max_bytes;
        let source_byte = |column| {
            let column = if raw.len() == line.len() {
                column
            } else {
                columns(offset, column)
            };
            source.raw_start + column as u64
        };
        // Keep the first spelling on this line and sort by kind and name.
        let mut by_name = BTreeMap::new();
        for mention in mentions::wikilinks(prose).chain(mentions::entities(line)) {
            // A split line can span chunks. Map the last included byte so
            // a hidden comment just after the match stays outside its span.
            let bytes = if split {
                source_byte(mention.bytes.start)..source_byte(mention.bytes.end - 1) + 1
            } else {
                source.raw_start..source.raw_end
            };
            if let Some(target) = mention.page_target {
                wikilinks.push(ExtractedWikilink {
                    page_target: target.to_owned(),
                    bytes: bytes.clone(),
                });
            }

            let key = (mention.kind, normalize_entity_name(mention.display));
            let (_, occurrences) = by_name
                .entry(key)
                .or_insert_with(|| (mention.display.to_owned(), Vec::with_capacity(1)));
            if split || occurrences.is_empty() {
                occurrences.push(bytes);
            }
        }
        for ((kind, normalized), (display, occurrences)) in by_name {
            anchors.push(ExtractedAnchor {
                kind,
                normalized,
                display,
                line: source.number,
                occurrences,
            });
        }
    }
    (anchors, wikilinks)
}
