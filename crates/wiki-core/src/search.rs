//! Full-text page search over a cached SQLite FTS5 index.
//!
//! Every search refreshes the whole wiki, then ranks only pages in scope.
//! The page and passage indexes refresh independently.

use std::io;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;

use rusqlite::Connection;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use serde::Serialize;
use wiki_format::FieldError;
use wiki_format::Frontmatter;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::repr;
use wiki_pytext::text;

use crate::cache::CACHE;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::evidence::EvidenceHit;
use crate::evidence::PageMeta;
use crate::filesystem::WriteAtomicError;
use crate::name;
use crate::name::ResolveNameError;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::retrieval_index::RetrievalFileError;
use crate::retrieval_index::SNAPSHOT_ID_LEN;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::settings::TimestampPolicy;
use crate::temporal::TimeFilter;
use crate::temporal::extract_page_dates;
use crate::walk::Listing;
use crate::walk::WalkError;

mod passages;
mod query;
mod refresh;
mod schema;
mod store;

pub(crate) use crate::search::query::MatchPlan;
pub(crate) use crate::search::query::append_scope_filter;
pub(crate) use crate::search::query::map_passage_query_error;
pub(crate) use crate::search::query::quoted;
pub(crate) use crate::search::store::BUSY_POLL;
pub(crate) use crate::search::store::begin_write;
pub(crate) use crate::search::store::lock_index;

/// The maximum number of results when the caller omits the limit.
pub const DEFAULT_LIMIT: NonZeroU64 =
    NonZeroU64::new(10).expect("the default search limit must be positive");

/// The default number of tokens a snippet shows.
pub const DEFAULT_SNIPPET_TOKENS: u32 = 12;

/// The maximum number of tokens SQLite FTS5's native `snippet()` accepts.
pub const MAX_SNIPPET_TOKENS: u32 = 64;

/// The page database in the cache directory.
pub(crate) const DATABASE: &str = "pages.db";

/// BM25 weights in FTS5 column order. Title, description, headings and
/// tags each outweigh the body.
const BM25_WEIGHTS: &str = "10.0, 8.0, 4.0, 6.0, 1.0";

/// A Markdown heading of any level. Group 1 captures the indexed text.
pub static HEADING: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r"^#{1,6}\s+(.*)$",
        Flags {
            multiline: true,
            ..Flags::default()
        },
    )
    .expect("the heading pattern should compile")
});

/// A full-text query and its optional tag filter.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a> {
    /// The terms, or an FTS5 expression where `raw` is set.
    pub text: &'a str,
    /// A token the page's `tags` field must hold.
    pub tag: Option<&'a str>,
    /// Whether the last term matches as a prefix too.
    pub prefix: bool,
    /// Whether `text` is an FTS5 expression, passed on as written.
    pub raw: bool,
}

/// A page a search finds.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// The page below the wiki's root, as spelled on disk.
    pub path: String,
    /// A body excerpt with whitespace collapsed and matching terms
    /// between `>>` and `<<`.
    pub snippet: String,
    /// Relevance within this search. Higher scores rank first.
    pub score: f64,
}

/// How multi-term non-raw search queries are combined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QueryMode {
    /// Require every term (implicit FTS5 AND).
    #[default]
    All,
    /// Try [`Self::All`] first. If no hits qualify, retry with [`Self::Any`]
    /// on the same snapshot.
    Relaxed,
    /// Match any term, omitting common words when other terms remain.
    Any,
}

impl QueryMode {
    /// Returns the stable machine-readable mode name used in JSON summaries.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Relaxed => "relaxed",
            Self::Any => "any",
        }
    }
}

/// Retrieval options for [`search_with_options`] and [`search_evidence`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchOptions {
    /// Query term combination mode.
    pub mode: QueryMode,
    /// Target tokens per snippet or passage, from one to [`MAX_SNIPPET_TOKENS`].
    pub snippet_tokens: u32,
    /// Internal BM25 candidate pool size before filtering and final limiting.
    pub candidates: Option<NonZeroU64>,
    /// Maximum distinct passages extracted per page in evidence mode.
    pub passages: Option<NonZeroUsize>,
    /// When true, extract full enclosing sections instead of fixed-token windows.
    pub section: bool,
    /// Minimum normalized relevance score in `[0.0, 1.0]`.
    pub min_score: Option<f64>,
    /// Optional temporal filter (`--after` / `--before`).
    pub time: TimeFilter,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            mode: QueryMode::All,
            snippet_tokens: DEFAULT_SNIPPET_TOKENS,
            candidates: None,
            passages: None,
            section: false,
            min_score: None,
            time: TimeFilter::default(),
        }
    }
}

/// Ranked evidence and execution details for [`search_evidence`].
#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceReport {
    /// Ranked pages carrying metadata and extracted evidence passages.
    pub hits: Vec<EvidenceHit>,
    /// Number of internal BM25 candidates evaluated before final selection.
    pub candidates: usize,
    /// The widest query mode used to collect candidates. A blended search
    /// reports `Any` when it ran both queries, even if all hits were strict.
    pub mode_used: QueryMode,
    /// Pass this to [`crate::retrieval::order_hits`] after selection. Even
    /// without date ordering, dialogue turns return to their source order.
    pub order_chronologically: bool,
    /// Optional structured retrieval trace populated when `capture_trace` is enabled.
    pub trace: Option<crate::retrieval::SearchTrace>,
}

/// A page or passage search failure.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    /// A settings block is invalid.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The scope does not resolve to a readable folder.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// The directory walk failed.
    #[error(transparent)]
    Walk(WalkError),
    /// The query contains no terms.
    #[error("Please provide a non-empty query.")]
    EmptyQuery,
    /// FTS5 rejects the expression.
    #[error("Invalid FTS5 query {}: {}", repr::py_repr(.expression), path::diagnostic(.message))]
    InvalidQuery {
        /// The expression.
        expression: String,
        /// Why FTS5 cannot run it.
        message: String,
    },
    /// A snapshot identifier must name a published retrieval index.
    #[error(
        "Invalid snapshot ID {}. Expected {SNAPSHOT_ID_LEN} lowercase hexadecimal digits.",
        repr::py_repr(.0)
    )]
    InvalidSnapshotId(String),
    /// A snapshot scope must be a relative folder path below the wiki root.
    #[error("Invalid snapshot scope {}. Expected a relative folder path.", repr::py_repr(.0))]
    InvalidSnapshotScope(String),
    /// Reading a page exhausted memory.
    #[error(transparent)]
    Read(ReadError),
    /// A field of a page's frontmatter cannot be read.
    #[error("cannot read the frontmatter of {}", path::diagnostic(.path.as_str()))]
    ReadField {
        /// The page.
        path: RelativePath,
        /// Why its field cannot be read.
        #[source]
        error: FieldError,
    },
    /// Preparing, locking or removing a cache file failed.
    #[error("cannot prepare the search index at {}", path::diagnostic(.path))]
    Cache {
        /// The folder or the file.
        path: PathBuf,
        /// The error of the step that failed.
        #[source]
        error: io::Error,
    },
    /// A passage database, snapshot or journal cannot be used.
    #[error("cannot use the passage index at {}", path::diagnostic(.path))]
    RetrievalFile {
        /// The file or directory that failed validation.
        path: PathBuf,
        /// Why the file was refused.
        #[source]
        error: RetrievalFileError,
    },
    /// The `.gitignore` of the cache folder cannot be written.
    #[error(transparent)]
    Gitignore(WriteAtomicError),
    /// The database or a file SQLite writes beside it has a link.
    #[error(
        "Refusing to modify a linked search database or journal at {CACHE}/{DATABASE}. \
         Link the cache folder instead."
    )]
    LinkedDatabase,
    /// SQLite can wait for a writer when it opens a FIFO as a journal.
    #[error("Cannot use {DATABASE}{suffix}: not a regular file.")]
    NotFile {
        /// The suffix of the file beside the database, empty for the database.
        suffix: &'static str,
    },
    /// The database cannot be identified as a wiki index.
    #[error(
        "Refusing to modify an unrecognized search database at {CACHE}/{DATABASE}. \
         Stop searches and move the database and its journals aside to rebuild."
    )]
    UnknownDatabase,
    /// A signature refers to a missing full-text row or a different page.
    #[error("The search index has a broken reference to a page.")]
    MissingDocument,
    /// SQLite fails on the index.
    #[error("cannot use the search index")]
    Index(#[from] rusqlite::Error),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(SearchError, ResolveNameError, Scope);
from_interruptible!(SearchError, WalkError, Walk);

impl SearchError {
    pub(crate) fn gitignore(error: WriteAtomicError) -> Self {
        match error {
            WriteAtomicError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Gitignore(error),
        }
    }
}

/// Returns up to `limit` matching pages, best first, breaking ties by path.
///
/// The default limit is [`DEFAULT_LIMIT`]. Search validates all settings
/// before resolving `name`, which scopes the results to a folder or to the
/// whole wiki when empty. Index pages are omitted because their link rows
/// repeat the names and descriptions of their children.
///
/// Search rereads pages whose signatures changed. A failed read keeps the
/// last indexed text and emits a notice unless the page is too large for
/// memory. Search retries a corrupt index once and builds a private temporary
/// index when the database is read-only.
///
/// # Errors
///
/// Invalid settings, scope and walk failures return [`SearchError::Settings`],
/// [`SearchError::Scope`] and [`SearchError::Walk`] respectively. A blank
/// query returns [`SearchError::EmptyQuery`] before opening the index. An
/// invalid FTS5 expression returns [`SearchError::InvalidQuery`] after refresh.
///
/// An oversized page returns [`SearchError::Read`] and an unreadable field
/// returns [`SearchError::ReadField`]. Cache and SQLite errors propagate.
/// Cancellation returns [`SearchError::Interrupted`]. Earlier notices remain
/// in the [`Run`] on failure.
pub fn search(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    context: Context<'_>,
) -> Run<Vec<Found>, SearchError> {
    search_with_options(
        listing,
        settings,
        query,
        name,
        limit,
        &SearchOptions::default(),
        context,
    )
}

/// Runs [`search`] with the supplied [`SearchOptions`].
///
/// With a date filter, the snippet comes from a matching passage in the
/// requested time range. A date in an unrelated section cannot qualify it.
///
/// # Errors
///
/// Returns the same errors and notices as [`search`].
pub fn search_with_options(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    options: &SearchOptions,
    context: Context<'_>,
) -> Run<Vec<Found>, SearchError> {
    with_search(
        listing,
        settings,
        query,
        name,
        context,
        |connection, root, scope| {
            let candidates = Candidates {
                connection,
                scope,
                limit: limit.unwrap_or(DEFAULT_LIMIT),
                options,
                context,
            };
            if options.time.is_empty() {
                return candidates.snippets(query);
            }
            let policy = settings.timestamp().map_err(SearchError::Settings)?;
            let report = candidates.extract(root, policy, query)?;
            Ok(report
                .hits
                .into_iter()
                .filter_map(|hit| {
                    let passage = hit.passages.first()?;
                    Some(Found {
                        path: hit.path,
                        score: hit.score,
                        snippet: snippet_text(&passage.text),
                    })
                })
                .collect())
        },
    )
}

/// Returns ranked evidence with byte and line coordinates in each source file.
///
/// # Errors
///
/// Returns the same errors and notices as [`search`].
pub fn search_evidence(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    options: &SearchOptions,
    context: Context<'_>,
) -> Run<EvidenceReport, SearchError> {
    with_search(
        listing,
        settings,
        query,
        name,
        context,
        |connection, root, scope| {
            let policy = settings.timestamp().map_err(SearchError::Settings)?;
            Candidates {
                connection,
                scope,
                limit: limit.unwrap_or(DEFAULT_LIMIT),
                options,
                context,
            }
            .extract(root, policy, query)
        },
    )
}

/// Checks FTS5 by matching a row in an in-memory database.
///
/// # Errors
///
/// Returns [`CheckFullTextError::OpenDatabase`] if the database cannot be
/// opened, [`CheckFullTextError::BuildTable`] if the table cannot be created
/// or filled, and [`CheckFullTextError::MatchRow`] if the query fails or
/// finds no rows.
pub fn check_full_text() -> Result<(), CheckFullTextError> {
    let connection = Connection::open_in_memory().map_err(CheckFullTextError::OpenDatabase)?;
    connection
        .execute_batch(
            "CREATE VIRTUAL TABLE page USING fts5(body);
            INSERT INTO page (body) VALUES ('a page of the wiki');",
        )
        .map_err(CheckFullTextError::BuildTable)?;
    connection
        .query_row("SELECT rowid FROM page WHERE page MATCH 'wiki'", (), |_| {
            Ok(())
        })
        .map_err(CheckFullTextError::MatchRow)
}

/// The failure of [`check_full_text`].
#[derive(Debug, thiserror::Error)]
pub enum CheckFullTextError {
    /// The in-memory database could not be opened.
    #[error("cannot open an in-memory database")]
    OpenDatabase(#[source] rusqlite::Error),
    /// The full-text table could not be made or filled.
    #[error("cannot build a full-text table")]
    BuildTable(#[source] rusqlite::Error),
    /// The query did not return the row it should match.
    #[error("cannot match a row of the full-text table")]
    MatchRow(#[source] rusqlite::Error),
}

/// Runs every page query in the same snapshot as its refresh, including
/// relaxed retries and queries that need extra highlights.
fn with_search<T>(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    context: Context<'_>,
    select: impl Fn(&Connection, &Path, &RelativePath) -> Result<T, SearchError>,
) -> Run<T, SearchError> {
    Run::collect(|notices| {
        settings.validate().map_err(SearchError::Settings)?;
        let scope = name::resolve_scope(listing, name, context, notices)?;
        let tree = listing.timed_walk(&RelativePath::root(), context, notices)?;
        let files = tree.markdown_pages();
        if text::strip(query.text).is_empty() {
            return Err(SearchError::EmptyQuery);
        }
        let root = listing.root();
        store::with_index(root, &files, context, notices, |snapshot| {
            select(snapshot, root, &scope)
        })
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
    fn snippets(&self, query: &Query<'_>) -> Result<Vec<Found>, SearchError> {
        let plan = MatchPlan::new(query, self.options.mode)?;
        let mut hits = if self.options.min_score.is_some() {
            self.filtered_snippets(query, &plan)?
        } else {
            let limit = self
                .limit
                .min(self.options.candidates.unwrap_or(self.limit));
            plan.execute(|expression, _| {
                rank(
                    self.connection,
                    expression,
                    self.scope,
                    limit,
                    self.options.snippet_tokens,
                )
            })?
        };
        for hit in &mut hits {
            self.context.check_interrupt()?;
            hit.snippet = snippet_text(&hit.snippet);
        }
        Ok(hits)
    }
}

fn snippet_text(snippet: &str) -> String {
    text::split(snippet).collect::<Vec<_>>().join(" ")
}

/// FTS5 numbers columns from zero. Column 4 is the page body.
fn snippet_sql(tokens: u32) -> String {
    let tokens = tokens.clamp(1, MAX_SNIPPET_TOKENS);
    format!("snippet(notes_fts, 4, '>>', '<<', '...', {tokens})")
}

/// Returns the best matches in scope, breaking ties by path.
fn rank(
    connection: &Connection,
    expression: &str,
    scope: &RelativePath,
    limit: NonZeroU64,
    snippet_tokens: u32,
) -> Result<Vec<Found>, SearchError> {
    // Rank rowids first. Computing snippets during the sort would build
    // them for pages that fall out of the top results.
    let mut ranked = "SELECT rowid FROM notes_fts WHERE notes_fts MATCH ?1".to_owned();
    let mut parameters = vec![Value::Text(expression.to_owned())];
    append_scope_filter(&mut ranked, &mut parameters, scope);
    // SQLite ranks lower BM25 values first. Resolve ties by path before
    // the limit, and reverse the sign only when reading the results.
    let order = format!(" ORDER BY bm25(notes_fts, {BM25_WEIGHTS}), path");
    ranked.push_str(&format!("{order} LIMIT ?"));
    parameters.push(Value::Integer(
        i64::try_from(limit.get()).unwrap_or(i64::MAX),
    ));
    // Unary `+` keeps the rowid test a filter on one scan. A lookup by
    // rowid would run the match again for every selected row.
    let snippet = snippet_sql(snippet_tokens);
    let sql = format!(
        "SELECT path, {snippet}, bm25(notes_fts, {BM25_WEIGHTS}) \
        FROM notes_fts WHERE notes_fts MATCH ?1 AND +rowid IN ({ranked}){order}"
    );
    let mut statement = connection.prepare(&sql)?;
    let rows = statement
        .query_map(params_from_iter(parameters), |row| {
            Ok(Found {
                path: row.get(0)?,
                snippet: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                score: -row.get::<_, f64>(2)?,
            })
        })
        .and_then(Iterator::collect);
    query::map_fts_query_error(rows, expression, schema::CREATE_TABLES)
}

/// Derives the same page metadata for search passages and match context.
pub(crate) fn page_meta(
    path: &str,
    frontmatter: Option<&Frontmatter>,
    policy: &TimestampPolicy,
) -> PageMeta {
    let title = resolve_display_title(path, frontmatter);
    let page_dates = extract_page_dates(frontmatter, &title, policy);
    PageMeta {
        title,
        event_date: page_dates.event_date,
        event_at: page_dates.event_at,
        created_at: page_dates.created_at,
        updated_at: page_dates.updated_at,
    }
}

/// Resolves a page's display title from frontmatter `title`/`name` or stem.
fn resolve_display_title(path: &str, frontmatter: Option<&Frontmatter>) -> String {
    if let Some(fm) = frontmatter {
        if let Ok(title) = fm.title()
            && !title.is_empty()
        {
            return title;
        }
        if let Ok(Some(name)) = fm.name()
            && !name.is_empty()
        {
            return name;
        }
    }
    PurePath::stem_of(path).to_owned()
}

/// Byte ranges in the joined title point to the indexed components even
/// when a name also occurs inside a longer title.
struct IndexedTitle {
    text: String,
    name: Range<usize>,
    title: Range<usize>,
}

/// Joins the stem, name and title once each. Equal fields share a range.
fn indexed_title(stem: &str, block: &Frontmatter) -> Result<IndexedTitle, FieldError> {
    let name = block.name()?.unwrap_or_default();
    let title = block.title()?;
    let mut text = stem.to_owned();
    let mut append = |part: &str| {
        if part.is_empty() || part == stem {
            return 0..part.len();
        }
        text.push(' ');
        let start = text.len();
        text.push_str(part);
        start..text.len()
    };
    let name_range = append(&name);
    let title_range = if title == name {
        name_range.clone()
    } else {
        append(&title)
    };
    Ok(IndexedTitle {
        text,
        name: name_range,
        title: title_range,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::notice::Notice;
    use crate::search::refresh::run as refresh;
    use crate::search::store::connect;

    /// Query the reader's own snapshot without refreshing it again.
    fn paths(snapshot: &Connection, expression: &str) -> Result<Vec<String>, SearchError> {
        let hits = rank(
            snapshot,
            expression,
            &RelativePath::root(),
            NonZeroU64::MAX,
            DEFAULT_SNIPPET_TOKENS,
        )?;
        Ok(hits.into_iter().map(|hit| hit.path).collect())
    }

    /// Checks that an older walk committing during a warm search cannot change its results.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a temporary page in a fresh tempdir"
    )]
    fn an_older_walk_cannot_remove_a_hit_during_ranking() -> anyhow::Result<()> {
        let running = AtomicBool::new(false);
        let context = Context::new(&running);
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut reader = connect(&root.join("index.db"))?;
        let mut writer = connect(&root.join("index.db"))?;
        let page = RelativePath::new("new.md")?;
        fs::write(root.join("new.md"), "walrus")?;
        let mut notices = Vec::new();
        refresh(&mut reader, root, &[&page], context, &mut notices, |_| {
            Ok(())
        })?;
        let hits = refresh(
            &mut reader,
            root,
            &[&page],
            context,
            &mut notices,
            |snapshot| {
                // The other search walked the wiki before new.md appeared.
                refresh(&mut writer, root, &[], context, &mut Vec::new(), |_| Ok(()))?;
                paths(snapshot, "walrus")
            },
        )?;
        assert_eq!(hits, ["new.md"]);
        assert!(paths(&writer, "walrus")?.is_empty());
        Ok(())
    }

    /// Checks that a writer failure frees the reader, preserves prior hits and publishes no partial notices.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes temporary pages in a fresh tempdir"
    )]
    fn a_failed_batch_rolls_back_the_refresh() -> anyhow::Result<()> {
        let running = AtomicBool::new(false);
        let context = Context::new(&running);
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut connection = connect(&root.join("index.db"))?;
        let mut notices = Vec::new();

        let old = RelativePath::new("old.md")?;
        fs::write(root.join("old.md"), "walrus")?;
        refresh(
            &mut connection,
            root,
            &[&old],
            context,
            &mut notices,
            |_| Ok(()),
        )?;
        // Enough batches that the reader can be waiting to send when the first write fails.
        let mut pages = vec![RelativePath::new("bad.md")?];
        fs::write(root.join("bad.md"), [0xff])?;
        for i in 0..770 {
            let path = format!("p{i:03}.md");
            fs::write(root.join(&path), "beluga")?;
            pages.push(RelativePath::new(path)?);
        }
        let files: Vec<_> = pages.iter().collect();
        let query = "walrus OR beluga";
        for path in ["p000.md", "p769.md"] {
            connection.execute_batch(&format!(
                "CREATE TEMP TRIGGER refuse BEFORE INSERT ON files WHEN NEW.path = '{path}'
                 BEGIN SELECT RAISE(ABORT, 'cannot insert'); END;"
            ))?;
            let failed = refresh(&mut connection, root, &files, context, &mut notices, |_| {
                Ok(())
            });
            assert!(matches!(failed, Err(SearchError::Index(_))), "{failed:?}");
            assert!(notices.is_empty(), "{notices:?}");
            assert_eq!(paths(&connection, query)?, ["old.md"]);
            connection.execute_batch("DROP TRIGGER refuse")?;
        }

        refresh(&mut connection, root, &files, context, &mut notices, |_| {
            Ok(())
        })?;
        let readable: Vec<_> = pages[1..].iter().map(RelativePath::as_str).collect();
        assert_eq!(paths(&connection, query)?, readable);
        assert!(matches!(notices.as_slice(), [Notice::ReadSkip { path }] if path == "bad.md"));
        Ok(())
    }
}
