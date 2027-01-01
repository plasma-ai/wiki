//! Selects page candidates for evidence and score-filtered snippets.

use std::fs;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::OptionalExtension as _;
use rusqlite::Statement;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

use crate::cache::Signature;
use crate::evidence::EvidenceHit;
use crate::read;
use crate::relative::RelativePath;
use crate::search::BM25_WEIGHTS;
use crate::search::Candidates;
use crate::search::EvidenceReport;
use crate::search::Found;
use crate::search::MatchPlan;
use crate::search::Query;
use crate::search::QueryMode;
use crate::search::SearchError;
use crate::search::SearchOptions;
use crate::search::append_scope_filter;
use crate::search::passages::page::Highlighter;
use crate::search::passages::page::Page;
use crate::search::query;
use crate::search::quoted;
use crate::search::schema;
use crate::search::schema::CREATE_TABLES;
use crate::search::schema::SELECT_FILES;
use crate::search::snippet_sql;
use crate::settings::TimestampPolicy;

mod page;

/// The remaining share of normalized relevance comes from term coverage.
const BM25_SHARE: f64 = 0.75;

/// The per-page index replaces its only row for each candidate.
const LOCAL_ROWID: i64 = 1;

impl Candidates<'_> {
    /// Applies the same score floor as evidence before requesting a snippet.
    pub(super) fn filtered_snippets(
        &self,
        query: &Query<'_>,
        plan: &MatchPlan,
    ) -> Result<Vec<Found>, SearchError> {
        let local = page_index(query, self.options)?;
        let index = local.as_ref().unwrap_or(self.connection);
        let snippet = snippet_sql(self.options.snippet_tokens);
        let mut snippet = index.prepare(&format!(
            "SELECT {snippet} FROM notes_fts WHERE notes_fts MATCH ? AND rowid = ?"
        ))?;
        plan.execute(|expression, mode| {
            let scoring = Scoring::new(index, plan, mode, self.options.min_score)?;
            let (hits, _) =
                self.select(expression, local.as_ref(), scoring, |row, id, scoring| {
                    if scoring.score(id, row.score)?.is_none() {
                        return Ok(None);
                    }
                    let snippet = snippet.query_row((expression, id), |record| {
                        record.get::<_, Option<String>>(0)
                    })?;
                    Ok(Some(Found {
                        path: row.path,
                        snippet: snippet.unwrap_or_default(),
                        score: row.score,
                    }))
                })?;
            Ok(hits)
        })
    }

    /// Counts candidates from the query that supplied the final result,
    /// including a relaxed retry when every strict match was filtered out.
    pub(super) fn extract(
        &self,
        root: &Path,
        policy: &TimestampPolicy,
        query: &Query<'_>,
    ) -> Result<EvidenceReport, SearchError> {
        let plan = MatchPlan::new(query, self.options.mode)?;
        let mut mode_used = plan.primary_mode;
        let mut candidates = 0;
        let hits = plan.execute(|ranking, mode| {
            let (hits, evaluated) = self.evidence(root, policy, query, &plan, ranking, mode)?;
            candidates = evaluated;
            mode_used = mode;
            Ok(hits)
        })?;
        Ok(EvidenceReport {
            order_chronologically: false,
            hits,
            candidates,
            mode_used,
            trace: None,
        })
    }

    fn evidence(
        &self,
        root: &Path,
        policy: &TimestampPolicy,
        query: &Query<'_>,
        plan: &MatchPlan,
        ranking: &str,
        mode: QueryMode,
    ) -> Result<(Vec<EvidenceHit>, usize), SearchError> {
        // A tag restricts which pages qualify. It is never evidence for the query.
        let untagged;
        let expression = if query.tag.is_some() {
            untagged = MatchPlan::new(
                &Query {
                    tag: None,
                    ..*query
                },
                mode,
            )?
            .primary;
            untagged.as_str()
        } else {
            ranking
        };
        let options = self.options;
        let mut signatures = self
            .connection
            .prepare(&format!("{SELECT_FILES} WHERE path = ?"))?;
        let projected_scope = RelativePath::root();
        let scope_index;
        let projected;
        let (candidates, ranking) = if !options.time.is_empty() && query.raw {
            // Removing a section can make a NOT, anchor or proximity query
            // match. Rank only the eligible fields across the entire scope.
            query::check_expression(expression, CREATE_TABLES)?;
            scope_index = self.project_scope(root, policy, query.tag, &mut signatures)?;
            projected = Candidates {
                connection: &scope_index,
                scope: &projected_scope,
                ..*self
            };
            (&projected, expression)
        } else {
            (self, ranking)
        };

        let project_each_page = !options.time.is_empty() && !query.raw;
        let local = page_index(query, options)?;
        let evidence = local.as_ref().unwrap_or(candidates.connection);
        let copy = local.as_ref().filter(|_| !project_each_page);
        let mut highlighter = Highlighter::prepare(evidence)?;
        let scoring = Scoring::new(evidence, plan, mode, options.min_score)?;
        candidates.select(ranking, copy, scoring, |row, id, scoring| {
            let Some(raw_bytes) = row.read(root, &mut signatures)? else {
                return Ok(None);
            };
            let Some(page) = Page::parse(&row.path, &raw_bytes, options, policy) else {
                return Ok(None);
            };
            let id = if project_each_page {
                page.project(self.connection, evidence, &row, LOCAL_ROWID)?;
                LOCAL_ROWID
            } else {
                id
            };
            let Some(passages) = highlighter.passages(&page, id, expression)? else {
                return Ok(None);
            };
            let Some(normalized_score) = scoring.score(id, row.score)? else {
                return Ok(None);
            };
            Ok(Some(EvidenceHit {
                meta: page.meta,
                path: row.path,
                score: row.score,
                normalized_score,
                passages,
            }))
        })
    }

    /// Reads ranked pages until the result is full or the candidate budget runs out.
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
                    score: -row.get::<_, f64>(2)?,
                })
            })?;
            for row in rows {
                self.context.check_interrupt()?;
                let row = query::map_fts_query_error(row, expression, CREATE_TABLES)?;
                evaluated += 1;
                // An explicit candidate count describes the whole ranked pool.
                // Count any remaining rows without reading or highlighting pages.
                if hits.len() == take {
                    continue;
                }
                // Only an eligible page establishes the best score. Count weaker
                // rows but skip their text if even full term coverage falls short.
                if scoring.below_floor(row.score) {
                    continue;
                }
                let id = if let Some(index) = local {
                    copy_fields(self.connection, index, row.rowid)?;
                    LOCAL_ROWID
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

    /// Ranks raw matches together so the same document frequencies apply to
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
                score: 0.0,
            })
        })?;
        for row in rows {
            self.context.check_interrupt()?;
            let row = row?;
            let Some(raw) = row.read(root, signatures)? else {
                continue;
            };
            if let Some(page) = Page::parse(&row.path, &raw, self.options, policy) {
                page.project(self.connection, &transaction, &row, row.rowid)?;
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

/// Copies the exact indexed fields, including any text retained after a read error.
fn copy_fields(source: &Connection, target: &Connection, rowid: i64) -> rusqlite::Result<()> {
    source.query_row(
        "SELECT title, desc, headings, tags, body FROM notes_fts WHERE rowid = ?",
        [rowid],
        |row| {
            target.execute(
                "INSERT OR REPLACE INTO notes_fts(rowid, title, desc, headings, tags, body) \
                 VALUES (?, ?, ?, ?, ?, ?)",
                (
                    LOCAL_ROWID,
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

/// Normalizes against the first eligible match, independent of the result limit.
struct Scoring<'a> {
    floor: Option<f64>,
    best: Option<f64>,
    terms: &'a [String],
    matches: Statement<'a>,
}

impl<'a> Scoring<'a> {
    fn new(
        connection: &'a Connection,
        plan: &'a MatchPlan,
        mode: QueryMode,
        floor: Option<f64>,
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
            floor,
            best: None,
            terms,
            matches,
        })
    }

    fn below_floor(&self, score: f64) -> bool {
        if let (Some(floor), Some(best)) = (self.floor, self.best) {
            return normalized_score(score, best, 1.0) < floor;
        }
        false
    }

    fn score(&mut self, id: i64, score: f64) -> Result<Option<f64>, SearchError> {
        let best = *self.best.get_or_insert(score);
        let normalized = normalized_score(score, best, self.coverage(id)?);
        if self.floor.is_some_and(|floor| normalized < floor) {
            return Ok(None);
        }
        Ok(Some(normalized))
    }

    /// Strict matches satisfy the entire expression. For disjunctions let
    /// FTS5 check each term against the same fields and tokenizer as the match.
    fn coverage(&mut self, id: i64) -> rusqlite::Result<f64> {
        if self.terms.len() <= 1 {
            return Ok(1.0);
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
        Ok(matched / total)
    }
}

fn normalized_score(score: f64, best: f64, coverage: f64) -> f64 {
    let relative = if best > 0.0 { score / best } else { 0.0 };
    (BM25_SHARE * relative + (1.0 - BM25_SHARE) * coverage).clamp(0.0, 1.0)
}

/// Identifies a page without fetching its text. As in [`Found`], higher scores win.
struct CandidateRow {
    rowid: i64,
    path: String,
    score: f64,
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
                schema::file_row(record).map(|(_, signature, rowid)| (signature, rowid))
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
