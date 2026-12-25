//! Entity names and wikilinks with byte ranges in the line being searched.

use std::ops::Range;
use std::sync::LazyLock;

use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::text;

use crate::anchors::AnchorKind;
use crate::lint;

const MIN_IDENTIFIER_BYTES: usize = 4;

/// Only the handle captures a group, to omit the preceding delimiter.
static PATTERNS: LazyLock<[(AnchorKind, Pattern); 5]> = LazyLock::new(|| {
    [
        (
            AnchorKind::Email,
            r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b",
        ),
        (
            AnchorKind::Handle,
            r"(?:^|[\s(\[,;:])(@[A-Za-z][A-Za-z0-9_-]{2,31})\b",
        ),
        (AnchorKind::Ticket, r"\b[A-Z]{2,8}-[0-9]{1,6}\b"),
        (
            AnchorKind::Identifier,
            r"\b[a-z][a-z0-9]*(?:[-_][a-z0-9]+)+\b",
        ),
        (
            AnchorKind::Proper,
            r"\b[A-Z][a-z]{2,}(?: [A-Z][a-z]{2,}){1,2}\b",
        ),
    ]
    .map(|(kind, regex)| {
        let pattern =
            Pattern::new(regex, Flags::default()).expect("the entity pattern should compile");
        (kind, pattern)
    })
});

/// Common sentence starters that would otherwise look like proper names.
const EXCLUDED_FIRST_WORDS: &[&str] = &[
    "after", "all", "also", "and", "any", "are", "because", "before", "between", "both", "but",
    "can", "could", "did", "does", "during", "each", "for", "from", "had", "has", "have", "here",
    "how", "however", "into", "just", "last", "many", "may", "might", "more", "most", "must",
    "never", "next", "not", "now", "one", "only", "other", "our", "over", "please", "same",
    "should", "since", "some", "still", "such", "than", "that", "the", "their", "them", "then",
    "there", "these", "they", "this", "those", "through", "two", "under", "until", "very", "was",
    "were", "what", "when", "where", "which", "while", "who", "why", "will", "with", "would",
    "yes", "you", "your",
];

pub(super) struct Mention<'a> {
    pub(super) kind: AnchorKind,
    pub(super) display: &'a str,
    pub(super) bytes: Range<usize>,
    /// A local fragment contributes a name without an edge to another page.
    pub(super) page_target: Option<&'a str>,
}

pub(super) fn wikilinks(prose: &str) -> impl Iterator<Item = Mention<'_>> {
    const CLOSE: &str = "]]";
    lint::WIKILINK.finditer(prose).filter_map(move |matched| {
        // Lint diagnoses unfinished links too. Only follow closed ones.
        if !prose[matched.end()..].starts_with(CLOSE) {
            return None;
        }
        let written = matched.get(1).expect("a wikilink should have a target");
        let (_, page, anchor) = lint::wikilink_parts(written);
        if page.contains('[') || page.is_empty() && anchor.is_empty() {
            return None;
        }
        let page_target = (!page.is_empty()).then_some(page);
        let display = matched
            .get(2)
            .map(text::strip)
            .filter(|alias| !alias.is_empty())
            .or(page_target)
            .unwrap_or(anchor);
        Some(Mention {
            kind: AnchorKind::Wikilink,
            display,
            bytes: matched.start()..matched.end() + CLOSE.len(),
            page_target,
        })
    })
}

pub(super) fn entities(line: &str) -> impl Iterator<Item = Mention<'_>> {
    PATTERNS.iter().flat_map(move |(kind, pattern)| {
        // Unicode word boundaries can exhaust the backtracking stack.
        // Keep earlier matches and continue with the next pattern.
        pattern
            .try_finditer(line)
            .map_while(Result::ok)
            .filter_map(move |matched| {
                let bytes = matched.span(1).unwrap_or_else(|| matched.range());
                let display = &line[bytes.clone()];
                is_entity(*kind, display).then_some(Mention {
                    kind: *kind,
                    display,
                    bytes,
                    page_target: None,
                })
            })
    })
}

fn is_entity(kind: AnchorKind, display: &str) -> bool {
    match kind {
        AnchorKind::Identifier => display.len() >= MIN_IDENTIFIER_BYTES,
        AnchorKind::Proper => {
            let first = display.split(' ').next().unwrap_or_default();
            let first = text::lower(first);
            EXCLUDED_FIRST_WORDS.binary_search(&first.as_str()).is_err()
        }
        _ => true,
    }
}
