//! Deterministic entity, wikilink, revision, and topic extraction for
//! structural retrieval and derived-cache maps.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::sync::LazyLock;

use wiki_format::Frontmatter;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::evidence::is_closing_fence;
use crate::evidence::opening_fence;

/// Structural entity category extracted deterministically from page text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AnchorKind {
    /// Explicit Markdown wikilink (`[[target]]` or `[[target|alias]]`).
    Wikilink,
    /// Email address (`alice@example.com`).
    Email,
    /// Social or operational handle (`@oncall-eng`).
    Handle,
    /// Hyphenated or underscored technical identifier (`legacy-aggregator`).
    Identifier,
    /// Ticket or issue identifier (`PROJ-1234`, `INC-902`).
    Ticket,
    /// Multi-word proper-name phrase (`Sarah Chen`, `Project Phoenix`).
    Proper,
}

impl AnchorKind {
    /// Returns the stable machine-readable kind name stored in `entities.kind`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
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
pub struct ExtractedAnchor {
    /// Entity category.
    pub kind: AnchorKind,
    /// Normalized lookup key (NFC lowercase).
    pub normalized: String,
    /// Original display spelling.
    pub display: String,
    /// 1-based physical line number inside the source file.
    pub line: usize,
}

/// One wikilink discovered in page prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedWikilink {
    /// Target page path (fragment `#...` stripped).
    pub page_target: String,
    /// Display text or alias.
    pub display: String,
    /// 1-based physical line number inside the source file.
    pub line: usize,
}

/// Explicit revision-chain metadata read from page frontmatter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RevisionSpec {
    /// Stable logical identifier for this memory/document version (`memory_id`).
    pub memory_id: Option<String>,
    /// Explicit list of older `memory_id` values superseded by this page.
    pub supersedes: Vec<String>,
    /// Optional monotonic turn/message sequence number.
    pub sequence: Option<i64>,
}

/// Prose wikilink matcher (`[[target]]` or `[[target|alias]]`), matching
/// `lint/links.rs` without importing lint diagnostics.
static WIKILINK_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\[\[([^\]|]+)(?:\|([^\]]+))?\]\]", Flags::default())
        .expect("wikilink regex should compile")
});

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
        r"(?:^|[\s(\[,;:])@([A-Za-z][A-Za-z0-9_-]{2,31})\b",
        Flags::default(),
    )
    .expect("handle regex should compile")
});

/// Ticket / project code matcher (`PROJ-123`, `INC-902`, `PR-249`).
static TICKET_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\b[A-Z]{2,8}-[0-9]{1,6}\b", Flags::default())
        .expect("ticket regex should compile")
});

/// Hyphenated/underscored technical identifier (`legacy-aggregator`, `api_v2`).
static IDENTIFIER_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\b[a-z][a-z0-9]*(?:[-_][a-z0-9]+)+\b", Flags::default())
        .expect("identifier regex should compile")
});

/// Multi-word Title-Case proper name sequence (`Sarah Chen`, `Project Phoenix`).
static PROPER_RE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r"\b([A-Z][a-z]{2,}(?: [A-Z][a-z]{2,}){1,2})\b",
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
pub fn normalize_entity_name(value: &str) -> String {
    let nfc = unicode::nfc(text::strip(value));
    text::lower(&nfc)
}

/// Extracts explicit revision metadata (`memory_id`, `supersedes`, `sequence`)
/// from frontmatter.
#[must_use]
pub fn extract_revision_spec(frontmatter: Option<&Frontmatter>) -> RevisionSpec {
    let Some(fm) = frontmatter else {
        return RevisionSpec::default();
    };
    let memory_id = fm
        .read_field("memory_id")
        .ok()
        .flatten()
        .map(|v| strip_scalar(&v))
        .filter(|v| !v.is_empty());
    let supersedes = fm
        .read_field("supersedes")
        .ok()
        .flatten()
        .map(|raw| parse_supersedes_list(&raw))
        .unwrap_or_default();
    let sequence = fm
        .read_field("sequence")
        .ok()
        .flatten()
        .and_then(|v| strip_scalar(&v).parse::<i64>().ok());
    RevisionSpec {
        memory_id,
        supersedes,
        sequence,
    }
}

/// Extracts deterministic entity anchors and wikilinks from a page's body
/// lines starting at 1-based physical line `body_first_line`.
///
/// Respects normal Markdown code fences (` ``` `) while keeping `~~~~text` /
/// `~~~text` transcript containers searchable so archived logs yield anchors.
#[must_use]
pub fn extract_anchors(
    body: &str,
    body_first_line: usize,
) -> (Vec<ExtractedAnchor>, Vec<ExtractedWikilink>) {
    let mut anchors = Vec::new();
    let mut wikilinks = Vec::new();
    let mut proper_counts: HashMap<String, Vec<(String, usize)>> = HashMap::new();
    let mut fence: Option<(u8, usize, bool)> = None;

    for (offset, line) in text::split_lines(body).enumerate() {
        let line_number = body_first_line + offset;
        if let Some((fence_char, fence_len, is_transcript)) = fence {
            if is_closing_fence(line, fence_char, fence_len) {
                fence = None;
                continue;
            }
            if !is_transcript {
                continue;
            }
        } else if let Some((fence_char, fence_len)) = opening_fence(line) {
            let trimmed = line.trim_start_matches(' ');
            let info = text::lower(text::strip(&trimmed[fence_len..]));
            let is_transcript = fence_char == b'~' && (info == "text" || info.is_empty());
            fence = Some((fence_char, fence_len, is_transcript));
            continue;
        }

        let mut seen_on_line: BTreeSet<(AnchorKind, String)> = BTreeSet::new();

        // 1. Wikilinks
        for matched in WIKILINK_RE.finditer(line) {
            let Some(raw_target) = matched.get(1) else {
                continue;
            };
            let target = text::strip(raw_target);
            if target.is_empty() || target.contains('[') {
                continue;
            }
            let page_target = target.split('#').next().map_or("", text::strip);
            let display = matched
                .get(2)
                .map(text::strip)
                .filter(|s| !s.is_empty())
                .unwrap_or(if page_target.is_empty() {
                    target
                } else {
                    page_target
                });
            if !page_target.is_empty() {
                wikilinks.push(ExtractedWikilink {
                    page_target: page_target.to_owned(),
                    display: display.to_owned(),
                    line: line_number,
                });
            }
            let norm = normalize_entity_name(display);
            if !norm.is_empty() && seen_on_line.insert((AnchorKind::Wikilink, norm.clone())) {
                anchors.push(ExtractedAnchor {
                    kind: AnchorKind::Wikilink,
                    normalized: norm,
                    display: display.to_owned(),
                    line: line_number,
                });
            }
        }

        // 2. Emails
        for matched in EMAIL_RE.finditer(line) {
            let value = matched.as_str();
            let norm = normalize_entity_name(value);
            if seen_on_line.insert((AnchorKind::Email, norm.clone())) {
                anchors.push(ExtractedAnchor {
                    kind: AnchorKind::Email,
                    normalized: norm,
                    display: value.to_owned(),
                    line: line_number,
                });
            }
        }

        // 3. @handles
        for matched in HANDLE_RE.finditer(line) {
            let Some(handle) = matched.get(1) else {
                continue;
            };
            let display = format!("@{handle}");
            let norm = normalize_entity_name(&display);
            if seen_on_line.insert((AnchorKind::Handle, norm.clone())) {
                anchors.push(ExtractedAnchor {
                    kind: AnchorKind::Handle,
                    normalized: norm,
                    display,
                    line: line_number,
                });
            }
        }

        // 4. Ticket IDs (PROJ-123)
        for matched in TICKET_RE.finditer(line) {
            let value = matched.as_str();
            let norm = normalize_entity_name(value);
            if seen_on_line.insert((AnchorKind::Ticket, norm.clone())) {
                anchors.push(ExtractedAnchor {
                    kind: AnchorKind::Ticket,
                    normalized: norm,
                    display: value.to_owned(),
                    line: line_number,
                });
            }
        }

        // 5. Hyphenated / underscored technical identifiers (skip date tokens like 2023-03-17)
        for matched in IDENTIFIER_RE.finditer(line) {
            let value = matched.as_str();
            if value.len() < 4 || looks_like_date(value) {
                continue;
            }
            let norm = normalize_entity_name(value);
            if seen_on_line.insert((AnchorKind::Identifier, norm.clone())) {
                anchors.push(ExtractedAnchor {
                    kind: AnchorKind::Identifier,
                    normalized: norm,
                    display: value.to_owned(),
                    line: line_number,
                });
            }
        }

        // 6. Proper-name sequences (collected first, promoted if valid non-stopword)
        for matched in PROPER_RE.finditer(line) {
            let Some(phrase) = matched.get(1) else {
                continue;
            };
            let first_word = phrase.split(' ').next().unwrap_or_default();
            let first_lower = text::lower(first_word);
            if PROPER_STOP_LEADING
                .binary_search(&first_lower.as_str())
                .is_ok()
            {
                continue;
            }
            let norm = normalize_entity_name(phrase);
            proper_counts
                .entry(norm)
                .or_default()
                .push((phrase.to_owned(), line_number));
        }
    }

    // Keep proper-name phrases deterministically sorted by line and name.
    for (norm, occurrences) in proper_counts {
        let mut seen_lines = BTreeSet::new();
        for (display, line) in occurrences {
            if seen_lines.insert(line) {
                anchors.push(ExtractedAnchor {
                    kind: AnchorKind::Proper,
                    normalized: norm.clone(),
                    display,
                    line,
                });
            }
        }
    }

    anchors.sort_by(|left, right| {
        left.line
            .cmp(&right.line)
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.normalized.cmp(&right.normalized))
    });

    (anchors, wikilinks)
}

/// Tokenizes content keywords from `source` for corpus-weighted topic maps.
#[must_use]
pub fn extract_topic_terms(source: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for raw in text::split(source) {
        let cleaned = text::lower(raw.trim_matches(|ch: char| !unicode::ALNUM.contains(ch)));
        if cleaned.len() < 3 || cleaned.chars().all(|ch| ch.is_ascii_digit()) {
            continue;
        }
        if TOPIC_STOPWORDS.binary_search(&cleaned.as_str()).is_ok() {
            continue;
        }
        terms.push(cleaned);
    }
    terms
}

/// Strips optional surrounding YAML quotes and whitespace from a scalar value.
fn strip_scalar(raw: &str) -> String {
    text::strip(text::strip(raw).trim_matches(|ch| matches!(ch, '\'' | '"'))).to_owned()
}

/// Parses a `supersedes` frontmatter value supporting single scalar,
/// comma-separated values, or inline YAML list `[id-1, id-2]`.
fn parse_supersedes_list(raw: &str) -> Vec<String> {
    let trimmed = text::strip(raw)
        .trim_start_matches('[')
        .trim_end_matches(']');
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for part in trimmed.split([',', '\n']) {
        let cleaned = strip_scalar(part.trim_start_matches('-'));
        if !cleaned.is_empty() && seen.insert(cleaned.clone()) {
            out.push(cleaned);
        }
    }
    out
}

/// Returns whether a hyphenated token is an ISO date (`YYYY-MM-DD`).
fn looks_like_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_wikilinks_emails_handles_tickets_identifiers_and_proper_names() {
        let body = "\
See [[teams/platform|Platform Team]] and contact alice@example.com or @oncall-eng.\n\
Ticket PROJ-1234 tracks legacy-aggregator retirement led by Sarah Chen.\n\
```python\n\
# ignored-ident and FAKE-999 inside code fence\n\
```\n\
~~~~text\n\
Inside transcript container: legacy-aggregator and INC-902.\n\
~~~~\n";
        let (anchors, links) = extract_anchors(body, 5);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].page_target, "teams/platform");
        assert_eq!(links[0].display, "Platform Team");
        assert_eq!(links[0].line, 5);

        let kinds_and_norms: Vec<(AnchorKind, &str)> = anchors
            .iter()
            .map(|a| (a.kind, a.normalized.as_str()))
            .collect();
        assert!(kinds_and_norms.contains(&(AnchorKind::Wikilink, "platform team")));
        assert!(kinds_and_norms.contains(&(AnchorKind::Email, "alice@example.com")));
        assert!(kinds_and_norms.contains(&(AnchorKind::Handle, "@oncall-eng")));
        assert!(kinds_and_norms.contains(&(AnchorKind::Ticket, "proj-1234")));
        assert!(kinds_and_norms.contains(&(AnchorKind::Identifier, "legacy-aggregator")));
        assert!(kinds_and_norms.contains(&(AnchorKind::Proper, "sarah chen")));
        assert!(kinds_and_norms.contains(&(AnchorKind::Ticket, "inc-902")));
        // Code fence contents must not leak into anchors.
        assert!(!kinds_and_norms.contains(&(AnchorKind::Ticket, "fake-999")));
        assert!(!kinds_and_norms.contains(&(AnchorKind::Identifier, "ignored-ident")));
    }

    #[test]
    fn parses_supersedes_lists_and_single_scalars() {
        assert_eq!(
            parse_supersedes_list("policy-v1"),
            vec!["policy-v1".to_owned()]
        );
        assert_eq!(
            parse_supersedes_list("['policy-v1', \"policy-v2\"]"),
            vec!["policy-v1".to_owned(), "policy-v2".to_owned()]
        );
        assert_eq!(extract_revision_spec(None), RevisionSpec::default());
        let (fm, _) = wiki_format::parse_page(
            "---\nmemory_id: m2\nsupersedes: m1\nsequence: 42\n---\nbody\n",
        );
        let rev = extract_revision_spec(fm.as_ref());
        assert_eq!(rev.memory_id.as_deref(), Some("m2"));
        assert_eq!(rev.supersedes, vec!["m1".to_owned()]);
        assert_eq!(rev.sequence, Some(42));
        // Topic terms skip numbers, short words, and stopwords.
        let topics = extract_topic_terms("The 2024 legacy-aggregator telemetry is 99 fast!");
        assert!(topics.contains(&"telemetry".to_owned()));
        assert!(!topics.contains(&"the".to_owned()));
        assert!(!topics.contains(&"2024".to_owned()));
        // Malformed/anchor-only wikilinks and date tokens are skipped cleanly.
        let (anchors, links) = extract_anchors(
            "[[#local]] [[bad[x]] [[   ]] 2024-03-17 a-b After Party foo@bar @x @valid-handle \
             AB-1234567890123456789012345678901234567890\n",
            1,
        );
        assert!(links.is_empty());
        assert!(anchors.iter().any(|a| a.normalized == "#local"));
        assert!(anchors.iter().any(|a| a.normalized == "@valid-handle"));
        assert!(looks_like_date("2024-03-17"));
        assert!(!looks_like_date("2024-03-xx"));
    }
}
