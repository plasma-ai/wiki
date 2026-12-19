//! Schema v5 passage retrieval, temporal/supersession filtering, Porter
//! stemming, bounded two-hop graph traversal, RRF fusion, and derived-cache
//! entity/topic maps.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;

use rusqlite::Connection;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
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
use crate::evidence::build_conversation_passages_with_options;
use crate::evidence::contains_term_boundary;
use crate::name;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::retrieval_index;
use crate::retrieval_index::RetrievalBuildStats;
use crate::run::Run;
use crate::search::DEFAULT_LIMIT;
use crate::search::EvidenceReport;
use crate::search::Query;
use crate::search::QueryMode;
use crate::search::SearchError;
use crate::search::build_match_expressions;
use crate::settings::Settings;
use crate::temporal::TemporalIntent;
use crate::temporal::TimeFilter;
use crate::temporal::extract_explicit_as_of;
use crate::temporal::extract_temporal_intent;
use crate::temporal::resolve_relative_dates;
use crate::timing::Stage;
use crate::walk::Listing;

/// Chunk BM25 weights: `title = 3.0, heading = 5.0, tags = 2.0, body = 1.0`.
const CHUNK_BM25_WEIGHTS: &str = "3.0, 5.0, 2.0, 1.0";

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

/// SQLite generic error code.
const SQLITE_ERROR: i32 = 1;

/// Retrieval granularity for `wiki search --unit`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RetrievalUnit {
    /// Whole-page retrieval against `.wiki/cache/search.v2.db` (default).
    #[default]
    Page,
    /// Sub-document passage retrieval against `.wiki/cache/retrieval.v5.db`.
    Passage,
}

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

/// Options controlling Schema v5 passage retrieval in [`search_passages`].
#[derive(Debug, Clone, Default, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "opt-in retrieval option flags mirror CLI search flags directly"
)]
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
    /// Enable Commit 4 focused turn selection (corpus IDF term weighting,
    /// token-boundary matching, adaptive mega-session anchors, multi-window clipping).
    pub focused: bool,
    /// Optional query reference timestamp (`--reference-date`) in UTC microseconds.
    pub reference_date: Option<i64>,
    /// Enable Commit 4 multi-mode temporal query planning (`as of`, `by`,
    /// `before`, `on <date>`, `after`, `between`, relative lookback windows).
    pub temporal_intent: bool,
    /// Enable Commit 4 attribute/relation support precision controls (downweight
    /// ubiquitous identity-only or graph-only hits lacking attribute term support).
    pub support_aware: bool,
    /// Enable Commit 4 deterministic budgeted chronological outlines for
    /// ordering and summarization queries.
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

/// Rebuilds or refreshes `.wiki/cache/retrieval.v5.db` (including Porter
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

/// Executes Schema v5 sub-document passage retrieval with optional Porter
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

/// Lists top entities from the derived Schema v5 cache without modifying wiki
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
/// the derived Schema v5 cache.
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
    let connection =
        retrieval_index::open_and_refresh(root, &files, include_porter, true, context, notices)?;
    let snapshot_id = if write_snapshot {
        Some(retrieval_index::create_snapshot(
            root,
            &connection,
            &files,
            context,
        )?)
    } else {
        None
    };
    retrieval_index::read_stats(&connection, snapshot_id)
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
    let (primary_expr, primary_mode, fallback_expr) =
        build_match_expressions(query, effective_mode)?;

    let mut effective_version = options.version;
    let has_explicit_time = !effective_version.time.is_empty()
        || effective_version.as_of.is_some()
        || effective_version.changed_since.is_some();

    let (connection, scope) = if let Some(snapshot_id) = options.snapshot.as_deref() {
        let scope = if name.is_empty() {
            RelativePath::root()
        } else {
            let trimmed = text::rstrip_chars(name, "/");
            RelativePath::new(trimmed).map_err(|error| SearchError::InvalidQuery {
                expression: name.to_owned(),
                message: format!("invalid scope path for snapshot query: {error}"),
            })?
        };
        let conn = retrieval_index::open_snapshot(listing.root(), snapshot_id)?;
        (conn, scope)
    } else {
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
        let conn = retrieval_index::open_and_refresh(
            listing.root(),
            &files,
            options.stem,
            false,
            context,
            notices,
        )?;
        (conn, scope)
    };

    let has_dated_pages: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pages WHERE event_us IS NOT NULL OR created_us IS NOT NULL)",
            (),
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        != 0;

    let temporal_intent: Option<TemporalIntent> =
        if options.temporal_intent && !has_explicit_time && !query.raw {
            extract_temporal_intent(query.text, options.reference_date)
        } else {
            None
        };

    let mut inferred_as_of_legacy = false;
    let mut strict_before_anchor_fallback: Option<i64> = None;
    if let Some(ref intent) = temporal_intent {
        if has_dated_pages {
            match intent {
                TemporalIntent::StateAsOf { cutoff_us, .. } => {
                    effective_version.as_of = Some(*cutoff_us);
                }
                TemporalIntent::Before {
                    day_start_us,
                    day_end_us,
                    allow_anchor_day,
                    ..
                } => {
                    if *allow_anchor_day {
                        effective_version.as_of = Some(*day_end_us);
                    } else {
                        effective_version.as_of = Some(day_start_us.saturating_sub(1));
                        strict_before_anchor_fallback = Some(*day_end_us);
                    }
                }
                TemporalIntent::OnDate { .. }
                | TemporalIntent::After { .. }
                | TemporalIntent::Between { .. }
                | TemporalIntent::RelativeWindow { .. } => {}
            }
        }
    } else if options.auto_as_of
        && effective_version.as_of.is_none()
        && let Some((_, cutoff_us)) = extract_explicit_as_of(query.text)
    {
        effective_version.as_of = Some(cutoff_us);
        inferred_as_of_legacy = true;
    }

    let limit_u64 = limit.unwrap_or(DEFAULT_LIMIT);
    let default_mult = if options.facets || options.blend {
        10
    } else {
        6
    };
    let default_floor = if options.facets || options.blend {
        200
    } else {
        50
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
    let candidate_cap = i64::try_from(candidate_limit).unwrap_or(i64::MAX);

    // 1. Primary lexical channel (strict or disjunctive) with strict->OR fallback
    //    and optional single-process `--blend` strict+OR union.
    let mut mode_used = primary_mode;
    let mut active_expr = primary_expr.as_str();
    let mut lex_hits = query_fts_chunks(
        &connection,
        "notes_chunks_fts",
        active_expr,
        &scope,
        effective_version,
        candidate_cap,
    )?;
    let strict_hit_ids: BTreeSet<i64> = if options.blend && primary_mode == QueryMode::All {
        lex_hits.iter().map(|&(cid, _)| cid).collect()
    } else {
        BTreeSet::new()
    };
    if lex_hits.is_empty()
        && let Some(fallback) = fallback_expr.as_deref()
    {
        active_expr = fallback;
        mode_used = QueryMode::Any;
        lex_hits = query_fts_chunks(
            &connection,
            "notes_chunks_fts",
            active_expr,
            &scope,
            effective_version,
            candidate_cap,
        )?;
    } else if options.blend
        && let Some(fallback) = fallback_expr.as_deref()
    {
        // Always union disjunctive passage hits in `--blend` mode (strict hits
        // retain their boost) so one long page with many strict chunks never
        // starves other relevant pages out of top-K.
        let or_hits = query_fts_chunks(
            &connection,
            "notes_chunks_fts",
            fallback,
            &scope,
            effective_version,
            candidate_cap,
        )?;
        let mut seen: BTreeSet<i64> = lex_hits.iter().map(|&(cid, _)| cid).collect();
        for (cid, bm25) in or_hits {
            if seen.insert(cid) {
                lex_hits.push((cid, bm25));
            }
        }
        active_expr = fallback;
        mode_used = QueryMode::Any;
    }

    // 2. Optional Porter-stemmed channel.
    let use_porter = options.stem && retrieval_index::is_porter_enabled(&connection)?;
    let mut stem_hits: Vec<(i64, f64)> = Vec::new();
    if use_porter {
        stem_hits = query_fts_chunks(
            &connection,
            "notes_porter_fts",
            active_expr,
            &scope,
            effective_version,
            candidate_cap,
        )?;
        if stem_hits.is_empty()
            && lex_hits.is_empty()
            && let Some(fallback) = fallback_expr.as_deref()
        {
            mode_used = QueryMode::Any;
            stem_hits = query_fts_chunks(
                &connection,
                "notes_porter_fts",
                fallback,
                &scope,
                effective_version,
                candidate_cap,
            )?;
        }
    }

    // 2b. Optional deterministic multi-facet sub-clause channels inside the
    //     same SQLite connection (enforcing identical scope + temporal filters).
    let facet_exprs: Vec<String> = if options.facets && !query.raw {
        extract_query_facets(query.text, query.tag)
    } else {
        Vec::new()
    };
    let mut chunk_facet_mask: HashMap<i64, u32> = HashMap::new();
    let mut facet_rrf_bonus: HashMap<i64, f64> = HashMap::new();
    let mut facet_chunk_ids: Vec<i64> = Vec::new();
    if facet_exprs.len() >= 2 {
        let per_facet_cap = (candidate_cap / 2).max(40);
        for (f_idx, f_expr) in facet_exprs.iter().enumerate() {
            let bit = 1_u32 << f_idx;
            let mut f_hits = query_fts_chunks(
                &connection,
                "notes_chunks_fts",
                f_expr,
                &scope,
                effective_version,
                per_facet_cap,
            )?;
            if use_porter {
                let p_hits = query_fts_chunks(
                    &connection,
                    "notes_porter_fts",
                    f_expr,
                    &scope,
                    effective_version,
                    per_facet_cap,
                )?;
                let mut f_seen: BTreeSet<i64> = f_hits.iter().map(|&(cid, _)| cid).collect();
                for (cid, bm25) in p_hits {
                    if f_seen.insert(cid) {
                        f_hits.push((cid, bm25));
                    }
                }
            }
            for (rank0, &(cid, _)) in f_hits.iter().enumerate() {
                *chunk_facet_mask.entry(cid).or_insert(0) |= bit;
                let contrib =
                    0.35 / (RRF_K + f64::from(u32::try_from(rank0 + 1).unwrap_or(u32::MAX)));
                *facet_rrf_bonus.entry(cid).or_insert(0.0) += contrib;
                facet_chunk_ids.push(cid);
            }
        }
    }

    // 3. Optional bounded 2-hop structural graph traversal from page-diverse seeds
    //    (interleaving lexical + stemmed channels so one channel never starves the other).
    let graph_active = options.expansion.hops > 0 || options.expansion.entities;
    let graph_ranks: HashMap<i64, usize> = if graph_active {
        let half_cap = options.expansion.seeds.saturating_mul(3).max(16);
        let prelim_ids: Vec<i64> = lex_hits
            .iter()
            .take(half_cap)
            .chain(stem_hits.iter().take(half_cap))
            .map(|&(cid, _)| cid)
            .collect();
        let seed_ids =
            select_page_diverse_seeds(&connection, &prelim_ids, options.expansion.seeds)?;
        expand_graph_neighbors(
            &connection,
            &seed_ids,
            &scope,
            effective_version,
            options.expansion,
            context,
        )?
    } else {
        HashMap::new()
    };

    // Collect all candidate chunk IDs across enabled channels.
    let mut lex_rank_map: HashMap<i64, (usize, f64)> = HashMap::with_capacity(lex_hits.len());
    for (idx, &(cid, bm25)) in lex_hits.iter().enumerate() {
        lex_rank_map.insert(cid, (idx + 1, (-bm25).max(0.0)));
    }
    let mut stem_rank_map: HashMap<i64, (usize, f64)> = HashMap::with_capacity(stem_hits.len());
    for (idx, &(cid, bm25)) in stem_hits.iter().enumerate() {
        stem_rank_map.insert(cid, (idx + 1, (-bm25).max(0.0)));
    }

    // 3b. Optional `--temporal-intent` date-window candidate channel so
    //     explicit `on <date>` and `between <d1> and <d2>` queries always
    //     surface chunks from the exact requested calendar day(s) even when
    //     the date format in the query ("Nov 18, 2029") differs from ISO headers.
    let date_channel_ids: Vec<i64> = if has_dated_pages {
        match temporal_intent.as_ref() {
            Some(TemporalIntent::OnDate {
                day_start_us,
                day_end_us,
                ..
            }) => query_chunks_in_date_range(
                &connection,
                &scope,
                effective_version,
                query.tag,
                *day_start_us,
                *day_end_us,
                32,
            )?,
            Some(TemporalIntent::Between {
                start_us, end_us, ..
            }) => query_chunks_in_date_range(
                &connection,
                &scope,
                effective_version,
                query.tag,
                *start_us,
                *end_us,
                32,
            )?,
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };

    let mut all_ids: Vec<i64> = Vec::new();
    let mut seen_all = BTreeSet::new();
    for cid in lex_hits
        .iter()
        .map(|&(id, _)| id)
        .chain(stem_hits.iter().map(|&(id, _)| id))
        .chain(facet_chunk_ids)
        .chain(date_channel_ids.iter().copied())
        .chain(graph_ranks.keys().copied())
    {
        if seen_all.insert(cid) {
            all_ids.push(cid);
        }
    }

    let evaluated_candidates = all_ids.len();
    if all_ids.is_empty() {
        // For bare `before <date>`, allow a single bounded retry inclusive of
        // the anchor day itself (never leaking sessions strictly after `<date>`).
        if let Some(anchor_end_us) = strict_before_anchor_fallback {
            let mut retry_opts = options.clone();
            retry_opts.temporal_intent = false;
            retry_opts.auto_as_of = false;
            retry_opts.version.as_of = Some(anchor_end_us);
            return search_passages_inner(
                listing,
                settings,
                query,
                name,
                limit,
                &retry_opts,
                context,
                notices,
            );
        }
        // Legacy Commit 3 `--auto-as-of` behavior (when `--temporal-intent` is off).
        if inferred_as_of_legacy {
            let mut retry_opts = options.clone();
            retry_opts.auto_as_of = false;
            return search_passages_inner(
                listing,
                settings,
                query,
                name,
                limit,
                &retry_opts,
                context,
                notices,
            );
        }
        return Ok(EvidenceReport {
            hits: Vec::new(),
            candidates: 0,
            mode_used,
        });
    }

    let chunk_rows = load_chunks_by_ids(&connection, &all_ids)?;

    // Compute corpus IDF weights for query terms when Commit 4 `--focused` or
    // `--support-aware` is active (reuses existing FTS5 index, ~1ms).
    let conv_query_terms: Vec<String> =
        if options.conversation || options.focused || options.support_aware {
            extract_conversation_query_terms(query.text)
        } else {
            Vec::new()
        };
    let (weighted_conv_terms, specific_attr_terms, total_corpus_pages) =
        if (options.focused || options.support_aware) && !conv_query_terms.is_empty() {
            let summary = compute_term_document_frequencies(&connection, &conv_query_terms)?;
            (
                summary.weighted_terms,
                summary.specific_attrs,
                summary.total_pages,
            )
        } else {
            (Vec::new(), Vec::new(), 0_usize)
        };

    // Temporal recency rank is applied when an explicit/inferred cutoff is active,
    // or gently as a lexical-only tie-breaker for current-state adaptive queries.
    let current_state_recency = options.order == ResultOrder::Adaptive
        && temporal_intent.is_none()
        && !has_explicit_time
        && is_current_state_query(query.text);
    let temporal_active = !effective_version.time.is_empty()
        || effective_version.as_of.is_some()
        || effective_version.changed_since.is_some()
        || current_state_recency;
    let mut temp_rank_map: HashMap<i64, usize> = HashMap::new();
    let has_temporal = if temporal_active {
        let mut dated: Vec<(i64, i64)> = chunk_rows
            .values()
            .filter_map(|row| {
                row.event_us
                    .or(row.page_event_us)
                    .map(|ts| (row.chunk_id, ts))
            })
            .collect();
        dated.sort_by(|l, r| r.1.cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
        for (idx, &(cid, _)) in dated.iter().enumerate() {
            temp_rank_map.insert(cid, idx + 1);
        }
        !dated.is_empty()
    } else {
        false
    };

    let max_lex_bm25 = lex_rank_map
        .values()
        .map(|&(_, bm25)| bm25)
        .fold(0.0_f64, f64::max);
    let max_stem_bm25 = stem_rank_map
        .values()
        .map(|&(_, bm25)| bm25)
        .fold(0.0_f64, f64::max);

    // Compute theoretical maximum RRF for enabled channels so normalized scores lie in [0, 1].
    let mut max_rrf = (WEIGHT_LEXICAL + WEIGHT_BM25_REL) / (RRF_K + 1.0);
    if use_porter {
        max_rrf += WEIGHT_STEM / (RRF_K + 1.0);
    }
    if graph_active {
        max_rrf += WEIGHT_GRAPH / (RRF_K + 1.0);
    }
    if has_temporal {
        max_rrf += WEIGHT_TEMPORAL / (RRF_K + 1.0);
    }
    if !strict_hit_ids.is_empty() {
        max_rrf += 0.35 / (RRF_K + 1.0);
    }
    if facet_exprs.len() >= 2 {
        let fc = f64::from(u32::try_from(facet_exprs.len()).unwrap_or(2));
        max_rrf += (0.35 * fc) / (RRF_K + 1.0);
    }
    if matches!(
        temporal_intent,
        Some(
            TemporalIntent::OnDate { .. }
                | TemporalIntent::After { .. }
                | TemporalIntent::Between { .. }
                | TemporalIntent::RelativeWindow { .. }
        )
    ) {
        max_rrf += 0.90 / (RRF_K + 1.0);
    }

    // Score every candidate chunk via BM25-aware RRF (+ optional temporal-intent
    // date boost and support-aware attribute precision adjustment).
    let mut page_has_specific_support: HashMap<i64, bool> = HashMap::new();
    let mut scored_chunks: Vec<(f64, f64, &ChunkRow)> = Vec::with_capacity(chunk_rows.len());
    for row in chunk_rows.values() {
        let mut rrf = 0.0;
        let mut raw_bm25 = 0.0;
        let mut best_rel = 0.0_f64;
        let has_lex_or_stem =
            lex_rank_map.contains_key(&row.chunk_id) || stem_rank_map.contains_key(&row.chunk_id);
        if let Some(&(rank, bm25)) = lex_rank_map.get(&row.chunk_id) {
            rrf += WEIGHT_LEXICAL / (RRF_K + f64::from(u32::try_from(rank).unwrap_or(u32::MAX)));
            raw_bm25 = bm25;
            if max_lex_bm25 > 0.0 {
                best_rel = best_rel.max(bm25 / max_lex_bm25);
            }
        }
        if let Some(&(rank, bm25)) = stem_rank_map.get(&row.chunk_id) {
            rrf += WEIGHT_STEM / (RRF_K + f64::from(u32::try_from(rank).unwrap_or(u32::MAX)));
            if bm25 > raw_bm25 {
                raw_bm25 = bm25;
            }
            if max_stem_bm25 > 0.0 {
                best_rel = best_rel.max(bm25 / max_stem_bm25);
            }
        }
        if best_rel > 0.0 {
            rrf += (WEIGHT_BM25_REL * best_rel) / (RRF_K + 1.0);
        }
        if strict_hit_ids.contains(&row.chunk_id) {
            rrf += 0.35 / (RRF_K + 1.0);
        }
        if let Some(&f_bonus) = facet_rrf_bonus.get(&row.chunk_id) {
            rrf += f_bonus;
        }
        if let Some(&rank) = graph_ranks.get(&row.chunk_id) {
            rrf += WEIGHT_GRAPH / (RRF_K + f64::from(u32::try_from(rank).unwrap_or(u32::MAX)));
        }
        if let Some(&rank) = temp_rank_map.get(&row.chunk_id)
            && (!current_state_recency || has_lex_or_stem)
        {
            let tw = if current_state_recency {
                0.15
            } else {
                WEIGHT_TEMPORAL
            };
            rrf += tw / (RRF_K + f64::from(u32::try_from(rank).unwrap_or(u32::MAX)));
        }
        // Apply `--temporal-intent` window boosts (same-day `on <date>`, `after`,
        // `between`, or relative lookback from `--reference-date`).
        if let (Some(intent), Some(ts)) = (
            temporal_intent.as_ref(),
            row.event_us.or(row.page_event_us).or(row.created_us),
        ) {
            const DAY_US: i64 = 86_400 * 1_000_000;
            match intent {
                TemporalIntent::OnDate {
                    day_start_us,
                    day_end_us,
                    ..
                } => {
                    if ts >= *day_start_us && ts <= *day_end_us {
                        let boost = if has_lex_or_stem { 0.90 } else { 0.60 };
                        rrf += boost / (RRF_K + 1.0);
                    } else if ts >= day_start_us.saturating_sub(DAY_US)
                        && ts <= day_end_us.saturating_add(DAY_US)
                    {
                        rrf += 0.20 / (RRF_K + 1.0);
                    }
                }
                TemporalIntent::After { start_us, .. } => {
                    if ts >= *start_us {
                        rrf += 0.35 / (RRF_K + 1.0);
                    }
                }
                TemporalIntent::Between {
                    start_us, end_us, ..
                } => {
                    if ts >= *start_us && ts <= *end_us {
                        let boost = if has_lex_or_stem { 0.55 } else { 0.35 };
                        rrf += boost / (RRF_K + 1.0);
                    }
                }
                TemporalIntent::RelativeWindow {
                    start_us, end_us, ..
                } => {
                    if ts >= *start_us && ts <= *end_us && has_lex_or_stem {
                        rrf += 0.40 / (RRF_K + 1.0);
                    }
                }
                TemporalIntent::StateAsOf { .. } | TemporalIntent::Before { .. } => {}
            }
        }

        // Apply `--support-aware` precision control: when specific (non-ubiquitous)
        // attribute/relation terms exist, gently downweight identity-only or
        // graph-only chunks that do not mention any requested attribute term.
        if options.support_aware && !specific_attr_terms.is_empty() {
            let chunk_lower = row.text.to_ascii_lowercase();
            let title_lower = row.title.to_ascii_lowercase();
            let supported = specific_attr_terms.iter().any(|t| {
                contains_term_boundary(&chunk_lower, t.as_str())
                    || contains_term_boundary(&title_lower, t.as_str())
            });
            if supported {
                page_has_specific_support.insert(row.page_id, true);
            } else if !matches!(temporal_intent, Some(TemporalIntent::OnDate { .. })) {
                rrf *= 0.62;
            }
        }

        let normalized = if max_rrf > 0.0 {
            (rrf / max_rrf).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if let Some(floor) = options.min_score
            && normalized < floor
        {
            continue;
        }
        let score = if raw_bm25 > 0.0 {
            raw_bm25
        } else {
            rrf * 100.0
        };
        scored_chunks.push((normalized, score, row));
    }

    // Deterministic tie-breaking by normalized score desc, raw score desc, path asc, ordinal asc.
    scored_chunks.sort_by(|left, right| {
        right
            .0
            .total_cmp(&left.0)
            .then_with(|| right.1.total_cmp(&left.1))
            .then_with(|| left.2.path.cmp(&right.2.path))
            .then_with(|| left.2.ordinal.cmp(&right.2.ordinal))
    });

    // Group winning chunks by source page, preserving page rank order and
    // allowing adaptive mega-session anchor coverage in Commit 4 `--focused` mode.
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

    if facet_exprs.len() >= 2 {
        // Collect all eligible pages before running submodular facet-coverage selection.
        for entry in scored_chunks {
            let page_id = entry.2.page_id;
            if let Some(&mask) = chunk_facet_mask.get(&entry.2.chunk_id) {
                *page_facet_masks.entry(page_id).or_insert(0) |= mask;
            }
            let bucket = page_buckets.entry(page_id).or_default();
            if bucket.len() < bucket_collect_cap.max(4) {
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
            let mut best_val = f64::NEG_INFINITY;
            let mut best_raw = f64::NEG_INFINITY;
            let mut best_path = "";
            for (pos, &pid) in remaining_pages.iter().enumerate() {
                let first = page_buckets[&pid][0];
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
                if better {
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

    // In `--support-aware` mode, when a large multi-session wiki (>= 8 pages)
    // yields ZERO pages supporting any requested specific attribute term and
    // the query is not an `OnDate` check, tighten delivery to concise top hits
    // so unstated-attribute queries (e.g. missing middle name / weight) avoid
    // flooding the reader with 18 unrelated sessions of identity-only noise.
    let zero_attribute_support = options.support_aware
        && total_corpus_pages >= 8
        && !specific_attr_terms.is_empty()
        && page_has_specific_support.is_empty()
        && !matches!(temporal_intent, Some(TemporalIntent::OnDate { .. }));
    if zero_attribute_support && page_order.len() > 5 {
        page_order.truncate(5);
    }

    let base_turn_budget = options.turn_budget.map_or(4000, NonZeroUsize::get);
    let num_pages = page_order.len().max(1);
    let adaptive_anchor_cap = if options.conversation && options.focused {
        (64 / num_pages).clamp(4, 24).max(max_passages)
    } else if options.conversation {
        max_passages.max(4)
    } else {
        max_passages
    };
    let page_budgets = allocate_page_budgets(
        num_pages,
        base_turn_budget,
        options.context_budget.map(NonZeroUsize::get),
        zero_attribute_support,
    );
    let prefer_operands = options.focused && is_operand_query(query.text);
    let prefer_assistant = options.focused && is_assistant_recall_query(query.text);
    let outline_active = options.outline && is_outline_query(query.text);

    let mut hits = Vec::with_capacity(page_order.len());
    for (page_rank, page_id) in page_order.into_iter().enumerate() {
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
        let page_event_date = first_row.page_event_us.map(format_date_utc);
        let meta = PageMeta {
            title: first_row.title.clone(),
            event_date: page_event_date.clone(),
            event_at: first_row.page_event_us,
            created_at: first_row.created_us,
            updated_at: first_row.updated_us,
        };
        let this_turn_budget = page_budgets
            .get(page_rank)
            .copied()
            .unwrap_or(base_turn_budget);

        // Never read live disk when querying an immutable `--snapshot` (preserves
        // strict snapshot immutability and byte-offset alignment).
        let mut passages = if options.conversation && options.snapshot.is_none() {
            let mut matched_spans: Vec<(u64, u64)> = bucket
                .iter()
                .map(|(_, _, r)| (r.byte_start, r.byte_end))
                .collect();
            let mut scored_spans: Vec<(u64, u64, f64)> = bucket
                .iter()
                .map(|&(norm, _, r)| (r.byte_start, r.byte_end, norm))
                .collect();
            let disk_path = listing.root().join(&first_row.path);
            let file_len = std::fs::metadata(&disk_path).map_or(0, |m| m.len());
            // For huge files (> 2 MB, e.g. BEAM-10M), sample chronological outline
            // anchors via SQLite chunks instead of full-file outline turn scans.
            let outline_buckets = if outline_active {
                if file_len > 2_000_000 {
                    let sampled = sample_page_outline_spans(&connection, page_id, 8)?;
                    for (s, e) in sampled {
                        matched_spans.push((s, e));
                        scored_spans.push((s, e, 0.35));
                    }
                    0
                } else if num_pages <= 6 {
                    10
                } else {
                    4
                }
            } else {
                0
            };
            let conv_opts = ConversationOptions {
                weighted_terms: &weighted_conv_terms,
                scored_spans: &scored_spans,
                focused: options.focused,
                prefer_operands,
                prefer_assistant,
                outline_buckets,
            };
            std::fs::read(&disk_path)
                .ok()
                .map(|raw| {
                    build_conversation_passages_with_options(
                        &raw,
                        &conv_query_terms,
                        &matched_spans,
                        page_event_date.as_deref(),
                        first_row.page_event_us,
                        this_turn_budget,
                        &conv_opts,
                    )
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        if passages.is_empty() {
            let mut covered_ordinals: BTreeSet<i64> = BTreeSet::new();
            for (_, _, row) in bucket.into_iter().take(max_passages) {
                if covered_ordinals.contains(&row.ordinal) {
                    continue;
                }
                if options.neighbors == 0 {
                    covered_ordinals.insert(row.ordinal);
                    passages.push(chunk_to_passage(row));
                } else {
                    let radius = i64::try_from(options.neighbors).unwrap_or(i64::MAX);
                    let lo = row.ordinal.saturating_sub(radius);
                    let hi = row.ordinal.saturating_add(radius);
                    let neighbors = load_chunk_neighbors(&connection, row.page_id, lo, hi)?;
                    if neighbors.is_empty() {
                        covered_ordinals.insert(row.ordinal);
                        passages.push(chunk_to_passage(row));
                    } else {
                        for n in &neighbors {
                            covered_ordinals.insert(n.ordinal);
                        }
                        passages.push(merge_neighbor_chunks(&neighbors, row));
                    }
                }
            }
        }

        if options.resolve_dates {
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

    let apply_chrono = if options.defer_sort {
        false
    } else {
        match options.order {
            ResultOrder::Relevance => false,
            ResultOrder::Chronological => true,
            ResultOrder::Adaptive => {
                should_order_chronologically(query.text, temporal_intent.as_ref())
            }
        }
    };
    if apply_chrono {
        sort_hits_chronologically(&mut hits);
    }

    Ok(EvidenceReport {
        hits,
        candidates: evaluated_candidates,
        mode_used,
    })
}

/// Stably sorts delivered evidence hits ascending by event timestamp
/// (`earliest -> latest`, falling back to passage heading date then `created_at`,
/// with undated hits last).
pub fn sort_hits_chronologically(hits: &mut [EvidenceHit]) {
    hits.sort_by(|left, right| {
        let l_ts = left
            .meta
            .event_at
            .or_else(|| left.passages.first().and_then(|p| p.event_at))
            .or(left.meta.created_at);
        let r_ts = right
            .meta
            .event_at
            .or_else(|| right.passages.first().and_then(|p| p.event_at))
            .or(right.meta.created_at);
        match (l_ts, r_ts) {
            (Some(a), Some(b)) => a.cmp(&b).then_with(|| left.path.cmp(&right.path)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => left.path.cmp(&right.path),
        }
    });
}

/// Runs a scope-, temporal-, and revision-filtered FTS5 query against
/// `table_name` (`notes_chunks_fts` or `notes_porter_fts`).
fn query_fts_chunks(
    connection: &Connection,
    table_name: &str,
    expression: &str,
    scope: &RelativePath,
    version: VersionFilter,
    limit: i64,
) -> Result<Vec<(i64, f64)>, SearchError> {
    let mut sql = format!(
        "SELECT c.id, bm25({table_name}, {CHUNK_BM25_WEIGHTS}) \
         FROM {table_name} \
         JOIN chunks c ON c.id = {table_name}.rowid \
         JOIN pages p ON p.id = c.page_id \
         WHERE {table_name} MATCH ?"
    );
    let mut params = vec![Value::Text(expression.to_owned())];
    append_eligibility_filters(&mut sql, &mut params, scope, version);
    sql.push_str(&format!(
        " ORDER BY bm25({table_name}, {CHUNK_BM25_WEIGHTS}), p.path, c.ordinal LIMIT ?"
    ));
    params.push(Value::Integer(limit));

    let rows = (|| {
        let mut stmt = connection.prepare(&sql)?;
        let mapped = stmt.query_map(params_from_iter(params), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
        })?;
        mapped.collect::<Result<Vec<_>, _>>()
    })();

    rows.map_err(|error| match &error {
        rusqlite::Error::SqliteFailure(failure, message)
            if failure.extended_code == SQLITE_ERROR =>
        {
            SearchError::InvalidQuery {
                expression: expression.to_owned(),
                message: message.clone().unwrap_or_else(|| failure.to_string()),
            }
        }
        _ => SearchError::Index(error),
    })
}

/// Appends scope, temporal, and `--current-only` / `--as-of` predicates onto a
/// query joining `chunks c` and `pages p`.
fn append_eligibility_filters(
    sql: &mut String,
    params: &mut Vec<Value>,
    scope: &RelativePath,
    version: VersionFilter,
) {
    if !scope.is_root() {
        let folder = unicode::nfc(scope.as_str()).into_owned();
        let prefix = format!("{}/", text::rstrip_chars(&folder, "/"));
        sql.push_str(" AND (p.folder = ? OR substr(p.folder, 1, ?) = ?)");
        let len = i64::try_from(text::len(&prefix)).expect("folder length fits i64");
        params.extend([
            Value::Text(folder),
            Value::Integer(len),
            Value::Text(prefix),
        ]);
    }
    if let Some(after) = version.time.after {
        sql.push_str(" AND COALESCE(c.event_us, p.event_us, p.created_us) >= ?");
        params.push(Value::Integer(after));
    }
    if let Some(before) = version.time.before {
        sql.push_str(" AND COALESCE(c.event_us, p.event_us, p.created_us) < ?");
        params.push(Value::Integer(before));
    }
    if let Some(as_of) = version.as_of {
        sql.push_str(" AND COALESCE(p.event_us, p.created_us, 0) <= ?");
        params.push(Value::Integer(as_of));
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

/// Performs bounded multi-hop graph traversal (`wikilink`, `supersedes`,
/// `previous`, `next`, plus optional on-demand entity co-mentions) strictly
/// within the active scope and temporal snapshot.
///
/// Returns `chunk_id -> 1-based graph rank`.
fn expand_graph_neighbors(
    connection: &Connection,
    seeds: &[i64],
    scope: &RelativePath,
    version: VersionFilter,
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

    let mut scores: HashMap<i64, f64> = HashMap::new();
    let mut visited: BTreeSet<i64> = seeds.iter().copied().collect();
    let mut frontier: Vec<(i64, f64)> = seeds.iter().map(|&id| (id, 1.0)).collect();

    for hop in 0..effective_hops {
        let decay = if hop == 0 { 1.0 } else { DEFAULT_GRAPH_DECAY };
        let mut next_frontier: Vec<(i64, f64)> = Vec::new();
        for (src, src_weight) in &frontier {
            context.check_interrupt()?;
            if visited.len() >= options.max_nodes {
                break;
            }
            let neighbors = fetch_eligible_neighbors(
                connection,
                *src,
                scope,
                version,
                options.entities,
                max_entity_df,
                options.fanout,
            )?;
            for (dst, edge_weight) in neighbors {
                let contribution = src_weight * edge_weight * decay;
                *scores.entry(dst).or_insert(0.0) += contribution;
                if visited.len() < options.max_nodes && visited.insert(dst) {
                    next_frontier.push((dst, contribution));
                }
            }
        }
        next_frontier.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
        next_frontier.truncate(options.seeds);
        frontier = next_frontier;
        if frontier.is_empty() {
            break;
        }
    }

    // Rank discovered non-seed (and reinforced) chunks deterministically.
    let mut ranked: Vec<(i64, f64)> = scores.into_iter().collect();
    ranked.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
    ranked.truncate(12);
    Ok(ranked
        .into_iter()
        .enumerate()
        .map(|(idx, (cid, _))| (cid, idx + 1))
        .collect())
}

/// Fetches up to `fanout` eligible neighbor chunks of `src_chunk` across
/// structural `edges` and (optionally) rare shared entity `mentions`.
fn fetch_eligible_neighbors(
    connection: &Connection,
    src_chunk: i64,
    scope: &RelativePath,
    version: VersionFilter,
    include_entities: bool,
    max_entity_df: i64,
    fanout: usize,
) -> Result<Vec<(i64, f64)>, SearchError> {
    let mut acc: HashMap<i64, f64> = HashMap::new();
    let fanout_i64 = i64::try_from(fanout).unwrap_or(8);

    // 1. Explicit edges (outgoing & incoming).
    let mut edge_sql = String::from(
        "SELECT c.id, e.weight \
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
    append_eligibility_filters(&mut edge_sql, &mut edge_params, scope, version);
    edge_sql.push_str(" ORDER BY e.weight DESC, c.id ASC LIMIT ?");
    edge_params.push(Value::Integer(fanout_i64));

    {
        let mut stmt = connection.prepare(&edge_sql)?;
        let rows = stmt.query_map(params_from_iter(edge_params), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
        })?;
        for item in rows {
            let (dst, weight) = item?;
            *acc.entry(dst).or_insert(0.0) += weight;
        }
    }

    // 2. On-demand entity co-mention neighbors (inverted index; zero quadratic cliques).
    if include_entities {
        let mut ent_sql = String::from(
            "SELECT c.id, COUNT(DISTINCT m2.entity_id) AS shared \
             FROM mentions m1 \
             JOIN mentions m2 ON m2.entity_id = m1.entity_id AND m2.chunk_id != m1.chunk_id \
             JOIN chunks c ON c.id = m2.chunk_id \
             JOIN pages p ON p.id = c.page_id \
             WHERE m1.chunk_id = ? \
               AND (SELECT COUNT(DISTINCT c3.page_id) FROM mentions m3 JOIN chunks c3 ON c3.id = m3.chunk_id WHERE m3.entity_id = m1.entity_id) <= ?",
        );
        let mut ent_params = vec![Value::Integer(src_chunk), Value::Integer(max_entity_df)];
        append_eligibility_filters(&mut ent_sql, &mut ent_params, scope, version);
        ent_sql.push_str(" GROUP BY c.id ORDER BY shared DESC, c.id ASC LIMIT ?");
        ent_params.push(Value::Integer(fanout_i64));

        let mut stmt = connection.prepare(&ent_sql)?;
        let rows = stmt.query_map(params_from_iter(ent_params), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        for item in rows {
            let (dst, shared) = item?;
            let shared_f = f64::from(u32::try_from(shared).unwrap_or(1));
            *acc.entry(dst).or_insert(0.0) += (0.5 * shared_f).min(1.5);
        }
    }

    let mut out: Vec<(i64, f64)> = acc.into_iter().collect();
    out.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
    out.truncate(fanout);
    Ok(out)
}

/// Loads full [`ChunkRow`] records for `ids` in one query.
fn load_chunks_by_ids(
    connection: &Connection,
    ids: &[i64],
) -> Result<HashMap<i64, ChunkRow>, SearchError> {
    let placeholders = std::iter::repeat_n("?", ids.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT c.id, c.page_id, c.ordinal, p.path, p.title, \
                c.byte_start, c.byte_end, c.line_start, c.line_end, \
                c.heading, c.heading_line, c.event_us, p.event_us, \
                p.created_us, p.updated_us, c.text \
         FROM chunks c \
         JOIN pages p ON p.id = c.page_id \
         WHERE c.id IN ({placeholders})"
    );
    let params: Vec<Value> = ids.iter().copied().map(Value::Integer).collect();
    let mut stmt = connection.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), map_chunk_row)?;
    let mut out = HashMap::with_capacity(ids.len());
    for item in rows {
        let row = item?;
        out.insert(row.chunk_id, row);
    }
    Ok(out)
}

/// Loads adjacent chunks `[lo..=hi]` on the same page in ordinal order.
fn load_chunk_neighbors(
    connection: &Connection,
    page_id: i64,
    lo: i64,
    hi: i64,
) -> Result<Vec<ChunkRow>, SearchError> {
    let mut stmt = connection.prepare(
        "SELECT c.id, c.page_id, c.ordinal, p.path, p.title, \
                c.byte_start, c.byte_end, c.line_start, c.line_end, \
                c.heading, c.heading_line, c.event_us, p.event_us, \
                p.created_us, p.updated_us, c.text \
         FROM chunks c \
         JOIN pages p ON p.id = c.page_id \
         WHERE c.page_id = ?1 AND c.ordinal BETWEEN ?2 AND ?3 \
         ORDER BY c.ordinal ASC",
    )?;
    let rows = stmt.query_map((page_id, lo, hi), map_chunk_row)?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(SearchError::from)
}

/// Maps one SQLite row into [`ChunkRow`].
fn map_chunk_row(row: &rusqlite::Row<'_>) -> Result<ChunkRow, rusqlite::Error> {
    let byte_start: i64 = row.get(5)?;
    let byte_end: i64 = row.get(6)?;
    let line_start: i64 = row.get(7)?;
    let line_end: i64 = row.get(8)?;
    let heading_line: Option<i64> = row.get(10)?;
    Ok(ChunkRow {
        chunk_id: row.get(0)?,
        page_id: row.get(1)?,
        ordinal: row.get(2)?,
        path: row.get(3)?,
        title: row.get(4)?,
        byte_start: u64::try_from(byte_start).unwrap_or(0),
        byte_end: u64::try_from(byte_end).unwrap_or(0),
        line_start: usize::try_from(line_start).unwrap_or(1),
        line_end: usize::try_from(line_end).unwrap_or(1),
        heading: row.get(9)?,
        heading_line: heading_line.and_then(|v| usize::try_from(v).ok()),
        event_us: row.get(11)?,
        page_event_us: row.get(12)?,
        created_us: row.get(13)?,
        updated_us: row.get(14)?,
        text: row.get(15)?,
    })
}

/// Converts a single [`ChunkRow`] into a [`Passage`].
fn chunk_to_passage(row: &ChunkRow) -> Passage {
    let event_at = row.event_us.or(row.page_event_us);
    Passage {
        span: SourceSpan {
            byte_start: row.byte_start,
            byte_end: row.byte_end,
            line_start: row.line_start,
            line_end: row.line_end,
        },
        heading: (!row.heading.is_empty()).then(|| row.heading.clone()),
        heading_line: row.heading_line,
        event_date: event_at.map(format_date_utc),
        event_at,
        text: row.text.clone(),
        match_field: None,
        role: None,
        resolved_dates: Vec::new(),
    }
}

/// Merges contiguous neighbor chunks into one combined [`Passage`], preserving
/// the anchor chunk's heading and event date.
fn merge_neighbor_chunks(neighbors: &[ChunkRow], anchor: &ChunkRow) -> Passage {
    let first = &neighbors[0];
    let last = &neighbors[neighbors.len() - 1];
    let merged_text = neighbors
        .iter()
        .map(|n| n.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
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
        event_date: event_at.map(format_date_utc),
        event_at,
        text: merged_text,
        match_field: None,
        role: None,
        resolved_dates: Vec::new(),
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
    let placeholders = std::iter::repeat_n("?", unique.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!("SELECT id, page_id FROM chunks WHERE id IN ({placeholders})");
    let params: Vec<Value> = unique.iter().map(|&id| Value::Integer(id)).collect();
    let mut chunk_to_page: HashMap<i64, i64> = HashMap::with_capacity(unique.len());
    {
        let mut stmt = connection.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (cid, pid) = row?;
            chunk_to_page.insert(cid, pid);
        }
    }

    let mut chosen = Vec::with_capacity(max_seeds);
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
fn extract_query_facets(query_text: &str, tag: Option<&str>) -> Vec<String> {
    const FRAMING_ONLY: &[&str] = &[
        "happened",
        "occurred",
        "first",
        "earlier",
        "later",
        "came",
        "event",
        "events",
        "came",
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
        "first",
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
        let mut expr = quoted.join(" OR ");
        if let Some(t) = tag
            && !text::strip(t).is_empty()
        {
            expr = format!(
                "({expr}) AND tags:\"{}\"",
                text::strip(t).replace('"', "\"\"")
            );
        }
        facets.push(expr);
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
    let connection =
        retrieval_index::open_and_refresh(root, &files, false, false, context, notices)?;

    let version = VersionFilter {
        time,
        ..VersionFilter::default()
    };
    let mut sql = String::from(
        "SELECT e.id, e.kind, e.normalized, e.display, COUNT(*) AS cnt \
         FROM entities e \
         JOIN mentions m ON m.entity_id = e.id \
         JOIN chunks c ON c.id = m.chunk_id \
         JOIN pages p ON p.id = c.page_id \
         WHERE 1 = 1",
    );
    let mut params: Vec<Value> = Vec::new();
    if let Some(target) = entity_filter {
        let norm = normalize_entity_name(target);
        sql.push_str(" AND (e.normalized = ? OR e.normalized LIKE ?)");
        params.push(Value::Text(norm.clone()));
        params.push(Value::Text(format!("%{norm}%")));
    }
    append_eligibility_filters(&mut sql, &mut params, &scope, version);
    sql.push_str(" GROUP BY e.id ORDER BY cnt DESC, e.normalized ASC LIMIT ?");
    params.push(Value::Integer(i64::try_from(limit.max(1)).unwrap_or(40)));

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
                    event_date: ev.map(format_date_utc),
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
    let connection =
        retrieval_index::open_and_refresh(root, &files, false, false, context, notices)?;

    let version = VersionFilter {
        time,
        ..VersionFilter::default()
    };
    let mut sql = String::from(
        "SELECT c.page_id, c.text \
         FROM chunks c \
         JOIN pages p ON p.id = c.page_id \
         WHERE 1 = 1",
    );
    let mut params = Vec::new();
    append_eligibility_filters(&mut sql, &mut params, &scope, version);

    let mut stmt = connection.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;

    let mut total_pages_set: BTreeSet<i64> = BTreeSet::new();
    let mut term_occ: HashMap<String, usize> = HashMap::new();
    let mut term_pages: HashMap<String, BTreeSet<i64>> = HashMap::new();

    while let Some(row) = rows.next()? {
        context.check_interrupt()?;
        let page_id: i64 = row.get(0)?;
        let chunk_text: String = row.get(1)?;
        total_pages_set.insert(page_id);
        for term in extract_topic_terms(&chunk_text) {
            *term_occ.entry(term.clone()).or_insert(0) += 1;
            term_pages.entry(term).or_default().insert(page_id);
        }
    }

    let total_pages = total_pages_set.len();
    if total_pages == 0 {
        return Ok(Vec::new());
    }
    let total_f = f64::from(u32::try_from(total_pages).unwrap_or(u32::MAX));

    let mut topics: Vec<TopicSummary> = Vec::with_capacity(term_occ.len());
    for (term, occ) in term_occ {
        let df = term_pages.get(&term).map_or(0, BTreeSet::len);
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
    scope: &RelativePath,
    version: VersionFilter,
    tag: Option<&str>,
    start_us: i64,
    end_us: i64,
    limit: i64,
) -> Result<Vec<i64>, SearchError> {
    let tag_clean = tag.map(text::strip).filter(|t| !t.is_empty());
    let mut sql = if tag_clean.is_some() {
        String::from(
            "SELECT c.id \
             FROM chunks c \
             JOIN pages p ON p.id = c.page_id \
             JOIN notes_chunks_fts ON notes_chunks_fts.rowid = c.id \
             WHERE COALESCE(c.event_us, p.event_us, p.created_us) BETWEEN ? AND ? \
               AND notes_chunks_fts MATCH ?",
        )
    } else {
        String::from(
            "SELECT c.id \
             FROM chunks c \
             JOIN pages p ON p.id = c.page_id \
             WHERE COALESCE(c.event_us, p.event_us, p.created_us) BETWEEN ? AND ?",
        )
    };
    let mut params = vec![Value::Integer(start_us), Value::Integer(end_us)];
    if let Some(t) = tag_clean {
        params.push(Value::Text(format!("tags:\"{}\"", t.replace('"', "\"\""))));
    }
    append_eligibility_filters(&mut sql, &mut params, scope, version);
    sql.push_str(" ORDER BY COALESCE(c.event_us, p.event_us, p.created_us) ASC, p.path ASC, c.ordinal ASC LIMIT ?");
    params.push(Value::Integer(limit));
    let mut stmt = connection.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| r.get::<_, i64>(0))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(SearchError::from)
}

/// Samples up to `buckets` evenly spaced chunk byte spans from `page_id` via
/// SQLite `chunks` (used by `--outline` on huge >2MB files like BEAM-10M so
/// search latency stays fast without scanning all turns on disk).
fn sample_page_outline_spans(
    connection: &Connection,
    page_id: i64,
    buckets: usize,
) -> Result<Vec<(u64, u64)>, SearchError> {
    if buckets == 0 {
        return Ok(Vec::new());
    }
    let total: i64 = connection.query_row(
        "SELECT COUNT(*) FROM chunks WHERE page_id = ?1",
        (page_id,),
        |r| r.get(0),
    )?;
    if total <= 0 {
        return Ok(Vec::new());
    }
    let total_usize = usize::try_from(total).unwrap_or(0);
    let step = (total_usize / buckets).max(1);
    let mut stmt = connection.prepare(
        "SELECT byte_start, byte_end FROM chunks \
         WHERE page_id = ?1 AND ordinal = ?2 LIMIT 1",
    )?;
    let mut out = Vec::with_capacity(buckets);
    for b in 0..buckets {
        let ord = i64::try_from((b * step).min(total_usize.saturating_sub(1))).unwrap_or(0);
        if let Ok((s, e)) = stmt.query_row((page_id, ord), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        }) {
            out.push((u64::try_from(s).unwrap_or(0), u64::try_from(e).unwrap_or(0)));
        }
    }
    Ok(out)
}

/// Corpus-level term DF summary computed from the existing SQLite FTS5 index.
struct TermIdfSummary {
    weighted_terms: Vec<(String, f64)>,
    specific_attrs: Vec<String>,
    total_pages: usize,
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
    let total_pages_i64: i64 =
        connection.query_row("SELECT COUNT(*) FROM pages", (), |r| r.get(0))?;
    let total_pages = usize::try_from(total_pages_i64.max(1)).unwrap_or(1);
    let total_chunks_i64: i64 =
        connection.query_row("SELECT COUNT(*) FROM chunks", (), |r| r.get(0))?;
    let total_chunks = usize::try_from(total_chunks_i64.max(0)).unwrap_or(0);

    // On tiny-page-count or huge-chunk mega-session wikis (<= 12 pages or
    // > 4000 chunks, e.g. BEAM-100K/10M), page-level DF is uninformative and
    // scanning tens of thousands of FTS5 chunk postings per query term adds
    // unnecessary latency; use fast deterministic heuristic weights instead.
    if total_pages <= 12 || total_chunks > 4000 {
        let mut weighted = Vec::with_capacity(terms.len());
        let mut specific_attrs = Vec::new();
        for term in terms {
            let low = term.to_ascii_lowercase();
            if low.len() < 2 {
                continue;
            }
            let mut w = 1.0_f64;
            if term.len() >= 6 {
                w += 0.5;
            }
            if term
                .chars()
                .any(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
            {
                w += 0.5;
            }
            weighted.push((low.clone(), w));
            let is_pure_digits = low.bytes().all(|b| b.is_ascii_digit());
            if !is_pure_digits && low.len() >= 3 && !NON_ATTRIBUTE_FRAMING.contains(&low.as_str()) {
                specific_attrs.push(low);
            }
        }
        return Ok(TermIdfSummary {
            weighted_terms: weighted,
            specific_attrs,
            total_pages,
        });
    }

    let total_f = f64::from(u32::try_from(total_pages).unwrap_or(u32::MAX));

    let mut stmt = connection.prepare(
        "SELECT COUNT(DISTINCT c.page_id) \
         FROM notes_chunks_fts \
         JOIN chunks c ON c.id = notes_chunks_fts.rowid \
         WHERE notes_chunks_fts MATCH ?1",
    )?;

    let mut weighted = Vec::with_capacity(terms.len());
    let mut specific_attrs = Vec::new();
    for term in terms {
        let low = term.to_ascii_lowercase();
        if low.len() < 2 {
            continue;
        }
        let fts_expr = format!("\"{}\"", low.replace('"', "\"\""));
        let df_i64: i64 = stmt.query_row((&fts_expr,), |r| r.get(0)).unwrap_or(0);
        let df = usize::try_from(df_i64.max(0)).unwrap_or(0);
        let df_ratio = f64::from(u32::try_from(df).unwrap_or(u32::MAX)) / total_f;

        let mut weight = if df_ratio > 0.55 {
            // Ubiquitous terms (e.g. a user's own name in a personal wiki) get a
            // steep downweight so rare attribute/entity terms dominate turn scoring.
            0.30
        } else {
            let df_f = f64::from(u32::try_from(df).unwrap_or(u32::MAX));
            (((total_f + 1.0) / (df_f + 1.0)).ln() + 1.0).clamp(0.5, 4.5)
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
        total_pages,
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

/// Allocates per-page character budgets in relevance-rank order BEFORE any
/// chronological sorting.
///
/// - When `context_budget` is `None`: preserves Commit 3 flat `base_turn_budget`.
/// - When `num_pages <= 5` (mega-session wikis like BEAM-100K): expands each
///   page up to `(context_budget / num_pages).clamp(base_turn_budget, 8000)` so
///   3–5 mega-session pages receive rich within-session coverage!
/// - When `num_pages > 5` (multi-session wikis like LME-S / HaluMem): applies
///   rank-decayed budgets (ranks 1..=5 full, 6..=12 half, 13+ compact) scaled
///   proportionally to `context_budget`.
fn allocate_page_budgets(
    num_pages: usize,
    base_turn_budget: usize,
    context_budget: Option<usize>,
    zero_attribute_support: bool,
) -> Vec<usize> {
    if zero_attribute_support {
        return vec![900_usize.min(base_turn_budget); num_pages];
    }
    let Some(total_budget) = context_budget else {
        return vec![base_turn_budget; num_pages];
    };
    if num_pages == 0 {
        return Vec::new();
    }
    if num_pages <= 5 {
        let per_page = (total_budget / num_pages).clamp(256, 8000);
        return vec![per_page; num_pages];
    }
    if num_pages <= 10 {
        let per_page = (total_budget / num_pages).clamp(256, 4800);
        return vec![per_page; num_pages];
    }
    let r0 = base_turn_budget.min(3600);
    let r1 = (r0.saturating_mul(68) / 100).clamp(256, 2800).min(r0);
    let r2 = (r0.saturating_mul(45) / 100).clamp(256, 2000).min(r1);
    let mut raw = Vec::with_capacity(num_pages);
    for rank in 0..num_pages {
        let b = if rank < 10 {
            r0
        } else if rank < 15 {
            r1
        } else {
            r2
        };
        raw.push(b);
    }
    let sum: usize = raw.iter().sum();
    if sum > total_budget && sum > 0 {
        let floor = (total_budget / num_pages).clamp(256, 1400);
        for b in &mut raw {
            let scaled = (b.saturating_mul(total_budget)) / sum;
            *b = scaled.max(floor);
        }
    }
    raw
}

/// Decides whether `--order adaptive` should present hits chronologically
/// (`earliest -> latest`) or keep relevance-first order.
#[must_use]
pub fn should_order_chronologically(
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
    if RELEVANCE_FIRST_CUES.iter().any(|c| low.contains(c)) {
        return false;
    }
    const CHRONO_CUES: &[&str] = &[
        "when ",
        "how many days",
        "how many weeks",
        "how many months",
        "how many years",
        "how long",
        " ago",
        "order ",
        "in order",
        "earliest",
        "latest",
        "first ",
        "last ",
        "before ",
        "after ",
        "between ",
        "timeline",
        "sequence",
        "chronolog",
        "since ",
        "until ",
        "as of ",
        "currently",
        "current ",
        " now",
        "updated",
        "changed",
        "change ",
        "moved",
        "relocat",
        "previously",
        "used to",
        "originally",
        "switched",
        "instead",
        "contradict",
        "ever ",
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
    CHRONO_CUES.iter().any(|c| low.contains(c))
}

/// Returns whether `query_text` asks about a current/latest state update where
/// a modest recency tie-breaker among lexically-relevant chunks helps surface
/// newer assertions alongside predecessors.
fn is_current_state_query(query_text: &str) -> bool {
    let low = query_text.to_ascii_lowercase();
    const CUES: &[&str] = &[
        "currently",
        "current ",
        " right now",
        " now?",
        "latest",
        "recent relocation",
        "recently moved",
        "updated ",
        "newest",
    ];
    CUES.iter().any(|c| low.contains(c))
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
    CUES.iter().any(|c| low.contains(c))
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
        "when ",
        "total ",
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
    CUES.iter().any(|c| low.contains(c))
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
    CUES.iter().any(|c| low.contains(c))
}

/// Formats a UTC microsecond timestamp as `YYYY-MM-DD` (Howard Hinnant's
/// inverse proleptic Gregorian `civil_from_days`).
fn format_date_utc(micros: i64) -> String {
    let days = micros.div_euclid(86_400 * 1_000_000);
    let (year, month, day) = crate::temporal::civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temporal::parse_bound;

    #[test]
    fn round_trips_utc_microseconds_to_iso_date() {
        for date in ["1970-01-01", "2023-03-17", "2024-02-29", "2026-12-18"] {
            let micros = parse_bound(date).expect("valid date");
            assert_eq!(format_date_utc(micros), date);
        }
    }
}
