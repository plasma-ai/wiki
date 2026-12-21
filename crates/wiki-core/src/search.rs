//! The `search` operation, v1's `Wiki.search` with `wiki.core._search`: the
//! pages of a wiki that a full-text query finds, ranked, from an index kept
//! in the SQLite built into the binary.
//!
//! The index is a cache in the wiki's cache folder. Each search first brings
//! it level with the pages on disk, by the size and the modification time of
//! each, and then ranks the pages the query matches by weighted BM25, with a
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

use crate::context::Context;
use crate::context::Interrupted;
use crate::counts::CACHE;
use crate::counts::GITIGNORE;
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
use crate::timing::Stage;
use crate::walk::Listing;
use crate::walk::WalkError;

/// The most pages a search returns where no limit is given, v1's
/// `DEFAULT_SEARCH_LIMIT`.
pub const DEFAULT_LIMIT: NonZeroU64 = NonZeroU64::new(10).expect("ten should not be zero");

/// The file of the index, in the cache folder.
pub(crate) const DATABASE: &str = "search.v2.db";

/// The version of the index's tables and of what fills them. A change to the
/// columns, the tokenizer or the fields of a page changes it, so an index of
/// another version is dropped and filled again on the next search.
const SCHEMA_VERSION: &str = "5";

/// The signatures before version 4 did not hold the rowid.
const OLD_FILES: &str = "CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, \
    size INTEGER NOT NULL)";

/// The schema objects an application declared, excluding automatic indexes.
const OBJECTS: &str = "SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL";

/// The tables of the index. SQLite adds the backing tables of `notes_fts`.
const CREATE_TABLES: &str = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
    CREATE TABLE files (
        path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL,
        fts_rowid INTEGER
    );
    CREATE VIRTUAL TABLE notes_fts USING fts5(
        title, desc, headings, tags, body, path UNINDEXED, folder UNINDEXED,
        tokenize=\"unicode61 remove_diacritics 2\", prefix=\"2 3\"
    );";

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
const SNIPPET_TOKENS: u32 = 12;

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
    /// The page, below the wiki's root, in NFC.
    pub path: String,
    /// The part of the body that best shows the match, each run of white
    /// space one space, with each term found between `>>` and `<<`.
    pub snippet: String,
    /// How well the page matches: the higher, the better. It compares the
    /// pages of one search alone.
    pub score: f64,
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
    /// SQLite fails on the index.
    #[error("cannot use the search index")]
    Index(#[source] rusqlite::Error),
    /// A page's modification time, in nanoseconds, is past the 64 bits a
    /// column of the index holds, as for a time after 2262 or before 1677.
    #[error(
        "cannot index {}: its modification time is out of range",
        path::diagnostic(.path.as_str())
    )]
    Mtime {
        /// The page.
        path: RelativePath,
    },
    /// The run was asked to stop.
    #[error(transparent)]
    Interrupted(#[from] Interrupted),
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<ResolveNameError> for SearchError {
    fn from(error: ResolveNameError) -> Self {
        match error {
            ResolveNameError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Scope(error),
        }
    }
}

/// An interrupt becomes this error's own variant, so a caller finds it one
/// level down.
impl From<WalkError> for SearchError {
    fn from(error: WalkError) -> Self {
        match error {
            WalkError::Interrupted(interrupted) => Self::Interrupted(interrupted),
            error => Self::Walk(error),
        }
    }
}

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
/// page whose size or modification time differs from what the index holds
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
/// [`SearchError::Mtime`] for a page whose modification time the index
/// cannot hold, the errors of the cache folder and of the index, and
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
    /// The page, below the wiki's root, in NFC.
    path: String,
    /// FTS5's snippet of its body.
    snippet: String,
    /// Its weighted BM25, the lower the better.
    rank: f64,
}

/// What the index holds of a file to tell whether it changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Signature {
    /// Its modification time, in nanoseconds since the epoch.
    mtime_ns: i64,
    /// Its size, in bytes.
    size: i64,
}

/// A page present on disk, paired with its database reconciliation state
/// during [`refresh`].
#[derive(Debug, Clone, Copy)]
struct Present<'a> {
    /// The walked path relative to the wiki root.
    file: &'a RelativePath,
    /// Its current mtime and size on disk.
    signature: Signature,
    /// Whether this path already exists in the `files` table.
    in_db: bool,
    /// Whether the `files` row already matches `signature`.
    unchanged: bool,
    /// The existing `notes_fts` rowid when `in_db` is true.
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
    let expression = match_expression(query)?;
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    let root = listing.root();
    let cache = root.join(CACHE);
    let original = fs::symlink_metadata(cache.join(DATABASE)).ok();
    let ranked = match rank(root, &files, &expression, &scope, limit, context, notices) {
        // Retry corruption once. A lock or a permissions failure never
        // justifies unlinking a database another search may be using.
        Err(SearchError::Index(error)) if is_curable(&error) => {
            if let Some(original) = original {
                discard(&cache, &original)?;
            }
            rank(root, &files, &expression, &scope, limit, context, notices)?
        }
        ranked => ranked?,
    };
    Ok(ranked
        .into_iter()
        .map(|row| Found {
            path: row.path,
            snippet: text::split(&row.snippet).collect::<Vec<_>>().join(" "),
            score: -row.rank,
        })
        .collect())
}

/// Returns the FTS5 expression of `query`, as v1's `_build_match_expression`
/// builds it: each term quoted, so FTS5 reads it as a word and no operator,
/// and the last starred under `prefix`; a raw query as written, less the
/// white space around it; and either one with the tag after an `AND`.
///
/// # Errors
///
/// Returns [`SearchError::EmptyQuery`] for a query with no term.
fn match_expression(query: &Query<'_>) -> Result<String, SearchError> {
    let quoted = |term: &str| format!("\"{}\"", term.replace('"', "\"\""));
    let mut expression = if query.raw {
        let expression = text::strip(query.text);
        if expression.is_empty() {
            return Err(SearchError::EmptyQuery);
        }
        expression.to_owned()
    } else {
        let terms: Vec<&str> = text::split(query.text).collect();
        let Some((last, rest)) = terms.split_last() else {
            return Err(SearchError::EmptyQuery);
        };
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

/// Returns whether a new index cures `error`: SQLite finds the index
/// corrupt or not a database. A lock or a disk fault leaves it in place.
fn is_curable(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// Brings the index of the wiki at `root` level with `files`, and returns
/// the pages `expression` matches within `scope`, best first, at most
/// `limit` of them.
fn rank(
    root: &Path,
    files: &[&RelativePath],
    expression: &str,
    scope: &RelativePath,
    limit: NonZeroU64,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<Ranked>, SearchError> {
    let mut connection = open(root, context)?;
    refresh(&mut connection, root, files, context, notices)?;
    // The ranking selects rowids alone: SQLite builds a result column for
    // each row that enters the best set as it scans, so a snippet chosen
    // there would be built for rows that drop out of it.
    let mut ranked = "SELECT rowid FROM notes_fts WHERE notes_fts MATCH ?".to_owned();
    let mut parameters = vec![
        Value::Text(expression.to_owned()),
        Value::Text(expression.to_owned()),
    ];
    if !scope.is_root() {
        let folder = unicode::nfc(scope.as_str()).into_owned();
        let prefix = format!("{}/", text::rstrip_chars(&folder, "/"));
        ranked.push_str(" AND (folder = ? OR substr(folder, 1, ?) = ?)");
        let length = i64::try_from(text::len(&prefix))
            .expect("the length of a folder's path should fit an i64");
        parameters.extend([
            Value::Text(folder),
            Value::Integer(length),
            Value::Text(prefix),
        ]);
    }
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
        '{SNIPPET_ELLIPSIS}', {SNIPPET_TOKENS}), bm25(notes_fts, {BM25_WEIGHTS}) \
        FROM notes_fts WHERE notes_fts MATCH ? AND +rowid IN ({ranked}){order}"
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
    rows.or_else(|error| {
        // SQLite also reports a broken index as SQLITE_ERROR. Blame the
        // expression only when FTS5 rejects it on a fresh index too.
        if error.sqlite_extended_error_code() == Some(SQLITE_ERROR) {
            let probe = Connection::open_in_memory()?;
            probe.execute_batch(CREATE_TABLES)?;
            if let Err(rusqlite::Error::SqliteFailure(failure, message)) = probe.query_row(
                "SELECT 1 FROM notes_fts WHERE notes_fts MATCH ?",
                (expression,),
                |_| Ok(()),
            ) && failure.extended_code == SQLITE_ERROR
            {
                return Err(SearchError::InvalidQuery {
                    expression: expression.to_owned(),
                    message: message.unwrap_or_else(|| failure.to_string()),
                });
            }
        }
        Err(SearchError::Index(error))
    })
}

/// Two first searches switching SQLite to WAL can both hold read locks.
/// SQLite then fails the upgrade without waiting. Serialize only creation,
/// before a peer can see a journal beside an empty file.
fn lock_creation(cache: &Path, context: Context<'_>) -> Result<Option<fs::File>, SearchError> {
    if fs::symlink_metadata(cache.join(DATABASE)).is_ok_and(|file| file.len() > 0) {
        return Ok(None);
    }
    let failure = |error| SearchError::Cache {
        path: cache.to_path_buf(),
        error,
    };
    let directory = fs::File::open(cache).map_err(failure)?;
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        context.check_interrupt()?;
        match directory.try_lock() {
            Ok(()) => return Ok(Some(directory)),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(failure(error.into())),
        }
    }
}

/// Opens the index of the wiki at `root`, in its cache folder, which is
/// made with its `.gitignore` where it is missing.
///
/// A read-only log may still have a live writer. Use a private temporary
/// database for this query rather than unlinking the index.
fn open(root: &Path, context: Context<'_>) -> Result<Connection, SearchError> {
    let cache = root.join(CACHE);
    fs::create_dir_all(&cache).map_err(|error| SearchError::Cache {
        path: cache.clone(),
        error,
    })?;
    let _creation = lock_creation(&cache, context)?;
    let files = check_files(&cache)?;
    if files.pending || (files.readonly && files.database.is_some()) {
        // Closing the last writable handle can copy a pending log back
        // into the database, even if our only statements were reads.
        let connection =
            Connection::open_with_flags(cache.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        schema(&connection)?;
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
        }
    }
    if empty && companion {
        return Err(SearchError::UnknownDatabase);
    }
    Ok(IndexFiles {
        database,
        pending,
        readonly,
    })
}

/// Removes the index in the cache folder `cache`, with the files of its
/// write-ahead log. A corrupt catalog cannot identify our index, so
/// leave the files in place if the catalog itself is unreadable.
fn discard(cache: &Path, original: &fs::Metadata) -> Result<(), SearchError> {
    // A peer may already have rebuilt the database we failed to read.
    let before = Some((original.dev(), original.ino()));
    if check_files(cache)?.database != before {
        return Ok(());
    }
    {
        let path = cache.join(DATABASE);
        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        match schema(&connection) {
            // A file with no SQLite header is disposable only at the
            // wiki's own cache path, never through a linked folder.
            Err(SearchError::Index(error))
                if error.sqlite_error_code() == Some(ErrorCode::NotADatabase) =>
            {
                if cache.is_symlink() || cache.parent().is_some_and(Path::is_symlink) {
                    return Err(SearchError::UnknownDatabase);
                }
            }
            Err(SearchError::Index(error))
                if error.sqlite_error_code() == Some(ErrorCode::DatabaseCorrupt) =>
            {
                return Err(SearchError::UnknownDatabase);
            }
            result => {
                result?;
            }
        }
    }
    if check_files(cache)?.database != before {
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
    let connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let mode: String = connection.query_row("PRAGMA journal_mode", (), |row| row.get(0))?;
    if mode != "wal" {
        schema(&connection)?;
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
fn schema(connection: &Connection) -> Result<Schema, SearchError> {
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
    let mut legacy = false;
    let mut statement = connection.prepare(OBJECTS)?;
    let mut rows = statement.query(())?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let sql = definition(&row.get::<_, String>(1)?);
        if name == "files" && sql == OLD_FILES {
            legacy = true;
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
            (legacy, version),
            (true, Some("3")) | (false, Some("4" | SCHEMA_VERSION))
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
    if tables.len() == expected.len() && !legacy && version == Some(SCHEMA_VERSION) {
        Ok(Schema::Current)
    } else {
        Ok(Schema::Rebuild)
    }
}

/// Returns whether the index holds exactly the paths and signatures in
/// `present`, without taking a write lock.
fn is_current(
    connection: &Connection,
    present: &HashMap<Cow<'_, str>, Present<'_>>,
    context: Context<'_>,
) -> Result<bool, SearchError> {
    context.check_interrupt()?;
    if schema(connection)? != Schema::Current {
        return Ok(false);
    }
    let mut statement = connection.prepare("SELECT path, mtime_ns, size FROM files")?;
    let mut rows = statement.query(())?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        context.check_interrupt()?;
        let path = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
        let signature = Signature {
            mtime_ns: row.get(1)?,
            size: row.get(2)?,
        };
        if present.get(path).map(|entry| entry.signature) != Some(signature) {
            return Ok(false);
        }
        count += 1;
    }
    Ok(count == present.len())
}

/// Brings the index level with `files`, below the wiki's root `root`: the
/// rows of pages gone are dropped, and each page whose size or modification
/// time changed is read again, in path order.
///
/// Warm queries whose files match the index return after a read-only check
/// without taking a write lock. Otherwise the write lock is taken first, so
/// two searches that refresh at once take turns. A page that cannot be read
/// keeps the row it had, with a read-skip notice. One never indexed that is
/// not UTF-8 or not a regular file is recorded with no row, so it is not
/// read again until it changes; one whose read failed otherwise is not
/// recorded, so the next search reads it again, since a mode or a limit can
/// change with no change to its time or size. A page larger than memory
/// holds fails the refresh.
fn refresh(
    connection: &mut Connection,
    root: &Path,
    files: &[&RelativePath],
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(), SearchError> {
    // Stat each page in parallel, then insert in Python's order of paths so
    // that of two paths of one name in NFC the last is kept, as in v1.
    let mut sorted: Vec<&RelativePath> = files.to_vec();
    sorted.sort_unstable_by(|left, right| left.as_str().split('/').cmp(right.as_str().split('/')));
    sorted.dedup();
    let stats = parallel::map(&sorted, context, |path| {
        let Ok(metadata) = fs::metadata(root.join(path.as_str())) else {
            return Ok::<_, SearchError>(None);
        };
        let signature = Signature {
            mtime_ns: mtime_ns(metadata.mtime(), metadata.mtime_nsec()).ok_or_else(|| {
                SearchError::Mtime {
                    path: (*path).clone(),
                }
            })?,
            size: i64::try_from(metadata.size()).expect("a file's size should fit an i64"),
        };
        let key = unicode::nfc(path.as_str());
        Ok(Some((key, *path, signature)))
    })?;
    let mut present: HashMap<Cow<'_, str>, Present<'_>> = HashMap::with_capacity(stats.len());
    for entry in stats.into_iter().flatten() {
        let (key, file, signature) = entry;
        present.insert(
            key,
            Present {
                file,
                signature,
                in_db: false,
                unchanged: false,
                fts_rowid: None,
            },
        );
    }

    // Read the schema and the signatures from one snapshot. If a writer
    // is needed, check both again under its lock.
    let snapshot = connection.transaction()?;
    if is_current(&snapshot, &present, context)? {
        return Ok(());
    }
    drop(snapshot);

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_schema(&transaction)?;
    let mut removed: Vec<(String, Option<i64>)> = Vec::new();
    let mut existing_rows = 0_usize;
    {
        let mut statement =
            transaction.prepare("SELECT path, mtime_ns, size, fts_rowid FROM files")?;
        let mut rows = statement.query(())?;
        while let Some(row) = rows.next()? {
            context.check_interrupt()?;
            existing_rows += 1;
            let path = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
            let signature = Signature {
                mtime_ns: row.get(1)?,
                size: row.get(2)?,
            };
            let fts_rowid: Option<i64> = row.get(3)?;
            if let Some(entry) = present.get_mut(path) {
                entry.in_db = true;
                entry.fts_rowid = fts_rowid;
                if entry.signature == signature {
                    entry.unchanged = true;
                }
            } else {
                removed.push((path.to_owned(), fts_rowid));
            }
        }
    }
    let mut changed: Vec<&str> = present
        .iter()
        .filter(|(_, entry)| !entry.unchanged)
        .map(|(path, _)| path.as_ref())
        .collect();
    changed.sort_unstable();

    let changed_bytes: u64 = changed.iter().fold(0_u64, |acc, path| {
        acc.saturating_add(u64::try_from(present[*path].signature.size).unwrap_or(0))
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
    if existing_rows == 0 || hashsize_bytes.is_some() {
        let hashsize = hashsize_bytes.unwrap_or(1_048_576);
        transaction.execute(
            "INSERT INTO notes_fts(notes_fts, rank) VALUES('hashsize', ?)",
            (i64::from(hashsize),),
        )?;
    }

    if !removed.is_empty() {
        removed.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        let mut delete_fts = transaction.prepare("DELETE FROM notes_fts WHERE rowid = ?")?;
        let mut delete_file = transaction.prepare("DELETE FROM files WHERE path = ?")?;
        for (path, rowid) in &removed {
            context.check_interrupt()?;
            if let Some(rowid) = rowid {
                delete_fts.execute((*rowid,))?;
            }
            delete_file.execute((path.as_str(),))?;
        }
    }

    // The pages are read in parallel, and their rows written in path order,
    // so the rows and the notices come out the same on every run. For large
    // refreshes, pipeline bounded batches from Rayon into the single SQLite
    // writer to cap peak RSS and overlap extraction with FTS5 indexing.
    let mut pending_notices: Vec<Notice> = Vec::new();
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
        let mut statements = WriteStatements::prepare(&transaction)?;
        let read = |paths: &[&str]| {
            context.time(|| Stage::Read, || parallel::map(paths, context, read_one))
        };
        let mut write = |paths: &[&str], reads| {
            context.check_interrupt()?;
            write_batch_stmts(
                &transaction,
                &mut statements,
                &present,
                paths,
                reads,
                &mut pending_notices,
            )
        };
        let batches = changed.chunks(batch_size);
        // The writer must never block a pool worker waiting for another
        // worker in the same pool. A single batch needs no channel either.
        if batches.len() == 1 || rayon::current_thread_index().is_some() {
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

    transaction.commit()?;
    notices.extend(pending_notices);
    Ok(())
}

/// Prepared SQLite statements reused across batched FTS5 writes.
struct WriteStatements<'tx> {
    /// Deletes an existing `notes_fts` row by rowid.
    delete_fts: rusqlite::Statement<'tx>,
    /// Inserts or updates a row in `files`.
    upsert_file: rusqlite::Statement<'tx>,
    /// Inserts a row into `notes_fts`.
    insert_fts: rusqlite::Statement<'tx>,
}

impl<'tx> WriteStatements<'tx> {
    /// Prepares the SQLite statements needed to write page batches.
    fn prepare(transaction: &'tx Transaction<'_>) -> Result<Self, rusqlite::Error> {
        Ok(Self {
            delete_fts: transaction.prepare("DELETE FROM notes_fts WHERE rowid = ?")?,
            upsert_file: transaction.prepare(
                "INSERT INTO files(path, mtime_ns, size, fts_rowid) VALUES (?, ?, ?, ?) \
                ON CONFLICT(path) DO UPDATE SET mtime_ns=excluded.mtime_ns, \
                size=excluded.size, fts_rowid=excluded.fts_rowid",
            )?,
            insert_fts: transaction.prepare(
                "INSERT INTO notes_fts(title, desc, headings, tags, body, path, folder) \
                VALUES (?, ?, ?, ?, ?, ?, ?)",
            )?,
        })
    }
}

/// Inserts or updates a batch of read pages using already-prepared SQLite
/// statements.
fn write_batch_stmts(
    transaction: &Transaction<'_>,
    statements: &mut WriteStatements<'_>,
    present: &HashMap<Cow<'_, str>, Present<'_>>,
    paths: &[&str],
    reads: Vec<Read>,
    notices: &mut Vec<Notice>,
) -> Result<(), SearchError> {
    for (&path, read) in paths.iter().zip(reads) {
        let entry = present[path];
        let Read::Fields(fields) = read else {
            notices.push(Notice::ReadSkip {
                path: path.to_owned(),
            });
            if matches!(read, Read::Unreadable) && !entry.in_db {
                statements.upsert_file.execute((
                    path,
                    entry.signature.mtime_ns,
                    entry.signature.size,
                    None::<i64>,
                ))?;
            }
            continue;
        };
        let folder = PurePath::parent_of(path);
        if let Some(rowid) = entry.fts_rowid {
            statements.delete_fts.execute((rowid,))?;
        }
        statements.insert_fts.execute((
            &fields.title,
            &fields.desc,
            &fields.headings,
            &fields.tags,
            fields.body(),
            path,
            folder,
        ))?;
        let fts_rowid = transaction.last_insert_rowid();
        statements.upsert_file.execute((
            path,
            entry.signature.mtime_ns,
            entry.signature.size,
            Some(fts_rowid),
        ))?;
    }
    Ok(())
}

/// Rebuilds all the index tables together if one is missing or their
/// version differs.
fn ensure_schema(transaction: &Transaction<'_>) -> Result<(), SearchError> {
    match schema(transaction)? {
        Schema::Current => return Ok(()),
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

/// Returns the modification time `seconds` and `nanoseconds` after them as
/// nanoseconds since the epoch, v1's `st_mtime_ns`, or `None` where it is
/// past an `i64`, which the index cannot hold.
fn mtime_ns(seconds: i64, nanoseconds: i64) -> Option<i64> {
    i64::try_from(i128::from(seconds) * 1_000_000_000 + i128::from(nanoseconds)).ok()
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

    /// Checks that a modification time is the signature's nanoseconds up to
    /// the first and the last an `i64` holds, and none past them.
    #[test]
    fn a_modification_time_past_64_bits_has_no_signature() {
        assert_eq!(mtime_ns(1, 5), Some(1_000_000_005));
        assert_eq!(mtime_ns(-1, 500_000_000), Some(-500_000_000));
        assert_eq!(mtime_ns(9_223_372_036, 854_775_807), Some(i64::MAX));
        assert_eq!(mtime_ns(9_223_372_036, 854_775_808), None);
        assert_eq!(mtime_ns(-9_223_372_037, 145_224_192), Some(i64::MIN));
        assert_eq!(mtime_ns(-9_223_372_037, 145_224_191), None);
    }

    /// Checks that `is_current` returns `false` whenever `meta`, `notes_fts`,
    /// or `files` is missing or incomplete so `refresh` rebuilds the schema.
    #[test]
    fn is_current_rejects_missing_or_incomplete_tables() -> Result<(), Box<dyn std::error::Error>> {
        let running = AtomicBool::new(false);
        let context = Context::new(&running);
        let present = HashMap::new();

        let mut connection = Connection::open_in_memory()?;
        assert!(!is_current(&connection, &present, context)?);

        let transaction = connection.transaction()?;
        ensure_schema(&transaction)?;
        transaction.commit()?;
        assert!(is_current(&connection, &present, context)?);
        connection.execute("DELETE FROM meta", ())?;
        assert!(!is_current(&connection, &present, context)?);

        connection.execute("DROP TABLE files", ())?;
        assert!(!is_current(&connection, &present, context)?);

        connection.execute("DROP TABLE meta", ())?;
        assert!(!is_current(&connection, &present, context)?);
        Ok(())
    }

    /// A failed write rolls back the whole refresh and frees the reader,
    /// whether the writer stops in the first or the last batch.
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

        let mut owned = Vec::with_capacity(260);
        for index in 0..260 {
            let rel = format!("p-{index:03}.md");
            fs::write(root.join(&rel), format!("# Page {index}\n\nbody {index}\n"))?;
            owned.push(RelativePath::walked(rel));
        }
        let refs: Vec<&RelativePath> = owned.iter().collect();
        let mut connection = connect(&root.join("index.db"))?;
        let mut notices = Vec::new();
        refresh(&mut connection, root, &refs, context, &mut notices)?;
        assert!(notices.is_empty());

        for path in ["p-001.md", "p-259.md"] {
            connection.execute_batch(&format!(
                "DELETE FROM notes_fts;
                DELETE FROM files;
                CREATE TEMP TRIGGER refuse BEFORE INSERT ON files WHEN NEW.path = '{path}'
                BEGIN SELECT RAISE(ABORT, 'cannot insert'); END;"
            ))?;
            let err = refresh(&mut connection, root, &refs, context, &mut notices);
            assert!(matches!(err, Err(SearchError::Index(_))));
            let rows: i64 =
                connection.query_row("SELECT count(*) FROM notes_fts", (), |row| row.get(0))?;
            assert_eq!(rows, 0);
            connection.execute_batch("DROP TRIGGER refuse")?;
            refresh(&mut connection, root, &refs, context, &mut notices)?;
            let rows: i64 =
                connection.query_row("SELECT count(*) FROM notes_fts", (), |row| row.get(0))?;
            assert_eq!(rows, i64::try_from(refs.len())?);
        }
        Ok(())
    }
}
