//! Deterministic entity, wikilink, revision, and topic extraction for
//! structural retrieval and derived-cache maps.

use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::LazyLock;

use wiki_format::CommentBlock;
use wiki_format::FieldValue;
use wiki_format::Frontmatter;
use wiki_format::ScalarStyle;
use wiki_format::ScalarTag;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::evidence::LineRecord;
use crate::evidence::is_closing_fence;
use crate::evidence::opening_fence;
use crate::lint;

/// Structural entity category extracted deterministically from page text.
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

/// One entity anchor mention found on a 1-based physical line of a page.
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

/// Email address matcher.
static EMAIL_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b",
        Flags::default(),
    )
    .expect("email regex should compile")
});

/// Handle matcher (`@username`, preceded by start-of-line or whitespace/punctuation).
static HANDLE_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r"(?:^|[\s(\[,;:])(@[A-Za-z][A-Za-z0-9_-]{2,31})\b",
        Flags::default(),
    )
    .expect("handle regex should compile")
});

/// Ticket / project code matcher (`PROJ-123`, `INC-902`, `PR-249`).
static TICKET_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\b[A-Z]{2,8}-[0-9]{1,6}\b", Flags::default())
        .expect("ticket regex should compile")
});

/// Hyphenated/underscored technical identifier (`service-router`, `api_v2`).
static IDENTIFIER_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\b[a-z][a-z0-9]*(?:[-_][a-z0-9]+)+\b", Flags::default())
        .expect("identifier regex should compile")
});

/// Multi-word Title-Case proper name sequence (`Sarah Chen`, `Project Phoenix`).
static PROPER_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r"\b[A-Z][a-z]{2,}(?: [A-Z][a-z]{2,}){1,2}\b",
        Flags::default(),
    )
    .expect("proper-name regex should compile")
});

/// Common sentence-initial capitalized words excluded from proper-name anchors.
const PROPER_STOP_LEADING: &[&str] = &[
    "after", "all", "also", "and", "any", "are", "because", "before", "between", "both", "but",
    "can", "could", "did", "does", "during", "each", "for", "from", "had", "has", "have", "here",
    "how", "however", "into", "just", "last", "many", "may", "might", "more", "most", "must",
    "never", "next", "not", "now", "one", "only", "other", "our", "over", "please", "same",
    "should", "since", "some", "still", "such", "than", "that", "the", "their", "them", "then",
    "there", "these", "they", "this", "those", "through", "two", "under", "until", "very", "was",
    "were", "what", "when", "where", "which", "while", "who", "why", "will", "with", "would",
    "yes", "you", "your",
];

/// Topic stopwords excluded from `wiki map --topics` scoring.
const TOPIC_STOPWORDS: &[&str] = &[
    "about",
    "after",
    "again",
    "against",
    "all",
    "also",
    "and",
    "any",
    "are",
    "around",
    "because",
    "been",
    "before",
    "being",
    "below",
    "between",
    "both",
    "but",
    "can",
    "could",
    "did",
    "does",
    "doing",
    "done",
    "down",
    "during",
    "each",
    "even",
    "every",
    "few",
    "for",
    "from",
    "further",
    "get",
    "got",
    "had",
    "has",
    "have",
    "having",
    "her",
    "here",
    "hers",
    "herself",
    "him",
    "himself",
    "his",
    "how",
    "into",
    "its",
    "itself",
    "just",
    "know",
    "like",
    "make",
    "many",
    "may",
    "might",
    "more",
    "most",
    "much",
    "must",
    "need",
    "new",
    "not",
    "now",
    "off",
    "once",
    "one",
    "only",
    "other",
    "our",
    "ours",
    "out",
    "over",
    "own",
    "please",
    "really",
    "right",
    "said",
    "same",
    "see",
    "she",
    "should",
    "since",
    "some",
    "still",
    "such",
    "sure",
    "take",
    "than",
    "thanks",
    "that",
    "the",
    "their",
    "theirs",
    "them",
    "themselves",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "things",
    "think",
    "this",
    "those",
    "through",
    "time",
    "today",
    "too",
    "two",
    "under",
    "until",
    "use",
    "used",
    "using",
    "very",
    "want",
    "was",
    "way",
    "well",
    "were",
    "what",
    "when",
    "where",
    "which",
    "while",
    "who",
    "whom",
    "why",
    "will",
    "with",
    "without",
    "work",
    "would",
    "yeah",
    "yes",
    "you",
    "your",
    "yours",
];

/// Normalizes an entity name through Unicode NFC and Python-compatible
/// lowercasing while collapsing surrounding whitespace.
#[must_use]
pub(crate) fn normalize_entity_name(value: &str) -> String {
    let nfc = unicode::nfc(text::strip(value));
    text::lower(&nfc)
}

/// Extracts explicit revision metadata (`memory_id`, `supersedes`)
/// from frontmatter.
#[must_use]
pub(crate) fn extract_revision_spec(frontmatter: Option<&Frontmatter>) -> RevisionSpec {
    let Some(fm) = frontmatter else {
        return RevisionSpec::default();
    };
    // A quoted or explicitly string-tagged "null" is still a valid ID.
    let field = |key| match fm.block().field(key) {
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
    let ids = match field("supersedes") {
        Some(FieldValue::Scalar(value)) if value.style == ScalarStyle::Plain => {
            value.text.split(',').map(str::to_owned).collect()
        }
        Some(FieldValue::Scalar(value)) => vec![value.text.clone()],
        Some(FieldValue::Collection) => fm.scalar_sequence("supersedes").unwrap_or_default(),
        None => Vec::new(),
    };
    let mut seen = BTreeSet::new();
    let supersedes = ids
        .iter()
        .map(|id| text::strip(id))
        .filter(|id| !id.is_empty() && seen.insert(*id))
        .map(str::to_owned)
        .collect();
    RevisionSpec {
        memory_id,
        supersedes,
    }
}

/// Extracts deterministic entity anchors and wikilinks from a page's body
/// lines with their original source locations.
///
/// Respects normal Markdown code fences (` ``` `) while keeping `~~~~text` /
/// `~~~text` transcript containers searchable so archived logs yield anchors.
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
    for (offset, (line, prose)) in lines.enumerate() {
        let source = &records[offset];
        // Transcript containers still yield tickets and names. Only prose
        // contributes wikilinks, even inside an archived conversation.
        if let Some((fence_char, fence_len, is_transcript)) = fence {
            if is_closing_fence(line, fence_char, fence_len) {
                fence = None;
                continue;
            }
            if !is_transcript {
                continue;
            }
        } else if !in_comment(offset, line)
            && let Some((fence_char, fence_len)) = opening_fence(line)
        {
            let trimmed = line.trim_start_matches(' ');
            let info = text::lower(text::strip(&trimmed[fence_len..]));
            let is_transcript = fence_char == b'~' && (info == "text" || info.is_empty());
            fence = Some((fence_char, fence_len, is_transcript));
            continue;
        }

        let split = line.len() > max_bytes;
        let line = if fence.is_some() { line } else { prose };
        // Examples in no-lint regions contribute neither mentions nor links.
        if suppressed.contains(&(offset + 1)) {
            continue;
        }

        // Only a hard split can place parts of a line in different chunks.
        // Inline code and comments shorten the prose we search.
        let bytes = |range: Range<usize>| {
            if !split {
                return source.raw_start..source.raw_end;
            }
            let byte = |column| {
                let column = if line.len() == source.decoded_end - source.decoded_start {
                    column
                } else {
                    columns(offset, column)
                };
                source.raw_start + column as u64
            };
            byte(range.start)..byte(range.end - 1) + 1
        };

        // Keep the first spelling of each entity on this line. The map
        // orders mentions by kind and name regardless of encounter order.
        let mut mentions = BTreeMap::new();
        let mut record = |kind, display: &str, range| {
            let (_, occurrences) = mentions
                .entry((kind, normalize_entity_name(display)))
                .or_insert_with(|| (display.to_owned(), Vec::with_capacity(1)));
            if split || occurrences.is_empty() {
                occurrences.push(range);
            }
        };

        for matched in lint::WIKILINK.finditer(prose) {
            // Lint diagnoses unfinished links too. Only follow closed ones.
            if !prose[matched.end()..].starts_with("]]") {
                continue;
            }
            let written = matched.get(1).expect("a wikilink should have a target");
            let (_, page_target, anchor) = lint::wikilink_parts(written);
            if page_target.contains('[') || page_target.is_empty() && anchor.is_empty() {
                continue;
            }
            let display = matched
                .get(2)
                .map(text::strip)
                .filter(|s| !s.is_empty())
                .unwrap_or(if page_target.is_empty() {
                    anchor
                } else {
                    page_target
                });
            let range = bytes(matched.start()..matched.end() + 2);
            if !page_target.is_empty() {
                wikilinks.push(ExtractedWikilink {
                    page_target: page_target.to_owned(),
                    bytes: range.clone(),
                });
            }
            record(AnchorKind::Wikilink, display, range);
        }

        // Word boundaries can require backtracking on Unicode input. When
        // a line exhausts the engine's stack, keep the mentions found so far.
        for (kind, pattern) in [
            (AnchorKind::Email, &*EMAIL_RE),
            (AnchorKind::Handle, &*HANDLE_RE),
            (AnchorKind::Ticket, &*TICKET_RE),
            (AnchorKind::Identifier, &*IDENTIFIER_RE),
            (AnchorKind::Proper, &*PROPER_RE),
        ] {
            for matched in pattern.try_finditer(line).map_while(Result::ok) {
                // Only the handle pattern captures a group, to omit the
                // preceding delimiter from the displayed name.
                let range = matched.span(1).unwrap_or_else(|| matched.range());
                let display = &line[range.clone()];
                if kind == AnchorKind::Identifier && display.len() < 4 {
                    continue;
                }
                if kind == AnchorKind::Proper {
                    let first = display.split(' ').next().unwrap_or_default();
                    if PROPER_STOP_LEADING
                        .binary_search(&text::lower(first).as_str())
                        .is_ok()
                    {
                        continue;
                    }
                }
                record(kind, display, bytes(range));
            }
        }
        for ((kind, normalized), (display, occurrences)) in mentions {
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

/// Tokenizes content keywords from `source` for corpus-weighted topic maps.
#[must_use]
pub(crate) fn extract_topic_terms(source: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for raw in text::split(source) {
        let cleaned = text::lower(raw.trim_matches(|ch: char| !unicode::ALNUM.contains(ch)));
        if text::len(&cleaned) < 3 || cleaned.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if TOPIC_STOPWORDS.binary_search(&cleaned.as_str()).is_ok() {
            continue;
        }
        terms.push(cleaned);
    }
    terms
}

#[cfg(test)]
mod tests {
    use super::extract_anchors;
    use super::extract_revision_spec;
    use super::extract_topic_terms;
    use crate::evidence::LineMap;

    /// Checks that anchors retain their physical lines and skip fenced code.
    #[test]
    fn extracts_prose_and_transcript_anchors() {
        let body = "\
See [[teams/platform#ops|Platform Team]] and contact alice@example.com or @oncall-eng.\n\
Ticket PROJ-1234 tracks service-router retirement led by Sarah Chen.\n\
~~~python\n\
# ignored-ident and FAKE-999 inside code fence\n\
~~~\n\
~~~~text\n\
Inside transcript container: service-router and INC-902.\n\
~~~~\n";
        let raw = format!("\n\n\n\n{body}");
        let lines = LineMap::from_raw_bytes(raw.as_bytes()).expect("UTF-8");
        let (anchors, links) = extract_anchors(body, &lines.lines[4..], usize::MAX);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].page_target, "teams/platform");
        assert_eq!(links[0].bytes.start, lines.lines[4].raw_start);
        let mentions: Vec<_> = anchors
            .iter()
            .map(|a| (a.line, a.kind.as_str(), a.normalized.as_str()))
            .collect();
        for expected in [
            (5, "wikilink", "platform team"),
            (5, "email", "alice@example.com"),
            (5, "handle", "@oncall-eng"),
            (6, "ticket", "proj-1234"),
            (6, "identifier", "service-router"),
            (6, "proper", "sarah chen"),
            (11, "ticket", "inc-902"),
        ] {
            assert!(mentions.contains(&expected), "{expected:?}");
        }
        assert!(!mentions.iter().any(|&(line, _, _)| line == 8));
    }

    /// Checks that spelling variants share an anchor without losing link targets.
    #[test]
    fn keeps_the_first_alias_on_each_line() {
        let body = "[[a|Café]] [[b|CAFE\u{301}]] 2024-03-17 a-b\n[[#local]] [[bad[x]] [[   ]]";
        let lines = LineMap::from_raw_bytes(body.as_bytes()).expect("UTF-8");
        let (anchors, links) = extract_anchors(body, &lines.lines, usize::MAX);
        assert_eq!(links.len(), 2);
        assert_eq!(anchors.len(), 2);
        assert_eq!(anchors[0].display, "Café");
        assert_eq!(anchors[0].normalized, "café");
        assert_eq!(anchors[1].normalized, "#local");
    }

    /// Checks that scalar and sequence revision IDs survive frontmatter parsing.
    #[test]
    fn reads_revision_metadata() {
        for (value, expected) in [
            ("'m,1'", vec!["m,1"]),
            ("[\"m,1\", 'm - 2']", vec!["m,1", "m - 2"]),
            ("\n  - 'm,1'\n  - \"m\\u00202\"", vec!["m,1", "m 2"]),
            ("[m1, [m2]]", vec![]),
            ("{name: m1}", vec![]),
            ("-m1", vec!["-m1"]),
            ("m1, m2", vec!["m1", "m2"]),
            ("['m1', \"m2\", m1]", vec!["m1", "m2"]),
            ("\n  - m1 # initial draft\n  - m2", vec!["m1", "m2"]),
        ] {
            let page = format!("---\nmemory_id: m3\nsupersedes: {value}\n---\nbody\n");
            let (fm, _) = wiki_format::parse_page(&page);
            let revision = extract_revision_spec(fm.as_ref());
            assert_eq!(revision.memory_id.as_deref(), Some("m3"));
            assert_eq!(revision.supersedes, expected, "{value}");
        }
    }

    /// Checks that topic length counts Unicode characters and omits stopwords.
    #[test]
    fn filters_topic_terms() {
        assert_eq!(
            extract_topic_terms("The 2024 télémétrie ça is 99 fast!"),
            ["télémétrie", "fast"]
        );
    }
}
