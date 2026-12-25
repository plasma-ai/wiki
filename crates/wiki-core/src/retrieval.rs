//! Passage search and maps over the optional retrieval index.

mod graph;
mod maps;
mod terms;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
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

use crate::context::Context;
use crate::evidence::ConversationEvidence;
use crate::evidence::ConversationOptions;
use crate::evidence::EvidenceHit;
use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::build_conversation_passages;
use crate::evidence::choose_sentinels;
use crate::evidence::clip_around;
use crate::evidence::locate_highlighted_spans;
use crate::evidence::match_anchor;
use crate::evidence::parse_atx_heading;
use crate::name;
use crate::notice::Notice;
use crate::read;
use crate::relative::RelativePath;
pub use crate::retrieval::maps::EntityMention;
pub use crate::retrieval::maps::EntitySummary;
pub use crate::retrieval::maps::TopicSummary;
pub use crate::retrieval::maps::map_entities;
pub use crate::retrieval::maps::map_topics;
use crate::retrieval_index;
use crate::retrieval_index::RetrievalBuildStats;
use crate::run::Run;
use crate::search::DEFAULT_LIMIT;
use crate::search::EvidenceReport;
use crate::search::MatchPlan;
use crate::search::Query;
use crate::search::QueryMode;
use crate::search::SearchError;
use crate::search::append_scope_filter;
use crate::search::map_passage_query_error;
use crate::search::passage_plan;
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

/// Finish the caller's `scored(id, page_id, path, ordinal, score)` query.
/// Lower scores come first, whether they are BM25 ranks or negated timestamps.
/// Reserve one passage per page before filling spare slots, then restore
/// the original order for ranking.
const PAGE_CANDIDATES: &str = "), ranked AS (
    SELECT *, row_number() OVER (PARTITION BY page_id ORDER BY score, ordinal) AS position
    FROM scored
), selected AS (
    SELECT * FROM ranked ORDER BY position > 1, score, path, ordinal LIMIT ?
)";

const RANKED_CHUNKS: &str = " SELECT id, score FROM selected ORDER BY score, path, ordinal";

/// A short description can outrank the passage it quotes. Pair selected
/// descriptions with eligible hits on the same page, in rank order.
/// Only hits containing the description get a candidate body ID.
const RANKED_EXCERPTS: &str = "
    SELECT s.id, s.score, body.id
    FROM selected s JOIN chunks c ON c.id = s.id
    LEFT JOIN scored hit ON hit.page_id = CASE WHEN c.match_field = 'desc' THEN c.page_id END
    LEFT JOIN chunks body ON body.id = hit.id
        AND body.match_field IS NULL AND instr(body.text, c.text) > 0
    ORDER BY s.score, s.path, s.ordinal, hit.score, hit.ordinal";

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

/// Resolve the historical cutoff once, including for relaxed and stemmed
/// searches. Only an explicit version cutoff replaces one in the query.
fn effective_version(
    query: &Query<'_>,
    options: &PassageSearchOptions,
) -> (VersionFilter, TemporalQuery) {
    let mut version = options.version;
    if query.raw || !(options.temporal_intent || options.auto_as_of) {
        return (version, TemporalQuery::default());
    }
    let mode = if options.temporal_intent {
        TemporalMode::Intent
    } else {
        TemporalMode::AutoAsOf
    };
    let mut temporal = extract_temporal_intent(query.text, mode, options.reference_date);
    if let Some(intent) = temporal.intent
        && temporal.terms.is_none()
    {
        // A calendar lookup restricts the matching sessions and their neighbors.
        version.time = intent.restrict(version.time);
    } else if version.has_bounds() {
        // Explicit filters take precedence over ranking cues.
        temporal.intent = None;
    }
    version.as_of = version.as_of.or(temporal.as_of);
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

/// Options controlling passage retrieval in [`search_passages`].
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
    /// Locate the first hit's matching text so a byte limit can clip around it.
    pub anchor_first: bool,
}

/// Rebuilds or refreshes the live passage index (including Porter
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

/// Executes passage retrieval with optional Porter
/// stemming, temporal/revision filtering, bounded two-hop graph expansion,
/// neighbor merging, and RRF fusion. Hits are in relevance order. Apply
/// [`order_hits`] after fitting the result to any output budget.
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
    heading_span: Option<SourceSpan>,
    event_us: Option<i64>,
    page_event_us: Option<i64>,
    created_us: Option<i64>,
    updated_us: Option<i64>,
    text: String,
    match_field: Option<String>,
}

/// A match belongs to the chunk text, or solely to its enclosing heading.
enum Highlights {
    Text(Vec<(usize, usize)>),
    Heading(SourceSpan, Range<usize>),
}

/// Original text and the byte spans matched by one tokenizer.
struct MatchedText {
    text: String,
    spans: Vec<(usize, usize)>,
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
    facet_expressions: Vec<String>,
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
        expressions: Vec<String>,
        search: &PassageQuery<'_>,
    ) -> Result<(), SearchError> {
        if expressions.len() < 2 {
            return Ok(());
        }
        let limit = (search.limit / 2).max(40).min(search.limit);
        for (index, expression) in expressions.iter().enumerate() {
            let mut hits = search.fts("notes_chunks_fts", expression, limit)?;
            if search.use_porter {
                let porter = search.fts("notes_porter_fts", expression, limit)?;
                append_distinct(&mut hits, porter);
            }
            for (rank, (id, _)) in hits.into_iter().enumerate() {
                let chunk = self.chunks.entry(id).or_default();
                chunk.facets |= 1 << index;
                chunk.rank_score += rank_score(0.35, rank + 1);
            }
        }
        self.facet_expressions = expressions;
        Ok(())
    }

    /// Highlight only the expressions that contributed this chunk. Each
    /// facet is already a disjunction, as is the fallback for partial hits.
    fn expression<'a>(&self, id: i64, plan: &'a MatchPlan) -> Cow<'a, str> {
        let chunk = &self.chunks[&id];
        let query = if chunk.strict {
            &plan.primary
        } else {
            plan.fallback.as_ref().unwrap_or(&plan.primary)
        };
        if chunk.facets == 0 {
            return Cow::Borrowed(query);
        }
        let mut expressions = Vec::new();
        if chunk.lexical {
            expressions.push(query.as_str());
        }
        for (i, facet) in self.facet_expressions.iter().enumerate() {
            if chunk.facets & (1 << i) != 0 {
                expressions.push(facet);
            }
        }
        Cow::Owned(expressions.join(" OR "))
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
    use_porter: bool,
    raw: bool,
}

impl PassageQuery<'_> {
    fn tables(&self) -> &'static [&'static str] {
        if self.use_porter {
            &["notes_chunks_fts", "notes_porter_fts"]
        } else {
            &["notes_chunks_fts"]
        }
    }

    fn collect(
        &self,
        query: &Query<'_>,
        plan: &MatchPlan,
        options: &PassageSearchOptions,
        calendar: bool,
        context: Context<'_>,
    ) -> Result<Candidates, SearchError> {
        let mut candidates = Candidates {
            mode_used: plan.primary_mode,
            ..Candidates::default()
        };
        // Searching the words of a date with --any would also match
        // unrelated days in the same month or year.
        if calendar {
            let ids = query_calendar_chunks(self.connection, self.eligibility, self.limit)?;
            for id in ids {
                candidates.chunks.entry(id).or_default();
            }
            return Ok(candidates);
        }
        let use_porter = self.use_porter;
        let mut lexical = self.fts("notes_chunks_fts", &plan.primary, self.limit)?;
        let mut stemmed = if use_porter {
            self.fts("notes_porter_fts", &plan.primary, self.limit)?
        } else {
            Vec::new()
        };
        // Preserve all-term matches from either index before appending
        // disjunctive hits. Both queries use the same cutoff.
        if plan.primary_mode == QueryMode::All {
            for &(id, _) in lexical.iter().chain(&stemmed) {
                candidates.chunks.entry(id).or_default().strict = true;
            }
        }
        if let Some(fallback) = plan.fallback.as_deref()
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
            let facets = terms::facets(query.text, query.prefix);
            candidates.add_facets(facets, self)?;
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
            let seeds = graph::select_seeds(self.connection, &hits, seed_count)?;
            let ranks = graph::expand(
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

    /// Ask the tokenizer which bytes matched. A prefix,
    /// folded accent or Porter match need not appear literally in the text.
    fn highlights(
        &self,
        row: &ChunkRow,
        plan: &MatchPlan,
        candidates: &Candidates,
    ) -> Result<Highlights, SearchError> {
        let (start, end) = choose_sentinels(&[&row.text, &row.heading]);
        let mut heading_matches = Vec::new();
        let mut body_only = false;
        // The positions follow the FTS columns used by both tokenizers.
        let column = match row.match_field.as_deref() {
            Some("title") => 0,
            Some("tags") => 2,
            Some("desc") => 4,
            _ => 3,
        };
        let expression = candidates.expression(row.chunk_id, plan);
        let mut matches = Vec::new();
        for table in self.tables() {
            let sql = format!(
                "SELECT highlight({table}, {column}, ?1, ?2), highlight({table}, 1, ?1, ?2) \
                 FROM {table} WHERE rowid = ?3 AND {table} MATCH ?4"
            );
            let highlighted: Option<(String, String)> = self
                .connection
                .query_row(&sql, (&start, &end, row.chunk_id, &expression), |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            if let Some((value, heading)) = highlighted {
                let body = locate_highlighted_spans(&value, &start, &end);
                let heading = locate_highlighted_spans(&heading, &start, &end);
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
            let in_body = |&(_, end): &(usize, usize)| row.byte_start + end as u64 > span.byte_end;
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

        sql.push_str(PAGE_CANDIDATES);
        sql.push_str(if self.raw {
            RANKED_CHUNKS
        } else {
            RANKED_EXCERPTS
        });
        params.push(Value::Integer(limit));

        let rows = (|| {
            let mut stmt = self.connection.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(params))?;
            let mut hits = Vec::new();
            let mut copies = Vec::new();
            while let Some(row) = rows.next()? {
                let id = row.get(0)?;
                if hits.last().is_none_or(|&(previous, _)| previous != id) {
                    hits.push((id, row.get(1)?));
                }
                if !self.raw
                    && let Some(body) = row.get::<_, Option<i64>>(2)?
                {
                    copies.push((id, body, copies.len()));
                }
            }
            if !copies.is_empty() {
                let replacements = self.find_copies(table_name, expression, &mut copies)?;
                // The full passage can also rank on its own. Count it
                // once, at the stronger of the two ranks.
                let mut seen = HashSet::new();
                hits.retain_mut(|(id, _)| {
                    if let Some(&(_, body)) = replacements.get(id) {
                        *id = body;
                    }
                    seen.insert(*id)
                });
            }
            Ok(hits)
        })();

        map_passage_query_error(rows, expression)
    }

    /// Read bodies in index order so later batches do not rescan a long
    /// page. Keep the best valid copy by the original search rank.
    fn find_copies(
        &self,
        table: &str,
        expression: &str,
        copies: &mut [(i64, i64, usize)],
    ) -> rusqlite::Result<HashMap<i64, (usize, i64)>> {
        copies.sort_unstable_by_key(|&(_, body, _)| body);
        let mut best = HashMap::new();
        let mut matched = HashMap::new();
        for batch in copies.chunks(250) {
            // A description can recur in many batches. Read it only once
            // and skip copies ranked below a known match.
            let mut ids = Vec::new();
            for &(desc, body, rank) in batch {
                if best.get(&desc).is_none_or(|&(prev, _)| rank < prev) {
                    ids.push(body);
                    if !matched.contains_key(&desc) {
                        ids.push(desc);
                    }
                }
            }
            if ids.is_empty() {
                continue;
            }
            ids.sort_unstable();
            ids.dedup();
            self.highlight_copies(table, expression, &ids, &mut matched)?;
            for &(desc, body, rank) in batch {
                let Some(passage) = matched.remove(&body) else {
                    continue;
                };
                let description = &matched[&desc];
                if quotes_description(&passage, description) {
                    let winner = best.entry(desc).or_insert((rank, body));
                    *winner = (*winner).min((rank, body));
                }
            }
        }
        Ok(best)
    }

    /// Ask FTS5 for the matching bytes of both fields in one scan per batch.
    fn highlight_copies(
        &self,
        table: &str,
        expression: &str,
        ids: &[i64],
        matched: &mut HashMap<i64, MatchedText>,
    ) -> rusqlite::Result<()> {
        let placeholders = vec!["?"; ids.len()].join(", ");
        let mut stmt = self.connection.prepare(&format!(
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
            "SELECT rowid, highlight({table}, CASE WHEN desc IS NULL THEN 3 ELSE 4 END, ?, ?)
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
        let mut stmt = self.connection.prepare(&sql)?;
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
        TemporalIntent::RelativeWindow {
            rank_start_us,
            end_us,
            ..
        } if lexical && (rank_start_us..=end_us).contains(&timestamp) => 0.40,
        _ => 0.0,
    }
}

#[derive(Clone, Copy)]
struct ScoredChunk<'a> {
    row: &'a ChunkRow,
    score: f64,
    normalized: f64,
}

/// Score chunks and return them in deterministic relevance order.
fn score_candidates<'a>(
    candidates: &Candidates,
    rows: &'a [ChunkRow],
    intent: Option<&TemporalIntent>,
    min_score: Option<f64>,
    unsupported: &HashSet<i64>,
) -> Vec<ScoredChunk<'a>> {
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
        if unsupported.contains(&row.chunk_id) {
            score *= 0.62;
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
                .then_some(ScoredChunk {
                    row,
                    score,
                    normalized,
                })
        })
        .collect();
    scored.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| left.row.path.cmp(&right.row.path))
            .then_with(|| left.row.ordinal.cmp(&right.row.ordinal))
    });
    scored
}

struct RankedPage<'a> {
    chunks: Vec<ScoredChunk<'a>>,
    strict: bool,
    facets: u32,
}

impl RankedPage<'_> {
    // Prefer pages that cover parts of the question missing from earlier hits.
    fn facet_score(&self, covered: u32) -> f64 {
        let new = (self.facets & !covered).count_ones();
        let extra = self.facets.count_ones().saturating_sub(1);
        self.chunks[0].normalized + f64::from(new) * 0.25 + f64::from(extra) * 0.08
    }
}

/// Keep the best passages of each page in rank order. When facets are
/// active, every page can contribute new evidence until the last pick.
fn rank_pages<'a>(
    chunks: Vec<ScoredChunk<'a>>,
    candidates: &Candidates,
    limit: usize,
    per_page: usize,
) -> Vec<RankedPage<'a>> {
    let mut pages = Vec::new();
    let mut positions = HashMap::new();
    let mut facets = 0;
    for chunk in chunks {
        let candidate = &candidates.chunks[&chunk.row.chunk_id];
        let index = positions.entry(chunk.row.page_id).or_insert_with(|| {
            pages.push(RankedPage {
                chunks: Vec::new(),
                strict: candidate.strict,
                facets: 0,
            });
            pages.len() - 1
        });
        let page = &mut pages[*index];
        // Only the leading chunks count toward facet coverage. Keep the
        // rest so repeated citations of one heading cannot displace other hits.
        if page.chunks.len() < per_page {
            page.facets |= candidate.facets;
            facets |= candidate.facets;
        }
        page.chunks.push(chunk);
    }
    if facets == 0 {
        pages.truncate(limit);
        return pages;
    }

    let mut covered = 0;
    for start in 0..limit.min(pages.len()) {
        let best = (start..pages.len())
            .max_by(|&left, &right| {
                let a = &pages[left];
                let b = &pages[right];
                a.strict
                    .cmp(&b.strict)
                    .then_with(|| a.facet_score(covered).total_cmp(&b.facet_score(covered)))
                    .then_with(|| a.chunks[0].score.total_cmp(&b.chunks[0].score))
                    .then_with(|| b.chunks[0].row.path.cmp(&a.chunks[0].row.path))
            })
            .expect("at least one page remains");
        pages.swap(start, best);
        covered |= pages[start].facets;
    }
    pages.truncate(limit);
    pages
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
    let plan = passage_plan(query, effective_mode)?;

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
        use_porter: options.stem && retrieval_index::is_porter_enabled(&connection)?,
        raw: query.raw,
    };
    // A date can supply candidates on its own only for a calendar lookup.
    let calendar =
        temporal.terms.is_none() && (temporal_intent.is_some() || temporal.as_of.is_some());
    let mut candidates = search.collect(query, &plan, options, calendar, context)?;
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

    // Raw expressions may include negation or field restrictions. Only
    // the indexed passage is known to satisfy those constraints.
    let live_conversation = options.conversation && !query.raw && options.snapshot.is_none();
    let check_support = options.support_aware
        && !query.raw
        && !matches!(temporal_intent, Some(TemporalIntent::OnDate { .. }));
    let words = if !calendar && (live_conversation || check_support) {
        terms::content_words(query.text, query.prefix)
    } else {
        Vec::new()
    };
    // Only focused and support-aware queries need corpus term frequencies.
    let terms = if (options.focused || options.support_aware) && !words.is_empty() {
        terms::document_frequencies(&connection, &words, search.tables())?
    } else {
        terms::Weights::default()
    };
    let conv_query_terms: Vec<_> = words.into_iter().map(|word| word.text).collect();

    // Temporal recency rank is applied when an explicit/inferred cutoff is active,
    // or gently as a lexical-only tie-breaker for current-state adaptive queries.
    let current_state_recency = options.order == ResultOrder::Adaptive
        && temporal_intent.is_none()
        && !options.version.has_bounds()
        && terms::current_state(query.text);
    if effective_version.has_bounds() || current_state_recency {
        candidates.add_recency(&chunk_rows, current_state_recency);
    }
    let unsupported = if check_support {
        terms.unsupported(&connection, &chunk_rows, effective_version)?
    } else {
        HashSet::new()
    };
    let scored_chunks = score_candidates(
        &candidates,
        &chunk_rows,
        temporal_intent.as_ref(),
        options.min_score,
        &unsupported,
    );

    // Group winning chunks by source page, preserving page rank order and
    // retaining more candidates for long conversations in focused mode.
    let page_limit = usize::try_from(limit_u64.get()).unwrap_or(usize::MAX);
    let max_passages = options.passages.map_or(2, NonZeroUsize::get);
    let focused_conversation = options.conversation && options.focused;
    let bucket_collect_cap = if focused_conversation {
        max_passages.max(24)
    } else if options.conversation {
        max_passages.max(4)
    } else {
        max_passages
    };
    let pages = rank_pages(scored_chunks, &candidates, page_limit, bucket_collect_cap);
    let num_pages = pages.len();
    let anchor_cap = (64 / num_pages.max(1)).clamp(4, 24).max(max_passages);
    let page_budgets = allocate_page_budgets(num_pages, options);
    let outline = options.outline && !query.raw && terms::outline(query.text);
    let conversation = live_conversation.then(|| Conversation {
        root: listing.root(),
        connection: &connection,
        eligibility,
        query_terms: &conv_query_terms,
        weights: &terms,
        options: ConversationOptions {
            max_passages: options.passages,
            resolve_dates: options.resolve_dates,
            weighted_terms: &[],
            focused: options.focused,
            prefer_operands: options.focused && terms::operand(query.text),
            prefer_assistant: options.focused && terms::assistant_recall(query.text),
            outline_buckets: if outline {
                if num_pages <= 6 { 10 } else { 4 }
            } else {
                0
            },
        },
    });

    let mut hits = Vec::with_capacity(num_pages);
    for (page, budget) in pages.into_iter().zip(page_budgets) {
        if budget == 0 {
            continue;
        }
        context.check_interrupt()?;
        let mut bucket = page.chunks;
        let mut anchors = bucket.len().min(bucket_collect_cap);
        if focused_conversation && anchors > anchor_cap {
            select_diverse_ordinal_anchors(&mut bucket[..anchors], anchor_cap);
            anchors = anchor_cap;
        }
        let first_row = bucket[0].row;
        let meta = PageMeta {
            title: first_row.title.clone(),
            event_date: first_row.page_event_us.and_then(format_date),
            event_at: first_row.page_event_us,
            created_at: first_row.created_us,
            updated_at: first_row.updated_us,
        };
        let highlights = |row: &ChunkRow| {
            let clipping = options.conversation || (options.anchor_first && hits.is_empty());
            if !calendar && (clipping || row.heading_span.is_some()) {
                search.highlights(row, &plan, &candidates)
            } else {
                Ok(Highlights::Text(Vec::new()))
            }
        };
        let matches = highlights(first_row)?;
        let indexed = |supplement: Option<(usize, &[SourceSpan])>| {
            let (rows, limit, budget, source) = match supplement {
                Some((remaining, prose)) => (
                    &bucket[1..anchors],
                    max_passages - 1,
                    remaining,
                    IndexedSource::Prose(prose),
                ),
                None => (
                    &bucket[..],
                    max_passages,
                    budget,
                    IndexedSource::Full(&matches),
                ),
            };
            indexed_passages(&search, rows, limit, options, budget, source, highlights)
        };
        let passages = if let Some(conversation) = &conversation
            && first_row.match_field.is_none()
        {
            conversation.passages(&bucket[..anchors], &meta, budget, &matches, indexed)?
        } else {
            indexed(None)?
        };

        hits.push(EvidenceHit {
            path: first_row.path.clone(),
            score: bucket[0].score,
            normalized_score: bucket[0].normalized,
            meta,
            passages,
        });
    }

    let chronological = outline
        || match options.order {
            ResultOrder::Relevance => false,
            ResultOrder::Chronological => true,
            ResultOrder::Adaptive => terms::chronological(original, temporal_intent.as_ref()),
        };

    Ok(EvidenceReport {
        hits,
        candidates: evaluated_candidates,
        mode_used,
        order_chronologically: chronological,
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
    weights: &'a terms::Weights,
    options: ConversationOptions<'a>,
}

impl Conversation<'_> {
    fn passages(
        &self,
        bucket: &[ScoredChunk<'_>],
        meta: &PageMeta,
        budget: usize,
        highlights: &Highlights,
        indexed: impl FnOnce(Option<(usize, &[SourceSpan])>) -> Result<Vec<Passage>, SearchError>,
    ) -> Result<Vec<Passage>, SearchError> {
        let matches = match highlights {
            Highlights::Text(spans) if !spans.is_empty() => spans.as_slice(),
            Highlights::Heading(..) if self.options.focused => &[],
            _ => return indexed(None),
        };
        let first = bucket[0].row;
        let Ok(relative) = RelativePath::new(first.path.as_str()) else {
            return Err(SearchError::MissingDocument);
        };
        let Ok(raw) = read::read_bytes(self.root, &relative) else {
            return indexed(None);
        };
        let digest: Vec<u8> = self.connection.query_row(
            "SELECT digest FROM pages WHERE id = ?",
            (first.page_id,),
            |row| row.get(0),
        )?;
        let actual: [u8; 32] = Sha256::digest(&raw).into();
        if digest != actual {
            return indexed(None);
        }

        let scored_spans: Vec<_> = bucket
            .iter()
            .map(|hit| (hit.row.byte_start, hit.row.byte_end, hit.normalized))
            .collect();
        let evidence = ConversationEvidence {
            query_terms: self.query_terms,
            chunk_start: first.byte_start,
            matches,
            scored_spans: &scored_spans,
        };
        let Ok(map) = LineMap::from_raw_bytes(&raw) else {
            return indexed(None);
        };
        let terms = self
            .weights
            .conversation_terms(self.connection, first.page_id, &map)?;
        let options = ConversationOptions {
            weighted_terms: &terms,
            ..self.options
        };
        build_conversation_passages(
            &map,
            &evidence,
            indexed,
            meta,
            budget.min(raw.len()),
            &options,
            |date| {
                self.eligibility
                    .version
                    .includes_event(date.or(meta.event_at).or(meta.created_at))
            },
        )
    }
}

/// Restores dialogue order after selecting by relevance. Chronological
/// output sorts passages within each page, then pages by their first date.
pub fn order_hits(hits: &mut [EvidenceHit], chronological: bool) {
    for hit in &mut *hits {
        if chronological {
            let page_date = hit.meta.event_at.or(hit.meta.created_at);
            hit.passages.sort_by_key(|p| {
                let date = p.event_at.or(page_date);
                (date.is_none(), date, p.span.byte_start)
            });
        } else if hit.passages.iter().any(|p| p.role.is_some()) {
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

/// Columns shared by the ranked hits and their neighbors.
const CHUNK_ROWS: &str = "SELECT c.id, c.page_id, c.ordinal, p.path, p.title, \
    c.byte_start, c.byte_end, c.line_start, c.line_end, \
    c.heading, c.heading_line, c.event_us, p.event_us, \
    p.created_us, p.updated_us, c.text, c.match_field, c.heading_start, c.heading_end FROM chunks c \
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
    let heading_span = if let Some(value) = row.get::<_, Option<i64>>(10)? {
        let line = usize::try_from(value)
            .map_err(|_error| rusqlite::Error::IntegralValueOutOfRange(10, value))?;
        Some(SourceSpan {
            byte_start: coordinate(row, 17)?,
            byte_end: coordinate(row, 18)?,
            line_start: line,
            line_end: line,
        })
    } else {
        None
    };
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
        heading_span,
        event_us: row.get(11)?,
        page_event_us: row.get(12)?,
        created_us: row.get(13)?,
        updated_us: row.get(14)?,
        text: row.get(15)?,
        match_field: row.get(16)?,
    })
}

/// A full search reuses the first hit. A supplement can cite only text
/// outside the speaker turns already considered for the page.
#[derive(Clone, Copy)]
enum IndexedSource<'a> {
    Full(&'a Highlights),
    Prose(&'a [SourceSpan]),
}

/// A neighbor range must stop at the first excluded chunk. Merging
/// across a gap would advertise a source span containing ineligible text.
fn indexed_passages(
    search: &PassageQuery<'_>,
    bucket: &[ScoredChunk<'_>],
    max_passages: usize,
    options: &PassageSearchOptions,
    mut budget: usize,
    source: IndexedSource<'_>,
    match_in: impl Fn(&ChunkRow) -> Result<Highlights, SearchError>,
) -> Result<Vec<Passage>, SearchError> {
    let mut passages = Vec::new();
    let radius = i64::try_from(options.neighbors).unwrap_or(i64::MAX);
    let mut filters = Vec::new();
    let mut statement = if options.neighbors > 0 {
        let mut sql = format!(
            "{CHUNK_ROWS} WHERE c.page_id = ? AND c.ordinal BETWEEN ? AND ? AND c.match_field IS NULL"
        );
        append_eligibility_filters(
            &mut sql,
            &mut filters,
            search.eligibility.scope,
            search.eligibility.version,
        );
        sql.push_str(" ORDER BY c.ordinal");
        Some(search.connection.prepare(&sql)?)
    } else {
        None
    };
    let mut covered = BTreeSet::new();
    let mut headings = BTreeSet::new();
    for (i, hit) in bucket.iter().enumerate() {
        if passages.len() >= max_passages || budget == 0 {
            break;
        }
        let anchor = hit.row;
        let mut matches = if i == 0
            && let IndexedSource::Full(first) = source
        {
            first
        } else {
            &match_in(anchor)?
        };
        if let Highlights::Heading(span, _) = matches
            && !headings.insert(span.line_start)
        {
            continue;
        }
        let mut scope = None;
        let mut prefix = None;
        let clipped;
        if let IndexedSource::Prose(ranges) = source
            && anchor.match_field.is_none()
            && let Highlights::Text(spans) = matches
        {
            let index = ranges.partition_point(|range| range.byte_end <= anchor.byte_start);
            let Some(range) = ranges
                .get(index)
                .filter(|range| range.byte_start <= anchor.byte_start)
            else {
                continue;
            };
            // A section can open with matching prose before its first speaker.
            // Cut at that line before clipping around the match or resolving dates.
            if range.byte_end < anchor.byte_end {
                let (end, _) = anchor
                    .text
                    .match_indices('\n')
                    .nth(range.line_end - anchor.line_start)
                    .expect("a speaker follows the prose in this chunk");
                let count = spans.partition_point(|&(_, stop)| stop <= end);
                if count == 0 {
                    continue;
                }
                let mut row = anchor.clone();
                row.text.truncate(end);
                row.line_end = range.line_end;
                row.byte_end = range.byte_end;
                prefix = Some(row);
                clipped = Highlights::Text(spans[..count].to_vec());
                matches = &clipped;
            }
            scope = Some(range);
        }
        // A field or heading stands alone, even when the user requests neighbors.
        let body = anchor.match_field.is_none() && matches!(matches, Highlights::Text(_));
        let Some(statement) = statement.as_mut().filter(|_| body) else {
            let anchor = prefix.as_ref().unwrap_or(anchor);
            passages.push(merge_neighbor_chunks(
                std::slice::from_ref(anchor),
                anchor,
                options,
                &mut budget,
                matches,
            ));
            continue;
        };
        if covered.contains(&anchor.ordinal) {
            continue;
        }
        let range = [
            Value::Integer(anchor.page_id),
            Value::Integer(anchor.ordinal.saturating_sub(radius)),
            Value::Integer(anchor.ordinal.saturating_add(radius)),
        ];
        let mut rows = statement
            .query_map(
                params_from_iter(range.iter().chain(&filters)),
                map_chunk_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(prefix) = prefix {
            let row = rows
                .iter_mut()
                .find(|row| row.ordinal == anchor.ordinal)
                .ok_or(SearchError::MissingDocument)?;
            *row = prefix;
        }
        let run = rows
            .chunk_by(|a, b| {
                a.ordinal.checked_add(1) == Some(b.ordinal)
                    && !covered.contains(&a.ordinal)
                    && !covered.contains(&b.ordinal)
                    && scope.is_none_or(|s| {
                        s.byte_start <= a.byte_start
                            && a.byte_end <= s.byte_end
                            && b.byte_end <= s.byte_end
                    })
            })
            .find(|group| group.iter().any(|row| row.ordinal == anchor.ordinal))
            .ok_or(SearchError::MissingDocument)?;
        covered.extend(run.iter().map(|row| row.ordinal));
        passages.push(merge_neighbor_chunks(
            run,
            anchor,
            options,
            &mut budget,
            matches,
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
    matches: &Highlights,
) -> Passage {
    let first = &neighbors[0];
    let last = &neighbors[neighbors.len() - 1];
    let (mut merged_text, mut matched, span, match_field) = match matches {
        Highlights::Heading(span, matched) => (
            anchor.heading.clone(),
            matched.clone(),
            *span,
            Some("heading".to_owned()),
        ),
        Highlights::Text(spans) => (
            first.text.clone(),
            match_anchor(&anchor.text, spans),
            SourceSpan {
                byte_start: first.byte_start,
                byte_end: last.byte_end,
                line_start: first.line_start,
                line_end: last.line_end,
            },
            anchor.match_field.clone(),
        ),
    };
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
    let mut visible = 0..merged_text.len();
    let mut clipped = None;
    if options.conversation {
        if let Some((cut, _)) = merged_text.char_indices().nth(*budget) {
            if matched.end <= cut {
                visible.end = cut;
            } else {
                let clip = clip_around(&merged_text, matched, *budget);
                clipped = Some(clip.text);
                matched = clip.anchor;
                visible = clip.source;
            }
            *budget = 0;
        } else {
            // Reserve the separator before any further excerpt.
            *budget = budget.saturating_sub(merged_text.chars().count() + 1);
        }
    }
    let mut resolved_dates = Vec::new();
    for (start, end, date) in sections {
        if start < visible.end
            && visible.start < end
            && let Some(timestamp) = date.or(anchor.page_event_us).or(anchor.created_us)
        {
            let window = visible.start.max(start) - start..visible.end.min(end) - start;
            let mut dates = Vec::new();
            resolve_relative_dates(&merged_text[start..end], timestamp, &[window], &mut dates);
            for date in dates {
                if !resolved_dates.contains(&date) {
                    resolved_dates.push(date);
                }
            }
        }
    }
    let text = clipped.unwrap_or_else(|| {
        merged_text.truncate(visible.end);
        merged_text
    });
    let event_at = anchor.event_us.or(anchor.page_event_us);
    let heading = anchor.heading_span.filter(|_| match_field.is_none());
    Passage {
        span,
        heading: heading.and_then(|_| parse_atx_heading(&anchor.heading).map(|(_, text)| text)),
        heading_line: heading.map(|span| span.line_start),
        event_date: event_at.and_then(format_date),
        event_at,
        text,
        anchor: matched,
        match_field,
        role: None,
        resolved_dates,
    }
}

/// Queries body passages inside the calendar window and active version snapshot.
/// Select the newest first so the candidate limit preserves recency rank.
fn query_calendar_chunks(
    connection: &Connection,
    eligibility: Eligibility<'_>,
    limit: i64,
) -> Result<Vec<i64>, SearchError> {
    let mut sql = String::from(
        "WITH scored AS (
            SELECT c.id, c.page_id, p.path, c.ordinal,
                   -COALESCE(c.event_us, p.event_us, p.created_us) AS score
            FROM chunks c JOIN pages p ON p.id = c.page_id
            WHERE c.match_field IS NULL",
    );
    let mut params = Vec::new();
    eligibility.append(&mut sql, &mut params);
    sql.push_str(PAGE_CANDIDATES);
    sql.push_str(RANKED_CHUNKS);
    params.push(Value::Integer(limit));
    let mut stmt = connection.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| r.get::<_, i64>(0))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(SearchError::from)
}

/// Keep the two strongest anchors, then favor hits farther from those
/// already selected. The caller supplies more hits than the cap.
fn select_diverse_ordinal_anchors(bucket: &mut [ScoredChunk<'_>], cap: usize) {
    for index in 2..cap {
        let (selected, remaining) = bucket.split_at_mut(index);
        let mut best_pos = 0_usize;
        let mut best_val = f64::NEG_INFINITY;
        for (pos, cand) in remaining.iter().enumerate() {
            let min_dist = selected
                .iter()
                .map(|c| c.row.ordinal.abs_diff(cand.row.ordinal))
                .min()
                .unwrap_or(0);
            let dist_bonus =
                (f64::from(u32::try_from(min_dist.min(20)).unwrap_or(20)) / 20.0) * 0.35;
            let val = cand.normalized + dist_bonus;
            if val > best_val + 1e-12 {
                best_val = val;
                best_pos = pos;
            }
        }
        remaining[..=best_pos].rotate_right(1);
    }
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
    // A user-supplied per-turn budget and its product with the page
    // count can span the entire usize range.
    let mut remaining = total.get() as u128;
    if remaining >= cap as u128 * num_pages as u128 {
        return budgets;
    }
    // Allocate in descending weight order so every page that reaches
    // its cap leaves the surplus for all lower ranks.
    let weights = (0..num_pages).map(|rank| match rank {
        0..10 => 100_u128,
        10..15 => 68,
        _ => 45,
    });
    let mut sum = weights.clone().sum::<u128>();
    for (budget, weight) in budgets.iter_mut().zip(weights) {
        let share = (remaining * weight).div_ceil(sum).min(cap as u128);
        sum -= weight;
        remaining -= share;
        *budget = usize::try_from(share).expect("a share fits the requested budget");
    }
    budgets
}
