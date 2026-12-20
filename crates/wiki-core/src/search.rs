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

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::num::NonZeroU64;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::ErrorCode;
use rusqlite::Transaction;
use rusqlite::TransactionBehavior;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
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
use crate::walk::INDEX;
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
const SCHEMA_VERSION: &str = "3";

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
    #[error("Invalid FTS5 query {}: {message}", repr::py_repr(.expression))]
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
/// read-skip notice, unless it is larger than memory holds. An index SQLite
/// finds corrupt or cannot write is removed and filled again, once.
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
    /// Its body.
    body: String,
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
    let files: Vec<RelativePath> = result?
        .search_files(false)
        .into_iter()
        .filter(|path| PurePath::new(path.as_str()).name() != INDEX)
        .collect();
    let expression = match_expression(query)?;
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    let root = listing.root();
    let ranked = match rank(root, &files, &expression, &scope, limit, context, notices) {
        // Corruption, and a fault of an index SQLite cannot write, are
        // cured by a new index; a second failure is the search's, so a
        // cache folder that cannot be written fails once, and never loops.
        Err(SearchError::Index(error)) if is_curable(&error) => {
            discard(&root.join(CACHE))?;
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
/// corrupt, or no database, or cannot write it. Any other failure, such as
/// a lock held too long or a fault of the disk, is not the index's.
fn is_curable(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase | ErrorCode::ReadOnly)
    )
}

/// Brings the index of the wiki at `root` level with `files`, and returns
/// the pages `expression` matches within `scope`, best first, at most
/// `limit` of them.
fn rank(
    root: &Path,
    files: &[RelativePath],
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
    let rows = (|| {
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(parameters), |row| {
            Ok(Ranked {
                path: row.get(0)?,
                snippet: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                rank: row.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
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

/// Opens the index of the wiki at `root`, in its cache folder, which is
/// made with its `.gitignore` where it is missing.
///
/// A file of the write-ahead log that cannot be written is left by another
/// user, and SQLite builds differ in how they fail on one, so the index is
/// removed first. The test opens each file for writing without waiting
/// (`O_NONBLOCK`), as an open of a FIFO waits for a reader, and a failed
/// open counts only where the file is regular. An index that cannot be
/// opened is removed and made anew, once.
fn open(root: &Path, context: Context<'_>) -> Result<Connection, SearchError> {
    let cache = root.join(CACHE);
    fs::create_dir_all(&cache).map_err(|error| SearchError::Cache {
        path: cache.clone(),
        error,
    })?;
    let gitignore = cache.join(".gitignore");
    if !gitignore.exists() {
        filesystem::write_atomic(&gitignore, GITIGNORE.as_bytes(), context).map_err(|error| {
            match error {
                WriteAtomicError::Interrupted(interrupted) => SearchError::Interrupted(interrupted),
                error => SearchError::Gitignore(error),
            }
        })?;
    }
    let stale = DATABASE_SUFFIXES[1..].iter().any(|suffix| {
        let companion = cache.join(format!("{DATABASE}{suffix}"));
        OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&companion)
            .is_err()
            && companion.is_file()
    });
    if stale {
        discard(&cache)?;
    }
    let path = cache.join(DATABASE);
    match connect(&path) {
        Ok(connection) => Ok(connection),
        Err(_) => {
            discard(&cache)?;
            Ok(connect(&path)?)
        }
    }
}

/// Removes the index in the cache folder `cache`, with the files of its
/// write-ahead log.
fn discard(cache: &Path) -> Result<(), SearchError> {
    for suffix in DATABASE_SUFFIXES {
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
/// search's lock. Setting the log reads the file, so a corrupt one fails
/// here, before any row is read.
fn connect(path: &Path) -> Result<Connection, rusqlite::Error> {
    let connection = Connection::open(path)?;
    connection.query_row("PRAGMA journal_mode=WAL", (), |_| Ok(()))?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    Ok(connection)
}

/// Brings the index level with `files`, below the wiki's root `root`: the
/// rows of pages gone are dropped, and each page whose size or modification
/// time changed is read again, in path order.
///
/// The write lock is taken first, so two searches that refresh at once take
/// turns. A page that cannot be read keeps the row it had, with a
/// read-skip notice. One never indexed that is not UTF-8 or not a regular
/// file is recorded with no row, so it is not read again until it changes;
/// one whose read failed otherwise is not recorded, so the next search
/// reads it again, since a mode or a limit can change with no change to
/// its time or size. A page larger than memory holds fails the refresh.
fn refresh(
    connection: &mut Connection,
    root: &Path,
    files: &[RelativePath],
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(), SearchError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_schema(&transaction)?;
    // Stat each page, in Python's order of paths, so that of two paths of
    // one name in NFC the last is kept, as in v1.
    let mut sorted: Vec<&RelativePath> = files.iter().collect();
    sorted.sort_by(|left, right| left.as_str().split('/').cmp(right.as_str().split('/')));
    sorted.dedup();
    let mut present: BTreeMap<String, (&RelativePath, Signature)> = BTreeMap::new();
    for path in sorted {
        context.check_interrupt()?;
        let Ok(metadata) = fs::metadata(root.join(path.as_str())) else {
            continue;
        };
        let signature = Signature {
            mtime_ns: mtime_ns(metadata.mtime(), metadata.mtime_nsec())
                .ok_or_else(|| SearchError::Mtime { path: path.clone() })?,
            size: i64::try_from(metadata.size()).expect("a file's size should fit an i64"),
        };
        present.insert(unicode::nfc(path.as_str()).into_owned(), (path, signature));
    }
    let indexed: HashMap<String, Signature> = transaction
        .prepare("SELECT path, mtime_ns, size FROM files")?
        .query_map((), |row| {
            Ok((
                row.get(0)?,
                Signature {
                    mtime_ns: row.get(1)?,
                    size: row.get(2)?,
                },
            ))
        })?
        .collect::<Result<_, _>>()?;
    let removed: BTreeSet<&String> = indexed
        .keys()
        .filter(|path| !present.contains_key(*path))
        .collect();
    let changed: Vec<&String> = present
        .iter()
        .filter(|(path, (_, signature))| indexed.get(*path) != Some(signature))
        .map(|(path, _)| path)
        .collect();
    // The path is no column FTS5 indexes, so one scan finds the rows of
    // every page removed or changed; only a page with a signature has one.
    let stale: BTreeSet<&String> = changed
        .iter()
        .copied()
        .filter(|path| indexed.contains_key(*path))
        .chain(removed.iter().copied())
        .collect();
    let mut rowids = HashMap::new();
    if !stale.is_empty() {
        let mut statement = transaction.prepare("SELECT rowid, path FROM notes_fts")?;
        let mut rows = statement.query(())?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(1)?;
            if stale.contains(&path) {
                rowids.insert(path, row.get::<_, i64>(0)?);
            }
        }
    }
    for path in &removed {
        if let Some(rowid) = rowids.get(*path) {
            transaction.execute("DELETE FROM notes_fts WHERE rowid = ?", (rowid,))?;
        }
        transaction.execute("DELETE FROM files WHERE path = ?", (path,))?;
    }
    // The pages are read in parallel, and their rows written in path order,
    // so the rows and the notices come out the same on every run.
    let reads = context.time(
        || Stage::Read,
        || {
            parallel::map(&changed, context, |path| {
                let (file, _) = present[*path];
                match read::read_text(root, file) {
                    Ok(text) => fields(file, &text).map(Read::Fields).map_err(|error| {
                        SearchError::ReadField {
                            path: file.clone(),
                            error,
                        }
                    }),
                    Err(ReadError::Os { path, error })
                        if error.kind() == io::ErrorKind::OutOfMemory =>
                    {
                        Err(SearchError::Read(ReadError::Os { path, error }))
                    }
                    Err(ReadError::Decode { .. } | ReadError::NotFile { .. }) => {
                        Ok(Read::Unreadable)
                    }
                    Err(ReadError::Os { .. }) => Ok(Read::Failed),
                }
            })
        },
    )?;
    for (path, read) in changed.into_iter().zip(reads) {
        let (_, signature) = present[path];
        let Read::Fields(fields) = read else {
            notices.push(Notice::ReadSkip { path: path.clone() });
            if matches!(read, Read::Unreadable) && !indexed.contains_key(path) {
                transaction.execute(
                    "INSERT INTO files(path, mtime_ns, size) VALUES (?, ?, ?)",
                    (path, signature.mtime_ns, signature.size),
                )?;
            }
            continue;
        };
        let folder = PurePath::new(path).parent().to_string();
        if let Some(rowid) = rowids.get(path) {
            transaction.execute("DELETE FROM notes_fts WHERE rowid = ?", (rowid,))?;
        }
        transaction.execute(
            "INSERT INTO files(path, mtime_ns, size) VALUES (?, ?, ?) \
            ON CONFLICT(path) DO UPDATE SET mtime_ns=excluded.mtime_ns, size=excluded.size",
            (path, signature.mtime_ns, signature.size),
        )?;
        transaction.execute(
            "INSERT INTO notes_fts(title, desc, headings, tags, body, path, folder) \
            VALUES (?, ?, ?, ?, ?, ?, ?)",
            (
                fields.title,
                fields.desc,
                fields.headings,
                fields.tags,
                fields.body,
                path,
                folder,
            ),
        )?;
    }
    transaction.commit()?;
    Ok(())
}

/// Makes the index's tables where they are missing, and drops those of
/// another version first, so they are filled again.
fn ensure_schema(transaction: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    transaction.execute(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT)",
        (),
    )?;
    let version: Option<String> = transaction
        .prepare("SELECT value FROM meta WHERE key = 'schema_version'")?
        .query_map((), |row| row.get::<_, Option<String>>(0))?
        .next()
        .transpose()?
        .flatten();
    if version.is_some_and(|version| version != SCHEMA_VERSION) {
        transaction.execute("DROP TABLE IF EXISTS notes_fts", ())?;
        transaction.execute("DROP TABLE IF EXISTS files", ())?;
    }
    transaction.execute(
        "CREATE TABLE IF NOT EXISTS files (\
        path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL)",
        (),
    )?;
    transaction.execute(
        "CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(\
        title, desc, headings, tags, body, path UNINDEXED, folder UNINDEXED, \
        tokenize=\"unicode61 remove_diacritics 2\", prefix=\"2 3\")",
        (),
    )?;
    transaction.execute(
        "INSERT INTO meta(key, value) VALUES('schema_version', ?) \
        ON CONFLICT(key) DO UPDATE SET value=excluded.value",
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
fn fields(path: &RelativePath, text: &str) -> Result<Fields, ReadFieldError> {
    let (frontmatter, body) = wiki_format::parse_page(text);
    let mut titles = vec![PurePath::new(path.as_str()).stem().to_owned()];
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
    Ok(Fields {
        title: titles.join(" "),
        desc,
        headings: HEADING.findall(body).join(" "),
        tags,
        body: body.to_owned(),
    })
}

#[cfg(test)]
mod tests {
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
}
