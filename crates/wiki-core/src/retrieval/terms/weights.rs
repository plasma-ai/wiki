//! Corpus frequencies, attribute support and conversation matches for query terms.

mod positions;

use std::collections::HashMap;
use std::collections::HashSet;

use rusqlite::Connection;
use wiki_pytext::text;

pub(in crate::retrieval) use self::positions::LocateTimings;
use self::positions::WordGroups;
use super::Word;
use crate::evidence::ConversationTerm;
use crate::evidence::LineMap;
use crate::retrieval::CHUNKS_FTS;
use crate::retrieval::ChunkRow;
use crate::retrieval::PORTER_FTS;
use crate::retrieval::VersionFilter;
use crate::retrieval::trace::PorterFallbackTrace;
use crate::search::SearchError;

/// Located conversation terms plus optional timing and Porter fallback traces.
pub(in crate::retrieval) type LocatedTerms = (
    Vec<(ConversationTerm, f64)>,
    LocateTimings,
    Option<PorterFallbackTrace>,
);

/// Exact attribute support summary for candidate chunks.
#[derive(Default)]
pub(in crate::retrieval) struct SupportReport {
    /// Chunks missing all requested attributes (neither direct body nor eligible title).
    pub(in crate::retrieval) unsupported: HashSet<i64>,
}

/// How strongly each query term distinguishes pages in this wiki.
#[derive(Default)]
pub(in crate::retrieval) struct Weights {
    tables: &'static [&'static str],
    use_porter: bool,
    terms: Vec<WeightedTerm>,
    groups: Option<WordGroups>,
}

struct WeightedTerm {
    word: Word,
    weight: f64,
    is_attribute: bool,
    has_postings: bool,
}

impl WeightedTerm {
    fn missing_attribute(&self) -> bool {
        self.is_attribute && !self.has_postings && self.word.is_complete_ascii_word()
    }
}

impl Weights {
    /// Weighs terms by the share of the wiki's pages matching each expression.
    pub(in crate::retrieval) fn from_index(
        connection: &Connection,
        words: Vec<Word>,
        tables: &'static [&'static str],
    ) -> Result<Self, SearchError> {
        const COMMON_PAGE_SHARE: f64 = 0.55;
        const COMMON_WEIGHT: f64 = 0.30;
        const MIN_IDF_WEIGHT: f64 = 0.5;
        const MAX_IDF_WEIGHT: f64 = 4.5;
        const DIGIT_BONUS: f64 = 0.4;

        let total: f64 =
            connection.query_row("SELECT COUNT(*) FROM pages", (), |row| row.get(0))?;
        if total == 0.0 {
            return Ok(Self::default());
        }
        // Porter stems each unicode61 token without moving its byte boundaries.
        // For single complete ASCII tokens it covers every exact match. Prefixes
        // can change under stemming, and highlight() merges overlapping phrases.
        let use_porter = tables == [CHUNKS_FTS, PORTER_FTS];
        let any_complete = words.iter().any(Word::is_complete_ascii_word);
        let all_complete = words.iter().all(Word::is_complete_ascii_word);
        let mut porter_stmt = (use_porter && any_complete)
            .then(|| prepare_page_count(connection, &[PORTER_FTS]))
            .transpose()?;
        let mut all_stmt = (!(use_porter && all_complete))
            .then(|| prepare_page_count(connection, tables))
            .transpose()?;

        let mut terms = Vec::with_capacity(words.len());
        for word in words {
            let expression = word.expression();
            let stmt = if use_porter && word.is_complete_ascii_word() {
                porter_stmt.as_mut().expect("porter statement prepared")
            } else {
                all_stmt.as_mut().expect("full-table statement prepared")
            };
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
            let is_attribute = is_attribute(&word.text, share);
            terms.push(WeightedTerm {
                word,
                weight,
                is_attribute,
                has_postings: pages > 0.0,
            });
        }
        let groups = WordGroups::new(&terms, use_porter);
        Ok(Self {
            tables,
            use_porter,
            terms,
            groups,
        })
    }

    pub(super) fn uses_porter(&self) -> bool {
        self.use_porter
    }

    pub(super) fn tables_for(&self, word: &Word) -> &'static [&'static str] {
        if self.use_porter && word.is_complete_ascii_word() {
            &[PORTER_FTS]
        } else {
            self.tables
        }
    }

    pub(in crate::retrieval) fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Builds a Porter disjunction over complete ASCII attributes that had zero
    /// exact postings in the pinned index.
    pub(in crate::retrieval) fn missing_expression(&self) -> Option<String> {
        let missing: Vec<_> = self
            .terms
            .iter()
            .filter(|term| term.missing_attribute())
            .map(|term| term.word.expression())
            .collect();
        (!missing.is_empty()).then(|| missing.join(" OR "))
    }

    /// Returns the query-term indices of missing complete ASCII attributes.
    pub(in crate::retrieval) fn missing_attribute_indices(&self) -> Vec<usize> {
        self.terms
            .iter()
            .enumerate()
            .filter_map(|(index, term)| term.missing_attribute().then_some(index))
            .collect()
    }

    /// Finds candidate chunks missing all requested attributes.
    ///
    /// A chunk is supported when it matches any requested attribute or when its
    /// page's display title matches an attribute and the title's own date is
    /// eligible, independently of any section date. Absence from `unsupported`
    /// only proves support for rows passed into this call.
    pub(in crate::retrieval) fn attribute_support(
        &self,
        connection: &Connection,
        rows: &[ChunkRow],
        version: VersionFilter,
    ) -> Result<SupportReport, SearchError> {
        let mut has_attributes = false;
        let mut attributes = Vec::new();
        let mut all_complete = true;
        for term in &self.terms {
            if !term.is_attribute {
                continue;
            }
            has_attributes = true;
            if term.has_postings {
                all_complete &= term.word.is_complete_ascii_word();
                attributes.push(term.word.expression());
            }
        }
        if !has_attributes {
            return Ok(SupportReport::default());
        }
        let mut missing: HashSet<_> = rows.iter().map(|row| row.chunk_id).collect();
        if attributes.is_empty() {
            // Every requested attribute had zero postings anywhere in the index.
            return Ok(SupportReport {
                unsupported: missing,
            });
        }
        let mut unmatched_titles: HashMap<_, _> = rows
            .iter()
            .map(|row| (row.page_id, row.title.as_str()))
            .collect();
        let tables = if self.use_porter && all_complete {
            &[PORTER_FTS]
        } else {
            self.tables
        };
        let hits = matching_chunks(tables);
        let mut stmt = connection.prepare(&format!(
            "SELECT c.id, c.page_id, CASE WHEN c.match_field = 'title' THEN c.text END
             FROM ({hits}) h JOIN chunks c ON c.id = h.rowid"
        ))?;
        let mut matches = stmt.query([attributes.join(" OR ")])?;
        while let Some(hit) = matches.next()? {
            let chunk_id: i64 = hit.get(0)?;
            missing.remove(&chunk_id);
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
        Ok(SupportReport {
            unsupported: missing,
        })
    }

    /// Locates matching byte ranges on one page for turn and sentence scoring.
    ///
    /// On pages admitted via `--adaptive-stem` (`include_missing_porter == true`
    /// while global Porter is off), also locates Porter spans for the missing
    /// attributes and merges them into those same query-term slots, preserving
    /// original term identity and exact DF weights. Baseline pages always use
    /// exact positions only.
    pub(in crate::retrieval) fn conversation_terms(
        &mut self,
        connection: &Connection,
        page: i64,
        map: &LineMap<'_>,
        include_missing_porter: bool,
        capture_trace: bool,
    ) -> Result<LocatedTerms, SearchError> {
        if self.terms.is_empty() {
            return Ok((Vec::new(), LocateTimings::default(), None));
        }
        let (mut matches, mut timings) =
            positions::locate(self, connection, page, map, capture_trace)?;

        let mut fallback_trace = None;
        if include_missing_porter && !self.use_porter {
            let missing_indices = self.missing_attribute_indices();
            if !missing_indices.is_empty() {
                let t_fb = capture_trace.then(std::time::Instant::now);
                let (stemmed, fb_timings) = positions::locate_porter_fallback(
                    &self.terms,
                    &missing_indices,
                    connection,
                    page,
                    map,
                    capture_trace,
                )?;
                timings.sql_ms += fb_timings.sql_ms;
                timings.decode_ms += fb_timings.decode_ms;
                let mut novel_spans_count = 0usize;
                for (idx, stemmed_spans) in stemmed {
                    let target = &mut matches[idx];
                    if capture_trace {
                        novel_spans_count += stemmed_spans
                            .iter()
                            .filter(|span| target.binary_search(span).is_err())
                            .count();
                    }
                    target.extend(stemmed_spans);
                    target.sort_unstable();
                    target.dedup();
                }
                if let Some(t) = t_fb {
                    fallback_trace = Some(PorterFallbackTrace {
                        attempted_terms: missing_indices.len(),
                        novel_spans: novel_spans_count,
                        wall_ms: t.elapsed().as_secs_f64() * 1000.0,
                    });
                }
            }
        }

        let terms: Vec<(ConversationTerm, f64)> = matches
            .into_iter()
            .zip(&self.terms)
            .map(|(spans, term)| (ConversationTerm::Indexed(spans), term.weight))
            .collect();
        Ok((terms, timings, fallback_trace))
    }
}

fn prepare_page_count<'a>(
    connection: &'a Connection,
    tables: &[&str],
) -> rusqlite::Result<rusqlite::Statement<'a>> {
    let hits = matching_chunks(tables);
    connection.prepare(&format!(
        "SELECT COUNT(DISTINCT c.page_id) FROM ({hits}) h JOIN chunks c ON c.id = h.rowid"
    ))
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
