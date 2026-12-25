//! Locate matching text in the original page for opt-in evidence and dated queries.

use std::fs;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::OptionalExtension as _;
use rusqlite::Statement;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use wiki_pytext::path::PurePath;

use super::BM25_WEIGHTS;
use super::CREATE_TABLES;
use super::EvidenceReport;
use super::HEADING;
use super::MAX_SNIPPET_TOKENS;
use super::MatchPlan;
use super::Query;
use super::QueryMode;
use super::Ranked;
use super::SELECT_FILES;
use super::SNIPPET_ELLIPSIS;
use super::SNIPPET_END;
use super::SNIPPET_START;
use super::SearchError;
use super::SearchOptions;
use super::append_scope_filter;
use super::check_expression;
use super::file_row;
use super::indexed_title;
use super::map_fts_query_error;
use super::match_expressions;
use super::normalized_score;
use super::page_meta;
use super::quoted;
use crate::cache::Signature;
use crate::context::Context;
use crate::evidence::EvidenceHit;
use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::choose_sentinels;
use crate::evidence::extract_body_passages;
use crate::evidence::fts_text;
use crate::evidence::locate_highlighted_spans;
use crate::evidence::match_anchor;
use crate::read;
use crate::relative::RelativePath;
use crate::settings::TimestampPolicy;
use crate::temporal::PageDates;
use crate::temporal::TimeFilter;

/// Apply the same floor as evidence output before rendering native snippets.
pub(super) fn filtered_snippets(
    connection: &Connection,
    scope: &RelativePath,
    query: &Query<'_>,
    options: &SearchOptions,
    limit: NonZeroU64,
    context: Context<'_>,
) -> Result<Vec<Ranked>, SearchError> {
    let plan = match_expressions(query, options.mode, CREATE_TABLES)?;
    let tokens = options.snippet_tokens.clamp(1, MAX_SNIPPET_TOKENS);
    let local = page_index(query, options)?;
    let local = local.as_ref();
    let index = local.unwrap_or(connection);
    let mut snippet = index.prepare(&format!(
        "SELECT snippet(notes_fts, 4, '{SNIPPET_START}', '{SNIPPET_END}', \
        '{SNIPPET_ELLIPSIS}', {tokens}) FROM notes_fts WHERE notes_fts MATCH ? AND rowid = ?"
    ))?;
    plan.execute(|expression, mode| {
        let scoring = Scoring::new(index, &plan, mode)?;
        let candidates = Candidates {
            connection,
            scope,
            limit,
            options,
            context,
        };
        let (hits, _) = candidates.select(expression, local, scoring, |row, id, scoring| {
            let score = scoring.score(id, -row.rank)?;
            if options.min_score.is_some_and(|floor| score < floor) {
                return Ok(None);
            }
            let snippet = snippet.query_row((expression, id), |record| {
                record.get::<_, Option<String>>(0)
            })?;
            Ok(Some(Ranked {
                path: row.path,
                snippet: snippet.unwrap_or_default(),
                rank: row.rank,
            }))
        })?;
        Ok(hits)
    })
}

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
    let mode_used = plan.primary_mode;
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
        plan.primary.clone()
    };
    let mut signatures = connection.prepare(&format!("{SELECT_FILES} WHERE path = ?"))?;
    let mut candidates = Candidates {
        connection,
        scope,
        limit,
        options,
        context,
    };
    let projected_scope = RelativePath::root();
    let scope_index;
    let ranking = if !options.time.is_empty() && query.raw {
        // Removing a section can make a NOT, anchor or proximity query
        // match. Only the eligible fields are safe to search for candidates.
        check_expression(&expression, CREATE_TABLES)?;
        scope_index = candidates.project_scope(root, policy, query.tag, &mut signatures)?;
        candidates.connection = &scope_index;
        candidates.scope = &projected_scope;
        &expression
    } else {
        &plan.primary
    };
    let project_each_page = !options.time.is_empty() && !query.raw;
    let local = page_index(query, options)?;
    let evidence = local.as_ref().unwrap_or(candidates.connection);
    let copy = local.as_ref().filter(|_| !project_each_page);
    let mut metadata =
        evidence.prepare("SELECT title, desc, tags FROM notes_fts WHERE rowid = ?")?;
    let mut highlight = evidence.prepare(HIGHLIGHT)?;
    let scoring = Scoring::new(evidence, &plan, mode_used)?;
    let (hits, candidates) = candidates.select(ranking, copy, scoring, |row, id, scoring| {
        let Some(raw_bytes) = row.read(root, &mut signatures)? else {
            return Ok(None);
        };
        let Some(page) = Page::parse(&row.path, &raw_bytes, options.time, policy) else {
            return Ok(None);
        };
        let id = if project_each_page {
            page.project(connection, evidence, &row, 1, options.time)?;
            1
        } else {
            id
        };
        // The indexed fields include the filename and decoded YAML escapes
        // which need not appear literally in the page.
        let (start, end) = metadata.query_row([id], |record| {
            let field = |i| record.get_ref(i)?.as_str().map_err(rusqlite::Error::from);
            Ok(choose_sentinels(&[
                &page.map.text,
                field(0)?,
                field(1)?,
                field(2)?,
            ]))
        })?;
        let Some(fields) = highlight
            .query_row((&start, &end, &expression, id), HighlightedRow::from_row)
            .optional()?
        else {
            return Ok(None);
        };
        let passages = page.passages(&fields, (&start, &end), options);
        if passages.is_empty() && !options.time.is_empty() {
            return Ok(None);
        }
        let score = -row.rank;
        let normalized_score = scoring.score(id, score)?;
        if options
            .min_score
            .is_some_and(|floor| normalized_score < floor)
        {
            return Ok(None);
        }
        Ok(Some(EvidenceHit {
            meta: page.meta,
            path: row.path,
            score,
            normalized_score,
            passages,
        }))
    })?;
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
        candidates,
        mode_used,
    })
}

/// The same ranked rows feed snippet and evidence selection.
struct Candidates<'a> {
    connection: &'a Connection,
    scope: &'a RelativePath,
    limit: NonZeroU64,
    options: &'a SearchOptions,
    context: Context<'a>,
}

impl Candidates<'_> {
    /// Read ranked pages until the result is full or the candidate budget runs out.
    fn select<T>(
        &self,
        expression: &str,
        local: Option<&Connection>,
        mut scoring: Scoring<'_>,
        mut select: impl FnMut(CandidateRow, i64, &mut Scoring<'_>) -> Result<Option<T>, SearchError>,
    ) -> Result<(Vec<T>, usize), SearchError> {
        let mut sql = format!(
            "SELECT rowid, path, bm25(notes_fts, {BM25_WEIGHTS}) AS score \
             FROM notes_fts WHERE notes_fts MATCH ?"
        );
        let mut parameters = vec![Value::Text(expression.to_owned())];
        append_scope_filter(&mut sql, &mut parameters, self.scope);
        sql.push_str(" ORDER BY score, path");
        // Keep the ordinary top-N sort bounded. If a stale page leaves a gap,
        // reuse the limit as an offset in the same snapshot. An explicit cap
        // always ends the search.
        let unfiltered = self.options.min_score.is_none() && self.options.time.is_empty();
        let cap = self.options.candidates.or(unfiltered.then_some(self.limit));
        let first = if let Some(cap) = cap {
            parameters.push(Value::Integer(i64::try_from(cap.get()).unwrap_or(i64::MAX)));
            " LIMIT ?"
        } else {
            ""
        };
        let rest =
            (unfiltered && self.options.candidates.is_none()).then_some(" LIMIT -1 OFFSET ?");
        let take = usize::try_from(self.limit.get()).unwrap_or(usize::MAX);
        let mut hits = Vec::new();
        let mut evaluated = 0;
        for bounds in std::iter::once(first).chain(rest) {
            let mut statement = self.connection.prepare(&format!("{sql}{bounds}"))?;
            let rows = statement.query_map(params_from_iter(&parameters), |row| {
                Ok(CandidateRow {
                    rowid: row.get(0)?,
                    path: row.get(1)?,
                    rank: row.get(2)?,
                })
            })?;
            for row in rows {
                self.context.check_interrupt()?;
                let row = map_fts_query_error(row, expression, CREATE_TABLES)?;
                evaluated += 1;
                // An explicit candidate count describes the whole ranked pool.
                // Count any remaining rows without reading or highlighting pages.
                if hits.len() == take {
                    continue;
                }
                // Only an eligible page establishes the best score. Count weaker
                // rows but skip their text if even full term coverage falls short.
                if let (Some(floor), Some(best)) = (self.options.min_score, scoring.best)
                    && normalized_score(-row.rank, best, 1.0) < floor
                {
                    continue;
                }
                let id = if let Some(index) = local {
                    copy_fields(self.connection, index, row.rowid)?;
                    1
                } else {
                    row.rowid
                };
                if let Some(hit) = select(row, id, &mut scoring)? {
                    hits.push(hit);
                    if hits.len() == take && self.options.candidates.is_none() {
                        return Ok((hits, evaluated));
                    }
                }
            }
            if evaluated < take {
                break;
            }
        }
        Ok((hits, evaluated))
    }

    /// Rank raw matches together so the same document frequencies apply to
    /// every row. A temporary SQLite database can spill to disk on large trees.
    fn project_scope(
        &self,
        root: &Path,
        policy: &TimestampPolicy,
        tag: Option<&str>,
        signatures: &mut Statement<'_>,
    ) -> Result<Connection, SearchError> {
        let mut projection = Connection::open("")?;
        let transaction = projection.transaction()?;
        transaction.execute_batch(CREATE_TABLES)?;
        let mut sql = "SELECT rowid, path FROM notes_fts WHERE 1".to_owned();
        let mut parameters = Vec::new();
        if let Some(tag) = tag {
            sql.push_str(" AND notes_fts MATCH ?");
            parameters.push(Value::Text(format!("tags:{}", quoted(tag))));
        }
        append_scope_filter(&mut sql, &mut parameters, self.scope);
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(parameters), |record| {
            Ok(CandidateRow {
                rowid: record.get(0)?,
                path: record.get(1)?,
                rank: 0.0,
            })
        })?;
        for row in rows {
            self.context.check_interrupt()?;
            let row = row?;
            let Some(raw) = row.read(root, signatures)? else {
                continue;
            };
            if let Some(page) = Page::parse(&row.path, &raw, self.options.time, policy) {
                page.project(
                    self.connection,
                    &transaction,
                    &row,
                    row.rowid,
                    self.options.time,
                )?;
            }
        }
        transaction.commit()?;
        Ok(projection)
    }
}

/// Ordinary dated searches recheck eligible fields one page at a time.
/// Use the same small index for prefixes since a prefix lookup by rowid
/// can rescan the full list of matches for every candidate.
fn page_index(
    query: &Query<'_>,
    options: &SearchOptions,
) -> Result<Option<Connection>, SearchError> {
    let prefix = query.prefix || query.raw && query.text.contains('*');
    if !prefix && (options.time.is_empty() || query.raw) {
        return Ok(None);
    }
    let index = Connection::open_in_memory()?;
    index.execute_batch(CREATE_TABLES)?;
    Ok(Some(index))
}

/// Copy the exact indexed fields, including any text retained after a read error.
fn copy_fields(source: &Connection, target: &Connection, rowid: i64) -> rusqlite::Result<()> {
    source.query_row(
        "SELECT title, desc, headings, tags, body FROM notes_fts WHERE rowid = ?",
        [rowid],
        |row| {
            target.execute(
                "INSERT OR REPLACE INTO notes_fts(rowid, title, desc, headings, tags, body) \
                 VALUES (1, ?, ?, ?, ?, ?)",
                (
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ),
            )?;
            Ok(())
        },
    )
}

/// Normalize against the first eligible match, independent of the result limit.
struct Scoring<'a> {
    best: Option<f64>,
    terms: &'a [String],
    matches: Statement<'a>,
}

impl<'a> Scoring<'a> {
    fn new(
        connection: &'a Connection,
        plan: &'a MatchPlan,
        mode: QueryMode,
    ) -> Result<Self, SearchError> {
        let terms = if mode == QueryMode::Any {
            plan.any_terms.as_slice()
        } else {
            &[]
        };
        let matches = connection.prepare(
            "SELECT EXISTS(SELECT 1 FROM notes_fts WHERE notes_fts MATCH ? AND rowid = ?)",
        )?;
        Ok(Self {
            best: None,
            terms,
            matches,
        })
    }

    /// Strict matches satisfy the entire expression. For disjunctions let
    /// FTS5 check each term against the same fields and tokenizer as the match.
    fn score(&mut self, id: i64, score: f64) -> Result<f64, SearchError> {
        let best = *self.best.get_or_insert(score);
        if self.terms.len() <= 1 {
            return Ok(normalized_score(score, best, 1.0));
        }
        let mut matched = 0.0;
        for term in self.terms {
            if self
                .matches
                .query_row((term, id), |row| row.get::<_, bool>(0))?
            {
                matched += 1.0;
            }
        }
        let total = f64::from(u32::try_from(self.terms.len()).unwrap_or(u32::MAX));
        Ok(normalized_score(score, best, matched / total))
    }
}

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
        signatures: &mut Statement<'_>,
    ) -> Result<Option<Vec<u8>>, SearchError> {
        let Some((signature, rowid)) = signatures
            .query_row([&self.path], |record| {
                file_row(record).map(|(_, signature, rowid)| (signature, rowid))
            })
            .optional()?
        else {
            return Ok(None);
        };
        if rowid != Some(self.rowid) {
            return Err(SearchError::MissingDocument);
        }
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

/// Highlighted columns returned by a single `highlight()` query.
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

/// The ranked query has already computed BM25 across all matching pages.
/// Seek to the selected row for the much larger highlighted fields.
const HIGHLIGHT: &str = "SELECT highlight(notes_fts, 0, ?1, ?2), \
    highlight(notes_fts, 1, ?1, ?2), highlight(notes_fts, 2, ?1, ?2), \
    highlight(notes_fts, 3, ?1, ?2), highlight(notes_fts, 4, ?1, ?2) \
    FROM notes_fts WHERE notes_fts MATCH ?3 AND rowid = ?4";

impl HighlightedRow {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            title: row.get(0)?,
            desc: row.get(1)?,
            headings: row.get(2)?,
            tags: row.get(3)?,
            body: row.get(4)?,
        })
    }
}

/// An enclosing dated heading takes precedence over the page date.
fn line_date(map: &LineMap<'_>, index: usize, page_date: Option<i64>) -> Option<i64> {
    map.heading_for_line(index)
        .and_then(|heading| heading.date.as_ref().map(|(_, date)| *date))
        .or(page_date)
}

/// The same decoded source supplies date eligibility and physical citations.
struct Page<'a> {
    stem: &'a str,
    map: LineMap<'a>,
    frontmatter: Option<wiki_format::Frontmatter>,
    body_offset: usize,
    meta: PageMeta,
    dates: PageDates,
}

impl<'a> Page<'a> {
    fn parse(
        path: &'a str,
        raw: &'a [u8],
        time: TimeFilter,
        policy: &TimestampPolicy,
    ) -> Option<Self> {
        let map = LineMap::from_raw_bytes(raw).ok()?;
        let (frontmatter, body) = wiki_format::parse_page(&map.text);
        let body_offset = map.text.len() - body.len();
        let (meta, dates) = page_meta(path, frontmatter.as_ref(), policy);
        // A wholly ineligible document would add an empty row to the
        // projected index, changing BM25 statistics for the eligible pages.
        if !time.matches(dates.event_at.or(dates.created_at))
            && !map
                .headings
                .iter()
                .any(|heading| time.matches(heading.date.as_ref().map(|(_, date)| *date)))
        {
            return None;
        }
        Some(Self {
            stem: PurePath::stem_of(path),
            map,
            frontmatter,
            body_offset,
            meta,
            dates,
        })
    }

    /// Re-evaluate the complete expression on eligible sections together.
    /// Blank whole lines byte for byte so FTS5 still points into the original.
    fn project(
        &self,
        connection: &Connection,
        projection: &Connection,
        row: &CandidateRow,
        target: i64,
        time: TimeFilter,
    ) -> Result<(), SearchError> {
        let map = &self.map;
        let body_offset = self.body_offset;
        let page_date = self.dates.event_at.or(self.dates.created_at);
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
        let headings = self
            .heading_spans(time)
            .map(|(_, span)| &map.text[span])
            .collect::<Vec<_>>()
            .join(" ");
        let (title, desc, tags): (String, String, String) = if time.matches(page_date) {
            connection.query_row(
                "SELECT title, desc, tags FROM notes_fts WHERE rowid = ?",
                [row.rowid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?
        } else {
            (String::new(), String::new(), String::new())
        };
        projection.execute(
            "INSERT OR REPLACE INTO notes_fts(rowid, path, title, desc, headings, tags, body) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            (
                target,
                &row.path,
                title,
                desc,
                fts_text(&headings),
                tags,
                fts_text(body),
            ),
        )?;
        Ok(())
    }

    /// Prefer matching body windows. Metadata-only hits cite the field
    /// that matched rather than an unrelated part of the body.
    fn passages(
        &self,
        fields: &HighlightedRow,
        markers: (&str, &str),
        options: &SearchOptions,
    ) -> Vec<Passage> {
        let limit = options.passages.map_or(1, NonZeroUsize::get);
        let passages = extract_body_passages(
            &self.map,
            self.body_offset,
            &fields.body,
            markers,
            limit,
            options,
            &self.dates,
        );
        if !passages.is_empty() {
            return passages;
        }
        self.metadata_passages(fields, markers, options.time, limit)
    }

    /// Metadata matches belong to individual fields or headings, even when
    /// the index joins several headings into a single column.
    fn metadata_passages(
        &self,
        hl: &HighlightedRow,
        (start, end): (&str, &str),
        time: TimeFilter,
        limit: usize,
    ) -> Vec<Passage> {
        let mut passages = Vec::new();
        let candidates = [
            ("title", &hl.title),
            ("desc", &hl.desc),
            ("headings", &hl.headings),
            ("tags", &hl.tags),
        ];
        for (field, highlighted) in candidates {
            let matches = locate_highlighted_spans(highlighted, start, end);
            if matches.is_empty() {
                continue;
            }
            if field == "headings" {
                self.append_headings(&matches, time, limit, &mut passages);
            } else {
                let plain = highlighted.replace(start, "").replace(end, "");
                let range = self
                    .frontmatter
                    .as_ref()
                    .and_then(|block| field_source(block, field, self.stem, &matches));
                let span = if let Some(range) = range {
                    let Some(first) = self.map.line_index_for_decoded_offset(range.start) else {
                        continue;
                    };
                    let Some(last) = self.map.line_index_for_decoded_offset(range.end - 1) else {
                        continue;
                    };
                    self.map.span_for_lines(first, last)
                } else {
                    // A match in the filename has no bytes in the page.
                    SourceSpan {
                        byte_start: 0,
                        byte_end: 0,
                        line_start: 1,
                        line_end: 1,
                    }
                };
                passages.push(Passage {
                    span,
                    heading: None,
                    heading_line: None,
                    event_date: self.dates.event_date.clone(),
                    event_at: self.dates.event_at,
                    anchor: match_anchor(&plain, &matches),
                    text: plain,
                    match_field: Some(field.to_owned()),
                    role: None,
                    resolved_dates: Vec::new(),
                });
            }
            if passages.len() == limit {
                break;
            }
        }
        passages
    }

    /// The heading pattern can cross blank lines. Filter the original captures
    /// so blanking a section cannot change the text or offsets of later headings.
    fn heading_spans(
        &self,
        time: TimeFilter,
    ) -> impl Iterator<Item = (usize, std::ops::Range<usize>)> {
        let map = &self.map;
        let page_date = self.dates.event_at.or(self.dates.created_at);
        HEADING
            .finditer(&map.text[self.body_offset..])
            .filter_map(move |heading| {
                let capture = heading
                    .span(1)
                    .expect("the heading pattern captures its text");
                let span = self.body_offset + capture.start..self.body_offset + capture.end;
                let line = map.line_index_for_decoded_offset(span.start)?;
                time.matches(line_date(map, line, page_date))
                    .then_some((line, span))
            })
    }

    /// Map the space-separated captures in the headings column back to
    /// physical lines. Multiple highlights on the same line count only once.
    fn append_headings(
        &self,
        matches: &[(usize, usize)],
        time: TimeFilter,
        limit: usize,
        passages: &mut Vec<Passage>,
    ) {
        let map = &self.map;
        let dates = &self.dates;
        let mut offset = 0;
        for (line, capture) in self.heading_spans(time) {
            let base = offset;
            let end = offset + capture.len();
            let first = matches.partition_point(|&(_, end)| end <= offset);
            offset = end + 1;
            if first == matches.len() {
                break;
            }
            if matches[first].0 >= end {
                continue;
            }
            let date = map.heading_for_line(line).and_then(|h| h.date.as_ref());
            // A phrase can span two captures in the headings column.
            let prefix = capture.start - map.lines[line].decoded_start;
            let (left, right) = matches[first];
            let anchor = prefix + left.saturating_sub(base)..prefix + right.min(end) - base;
            let source = map.slice_lines(line, line);
            if source.get(anchor.clone()).is_none() {
                continue;
            }
            passages.push(Passage {
                span: map.span_for_lines(line, line),
                heading: None,
                heading_line: None,
                event_date: date
                    .map(|(date, _)| date.clone())
                    .or_else(|| dates.event_date.clone()),
                event_at: date.map(|(_, at)| *at).or(dates.event_at),
                text: source.to_owned(),
                anchor,
                match_field: Some("headings".to_owned()),
                role: None,
                resolved_dates: Vec::new(),
            });
            if passages.len() == limit {
                break;
            }
        }
    }
}

/// The title column joins the filename stem, name and title. Only the last
/// two can point to lines in the page. A match in both spans the two fields
/// in whichever order they appear in the frontmatter.
fn field_source(
    block: &wiki_format::Frontmatter,
    field: &str,
    stem: &str,
    matches: &[(usize, usize)],
) -> Option<std::ops::Range<usize>> {
    let span = |key| block.field_span(key).unwrap_or(0..block.as_str().len());
    if field != "title" {
        return Some(span(field));
    }
    let title = indexed_title(stem, block).ok()?;
    [("title", title.title), ("name", title.name)]
        .into_iter()
        .filter(|(_, part)| {
            matches
                .iter()
                .any(|&(start, end)| start < part.end && part.start < end)
        })
        .map(|(key, _)| span(key))
        .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
}
