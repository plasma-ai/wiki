//! Corpus frequencies, attribute support and conversation matches for query terms.

use std::collections::HashMap;
use std::collections::HashSet;

use rusqlite::Connection;
use wiki_pytext::text;

use super::Word;
use crate::evidence::ConversationTerm;
use crate::evidence::LineMap;
use crate::evidence::choose_sentinels;
use crate::evidence::locate_highlighted_spans;
use crate::retrieval::CHUNKS_FTS;
use crate::retrieval::ChunkRow;
use crate::retrieval::PORTER_FTS;
use crate::retrieval::VersionFilter;
use crate::retrieval::coordinate;
use crate::retrieval::lookup::BODY_COLUMN;
use crate::search::SearchError;

/// How strongly each query term distinguishes pages in this wiki.
#[derive(Default)]
pub(in crate::retrieval) struct Weights {
    tables: &'static [&'static str],
    terms: Vec<WeightedTerm>,
}

struct WeightedTerm {
    expression: String,
    weight: f64,
    is_attribute: bool,
}

impl Weights {
    /// Weighs terms by the share of the wiki's pages matching each expression.
    pub(in crate::retrieval) fn from_index(
        connection: &Connection,
        words: &[Word],
        tables: &'static [&'static str],
    ) -> Result<Self, SearchError> {
        const COMMON_PAGE_SHARE: f64 = 0.55;
        const COMMON_WEIGHT: f64 = 0.30;
        const MIN_IDF_WEIGHT: f64 = 0.5;
        const MAX_IDF_WEIGHT: f64 = 4.5;
        const DIGIT_BONUS: f64 = 0.4;

        let total: f64 =
            connection.query_row("SELECT COUNT(*) FROM pages", (), |row| row.get(0))?;
        // Porter stems each unicode61 token without moving its byte boundaries.
        // For single complete tokens it covers every exact match. Prefixes can
        // change under stemming, and highlight() merges overlapping phrases.
        let tables = if tables == [CHUNKS_FTS, PORTER_FTS]
            && words
                .iter()
                .all(|word| !word.prefix && word.text.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            &[PORTER_FTS]
        } else {
            tables
        };
        let hits = matching_chunks(tables);
        let mut stmt = connection.prepare(&format!(
            "SELECT COUNT(DISTINCT c.page_id) FROM ({hits}) h JOIN chunks c ON c.id = h.rowid"
        ))?;
        let mut terms = Vec::with_capacity(words.len());
        for word in words {
            let expression = word.expression();
            let pages: f64 = stmt.query_row([&expression], |row| row.get(0))?;
            let share = pages / total;
            let mut weight = if share > COMMON_PAGE_SHARE {
                // A ubiquitous name should contribute less than a rare attribute.
                COMMON_WEIGHT
            } else {
                (((total + 1.0) / (pages + 1.0)).ln() + 1.0).clamp(MIN_IDF_WEIGHT, MAX_IDF_WEIGHT)
            };
            if word.text.bytes().any(|b| b.is_ascii_digit()) {
                weight += DIGIT_BONUS;
            }
            terms.push(WeightedTerm {
                expression,
                weight,
                is_attribute: is_attribute(&word.text, share),
            });
        }
        Ok(Self { tables, terms })
    }

    /// Finds candidates missing all the requested attributes.
    ///
    /// A matching display title supports every chunk on the page only when
    /// the title's own date is eligible, independently of any section date.
    pub(in crate::retrieval) fn unsupported(
        &self,
        connection: &Connection,
        rows: &[ChunkRow],
        version: VersionFilter,
    ) -> Result<HashSet<i64>, SearchError> {
        let attributes: Vec<_> = self
            .terms
            .iter()
            .filter(|term| term.is_attribute)
            .map(|term| term.expression.as_str())
            .collect();
        if attributes.is_empty() {
            return Ok(HashSet::new());
        }
        let mut missing: HashSet<_> = rows.iter().map(|row| row.chunk_id).collect();
        let mut unmatched_titles: HashMap<_, _> = rows
            .iter()
            .map(|row| (row.page_id, row.title.as_str()))
            .collect();
        let hits = matching_chunks(self.tables);
        let mut stmt = connection.prepare(&format!(
            "SELECT c.id, c.page_id, CASE WHEN c.match_field = 'title' THEN c.text END
             FROM ({hits}) h JOIN chunks c ON c.id = h.rowid"
        ))?;
        let mut matches = stmt.query([attributes.join(" OR ")])?;
        while let Some(hit) = matches.next()? {
            missing.remove(&hit.get::<_, i64>(0)?);
            if let Some(title) = hit.get::<_, Option<String>>(2)? {
                let page = hit.get::<_, i64>(1)?;
                if unmatched_titles.get(&page).copied() == Some(title.as_str()) {
                    unmatched_titles.remove(&page);
                }
            }
        }
        for row in rows {
            if unmatched_titles.contains_key(&row.page_id) {
                continue;
            }
            if version.includes_event(row.page_event_us.or(row.created_us)) {
                missing.remove(&row.chunk_id);
            }
        }
        Ok(missing)
    }

    /// Locates matching byte ranges on one page for turn and sentence scoring.
    pub(in crate::retrieval) fn conversation_terms(
        &self,
        connection: &Connection,
        page: i64,
        map: &LineMap<'_>,
    ) -> Result<Vec<(ConversationTerm, f64)>, SearchError> {
        if self.terms.is_empty() {
            return Ok(Vec::new());
        }
        let (first, last): (i64, i64) = connection.query_row(
            "SELECT min(id), max(id) FROM chunks WHERE page_id = ?",
            [page],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let (start, end) = choose_sentinels(&[&map.text]);
        let mut terms = Vec::with_capacity(self.terms.len());
        let mut statements = Vec::new();
        for table in self.tables {
            statements.push(connection.prepare(&format!(
                "SELECT c.byte_start, highlight({table}, {BODY_COLUMN}, ?, ?)
                 FROM {table} JOIN chunks c ON c.id = {table}.rowid
                 WHERE {table} MATCH ? AND {table}.rowid BETWEEN ? AND ? AND c.page_id = ?"
            ))?);
        }
        for term in &self.terms {
            let mut spans = Vec::new();
            let expression = format!("body:{}", term.expression);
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
            terms.push((ConversationTerm::Indexed(spans), term.weight));
        }
        Ok(terms)
    }
}

/// Both tokenizers use the same chunk IDs. The caller counts distinct pages
/// or removes matching IDs from a set, so duplicate hits are harmless.
fn matching_chunks(tables: &[&str]) -> String {
    tables
        .iter()
        .map(|table| format!("SELECT rowid FROM {table} WHERE {table} MATCH ?1"))
        .collect::<Vec<_>>()
        .join(" UNION ALL ")
}

/// Excludes pure digits, calendar words and question framing from the support check.
fn is_attribute(word: &str, page_share: f64) -> bool {
    const MIN_ATTRIBUTE_BYTES: usize = 3;
    const MAX_ATTRIBUTE_SHARE: f64 = 0.45;
    const NON_ATTRIBUTES: &[&str] = &[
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

    let lower = text::lower(word);
    page_share <= MAX_ATTRIBUTE_SHARE
        && lower.len() >= MIN_ATTRIBUTE_BYTES
        && !lower.bytes().all(|b| b.is_ascii_digit())
        && !NON_ATTRIBUTES.contains(&lower.as_str())
}
