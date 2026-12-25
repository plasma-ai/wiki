//! Passage search and maps over the optional retrieval index.

mod graph;
mod lookup;
mod maps;
mod passages;
mod ranking;
mod terms;

use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

use self::ranking::Candidates;
use crate::context::Context;
use crate::evidence::EvidenceHit;
use crate::evidence::PageMeta;
use crate::evidence::SourceSpan;
use crate::name;
use crate::notice::Notice;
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
use crate::search::quoted;
use crate::settings::Settings;
use crate::temporal::TemporalIntent;
use crate::temporal::TemporalMode;
use crate::temporal::TemporalQuery;
use crate::temporal::TimeFilter;
use crate::temporal::extract_temporal_intent;
use crate::temporal::format_date;
use crate::timing::Stage;
use crate::walk::Listing;

/// Maximum graph depth for passage search.
pub const MAX_HOPS: u8 = 2;

/// Default conversation budget in characters per page.
pub const DEFAULT_TURN_BUDGET: usize = 4_000;

// Leave room for filters and other bindings below SQLite's parameter limit.
const CHUNK_ID_BATCH: usize = 500;

const CHUNKS_FTS: &str = "notes_chunks_fts";
const PORTER_FTS: &str = "notes_porter_fts";

// The seed and fanout limits apply per hop. The node cap covers the whole walk.
const DEFAULT_GRAPH_SEEDS: usize = 8;
const DEFAULT_GRAPH_FANOUT: usize = 8;
const DEFAULT_GRAPH_MAX_NODES: usize = 64;

/// Limits on following links and shared entity mentions from matching chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpansionOptions {
    /// Maximum hop depth, capped at [`MAX_HOPS`].
    pub hops: u8,
    /// Maximum starting chunks per hop, initially drawn from both tokenizers.
    pub seeds: usize,
    /// Maximum neighbors retained for each chunk.
    pub fanout: usize,
    /// Maximum distinct chunks visited, including the starting chunks.
    pub max_nodes: usize,
    /// Follow shared entity mentions, enabling at least one hop.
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

/// Date and revision filters for eligible passages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VersionFilter {
    /// Event-time range (`--after` / `--before`).
    pub time: TimeFilter,
    /// Latest time a page or version can be known, in UTC microseconds.
    pub as_of: Option<i64>,
    /// Earliest modification or recording time, in UTC microseconds.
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

/// Presentation order for hits selected by relevance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResultOrder {
    /// Highest fused relevance score first (default).
    #[default]
    Relevance,
    /// Earliest event first, with undated hits last.
    Chronological,
    /// Use the query's wording to choose chronological order for timelines
    /// and state changes. Keep relevance order for direct recall.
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
    /// Number of adjacent chunks to merge on each side of a hit.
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
    /// Rank matches for all terms first, then fill remaining slots with
    /// matches for any term.
    pub blend: bool,
    /// Split compound queries and prefer pages covering distinct parts.
    pub facets: bool,
    /// Reconstruct speaker turns around matches in dialogue.
    pub conversation: bool,
    /// Maximum conversation characters per page (defaults to [`DEFAULT_TURN_BUDGET`]).
    pub turn_budget: Option<NonZeroUsize>,
    /// Presentation order after ranking and applying output limits.
    pub order: ResultOrder,
    /// Resolve relative dates such as `yesterday` against each passage's timestamp.
    pub resolve_dates: bool,
    /// Extract explicit cutoffs such as `as of <date>` from the query.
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
    /// Total conversation characters to share among pages by rank.
    pub context_budget: Option<NonZeroUsize>,
    /// Locate the first hit's matching text so a byte limit can clip around it.
    pub anchor_first: bool,
}

/// Rebuilds the live passage index and optionally saves an immutable snapshot.
///
/// The index includes structural links and anchors. `include_porter` adds
/// the stemmed full-text index.
///
/// # Errors
///
/// Returns [`SearchError`] if settings are invalid, reading the wiki or
/// writing the index fails, or the operation is interrupted.
pub fn rebuild_retrieval(
    listing: &mut Listing<'_>,
    settings: &Settings,
    include_porter: bool,
    write_snapshot: bool,
    context: Context<'_>,
) -> Run<RetrievalBuildStats, SearchError> {
    Run::collect(|notices| {
        settings.validate().map_err(SearchError::Settings)?;
        let tree = context
            .time(
                || Stage::Walk,
                || listing.walk(&RelativePath::root(), context),
            )
            .into_result(notices)?;
        retrieval_index::rebuild(
            listing.root(),
            &tree.markdown_pages(),
            settings.timestamp().map_err(SearchError::Settings)?,
            include_porter,
            write_snapshot,
            context,
            notices,
        )
    })
}

/// Finds passages and ranks their pages by relevance.
///
/// Direct, stemmed and related matches share one index snapshot and the
/// same filters. Reciprocal rank fusion combines their relevance scores.
/// Apply [`order_hits`] after fitting the result to any output budget.
///
/// # Errors
///
/// Returns [`SearchError`] if settings, scope or query are invalid, reading
/// the wiki or accessing the index fails, or the operation is interrupted.
pub fn search_passages(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    options: &PassageSearchOptions,
    context: Context<'_>,
) -> Run<EvidenceReport, SearchError> {
    Run::collect(|notices| {
        settings.validate().map_err(SearchError::Settings)?;
        let mode = if options.blend && options.mode == QueryMode::All && !query.raw {
            QueryMode::Relaxed
        } else {
            options.mode
        };
        let (version, temporal) = effective_version(query, options);
        // A tag restricts the whole page independently of the matching field.
        let subject = Query {
            text: temporal.terms.as_deref().unwrap_or(query.text),
            tag: None,
            ..*query
        };
        let plan = MatchPlan::new(&subject, mode)?;
        let (connection, scope) = if let Some(id) = options.snapshot.as_deref() {
            let connection = retrieval_index::open_snapshot(listing.root(), id, context)?;
            let scope = snapshot_scope(&connection, name)?;
            (connection, scope)
        } else {
            open_index(listing, settings, name, options.stem, context, notices)?
        };
        let search = PassageQuery {
            connection: &connection,
            eligibility: Eligibility {
                scope: &scope,
                version,
                tag: query.tag,
            },
            use_porter: options.stem && retrieval_index::is_porter_enabled(&connection)?,
            options,
            subject,
            plan,
            intent: temporal.intent,
            calendar: temporal.terms.is_none()
                && (temporal.intent.is_some() || temporal.as_of.is_some()),
        };
        search.execute(
            listing.root(),
            query.text,
            limit.unwrap_or(DEFAULT_LIMIT),
            context,
        )
    })
}

/// Restores dialogue order after selecting by relevance.
///
/// Chronological output sorts passages within each page, then pages by
/// their first date.
pub fn order_hits(hits: &mut [EvidenceHit], chronological: bool) {
    if !chronological {
        for hit in hits {
            if hit.passages.iter().any(|p| p.role.is_some()) {
                hit.passages.sort_by_key(|p| p.span.byte_start);
            }
        }
        return;
    }
    for hit in &mut *hits {
        let page_date = hit.meta.timestamp();
        hit.passages.sort_by_key(|p| {
            let date = p.event_at.or(page_date);
            (date.is_none(), date, p.span.byte_start)
        });
    }
    let key = |hit: &EvidenceHit| {
        let date = hit
            .passages
            .first()
            .and_then(|p| p.event_at)
            .or(hit.meta.timestamp());
        (date.is_none(), date)
    };
    hits.sort_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.path.cmp(&b.path)));
}

struct PassageQuery<'a> {
    connection: &'a Connection,
    eligibility: Eligibility<'a>,
    use_porter: bool,
    options: &'a PassageSearchOptions,
    subject: Query<'a>,
    plan: MatchPlan,
    intent: Option<TemporalIntent>,
    calendar: bool,
}

impl PassageQuery<'_> {
    fn execute(
        &self,
        root: &Path,
        original_query: &str,
        limit: NonZeroU64,
        context: Context<'_>,
    ) -> Result<EvidenceReport, SearchError> {
        let mut candidates = Candidates::collect(self, limit, context)?;
        let ids = candidates.chunk_ids();
        let mut report = EvidenceReport {
            hits: Vec::new(),
            candidates: ids.len(),
            mode_used: candidates.mode_used,
            order_chronologically: false,
        };
        if ids.is_empty() {
            return Ok(report);
        }
        let rows = load_chunks_by_ids(self.connection, &ids)?;

        // Raw expressions can restrict or exclude fields. Only the indexed
        // passages are known to satisfy them. Snapshots never read live text.
        let options = self.options;
        let live_dialogue = options.conversation && !self.subject.raw && options.snapshot.is_none();
        let check_support = options.support_aware
            && !self.subject.raw
            && !matches!(self.intent, Some(TemporalIntent::OnDate { .. }));
        let words = if !self.calendar && (live_dialogue || check_support) {
            terms::content_words(self.subject.text, self.subject.prefix)
        } else {
            Vec::new()
        };
        let weights = if (options.focused || options.support_aware) && !words.is_empty() {
            terms::Weights::from_index(self.connection, &words, self.tables())?
        } else {
            terms::Weights::default()
        };

        let limits = passages::Limits::new(options);
        let pages = candidates.rank(
            self,
            &rows,
            check_support.then_some(&weights),
            usize::try_from(limit.get()).unwrap_or(usize::MAX),
            limits.anchor_pool,
        )?;
        let outline = options.outline && !self.subject.raw && terms::outline(self.subject.text);
        let conversation = live_dialogue.then(|| {
            passages::Conversation::new(
                self,
                root,
                words.into_iter().map(|word| word.text).collect(),
                &weights,
                outline,
                pages.len(),
            )
        });
        report.hits = passages::select(
            self,
            &candidates,
            pages,
            limits,
            conversation.as_ref(),
            context,
        )?;
        report.order_chronologically = outline
            || match options.order {
                ResultOrder::Relevance => false,
                ResultOrder::Chronological => true,
                ResultOrder::Adaptive => terms::chronological(original_query, self.intent.as_ref()),
            };
        Ok(report)
    }

    fn tables(&self) -> &'static [&'static str] {
        if self.use_porter {
            &[CHUNKS_FTS, PORTER_FTS]
        } else {
            &[CHUNKS_FTS]
        }
    }
}

/// Resolves one cutoff for all channels. An explicit version cutoff takes
/// precedence over one in the query.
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

/// Refreshes the whole index even when querying a single folder.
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
        name::resolve_folder(listing, name, context).into_result(notices)?
    };
    let tree = context
        .time(
            || Stage::Walk,
            || listing.walk(&RelativePath::root(), context),
        )
        .into_result(notices)?;
    let files = tree.markdown_pages();
    let root = listing.root();
    let policy = settings.timestamp().map_err(SearchError::Settings)?;
    let connection =
        retrieval_index::open_and_refresh(root, &files, policy, need_porter, context, notices)?;
    Ok((connection, scope))
}

/// Resolves a folder against saved paths, preferring the original spelling
/// over a unique case-insensitive match.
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

/// Page and time filters shared by direct and related passages.
#[derive(Clone, Copy)]
struct Eligibility<'a> {
    scope: &'a RelativePath,
    version: VersionFilter,
    tag: Option<&'a str>,
}

impl Eligibility<'_> {
    /// Restricts a query joining `chunks c` and `pages p`.
    fn append(self, sql: &mut String, params: &mut Vec<Value>) {
        append_scope_filter(sql, params, self.scope);
        let version = self.version;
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
            sql.push_str(
                " AND (p.memory_id IS NULL OR NOT EXISTS (\
                    SELECT 1 FROM revisions r WHERE r.older_memory_id = p.memory_id",
            );
            if let Some(as_of) = version.as_of {
                sql.push_str(" AND r.effective_us <= ?");
                params.push(Value::Integer(as_of));
            }
            sql.push_str("))");
        }
        if let Some(tag) = self.tag {
            sql.push_str(&format!(
                " AND c.page_id IN (SELECT t.page_id FROM {CHUNKS_FTS} \
                 JOIN chunks t ON t.id = {CHUNKS_FTS}.rowid WHERE {CHUNKS_FTS} MATCH ?)",
            ));
            params.push(Value::Text(format!("tags:{}", quoted(tag))));
        }
    }
}

/// A chunk and its page metadata.
#[derive(Debug, Clone)]
struct ChunkRow {
    chunk_id: i64,
    page_id: i64,
    ordinal: i64,
    path: String,
    title: String,
    span: SourceSpan,
    heading: String,
    heading_span: Option<SourceSpan>,
    event_us: Option<i64>,
    page_event_us: Option<i64>,
    created_us: Option<i64>,
    updated_us: Option<i64>,
    text: String,
    match_field: Option<String>,
}

impl ChunkRow {
    fn timestamp(&self) -> Option<i64> {
        self.event_us.or(self.page_event_us).or(self.created_us)
    }

    fn page_meta(&self) -> PageMeta {
        PageMeta {
            title: self.title.clone(),
            event_date: self.page_event_us.and_then(format_date),
            event_at: self.page_event_us,
            created_at: self.created_us,
            updated_at: self.updated_us,
        }
    }
}

/// Columns shared by the ranked hits and their neighbors.
const CHUNK_ROWS: &str = "SELECT c.id, c.page_id, c.ordinal, p.path, p.title, \
    c.byte_start, c.byte_end, c.line_start, c.line_end, \
    c.heading, c.heading_line, c.event_us, p.event_us, \
    p.created_us, p.updated_us, c.text, c.match_field, c.heading_start, c.heading_end FROM chunks c \
    JOIN pages p ON p.id = c.page_id";

fn load_chunks_by_ids(connection: &Connection, ids: &[i64]) -> Result<Vec<ChunkRow>, SearchError> {
    let mut out = Vec::with_capacity(ids.len());
    for batch in ids.chunks(CHUNK_ID_BATCH) {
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

fn map_chunk_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChunkRow> {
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
        span: SourceSpan {
            byte_start: coordinate(row, 5)?,
            byte_end: coordinate(row, 6)?,
            line_start: coordinate(row, 7)?,
            line_end: coordinate(row, 8)?,
        },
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
