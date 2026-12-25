//! Interpret natural-language queries for the optional ranking modes.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;

use rusqlite::Connection;
use wiki_pytext::text;
use wiki_pytext::unicode;

use super::ChunkRow;
use super::VersionFilter;
use super::coordinate;
use crate::evidence::ConversationTerm;
use crate::evidence::LineMap;
use crate::evidence::choose_sentinels;
use crate::evidence::locate_highlighted_spans;
use crate::search::SearchError;
use crate::temporal::TemporalIntent;

/// Splits compound natural-language queries on structural coordination and
/// comparison boundaries (`or`, `vs`, `versus`, `and`, `,`, `before`, `after`,
/// `between`) into `2..=4` independent FTS5 disjunctive facet expressions.
///
/// Protects calendar date commas (`September 15, 2035`) from splitting and
/// skips pure comparison-framing clauses (`"Which happened first"`).
pub(super) fn facets(query_text: &str, prefix: bool) -> Vec<String> {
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
    let count = clauses.len();
    for (i, clause) in clauses.into_iter().enumerate() {
        let terms = content_words(&clause, prefix && i + 1 == count);
        if terms.is_empty() {
            continue;
        }
        // Skip pure comparison-framing clauses like "Which happened first".
        if terms
            .iter()
            .all(|t| !t.prefix && FRAMING_ONLY.contains(&t.text.to_ascii_lowercase().as_str()))
        {
            continue;
        }
        // Keep the final prefix even when the clause has more than six words.
        let mut quoted: Vec<_> = terms.iter().take(6).map(Word::expression).collect();
        if terms.len() > 6
            && let Some(last) = terms.last().filter(|word| word.prefix)
        {
            quoted[5] = last.expression();
        }
        let expression = quoted.join(" OR ");
        if !seen_facets.insert(expression.to_ascii_lowercase()) {
            continue;
        }
        facets.push(expression);
        if facets.len() >= 4 {
            break;
        }
    }
    facets
}

/// A content word keeps the prefix flag of its source term for every index lookup.
pub(super) struct Word {
    pub(super) text: String,
    prefix: bool,
}

impl Word {
    fn expression(&self) -> String {
        let mut expression = format!("\"{}\"", self.text.replace('"', "\"\""));
        if self.prefix {
            expression.push('*');
        }
        expression
    }
}

/// Extracts clean content terms for conversational turn scoring and facet
/// building, intentionally preserving negations and temporal operators
/// (`not`, `before`, `after`, `between`, `never`).
pub(super) fn content_words(query_text: &str, prefix: bool) -> Vec<Word> {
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
    let punctuation = |c| matches!(c, '\'' | '\u{2019}' | '-' | '_');
    let mut words = query_text
        .split(|ch| !unicode::ALNUM.contains(ch) && !punctuation(ch))
        .map(|word| word.trim_matches(punctuation))
        .filter(|word| !word.is_empty())
        .peekable();
    while let Some(trimmed) = words.next() {
        let prefix = prefix && words.peek().is_none();
        // Strip English possessive suffix (`Donald's` -> `Donald`) so DF lookups
        // and token-boundary matching align with FTS5 unicode61 tokenization.
        let stripped = trimmed
            .strip_suffix("'s")
            .or_else(|| trimmed.strip_suffix("'S"))
            .or_else(|| trimmed.strip_suffix("\u{2019}s"))
            .or_else(|| trimmed.strip_suffix("\u{2019}S"))
            .unwrap_or(trimmed);
        let tok = stripped.trim_matches(punctuation);
        if tok.is_empty() || !prefix && tok.len() < 2 {
            continue;
        }
        let low = tok.to_ascii_lowercase();
        if prefix || !STOP.contains(&low.as_str()) && seen.insert(low) {
            terms.push(Word {
                text: tok.to_owned(),
                prefix,
            });
        }
    }
    terms
}

/// How strongly each query term distinguishes pages in this wiki.
#[derive(Default)]
pub(super) struct Weights {
    tables: &'static [&'static str],
    weighted_terms: Vec<(String, f64)>,
    specific_attrs: Vec<String>,
}

/// Computes exact corpus-IDF weights for `terms` using the existing SQLite
/// FTS5 chunk index, and partitions out specific (non-ubiquitous, non-calendar)
/// attribute/relation terms for `--support-aware`.
pub(super) fn document_frequencies(
    connection: &Connection,
    terms: &[Word],
    tables: &'static [&'static str],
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
    // Porter stems each unicode61 token without moving its byte boundaries.
    // For a single complete token it covers every exact match. Prefixes
    // can change under stemming, and highlight() merges overlapping phrases.
    let tables = if tables == ["notes_chunks_fts", "notes_porter_fts"]
        && terms
            .iter()
            .all(|term| !term.prefix && term.text.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        &tables[1..]
    } else {
        tables
    };
    let hits = matching_chunks(tables);
    let mut stmt = connection.prepare(&format!(
        "SELECT COUNT(DISTINCT c.page_id) FROM ({hits}) h JOIN chunks c ON c.id = h.rowid"
    ))?;
    let mut weighted = Vec::with_capacity(terms.len());
    let mut specific_attrs = Vec::new();
    for term in terms {
        let low = text::lower(&term.text);
        let fts_expr = term.expression();
        let df: f64 = stmt.query_row((&fts_expr,), |r| r.get(0))?;
        let df_ratio = df / total_pages;

        let mut weight = if df_ratio > 0.55 {
            // Ubiquitous terms (e.g. a user's own name in a personal wiki) get a
            // steep downweight so rare attribute/entity terms dominate turn scoring.
            0.30
        } else {
            (((total_pages + 1.0) / (df + 1.0)).ln() + 1.0).clamp(0.5, 4.5)
        };
        if term.text.chars().any(|c| c.is_ascii_digit()) {
            weight += 0.4;
        }
        let is_pure_digits = low.bytes().all(|b| b.is_ascii_digit());
        if !is_pure_digits
            && low.len() >= 3
            && !NON_ATTRIBUTE_FRAMING.contains(&low.as_str())
            && df_ratio <= 0.45
        {
            specific_attrs.push(fts_expr.clone());
        }
        weighted.push((fts_expr, weight));
    }
    Ok(Weights {
        tables,
        weighted_terms: weighted,
        specific_attrs,
    })
}

/// Both indexes use the same chunk ids. A page counts once even if a
/// term matches through both tokenizers.
fn matching_chunks(tables: &[&str]) -> String {
    tables
        .iter()
        .map(|table| format!("SELECT rowid FROM {table} WHERE {table} MATCH ?1"))
        .collect::<Vec<_>>()
        .join(" UNION ALL ")
}

impl Weights {
    /// Check the requested facts in one lookup across all candidates. A
    /// matching display title supports the page's chunks only if its own
    /// date is eligible, independently of any section date.
    pub(super) fn unsupported(
        &self,
        connection: &Connection,
        rows: &[ChunkRow],
        version: VersionFilter,
    ) -> Result<HashSet<i64>, SearchError> {
        if self.specific_attrs.is_empty() {
            return Ok(HashSet::new());
        }
        let mut missing: HashSet<_> = rows.iter().map(|row| row.chunk_id).collect();
        let mut pending_titles: HashMap<_, _> = rows
            .iter()
            .map(|row| (row.page_id, row.title.as_str()))
            .collect();
        let hits = matching_chunks(self.tables);
        let mut stmt = connection.prepare(&format!(
            "SELECT c.id, c.page_id, CASE WHEN c.match_field = 'title' THEN c.text END
             FROM ({hits}) h JOIN chunks c ON c.id = h.rowid"
        ))?;
        let mut matches = stmt.query([self.specific_attrs.join(" OR ")])?;
        while let Some(hit) = matches.next()? {
            missing.remove(&hit.get::<_, i64>(0)?);
            if let Some(title) = hit.get::<_, Option<String>>(2)? {
                let page = hit.get::<_, i64>(1)?;
                if pending_titles.get(&page).copied() == Some(title.as_str()) {
                    pending_titles.remove(&page);
                }
            }
        }
        for row in rows {
            if !pending_titles.contains_key(&row.page_id)
                && version.includes_event(row.page_event_us.or(row.created_us))
            {
                missing.remove(&row.chunk_id);
            }
        }
        Ok(missing)
    }

    /// Keep the tokenizer's byte positions for turn and sentence scoring.
    /// Restrict each lookup to the selected page's range of chunk ids.
    pub(super) fn conversation_terms(
        &self,
        connection: &Connection,
        page: i64,
        map: &LineMap<'_>,
    ) -> Result<Vec<(ConversationTerm, f64)>, SearchError> {
        if self.weighted_terms.is_empty() {
            return Ok(Vec::new());
        }
        let (first, last): (i64, i64) = connection.query_row(
            "SELECT min(id), max(id) FROM chunks WHERE page_id = ?",
            [page],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let (start, end) = choose_sentinels(&[&map.text]);
        let mut terms = Vec::with_capacity(self.weighted_terms.len());
        let mut statements = Vec::new();
        for table in self.tables {
            statements.push(connection.prepare(&format!(
                "SELECT c.byte_start, highlight({table}, 3, ?, ?)
                 FROM {table} JOIN chunks c ON c.id = {table}.rowid
                 WHERE {table} MATCH ? AND {table}.rowid BETWEEN ? AND ? AND c.page_id = ?"
            ))?);
        }
        for (term, weight) in &self.weighted_terms {
            let mut spans = Vec::new();
            let expression = format!("body:{term}");
            for stmt in &mut statements {
                let mut hits = stmt.query((&start, &end, &expression, first, last, page))?;
                while let Some(hit) = hits.next()? {
                    let Some(base) = map.decoded_offset(coordinate(hit, 0)?) else {
                        return Err(SearchError::MissingDocument);
                    };
                    let highlighted = hit.get::<_, String>(1)?;
                    for (left, right) in locate_highlighted_spans(&highlighted, &start, &end) {
                        if map.text.get(base + left..base + right).is_some() {
                            spans.push((base + left, base + right));
                        }
                    }
                }
            }
            // Overlapping chunks and the second tokenizer can report the same match.
            spans.sort_unstable();
            spans.dedup();
            terms.push((ConversationTerm::Indexed(spans), *weight));
        }
        Ok(terms)
    }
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
