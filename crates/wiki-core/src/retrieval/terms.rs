//! Interpret natural-language queries for the optional ranking modes.

use std::collections::BTreeSet;

use rusqlite::Connection;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::search::SearchError;
use crate::temporal::TemporalIntent;

/// Splits compound natural-language queries on structural coordination and
/// comparison boundaries (`or`, `vs`, `versus`, `and`, `,`, `before`, `after`,
/// `between`) into `2..=4` independent FTS5 disjunctive facet expressions.
///
/// Protects calendar date commas (`September 15, 2035`) from splitting and
/// skips pure comparison-framing clauses (`"Which happened first"`).
pub(super) fn facets(query_text: &str) -> Vec<String> {
    const FRAMING_ONLY: &[&str] = &[
        "happened",
        "occurred",
        "first",
        "earlier",
        "later",
        "came",
        "event",
        "events",
        "between",
        "compare",
        "comparison",
        "difference",
        "different",
        "many",
        "much",
        "total",
        "count",
        "number",
        "times",
        "order",
        "sequence",
        "timeline",
        "before",
        "after",
    ];
    let mut clauses: Vec<String> = vec![query_text.to_owned()];
    for delim in [
        " versus ",
        " vs. ",
        " vs ",
        " compared to ",
        " compared with ",
        " or ",
        " and ",
        " before ",
        " after ",
        " between ",
        ", ",
        "; ",
    ] {
        let mut next = Vec::new();
        for clause in clauses {
            let low = clause.to_ascii_lowercase();
            let mut cursor = 0_usize;
            let mut seg_start = 0_usize;
            while let Some(pos) = low[cursor..].find(delim) {
                let split_at = cursor + pos;
                let after = split_at + delim.len();
                // Do not split inside calendar dates like `September 15, 2035`.
                let is_date_comma = delim == ", "
                    && clause[..split_at]
                        .bytes()
                        .last()
                        .is_some_and(|b| b.is_ascii_digit())
                    && clause[after..]
                        .get(..4)
                        .is_some_and(|y| y.bytes().all(|b| b.is_ascii_digit()));
                if is_date_comma {
                    cursor = after;
                    continue;
                }
                let left = text::strip(&clause[seg_start..split_at]);
                if !left.is_empty() {
                    next.push(left.to_owned());
                }
                seg_start = after;
                cursor = after;
            }
            let tail = text::strip(&clause[seg_start..]);
            if !tail.is_empty() {
                next.push(tail.to_owned());
            }
        }
        clauses = next;
    }

    let mut facets: Vec<String> = Vec::new();
    let mut seen_facets = BTreeSet::new();
    for clause in clauses {
        let terms = content_words(&clause);
        if terms.is_empty() {
            continue;
        }
        // Skip pure comparison-framing clauses like "Which happened first".
        if terms
            .iter()
            .all(|t| FRAMING_ONLY.contains(&t.to_ascii_lowercase().as_str()))
        {
            continue;
        }
        let key = terms
            .iter()
            .map(|t| t.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(" ");
        if !seen_facets.insert(key) {
            continue;
        }
        let quoted: Vec<String> = terms
            .iter()
            .take(6)
            .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
            .collect();
        facets.push(quoted.join(" OR "));
        if facets.len() >= 4 {
            break;
        }
    }
    facets
}

/// Extracts clean content terms for conversational turn scoring and facet
/// building, intentionally preserving negations and temporal operators
/// (`not`, `before`, `after`, `between`, `never`).
pub(super) fn content_words(query_text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "a", "about", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be", "been",
        "being", "both", "but", "by", "can", "could", "did", "do", "does", "doing", "done", "each",
        "for", "from", "get", "got", "had", "has", "have", "having", "he", "her", "here", "hers",
        "him", "his", "how", "i", "if", "in", "into", "is", "it", "its", "just", "know", "like",
        "many", "may", "me", "might", "more", "most", "much", "my", "of", "on", "one", "only",
        "or", "other", "our", "out", "over", "own", "please", "remember", "said", "say", "she",
        "should", "so", "some", "such", "tell", "than", "that", "the", "their", "them", "then",
        "there", "these", "they", "this", "those", "through", "to", "too", "under", "up", "us",
        "very", "was", "we", "were", "what", "when", "where", "which", "while", "who", "whom",
        "why", "will", "with", "would", "you", "your", "yours",
    ];
    let mut terms = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, terms: &mut Vec<String>, seen: &mut BTreeSet<String>| {
        let trimmed = cur.trim_matches(|c| matches!(c, '\'' | '\u{2019}' | '-' | '_'));
        // Strip English possessive suffix (`Donald's` -> `Donald`) so DF lookups
        // and token-boundary matching align with FTS5 unicode61 tokenization.
        let stripped = trimmed
            .strip_suffix("'s")
            .or_else(|| trimmed.strip_suffix("'S"))
            .or_else(|| trimmed.strip_suffix("\u{2019}s"))
            .or_else(|| trimmed.strip_suffix("\u{2019}S"))
            .unwrap_or(trimmed);
        let tok = stripped
            .trim_matches(|c| matches!(c, '\'' | '\u{2019}' | '-' | '_'))
            .to_owned();
        cur.clear();
        if tok.len() < 2 {
            return;
        }
        let low = tok.to_ascii_lowercase();
        if STOP.contains(&low.as_str()) {
            return;
        }
        if seen.insert(low) {
            terms.push(tok);
        }
    };
    for ch in query_text.chars() {
        if unicode::ALNUM.contains(ch) || matches!(ch, '\'' | '\u{2019}' | '-' | '_') {
            cur.push(ch);
        } else if !cur.is_empty() {
            flush(&mut cur, &mut terms, &mut seen);
        }
    }
    if !cur.is_empty() {
        flush(&mut cur, &mut terms, &mut seen);
    }
    terms
}

/// How strongly each query term distinguishes pages in this wiki.
#[derive(Default)]
pub(super) struct Weights {
    pub(super) weighted_terms: Vec<(String, f64)>,
    pub(super) specific_attrs: Vec<String>,
}

/// Computes exact corpus-IDF weights for `terms` using the existing SQLite
/// FTS5 chunk index, and partitions out specific (non-ubiquitous, non-calendar)
/// attribute/relation terms for `--support-aware`.
pub(super) fn document_frequencies(
    connection: &Connection,
    terms: &[String],
) -> Result<Weights, SearchError> {
    const NON_ATTRIBUTE_FRAMING: &[&str] = &[
        "january",
        "jan",
        "february",
        "feb",
        "march",
        "mar",
        "april",
        "apr",
        "may",
        "june",
        "jun",
        "july",
        "jul",
        "august",
        "aug",
        "september",
        "sep",
        "sept",
        "october",
        "oct",
        "november",
        "nov",
        "december",
        "dec",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
        "today",
        "yesterday",
        "tomorrow",
        "day",
        "days",
        "week",
        "weeks",
        "month",
        "months",
        "year",
        "years",
        "date",
        "time",
        "before",
        "after",
        "between",
        "during",
        "until",
        "since",
        "latest",
        "current",
        "currently",
        "recent",
        "recently",
        "previous",
        "previously",
        "earlier",
        "first",
        "last",
        "next",
        "new",
        "based",
        "provided",
        "mentioned",
        "conversation",
        "conversations",
        "dialogue",
        "session",
        "sessions",
        "memory",
        "memories",
        "history",
        "change",
        "changed",
        "update",
        "updated",
        "status",
        "detail",
        "details",
        "information",
        "specific",
        "type",
        "kind",
        "might",
        "could",
        "would",
        "should",
        "not",
        "never",
        "ever",
        "any",
        "other",
    ];
    let total_pages: f64 = connection.query_row("SELECT COUNT(*) FROM pages", (), |r| r.get(0))?;
    let mut stmt = connection.prepare(
        "SELECT COUNT(DISTINCT c.page_id) \
         FROM notes_chunks_fts \
         JOIN chunks c ON c.id = notes_chunks_fts.rowid \
         WHERE notes_chunks_fts MATCH ?1",
    )?;

    let mut weighted = Vec::with_capacity(terms.len());
    let mut specific_attrs = Vec::new();
    for term in terms {
        let low = text::lower(term);
        let fts_expr = format!("\"{}\"", low.replace('"', "\"\""));
        let df: f64 = stmt.query_row((&fts_expr,), |r| r.get(0))?;
        let df_ratio = df / total_pages;

        let mut weight = if df_ratio > 0.55 {
            // Ubiquitous terms (e.g. a user's own name in a personal wiki) get a
            // steep downweight so rare attribute/entity terms dominate turn scoring.
            0.30
        } else {
            (((total_pages + 1.0) / (df + 1.0)).ln() + 1.0).clamp(0.5, 4.5)
        };
        if term.chars().any(|c| c.is_ascii_digit()) {
            weight += 0.4;
        }
        weighted.push((low.clone(), weight));

        let is_pure_digits = low.bytes().all(|b| b.is_ascii_digit());
        if !is_pure_digits
            && low.len() >= 3
            && !NON_ATTRIBUTE_FRAMING.contains(&low.as_str())
            && df_ratio <= 0.45
        {
            specific_attrs.push(low);
        }
    }
    Ok(Weights {
        weighted_terms: weighted,
        specific_attrs,
    })
}

/// Match complete words or phrases, including when punctuation follows.
fn has_cue(lower: &str, cues: &[&str]) -> bool {
    let word = |ch| unicode::ALNUM.contains(ch) || ch == '_';
    cues.iter().any(|&cue| {
        lower.match_indices(cue).any(|(start, _)| {
            !lower[..start].ends_with(word) && !lower[start + cue.len()..].starts_with(word)
        })
    })
}

/// Decides whether `--order adaptive` should present hits chronologically
/// (`earliest -> latest`) or keep relevance-first order.
pub(super) fn chronological(query_text: &str, temporal_intent: Option<&TemporalIntent>) -> bool {
    if let Some(intent) = temporal_intent {
        // Specific calendar-day queries (`on <date>`) must stay in relevance
        // order so the exact target day stays at Rank #1 instead of being
        // pushed down behind older sessions.
        return !matches!(intent, TemporalIntent::OnDate { .. });
    }
    let low = query_text.to_ascii_lowercase();
    // Explicit preference/recommendation or historical assistant lookup queries
    // perform strictly better in relevance-first order (prevents burial).
    const RELEVANCE_FIRST_CUES: &[&str] = &[
        "any suggestions",
        "any tips",
        "can you recommend",
        "what should i",
        "previous conversation about",
        "remind me",
    ];
    if has_cue(&low, RELEVANCE_FIRST_CUES) {
        return false;
    }
    const CHRONO_CUES: &[&str] = &[
        "when",
        "how many days",
        "how many weeks",
        "how many months",
        "how many years",
        "how long",
        "ago",
        "order",
        "earliest",
        "latest",
        "first",
        "last",
        "before",
        "after",
        "between",
        "timeline",
        "sequence",
        "since",
        "until",
        "as of",
        "currently",
        "current",
        "now",
        "updated",
        "changed",
        "change",
        "moved",
        "previously",
        "used to",
        "originally",
        "switched",
        "instead",
        "ever",
        "in total",
        "all the",
        "summarize",
        "summary",
        "overview",
        "throughout",
        "across our",
        "started",
        "finished",
        "completed",
    ];
    const PREFIXES: &[&str] = &["chronolog", "relocat", "contradict"];
    has_cue(&low, CHRONO_CUES)
        || low
            .split(|ch| !unicode::ALNUM.contains(ch) && ch != '_')
            .any(|word| PREFIXES.iter().any(|prefix| word.starts_with(prefix)))
}

/// Returns whether `query_text` asks about a current/latest state update where
/// a modest recency tie-breaker among lexically-relevant chunks helps surface
/// newer assertions alongside predecessors.
pub(super) fn current_state(query_text: &str) -> bool {
    let low = query_text.to_ascii_lowercase();
    const CUES: &[&str] = &[
        "currently",
        "current",
        "now",
        "latest",
        "recent relocation",
        "recently moved",
        "updated",
        "newest",
    ];
    has_cue(&low, CUES)
}

/// Returns whether `query_text` asks for chronological event ordering,
/// conversation-wide summarization, or progression tracking (`--outline`).
pub(super) fn outline(query_text: &str) -> bool {
    let low = query_text.to_ascii_lowercase();
    const CUES: &[&str] = &[
        "order in which",
        "walk me through the order",
        "list the order",
        "in order",
        "earliest to latest",
        "chronological",
        "timeline",
        "sequence",
        "summarize",
        "summary",
        "overview",
        "throughout our conversation",
        "across our conversation",
    ];
    has_cue(&low, CUES)
}

/// Returns whether `query_text` seeks a numeric/date/monetary answer operand.
pub(super) fn operand(query_text: &str) -> bool {
    let low = query_text.to_ascii_lowercase();
    const CUES: &[&str] = &[
        "how many",
        "how much",
        "how long",
        "what year",
        "which year",
        "what date",
        "when",
        "total",
        "income",
        "salary",
        "budget",
        "amount",
        "cost",
        "price",
        "weight",
        "age",
        "days",
        "weeks",
        "months",
        "years",
    ];
    has_cue(&low, CUES)
}

/// Returns whether `query_text` explicitly recalls a prior assistant response
/// or recommendation.
pub(super) fn assistant_recall(query_text: &str) -> bool {
    let low = query_text.to_ascii_lowercase();
    const CUES: &[&str] = &[
        "previous conversation",
        "remind me",
        "you suggested",
        "you recommended",
        "did you help",
        "did you mention",
        "you told me",
        "earlier conversation",
    ];
    has_cue(&low, CUES)
}
