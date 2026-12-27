//! Locate the query terms in each page of a conversation.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use rusqlite::Connection;
use rusqlite::Rows;

use super::WeightedTerm;
use super::Weights;
use crate::evidence::LineMap;
use crate::evidence::choose_sentinels;
use crate::evidence::locate_highlighted_spans;
use crate::retrieval::coordinate;
use crate::retrieval::lookup::BODY_COLUMN;
use crate::retrieval_index::tokenizer;
use crate::search::SearchError;
use crate::search::quoted;

type Spans = Vec<(usize, usize)>;

/// FTS5 highlights a complete word only once, even when it matches
/// several terms. Use the same tokenizer to look up all the terms.
pub(super) struct WordGroups {
    stemmed: bool,
    expressions: Option<Vec<String>>,
    reverse_index: Option<Connection>,
}

impl WordGroups {
    pub(super) fn new(stemmed: bool) -> Self {
        Self {
            stemmed,
            expressions: None,
            reverse_index: None,
        }
    }

    fn expressions(&mut self, terms: &[WeightedTerm]) -> &[String] {
        self.expressions.get_or_insert_with(|| {
            // FTS5 checks each phrase for every hit. Bound that scan on long
            // lists and share one highlight pass on ordinary queries.
            const WORDS_PER_GROUP: usize = 32;
            terms
                .chunks(WORDS_PER_GROUP)
                .map(|chunk| {
                    let words: Vec<_> = chunk.iter().map(|term| term.word.expression()).collect();
                    format!("body:({})", words.join(" OR "))
                })
                .collect()
        })
    }

    /// Preserve source order within each term and query order between terms.
    fn assign(
        &mut self,
        terms: &[WeightedTerm],
        text: &str,
        spans: Spans,
    ) -> rusqlite::Result<Vec<Spans>> {
        let mut matches = vec![Vec::new(); terms.len()];
        if spans.is_empty() {
            return Ok(matches);
        }
        let index = match &self.reverse_index {
            Some(index) => index,
            None => self.reverse_index.insert(index_words(terms, self.stemmed)?),
        };
        let mut lookup = index.prepare("SELECT rowid FROM terms WHERE terms MATCH ?")?;
        let mut cache = HashMap::new();
        for (start, end) in spans {
            let word = &text[start..end];
            // One spelling can support several differently weighted terms,
            // as when "runs" matches both "run" and "running".
            let owners = match cache.entry(word) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(
                    lookup
                        .query_map([quoted(word)], |row| coordinate::<usize>(row, 0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?,
                ),
            };
            debug_assert!(
                !owners.is_empty(),
                "a highlighted word must match a query term"
            );
            for &i in owners.iter() {
                matches[i].push((start, end));
            }
        }
        Ok(matches)
    }
}

/// Read the matching byte ranges for each query term on one page.
pub(super) fn locate(
    weights: &mut Weights,
    connection: &Connection,
    page: i64,
    map: &LineMap<'_>,
) -> Result<Vec<Spans>, SearchError> {
    let (first, last): (i64, i64) = connection.query_row(
        "SELECT min(id), max(id) FROM chunks WHERE page_id = ?",
        [page],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let (start, end) = choose_sentinels(&[&map.text]);
    let mut statements = Vec::new();
    for table in weights.tables {
        statements.push(connection.prepare(&format!(
            "SELECT c.byte_start, highlight({table}, {BODY_COLUMN}, ?, ?)
             FROM {table} JOIN chunks c ON c.id = {table}.rowid
             WHERE {table} MATCH ? AND {table}.rowid BETWEEN ? AND ? AND c.page_id = ?"
        ))?);
    }
    let mut find_spans = |expressions: &[String]| -> Result<Spans, SearchError> {
        let mut spans = Vec::new();
        for expression in expressions {
            for stmt in &mut statements {
                let hits = stmt.query((&start, &end, expression, first, last, page))?;
                collect_spans(hits, map, &start, &end, &mut spans)?;
            }
        }
        // Chunks, tokenizers and groups can report the same match.
        spans.sort_unstable();
        spans.dedup();
        Ok(spans)
    };

    let matches = if let Some(groups) = &mut weights.groups {
        let spans = find_spans(groups.expressions(&weights.terms))?;
        groups.assign(&weights.terms, &map.text, spans)?
    } else {
        weights
            .terms
            .iter()
            .map(|term| find_spans(&[format!("body:{}", term.word.expression())]))
            .collect::<Result<_, _>>()?
    };
    Ok(matches)
}

fn collect_spans(
    mut hits: Rows<'_>,
    map: &LineMap<'_>,
    start: &str,
    end: &str,
    spans: &mut Spans,
) -> Result<(), SearchError> {
    while let Some(hit) = hits.next()? {
        let Some(base) = map.decoded_offset(coordinate(hit, 0)?) else {
            return Err(SearchError::MissingDocument);
        };
        let highlighted = hit.get::<_, String>(1)?;
        for (left, right) in locate_highlighted_spans(&highlighted, start, end) {
            if map.text.get(base + left..base + right).is_some() {
                spans.push((base + left, base + right));
            }
        }
    }
    Ok(())
}

/// Index the query with the same tokenizer as the passages.
fn index_words(terms: &[WeightedTerm], stemmed: bool) -> rusqlite::Result<Connection> {
    let mut index = Connection::open_in_memory()?;
    let transaction = index.transaction()?;
    transaction.execute_batch(&format!(
        "CREATE VIRTUAL TABLE terms USING fts5(word, tokenize='{}')",
        tokenizer(stemmed)
    ))?;
    {
        let mut add = transaction.prepare("INSERT INTO terms(rowid, word) VALUES (?, ?)")?;
        for (i, term) in (0_i64..).zip(terms) {
            add.execute((i, &term.word.text))?;
        }
    }
    transaction.commit()?;
    Ok(index)
}
