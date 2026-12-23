//! Locate matching text in the original page for opt-in evidence and dated queries.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::OptionalExtension as _;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use wiki_pytext::text;

use super::BM25_WEIGHTS;
use super::CREATE_TABLES;
use super::EvidenceReport;
use super::HEADING;
use super::Query;
use super::QueryMode;
use super::SELECT_FILES;
use super::SearchError;
use super::SearchOptions;
use super::append_scope_filter;
use super::file_row;
use super::map_fts_query_error;
use super::match_expressions;
use super::normalized_query_terms;
use super::normalized_score;
use super::page_meta;
use crate::cache::Signature;
use crate::context::Context;
use crate::evidence::EvidenceHit;
use crate::evidence::LineMap;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::choose_sentinels;
use crate::evidence::extract_body_passages;
use crate::evidence::locate_highlighted_spans;
use crate::read;
use crate::relative::RelativePath;
use crate::settings::TimestampPolicy;
use crate::temporal::TimeFilter;

/// Rank and highlight against one snapshot, then attach physical source spans.
#[expect(
    clippy::too_many_arguments,
    reason = "the page search parameters and the index snapshot used to rank them"
)]
pub(super) fn extract(
    connection: &Connection,
    root: &Path,
    policy: &TimestampPolicy,
    scope: &RelativePath,
    query: &Query<'_>,
    limit: NonZeroU64,
    options: &SearchOptions,
    context: Context<'_>,
) -> Result<EvidenceReport, SearchError> {
    let plan = match_expressions(query, options.mode, CREATE_TABLES)?;
    let max_passages = options.passages.map_or(1, NonZeroUsize::get);
    let mode_used = plan.primary_mode;
    let candidates = execute_candidate_rows(
        connection,
        &plan.primary,
        scope,
        options.candidate_limit(limit),
    )?;
    // A tag restricts which pages qualify. It is never evidence for the query.
    let expression = if query.tag.is_some() {
        match_expressions(
            &Query {
                tag: None,
                ..*query
            },
            mode_used,
            CREATE_TABLES,
        )?
        .primary
    } else {
        plan.primary
    };
    let mut signatures =
        connection.prepare(&format!("{SELECT_FILES} WHERE path = ? AND fts_rowid = ?"))?;
    let dated = if options.time.is_empty() {
        None
    } else {
        let projection = Connection::open_in_memory()?;
        projection.execute_batch(CREATE_TABLES)?;
        Some(projection)
    };
    let evaluated_count = candidates.len();
    let max_positive = candidates.first().map_or(0.0, |row| (-row.rank).max(0.0));
    let query_terms = normalized_query_terms(query);
    let take = usize::try_from(limit.get()).unwrap_or(usize::MAX);
    let mut hits = Vec::with_capacity(take.min(candidates.len()));

    // Bound the number of full highlighted bodies held at once and stay
    // below SQLite's parameter limit even for a large candidate pool.
    for batch in candidates.chunks(64) {
        context.check_interrupt()?;
        let mut highlights = if dated.is_none() {
            let ids: Vec<_> = batch.iter().map(|row| row.rowid).collect();
            fetch_batched_highlights(
                connection,
                &expression,
                &ids,
                HIGHLIGHT_START,
                HIGHLIGHT_END,
            )?
        } else {
            HashMap::new()
        };
        for row in batch {
            context.check_interrupt()?;
            let Some(raw_bytes) = row.read(root, &mut signatures)? else {
                continue;
            };
            let Ok(line_map) = LineMap::from_raw_bytes(&raw_bytes) else {
                continue;
            };
            let (frontmatter, body) = wiki_format::parse_page(&line_map.text);
            let body_offset = line_map.text.len() - body.len();

            let (meta, page_dates) = page_meta(&row.path, frontmatter.as_ref(), policy);

            let (start_sentinel, end_sentinel) = choose_sentinels(&line_map.text);
            let highlight = if let Some(projection) = &dated {
                project_page(
                    connection,
                    projection,
                    row.rowid,
                    &line_map,
                    body_offset,
                    options.time,
                    page_dates.event_at.or(page_dates.created_at),
                )?;
                fetch_batched_highlights(
                    projection,
                    &expression,
                    &[1],
                    &start_sentinel,
                    &end_sentinel,
                )?
                .remove(&1)
            } else if start_sentinel == HIGHLIGHT_START && end_sentinel == HIGHLIGHT_END {
                highlights.remove(&row.rowid)
            } else {
                fetch_batched_highlights(
                    connection,
                    &expression,
                    &[row.rowid],
                    &start_sentinel,
                    &end_sentinel,
                )?
                .remove(&row.rowid)
            };
            let Some(effective_hl) = highlight else {
                continue;
            };

            let positive = (-row.rank).max(0.0);
            let coverage = highlight_term_coverage(
                &query_terms,
                &effective_hl,
                &start_sentinel,
                &end_sentinel,
            );
            let normalized_score = normalized_score(positive, max_positive, coverage);
            if let Some(floor) = options.min_score
                && normalized_score < floor
            {
                continue;
            }

            let mut passages = extract_body_passages(
                &line_map,
                body_offset,
                &effective_hl.body,
                (&start_sentinel, &end_sentinel),
                max_passages,
                options,
                &page_dates,
            );

            // When the match occurred exclusively in metadata (title/desc/headings/tags),
            // identify the matching field explicitly instead of fabricating a body match.
            if passages.is_empty()
                && let Some(meta_passage) = build_metadata_passage(
                    &line_map,
                    frontmatter.as_ref(),
                    &effective_hl,
                    &start_sentinel,
                    &end_sentinel,
                    &page_dates,
                    options.time,
                )
            {
                passages.push(meta_passage);
            }

            if !options.time.is_empty() {
                passages.retain(|passage| {
                    let effective_ts = passage.event_at.or(meta.event_at).or(meta.created_at);
                    options.time.matches(effective_ts)
                });
                if passages.is_empty() {
                    continue;
                }
            }

            hits.push(EvidenceHit {
                path: row.path.clone(),
                score: positive,
                normalized_score,
                meta,
                passages,
            });
            if hits.len() >= take {
                break;
            }
        }

        if hits.len() == take {
            break;
        }
    }
    if hits.is_empty() && plan.fallback.is_some() {
        let fallback = SearchOptions {
            mode: QueryMode::Any,
            ..*options
        };
        return extract(
            connection, root, policy, scope, query, limit, &fallback, context,
        );
    }
    Ok(EvidenceReport {
        order_chronologically: false,
        hits,
        candidates: evaluated_count,
        mode_used,
    })
}

/// Default Private-Use-Area highlight sentinels used for batched `highlight()`.
const HIGHLIGHT_START: &str = "\u{E000}\u{00AB}";
/// Closing default PUA highlight sentinel.
const HIGHLIGHT_END: &str = "\u{00BB}\u{E001}";

/// Lightweight ranked rowid entry returned by candidate selection.
struct CandidateRow {
    /// FTS5 `rowid`.
    rowid: i64,
    /// Page path as spelled on disk.
    path: String,
    /// Weighted BM25 score (more negative is better).
    rank: f64,
}

impl CandidateRow {
    /// The FTS path must belong to the walked page with this rowid.
    /// Recheck after reading so an edit cannot move the highlighted spans.
    fn read(
        &self,
        root: &Path,
        signatures: &mut rusqlite::Statement<'_>,
    ) -> Result<Option<Vec<u8>>, SearchError> {
        let Some(signature) = signatures
            .query_row((&self.path, self.rowid), |record| {
                file_row(record).map(|(_, signature, _)| signature)
            })
            .optional()?
        else {
            return Ok(None);
        };
        let Ok(relative) = RelativePath::new(&self.path) else {
            return Ok(None);
        };
        let Ok(raw_bytes) = read::read_bytes(root, &relative) else {
            return Ok(None);
        };
        let Ok(metadata) = fs::symlink_metadata(root.join(&self.path)) else {
            return Ok(None);
        };
        if signature != Signature::from_metadata(&metadata) {
            return Ok(None);
        }
        Ok(Some(raw_bytes))
    }
}

/// Highlighted columns returned by a single batched `highlight()` query.
struct HighlightedRow {
    /// Highlighted `title` column (column 0).
    title: String,
    /// Highlighted `desc` column (column 1).
    desc: String,
    /// Highlighted `headings` column (column 2).
    headings: String,
    /// Highlighted `tags` column (column 3).
    tags: String,
    /// Highlighted `body` column (column 4).
    body: String,
}

/// Selects the top `limit` `(rowid, path, bm25)` candidates for `expression`.
fn execute_candidate_rows(
    connection: &Connection,
    expression: &str,
    scope: &RelativePath,
    limit: NonZeroU64,
) -> Result<Vec<CandidateRow>, SearchError> {
    let mut sql = format!(
        "SELECT rowid, path, bm25(notes_fts, {BM25_WEIGHTS}) FROM notes_fts WHERE notes_fts MATCH ?"
    );
    let mut parameters = vec![Value::Text(expression.to_owned())];
    append_scope_filter(&mut sql, &mut parameters, scope);
    sql.push_str(&format!(
        " ORDER BY bm25(notes_fts, {BM25_WEIGHTS}), path LIMIT ?"
    ));
    parameters.push(Value::Integer(
        i64::try_from(limit.get()).unwrap_or(i64::MAX),
    ));
    let rows = (|| {
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(parameters), |row| {
            Ok(CandidateRow {
                rowid: row.get(0)?,
                path: row.get(1)?,
                rank: row.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
    })();
    map_fts_query_error(rows, expression, CREATE_TABLES)
}

/// Fetches highlighted `title`, `desc`, `headings`, `tags`, and `body` columns
/// for `rowids` in a single FTS5 query.
fn fetch_batched_highlights(
    connection: &Connection,
    expression: &str,
    rowids: &[i64],
    start_sentinel: &str,
    end_sentinel: &str,
) -> Result<HashMap<i64, HighlightedRow>, SearchError> {
    let placeholders = (0..rowids.len())
        .map(|index| format!("?{}", index + 4))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT rowid, \
         highlight(notes_fts, 0, ?1, ?2), \
         highlight(notes_fts, 1, ?1, ?2), \
         highlight(notes_fts, 2, ?1, ?2), \
         highlight(notes_fts, 3, ?1, ?2), \
         highlight(notes_fts, 4, ?1, ?2) \
         FROM notes_fts WHERE notes_fts MATCH ?3 AND +rowid IN ({placeholders})"
    );
    let mut parameters: Vec<Value> = Vec::with_capacity(3 + rowids.len());
    parameters.push(Value::Text(start_sentinel.to_owned()));
    parameters.push(Value::Text(end_sentinel.to_owned()));
    parameters.push(Value::Text(expression.to_owned()));
    for &id in rowids {
        parameters.push(Value::Integer(id));
    }
    let rows = (|| {
        let mut statement = connection.prepare(&sql)?;
        let mapped = statement.query_map(params_from_iter(parameters), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                HighlightedRow {
                    title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    desc: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    headings: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    tags: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    body: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                },
            ))
        })?;
        let mut out = HashMap::with_capacity(rowids.len());
        for item in mapped {
            let (id, hl) = item?;
            out.insert(id, hl);
        }
        Ok(out)
    })();
    map_fts_query_error(rows, expression, CREATE_TABLES)
}

/// An enclosing dated heading takes precedence over the page date.
fn line_date(map: &LineMap<'_>, index: usize, page_date: Option<i64>) -> Option<i64> {
    map.heading_for_line(index)
        .and_then(|heading| heading.date.as_ref().map(|(_, date)| *date))
        .or(page_date)
}

/// Re-evaluate the complete expression on eligible sections together. Dropping
/// individual highlights after a page match would allow two sides of an AND
/// to come from opposite sides of a date cutoff. Blank whole lines byte for
/// byte so FTS5 still points into the original source.
fn project_page(
    connection: &Connection,
    projection: &Connection,
    rowid: i64,
    map: &LineMap<'_>,
    body_offset: usize,
    time: TimeFilter,
    page_date: Option<i64>,
) -> Result<(), SearchError> {
    let mut body = map.text.as_bytes()[body_offset..].to_vec();
    for (index, line) in map.lines.iter().enumerate() {
        if line.decoded_start < body_offset {
            continue;
        }
        if !time.matches(line_date(map, index, page_date)) {
            body[line.decoded_start - body_offset..line.decoded_end - body_offset].fill(b' ');
        }
    }
    let body = std::str::from_utf8(&body).expect("whole lines were replaced with ASCII");
    let headings = HEADING.findall(body).join(" ");
    let (title, desc, tags): (String, String, String) = if time.matches(page_date) {
        connection.query_row(
            "SELECT title, desc, tags FROM notes_fts WHERE rowid = ?",
            [rowid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?
    } else {
        (String::new(), String::new(), String::new())
    };
    projection.execute(
        "INSERT OR REPLACE INTO notes_fts(rowid, title, desc, headings, tags, body) VALUES (1, ?, ?, ?, ?, ?)",
        (title, desc, headings, tags, body),
    )?;
    Ok(())
}

/// Computes exact query-term coverage in `[0.0, 1.0]` from highlighted FTS5
/// fields.
fn highlight_term_coverage(
    query_terms: &[String],
    hl: &HighlightedRow,
    start_sentinel: &str,
    end_sentinel: &str,
) -> f64 {
    if query_terms.is_empty() {
        return 0.0;
    }
    let mut matched_tokens: BTreeSet<String> = BTreeSet::new();
    for field in [&hl.title, &hl.desc, &hl.headings, &hl.tags, &hl.body] {
        let mut cursor = 0_usize;
        while let Some(rel_start) = field[cursor..].find(start_sentinel) {
            let content_start = cursor + rel_start + start_sentinel.len();
            let Some(rel_end) = field[content_start..].find(end_sentinel) else {
                break;
            };
            let token = text::lower(&field[content_start..content_start + rel_end]);
            if !token.is_empty() {
                matched_tokens.insert(token);
            }
            cursor = content_start + rel_end + end_sentinel.len();
        }
    }
    let matched = query_terms
        .iter()
        .filter(|term| {
            matched_tokens
                .iter()
                .any(|tok| tok == term.as_str() || tok.starts_with(term.as_str()))
        })
        .count();
    let matched_f = f64::from(u32::try_from(matched).unwrap_or(u32::MAX));
    let total_f = f64::from(u32::try_from(query_terms.len()).unwrap_or(u32::MAX));
    matched_f / total_f
}

/// Builds an explicit metadata-only passage when an FTS5 hit matched only
/// `title`, `desc`, `headings`, or `tags` rather than `body`.
fn build_metadata_passage(
    line_map: &LineMap<'_>,
    frontmatter: Option<&wiki_format::Frontmatter>,
    hl: &HighlightedRow,
    start_sentinel: &str,
    end_sentinel: &str,
    page_dates: &crate::temporal::PageDates,
    time: TimeFilter,
) -> Option<Passage> {
    let candidates = [
        ("title", &hl.title),
        ("desc", &hl.desc),
        ("headings", &hl.headings),
        ("tags", &hl.tags),
    ];
    for (field_name, field_hl) in candidates {
        let matches = locate_highlighted_spans(field_hl, start_sentinel, end_sentinel);
        if let Some(&(start, _)) = matches.first() {
            let plain = field_hl
                .replace(start_sentinel, "")
                .replace(end_sentinel, "");
            let mut date = None;
            let range = if field_name == "headings" {
                let range = heading_source(
                    line_map,
                    start,
                    time,
                    page_dates.event_at.or(page_dates.created_at),
                )?;
                let line = line_map.line_index_for_decoded_offset(range.start)?;
                date = line_map
                    .heading_for_line(line)
                    .and_then(|heading| heading.date.as_ref());
                Some(range)
            } else {
                frontmatter.and_then(|block| field_source(block, field_name, &plain, &matches))
            };
            let span = if let Some(range) = range {
                let first = line_map.line_index_for_decoded_offset(range.start)?;
                let last = line_map.line_index_for_decoded_offset(range.end - 1)?;
                line_map.span_for_lines(first, last)
            } else {
                // A match in the filename has no bytes in the page.
                SourceSpan {
                    byte_start: 0,
                    byte_end: 0,
                    line_start: 1,
                    line_end: 1,
                }
            };
            return Some(Passage {
                span,
                heading: None,
                heading_line: None,
                event_date: date
                    .map(|(date, _)| date.clone())
                    .or_else(|| page_dates.event_date.clone()),
                event_at: date.map(|(_, at)| *at).or(page_dates.event_at),
                text: plain,
                match_field: Some(field_name.to_owned()),
                role: None,
                resolved_dates: Vec::new(),
            });
        }
    }
    None
}

/// The title column joins the filename stem, name and title. Only the last
/// two can point to lines in the page.
fn field_source(
    block: &wiki_format::Frontmatter,
    field: &str,
    value: &str,
    matches: &[(usize, usize)],
) -> Option<std::ops::Range<usize>> {
    let key = if field == "title" {
        let title = block.title().ok()?;
        let name = block.name().ok()?.unwrap_or_default();
        let (key, _) = [("title", title), ("name", name)]
            .into_iter()
            .find(|(_, part)| {
                value.rfind(part).is_some_and(|offset| {
                    matches
                        .iter()
                        .any(|&(start, end)| offset <= start && end <= offset + part.len())
                })
            })?;
        key
    } else {
        field
    };
    Some(block.field_span(key).unwrap_or(0..block.as_str().len()))
}

/// Locate the heading in the body using the same space-separated captures
/// that populate the headings column.
fn heading_source(
    map: &LineMap<'_>,
    start: usize,
    time: TimeFilter,
    page_date: Option<i64>,
) -> Option<std::ops::Range<usize>> {
    let (_, body) = wiki_format::split_page(&map.text);
    let base = map.text.len() - body.len();
    let mut offset = 0;
    for heading in HEADING.finditer(body) {
        let range = heading.range();
        let index = map.line_index_for_decoded_offset(base + range.start)?;
        if !time.matches(line_date(map, index, page_date)) {
            continue;
        }
        offset += heading.get(1)?.len();
        if start < offset {
            return Some(base + range.start..base + range.end);
        }
        offset += 1;
    }
    None
}
