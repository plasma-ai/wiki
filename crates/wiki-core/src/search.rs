//! The `search` operation, v1's `Wiki.search` with `wiki.core._search`: the
//! pages of a wiki that a full-text query finds, ranked, from an index kept
//! in the SQLite built into the binary.
//!
//! The index is a cache in the wiki's cache folder. Each search first brings
//! it level with the pages on disk using the same file signatures as the
//! counts cache, then ranks the pages the query matches by weighted BM25, with a
//! snippet of each one's body. The ranking and the snippets are FTS5's own,
//! so the index holds the same rows v1's does: the same fields of each page,
//! under the same tokenizer.
//!
//! The index is a file of 2.0's own, beside v1's `search.db`. The engine
//! never opens v1's index or the files of its write-ahead log, and v1 never
//! opens this one, so a search by either version leaves the other's index
//! as it was.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::num::NonZeroU64;
use std::num::NonZeroUsize;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::OnceLock;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use rusqlite::Connection;
use rusqlite::ErrorCode;
use rusqlite::OpenFlags;
use rusqlite::OptionalExtension as _;
use rusqlite::Transaction;
use rusqlite::TransactionBehavior;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use rustix::fs::Access;
use rustix::fs::access;
use rustix::io::Errno;
use wiki_format::ReadFieldError;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::cache::Signature;
use crate::context::Context;
use crate::context::Interrupted;
use crate::context::from_interruptible;
use crate::counts::CACHE;
use crate::counts::GITIGNORE;
use crate::evidence::EvidenceHit;
use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::choose_sentinels;
use crate::evidence::extract_body_passages;
use crate::evidence::locate_highlighted_spans;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::name;
use crate::name::ResolveNameError;
use crate::notice::Notice;
use crate::parallel;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::settings::CheckSettingsError;
use crate::settings::Settings;
use crate::temporal::TimeFilter;
use crate::temporal::extract_page_dates;
use crate::timing::Stage;
use crate::walk::Listing;
use crate::walk::WalkError;

/// The most pages a search returns where no limit is given, v1's
/// `DEFAULT_SEARCH_LIMIT`.
pub const DEFAULT_LIMIT: NonZeroU64 = NonZeroU64::new(10).expect("ten should not be zero");

/// The default number of tokens a snippet shows (v1 parity default).
pub const DEFAULT_SNIPPET_TOKENS: u32 = 12;

/// The maximum number of tokens SQLite FTS5's native `snippet()` accepts.
pub const MAX_SNIPPET_TOKENS: u32 = 64;

/// The file of the index, in the cache folder.
pub(crate) const DATABASE: &str = "search.v2.db";

/// The version of the index's tables and of what fills them. A change to the
/// columns, the tokenizer or the fields of a page changes it, so an index of
/// another version is dropped and filled again on the next search.
const SCHEMA_VERSION: &str = "7";

/// The signatures before version 4 did not hold the rowid.
const FILES_V3: &str = "CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, \
    size INTEGER NOT NULL)";

/// Versions 4 through 6 recorded only modification time and size.
const FILES_V4: &str = "CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, \
    size INTEGER NOT NULL, fts_rowid INTEGER)";

/// The schema objects an application declared, excluding automatic indexes.
const OBJECTS: &str = "SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL";

/// The tables of the index. SQLite adds the backing tables of `notes_fts`.
const CREATE_TABLES: &str = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
    CREATE TABLE files (
        path TEXT PRIMARY KEY,
        mtime_sec INTEGER NOT NULL, mtime_nsec INTEGER NOT NULL,
        ctime_sec INTEGER NOT NULL, ctime_nsec INTEGER NOT NULL,
        size INTEGER NOT NULL, dev INTEGER NOT NULL, ino INTEGER NOT NULL, fts_rowid INTEGER
    );
    CREATE VIRTUAL TABLE notes_fts USING fts5(
        title, desc, headings, tags, body, path UNINDEXED, folder UNINDEXED,
        tokenize=\"unicode61 remove_diacritics 2\", prefix=\"2 3\"
    );";

/// The same columns feed the warm check and the refresh under the write lock.
const SELECT_FILES: &str = "SELECT path, mtime_sec, mtime_nsec, ctime_sec, ctime_nsec, \
    size, dev, ino, fts_rowid FROM files";

/// The weights BM25 gives the fields, in the order of the table's columns:
/// title, desc, headings, tags and body. A page's name and description name
/// it, so each field outweighs the body's prose.
const BM25_WEIGHTS: &str = "10.0, 8.0, 4.0, 6.0, 1.0";

/// The marks a snippet puts around each term it matches.
const SNIPPET_START: &str = ">>";

/// See [`SNIPPET_START`].
const SNIPPET_END: &str = "<<";

/// The mark of the text a snippet leaves out.
const SNIPPET_ELLIPSIS: &str = "...";

/// The tokens of the body a snippet shows.
const SNIPPET_TOKENS: u32 = DEFAULT_SNIPPET_TOKENS;

/// Common English function words omitted from relaxed/disjunctive OR queries
/// whenever content terms remain. Negations (`not`, `no`, `never`, `without`)
/// and temporal prepositions (`before`, `after`, `since`, `until`, `between`)
/// are intentionally preserved.
const OR_STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "been", "being", "by", "can", "could", "did", "do",
    "does", "for", "from", "had", "has", "have", "he", "her", "him", "his", "how", "i", "if", "in",
    "into", "is", "it", "its", "me", "my", "of", "on", "or", "our", "she", "should", "so", "that",
    "the", "their", "them", "then", "there", "these", "they", "this", "to", "us", "was", "we",
    "were", "what", "when", "where", "which", "who", "why", "will", "with", "would", "you", "your",
];

/// How long a search waits for another's write lock on the index. A refill
/// after a change of version can hold the lock long, so a second search
/// waits for it rather than fail.
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// The suffixes of the index's own file and of its write-ahead log's.
const DATABASE_SUFFIXES: [&str; 3] = ["", "-wal", "-shm"];

/// SQLite's generic error code, which FTS5 gives a query it cannot parse
/// and a column the table does not have.
const SQLITE_ERROR: i32 = 1;

/// A heading of any level, with its text as group 1: the headings of a
/// body fill the field of the headings. v1 runs it on a page's body.
pub static HEADING: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        r"^#{1,6}\s+(.*)$",
        Flags {
            multiline: true,
            ..Flags::default()
        },
    )
    .expect("the gateway should compile the pattern of a heading")
});

/// What a search asks for.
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
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The page below the wiki's root, as spelled on disk.
    pub path: String,
    /// The part of the body that best shows the match, each run of white
    /// space one space, with each term found between `>>` and `<<`.
    pub snippet: String,
    /// How well the page matches: the higher, the better. It compares the
    /// pages of one search alone.
    pub score: f64,
}

/// How multi-term non-raw search queries are combined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QueryMode {
    /// Existing v1/v2 default: every term must match (implicit FTS5 AND).
    #[default]
    All,
    /// Try strict AND first; on zero hits, retry with stopword-filtered OR on
    /// the same already-refreshed index connection.
    Relaxed,
    /// Immediately run stopword-filtered OR across query terms.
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

/// Additional retrieval options for [`search_with_options`] and
/// [`search_evidence`], leaving [`Query`] and [`search`] unchanged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchOptions {
    /// Query term combination mode.
    pub mode: QueryMode,
    /// Tokens requested per FTS5 snippet / target passage window (`1..=64`).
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

/// The result of [`search_evidence`], carrying ranked evidence hits and
/// execution metadata for structured JSON and text rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct EvidenceReport {
    /// Ranked pages carrying metadata and extracted evidence passages.
    pub hits: Vec<EvidenceHit>,
    /// Number of internal BM25 candidates evaluated before final selection.
    pub candidates: usize,
    /// The query mode that actually produced the returned hits (`All` when
    /// `--relaxed` succeeded strictly, `Any` when `--relaxed` fell back).
    pub mode_used: QueryMode,
}

/// The failure of [`search`].
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    /// A block of the settings fails its check.
    #[error(transparent)]
    Settings(CheckSettingsError),
    /// The scope names no folder a search can read.
    #[error(transparent)]
    Scope(ResolveNameError),
    /// The walk of the wiki fails.
    #[error(transparent)]
    Walk(WalkError),
    /// The query holds no term, in v1's words.
    #[error("Please provide a non-empty query.")]
    EmptyQuery,
    /// FTS5 cannot run the query's expression, in v1's words, with SQLite's
    /// message.
    #[error("Invalid FTS5 query {}: {}", repr::py_repr(.expression), path::diagnostic(.message))]
    InvalidQuery {
        /// The expression.
        expression: String,
        /// Why FTS5 cannot run it.
        message: String,
    },
    /// A page is larger than memory holds, which v1 fails on as Python's
    /// `MemoryError`; any other page that cannot be read keeps its row.
    #[error(transparent)]
    Read(ReadError),
    /// A field of a page's frontmatter cannot be read.
    #[error("cannot read the frontmatter of {}", path::diagnostic(.path.as_str()))]
    ReadField {
        /// The page.
        path: RelativePath,
        /// Why its field cannot be read.
        #[source]
        error: ReadFieldError,
    },
    /// The cache folder cannot be made, or a file of the index cannot be
    /// removed.
    #[error("cannot prepare the search index at {}", path::diagnostic(.path))]
    Cache {
        /// The folder or the file.
        path: PathBuf,
        /// The error of the step that failed.
        #[source]
        error: io::Error,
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
    /// The database at the cache path belongs to another application.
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
    Index(#[source] rusqlite::Error),
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

from_interruptible!(SearchError, ResolveNameError, Scope);
from_interruptible!(SearchError, WalkError, Walk);

impl From<rusqlite::Error> for SearchError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Index(error)
    }
}

/// Returns the pages of the wiki `listing` lists that `query` finds, best
/// first, as v1's `search` does: at most `limit` of them, 10 where it is
/// `None`, and of pages that score the same, the first by path.
///
/// The settings are checked first, every block, and the scope `name`
/// resolves next, the whole wiki where it is empty. The index then takes
/// in every page of the wiki, whatever the scope, less the index pages,
/// whose rows of links repeat their children's names and descriptions. A
/// page whose file signature differs from what the index holds
/// is read again, and one that cannot be read keeps the row it had, with a
/// read-skip notice, unless it is larger than memory holds. Search rebuilds
/// a corrupt index once and uses a temporary index for a read-only cache file.
///
/// # Errors
///
/// Returns [`SearchError::Settings`] for a block that fails its check, the
/// errors of the scope and of the walk, [`SearchError::EmptyQuery`] for a
/// query with no term, [`SearchError::InvalidQuery`] for an expression FTS5
/// cannot run, [`SearchError::Read`] for a page larger than memory holds,
/// [`SearchError::ReadField`] for a block whose field cannot be read,
/// the errors of the cache folder and of the index, and
/// [`SearchError::Interrupted`] where `context` asks the run to stop. The
/// notices before the failure stay in the [`Run`].
pub fn search(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    context: Context<'_>,
) -> Run<Vec<Found>, SearchError> {
    let mut notices = Vec::new();
    let result = searched(listing, settings, query, name, limit, context, &mut notices);
    Run { result, notices }
}

/// Runs a full-text search as [`search`] does while applying opt-in retrieval
/// [`SearchOptions`] (`--relaxed`, `--any`, `--snippet-tokens`, `--candidates`,
/// `--min-score`, `--after`, `--before`).
///
/// When `options` equals [`SearchOptions::default()`], this produces identical
/// results to [`search`].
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
    if options == &SearchOptions::default() {
        return search(listing, settings, query, name, limit, context);
    }
    let mut notices = Vec::new();
    let result = searched_with_options(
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

/// Runs a full-text search and extracts rich, dated, multi-passage evidence
/// with original-file byte and physical-line coordinates.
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
    let mut notices = Vec::new();
    let result = searched_evidence(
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

/// Checks that the SQLite built into the binary has FTS5, the full-text
/// module the search index is built on.
///
/// The check makes a full-text table in an in-memory database and matches the
/// one row it holds, so it runs the module and does not only read a compile
/// option of the library.
///
/// # Errors
///
/// Returns [`CheckFullTextError::OpenDatabase`] when the in-memory database
/// cannot be opened, [`CheckFullTextError::BuildTable`] when the table cannot
/// be made or filled, which is the failure of a library built without the
/// module, and [`CheckFullTextError::MatchRow`] when the query fails or
/// matches no row.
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

// ------ helper classes

/// A row the ranking returns.
struct Ranked {
    /// The page below the wiki's root, as spelled on disk.
    path: String,
    /// FTS5's snippet of its body.
    snippet: String,
    /// Its weighted BM25, the lower the better.
    rank: f64,
}

/// A page's signature on disk or in the search index.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stat {
    /// The signature to compare against the index.
    Present(Signature),
    /// The page has gone since the walk or has no entry in the index.
    Gone,
    /// The page may still be present. Keep its row and try again next time.
    Failed,
}

/// A page present on disk, paired with its database reconciliation state
/// during [`refresh`].
#[derive(Debug, Clone, Copy)]
struct Present<'a> {
    /// The walked path relative to the wiki root.
    file: &'a RelativePath,
    /// Its current signature on disk.
    signature: Signature,
    /// Whether the `files` row already matches `signature`.
    unchanged: bool,
    /// The existing `notes_fts` rowid, where a read has succeeded.
    fts_rowid: Option<i64>,
}

/// The fields of a page, the columns of its row.
struct Fields {
    /// Its stem, and its frontmatter's name and title where each differs
    /// from those before it.
    title: String,
    /// Its frontmatter's description.
    desc: String,
    /// The text of each of its body's headings.
    headings: String,
    /// Its frontmatter's `tags` field, as written.
    tags: String,
    /// Full decoded page text, sliced at `body_start` to avoid a second full
    /// body copy during FTS5 ingestion.
    source: String,
    /// Byte offset where the body begins inside `source`.
    body_start: usize,
}

impl Fields {
    /// Returns the page's body slice.
    fn body(&self) -> &str {
        &self.source[self.body_start..]
    }
}

/// What a read of a page found.
enum Read {
    /// The page's fields.
    Fields(Fields),
    /// Nothing: the page is not UTF-8 or not a regular file, which it stays
    /// until it changes.
    Unreadable,
    /// Nothing, for now: the read failed, such as for a permission or a
    /// limit of open files, which can pass with no change to the page.
    Failed,
}

/// Whether the search index can serve a query.
#[derive(PartialEq, Eq)]
enum Schema {
    /// Every table is present and of the running version.
    Current,
    /// The database is empty or holds an incomplete or stale index.
    Rebuild,
    /// FTS5 needs its format version even to drop the index.
    MissingConfig,
}

/// The files SQLite would open at the cache path.
struct IndexFiles {
    /// The device and inode of the database, if it exists.
    database: Option<(u64, u64)>,
    /// Whether a journal holds changes that SQLite could apply.
    pending: bool,
    /// Whether the rollback journal holds data that must stay with the database.
    rollback: bool,
    /// Whether the database or its write-ahead log is read-only.
    readonly: bool,
}

// ------ helper functions

/// Runs the search as [`search`] does, and pushes each notice onto
/// `notices` as it is emitted.
fn searched(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<Found>, SearchError> {
    let (scope, tree) = prepare_walk(listing, settings, name, context, notices)?;
    let files = tree.markdown_pages();
    if text::strip(query.text).is_empty() {
        return Err(SearchError::EmptyQuery);
    }
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    let root = listing.root();
    let ranked = with_curable_index(root, &files, context, notices, |snapshot| {
        rank(snapshot, query, &scope, limit)
    })?;
    Ok(ranked
        .into_iter()
        .map(|row| Found {
            path: row.path,
            snippet: text::split(&row.snippet).collect::<Vec<_>>().join(" "),
            score: -row.rank,
        })
        .collect())
}

/// Runs [`search_with_options`] with opt-in query mode, snippet token width,
/// candidate pool depth, normalized score floor, and temporal bounds.
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading the public search_with_options parameters and notice buffer"
)]
fn searched_with_options(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    options: &SearchOptions,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<Found>, SearchError> {
    let (scope, tree) = prepare_walk(listing, settings, name, context, notices)?;
    let files = tree.markdown_pages();
    let plan = match_expressions(query, options.mode)?;
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    let snippet_tokens = options.snippet_tokens.clamp(1, MAX_SNIPPET_TOKENS);
    let needs_post_filter = options.min_score.is_some() || !options.time.is_empty();
    let candidate_limit = effective_candidate_limit(limit, options.candidates, needs_post_filter);
    let root = listing.root();

    let (rows, active_expression) =
        with_curable_index(root, &files, context, notices, |snapshot| {
            let (rows, expr, _) =
                execute_plan_ranked(snapshot, &plan, &scope, candidate_limit, snippet_tokens)?;
            Ok((rows, expr))
        })?;

    if !needs_post_filter {
        let take = usize::try_from(limit.get()).unwrap_or(usize::MAX);
        return Ok(rows
            .into_iter()
            .take(take)
            .map(|row| Found {
                path: row.path,
                snippet: text::split(&row.snippet).collect::<Vec<_>>().join(" "),
                score: -row.rank,
            })
            .collect());
    }

    // Apply normalized score floor and/or temporal filtering against candidates.
    let max_positive = rows.first().map_or(0.0, |row| (-row.rank).max(0.0));
    let query_terms = normalized_query_terms(query);
    let _ = active_expression;
    let take = usize::try_from(limit.get()).unwrap_or(usize::MAX);
    let mut found = Vec::with_capacity(take.min(rows.len()));
    for row in rows {
        context.check_interrupt()?;
        let positive = (-row.rank).max(0.0);
        let snippet = text::split(&row.snippet).collect::<Vec<_>>().join(" ");
        if let Some(floor) = options.min_score {
            let relative = if max_positive > 0.0 {
                positive / max_positive
            } else {
                0.0
            };
            let coverage = term_coverage(&query_terms, &snippet, &row.path);
            let normalized = 0.75 * relative + 0.25 * coverage;
            if normalized < floor {
                continue;
            }
        }
        if !options.time.is_empty() && !page_matches_time_filter(root, &row.path, options.time) {
            continue;
        }
        found.push(Found {
            path: row.path,
            snippet,
            score: -row.rank,
        });
        if found.len() >= take {
            break;
        }
    }
    Ok(found)
}

/// Runs [`search_evidence`] returning rich multi-passage evidence hits with
/// original-file byte/line spans, enclosing headings, and metadata.
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading the public search_evidence parameters and notice buffer"
)]
fn searched_evidence(
    listing: &mut Listing<'_>,
    settings: &Settings,
    query: &Query<'_>,
    name: &str,
    limit: Option<NonZeroU64>,
    options: &SearchOptions,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<EvidenceReport, SearchError> {
    let (scope, tree) = prepare_walk(listing, settings, name, context, notices)?;
    let files = tree.markdown_pages();
    let plan = match_expressions(query, options.mode)?;
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    let snippet_tokens = options.snippet_tokens.clamp(1, MAX_SNIPPET_TOKENS);
    let max_passages = options.passages.map_or(1, NonZeroUsize::get);
    let needs_pool = options.min_score.is_some() || !options.time.is_empty();
    let candidate_limit = effective_candidate_limit(limit, options.candidates, needs_pool);
    let root = listing.root();

    let max_positive_and_report = with_curable_index(root, &files, context, notices, |snapshot| {
        let EvidenceQueryOutput {
            candidates,
            highlights,
            active_expr,
            mode_used,
        } = execute_plan_evidence(snapshot, &plan, &scope, candidate_limit)?;

        let evaluated_count = candidates.len();
        if candidates.is_empty() {
            return Ok(EvidenceReport {
                hits: Vec::new(),
                candidates: 0,
                mode_used,
            });
        }

        let max_positive = candidates.first().map_or(0.0, |row| (-row.rank).max(0.0));
        let query_terms = normalized_query_terms(query);
        let take = usize::try_from(limit.get()).unwrap_or(usize::MAX);
        let mut hits = Vec::with_capacity(take.min(candidates.len()));

        for row in candidates {
            context.check_interrupt()?;
            let Some(hl) = highlights.get(&row.rowid) else {
                continue;
            };
            let Ok(raw_bytes) = read::read_page(root, Path::new(&row.path)) else {
                continue;
            };
            let Ok(line_map) = LineMap::from_raw_bytes(&raw_bytes) else {
                continue;
            };
            let (frontmatter, body) = wiki_format::parse_page(&line_map.text);
            let body_offset = line_map.text.len() - body.len();

            let title = resolve_display_title(&row.path, frontmatter.as_ref());
            let page_dates = extract_page_dates(frontmatter.as_ref(), &title);
            let meta = PageMeta {
                title,
                event_date: page_dates.event_date.clone(),
                event_at: page_dates.event_at,
                created_at: page_dates.created_at,
                updated_at: page_dates.updated_at,
            };

            // Check for ultra-rare sentinel collision with the page's text while
            // the refreshed snapshot transaction and index lock are still active.
            let (effective_hl, start_sentinel, end_sentinel) =
                if line_map.text.contains(DEFAULT_HL_START)
                    || line_map.text.contains(DEFAULT_HL_END)
                {
                    let (s, e) = choose_sentinels(&line_map.text);
                    let re_hl = fetch_single_highlight(snapshot, &active_expr, row.rowid, &s, &e)?;
                    (Cow::Owned(re_hl), Cow::Owned(s), Cow::Owned(e))
                } else {
                    (
                        Cow::Borrowed(hl),
                        Cow::Borrowed(DEFAULT_HL_START),
                        Cow::Borrowed(DEFAULT_HL_END),
                    )
                };

            let positive = (-row.rank).max(0.0);
            let relative = if max_positive > 0.0 {
                positive / max_positive
            } else {
                0.0
            };
            let coverage = highlight_term_coverage(
                &query_terms,
                &effective_hl,
                &start_sentinel,
                &end_sentinel,
            );
            let normalized_score = (0.75 * relative + 0.25 * coverage).clamp(0.0, 1.0);
            if let Some(floor) = options.min_score
                && normalized_score < floor
            {
                continue;
            }

            let mut passages = extract_body_passages(
                &line_map,
                body_offset,
                &effective_hl.body,
                &start_sentinel,
                &end_sentinel,
                max_passages,
                snippet_tokens,
                options.section,
                &page_dates,
            );

            // When the match occurred exclusively in metadata (title/desc/headings/tags),
            // identify the matching field explicitly instead of fabricating a body match.
            if passages.is_empty()
                && let Some(meta_passage) = build_metadata_passage(
                    &line_map,
                    &effective_hl,
                    &start_sentinel,
                    &end_sentinel,
                    &page_dates,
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
                path: row.path,
                score: positive,
                normalized_score,
                meta,
                passages,
            });
            if hits.len() >= take {
                break;
            }
        }

        Ok(EvidenceReport {
            hits,
            candidates: evaluated_count,
            mode_used,
        })
    })?;

    Ok(max_positive_and_report)
}

/// Validates settings, resolves the optional folder scope, and walks the wiki.
fn prepare_walk(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(RelativePath, crate::walk::Tree), SearchError> {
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
    Ok((scope, tree))
}

/// Runs a search query inside a refreshed index snapshot, retrying once after
/// safely discarding a curable corrupt index under an exclusive recovery lock.
fn with_curable_index<T>(
    root: &Path,
    files: &[&RelativePath],
    context: Context<'_>,
    notices: &mut Vec<Notice>,
    mut query: impl FnMut(&Connection) -> Result<T, SearchError>,
) -> Result<T, SearchError> {
    let cache = root.join(CACHE);
    fs::create_dir_all(&cache).map_err(|error| SearchError::Cache {
        path: cache.clone(),
        error,
    })?;
    let shared = lock_index(&cache, context, fs::File::try_lock_shared)?;
    let original = fs::symlink_metadata(cache.join(DATABASE)).ok();
    // Two first searches switching SQLite to WAL can both hold read locks.
    // SQLite then fails the upgrade without waiting. Serialize creation,
    // before a peer can see a journal beside an empty file.
    let lock = if original.as_ref().is_some_and(|file| file.len() > 0) {
        shared
    } else {
        drop(shared);
        lock_index(&cache, context, fs::File::try_lock)?
    };
    let mut run = || {
        let mut connection = open(&cache, context)?;
        refresh(&mut connection, root, files, context, notices, |snapshot| {
            query(snapshot)
        })
    };
    match run() {
        // Retry corruption once. A lock or a permissions failure never
        // justifies unlinking a database another search may be using.
        Err(error) if is_curable(&error) => {
            drop(lock);
            let _recovery = lock_index(&cache, context, fs::File::try_lock)?;
            if let Some(original) = original {
                discard(&cache, &original)?;
            }
            run()
        }
        other => other,
    }
}

/// Computes the internal candidate pool limit before post-filtering.
fn effective_candidate_limit(
    limit: NonZeroU64,
    explicit_candidates: Option<NonZeroU64>,
    needs_post_filter: bool,
) -> NonZeroU64 {
    let base = if needs_post_filter {
        limit.get().saturating_mul(5).max(50)
    } else {
        limit.get()
    };
    let desired = explicit_candidates.map_or(base, |c| c.get().max(limit.get()));
    NonZeroU64::new(desired).unwrap_or(limit)
}

/// Primary and optional fallback FTS5 query expressions for a [`QueryMode`].
struct MatchPlan {
    /// Primary FTS5 expression.
    primary: String,
    /// Mode label for `primary`.
    primary_mode: QueryMode,
    /// Optional fallback OR expression (populated only for [`QueryMode::Relaxed`]).
    fallback: Option<String>,
}

/// Builds the primary expression, its mode, and an optional fallback OR
/// expression for `query` under `mode` (shared with [`crate::retrieval`]).
pub(crate) fn build_match_expressions(
    query: &Query<'_>,
    mode: QueryMode,
) -> Result<(String, QueryMode, Option<String>), SearchError> {
    let plan = match_expressions(query, mode)?;
    Ok((plan.primary, plan.primary_mode, plan.fallback))
}

/// Builds the FTS5 expression plan for `query` under `mode`.
fn match_expressions(query: &Query<'_>, mode: QueryMode) -> Result<MatchPlan, SearchError> {
    if query.raw || mode == QueryMode::All {
        return Ok(MatchPlan {
            primary: match_expression(query)?,
            primary_mode: QueryMode::All,
            fallback: None,
        });
    }
    let disjunctive = match_or_expression(query)?;
    match mode {
        QueryMode::All => unreachable!("handled above"),
        QueryMode::Any => Ok(MatchPlan {
            primary: disjunctive,
            primary_mode: QueryMode::Any,
            fallback: None,
        }),
        QueryMode::Relaxed => {
            let strict = match_expression(query)?;
            let fallback = (disjunctive != strict).then_some(disjunctive);
            Ok(MatchPlan {
                primary: strict,
                primary_mode: QueryMode::All,
                fallback,
            })
        }
    }
}

/// Builds a stopword-filtered disjunctive (`OR`) FTS5 expression for `query`,
/// keeping deduplicated terms in first-occurrence order, preserving negations,
/// numbers, identifiers, and starred prefix terms, and applying `--tag` outside
/// the parenthesized OR group.
fn match_or_expression(query: &Query<'_>) -> Result<String, SearchError> {
    let quoted = |term: &str| format!("\"{}\"", term.replace('"', "\"\""));
    let terms: Vec<&str> = text::split(query.text).collect();
    if terms.is_empty() {
        return Err(SearchError::EmptyQuery);
    }
    let last_index = terms.len() - 1;

    // Collect deduplicated entries preserving first-occurrence order, marking
    // whether each term is a stopword (the starred prefix term is always kept).
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut ordered: Vec<(String, bool, bool)> = Vec::with_capacity(terms.len());
    for (idx, &term) in terms.iter().enumerate() {
        let is_prefix_term = query.prefix && idx == last_index;
        let lower = text::lower(term);
        if !is_prefix_term && !seen.insert(lower.clone()) {
            continue;
        }
        let is_stopword = !is_prefix_term && OR_STOPWORDS.binary_search(&lower.as_str()).is_ok();
        ordered.push((term.to_owned(), is_prefix_term, is_stopword));
    }

    let has_content = ordered.iter().any(|(_, _, is_stop)| !is_stop);
    let formatted: Vec<String> = ordered
        .into_iter()
        .filter(|(_, _, is_stop)| !has_content || !is_stop)
        .map(|(term, is_prefix_term, _)| {
            if is_prefix_term {
                quoted(&term) + "*"
            } else {
                quoted(&term)
            }
        })
        .collect();

    let mut expression = formatted.join(" OR ");
    if let Some(tag) = query.tag {
        expression = format!("({expression}) AND tags:{}", quoted(tag));
    }
    Ok(expression)
}

/// Default Private-Use-Area highlight sentinels used for batched `highlight()`.
const DEFAULT_HL_START: &str = "\u{E000}\u{00AB}";
/// Closing default PUA highlight sentinel.
const DEFAULT_HL_END: &str = "\u{00BB}\u{E001}";

/// Lightweight ranked rowid entry returned by candidate selection.
struct CandidateRow {
    /// FTS5 `rowid`.
    rowid: i64,
    /// Page path as spelled on disk.
    path: String,
    /// Weighted BM25 score (more negative is better).
    rank: f64,
}

/// Highlighted columns returned by a single batched `highlight()` query.
#[derive(Clone)]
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

/// Executes a [`MatchPlan`] against an already-refreshed SQLite connection,
/// retrying with `plan.fallback` only when the primary query succeeds with
/// zero hits.
fn execute_plan_ranked(
    connection: &Connection,
    plan: &MatchPlan,
    scope: &RelativePath,
    limit: NonZeroU64,
    snippet_tokens: u32,
) -> Result<(Vec<Ranked>, String, QueryMode), SearchError> {
    let rows = execute_ranked(connection, &plan.primary, scope, limit, snippet_tokens)?;
    if !rows.is_empty() {
        return Ok((rows, plan.primary.clone(), plan.primary_mode));
    }
    if let Some(fallback) = &plan.fallback {
        let rows = execute_ranked(connection, fallback, scope, limit, snippet_tokens)?;
        return Ok((rows, fallback.clone(), QueryMode::Any));
    }
    Ok((rows, plan.primary.clone(), plan.primary_mode))
}

/// Bundled output of [`execute_plan_evidence`].
struct EvidenceQueryOutput {
    /// Ranked candidate rows.
    candidates: Vec<CandidateRow>,
    /// Batched FTS5 highlighted columns keyed by `rowid`.
    highlights: HashMap<i64, HighlightedRow>,
    /// FTS5 expression that produced `candidates`.
    active_expr: String,
    /// Query mode that produced `candidates`.
    mode_used: QueryMode,
}

/// Executes a [`MatchPlan`] for rich evidence retrieval, fetching ranked
/// candidates and batched `highlight()` columns in two queries total.
fn execute_plan_evidence(
    connection: &Connection,
    plan: &MatchPlan,
    scope: &RelativePath,
    limit: NonZeroU64,
) -> Result<EvidenceQueryOutput, SearchError> {
    let mut active_expr = plan.primary.as_str();
    let mut mode_used = plan.primary_mode;
    let mut candidates = execute_candidate_rows(connection, active_expr, scope, limit)?;
    if candidates.is_empty()
        && let Some(fallback) = &plan.fallback
    {
        active_expr = fallback.as_str();
        mode_used = QueryMode::Any;
        candidates = execute_candidate_rows(connection, active_expr, scope, limit)?;
    }
    if candidates.is_empty() {
        return Ok(EvidenceQueryOutput {
            candidates,
            highlights: HashMap::new(),
            active_expr: active_expr.to_owned(),
            mode_used,
        });
    }
    let rowids: Vec<i64> = candidates.iter().map(|c| c.rowid).collect();
    let highlights = fetch_batched_highlights(
        connection,
        active_expr,
        &rowids,
        DEFAULT_HL_START,
        DEFAULT_HL_END,
    )?;
    Ok(EvidenceQueryOutput {
        candidates,
        highlights,
        active_expr: active_expr.to_owned(),
        mode_used,
    })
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
    map_fts_query_error(rows, expression)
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
    // Chunk rowid batches to stay well below SQLite's parameter ceiling.
    const HIGHLIGHT_BATCH: usize = 500;
    let mut out = HashMap::with_capacity(rowids.len());
    for chunk in rowids.chunks(HIGHLIGHT_BATCH) {
        let placeholders = (0..chunk.len())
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
        let mut parameters: Vec<Value> = Vec::with_capacity(3 + chunk.len());
        parameters.push(Value::Text(start_sentinel.to_owned()));
        parameters.push(Value::Text(end_sentinel.to_owned()));
        parameters.push(Value::Text(expression.to_owned()));
        for &id in chunk {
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
            for item in mapped {
                let (id, hl) = item?;
                out.insert(id, hl);
            }
            Ok(())
        })();
        map_fts_query_error(rows, expression)?;
    }
    Ok(out)
}

/// Fetches highlighted columns for a single `rowid` with custom collision-free
/// sentinels.
fn fetch_single_highlight(
    connection: &Connection,
    expression: &str,
    rowid: i64,
    start_sentinel: &str,
    end_sentinel: &str,
) -> Result<HighlightedRow, SearchError> {
    let mut map = fetch_batched_highlights(
        connection,
        expression,
        &[rowid],
        start_sentinel,
        end_sentinel,
    )?;
    Ok(map.remove(&rowid).unwrap_or(HighlightedRow {
        title: String::new(),
        desc: String::new(),
        headings: String::new(),
        tags: String::new(),
        body: String::new(),
    }))
}

/// Appends the optional folder-prefix scope predicate to a SQL query.
fn append_scope_filter(sql: &mut String, parameters: &mut Vec<Value>, scope: &RelativePath) {
    if !scope.is_root() {
        let folder = scope.as_str();
        let prefix = format!("{folder}/");
        sql.push_str(" AND (folder = ? OR substr(folder, 1, ?) = ?)");
        let length = i64::try_from(text::len(&prefix))
            .expect("the length of a folder's path should fit an i64");
        parameters.extend([
            Value::Text(folder.to_owned()),
            Value::Integer(length),
            Value::Text(prefix),
        ]);
    }
}

/// Translates FTS5 syntax errors (`SQLITE_ERROR`) into [`SearchError::InvalidQuery`]
/// only when FTS5 rejects the expression against a fresh empty index as well.
fn map_fts_query_error<T>(
    result: Result<T, rusqlite::Error>,
    expression: &str,
) -> Result<T, SearchError> {
    result.or_else(|error| {
        // SQLite also reports a broken index as SQLITE_ERROR. Blame the
        // expression only when FTS5 rejects it on a fresh index too.
        if error.sqlite_extended_error_code() == Some(SQLITE_ERROR) {
            check_expression(expression)?;
        }
        Err(SearchError::Index(error))
    })
}

/// Extracts lowercase non-stopword query terms for normalized coverage scoring.
fn normalized_query_terms(query: &Query<'_>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut terms = Vec::new();
    for raw in text::split(query.text) {
        let cleaned = text::lower(raw.trim_matches(|ch: char| !unicode::ALNUM.contains(ch)));
        if cleaned.is_empty() {
            continue;
        }
        if OR_STOPWORDS.binary_search(&cleaned.as_str()).is_ok() {
            continue;
        }
        if seen.insert(cleaned.clone()) {
            terms.push(cleaned);
        }
    }
    if terms.is_empty() {
        for raw in text::split(query.text) {
            let cleaned = text::lower(raw.trim_matches(|ch: char| !unicode::ALNUM.contains(ch)));
            if !cleaned.is_empty() && seen.insert(cleaned.clone()) {
                terms.push(cleaned);
            }
        }
    }
    terms
}

/// Estimates query-term coverage in `[0.0, 1.0]` from a classic snippet and path.
fn term_coverage(query_terms: &[String], snippet: &str, path: &str) -> f64 {
    if query_terms.is_empty() {
        return 0.0;
    }
    let hay = format!("{} {}", text::lower(path), text::lower(snippet));
    let matched = query_terms
        .iter()
        .filter(|term| hay.contains(term.as_str()))
        .count();
    let matched_f = f64::from(u32::try_from(matched).unwrap_or(u32::MAX));
    let total_f = f64::from(u32::try_from(query_terms.len()).unwrap_or(u32::MAX));
    matched_f / total_f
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

/// Resolves a page's display title from frontmatter `title`/`name` or stem.
fn resolve_display_title(path: &str, frontmatter: Option<&wiki_format::Frontmatter>) -> String {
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

/// Checks whether a page (or any of its dated headings) satisfies `time_filter`.
fn page_matches_time_filter(root: &Path, path: &str, time_filter: TimeFilter) -> bool {
    let Ok(raw) = read::read_page(root, Path::new(path)) else {
        return false;
    };
    let Ok(line_map) = LineMap::from_raw_bytes(&raw) else {
        return false;
    };
    let (frontmatter, _) = wiki_format::parse_page(&line_map.text);
    let title = resolve_display_title(path, frontmatter.as_ref());
    let dates = extract_page_dates(frontmatter.as_ref(), &title);
    if time_filter.matches(dates.event_at.or(dates.created_at)) {
        return true;
    }
    line_map
        .headings
        .iter()
        .filter_map(|h| h.date.as_ref().map(|(_, ts)| *ts))
        .any(|ts| time_filter.matches(Some(ts)))
}

/// Builds an explicit metadata-only passage when an FTS5 hit matched only
/// `title`, `desc`, `headings`, or `tags` rather than `body`.
fn build_metadata_passage(
    line_map: &LineMap,
    hl: &HighlightedRow,
    start_sentinel: &str,
    end_sentinel: &str,
    page_dates: &crate::temporal::PageDates,
) -> Option<Passage> {
    let candidates = [
        ("title", &hl.title),
        ("desc", &hl.desc),
        ("headings", &hl.headings),
        ("tags", &hl.tags),
    ];
    for (field_name, field_hl) in candidates {
        if !locate_highlighted_spans(field_hl, start_sentinel, end_sentinel).is_empty() {
            let plain = field_hl
                .replace(start_sentinel, "")
                .replace(end_sentinel, "");
            let span = line_map.lines.first().map_or(
                SourceSpan {
                    byte_start: 0,
                    byte_end: 0,
                    line_start: 1,
                    line_end: 1,
                },
                |first| SourceSpan {
                    byte_start: first.raw_start,
                    byte_end: first.raw_end,
                    line_start: first.number,
                    line_end: first.number,
                },
            );
            return Some(Passage {
                span,
                heading: None,
                heading_line: None,
                event_date: page_dates.event_date.clone(),
                event_at: page_dates.event_at,
                text: plain,
                match_field: Some(field_name.to_owned()),
                role: None,
                resolved_dates: Vec::new(),
            });
        }
    }
    None
}

/// Returns the FTS5 expression of `query`, as v1's `_build_match_expression`
/// builds it: each term quoted, so FTS5 reads it as a word and no operator,
/// and the last starred under `prefix`; a raw query as written, less the
/// white space around it; and either one with the tag after an `AND`.
///
/// # Errors
///
/// Returns [`SearchError::InvalidQuery`] for a malformed raw query paired
/// with a tag, or [`SearchError::Index`] if the check itself fails.
fn match_expression(query: &Query<'_>) -> Result<String, SearchError> {
    let quoted = |term: &str| format!("\"{}\"", term.replace('"', "\"\""));
    let mut expression = if query.raw {
        let expression = text::strip(query.text);
        // Check the raw expression on its own. Wrapping `a) OR (b` would
        // balance its parentheses and leave `a` outside the tag filter.
        if query.tag.is_some() {
            check_expression(expression)?;
        }
        expression.to_owned()
    } else {
        let terms: Vec<&str> = text::split(query.text).collect();
        let (last, rest) = terms
            .split_last()
            .expect("a non-blank query should hold a term");
        // The terms are all required, so a term given twice is kept once,
        // where first given; a starred last term is wider than its twin, so
        // it is kept beside it.
        let kept = if query.prefix { rest } else { &terms[..] };
        let mut seen = BTreeSet::new();
        let mut quoted_terms: Vec<String> = kept
            .iter()
            .filter(|term| seen.insert(**term))
            .map(|term| quoted(term))
            .collect();
        if query.prefix {
            quoted_terms.push(quoted(last) + "*");
        }
        quoted_terms.join(" ")
    };
    if let Some(tag) = query.tag {
        expression = format!("({expression}) AND tags:{}", quoted(tag));
    }
    Ok(expression)
}

/// A missing full-text row referenced by a signature is damage too.
/// A lock or a disk fault leaves the index in place.
fn is_curable(error: &SearchError) -> bool {
    match error {
        SearchError::MissingDocument => true,
        SearchError::Index(error) => matches!(
            error.sqlite_error_code(),
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
        ),
        _ => false,
    }
}

/// Returns the pages `query` matches within `scope` in the snapshot the
/// refresh checked or filled, best first, at most `limit` of them.
fn rank(
    connection: &Connection,
    query: &Query<'_>,
    scope: &RelativePath,
    limit: NonZeroU64,
) -> Result<Vec<Ranked>, SearchError> {
    let expression = match_expression(query)?;
    execute_ranked(connection, &expression, scope, limit, SNIPPET_TOKENS)
}

/// Runs one ranked FTS5 query against an already-refreshed `connection`,
/// building `snippet()` only for the winning `limit` rowids.
fn execute_ranked(
    connection: &Connection,
    expression: &str,
    scope: &RelativePath,
    limit: NonZeroU64,
    snippet_tokens: u32,
) -> Result<Vec<Ranked>, SearchError> {
    // The ranking selects rowids alone: SQLite builds a result column for
    // each row that enters the best set as it scans, so a snippet chosen
    // there would be built for rows that drop out of it.
    let mut ranked = "SELECT rowid FROM notes_fts WHERE notes_fts MATCH ?1".to_owned();
    let mut parameters = vec![Value::Text(expression.to_owned())];
    append_scope_filter(&mut ranked, &mut parameters, scope);
    // Pages that score the same are ordered by path, so a limit cuts the
    // same pages whatever order the index stored them in.
    let order = format!(" ORDER BY bm25(notes_fts, {BM25_WEIGHTS}), path");
    ranked.push_str(&format!("{order} LIMIT ?"));
    parameters.push(Value::Integer(
        i64::try_from(limit.get()).unwrap_or(i64::MAX),
    ));
    // The unary `+` keeps the test of the rowid a filter of one scan of the
    // match, where a lookup by rowid would run the match once per row.
    let sql = format!(
        "SELECT path, snippet(notes_fts, 4, '{SNIPPET_START}', '{SNIPPET_END}', \
        '{SNIPPET_ELLIPSIS}', {snippet_tokens}), bm25(notes_fts, {BM25_WEIGHTS}) \
        FROM notes_fts WHERE notes_fts MATCH ?1 AND +rowid IN ({ranked}){order}"
    );
    let mut statement = connection.prepare(&sql)?;
    let rows = (|| {
        let rows = statement.query_map(params_from_iter(parameters), |row| {
            Ok(Ranked {
                path: row.get(0)?,
                snippet: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                rank: row.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
    })();
    map_fts_query_error(rows, expression)
}

/// Checks the syntax against the same columns in an empty index, so FTS5
/// parses the expression without searching the wiki again.
fn check_expression(expression: &str) -> Result<(), SearchError> {
    let probe = Connection::open_in_memory()?;
    probe.execute_batch(CREATE_TABLES)?;
    match probe.query_row(
        "SELECT EXISTS(SELECT 1 FROM notes_fts WHERE notes_fts MATCH ?)",
        (expression,),
        |_| Ok(()),
    ) {
        Err(rusqlite::Error::SqliteFailure(failure, message))
            if failure.extended_code == SQLITE_ERROR =>
        {
            Err(SearchError::InvalidQuery {
                expression: expression.to_owned(),
                message: message.unwrap_or_else(|| failure.to_string()),
            })
        }
        result => result.map_err(SearchError::Index),
    }
}

/// Searches share the directory lock until SQLite closes. Creation and
/// recovery take it exclusively so a peer cannot open a half-replaced set.
pub(crate) fn lock_index(
    cache: &Path,
    context: Context<'_>,
    acquire: fn(&fs::File) -> Result<(), fs::TryLockError>,
) -> Result<fs::File, SearchError> {
    let failure = |error| SearchError::Cache {
        path: cache.to_path_buf(),
        error,
    };
    let directory = fs::File::open(cache).map_err(failure)?;
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        context.check_interrupt()?;
        match acquire(&directory) {
            Ok(()) => return Ok(directory),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(failure(error.into())),
        }
    }
}

/// Opens the index in `cache`, writing the cache folder's
/// `.gitignore` where it is missing.
///
/// A read-only log may still have a live writer. Use a private temporary
/// database for this query rather than unlinking the index.
fn open(cache: &Path, context: Context<'_>) -> Result<Connection, SearchError> {
    let files = check_files(cache)?;
    if files.pending || (files.readonly && files.database.is_some()) {
        // Closing the last writable handle can copy a pending log back
        // into the database, even if our only statements were reads.
        let mut connection =
            Connection::open_with_flags(cache.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        if files.readonly {
            // A damaged local header need not prevent a temporary rebuild.
            // The directory may be writable even when the index is not.
            check_recovery(cache, &mut connection)?;
        } else {
            schema(&connection.transaction()?)?;
        }
    }
    let gitignore = cache.join(".gitignore");
    if !gitignore.exists() {
        filesystem::write_atomic(&gitignore, GITIGNORE.as_bytes(), context).map_err(|error| {
            match error {
                WriteAtomicError::Interrupted(interrupted) => SearchError::Interrupted(interrupted),
                error => SearchError::Gitignore(error),
            }
        })?;
    }
    if files.readonly {
        return Ok(Connection::open("")?);
    }
    connect(&cache.join(DATABASE))
}

/// Refuses links to individual files: SQLite writes the database and its
/// journals as one unit, deriving the journal paths from the database's.
/// Opening an empty database can delete an orphan journal, so refuse any
/// data in a companion file without a database to identify it.
fn check_files(cache: &Path) -> Result<IndexFiles, SearchError> {
    let mut database = None;
    let mut empty = true;
    let mut pending = false;
    let mut rollback = false;
    let mut companion = false;
    let mut readonly = false;
    // Sample the database last. A peer creating it can publish a journal
    // between probes of an absent database and its companions.
    for suffix in DATABASE_SUFFIXES.into_iter().chain(["-journal"]).rev() {
        let path = cache.join(format!("{DATABASE}{suffix}"));
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(SearchError::Cache { path, error }),
        };
        if metadata.is_symlink() || metadata.is_file() && metadata.nlink() > 1 {
            return Err(SearchError::LinkedDatabase);
        }
        if !metadata.is_file() {
            return Err(SearchError::NotFile { suffix });
        }
        // Mode bits alone cannot tell whether this user may write. A
        // separate open and close could release SQLite's process locks.
        readonly |= suffix != "-journal"
            && matches!(
                access(&path, Access::WRITE_OK),
                Err(Errno::ACCESS | Errno::ROFS)
            );
        if suffix.is_empty() {
            database = Some((metadata.dev(), metadata.ino()));
            empty = metadata.len() == 0;
        } else if metadata.len() != 0 {
            companion = true;
            pending |= suffix != "-shm";
            rollback |= suffix == "-journal";
        }
    }
    if empty && companion {
        return Err(SearchError::UnknownDatabase);
    }
    Ok(IndexFiles {
        database,
        pending,
        rollback,
        readonly,
    })
}

/// Checks that the database belongs to the wiki or has an unreadable
/// header at the wiki's own cache path. A corrupt catalog cannot identify
/// our index, so leave the files in place if the catalog is unreadable.
fn check_recovery(cache: &Path, connection: &mut Connection) -> Result<(), SearchError> {
    match schema(&connection.transaction()?) {
        Err(SearchError::Index(error))
            if error.sqlite_error_code() == Some(ErrorCode::NotADatabase)
                && !cache.is_symlink()
                && !cache.parent().is_some_and(Path::is_symlink) =>
        {
            Ok(())
        }
        Err(error) if is_curable(&error) => Err(SearchError::UnknownDatabase),
        result => result.map(|_| ()),
    }
}

/// Removes the index in the cache folder `cache`, with the files of its
/// write-ahead log. Never leave a rollback journal without its database.
fn discard(cache: &Path, original: &fs::Metadata) -> Result<(), SearchError> {
    // A peer may already have rebuilt the database we failed to read.
    let before = Some((original.dev(), original.ino()));
    if check_files(cache)?.database != before {
        return Ok(());
    }
    {
        let path = cache.join(DATABASE);
        let mut connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        check_recovery(cache, &mut connection)?;
    }
    let files = check_files(cache)?;
    if files.database != before || files.readonly || files.rollback {
        return Err(SearchError::UnknownDatabase);
    }
    for suffix in DATABASE_SUFFIXES.into_iter().rev() {
        let path = cache.join(format!("{DATABASE}{suffix}"));
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(SearchError::Cache { path, error });
            }
            _ => {}
        }
    }
    Ok(())
}

/// Opens the index at `path` in write-ahead logging, waiting out another
/// search's lock. Changing the journal mode writes the database header,
/// so check the schema first even before the refresh transaction.
fn connect(path: &Path) -> Result<Connection, SearchError> {
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let mode: String = connection.query_row("PRAGMA journal_mode", (), |row| row.get(0))?;
    if mode != "wal" {
        schema(&connection.transaction()?)?;
        connection.execute_batch("PRAGMA page_size=8192;")?;
        connection.query_row("PRAGMA journal_mode=WAL", (), |_| Ok(()))?;
    }
    connection.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;")?;
    Ok(connection)
}

/// Returns the table definitions SQLite itself records, including the
/// backing tables FTS5 creates and drops along with `notes_fts`.
fn index_tables() -> Result<&'static HashMap<String, String>, rusqlite::Error> {
    static TABLES: OnceLock<HashMap<String, String>> = OnceLock::new();
    if let Some(tables) = TABLES.get() {
        return Ok(tables);
    }
    let connection = Connection::open_in_memory()?;
    connection.execute_batch(CREATE_TABLES)?;
    let mut statement = connection.prepare(OBJECTS)?;
    let tables = statement
        .query_map((), |row| {
            Ok((row.get(0)?, definition(&row.get::<_, String>(1)?)))
        })?
        .collect::<Result<_, _>>()?;
    Ok(TABLES.get_or_init(|| tables))
}

/// Ignores the line breaks and indentation of the table definitions.
fn definition(sql: &str) -> String {
    sql.split([' ', '\n'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .replace("( ", "(")
        .replace(" )", ")")
}

/// Identifies the index before any write. A version or a table name alone
/// can belong to another application. Require our full-text table or our
/// versioned signatures, and refuse any objects the index does not own.
fn schema(connection: &Transaction<'_>) -> Result<Schema, SearchError> {
    let marked: bool = connection.query_row(
        "SELECT application_id != 0 OR user_version != 0 \
        FROM pragma_application_id, pragma_user_version",
        (),
        |row| row.get(0),
    )?;
    if marked {
        return Err(SearchError::UnknownDatabase);
    }
    let expected = index_tables()?;
    let mut tables = BTreeSet::new();
    let mut legacy = None;
    let mut statement = connection.prepare(OBJECTS)?;
    let mut rows = statement.query(())?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let sql = definition(&row.get::<_, String>(1)?);
        if name == "files" && matches!(sql.as_str(), FILES_V3 | FILES_V4) {
            legacy = Some(sql);
        } else if expected.get(&name) != Some(&sql) {
            return Err(SearchError::UnknownDatabase);
        }
        tables.insert(name);
    }
    if tables.is_empty() {
        return Ok(Schema::Rebuild);
    }
    let version = if tables.contains("meta") {
        match connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key IS NOT 'schema_version'), \
            (SELECT value FROM meta WHERE key = 'schema_version')",
            (),
            |row| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?)),
        ) {
            Ok((true, _)) => return Err(SearchError::UnknownDatabase),
            Ok((false, version)) => version,
            // A damaged page may leave the catalog intact but `meta`
            // unreadable. The full-text table can still identify the index.
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseCorrupt) => None,
            Err(error) => return Err(error.into()),
        }
    } else {
        None
    };
    let version = version.as_deref();
    if !tables.contains("notes_fts") {
        let known = matches!(
            (legacy.as_deref(), version),
            (Some(FILES_V3), Some("3"))
                | (Some(FILES_V4), Some("4" | "5" | "6"))
                | (None, Some(SCHEMA_VERSION))
        );
        if !tables.contains("files") || !known {
            return Err(SearchError::UnknownDatabase);
        }
    } else if !tables.contains("notes_fts_config") {
        return Ok(Schema::MissingConfig);
    } else {
        // SQLite decides which versions it can read. Only repair an
        // absent row, matching its key as FTS5 does.
        match connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM notes_fts_config WHERE k = 'version' COLLATE NOCASE)",
            (),
            |row| row.get(0),
        ) {
            Ok(false) => return Ok(Schema::MissingConfig),
            Ok(true) => {}
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseCorrupt) => {
                return Ok(Schema::Rebuild);
            }
            Err(error) => return Err(error.into()),
        }
    }
    if tables.len() == expected.len() && legacy.is_none() && version == Some(SCHEMA_VERSION) {
        Ok(Schema::Current)
    } else {
        Ok(Schema::Rebuild)
    }
}

/// Reads one row of [`SELECT_FILES`]. SQLite integers are signed, so keep
/// the bits of unsigned file metadata intact in both directions.
fn file_row<'a>(row: &'a rusqlite::Row<'_>) -> rusqlite::Result<(&'a str, Signature, Option<i64>)> {
    let path = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
    let signature = Signature {
        mtime: (row.get(1)?, row.get(2)?),
        ctime: (row.get(3)?, row.get(4)?),
        size: row.get::<_, i64>(5)?.cast_unsigned(),
        dev: row.get::<_, i64>(6)?.cast_unsigned(),
        ino: row.get::<_, i64>(7)?.cast_unsigned(),
    };
    Ok((path, signature, row.get(8)?))
}

/// Loads the cached signatures in walk order. A broken index or a path
/// outside the walk needs a refresh regardless of the signatures.
fn cached_signatures(
    connection: &Transaction<'_>,
    files: &[&RelativePath],
    context: Context<'_>,
) -> Result<Option<Vec<Stat>>, SearchError> {
    context.check_interrupt()?;
    if schema(connection)? != Schema::Current {
        return Ok(None);
    }
    let positions: HashMap<_, _> = files
        .iter()
        .enumerate()
        .map(|(i, file)| (file.as_str(), i))
        .collect();
    let mut cached = vec![Stat::Gone; files.len()];
    let mut statement = connection.prepare(SELECT_FILES)?;
    let mut rows = statement.query(())?;
    let mut documents = 0;
    while let Some(row) = rows.next()? {
        context.check_interrupt()?;
        let (path, signature, rowid) = file_row(row)?;
        let Some(&i) = positions.get(path) else {
            return Ok(None);
        };
        cached[i] = Stat::Present(signature);
        documents += i64::from(rowid.is_some());
    }
    Ok((documents == document_count(connection)?).then_some(cached))
}

/// FTS5 keeps one document size per searchable page. A lost signature
/// would leave a duplicate on refresh, and a lost document a silent miss.
fn document_count(connection: &Connection) -> rusqlite::Result<i64> {
    connection.query_row("SELECT count(*) FROM notes_fts_docsize", (), |row| {
        row.get(0)
    })
}

/// Brings the index level with `files` below the wiki's root `root` and
/// runs `query` in the same transaction. The rows of pages gone are dropped,
/// and each page whose signature changed is read again, in path order.
///
/// Warm queries whose files match the index return after a read-only check
/// without taking a write lock. Otherwise the write lock is taken first, so
/// two searches that refresh at once take turns. A page that cannot be read
/// keeps the row it had, with a read-skip notice. One never indexed that is
/// not UTF-8 or not a regular file is recorded with no row, so it is not
/// read again until it changes; one whose read failed otherwise is not
/// recorded, so the next search reads it again, since a read can fail
/// transiently without a change to the file. A page larger than memory
/// holds fails the refresh.
fn refresh<T>(
    connection: &mut Connection,
    root: &Path,
    files: &[&RelativePath],
    context: Context<'_>,
    notices: &mut Vec<Notice>,
    query: impl FnOnce(&Connection) -> Result<T, SearchError>,
) -> Result<T, SearchError> {
    let inspect = |path: &mut PathBuf, file: &&RelativePath| {
        path.clear();
        path.push(root);
        path.push(file.as_str());
        let stat = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => {
                Stat::Present(Signature::from_metadata(&metadata))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Stat::Gone,
            Ok(_) | Err(_) => Stat::Failed,
        };
        Ok::<_, Interrupted>(stat)
    };
    // Read the signatures from one snapshot while the workers stat the
    // same paths. Only the calling thread touches the SQLite connection.
    let snapshot = connection.transaction()?;
    let mut stats = Vec::new();
    let cached = rayon::in_place_scope(|scope| {
        scope.spawn(|_| {
            stats = parallel::map_with_scratch(files, context, PathBuf::new, inspect);
        });
        cached_signatures(&snapshot, files, context)
    });
    let stats = stats.into_iter().collect::<Result<Vec<_>, _>>()?;
    let mut skipped = BTreeSet::new();
    for (file, stat) in files.iter().zip(&stats) {
        if *stat == Stat::Failed {
            skipped.insert(file.as_str());
        }
    }
    // The writer would also keep the previous entry after a failed stat.
    let current = cached?.is_some_and(|cached| {
        cached
            .into_iter()
            .zip(&stats)
            .all(|(old, &new)| new == Stat::Failed || old == new)
    });
    let transaction = if current {
        snapshot
    } else {
        drop(snapshot);
        // Keep the walk's spelling. Two paths of one name in NFC may name
        // distinct pages or even belong to distinct scopes.
        let mut present = HashMap::with_capacity(stats.len());
        for (&file, stat) in files.iter().zip(stats) {
            if let Stat::Present(signature) = stat {
                present.insert(
                    file.as_str(),
                    Present {
                        file,
                        signature,
                        unchanged: false,
                        fts_rowid: None,
                    },
                );
            }
        }
        // A writer may hold the lock for an entire rebuild. Give SQLite short
        // waits so an interrupt can stop the refresh before the full timeout.
        let deadline = Instant::now() + BUSY_TIMEOUT;
        connection.busy_timeout(Duration::from_millis(50))?;
        let transaction = loop {
            context.check_interrupt()?;
            match connection.transaction_with_behavior(TransactionBehavior::Immediate) {
                Err(error)
                    if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                        && Instant::now() < deadline =>
                {
                    continue;
                }
                result => break result?,
            }
        };
        transaction.busy_timeout(BUSY_TIMEOUT)?;
        refresh_changes(&transaction, root, &mut present, context, &mut skipped)?;
        transaction
    };
    // Another writer may have an older walk. Keep this snapshot through
    // ranking, and commit a successful refresh even for an invalid query.
    let result = query(&transaction);
    transaction.commit()?;
    notices.extend(skipped.into_iter().map(|path| Notice::ReadSkip {
        path: path.to_owned(),
    }));
    result
}

/// Rechecks the index under its write lock and applies all changes together.
fn refresh_changes<'a>(
    transaction: &Transaction<'_>,
    root: &Path,
    present: &mut HashMap<&'a str, Present<'a>>,
    context: Context<'_>,
    skipped: &mut BTreeSet<&'a str>,
) -> Result<(), SearchError> {
    ensure_schema(transaction)?;
    let mut removed: Vec<(String, Option<i64>)> = Vec::new();
    let mut existing_rows = 0_usize;
    {
        let mut statement = transaction.prepare(SELECT_FILES)?;
        let mut rows = statement.query(())?;
        while let Some(row) = rows.next()? {
            context.check_interrupt()?;
            existing_rows += 1;
            let (path, signature, fts_rowid) = file_row(row)?;
            if let Some(entry) = present.get_mut(path) {
                entry.fts_rowid = fts_rowid;
                if entry.signature == signature {
                    entry.unchanged = true;
                }
            } else if !skipped.contains(path) {
                removed.push((path.to_owned(), fts_rowid));
            }
        }
    }
    let mut changed: Vec<&str> = present
        .iter()
        .filter(|(_, entry)| !entry.unchanged)
        .map(|(&path, _)| path)
        .collect();
    changed.sort_unstable();

    let changed_bytes = changed.iter().fold(0_u64, |acc, path| {
        acc.saturating_add(present[*path].signature.size)
    });
    let (cache_kib, hashsize_bytes, batch_size, queue_depth) = if changed_bytes >= 128 * 1024 * 1024
    {
        (Some(32_768_u32), Some(33_554_432_u32), 512_usize, 2_usize)
    } else if changed_bytes >= 32 * 1024 * 1024 {
        (Some(16_384_u32), Some(16_777_216_u32), 512_usize, 2_usize)
    } else if changed_bytes >= 8 * 1024 * 1024 {
        (Some(4_096_u32), Some(4_194_304_u32), 256_usize, 1_usize)
    } else {
        (None, None, 256_usize, 1_usize)
    };
    if let Some(kib) = cache_kib {
        transaction.execute_batch(&format!("PRAGMA cache_size=-{kib};"))?;
    }
    let hashsize = hashsize_bytes.unwrap_or(1_048_576);

    if !removed.is_empty() {
        removed.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        let mut delete_fts =
            transaction.prepare("DELETE FROM notes_fts WHERE rowid = ? AND path = ?")?;
        let mut delete_file = transaction.prepare("DELETE FROM files WHERE path = ?")?;
        for (path, rowid) in &removed {
            context.check_interrupt()?;
            if let Some(rowid) = rowid
                && delete_fts.execute((*rowid, path))? == 0
            {
                return Err(SearchError::MissingDocument);
            }
            delete_file.execute((path.as_str(),))?;
        }
    }

    // The pages are read in parallel, and their rows written in path order,
    // so the rows and the notices come out the same on every run. For large
    // refreshes, pipeline bounded batches from Rayon into the single SQLite
    // writer to cap peak RSS and overlap extraction with FTS5 indexing.
    let read_one = |path: &&str| -> Result<Read, SearchError> {
        let entry = present[*path];
        match read::read_text(root, entry.file) {
            Ok(text) => {
                fields(entry.file, text)
                    .map(Read::Fields)
                    .map_err(|error| SearchError::ReadField {
                        path: entry.file.clone(),
                        error,
                    })
            }
            Err(ReadError::Os { path, error }) if error.kind() == io::ErrorKind::OutOfMemory => {
                Err(SearchError::Read(ReadError::Os { path, error }))
            }
            Err(
                ReadError::Decode { .. } | ReadError::NotFile { .. } | ReadError::IndexLink { .. },
            ) => Ok(Read::Unreadable),
            Err(ReadError::Os { .. }) => Ok(Read::Failed),
        }
    };

    if !changed.is_empty() {
        let configure = (existing_rows == 0 || hashsize_bytes.is_some()).then_some(hashsize);
        let mut statements = WriteStatements::prepare(transaction, configure)?;
        let read = |paths: &[&str]| {
            context.time(|| Stage::Read, || parallel::map(paths, context, read_one))
        };
        let mut write = |paths: &[&'a str], reads| {
            context.check_interrupt()?;
            write_batch_stmts(transaction, &mut statements, present, paths, reads, skipped)
        };
        // Give each batch the same source-byte budget as the FTS5 hash.
        // Read a larger page alone, without queuing other large pages.
        let (batches, oversized) = page_batches(&changed, present, batch_size, u64::from(hashsize));
        // The writer must never block a pool worker waiting for another
        // worker in the same pool. A single batch needs no channel either.
        if oversized || batches.len() == 1 || rayon::current_thread_index().is_some() {
            for paths in batches {
                write(paths, read(paths)?)?;
            }
        } else {
            rayon::in_place_scope(|scope| {
                let (sender, receiver) = mpsc::sync_channel(queue_depth);
                scope.spawn(move |_| {
                    for paths in batches {
                        let reads = read(paths);
                        let failed = reads.is_err();
                        if sender.send((paths, reads)).is_err() || failed {
                            break;
                        }
                    }
                });
                // Returning drops the receiver before the scope joins the
                // reader, so a failed write wakes a reader blocked in send.
                for (paths, reads) in receiver {
                    write(paths, reads?)?;
                }
                Ok::<_, SearchError>(())
            })?;
        }
    }

    Ok(())
}

/// Splits changed pages in path order at either the page or the byte
/// limit. Returns whether a single page exceeds the budget.
fn page_batches<'p, 'a>(
    changed: &'p [&'a str],
    present: &HashMap<&str, Present<'_>>,
    pages: usize,
    bytes: u64,
) -> (Vec<&'p [&'a str]>, bool) {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut used = 0_u64;
    let mut oversized = false;
    for (end, &path) in changed.iter().enumerate() {
        let size = present[path].signature.size;
        if end > start && (end - start == pages || used.saturating_add(size) > bytes) {
            batches.push(&changed[start..end]);
            start = end;
            used = 0;
        }
        oversized |= size > bytes;
        used += size;
    }
    if start < changed.len() {
        batches.push(&changed[start..]);
    }
    (batches, oversized)
}

/// Prepared SQLite statements reused across batched FTS5 writes.
struct WriteStatements<'tx> {
    /// Set the hash budget only if the refresh writes full-text rows.
    hashsize: Option<u32>,
    /// Checks all the columns of an existing full-text row.
    same_fts: rusqlite::Statement<'tx>,
    /// Inserts or updates a row in `files`.
    upsert_file: rusqlite::Statement<'tx>,
    /// Reuses a page's rowid, or lets SQLite choose one for a new page.
    replace_fts: rusqlite::Statement<'tx>,
}

impl<'tx> WriteStatements<'tx> {
    /// Prepares the SQLite statements needed to write page batches.
    fn prepare(
        transaction: &'tx Transaction<'_>,
        hashsize: Option<u32>,
    ) -> Result<Self, rusqlite::Error> {
        Ok(Self {
            hashsize,
            same_fts: transaction.prepare(
                "SELECT title IS ? AND desc IS ? AND headings IS ? AND tags IS ? \
                AND body IS ? AND folder IS ? FROM notes_fts WHERE path = ? AND rowid = ?",
            )?,
            upsert_file: transaction.prepare(
                "INSERT INTO files(path, mtime_sec, mtime_nsec, ctime_sec, ctime_nsec,
                    size, dev, ino, fts_rowid) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(path) DO UPDATE SET
                    mtime_sec=excluded.mtime_sec, mtime_nsec=excluded.mtime_nsec,
                    ctime_sec=excluded.ctime_sec, ctime_nsec=excluded.ctime_nsec,
                    size=excluded.size, dev=excluded.dev, ino=excluded.ino,
                    fts_rowid=excluded.fts_rowid",
            )?,
            replace_fts: transaction.prepare(
                "INSERT OR REPLACE INTO notes_fts(title, desc, headings, tags, body, folder, path, rowid) \
                VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )?,
        })
    }
}

/// Inserts or updates a batch of read pages using already-prepared SQLite
/// statements.
fn write_batch_stmts<'a>(
    transaction: &Transaction<'_>,
    statements: &mut WriteStatements<'_>,
    present: &HashMap<&str, Present<'_>>,
    paths: &[&'a str],
    reads: Vec<Read>,
    skipped: &mut BTreeSet<&'a str>,
) -> Result<(), SearchError> {
    for (&path, read) in paths.iter().zip(reads) {
        let entry = present[path];
        let fts_rowid = match read {
            Read::Fields(fields) => {
                let row = (
                    &fields.title,
                    &fields.desc,
                    &fields.headings,
                    &fields.tags,
                    fields.body(),
                    PurePath::parent_of(path),
                    path,
                    entry.fts_rowid,
                );
                // Both chmod and an edit that restores mtime change ctime.
                // Reread either way, but only retokenize changed text.
                if entry.fts_rowid.is_some()
                    && statements
                        .same_fts
                        .query_row(row, |row| row.get(0))
                        .optional()?
                        .ok_or(SearchError::MissingDocument)?
                {
                    entry.fts_rowid
                } else {
                    if let Some(bytes) = statements.hashsize.take() {
                        transaction.execute(
                            "INSERT INTO notes_fts(notes_fts, rank) VALUES('hashsize', ?)",
                            (i64::from(bytes),),
                        )?;
                    }
                    statements.replace_fts.execute(row)?;
                    Some(transaction.last_insert_rowid())
                }
            }
            Read::Unreadable | Read::Failed => {
                skipped.insert(path);
                if entry.fts_rowid.is_some() || matches!(read, Read::Failed) {
                    continue;
                }
                None
            }
        };
        let signature = entry.signature;
        statements.upsert_file.execute((
            path,
            signature.mtime.0,
            signature.mtime.1,
            signature.ctime.0,
            signature.ctime.1,
            signature.size.cast_signed(),
            signature.dev.cast_signed(),
            signature.ino.cast_signed(),
            fts_rowid,
        ))?;
    }
    Ok(())
}

/// Rebuilds all the index tables together if one is missing or their
/// version differs.
fn ensure_schema(transaction: &Transaction<'_>) -> Result<(), SearchError> {
    match schema(transaction)? {
        Schema::Current => {
            let documents: i64 =
                transaction
                    .query_row("SELECT count(fts_rowid) FROM files", (), |row| row.get(0))?;
            if documents == document_count(transaction)? {
                return Ok(());
            }
        }
        Schema::Rebuild => {}
        Schema::MissingConfig => {
            // FTS5 reads its format version when connecting to the table,
            // even for DROP. Take that row from a fresh table of its own.
            transaction.execute_batch(
                "CREATE VIRTUAL TABLE temp.fresh USING fts5(body);
                CREATE TABLE IF NOT EXISTS notes_fts_config (k, v);
                INSERT INTO notes_fts_config SELECT * FROM temp.fresh_config WHERE k = 'version';
                DROP TABLE temp.fresh;",
            )?;
        }
    }
    transaction.execute_batch(
        "DROP TABLE IF EXISTS notes_fts;
        DROP TABLE IF EXISTS files;
        DROP TABLE IF EXISTS meta;",
    )?;
    transaction.execute_batch(CREATE_TABLES)?;
    transaction.execute(
        "INSERT INTO meta(key, value) VALUES('schema_version', ?)",
        (SCHEMA_VERSION,),
    )?;
    Ok(())
}

/// Returns the fields of the page `path` whose text is `text`, as v1's
/// `_read_fields` reads them: the title is the page's stem, then its name
/// and its title where each is set and differs from those before it.
fn fields(path: &RelativePath, text: String) -> Result<Fields, ReadFieldError> {
    let (frontmatter, body) = wiki_format::parse_page(&text);
    let body_start = text.len() - body.len();
    debug_assert_eq!(&text[body_start..], body);
    let mut titles = vec![PurePath::stem_of(path.as_str()).to_owned()];
    let (desc, tags) = match frontmatter {
        Some(frontmatter) => {
            let name = frontmatter.name()?;
            let title = frontmatter.title()?;
            for value in name.into_iter().chain([title]) {
                if !value.is_empty() && !titles.contains(&value) {
                    titles.push(value);
                }
            }
            let desc = frontmatter.desc()?.unwrap_or_default().into_owned();
            let tags = frontmatter
                .read_field("tags")?
                .unwrap_or_default()
                .into_owned();
            (desc, tags)
        }
        None => (String::new(), String::new()),
    };
    let headings = HEADING.findall(body).join(" ");
    Ok(Fields {
        title: titles.join(" "),
        desc,
        headings,
        tags,
        source: text,
        body_start,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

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
                let query = Query {
                    text: "walrus",
                    tag: None,
                    prefix: false,
                    raw: false,
                };
                rank(snapshot, &query, &RelativePath::root(), DEFAULT_LIMIT)
            },
        )?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "new.md");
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
        let matches = |connection: &Connection, term: &str| {
            connection.query_row(
                "SELECT count(*) FROM notes_fts WHERE notes_fts MATCH ?",
                (term,),
                |row| row.get::<_, i64>(0),
            )
        };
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
            assert_eq!(matches(&connection, "walrus")?, 1);
            assert_eq!(matches(&connection, "beluga")?, 0);
            connection.execute_batch("DROP TRIGGER refuse")?;
        }

        refresh(&mut connection, root, &files, context, &mut notices, |_| {
            Ok(())
        })?;
        assert_eq!(matches(&connection, "walrus")?, 0);
        assert_eq!(matches(&connection, "beluga")?, 770);
        assert!(matches!(notices.as_slice(), [Notice::ReadSkip { path }] if path == "bad.md"));
        Ok(())
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test creates temporary wiki files to exercise search_evidence edge cases"
    )]
    fn evidence_search_relaxed_filters_inline_dates_and_fallback_titles_work() -> anyhow::Result<()>
    {
        let running = AtomicBool::new(false);
        let context = Context::new(&running);
        let temp = tempfile::tempdir()?;
        let root = temp.path();

        fs::write(root.join("_index.md"), "---\nname: Root\n---\n\n# Root\n")?;
        fs::write(
            root.join("inline_dated.md"),
            "---\nname: InlineName\ntags: [ops]\n---\n\n\
             ## [2024-07-04] Fireworks\nTelemetry beacon signal active.\n",
        )?;
        fs::write(
            root.join("stem_only.md"),
            "---\ntags: [other]\n---\n\nTelemetry signal in second page.\n",
        )?;
        fs::write(
            root.join("old_page.md"),
            "---\ntitle: Old\nevent_date: '2020-01-01'\n---\n\nTelemetry signal old.\n",
        )?;

        assert_eq!(QueryMode::Relaxed.as_str(), "relaxed");

        let settings = Settings::new(root.to_path_buf(), Vec::new());
        let git =
            crate::git::Git::new(std::iter::empty::<(std::ffi::OsString, std::ffi::OsString)>());
        let mut listing = Listing::new(
            root.to_path_buf(),
            crate::walk::PatternSource::Settings(&settings),
            &git,
        );

        let make_query = |text: &'static str, tag: Option<&'static str>| Query {
            text,
            tag,
            prefix: false,
            raw: false,
        };

        // Whitespace-only query under `--any` fails cleanly with EmptyQuery.
        let empty = search_evidence(
            &mut listing,
            &settings,
            &make_query("   ", None),
            "",
            None,
            &SearchOptions {
                mode: QueryMode::Any,
                ..SearchOptions::default()
            },
            context,
        );
        assert!(matches!(empty.result, Err(SearchError::EmptyQuery)));

        // Relaxed fallback when strict AND returns 0 hits, with inline-date filter + tag + limit 1.
        let q = make_query("telemetry nonexistentword", Some("ops"));
        let run = search_evidence(
            &mut listing,
            &settings,
            &q,
            "",
            NonZeroU64::new(1),
            &SearchOptions {
                mode: QueryMode::Relaxed,
                section: true,
                min_score: Some(0.1),
                time: TimeFilter {
                    after: Some(crate::temporal::parse_bound("2024-01-01")?),
                    before: Some(crate::temporal::parse_bound("2025-01-01")?),
                },
                ..SearchOptions::default()
            },
            context,
        );
        let rep = run.result?;
        assert_eq!(rep.mode_used, QueryMode::Any);
        assert_eq!(rep.hits.len(), 1);
        assert_eq!(rep.hits[0].path, "inline_dated.md");
        assert_eq!(rep.hits[0].meta.title, "InlineName");

        // Stem-only page title fallback + `--min-score 0.5` + limit 1 truncation across 2+ matches.
        let q2 = make_query("telemetry", None);
        let rep2 = search_evidence(
            &mut listing,
            &settings,
            &q2,
            "",
            NonZeroU64::new(1),
            &SearchOptions {
                min_score: Some(0.5),
                ..SearchOptions::default()
            },
            context,
        )
        .result?;
        assert_eq!(rep2.hits.len(), 1);

        // Classic `search_with_options` with `--after`/`--before` exercises `page_matches_time_filter`
        // including inline-heading date fallback and stem-only title resolution.
        let classic_time = search_with_options(
            &mut listing,
            &settings,
            &make_query("telemetry", None),
            "",
            NonZeroU64::new(1),
            &SearchOptions {
                min_score: Some(0.1),
                time: TimeFilter {
                    after: Some(crate::temporal::parse_bound("2024-01-01")?),
                    before: Some(crate::temporal::parse_bound("2025-01-01")?),
                },
                ..SearchOptions::default()
            },
            context,
        )
        .result?;
        assert_eq!(classic_time.len(), 1);
        assert_eq!(classic_time[0].path, "inline_dated.md");

        // Stopword-only query falls back to raw split terms cleanly.
        let terms = normalized_query_terms(&make_query("the and", None));
        assert_eq!(terms, vec!["the".to_owned(), "and".to_owned()]);
        assert_eq!(term_coverage(&[], "snippet", "a.md"), 0.0);
        Ok(())
    }
}
