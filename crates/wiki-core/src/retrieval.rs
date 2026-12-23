//! Schema v7 passage retrieval, temporal/supersession filtering, Porter
//! stemming, bounded two-hop graph traversal, RRF fusion, and derived-cache
//! entity/topic maps.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::OptionalExtension as _;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use sha2::Digest as _;
use sha2::Sha256;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::anchors::extract_topic_terms;
use crate::anchors::normalize_entity_name;
use crate::context::Context;
use crate::evidence::ConversationOptions;
use crate::evidence::EvidenceHit;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::build_conversation_passages;
use crate::evidence::choose_sentinels;
use crate::evidence::clip_around;
use crate::evidence::contains_term_boundary;
use crate::evidence::locate_highlighted_spans;
use crate::evidence::match_anchor;
use crate::name;
use crate::notice::Notice;
use crate::read;
use crate::relative::RelativePath;
use crate::retrieval_index;
use crate::retrieval_index::RetrievalBuildStats;
use crate::run::Run;
use crate::search::DEFAULT_LIMIT;
use crate::search::EvidenceReport;
use crate::search::Query;
use crate::search::QueryMode;
use crate::search::SearchError;
use crate::search::append_scope_filter;
use crate::search::build_match_expressions;
use crate::search::map_passage_query_error;
use crate::settings::Settings;
use crate::temporal::TemporalIntent;
use crate::temporal::TemporalMode;
use crate::temporal::TemporalQuery;
use crate::temporal::TimeFilter;
use crate::temporal::extract_temporal_intent;
use crate::temporal::format_date;
use crate::temporal::resolve_relative_dates;
use crate::timing::Stage;
use crate::walk::Listing;

/// Chunk BM25 weights: `title = 3.0, heading = 5.0, tags = 2.0, body = 1.0, desc = 2.0`.
const CHUNK_BM25_WEIGHTS: &str = "3.0, 5.0, 2.0, 1.0, 2.0";

/// RRF smoothing constant (`k = 60`).
const RRF_K: f64 = 60.0;

/// RRF channel weights.
const WEIGHT_LEXICAL: f64 = 1.00;
const WEIGHT_BM25_REL: f64 = 0.65;
const WEIGHT_STEM: f64 = 0.70;
const WEIGHT_GRAPH: f64 = 0.30;
const WEIGHT_TEMPORAL: f64 = 0.20;

/// Default graph expansion parameters when `--hops > 0` or `--entities` is enabled.
const DEFAULT_GRAPH_SEEDS: usize = 8;
const DEFAULT_GRAPH_FANOUT: usize = 8;
const DEFAULT_GRAPH_MAX_NODES: usize = 64;
const DEFAULT_GRAPH_DECAY: f64 = 0.5;

/// Bounded graph traversal parameters for multi-hop evidence discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpansionOptions {
    /// Maximum hop depth (`0..=2`).
    pub hops: u8,
    /// Number of top lexical/stemmed seed chunks to expand from.
    pub seeds: usize,
    /// Maximum outgoing/co-mentioned neighbors retained per frontier node.
    pub fanout: usize,
    /// Hard cap on total visited chunks across all hops.
    pub max_nodes: usize,
    /// Whether to include on-demand entity co-mention traversal via `mentions`.
    pub entities: bool,
}

impl Default for ExpansionOptions {
    fn default() -> Self {
        Self {
            hops: 0,
            seeds: DEFAULT_GRAPH_SEEDS,
            fanout: DEFAULT_GRAPH_FANOUT,
            max_nodes: DEFAULT_GRAPH_MAX_NODES,
            entities: false,
        }
    }
}

/// Extended temporal and revision-chain snapshot predicates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VersionFilter {
    /// Event-time range (`--after` / `--before`).
    pub time: TimeFilter,
    /// Include only pages/versions known at or before this UTC microsecond instant.
    pub as_of: Option<i64>,
    /// Include only pages modified/recorded at or after this UTC microsecond instant.
    pub changed_since: Option<i64>,
    /// Exclude versions explicitly superseded within the active `--as-of` snapshot.
    pub current_only: bool,
}

impl VersionFilter {
    fn has_bounds(self) -> bool {
        !self.time.is_empty() || self.as_of.is_some() || self.changed_since.is_some()
    }

    // A version cutoff also applies to individually dated turns and sections.
    fn includes_event(self, event: Option<i64>) -> bool {
        self.time.matches(event)
            && self
                .as_of
                .is_none_or(|cutoff| event.is_some_and(|date| date <= cutoff))
    }
}

/// Explicit bounds take precedence. A query with no eligible hits keeps
/// its cutoff, even when retrying a relaxed or stemmed search.
fn effective_version(
    query: &Query<'_>,
    options: &PassageSearchOptions,
) -> (VersionFilter, TemporalQuery) {
    let mut version = options.version;
    if version.has_bounds() || query.raw || !(options.temporal_intent || options.auto_as_of) {
        return (version, TemporalQuery::default());
    }
    let mode = if options.temporal_intent {
        TemporalMode::Intent
    } else {
        TemporalMode::AutoAsOf
    };
    let temporal = extract_temporal_intent(query.text, mode, options.reference_date);
    version.as_of = temporal.as_of;
    (version, temporal)
}

/// Output ordering of top-K hits selected by relevance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResultOrder {
    /// Highest fused relevance score first (default).
    #[default]
    Relevance,
    /// Select top-K by relevance, then sort delivered hits ascending by event
    /// timestamp (`earliest -> latest`, undated hits last).
    Chronological,
    /// Use relevance-first ordering for direct recall, preferences, and
    /// assistant-lookup queries; switch to chronological ordering only when
    /// temporal, ordering, state-update, or multi-event cues are detected.
    Adaptive,
}

/// Options controlling Schema v7 passage retrieval in [`search_passages`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PassageSearchOptions {
    /// Multi-term query combination mode (`All`, `Relaxed`, `Any`).
    pub mode: QueryMode,
    /// Internal candidate pool size per retrieval channel.
    pub candidates: Option<NonZeroU64>,
    /// Maximum distinct passages retained per page.
    pub passages: Option<NonZeroUsize>,
    /// Number of adjacent chunks (`ordinal ± neighbors`) to merge into each hit.
    pub neighbors: usize,
    /// Enable secondary Porter-stemmed FTS5 channel (`notes_porter_fts`).
    pub stem: bool,
    /// Minimum normalized fused score in `[0.0, 1.0]`.
    pub min_score: Option<f64>,
    /// Temporal and revision-chain predicates.
    pub version: VersionFilter,
    /// Bounded graph expansion settings.
    pub expansion: ExpansionOptions,
    /// Optional immutable snapshot ID (`--snapshot <ID>`) bypassing filesystem walks.
    pub snapshot: Option<String>,
    /// Single-process strict AND + disjunctive OR passage union (boosts strict
    /// hits while filling remaining slots from disjunctive passage hits).
    pub blend: bool,
    /// Deterministic multi-facet query decomposition with submodular facet
    /// coverage and pre-grouping per-page candidate diversity.
    pub facets: bool,
    /// Reconstruct complete, speaker-balanced conversational turns around
    /// matched spans when pages contain speaker-labeled dialogue.
    pub conversation: bool,
    /// Maximum character budget per page in `--conversation` mode (default 4000).
    pub turn_budget: Option<NonZeroUsize>,
    /// Presentation ordering of top-K hits (`Relevance`, `Chronological`, or `Adaptive`).
    pub order: ResultOrder,
    /// Attach deterministic relative-date anchors (`today`, `yesterday`, `3 weeks ago`,
    /// `last Tuesday`, etc.) resolved against each passage's timestamp.
    pub resolve_dates: bool,
    /// Automatically extract unambiguous explicit historical state cutoffs
    /// (`as of <date>`, `up to <date>`) from the query text.
    pub auto_as_of: bool,
    /// Weight terms by rarity and clip long turns around their matches.
    pub focused: bool,
    /// Optional query reference timestamp (`--reference-date`) in UTC microseconds.
    pub reference_date: Option<i64>,
    /// Infer historical cutoffs and date preferences from the query.
    pub temporal_intent: bool,
    /// Downweight chunks missing the requested attribute terms.
    pub support_aware: bool,
    /// Include chronological outlines for ordering and summary queries.
    pub outline: bool,
    /// Optional rank-decayed total character budget across all delivered hits
    /// in `--conversation` mode.
    pub context_budget: Option<NonZeroUsize>,
    /// Defer final chronological/adaptive presentation sorting until after
    /// external `--max-bytes` trimming while preserving `order` semantics during
    /// retrieval scoring (e.g. current-state recency tie-breaking).
    pub defer_sort: bool,
}

/// One evidence-backed mention of an entity in `wiki map --entities` / `--entity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityMention {
    /// Page path below wiki root.
    pub path: String,
    /// 1-based physical line number of the mention.
    pub line: usize,
    /// Normalized event date (`YYYY-MM-DD`) when available.
    pub event_date: Option<String>,
}

/// One entity summary entry returned by `wiki map --entities` or `--entity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntitySummary {
    /// Entity kind (`wikilink`, `email`, `handle`, `ticket`, `identifier`, `proper`).
    pub kind: String,
    /// Normalized lookup key.
    pub normalized: String,
    /// Original display spelling.
    pub display: String,
    /// Total matching mentions in scope.
    pub mentions_count: usize,
    /// Sample evidence-backed mention locations (chronological / path ordered).
    pub mentions: Vec<EntityMention>,
}

/// One corpus-weighted topic entry returned by `wiki map --topics`.
#[derive(Debug, Clone, PartialEq)]
pub struct TopicSummary {
    /// Topic keyword.
    pub term: String,
    /// Total occurrences across matching pages.
    pub occurrences: usize,
    /// Distinct pages mentioning `term`.
    pub pages: usize,
    /// TF-IDF weight: `ln(1 + occurrences) * ln((1 + total_pages) / (1 + pages))`.
    pub score: f64,
}

/// Rebuilds or refreshes `.wiki/cache/retrieval.v7.db` (including Porter
/// stemming and structural anchors/edges) and optionally publishes an
/// immutable `--snapshot` ID.
///
/// # Errors
///
/// Returns [`SearchError`] on settings, walk, read, or SQLite failures.
pub fn rebuild_retrieval(
    listing: &mut Listing<'_>,
    settings: &Settings,
    include_porter: bool,
    write_snapshot: bool,
    context: Context<'_>,
) -> Run<RetrievalBuildStats, SearchError> {
    let mut notices = Vec::new();
    let result = rebuild_retrieval_inner(
        listing,
        settings,
        include_porter,
        write_snapshot,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// Executes Schema v7 sub-document passage retrieval with optional Porter
/// stemming, temporal/revision filtering, bounded two-hop graph expansion,
/// neighbor merging, and RRF fusion.
///
/// # Errors
///
/// Returns [`SearchError`] on settings, scope, walk, query, snapshot, or SQLite
/// failures.
pub fn search_passages(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    options: &PassageSearchOptions,
    context: Context<'_>,
) -> Run<EvidenceReport, SearchError> {
    let mut notices = Vec::new();
    let result = search_passages_inner(
        listing,
        settings,
        query,
        name,
        limit,
        options,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// Lists top entities from the derived Schema v7 cache without modifying wiki
/// markdown files.
///
/// # Errors
///
/// Returns [`SearchError`] on settings, scope, walk, or SQLite failures.
pub fn map_entities(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    entity_filter: Option<&str>,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
) -> Run<Vec<EntitySummary>, SearchError> {
    let mut notices = Vec::new();
    let result = map_entities_inner(
        listing,
        settings,
        name,
        entity_filter,
        limit,
        time,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// Lists corpus-weighted topics (`ln(1 + occ) * ln((1 + N) / (1 + df))`) from
/// the derived Schema v7 cache.
///
/// # Errors
///
/// Returns [`SearchError`] on settings, scope, walk, or SQLite failures.
pub fn map_topics(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
) -> Run<Vec<TopicSummary>, SearchError> {
    let mut notices = Vec::new();
    let result = map_topics_inner(listing, settings, name, limit, time, context, &mut notices);
    Run { result, notices }
}

/// Internal implementation of [`rebuild_retrieval`].
fn rebuild_retrieval_inner(
    listing: &mut Listing<'_>,
    settings: &Settings,
    include_porter: bool,
    write_snapshot: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<RetrievalBuildStats, SearchError> {
    settings.validate().map_err(SearchError::Settings)?;
    let Run {
        result,
        notices: walked,
    } = context.time(
        || Stage::Walk,
        || listing.walk(&RelativePath::root(), context),
    );
    notices.extend(walked);
    let tree = result?;
    let files = tree.markdown_pages();
    let root = listing.root();
    retrieval_index::rebuild(
        root,
        &files,
        settings.timestamp().map_err(SearchError::Settings)?,
        include_porter,
        write_snapshot,
        context,
        notices,
    )
}

/// Keep the whole index current even when querying a single folder.
fn open_index(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    need_porter: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(Connection, RelativePath), SearchError> {
    let scope = if name.is_empty() {
        RelativePath::root()
    } else {
        let Run {
            result,
            notices: resolved,
        } = name::resolve_folder(listing, name, context);
        notices.extend(resolved);
        result?
    };
    let Run {
        result,
        notices: walked,
    } = context.time(
        || Stage::Walk,
        || listing.walk(&RelativePath::root(), context),
    );
    notices.extend(walked);
    let tree = result?;
    let files = tree.markdown_pages();
    let root = listing.root();
    let policy = settings.timestamp().map_err(SearchError::Settings)?;
    let connection =
        retrieval_index::open_and_refresh(root, &files, policy, need_porter, context, notices)?;
    Ok((connection, scope))
}

/// Resolve scopes against saved paths, even after the live folder is gone.
/// Prefer the original spelling and reject ambiguous case-insensitive matches.
fn snapshot_scope(connection: &Connection, name: &str) -> Result<RelativePath, SearchError> {
    if name.starts_with('/') {
        return Err(SearchError::InvalidSnapshotScope(name.to_owned()));
    }
    let parts: Vec<_> = name
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let requested = RelativePath::new(parts.join("/"))
        .map_err(|_error| SearchError::InvalidSnapshotScope(name.to_owned()))?;
    if requested.is_root() {
        return Ok(requested);
    }
    let mut statement = connection.prepare("SELECT DISTINCT folder FROM pages")?;
    let folders = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut matches = BTreeSet::new();
    let folded = name::casefolded(requested.as_str().as_bytes());
    for folder in folders {
        let folder = folder?;
        let path = folder
            .split('/')
            .take(parts.len())
            .collect::<Vec<_>>()
            .join("/");
        if path == requested.as_str() {
            return Ok(requested);
        }
        if name::casefolded(path.as_bytes()) == folded {
            matches.insert(path);
        }
    }
    if matches.len() == 1 {
        return RelativePath::new(matches.pop_first().expect("one folder"))
            .map_err(|_error| SearchError::InvalidSnapshotScope(name.to_owned()));
    }
    Err(SearchError::Scope(name::ResolveNameError::FolderNotFound {
        name: name.to_owned(),
        hint: None,
    }))
}

/// Loaded metadata for a chunk fetched from SQLite.
#[derive(Debug, Clone)]
struct ChunkRow {
    chunk_id: i64,
    page_id: i64,
    ordinal: i64,
    path: String,
    title: String,
    byte_start: u64,
    byte_end: u64,
    line_start: usize,
    line_end: usize,
    heading: String,
    heading_line: Option<usize>,
    event_us: Option<i64>,
    page_event_us: Option<i64>,
    created_us: Option<i64>,
    updated_us: Option<i64>,
    text: String,
    match_field: Option<String>,
}

/// Accumulate the contributions of the enabled channels by chunk ID.
/// Each channel contributes weight / (k + rank), with ranks starting at 1.
#[derive(Default)]
struct Candidate {
    rank_score: f64,
    relative_bm25: f64,
    facets: u32,
    lexical: bool,
    strict: bool,
}

#[derive(Default)]
struct Candidates {
    chunks: HashMap<i64, Candidate>,
    mode_used: QueryMode,
}

fn rank_score(weight: f64, rank: usize) -> f64 {
    weight / (RRF_K + f64::from(u32::try_from(rank).unwrap_or(u32::MAX)))
}

impl Candidates {
    fn add_matches(&mut self, hits: &[(i64, f64)], weight: f64) {
        let max = hits.iter().map(|&(_, bm25)| -bm25).fold(0.0, f64::max);
        for (index, &(id, bm25)) in hits.iter().enumerate() {
            let chunk = self.chunks.entry(id).or_default();
            chunk.lexical = true;
            chunk.rank_score += rank_score(weight, index + 1);
            if max > 0.0 {
                chunk.relative_bm25 = chunk.relative_bm25.max(-bm25 / max);
            }
        }
    }

    fn add_facets(
        &mut self,
        expressions: &[String],
        search: &PassageQuery<'_>,
        use_porter: bool,
    ) -> Result<(), SearchError> {
        if expressions.len() < 2 {
            return Ok(());
        }
        let limit = (search.limit / 2).max(40).min(search.limit);
        for (index, expression) in expressions.iter().enumerate() {
            let mut hits = search.fts("notes_chunks_fts", expression, limit)?;
            if use_porter {
                let porter = search.fts("notes_porter_fts", expression, limit)?;
                append_distinct(&mut hits, porter);
            }
            for (rank, (id, _)) in hits.into_iter().enumerate() {
                let chunk = self.chunks.entry(id).or_default();
                chunk.facets |= 1 << index;
                chunk.rank_score += rank_score(0.35, rank + 1);
            }
        }
        Ok(())
    }

    fn add_recency(&mut self, rows: &[ChunkRow], lexical_only: bool) {
        let mut dated: Vec<_> = rows
            .iter()
            .filter_map(|row| {
                let timestamp = row.event_us.or(row.page_event_us).or(row.created_us)?;
                Some((timestamp, row))
            })
            .collect();
        if dated.is_empty() {
            return;
        }
        dated.sort_unstable_by_key(|item| std::cmp::Reverse(item.0));
        let weight = if lexical_only { 0.15 } else { WEIGHT_TEMPORAL };
        // Tied timestamps receive the same rank, including multiple
        // matching chunks of one page.
        let mut rank = 1;
        for group in dated.chunk_by(|a, b| a.0 == b.0) {
            for &(_, row) in group {
                let chunk = self.chunks.entry(row.chunk_id).or_default();
                if !lexical_only || chunk.lexical {
                    chunk.rank_score += rank_score(weight, rank);
                }
            }
            rank += group.len();
        }
    }
}

fn append_distinct(hits: &mut Vec<(i64, f64)>, other: Vec<(i64, f64)>) {
    let first: BTreeSet<_> = hits.iter().map(|&(id, _)| id).collect();
    hits.extend(other.into_iter().filter(|(id, _)| !first.contains(id)));
}

/// Every retrieval path uses the same index snapshot and eligibility rules.
struct PassageQuery<'a> {
    connection: &'a Connection,
    eligibility: Eligibility<'a>,
    limit: i64,
}

impl PassageQuery<'_> {
    fn collect(
        &self,
        query: &Query<'_>,
        (primary, primary_mode, fallback): (String, QueryMode, Option<String>),
        options: &PassageSearchOptions,
        calendar: Option<&TemporalIntent>,
        context: Context<'_>,
    ) -> Result<Candidates, SearchError> {
        let mut candidates = Candidates {
            mode_used: primary_mode,
            ..Candidates::default()
        };
        // Searching the words of a date with --any would also match
        // unrelated days in the same month or year.
        if let Some(
            TemporalIntent::OnDate {
                day_start_us: start,
                day_end_us: end,
            }
            | TemporalIntent::Between {
                start_us: start,
                end_us: end,
            },
        ) = calendar
        {
            let ids = query_chunks_in_date_range(
                self.connection,
                self.eligibility,
                *start,
                *end,
                self.limit,
            )?;
            for id in ids {
                candidates.chunks.entry(id).or_default();
            }
            return Ok(candidates);
        }
        let use_porter = options.stem && retrieval_index::is_porter_enabled(self.connection)?;
        let mut lexical = self.fts("notes_chunks_fts", &primary, self.limit)?;
        let mut stemmed = if use_porter {
            self.fts("notes_porter_fts", &primary, self.limit)?
        } else {
            Vec::new()
        };
        // Preserve all-term matches from either index before appending
        // disjunctive hits. Both queries use the same cutoff.
        if primary_mode == QueryMode::All {
            for &(id, _) in lexical.iter().chain(&stemmed) {
                candidates.chunks.entry(id).or_default().strict = true;
            }
        }
        if let Some(fallback) = fallback.as_deref()
            && (options.blend || candidates.chunks.is_empty())
        {
            candidates.mode_used = QueryMode::Any;
            append_distinct(
                &mut lexical,
                self.fts("notes_chunks_fts", fallback, self.limit)?,
            );
            if use_porter {
                append_distinct(
                    &mut stemmed,
                    self.fts("notes_porter_fts", fallback, self.limit)?,
                );
            }
        }
        candidates.add_matches(&lexical, WEIGHT_LEXICAL);
        if use_porter {
            candidates.add_matches(&stemmed, WEIGHT_STEM);
        }
        if options.facets && !query.raw {
            let facets = extract_query_facets(query.text);
            candidates.add_facets(&facets, self, use_porter)?;
        }

        let expansion = options.expansion;
        if expansion.hops > 0 || expansion.entities {
            // Alternate channels to give both a chance to supply seeds.
            // A single long log can fill the start of either list, so
            // choose distinct pages before limiting the seeds.
            let seed_count = expansion.seeds.min(expansion.max_nodes);
            let mut hits = Vec::new();
            for i in 0..lexical.len().max(stemmed.len()) {
                if let Some(&(id, _)) = lexical.get(i) {
                    hits.push(id);
                }
                if let Some(&(id, _)) = stemmed.get(i) {
                    hits.push(id);
                }
            }
            let seeds = select_page_diverse_seeds(self.connection, &hits, seed_count)?;
            let ranks = expand_graph_neighbors(
                self.connection,
                &seeds,
                self.eligibility,
                expansion,
                context,
            )?;
            for (id, rank) in ranks {
                candidates.chunks.entry(id).or_default().rank_score +=
                    rank_score(WEIGHT_GRAPH, rank);
            }
        }
        Ok(candidates)
    }

    /// Ask the matching tokenizer for the matching byte offsets. A prefix,
    /// folded accent or Porter match need not appear literally in the text.
    fn highlights(
        &self,
        row: &ChunkRow,
        plan: &(String, QueryMode, Option<String>),
        stem: bool,
    ) -> Result<Vec<(usize, usize)>, SearchError> {
        let (start, end) = choose_sentinels(&row.text);
        // The positions follow the FTS columns used by both tokenizers.
        let column = match row.match_field.as_deref() {
            Some("title") => 0,
            Some("tags") => 2,
            Some("desc") => 4,
            _ => 3,
        };
        for expression in std::iter::once(&plan.0).chain(&plan.2) {
            for table in ["notes_chunks_fts", "notes_porter_fts"] {
                if !stem && table == "notes_porter_fts" {
                    continue;
                }
                let sql = format!(
                    "SELECT highlight({table}, {column}, ?, ?) FROM {table} \
                     WHERE rowid = ? AND {table} MATCH ?"
                );
                let highlighted: Option<String> = self
                    .connection
                    .query_row(&sql, (&start, &end, row.chunk_id, expression), |r| r.get(0))
                    .optional()?;
                if let Some(value) = highlighted {
                    return Ok(locate_highlighted_spans(&value, &start, &end));
                }
            }
        }
        Ok(Vec::new())
    }

    /// Runs a scope-, temporal-, and revision-filtered FTS5 query against
    /// `table_name` (`notes_chunks_fts` or `notes_porter_fts`).
    fn fts(
        &self,
        table_name: &str,
        expression: &str,
        limit: i64,
    ) -> Result<Vec<(i64, f64)>, SearchError> {
        let mut sql = format!(
            "WITH scored AS MATERIALIZED (
                SELECT c.id, c.page_id, p.path, c.ordinal, bm25({table_name}, {CHUNK_BM25_WEIGHTS}) AS score \
                FROM {table_name} JOIN chunks c ON c.id = {table_name}.rowid \
                JOIN pages p ON p.id = c.page_id WHERE {table_name} MATCH ?"
        );
        let mut params = vec![Value::Text(expression.to_owned())];
        self.eligibility.append(&mut sql, &mut params);

        // Reserve a place for each page's strongest passage, then use any
        // spare capacity for more passages. Restore relevance order before
        // combining rankings so the reservation never changes the scores.
        sql.push_str(
            "), ranked AS (
                SELECT *, row_number() OVER (PARTITION BY page_id ORDER BY score, ordinal) AS position
                FROM scored
            ), selected AS (
                SELECT * FROM ranked ORDER BY position > 1, score, path, ordinal LIMIT ?
            ) SELECT id, score FROM selected ORDER BY score, path, ordinal"
        );
        params.push(Value::Integer(limit));

        let rows = (|| {
            let mut stmt = self.connection.prepare(&sql)?;
            let mapped = stmt.query_map(params_from_iter(params), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
            })?;
            mapped.collect::<Result<Vec<_>, _>>()
        })();

        map_passage_query_error(rows, expression)
    }
}

/// A calendar window changes rank. Strict historical cutoffs have
/// already removed every ineligible result, including expanded neighbors.
fn date_weight(intent: &TemporalIntent, timestamp: i64, lexical: bool) -> f64 {
    const DAY_US: i64 = 86_400 * 1_000_000;
    match *intent {
        TemporalIntent::OnDate {
            day_start_us: start,
            day_end_us: end,
        } => {
            if (start..=end).contains(&timestamp) {
                if lexical { 0.90 } else { 0.60 }
            } else if (start.saturating_sub(DAY_US)..=end.saturating_add(DAY_US))
                .contains(&timestamp)
            {
                0.20
            } else {
                0.0
            }
        }
        TemporalIntent::After { start_us } if timestamp >= start_us => 0.35,
        TemporalIntent::Between { start_us, end_us }
            if (start_us..=end_us).contains(&timestamp) =>
        {
            if lexical {
                0.55
            } else {
                0.35
            }
        }
        TemporalIntent::RelativeWindow { start_us, end_us }
            if lexical && (start_us..=end_us).contains(&timestamp) =>
        {
            0.40
        }
        _ => 0.0,
    }
}

/// Score chunks and return them in deterministic relevance order.
fn score_candidates<'a>(
    candidates: &Candidates,
    rows: &'a [ChunkRow],
    intent: Option<&TemporalIntent>,
    min_score: Option<f64>,
    attributes: &[String],
) -> Vec<(f64, f64, &'a ChunkRow)> {
    let mut scores = Vec::with_capacity(rows.len());
    let mut best_strict = 0.0_f64;
    let mut best_other = 0.0_f64;
    for row in rows {
        let chunk = &candidates.chunks[&row.chunk_id];
        let mut score = chunk.rank_score + rank_score(WEIGHT_BM25_REL * chunk.relative_bm25, 1);
        if let (Some(intent), Some(timestamp)) = (
            intent,
            row.event_us.or(row.page_event_us).or(row.created_us),
        ) {
            score += rank_score(date_weight(intent, timestamp, chunk.lexical), 1);
        }

        if chunk.strict {
            best_strict = best_strict.max(score);
        } else {
            best_other = best_other.max(score);
        }

        // Downweight identity-only or graph-only chunks that don't
        // mention a requested attribute.
        if !attributes.is_empty() && !matches!(intent, Some(TemporalIntent::OnDate { .. })) {
            let body = text::lower(&row.text);
            let title = text::lower(&row.title);
            if !attributes.iter().any(|term| {
                contains_term_boundary(&body, term) || contains_term_boundary(&title, term)
            }) {
                score *= 0.62;
            }
        }
        scores.push((score, chunk.strict, row));
    }

    // Start strict scores above the strongest partial or linked result.
    // Normalize against the best available evidence before support penalties,
    // so enabling an extra channel cannot by itself lower a perfect score.
    let max_score = best_strict + best_other;
    let mut scored: Vec<_> = scores
        .into_iter()
        .filter_map(|(score, strict, row)| {
            let score = if strict { best_other + score } else { score };
            let normalized = score / max_score;
            min_score
                .is_none_or(|floor| normalized >= floor)
                .then_some((normalized, score, row))
        })
        .collect();
    scored.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| left.2.path.cmp(&right.2.path))
            .then_with(|| left.2.ordinal.cmp(&right.2.ordinal))
    });
    scored
}

/// Internal implementation of [`search_passages`].
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading search_passages parameters and notice buffer"
)]
fn search_passages_inner(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    options: &PassageSearchOptions,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<EvidenceReport, SearchError> {
    settings.validate().map_err(SearchError::Settings)?;
    let effective_mode = if options.blend && options.mode == QueryMode::All && !query.raw {
        QueryMode::Relaxed
    } else {
        options.mode
    };
    let (effective_version, temporal) = effective_version(query, options);
    let temporal_intent = temporal.intent;
    // The tag restricts the page independently of which field matched.
    let tag = query.tag;
    let original = query.text;
    let query = &Query {
        text: temporal.terms.as_deref().unwrap_or(original),
        tag: None,
        ..*query
    };
    let plan = build_match_expressions(query, effective_mode)?;

    let (connection, scope) = if let Some(snapshot_id) = options.snapshot.as_deref() {
        let conn = retrieval_index::open_snapshot(listing.root(), snapshot_id, context)?;
        let scope = snapshot_scope(&conn, name)?;
        (conn, scope)
    } else {
        open_index(listing, settings, name, options.stem, context, notices)?
    };

    let eligibility = Eligibility {
        scope: &scope,
        version: effective_version,
        tag,
    };
    let limit_u64 = limit.unwrap_or(DEFAULT_LIMIT);
    let (default_mult, default_floor) = if options.facets || options.blend {
        (10, 200)
    } else {
        (6, 50)
    };
    let candidate_limit = options.candidates.map_or_else(
        || {
            limit_u64
                .get()
                .saturating_mul(default_mult)
                .max(default_floor)
        },
        NonZeroU64::get,
    );
    let search = PassageQuery {
        connection: &connection,
        eligibility,
        limit: i64::try_from(candidate_limit).unwrap_or(i64::MAX),
    };
    // A date can supply candidates on its own only for a calendar lookup.
    let calendar = temporal_intent
        .as_ref()
        .filter(|_| temporal.terms.is_none());
    let mut candidates = search.collect(query, plan.clone(), options, calendar, context)?;
    let mode_used = candidates.mode_used;
    let evaluated_candidates = candidates.chunks.len();
    if evaluated_candidates == 0 {
        return Ok(EvidenceReport {
            hits: Vec::new(),
            candidates: 0,
            mode_used,
            order_chronologically: false,
        });
    }

    let ids: Vec<_> = candidates.chunks.keys().copied().collect();
    let chunk_rows = load_chunks_by_ids(&connection, &ids)?;

    // Only focused and support-aware queries need corpus term frequencies.
    let conv_query_terms: Vec<String> =
        if !query.raw && (options.conversation || options.focused || options.support_aware) {
            extract_conversation_query_terms(query.text)
        } else {
            Vec::new()
        };
    let terms = if (options.focused || options.support_aware) && !conv_query_terms.is_empty() {
        compute_term_document_frequencies(&connection, &conv_query_terms)?
    } else {
        TermIdfSummary::default()
    };

    // Temporal recency rank is applied when an explicit/inferred cutoff is active,
    // or gently as a lexical-only tie-breaker for current-state adaptive queries.
    let current_state_recency = options.order == ResultOrder::Adaptive
        && temporal_intent.is_none()
        && !options.version.has_bounds()
        && is_current_state_query(query.text);
    if effective_version.has_bounds() || current_state_recency {
        candidates.add_recency(&chunk_rows, current_state_recency);
    }
    let attributes = if options.support_aware {
        terms.specific_attrs.as_slice()
    } else {
        &[]
    };
    let scored_chunks = score_candidates(
        &candidates,
        &chunk_rows,
        temporal_intent.as_ref(),
        options.min_score,
        attributes,
    );

    // Group winning chunks by source page, preserving page rank order and
    // retaining more candidates for long conversations in focused mode.
    let page_limit = usize::try_from(limit_u64.get()).unwrap_or(usize::MAX);
    let max_passages = options.passages.map_or(2, NonZeroUsize::get);
    let bucket_collect_cap = if options.conversation && options.focused {
        max_passages.max(24)
    } else if options.conversation {
        max_passages.max(4)
    } else {
        max_passages
    };
    let mut page_order: Vec<i64> = Vec::new();
    let mut page_buckets: HashMap<i64, Vec<(f64, f64, &ChunkRow)>> = HashMap::new();
    let mut page_facet_masks: HashMap<i64, u32> = HashMap::new();

    if options.facets && candidates.chunks.values().any(|chunk| chunk.facets != 0) {
        // Collect all eligible pages before running submodular facet-coverage selection.
        for entry in scored_chunks {
            let page_id = entry.2.page_id;
            let bucket = page_buckets.entry(page_id).or_default();
            if bucket.len() < bucket_collect_cap {
                let mask = candidates.chunks[&entry.2.chunk_id].facets;
                *page_facet_masks.entry(page_id).or_insert(0) |= mask;
                bucket.push(entry);
            }
        }
        // Greedy submodular selection: reward pages covering previously
        // uncovered facets so multi-entity / comparison questions keep all sides.
        let mut remaining_pages: Vec<i64> = page_buckets.keys().copied().collect();
        remaining_pages.sort_unstable();
        let mut covered_facets = 0_u32;
        while page_order.len() < page_limit && !remaining_pages.is_empty() {
            let mut best_pos = 0_usize;
            let mut best_strict = false;
            let mut best_val = f64::NEG_INFINITY;
            let mut best_raw = f64::NEG_INFINITY;
            let mut best_path = "";
            for (pos, &pid) in remaining_pages.iter().enumerate() {
                let first = page_buckets[&pid][0];
                let strict = candidates.chunks[&first.2.chunk_id].strict;
                let mask = page_facet_masks.get(&pid).copied().unwrap_or(0);
                let new_facets = (mask & !covered_facets).count_ones();
                let total_facets = mask.count_ones();
                let val = first.0
                    + f64::from(new_facets) * 0.25
                    + f64::from(total_facets.saturating_sub(1)) * 0.08;
                let better = val > best_val + 1e-12
                    || ((val - best_val).abs() <= 1e-12
                        && (first.1 > best_raw + 1e-12
                            || ((first.1 - best_raw).abs() <= 1e-12
                                && first.2.path.as_str() < best_path)));
                if (strict && !best_strict) || (strict == best_strict && better) {
                    best_strict = strict;
                    best_pos = pos;
                    best_val = val;
                    best_raw = first.1;
                    best_path = first.2.path.as_str();
                }
            }
            let picked = remaining_pages.swap_remove(best_pos);
            covered_facets |= page_facet_masks.get(&picked).copied().unwrap_or(0);
            page_order.push(picked);
        }
    } else {
        for entry in scored_chunks {
            let page_id = entry.2.page_id;
            if !page_buckets.contains_key(&page_id) {
                if page_order.len() >= page_limit {
                    continue;
                }
                page_order.push(page_id);
            }
            let bucket = page_buckets.entry(page_id).or_default();
            if bucket.len() < bucket_collect_cap {
                bucket.push(entry);
            }
        }
    }

    let num_pages = page_order.len();
    let adaptive_anchor_cap = if options.focused {
        (64 / num_pages.max(1)).clamp(4, 24).max(max_passages)
    } else {
        max_passages.max(4)
    };
    let page_budgets = allocate_page_budgets(num_pages, options);
    let outline = options.outline && !query.raw && is_outline_query(query.text);
    // Raw expressions may include negation or field restrictions. Only
    // the indexed passage is known to satisfy those constraints.
    let conversation =
        (options.conversation && !query.raw && options.snapshot.is_none()).then(|| Conversation {
            root: listing.root(),
            connection: &connection,
            eligibility,
            query_terms: &conv_query_terms,
            options: ConversationOptions {
                max_passages: options.passages,
                weighted_terms: &terms.weighted_terms,
                scored_spans: &[],
                matches: &[],
                focused: options.focused,
                prefer_operands: options.focused && is_operand_query(query.text),
                prefer_assistant: options.focused && is_assistant_recall_query(query.text),
                outline_buckets: if outline {
                    if num_pages <= 6 { 10 } else { 4 }
                } else {
                    0
                },
            },
        });

    let mut hits = Vec::with_capacity(page_order.len());
    for (page_id, budget) in page_order.into_iter().zip(page_budgets) {
        if budget == 0 {
            continue;
        }
        context.check_interrupt()?;
        let Some(mut bucket) = page_buckets.remove(&page_id) else {
            continue;
        };
        if options.conversation && bucket.len() > adaptive_anchor_cap {
            if options.focused {
                select_diverse_ordinal_anchors(&mut bucket, adaptive_anchor_cap);
            } else {
                bucket.truncate(adaptive_anchor_cap);
            }
        }
        let Some(&(best_norm, best_score, first_row)) = bucket.first() else {
            continue;
        };
        let meta = PageMeta {
            title: first_row.title.clone(),
            event_date: first_row.page_event_us.and_then(format_date),
            event_at: first_row.page_event_us,
            created_at: first_row.created_us,
            updated_at: first_row.updated_us,
        };
        let matches = if options.conversation || (options.defer_sort && hits.is_empty()) {
            search.highlights(first_row, &plan, options.stem)?
        } else {
            Vec::new()
        };
        let mut passages = if let Some(conversation) = &conversation
            && first_row.match_field.is_none()
            && !matches.is_empty()
        {
            conversation.passages(first_row, &bucket, &meta, budget, &matches)?
        } else {
            Vec::new()
        };
        if passages.is_empty() {
            passages = indexed_passages(
                &connection,
                eligibility,
                &bucket,
                max_passages,
                options,
                budget,
                |row| {
                    if row.chunk_id == first_row.chunk_id {
                        Ok(match_anchor(&row.text, &matches))
                    } else if options.conversation {
                        let spans = search.highlights(row, &plan, options.stem)?;
                        Ok(match_anchor(&row.text, &spans))
                    } else {
                        Ok(0..0)
                    }
                },
            )?;
        } else if options.resolve_dates {
            for passage in &mut passages {
                if let Some(anchor) = passage.event_at.or(meta.event_at).or(meta.created_at) {
                    passage.resolved_dates = resolve_relative_dates(&passage.text, anchor);
                }
            }
        }

        hits.push(EvidenceHit {
            path: first_row.path.clone(),
            score: best_score,
            normalized_score: best_norm,
            meta,
            passages,
        });
    }

    let chronological = outline
        || match options.order {
            ResultOrder::Relevance => false,
            ResultOrder::Chronological => true,
            ResultOrder::Adaptive => {
                should_order_chronologically(original, temporal_intent.as_ref())
            }
        };
    if !options.defer_sort {
        order_hits(&mut hits, chronological);
    }

    Ok(EvidenceReport {
        hits,
        candidates: evaluated_candidates,
        mode_used,
        order_chronologically: chronological && options.defer_sort,
    })
}

/// Conversation turns need the full, original page. An immutable
/// snapshot only serves stored chunks. A page modified since indexing
/// must also use those chunks so that its text and byte offsets agree.
struct Conversation<'a> {
    root: &'a Path,
    connection: &'a Connection,
    eligibility: Eligibility<'a>,
    query_terms: &'a [String],
    options: ConversationOptions<'a>,
}

impl Conversation<'_> {
    fn passages(
        &self,
        first: &ChunkRow,
        bucket: &[(f64, f64, &ChunkRow)],
        meta: &PageMeta,
        budget: usize,
        matches: &[(usize, usize)],
    ) -> Result<Vec<Passage>, SearchError> {
        let Ok(relative) = RelativePath::new(first.path.as_str()) else {
            return Err(SearchError::MissingDocument);
        };
        let Ok(raw) = read::read_bytes(self.root, &relative) else {
            return Ok(Vec::new());
        };
        let digest: Vec<u8> = self.connection.query_row(
            "SELECT digest FROM pages WHERE id = ?",
            (first.page_id,),
            |row| row.get(0),
        )?;
        let actual: [u8; 32] = Sha256::digest(&raw).into();
        if digest != actual {
            return Ok(Vec::new());
        }

        let mut scored_spans: Vec<_> = bucket
            .iter()
            .map(|&(score, _, row)| (row.byte_start, row.byte_end, score))
            .collect();
        let mut outline_buckets = self.options.outline_buckets;
        // For large conversations, sample indexed offsets instead of
        // comparing every turn when choosing the outline.
        if outline_buckets > 0 && raw.len() > 2_000_000 {
            let sampled =
                sample_page_outline_spans(self.connection, first.page_id, self.eligibility)?;
            scored_spans.extend(sampled.into_iter().map(|(start, end)| (start, end, 0.35)));
            outline_buckets = 0;
        }
        let options = ConversationOptions {
            matches,
            scored_spans: &scored_spans,
            outline_buckets,
            ..self.options
        };
        Ok(build_conversation_passages(
            &raw,
            self.query_terms,
            meta,
            budget.min(raw.len()),
            &options,
            |date| {
                self.eligibility
                    .version
                    .includes_event(date.or(meta.event_at).or(meta.created_at))
            },
        ))
    }
}

/// Restores dialogue order after selecting by relevance. Chronological
/// output sorts passages within each page, then pages by their first date.
pub fn order_hits(hits: &mut [EvidenceHit], chronological: bool) {
    for hit in &mut *hits {
        if chronological {
            hit.passages
                .sort_by_key(|p| (p.event_at.is_none(), p.event_at, p.span.byte_start));
        } else if hit.passages.first().is_some_and(|p| p.role.is_some()) {
            hit.passages.sort_by_key(|p| p.span.byte_start);
        }
    }
    if !chronological {
        return;
    }
    let key = |hit: &EvidenceHit| {
        let date = hit
            .passages
            .first()
            .and_then(|p| p.event_at)
            .or(hit.meta.event_at)
            .or(hit.meta.created_at);
        (date.is_none(), date)
    };
    hits.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.path.cmp(&b.path)));
}

/// Appends scope, temporal, and `--current-only` / `--as-of` predicates onto a
/// query joining `chunks c` and `pages p`.
fn append_eligibility_filters(
    sql: &mut String,
    params: &mut Vec<Value>,
    scope: &RelativePath,
    version: VersionFilter,
) {
    append_scope_filter(sql, params, scope);
    if let Some(after) = version.time.after {
        sql.push_str(" AND COALESCE(c.event_us, p.event_us, p.created_us) >= ?");
        params.push(Value::Integer(after));
    }
    if let Some(before) = version.time.before {
        sql.push_str(" AND COALESCE(c.event_us, p.event_us, p.created_us) < ?");
        params.push(Value::Integer(before));
    }
    if let Some(as_of) = version.as_of {
        // Creation, the page event and the chunk must all be known by the cutoff.
        // A dated heading can supply the only date on an otherwise undated page.
        sql.push_str(
            " AND (p.created_us IS NULL OR p.created_us <= ?) \
              AND (p.event_us IS NULL OR p.event_us <= ?) \
              AND COALESCE(c.event_us, p.event_us, p.created_us) <= ?",
        );
        params.extend(std::iter::repeat_n(Value::Integer(as_of), 3));
    }
    if let Some(changed_since) = version.changed_since {
        sql.push_str(" AND COALESCE(p.updated_us, p.event_us, p.created_us) >= ?");
        params.push(Value::Integer(changed_since));
    }
    if version.current_only {
        if let Some(as_of) = version.as_of {
            sql.push_str(
                " AND (p.memory_id IS NULL OR NOT EXISTS (\
                    SELECT 1 FROM revisions r \
                    WHERE r.older_memory_id = p.memory_id AND r.effective_us <= ?\
                 ))",
            );
            params.push(Value::Integer(as_of));
        } else {
            sql.push_str(
                " AND (p.memory_id IS NULL OR NOT EXISTS (\
                    SELECT 1 FROM revisions r WHERE r.older_memory_id = p.memory_id\
                 ))",
            );
        }
    }
}

/// Use the same page and time filters for direct and related passages.
#[derive(Clone, Copy)]
struct Eligibility<'a> {
    scope: &'a RelativePath,
    version: VersionFilter,
    tag: Option<&'a str>,
}

impl Eligibility<'_> {
    fn append(self, sql: &mut String, params: &mut Vec<Value>) {
        append_eligibility_filters(sql, params, self.scope, self.version);
        if let Some(tag) = self.tag {
            sql.push_str(
                " AND c.page_id IN (SELECT t.page_id FROM notes_chunks_fts \
                 JOIN chunks t ON t.id = notes_chunks_fts.rowid WHERE notes_chunks_fts MATCH ?)",
            );
            params.push(Value::Text(format!(
                "tags:\"{}\"",
                tag.replace('"', "\"\"")
            )));
        }
    }
}

/// Break weight ties by source position. Row IDs can change on refresh.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct GraphNode {
    path: String,
    ordinal: i64,
    id: i64,
}

fn graph_node(row: &rusqlite::Row<'_>) -> rusqlite::Result<GraphNode> {
    Ok(GraphNode {
        path: row.get(0)?,
        ordinal: row.get(1)?,
        id: row.get(2)?,
    })
}

/// Performs bounded multi-hop graph traversal (`wikilink`, `supersedes`,
/// `previous`, `next`, plus optional on-demand entity co-mentions) strictly
/// within the active scope and temporal snapshot.
///
/// Returns `chunk_id -> 1-based graph rank`.
fn expand_graph_neighbors(
    connection: &Connection,
    seeds: &[i64],
    eligibility: Eligibility<'_>,
    options: ExpansionOptions,
    context: Context<'_>,
) -> Result<HashMap<i64, usize>, SearchError> {
    if seeds.is_empty() || (options.hops == 0 && !options.entities) {
        return Ok(HashMap::new());
    }
    let effective_hops = options.hops.max(u8::from(options.entities)).min(2);
    let total_pages: i64 = connection.query_row("SELECT COUNT(*) FROM pages", (), |r| r.get(0))?;
    // Skip ubiquitous entities that appear in >25% of pages (with floor of 12 mentions).
    let max_entity_df = (total_pages / 4).max(12);

    let mut scores: HashMap<GraphNode, f64> = HashMap::new();
    let mut visited: BTreeSet<i64> = seeds.iter().copied().collect();
    let mut frontier: Vec<(i64, f64)> = seeds.iter().map(|&id| (id, 1.0)).collect();

    for hop in 0..effective_hops {
        let decay = if hop == 0 { 1.0 } else { DEFAULT_GRAPH_DECAY };
        let mut next_frontier: Vec<(GraphNode, f64)> = Vec::new();
        for (src, src_weight) in &frontier {
            context.check_interrupt()?;
            if visited.len() >= options.max_nodes {
                break;
            }
            let neighbors = fetch_eligible_neighbors(
                connection,
                *src,
                eligibility,
                options.entities,
                max_entity_df,
                options.fanout,
            )?;
            for (dst, edge_weight) in neighbors {
                if visited.len() >= options.max_nodes && !visited.contains(&dst.id) {
                    continue;
                }
                let contribution = src_weight * edge_weight * decay;
                if visited.insert(dst.id) {
                    next_frontier.push((dst.clone(), contribution));
                }
                *scores.entry(dst).or_default() += contribution;
            }
        }
        next_frontier.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
        next_frontier.truncate(options.seeds);
        frontier = next_frontier
            .into_iter()
            .map(|(node, weight)| (node.id, weight))
            .collect();
        if frontier.is_empty() {
            break;
        }
    }

    // Rank discovered non-seed (and reinforced) chunks deterministically.
    let mut ranked: Vec<_> = scores.into_iter().collect();
    ranked.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
    ranked.truncate(12);
    Ok(ranked
        .into_iter()
        .enumerate()
        .map(|(idx, (node, _))| (node.id, idx + 1))
        .collect())
}

/// Fetches up to `fanout` eligible neighbor chunks of `src_chunk` across
/// structural `edges` and (optionally) rare shared entity `mentions`.
fn fetch_eligible_neighbors(
    connection: &Connection,
    src_chunk: i64,
    eligibility: Eligibility<'_>,
    include_entities: bool,
    max_entity_df: i64,
    fanout: usize,
) -> Result<Vec<(GraphNode, f64)>, SearchError> {
    let mut acc: HashMap<GraphNode, f64> = HashMap::new();
    let fanout_i64 = i64::try_from(fanout).unwrap_or(i64::MAX);

    // 1. Explicit edges (outgoing & incoming).
    let mut edge_sql = String::from(
        "SELECT p.path, c.ordinal, c.id, e.weight \
         FROM edges e \
         JOIN chunks c ON c.id = CASE WHEN e.src = ? THEN e.dst ELSE e.src END \
         JOIN pages p ON p.id = c.page_id \
         WHERE (e.src = ? OR e.dst = ?) AND c.id != ?",
    );
    let mut edge_params = vec![
        Value::Integer(src_chunk),
        Value::Integer(src_chunk),
        Value::Integer(src_chunk),
        Value::Integer(src_chunk),
    ];
    eligibility.append(&mut edge_sql, &mut edge_params);
    edge_sql.push_str(" ORDER BY e.weight DESC, p.path, c.ordinal LIMIT ?");
    edge_params.push(Value::Integer(fanout_i64));

    {
        let mut stmt = connection.prepare(&edge_sql)?;
        let rows = stmt.query_map(params_from_iter(edge_params), |row| {
            Ok((graph_node(row)?, row.get::<_, f64>(3)?))
        })?;
        for item in rows {
            let (dst, weight) = item?;
            *acc.entry(dst).or_insert(0.0) += weight;
        }
    }

    // 2. On-demand entity co-mention neighbors (inverted index; zero quadratic cliques).
    if include_entities {
        let mut ent_sql = String::from(
            "SELECT p.path, c.ordinal, c.id, COUNT(DISTINCT m2.entity_id) AS shared \
             FROM mentions m1 \
             JOIN mentions m2 ON m2.entity_id = m1.entity_id AND m2.chunk_id != m1.chunk_id \
             JOIN chunks c ON c.id = m2.chunk_id \
             JOIN pages p ON p.id = c.page_id \
             WHERE m1.chunk_id = ? \
               AND (SELECT COUNT(DISTINCT c3.page_id) FROM mentions m3 JOIN chunks c3 ON c3.id = m3.chunk_id WHERE m3.entity_id = m1.entity_id) <= ?",
        );
        let mut ent_params = vec![Value::Integer(src_chunk), Value::Integer(max_entity_df)];
        eligibility.append(&mut ent_sql, &mut ent_params);
        ent_sql.push_str(" GROUP BY c.id ORDER BY shared DESC, p.path, c.ordinal LIMIT ?");
        ent_params.push(Value::Integer(fanout_i64));

        let mut stmt = connection.prepare(&ent_sql)?;
        let rows = stmt.query_map(params_from_iter(ent_params), |row| {
            Ok((graph_node(row)?, row.get::<_, i64>(3)?))
        })?;
        for item in rows {
            let (dst, shared) = item?;
            let shared_f = f64::from(u32::try_from(shared).unwrap_or(1));
            *acc.entry(dst).or_insert(0.0) += (0.5 * shared_f).min(1.5);
        }
    }

    let mut out: Vec<_> = acc.into_iter().collect();
    out.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
    out.truncate(fanout);
    Ok(out)
}

/// Columns shared by the ranked hits and their neighbors.
const CHUNK_ROWS: &str = "SELECT c.id, c.page_id, c.ordinal, p.path, p.title, \
    c.byte_start, c.byte_end, c.line_start, c.line_end, \
    c.heading, c.heading_line, c.event_us, p.event_us, \
    p.created_us, p.updated_us, c.text, c.match_field FROM chunks c \
    JOIN pages p ON p.id = c.page_id";

/// Keep even an unbounded candidate request below SQLite's parameter limit.
fn load_chunks_by_ids(connection: &Connection, ids: &[i64]) -> Result<Vec<ChunkRow>, SearchError> {
    let mut out = Vec::with_capacity(ids.len());
    for batch in ids.chunks(500) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!("{CHUNK_ROWS} WHERE c.id IN ({placeholders})");
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(batch), map_chunk_row)?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}

/// rusqlite reads signed integers. Reject malformed source coordinates.
fn coordinate<T: TryFrom<i64>>(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<T> {
    let value = row.get(column)?;
    T::try_from(value).map_err(|_error| rusqlite::Error::IntegralValueOutOfRange(column, value))
}

/// Maps one SQLite row into [`ChunkRow`].
fn map_chunk_row(row: &rusqlite::Row<'_>) -> Result<ChunkRow, rusqlite::Error> {
    Ok(ChunkRow {
        chunk_id: row.get(0)?,
        page_id: row.get(1)?,
        ordinal: row.get(2)?,
        path: row.get(3)?,
        title: row.get(4)?,
        byte_start: coordinate(row, 5)?,
        byte_end: coordinate(row, 6)?,
        line_start: coordinate(row, 7)?,
        line_end: coordinate(row, 8)?,
        heading: row.get(9)?,
        heading_line: row
            .get::<_, Option<i64>>(10)?
            .map(|v| {
                usize::try_from(v).map_err(|_error| rusqlite::Error::IntegralValueOutOfRange(10, v))
            })
            .transpose()?,
        event_us: row.get(11)?,
        page_event_us: row.get(12)?,
        created_us: row.get(13)?,
        updated_us: row.get(14)?,
        text: row.get(15)?,
        match_field: row.get(16)?,
    })
}

/// A neighbor range must stop at the first excluded chunk. Merging
/// across a gap would advertise a source span containing ineligible text.
fn indexed_passages(
    connection: &Connection,
    eligibility: Eligibility<'_>,
    bucket: &[(f64, f64, &ChunkRow)],
    max_passages: usize,
    options: &PassageSearchOptions,
    mut budget: usize,
    match_in: impl Fn(&ChunkRow) -> Result<Range<usize>, SearchError>,
) -> Result<Vec<Passage>, SearchError> {
    let mut passages = Vec::new();
    if options.neighbors == 0 {
        for &(_, _, anchor) in bucket.iter().take(max_passages) {
            if budget == 0 {
                break;
            }
            passages.push(merge_neighbor_chunks(
                std::slice::from_ref(anchor),
                anchor,
                options,
                &mut budget,
                match_in(anchor)?,
            ));
        }
        return Ok(passages);
    }
    let radius = i64::try_from(options.neighbors).unwrap_or(i64::MAX);
    let mut sql = format!(
        "{CHUNK_ROWS} WHERE c.page_id = ? AND c.ordinal BETWEEN ? AND ? AND c.match_field IS NULL"
    );
    let mut filters = Vec::new();
    append_eligibility_filters(
        &mut sql,
        &mut filters,
        eligibility.scope,
        eligibility.version,
    );
    sql.push_str(" ORDER BY c.ordinal");
    let mut statement = connection.prepare(&sql)?;
    let mut covered = BTreeSet::new();
    for &(_, _, anchor) in bucket {
        if passages.len() >= max_passages || budget == 0 {
            break;
        }
        if anchor.match_field.is_some() {
            passages.push(merge_neighbor_chunks(
                std::slice::from_ref(anchor),
                anchor,
                options,
                &mut budget,
                match_in(anchor)?,
            ));
            continue;
        }
        if covered.contains(&anchor.ordinal) {
            continue;
        }
        let range = [
            Value::Integer(anchor.page_id),
            Value::Integer(anchor.ordinal.saturating_sub(radius)),
            Value::Integer(anchor.ordinal.saturating_add(radius)),
        ];
        let rows = statement
            .query_map(
                params_from_iter(range.iter().chain(&filters)),
                map_chunk_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let run = rows
            .chunk_by(|a, b| {
                a.ordinal.checked_add(1) == Some(b.ordinal)
                    && !covered.contains(&a.ordinal)
                    && !covered.contains(&b.ordinal)
            })
            .find(|group| group.iter().any(|row| row.ordinal == anchor.ordinal))
            .ok_or(SearchError::MissingDocument)?;
        covered.extend(run.iter().map(|row| row.ordinal));
        passages.push(merge_neighbor_chunks(
            run,
            anchor,
            options,
            &mut budget,
            match_in(anchor)?,
        ));
    }
    Ok(passages)
}

/// The index overlaps chunks by whole lines. Count lines instead of
/// bytes because raw CRLF endings normalize to LF in stored text.
fn fresh_lines(text: &str, start_line: usize, previous_end: usize) -> &str {
    if start_line > previous_end {
        return text;
    }
    text.match_indices('\n')
        .nth(previous_end - start_line)
        .map_or("", |(offset, _)| &text[offset + 1..])
}

/// Preserve the anchor's heading while resolving relative dates against
/// each section's own date. Only report phrases in the delivered text.
fn merge_neighbor_chunks(
    neighbors: &[ChunkRow],
    anchor: &ChunkRow,
    options: &PassageSearchOptions,
    budget: &mut usize,
    mut matched: Range<usize>,
) -> Passage {
    let first = &neighbors[0];
    let last = &neighbors[neighbors.len() - 1];
    let mut merged_text = first.text.clone();
    let mut sections = Vec::new();
    let mut start = 0;
    for pair in neighbors.windows(2) {
        let previous = &pair[0];
        let next = &pair[1];
        if previous.byte_end == next.byte_start {
            // Two parts of the same long physical line.
            merged_text.push_str(&next.text);
        } else {
            if options.resolve_dates && previous.event_us != next.event_us {
                sections.push((start, merged_text.len(), previous.event_us));
                start = merged_text.len() + 1;
            }
            merged_text.push('\n');
            merged_text.push_str(fresh_lines(&next.text, next.line_start, previous.line_end));
        }
        if next.chunk_id == anchor.chunk_id {
            let base = merged_text.len() - next.text.len();
            matched = base + matched.start..base + matched.end;
        }
    }

    if options.resolve_dates {
        sections.push((start, merged_text.len(), last.event_us));
    }
    let original_start = matched.start;
    if options.conversation {
        if let Some((cut, _)) = merged_text.char_indices().nth(*budget) {
            if matched.end <= cut {
                merged_text.truncate(cut);
            } else {
                (merged_text, matched) = clip_around(&merged_text, matched, *budget);
            }
            *budget = 0;
        } else {
            *budget -= merged_text.chars().count();
        }
    }
    let mut resolved_dates = Vec::new();
    if options.resolve_dates {
        let visible = |offset: usize| {
            (offset + matched.start)
                .saturating_sub(original_start)
                .min(merged_text.len())
        };
        for (start, end, date) in sections {
            if let Some(timestamp) = date.or(anchor.page_event_us).or(anchor.created_us) {
                let section = &merged_text[visible(start)..visible(end)];
                for resolved in resolve_relative_dates(section, timestamp) {
                    if !resolved_dates.contains(&resolved) {
                        resolved_dates.push(resolved);
                    }
                }
            }
        }
    }
    let event_at = anchor.event_us.or(anchor.page_event_us);
    Passage {
        span: SourceSpan {
            byte_start: first.byte_start,
            byte_end: last.byte_end,
            line_start: first.line_start,
            line_end: last.line_end,
        },
        heading: (!anchor.heading.is_empty()).then(|| anchor.heading.clone()),
        heading_line: anchor.heading_line,
        event_date: event_at.and_then(format_date),
        event_at,
        text: merged_text,
        anchor: matched,
        match_field: anchor.match_field.clone(),
        role: None,
        resolved_dates,
    }
}

/// Selects up to `max_seeds` graph-expansion seed chunk IDs prioritizing one
/// top-ranked chunk per distinct page before taking a second chunk from any
/// page.
fn select_page_diverse_seeds(
    connection: &Connection,
    candidates: &[i64],
    max_seeds: usize,
) -> Result<Vec<i64>, SearchError> {
    if candidates.is_empty() || max_seeds == 0 {
        return Ok(Vec::new());
    }
    let mut unique: Vec<i64> = Vec::with_capacity(candidates.len());
    let mut seen = BTreeSet::new();
    for &cid in candidates {
        if seen.insert(cid) {
            unique.push(cid);
        }
    }
    let mut chunk_to_page = HashMap::with_capacity(unique.len());
    for batch in unique.chunks(500) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!("SELECT id, page_id FROM chunks WHERE id IN ({placeholders})");
        let mut stmt = connection.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(batch), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (cid, pid) = row?;
            chunk_to_page.insert(cid, pid);
        }
    }

    let mut chosen = Vec::with_capacity(max_seeds.min(unique.len()));
    let mut seen_pages = BTreeSet::new();
    // Pass 1: one best chunk per distinct page.
    for &cid in &unique {
        if let Some(&pid) = chunk_to_page.get(&cid)
            && seen_pages.insert(pid)
        {
            chosen.push(cid);
            if chosen.len() >= max_seeds {
                return Ok(chosen);
            }
        }
    }
    // Pass 2: fill any remaining seed slots with next-best chunks.
    let chosen_set: BTreeSet<i64> = chosen.iter().copied().collect();
    for &cid in &unique {
        if !chosen_set.contains(&cid) {
            chosen.push(cid);
            if chosen.len() >= max_seeds {
                break;
            }
        }
    }
    Ok(chosen)
}

/// Splits compound natural-language queries on structural coordination and
/// comparison boundaries (`or`, `vs`, `versus`, `and`, `,`, `before`, `after`,
/// `between`) into `2..=4` independent FTS5 disjunctive facet expressions.
///
/// Protects calendar date commas (`September 15, 2035`) from splitting and
/// skips pure comparison-framing clauses (`"Which happened first"`).
fn extract_query_facets(query_text: &str) -> Vec<String> {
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
        let terms = extract_conversation_query_terms(&clause);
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
fn extract_conversation_query_terms(query_text: &str) -> Vec<String> {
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

/// Internal implementation of [`map_entities`].
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading entity map filters and notice buffer"
)]
fn map_entities_inner(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    entity_filter: Option<&str>,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<EntitySummary>, SearchError> {
    settings.validate().map_err(SearchError::Settings)?;
    let (connection, scope) = open_index(listing, settings, name, false, context, notices)?;

    let version = VersionFilter {
        time,
        ..VersionFilter::default()
    };
    let mut sql = String::from(
        "SELECT e.id, e.kind, e.normalized, MIN(m.display), COUNT(*) AS cnt \
         FROM entities e \
         JOIN mentions m ON m.entity_id = e.id \
         JOIN chunks c ON c.id = m.chunk_id \
         JOIN pages p ON p.id = c.page_id \
         WHERE 1 = 1",
    );
    let mut params: Vec<Value> = Vec::new();
    if let Some(target) = entity_filter {
        let norm = normalize_entity_name(target);
        if norm.is_empty() {
            return Ok(Vec::new());
        }
        sql.push_str(" AND instr(e.normalized, ?) > 0");
        params.push(Value::Text(norm));
    }
    append_eligibility_filters(&mut sql, &mut params, &scope, version);
    sql.push_str(" GROUP BY e.id ORDER BY cnt DESC, e.normalized, e.kind LIMIT ?");
    params.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));

    let mut stmt = connection.prepare(&sql)?;
    let entities: Vec<(i64, String, String, String, i64)> = stmt
        .query_map(params_from_iter(params), |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    let max_mentions_per_entity = if entity_filter.is_some() {
        50_i64
    } else {
        5_i64
    };
    let mut out = Vec::with_capacity(entities.len());
    for (entity_id, kind, normalized, display, cnt) in entities {
        context.check_interrupt()?;
        let mut m_sql = String::from(
            "SELECT p.path, m.line, COALESCE(c.event_us, p.event_us, p.created_us) AS ev \
             FROM mentions m \
             JOIN chunks c ON c.id = m.chunk_id \
             JOIN pages p ON p.id = c.page_id \
             WHERE m.entity_id = ?",
        );
        let mut m_params = vec![Value::Integer(entity_id)];
        append_eligibility_filters(&mut m_sql, &mut m_params, &scope, version);
        m_sql.push_str(" ORDER BY ev ASC, p.path ASC, m.line ASC LIMIT ?");
        m_params.push(Value::Integer(max_mentions_per_entity));

        let mut m_stmt = connection.prepare(&m_sql)?;
        let mentions = m_stmt
            .query_map(params_from_iter(m_params), |row| {
                let line: i64 = row.get(1)?;
                let ev: Option<i64> = row.get(2)?;
                Ok(EntityMention {
                    path: row.get(0)?,
                    line: usize::try_from(line).unwrap_or(1),
                    event_date: ev.and_then(format_date),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        out.push(EntitySummary {
            kind,
            normalized,
            display,
            mentions_count: usize::try_from(cnt).unwrap_or(0),
            mentions,
        });
    }
    Ok(out)
}

/// Internal implementation of [`map_topics`].
fn map_topics_inner(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<TopicSummary>, SearchError> {
    settings.validate().map_err(SearchError::Settings)?;
    let (connection, scope) = open_index(listing, settings, name, false, context, notices)?;

    let version = VersionFilter {
        time,
        ..VersionFilter::default()
    };
    let mut sql = String::from(
        "SELECT c.page_id, c.text, c.line_start, c.line_end, c.byte_start, c.byte_end \
         FROM chunks c \
         JOIN pages p ON p.id = c.page_id \
         WHERE c.match_field IS NULL",
    );
    let mut params = Vec::new();
    append_eligibility_filters(&mut sql, &mut params, &scope, version);

    sql.push_str(" ORDER BY c.page_id, c.ordinal");
    let mut stmt = connection.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;

    // Restore hard-split lines before tokenizing, and count each line in
    // an overlapping pair of chunks only once.
    #[derive(Default)]
    struct Frequency {
        occurrences: usize,
        pages: usize,
        last_page: Option<i64>,
    }
    let mut total_pages = 0_usize;
    let mut counts: HashMap<String, Frequency> = HashMap::new();
    let mut pending = String::new();
    let mut previous = None;
    let mut count = |page_id: i64, content: &str| {
        for term in extract_topic_terms(content) {
            let frequency = counts.entry(term).or_default();
            frequency.occurrences += 1;
            if frequency.last_page != Some(page_id) {
                frequency.pages += 1;
                frequency.last_page = Some(page_id);
            }
        }
    };

    while let Some(row) = rows.next()? {
        context.check_interrupt()?;
        let page: i64 = row.get(0)?;
        let content: String = row.get(1)?;
        let line_start: usize = coordinate(row, 2)?;
        let line_end: usize = coordinate(row, 3)?;
        let byte_start: i64 = row.get(4)?;
        let byte_end: i64 = row.get(5)?;
        let mut overlap_end = 0;

        if let Some((old_page, old_line, old_byte)) = previous {
            if old_page != page || old_byte != byte_start {
                count(old_page, &pending);
                pending.clear();
                if old_page == page {
                    overlap_end = old_line;
                } else {
                    total_pages += 1;
                }
            }
        } else {
            total_pages += 1;
        }
        pending.push_str(fresh_lines(&content, line_start, overlap_end));
        previous = Some((page, line_end, byte_end));
    }
    if let Some((page, _, _)) = previous {
        count(page, &pending);
    }

    let total_f = f64::from(u32::try_from(total_pages).unwrap_or(u32::MAX));

    let mut topics = Vec::with_capacity(counts.len());
    for (term, frequency) in counts {
        let occ = frequency.occurrences;
        let df = frequency.pages;
        // Reject ubiquitous terms present in >80% of pages when corpus has >= 5 pages.
        if total_pages >= 5 && df * 5 > total_pages * 4 {
            continue;
        }
        let occ_f = f64::from(u32::try_from(occ).unwrap_or(u32::MAX));
        let df_f = f64::from(u32::try_from(df).unwrap_or(u32::MAX));
        let score = (1.0 + occ_f).ln() * ((1.0 + total_f) / (1.0 + df_f)).ln();
        topics.push(TopicSummary {
            term,
            occurrences: occ,
            pages: df,
            score,
        });
    }

    topics.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| right.occurrences.cmp(&left.occurrences))
            .then_with(|| left.term.cmp(&right.term))
    });
    topics.truncate(limit.max(1));
    Ok(topics)
}

/// Queries up to `limit` chunk IDs whose event timestamp falls within
/// `[start_us, end_us]` inside the active scope, optional `--tag`, and version snapshot.
fn query_chunks_in_date_range(
    connection: &Connection,
    eligibility: Eligibility<'_>,
    start_us: i64,
    end_us: i64,
    limit: i64,
) -> Result<Vec<i64>, SearchError> {
    let mut sql = String::from(
        "SELECT c.id FROM chunks c JOIN pages p ON p.id = c.page_id \
         WHERE c.match_field IS NULL AND COALESCE(c.event_us, p.event_us, p.created_us) BETWEEN ? AND ?",
    );
    let mut params = vec![Value::Integer(start_us), Value::Integer(end_us)];
    eligibility.append(&mut sql, &mut params);
    sql.push_str(" ORDER BY COALESCE(c.event_us, p.event_us, p.created_us) ASC, p.path ASC, c.ordinal ASC LIMIT ?");
    params.push(Value::Integer(limit));
    let mut stmt = connection.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| r.get::<_, i64>(0))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(SearchError::from)
}

/// Samples evenly spaced anchors without scanning large conversations
/// twice. An anchor outside the active date range is skipped.
fn sample_page_outline_spans(
    connection: &Connection,
    page_id: i64,
    eligibility: Eligibility<'_>,
) -> Result<Vec<(u64, u64)>, SearchError> {
    const BUCKETS: i64 = 8;
    let total: i64 = connection.query_row(
        "SELECT COUNT(*) FROM chunks WHERE page_id = ? AND match_field IS NULL",
        (page_id,),
        |row| row.get(0),
    )?;
    let step = (total / BUCKETS).max(1);
    let mut sql = String::from(
        "SELECT c.byte_start, c.byte_end FROM chunks c JOIN pages p ON p.id = c.page_id \
         WHERE c.page_id = ? AND c.ordinal = ? AND c.match_field IS NULL",
    );
    let mut filters = Vec::new();
    append_eligibility_filters(
        &mut sql,
        &mut filters,
        eligibility.scope,
        eligibility.version,
    );
    let mut statement = connection.prepare(&sql)?;
    let mut spans = Vec::new();
    for bucket in 0..BUCKETS {
        let ordinal = bucket * step;
        if ordinal >= total {
            break;
        }
        let key = [Value::Integer(page_id), Value::Integer(ordinal)];
        let span = statement
            .query_row(params_from_iter(key.iter().chain(&filters)), |row| {
                Ok((coordinate(row, 0)?, coordinate(row, 1)?))
            })
            .optional()?;
        if let Some(span) = span {
            spans.push(span);
        }
    }
    Ok(spans)
}

/// Corpus-level term DF summary computed from the existing SQLite FTS5 index.
#[derive(Default)]
struct TermIdfSummary {
    weighted_terms: Vec<(String, f64)>,
    specific_attrs: Vec<String>,
}

/// Computes exact corpus-IDF weights for `terms` using the existing SQLite
/// FTS5 chunk index, and partitions out specific (non-ubiquitous, non-calendar)
/// attribute/relation terms for `--support-aware`.
fn compute_term_document_frequencies(
    connection: &Connection,
    terms: &[String],
) -> Result<TermIdfSummary, SearchError> {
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
    Ok(TermIdfSummary {
        weighted_terms: weighted,
        specific_attrs,
    })
}

/// Keeps the top-2 highest-scoring anchors in `bucket` and selects remaining
/// anchors up to `cap` maximizing minimum ordinal distance from already-picked
/// anchors so long mega-sessions cover distinct parts of the conversation.
fn select_diverse_ordinal_anchors(bucket: &mut Vec<(f64, f64, &ChunkRow)>, cap: usize) {
    if bucket.len() <= cap || cap <= 2 {
        bucket.truncate(cap);
        return;
    }
    let mut chosen: Vec<(f64, f64, &ChunkRow)> = Vec::with_capacity(cap);
    let mut remaining: Vec<(f64, f64, &ChunkRow)> = std::mem::take(bucket);
    chosen.push(remaining.remove(0));
    chosen.push(remaining.remove(0));

    while chosen.len() < cap && !remaining.is_empty() {
        let mut best_pos = 0_usize;
        let mut best_val = f64::NEG_INFINITY;
        for (pos, cand) in remaining.iter().enumerate() {
            let min_dist = chosen
                .iter()
                .map(|c| c.2.ordinal.abs_diff(cand.2.ordinal))
                .min()
                .unwrap_or(0);
            let dist_bonus =
                (f64::from(u32::try_from(min_dist.min(20)).unwrap_or(20)) / 20.0) * 0.35;
            let val = cand.0 + dist_bonus;
            if val > best_val + 1e-12 {
                best_val = val;
                best_pos = pos;
            }
        }
        chosen.push(remaining.remove(best_pos));
    }
    *bucket = chosen;
}

/// Split the conversation budget in relevance order. Give short result
/// lists equal shares, then favor the highest ranks on longer lists.
/// Rounded shares come from the remaining budget so they never exceed it.
fn allocate_page_budgets(num_pages: usize, options: &PassageSearchOptions) -> Vec<usize> {
    let cap = options.turn_budget.map_or(4_000, NonZeroUsize::get);
    let mut budgets = vec![cap; num_pages];
    let Some(total) = options.context_budget else {
        return budgets;
    };
    if num_pages > 10 {
        let first = cap.min(3_600);
        for (rank, budget) in budgets.iter_mut().enumerate() {
            *budget = match rank {
                0..10 => first,
                10..15 => (first * 68 / 100).max(1),
                _ => (first * 45 / 100).max(1),
            };
        }
    }
    // A user-supplied per-turn budget and its product with the page
    // count can span the entire usize range.
    let mut sum: u128 = budgets.iter().map(|&b| b as u128).sum();
    let mut remaining = total.get() as u128;
    if remaining < sum {
        for budget in &mut budgets {
            let original = *budget as u128;
            let share = (remaining * original).div_ceil(sum);
            sum -= original;
            remaining -= share;
            *budget = usize::try_from(share).expect("a share fits the requested budget");
        }
    }
    budgets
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
fn should_order_chronologically(
    query_text: &str,
    temporal_intent: Option<&TemporalIntent>,
) -> bool {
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
fn is_current_state_query(query_text: &str) -> bool {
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
fn is_outline_query(query_text: &str) -> bool {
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
fn is_operand_query(query_text: &str) -> bool {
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
fn is_assistant_recall_query(query_text: &str) -> bool {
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
