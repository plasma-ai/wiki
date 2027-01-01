//! Locate the query terms in each page of a conversation.

use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::hash_map::Entry;
use std::time::Instant;

use rusqlite::Connection;
use rusqlite::Rows;
use rusqlite::Statement;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

use super::WeightedTerm;
use super::Weights;
use crate::evidence::LineMap;
use crate::evidence::choose_sentinels;
use crate::evidence::locate_highlighted_spans;
use crate::retrieval::CHUNK_ID_BATCH;
use crate::retrieval::CHUNKS_FTS;
use crate::retrieval::PORTER_FTS;
use crate::retrieval::coordinate;
use crate::retrieval::lookup::BODY_COLUMN;
use crate::retrieval_index::tokenizer;
use crate::search::SearchError;
use crate::search::quoted;

type Spans = Vec<(usize, usize)>;

/// Sub-phase timings inside [`locate`], populated only when tracing is enabled.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct LocateTimings {
    pub(crate) sql_ms: f64,
    pub(crate) decode_ms: f64,
}

/// FTS5 highlights a complete word only once, even when it matches
/// several terms. For exact complete ASCII words we scan digest-verified
/// non-NUL ASCII chunks directly with `unicode61` ASCII token boundaries
/// (`0-9`, `A-Z`, `a-z`) and fall back to SQLite `highlight()` on any
/// non-ASCII, NUL, or invalid coordinate chunk.
pub(super) struct WordGroups {
    stemmed: bool,
    indices: Vec<usize>,
    grouped: Vec<bool>,
    expressions: Option<Vec<String>>,
    /// Lowercase ASCII token -> query term indices (exact complete ASCII words only).
    ascii_owners: HashMap<String, Vec<usize>>,
    min_len: usize,
    max_len: usize,
    reverse_index: Option<Connection>,
}

impl WordGroups {
    /// Groups complete ASCII terms together so a single exceptional term
    /// (contraction, compound, prefix or non-ASCII word) cannot disable
    /// batching for the rest of the query.
    pub(super) fn new(terms: &[WeightedTerm], stemmed: bool) -> Option<Self> {
        let mut indices = Vec::new();
        let mut grouped = vec![false; terms.len()];
        let mut ascii_owners: HashMap<String, Vec<usize>> = HashMap::new();
        let mut min_len = usize::MAX;
        let mut max_len = 0usize;
        for (i, term) in terms.iter().enumerate() {
            if term.word.is_complete_ascii_word() {
                indices.push(i);
                grouped[i] = true;
                if !stemmed {
                    let lower = term.word.text.to_ascii_lowercase();
                    min_len = min_len.min(lower.len());
                    max_len = max_len.max(lower.len());
                    ascii_owners.entry(lower).or_default().push(i);
                }
            }
        }
        // Unstemmed queries benefit from direct ASCII scanning even for a single word.
        let min_grouped = if stemmed { 2 } else { 1 };
        (indices.len() >= min_grouped).then_some(Self {
            stemmed,
            indices,
            grouped,
            expressions: None,
            ascii_owners,
            min_len,
            max_len,
            reverse_index: None,
        })
    }

    fn is_grouped(&self, index: usize) -> bool {
        self.grouped.get(index).copied().unwrap_or(false)
    }

    fn expressions(&mut self, terms: &[WeightedTerm]) -> &[String] {
        let indices = &self.indices;
        self.expressions.get_or_insert_with(|| {
            // FTS5 checks each phrase for every hit. Bound that scan on long
            // lists and share one pass on ordinary queries.
            const WORDS_PER_GROUP: usize = 32;
            indices
                .chunks(WORDS_PER_GROUP)
                .map(|chunk| {
                    let words: Vec<_> = chunk.iter().map(|&i| terms[i].word.expression()).collect();
                    format!("body:({})", words.join(" OR "))
                })
                .collect()
        })
    }

    /// Scans a non-NUL ASCII chunk slice with `unicode61` ASCII token boundaries
    /// (`[0-9A-Za-z]+`) and appends `(base + tok_start, base + tok_end)` spans
    /// for matching query terms.
    fn scan_ascii_chunk(&self, base: usize, slice: &str, matches: &mut [Spans]) {
        let bytes = slice.as_bytes();
        let len = bytes.len();
        let mut scratch: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < len {
            if !bytes[i].is_ascii_alphanumeric() {
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let tok_len = i - start;
            if tok_len < self.min_len || tok_len > self.max_len {
                continue;
            }
            scratch.clear();
            scratch.extend(bytes[start..i].iter().map(u8::to_ascii_lowercase));
            let key =
                std::str::from_utf8(&scratch).expect("ASCII alphanumeric bytes are valid UTF-8");
            if let Some(owners) = self.ascii_owners.get(key) {
                let span = (base + start, base + i);
                for &owner in owners {
                    matches[owner].push(span);
                }
            }
        }
    }

    /// Preserve source order within each term and query order between terms.
    fn assign(
        &mut self,
        terms: &[WeightedTerm],
        text: &str,
        spans: Spans,
        matches: &mut [Spans],
    ) -> rusqlite::Result<()> {
        if spans.is_empty() {
            return Ok(());
        }
        let index = match &self.reverse_index {
            Some(index) => index,
            None => self
                .reverse_index
                .insert(index_words(terms, &self.indices, self.stemmed)?),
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
        Ok(())
    }
}

/// Read the matching byte ranges for each query term on one page.
pub(super) fn locate(
    weights: &mut Weights,
    connection: &Connection,
    page: i64,
    map: &LineMap<'_>,
    capture_trace: bool,
) -> Result<(Vec<Spans>, LocateTimings), SearchError> {
    let mut timings = LocateTimings::default();
    let t0 = capture_trace.then(Instant::now);
    let (first, last): (i64, i64) = connection.query_row(
        "SELECT min(id), max(id) FROM chunks WHERE page_id = ?",
        [page],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if let Some(t) = t0 {
        timings.sql_ms += t.elapsed().as_secs_f64() * 1000.0;
    }

    let mut sentinels: Option<(String, String)> = None;
    let mut statements: HashMap<&'static str, Statement<'_>> = HashMap::new();
    let prepare = |table: &'static str| -> rusqlite::Result<Statement<'_>> {
        connection.prepare(&format!(
            "SELECT c.byte_start, highlight({table}, {BODY_COLUMN}, ?, ?)
             FROM {table} JOIN chunks c ON c.id = {table}.rowid
             WHERE {table} MATCH ? AND {table}.rowid BETWEEN ? AND ? AND c.page_id = ?"
        ))
    };

    let mut matches = vec![Vec::new(); weights.terms.len()];
    let uses_porter = weights.uses_porter();
    let group_tables: &[&str] = if uses_porter {
        &[PORTER_FTS]
    } else {
        weights.tables
    };
    let exact_ascii_fast = !uses_porter && weights.tables == [CHUNKS_FTS];

    if let Some(groups) = &mut weights.groups {
        if exact_ascii_fast {
            locate_exact_ascii_group(
                groups,
                &weights.terms,
                connection,
                page,
                first,
                last,
                map,
                &mut matches,
                &mut sentinels,
                capture_trace,
                &mut timings,
            )?;
        } else {
            let expressions = groups.expressions(&weights.terms).to_vec();
            let (start, end) = sentinels.get_or_insert_with(|| choose_sentinels(&[&map.text]));
            let spans = find_spans_highlighted(
                &mut statements,
                prepare,
                group_tables,
                &expressions,
                first,
                last,
                page,
                map,
                start,
                end,
                capture_trace,
                &mut timings,
            )?;
            let t_dec = capture_trace.then(Instant::now);
            groups.assign(&weights.terms, &map.text, spans, &mut matches)?;
            if let Some(t) = t_dec {
                timings.decode_ms += t.elapsed().as_secs_f64() * 1000.0;
            }
        }
    }

    for (i, term) in weights.terms.iter().enumerate() {
        if weights
            .groups
            .as_ref()
            .is_some_and(|groups| groups.is_grouped(i))
        {
            continue;
        }
        let tables = weights.tables_for(&term.word);
        let (start, end) = sentinels.get_or_insert_with(|| choose_sentinels(&[&map.text]));
        matches[i] = find_spans_highlighted(
            &mut statements,
            prepare,
            tables,
            &[format!("body:{}", term.word.expression())],
            first,
            last,
            page,
            map,
            start,
            end,
            capture_trace,
            &mut timings,
        )?;
    }
    Ok((matches, timings))
}

/// Runs a `PORTER_FTS` position lookup for the missing attribute indices on a
/// page admitted via `--adaptive-stem`.
pub(super) fn locate_porter_fallback(
    terms: &[WeightedTerm],
    indices: &[usize],
    connection: &Connection,
    page: i64,
    map: &LineMap<'_>,
    capture_trace: bool,
) -> Result<(Vec<(usize, Spans)>, LocateTimings), SearchError> {
    let mut timings = LocateTimings::default();
    if indices.is_empty() {
        return Ok((Vec::new(), timings));
    }
    let t0 = capture_trace.then(Instant::now);
    let (first, last): (i64, i64) = connection.query_row(
        "SELECT min(id), max(id) FROM chunks WHERE page_id = ?",
        [page],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if let Some(t) = t0 {
        timings.sql_ms += t.elapsed().as_secs_f64() * 1000.0;
    }

    let (start, end) = choose_sentinels(&[&map.text]);
    let mut stmt = connection.prepare(&format!(
        "SELECT c.byte_start, highlight({PORTER_FTS}, {BODY_COLUMN}, ?, ?)
         FROM {PORTER_FTS} JOIN chunks c ON c.id = {PORTER_FTS}.rowid
         WHERE {PORTER_FTS} MATCH ? AND {PORTER_FTS}.rowid BETWEEN ? AND ? AND c.page_id = ?"
    ))?;

    let mut out = Vec::with_capacity(indices.len());
    for &idx in indices {
        let expr = format!("body:{}", terms[idx].word.expression());
        let mut spans = Vec::new();
        let t_sql = capture_trace.then(Instant::now);
        let hits = stmt.query((&start, &end, &expr, first, last, page))?;
        collect_spans(hits, map, &start, &end, &mut spans)?;
        if let Some(t) = t_sql {
            timings.sql_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        spans.sort_unstable();
        spans.dedup();
        if !spans.is_empty() {
            out.push((idx, spans));
        }
    }
    Ok((out, timings))
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper sharing prepared query state and trace timings"
)]
fn locate_exact_ascii_group(
    groups: &mut WordGroups,
    terms: &[WeightedTerm],
    connection: &Connection,
    page: i64,
    first: i64,
    last: i64,
    map: &LineMap<'_>,
    matches: &mut [Spans],
    sentinels: &mut Option<(String, String)>,
    capture_trace: bool,
    timings: &mut LocateTimings,
) -> Result<(), SearchError> {
    let expressions = groups.expressions(terms).to_vec();
    let mut coord_stmt = connection.prepare(&format!(
        "SELECT c.id, c.byte_start, c.byte_end
         FROM {CHUNKS_FTS} JOIN chunks c ON c.id = {CHUNKS_FTS}.rowid
         WHERE {CHUNKS_FTS} MATCH ? AND {CHUNKS_FTS}.rowid BETWEEN ? AND ? AND c.page_id = ?"
    ))?;

    let mut seen_chunks: HashSet<i64> = HashSet::new();
    let mut fallback_ids: Vec<i64> = Vec::new();
    let mut chunk_coords: Vec<(i64, u64, u64)> = Vec::new();

    for expression in &expressions {
        let t_sql = capture_trace.then(Instant::now);
        let mut rows = coord_stmt.query((expression, first, last, page))?;
        while let Some(row) = rows.next()? {
            let chunk_id: i64 = row.get(0)?;
            if seen_chunks.insert(chunk_id) {
                let raw_start: u64 = coordinate(row, 1)?;
                let raw_end: u64 = coordinate(row, 2)?;
                chunk_coords.push((chunk_id, raw_start, raw_end));
            }
        }
        if let Some(t) = t_sql {
            timings.sql_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
    }

    let t_dec = capture_trace.then(Instant::now);
    for &(chunk_id, raw_start, raw_end) in &chunk_coords {
        let Some(start) = map.decoded_offset(raw_start) else {
            return Err(SearchError::MissingDocument);
        };
        let valid_fast = map
            .decoded_offset(raw_end)
            .filter(|&end| end >= start)
            .and_then(|end| map.text.get(start..end))
            .filter(|slice| is_fast_ascii_or_safe_punct(slice));
        if let Some(slice) = valid_fast {
            groups.scan_ascii_chunk(start, slice, matches);
        } else {
            fallback_ids.push(chunk_id);
        }
    }
    if let Some(t) = t_dec {
        timings.decode_ms += t.elapsed().as_secs_f64() * 1000.0;
    }

    if !fallback_ids.is_empty() {
        fallback_ids.sort_unstable();
        let (start, end) = sentinels.get_or_insert_with(|| choose_sentinels(&[&map.text]));
        let mut fb_spans = Vec::new();
        for batch in fallback_ids.chunks(CHUNK_ID_BATCH) {
            let min_id = batch[0];
            let max_id = batch[batch.len() - 1];
            let placeholders = vec!["?"; batch.len()].join(", ");
            let sql = format!(
                "SELECT c.byte_start, highlight({CHUNKS_FTS}, {BODY_COLUMN}, ?, ?)
                 FROM {CHUNKS_FTS} JOIN chunks c ON c.id = {CHUNKS_FTS}.rowid
                 WHERE {CHUNKS_FTS} MATCH ? AND {CHUNKS_FTS}.rowid BETWEEN ? AND ?
                   AND +{CHUNKS_FTS}.rowid IN ({placeholders})"
            );
            let mut stmt = connection.prepare(&sql)?;
            for expression in &expressions {
                let t_sql = capture_trace.then(Instant::now);
                let params = [
                    Value::Text(start.clone()),
                    Value::Text(end.clone()),
                    Value::Text(expression.clone()),
                    Value::Integer(min_id),
                    Value::Integer(max_id),
                ];
                let params = params
                    .into_iter()
                    .chain(batch.iter().copied().map(Value::Integer));
                let hits = stmt.query(params_from_iter(params))?;
                collect_spans(hits, map, start, end, &mut fb_spans)?;
                if let Some(t) = t_sql {
                    timings.sql_ms += t.elapsed().as_secs_f64() * 1000.0;
                }
            }
        }
        let t_dec = capture_trace.then(Instant::now);
        fb_spans.sort_unstable();
        fb_spans.dedup();
        groups.assign(terms, &map.text, fb_spans, matches)?;
        if let Some(t) = t_dec {
            timings.decode_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
    }

    // Overlapping chunks (or fallback merges) can report the same occurrence twice.
    let t_dedup = capture_trace.then(Instant::now);
    for &idx in &groups.indices {
        matches[idx].sort_unstable();
        matches[idx].dedup();
    }
    if let Some(t) = t_dedup {
        timings.decode_ms += t.elapsed().as_secs_f64() * 1000.0;
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper sharing prepared SQLite statements and trace timings"
)]
fn find_spans_highlighted<'c>(
    statements: &mut HashMap<&'static str, Statement<'c>>,
    prepare: impl Fn(&'static str) -> rusqlite::Result<Statement<'c>>,
    tables: &[&'static str],
    expressions: &[String],
    first: i64,
    last: i64,
    page: i64,
    map: &LineMap<'_>,
    start: &str,
    end: &str,
    capture_trace: bool,
    timings: &mut LocateTimings,
) -> Result<Spans, SearchError> {
    let mut spans = Vec::new();
    for &table in tables {
        let stmt = match statements.entry(table) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(prepare(table)?),
        };
        for expression in expressions {
            let t_sql = capture_trace.then(Instant::now);
            let hits = stmt.query((start, end, expression, first, last, page))?;
            collect_spans(hits, map, start, end, &mut spans)?;
            if let Some(t) = t_sql {
                timings.sql_ms += t.elapsed().as_secs_f64() * 1000.0;
            }
        }
    }
    // Chunks, tokenizers and groups can report the same match.
    spans.sort_unstable();
    spans.dedup();
    Ok(spans)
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
        let highlighted = hit.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
        for (left, right) in locate_highlighted_spans(highlighted, start, end) {
            if map.text.get(base + left..base + right).is_some() {
                spans.push((base + left, base + right));
            }
        }
    }
    Ok(())
}

/// Returns true when `slice` contains only non-NUL ASCII bytes plus UTF-8
/// separator-only NBSP (`U+00A0`) and verified General Punctuation
/// (`U+2000..=U+2064`, `U+206A..=U+206F`—including `—`, `–`, `‘`, `’`, `“`, `”`,
/// `•`, and `…`), where SQLite `unicode61 remove_diacritics 2` token boundaries
/// match `[0-9A-Za-z]+` exactly. Explicitly excludes `U+2065..=U+2069` (unassigned
/// in Unicode 6.1 and treated as token characters by SQLite `unicode61`), NUL
/// bytes, and all other non-ASCII text, which fall back to SQLite `highlight()`.
fn is_fast_ascii_or_safe_punct(slice: &str) -> bool {
    let bytes = slice.as_bytes();
    if slice.is_ascii() {
        return !bytes.contains(&0);
    }
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0 {
            return false;
        }
        if b < 0x80 {
            i += 1;
        } else if b == 0xC2 && bytes.get(i + 1) == Some(&0xA0) {
            i += 2;
        } else if b == 0xE2
            && let (Some(&b1), Some(&b2)) = (bytes.get(i + 1), bytes.get(i + 2))
            && ((b1 == 0x80 && (0x80..=0xBF).contains(&b2))
                || (b1 == 0x81 && ((0x80..=0xA4).contains(&b2) || (0xAA..=0xAF).contains(&b2))))
        {
            i += 3;
        } else {
            return false;
        }
    }
    true
}

/// Index the grouped query terms with the same tokenizer as the passages.
fn index_words(
    terms: &[WeightedTerm],
    indices: &[usize],
    stemmed: bool,
) -> rusqlite::Result<Connection> {
    let mut index = Connection::open_in_memory()?;
    let transaction = index.transaction()?;
    transaction.execute_batch(&format!(
        "CREATE VIRTUAL TABLE terms USING fts5(word, tokenize='{}')",
        tokenizer(stemmed)
    ))?;
    {
        let mut add = transaction.prepare("INSERT INTO terms(rowid, word) VALUES (?, ?)")?;
        for &i in indices {
            let rowid = i64::try_from(i).expect("term index fits in i64");
            add.execute((rowid, &terms[i].word.text))?;
        }
    }
    transaction.commit()?;
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_punct_fast_path_matches_live_sqlite_unicode61_separator_table() {
        let conn = Connection::open_in_memory().expect("open sqlite in-memory");
        conn.execute_batch(&format!(
            "CREATE VIRTUAL TABLE probe USING fts5(body, tokenize='{}')",
            tokenizer(false)
        ))
        .expect("create probe fts5");

        let check_separator = |ch: char| -> bool {
            let text = format!("foo{ch}bar");
            conn.execute("DELETE FROM probe", []).expect("clear probe");
            conn.execute("INSERT INTO probe(body) VALUES (?)", [&text])
                .expect("insert probe");
            let foo_hits: i64 = conn
                .query_row(
                    "SELECT count(*) FROM probe WHERE probe MATCH 'foo'",
                    [],
                    |row| row.get(0),
                )
                .expect("query foo");
            let bar_hits: i64 = conn
                .query_row(
                    "SELECT count(*) FROM probe WHERE probe MATCH 'bar'",
                    [],
                    |row| row.get(0),
                )
                .expect("query bar");
            foo_hits == 1 && bar_hits == 1
        };

        assert!(is_fast_ascii_or_safe_punct("hello world — test ‘quoted’"));
        assert!(!is_fast_ascii_or_safe_punct("has\0nul"));
        assert!(!is_fast_ascii_or_safe_punct("café"));

        // Verify NBSP (U+00A0) and every code point in General Punctuation (U+2000..=U+206F).
        let candidates = std::iter::once('\u{00A0}').chain('\u{2000}'..='\u{206F}');
        for ch in candidates {
            let s = format!("foo{ch}bar");
            let fast = is_fast_ascii_or_safe_punct(&s);
            let is_sep = check_separator(ch);
            if ('\u{2065}'..='\u{2069}').contains(&ch) {
                assert!(
                    !fast,
                    "U+{:04X} must NOT be accepted by fast path",
                    ch as u32
                );
            } else {
                assert!(fast, "U+{:04X} should be accepted by fast path", ch as u32);
                assert!(
                    is_sep,
                    "U+{:04X} accepted by fast path must be a strict SQLite unicode61 separator",
                    ch as u32
                );
            }
        }
    }
}
