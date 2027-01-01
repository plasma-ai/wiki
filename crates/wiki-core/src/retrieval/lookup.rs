//! Candidate queries and source highlights from the passage index.

use std::collections::HashMap;
use std::ops::Range;

use rusqlite::Connection;
use rusqlite::OptionalExtension as _;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

use super::CHUNK_ID_BATCH;
use super::CHUNKS_FTS;
use super::ChunkRow;
use super::PORTER_FTS;
use super::PassageQuery;
use crate::evidence::SourceSpan;
use crate::evidence::choose_sentinels;
use crate::evidence::locate_highlighted_spans;
use crate::evidence::match_anchor;
use crate::search::SearchError;
use crate::search::map_passage_query_error;

// BM25 takes weights in index order (title, heading, tags, body, description).
const CHUNK_BM25_WEIGHTS: &str = "3.0, 5.0, 2.0, 1.0, 2.0";
const TITLE_COLUMN: usize = 0;
const HEADING_COLUMN: usize = 1;
const TAGS_COLUMN: usize = 2;
pub(super) const BODY_COLUMN: usize = 3;
const DESCRIPTION_COLUMN: usize = 4;

// Each possible copy needs at most two IDs, the description and the body.
const COPY_BATCH: usize = CHUNK_ID_BATCH / 2;

/// Completes a `scored(id, page_id, ordinal, score)` query.
/// Lower scores come first, whether they are BM25 ranks or negated timestamps.
/// Reserve one passage per page before filling spare slots, then restore
/// the original order for ranking. Only ties between pages need the path.
/// Fetch it after the per-page sort to avoid copying it for every match.
/// Only the limited selection needs to be read twice to resolve quotes.
const PAGE_CANDIDATES: &str = "), ranked AS NOT MATERIALIZED (
    SELECT *, row_number() OVER (PARTITION BY page_id ORDER BY score, ordinal) AS position
    FROM scored
), selected AS (
    SELECT r.id, r.score, p.path, r.ordinal
    FROM ranked r JOIN pages p ON p.id = r.page_id
    ORDER BY r.position > 1, r.score, p.path, r.ordinal LIMIT ?
)";

const RANKED_CHUNKS: &str = " SELECT id, score, NULL FROM selected ORDER BY score, path, ordinal";

/// Rank a description and the passages it may quote at their own scores.
/// Look for copies among all eligible hits on the page, even when only
/// the description made the candidate limit.
const RANKED_EXCERPTS: &str = "
    SELECT id, score, NULL AS quoted_description, path, ordinal FROM selected
    UNION ALL
    SELECT hit.id, hit.score, s.id, s.path, hit.ordinal
    FROM selected s JOIN chunks c ON c.id = s.id
    JOIN scored hit ON hit.page_id = c.page_id
    JOIN chunks body ON body.id = hit.id
    WHERE c.match_field = 'desc' AND body.match_field IS NULL
      AND instr(body.text, c.text) > 0
    ORDER BY score, path, ordinal";

/// Chunk IDs and BM25 scores in rank order for each tokenizer.
pub(super) struct Matches {
    pub(super) lexical: Vec<(i64, f64)>,
    pub(super) stemmed: Vec<(i64, f64)>,
}

pub(super) fn matches(
    search: &PassageQuery<'_>,
    expression: &str,
    limit: i64,
) -> Result<Matches, SearchError> {
    let query = |table| {
        let hits = full_text(search, table, expression, limit);
        map_passage_query_error(hits, expression)
    };
    Ok(Matches {
        lexical: query(CHUNKS_FTS)?,
        stemmed: if search.use_porter {
            query(PORTER_FTS)?
        } else {
            Vec::new()
        },
    })
}

pub(super) fn full_text(
    search: &PassageQuery<'_>,
    table: &str,
    expression: &str,
    limit: i64,
) -> rusqlite::Result<Vec<(i64, f64)>> {
    let mut sql = format!(
        "WITH scored AS MATERIALIZED (
                SELECT c.id, c.page_id, c.ordinal, \
                       bm25({table}, {CHUNK_BM25_WEIGHTS}) AS score \
                FROM {table} JOIN chunks c ON c.id = {table}.rowid \
                JOIN pages p ON p.id = c.page_id WHERE {table} MATCH ?"
    );
    let mut params = vec![Value::Text(expression.to_owned())];
    search.eligibility.append(&mut sql, &mut params);

    sql.push_str(PAGE_CANDIDATES);
    sql.push_str(if search.subject.raw {
        RANKED_CHUNKS
    } else {
        RANKED_EXCERPTS
    });
    params.push(Value::Integer(limit));

    let mut stmt = search.connection.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;
    let mut hits = Vec::new();
    let mut copies = Vec::new();
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        let quoted = row.get(2)?;
        hits.push((id, row.get(1)?, quoted));
        if let Some(description) = quoted {
            copies.push(QuoteCandidate {
                description,
                body: id,
                rank: copies.len(),
            });
        }
    }
    if !copies.is_empty() {
        let replacements = find_copies(search.connection, table, expression, &mut copies)?;
        hits.retain(|&(id, _, quoted)| match quoted {
            Some(desc) => replacements.get(&desc).is_some_and(|&(_, body)| body == id),
            None => !replacements.contains_key(&id),
        });
        // Both rows for a passage have the same score, path and ordinal.
        hits.dedup_by_key(|hit| hit.0);
    }
    Ok(hits.into_iter().map(|(id, score, _)| (id, score)).collect())
}

/// Queries body passages inside the calendar window and active version snapshot.
/// Select the newest first so the candidate limit preserves recency rank.
pub(super) fn calendar(search: &PassageQuery<'_>, limit: i64) -> Result<Vec<i64>, SearchError> {
    let mut sql = String::from(
        "WITH scored AS (
            SELECT c.id, c.page_id, c.ordinal,
                   -COALESCE(c.event_us, p.event_us, p.created_us) AS score
            FROM chunks c JOIN pages p ON p.id = c.page_id
            WHERE c.match_field IS NULL",
    );
    let mut params = Vec::new();
    search.eligibility.append(&mut sql, &mut params);
    sql.push_str(PAGE_CANDIDATES);
    sql.push_str(RANKED_CHUNKS);
    params.push(Value::Integer(limit));
    let mut stmt = search.connection.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| r.get::<_, i64>(0))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(SearchError::from)
}

/// A match belongs to the chunk text, or solely to its enclosing heading.
pub(super) enum Highlights {
    Text(Vec<(usize, usize)>),
    Heading(SourceSpan, Range<usize>),
}

/// Gets matching bytes from the tokenizer. Prefixes, folded accents and
/// Porter stems need not appear literally in the text.
pub(super) fn highlights(
    search: &PassageQuery<'_>,
    row: &ChunkRow,
    expression: &str,
    porter_only: bool,
) -> Result<Highlights, SearchError> {
    let (start, end) = choose_sentinels(&[&row.text, &row.heading]);
    let mut heading_matches = Vec::new();
    let mut body_only = false;
    let column = match row.match_field.as_deref() {
        Some("title") => TITLE_COLUMN,
        Some("tags") => TAGS_COLUMN,
        Some("desc") => DESCRIPTION_COLUMN,
        _ => BODY_COLUMN,
    };
    let mut matches = Vec::new();
    let tables: &[&str] = if porter_only {
        &[PORTER_FTS]
    } else {
        search.tables()
    };
    for table in tables {
        let sql = format!(
            "SELECT highlight({table}, {column}, ?1, ?2), \
                    highlight({table}, {HEADING_COLUMN}, ?1, ?2) \
             FROM {table} WHERE rowid = ?3 AND {table} MATCH ?4"
        );
        let highlighted = search
            .connection
            .query_row(&sql, (&start, &end, row.chunk_id, expression), |r| {
                let value = r.get_ref(0)?.as_str()?;
                let heading = r.get_ref(1)?.as_str()?;
                Ok((
                    locate_highlighted_spans(value, &start, &end),
                    locate_highlighted_spans(heading, &start, &end),
                ))
            })
            .optional()?;
        if let Some((body, heading)) = highlighted {
            body_only |= !body.is_empty() && heading.is_empty();
            matches.extend(body);
            heading_matches.extend(heading);
        }
    }
    // The first chunk also includes the heading in its body. Prefer a
    // match outside that line, even if only the stemmed index found it.
    if let Some(span) = row.heading_span
        && !heading_matches.is_empty()
    {
        let in_body = |&(_, end): &(usize, usize)| row.span.byte_start + end as u64 > span.byte_end;
        if !matches.iter().any(in_body) {
            heading_matches.sort_unstable();
            return Ok(Highlights::Heading(
                span,
                match_anchor(&row.heading, &heading_matches),
            ));
        }
        // A complete body match needs no extra heading from the other
        // tokenizer. Keep the heading if the query required both fields.
        if body_only {
            matches.retain(in_body);
        }
    }
    // Keep matches from both indexes in source order. A phrase on one
    // index can overlap a single-word highlight on the other.
    matches.sort_unstable();
    matches.dedup_by(|next, previous| {
        if next.0 >= previous.1 {
            return false;
        }
        previous.1 = previous.1.max(next.1);
        true
    });
    Ok(Highlights::Text(matches))
}

/// Original text and the byte spans matched by one tokenizer.
struct MatchedText {
    text: String,
    spans: Vec<(usize, usize)>,
}

struct QuoteCandidate {
    description: i64,
    body: i64,
    rank: usize,
}

/// Reads bodies in index order to avoid rescanning long pages. The best
/// matching copy wins by its original search rank.
fn find_copies(
    connection: &Connection,
    table: &str,
    expression: &str,
    copies: &mut [QuoteCandidate],
) -> rusqlite::Result<HashMap<i64, (usize, i64)>> {
    copies.sort_unstable_by_key(|copy| copy.body);
    let mut best = HashMap::new();
    let mut matched = HashMap::new();
    for batch in copies.chunks(COPY_BATCH) {
        // A description can recur in many batches. Read it only once
        // and skip copies ranked below a known match.
        let mut ids = Vec::new();
        for copy in batch {
            if best
                .get(&copy.description)
                .is_some_and(|&(rank, _)| rank <= copy.rank)
            {
                continue;
            }
            ids.push(copy.body);
            if !matched.contains_key(&copy.description) {
                ids.push(copy.description);
            }
        }
        if ids.is_empty() {
            continue;
        }
        ids.sort_unstable();
        ids.dedup();
        highlight_copies(connection, table, expression, &ids, &mut matched)?;
        for copy in batch {
            let Some(passage) = matched.remove(&copy.body) else {
                continue;
            };
            if quotes_description(&passage, &matched[&copy.description]) {
                let candidate = (copy.rank, copy.body);
                let winner = best.entry(copy.description).or_insert(candidate);
                *winner = (*winner).min(candidate);
            }
        }
    }
    Ok(best)
}

/// Gets matching bytes from FTS5 for both fields in one scan per batch.
fn highlight_copies(
    connection: &Connection,
    table: &str,
    expression: &str,
    ids: &[i64],
    matched: &mut HashMap<i64, MatchedText>,
) -> rusqlite::Result<()> {
    let placeholders = vec!["?"; ids.len()].join(", ");
    let mut stmt = connection.prepare(&format!(
        "SELECT id, text FROM chunks WHERE id IN ({placeholders})"
    ))?;
    let rows = stmt.query_map(params_from_iter(ids), |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut texts = rows.collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let columns: Vec<_> = texts.values().map(String::as_str).collect();
    let (start, end) = choose_sentinels(&columns);

    // A plain rowid IN restarts MATCH for every row. The unary + leaves
    // FTS5 with just the bounds and filters the scan before highlighting.
    let sql = format!(
        "SELECT rowid, highlight({table}, \
                 CASE WHEN desc IS NULL THEN {BODY_COLUMN} ELSE {DESCRIPTION_COLUMN} END, ?, ?)
             FROM {table} WHERE {table} MATCH ? AND rowid BETWEEN ? AND ?
               AND +rowid IN ({placeholders})"
    );
    let params = [
        Value::Text(start.clone()),
        Value::Text(end.clone()),
        Value::Text(expression.to_owned()),
        Value::Integer(ids[0]),
        Value::Integer(ids[ids.len() - 1]),
    ];
    let params = params
        .into_iter()
        .chain(ids.iter().copied().map(Value::Integer));
    let mut stmt = connection.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)?;
        let value = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
        let spans = locate_highlighted_spans(value, &start, &end);
        let text = texts
            .remove(&id)
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        matched.insert(id, MatchedText { text, spans });
    }
    if !texts.is_empty() {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}

/// A description can end mid-word. Every match must survive in the
/// copy, which may also match more terms. Align the first highlight
/// with each possible match so overlapping copies count too.
fn quotes_description(body: &MatchedText, desc: &MatchedText) -> bool {
    let Some(&(first, _)) = desc.spans.first() else {
        return false;
    };
    body.spans.iter().any(|&(at, _)| {
        let Some(offset) = at.checked_sub(first) else {
            return false;
        };
        body.text
            .get(offset..)
            .is_some_and(|text| text.starts_with(&desc.text))
            && desc.spans.iter().all(|&(start, end)| {
                body.spans
                    .binary_search(&(offset + start, offset + end))
                    .is_ok()
            })
    })
}
