//! Opt-in Schema v5 retrieval database (`.wiki/cache/retrieval.v5.db`) and
//! immutable snapshot management.
//!
//! This database is completely separate from `.wiki/cache/search.v2.db`
//! (schema 4) so default v1/v2 `wiki search` never incurs chunking, Porter,
//! entity, or graph indexing costs and older/newer binaries never thrash a
//! shared cache.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::ops::Deref;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::ErrorCode;
use rusqlite::OpenFlags;
use rusqlite::Transaction;
use rusqlite::TransactionBehavior;
use rustix::fs::Access;
use rustix::fs::access;
use rustix::io::Errno;
use sha2::Digest as _;
use sha2::Sha256;
use wiki_pytext::path::PurePath;
use wiki_pytext::text;

use crate::anchors::AnchorKind;
use crate::anchors::ExtractedAnchor;
use crate::anchors::ExtractedWikilink;
use crate::anchors::RevisionSpec;
use crate::anchors::extract_anchors;
use crate::anchors::extract_revision_spec;
use crate::context::Context;
use crate::counts::CACHE;
use crate::counts::GITIGNORE;
use crate::evidence::LineMap;
use crate::evidence::is_closing_fence;
use crate::evidence::opening_fence;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::notice::Notice;
use crate::parallel;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::search::SearchError;
use crate::search::lock_index;
use crate::temporal::extract_page_dates;

/// Filename of the separate opt-in Schema v5 retrieval database.
pub const RETRIEVAL_DATABASE: &str = "retrieval.v5.db";

/// Subdirectory under `.wiki/cache/` storing immutable retrieval snapshots.
pub(crate) const SNAPSHOTS_DIR: &str = "snapshots";

/// Schema version stored in `meta.schema_version`.
pub const RETRIEVAL_SCHEMA_VERSION: &str = "5";

/// Target lower bound of tokens per sub-document chunk.
const TARGET_CHUNK_MIN_TOKENS: usize = 160;

/// Target upper bound of tokens per sub-document chunk.
const TARGET_CHUNK_MAX_TOKENS: usize = 256;

/// Token overlap carried across split oversized paragraphs/turns.
const CHUNK_OVERLAP_TOKENS: usize = 48;

/// Hard UTF-8 byte ceiling per chunk (32 KiB).
const MAX_CHUNK_BYTES: usize = 32 * 1024;

/// Lock wait timeout for concurrent readers/writers.
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// SQLite generic error code.
const SQLITE_ERROR: i32 = 1;

/// Suffixes of SQLite database, WAL, and rollback journal companion files.
const DATABASE_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// Statistics returned after rebuilding or refreshing `.wiki/cache/retrieval.v5.db`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalBuildStats {
    /// Total indexed pages.
    pub pages: usize,
    /// Total indexed sub-document chunks.
    pub chunks: usize,
    /// Total distinct extracted entities.
    pub entities: usize,
    /// Total structural graph edges (`previous`, `next`, `wikilink`, `supersedes`).
    pub edges: usize,
    /// Whether the optional Porter FTS5 table is populated.
    pub porter_enabled: bool,
    /// Immutable snapshot ID when `--snapshot` was requested.
    pub snapshot_id: Option<String>,
}

/// File signature used for incremental reconciliation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileSig {
    mtime_ns: i64,
    size: i64,
}

/// Reconciled state of one page during refresh.
#[derive(Debug, Clone, Copy)]
struct PagePresent<'a> {
    file: &'a RelativePath,
    sig: FileSig,
    page_id: Option<i64>,
    unchanged: bool,
}

/// One deterministic sub-document chunk extracted from a page.
#[derive(Debug, Clone)]
pub(crate) struct ExtractedChunk {
    pub(crate) ordinal: usize,
    pub(crate) byte_start: u64,
    pub(crate) byte_end: u64,
    pub(crate) line_start: usize,
    pub(crate) line_end: usize,
    pub(crate) heading: String,
    pub(crate) heading_line: Option<usize>,
    pub(crate) event_us: Option<i64>,
    pub(crate) sequence: Option<i64>,
    pub(crate) role: Option<String>,
    pub(crate) text: String,
}

/// All extracted fields for one page ready to be written into Schema v5.
struct ExtractedPage {
    title: String,
    tags: String,
    digest: [u8; 32],
    event_us: Option<i64>,
    created_us: Option<i64>,
    updated_us: Option<i64>,
    revision: RevisionSpec,
    chunks: Vec<ExtractedChunk>,
    anchors: Vec<ExtractedAnchor>,
    wikilinks: Vec<ExtractedWikilink>,
}

/// Outcome of reading and extracting one page in parallel.
enum ReadPageOutcome {
    Extracted(Box<ExtractedPage>),
    Unreadable,
    Failed,
}

/// An open retrieval v5 SQLite connection paired with its cache directory lock
/// (when backed by `.wiki/cache/retrieval.v5.db`) so the lock remains held
/// until the connection closes.
pub(crate) struct RetrievalDb {
    connection: Connection,
    _lock: Option<fs::File>,
}

impl Deref for RetrievalDb {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

/// The files SQLite would open for `.wiki/cache/retrieval.v5.db`.
struct RetrievalFiles {
    /// The device and inode of the database, if it exists.
    database: Option<(u64, u64)>,
    /// Whether a journal holds changes that SQLite could apply.
    pending: bool,
    /// Whether the rollback journal holds data that must stay with the database.
    rollback: bool,
    /// Whether the database or its write-ahead log is read-only.
    readonly: bool,
}

/// Monotonic sequence suffix for temporary snapshot staging files.
static SNAPSHOT_SEQ: AtomicU64 = AtomicU64::new(0);

/// Opens an immutable snapshot database read-only without walking the
/// filesystem.
///
/// # Errors
///
/// Returns [`SearchError::InvalidQuery`] when `snapshot_id` is malformed or
/// missing, [`SearchError::LinkedDatabase`] when the snapshot path is a
/// symlink or hardlink, or [`SearchError::Index`] when SQLite cannot read the
/// snapshot.
pub(crate) fn open_snapshot(root: &Path, snapshot_id: &str) -> Result<RetrievalDb, SearchError> {
    if !is_valid_snapshot_id(snapshot_id) {
        return Err(SearchError::InvalidQuery {
            expression: snapshot_id.to_owned(),
            message: "invalid snapshot id (expected lowercase hexadecimal digest)".to_owned(),
        });
    }
    let path = root
        .join(CACHE)
        .join(SNAPSHOTS_DIR)
        .join(format!("{snapshot_id}.v5.db"));
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(SearchError::InvalidQuery {
                expression: snapshot_id.to_owned(),
                message: format!("retrieval snapshot '{snapshot_id}' not found"),
            });
        }
        Err(error) => return Err(SearchError::Cache { path, error }),
    };
    if metadata.is_symlink() || (metadata.is_file() && metadata.nlink() > 1) {
        return Err(SearchError::LinkedDatabase);
    }
    if !metadata.is_file() {
        return Err(SearchError::InvalidQuery {
            expression: snapshot_id.to_owned(),
            message: format!("retrieval snapshot '{snapshot_id}' not found"),
        });
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(&path, flags)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let version: Option<String> = connection
        .prepare("SELECT value FROM meta WHERE key = 'schema_version'")?
        .query_map((), |row| row.get::<_, Option<String>>(0))?
        .next()
        .transpose()?
        .flatten();
    if version.as_deref() != Some(RETRIEVAL_SCHEMA_VERSION) {
        return Err(SearchError::InvalidQuery {
            expression: snapshot_id.to_owned(),
            message: format!(
                "incompatible retrieval snapshot schema version (expected {RETRIEVAL_SCHEMA_VERSION})"
            ),
        });
    }
    Ok(RetrievalDb {
        connection,
        _lock: None,
    })
}

/// Opens and incrementally refreshes `.wiki/cache/retrieval.v5.db`, optionally
/// ensuring `notes_porter_fts` is populated. Holds the cache directory lock
/// for the lifetime of the returned [`RetrievalDb`].
pub(crate) fn open_and_refresh(
    root: &Path,
    files: &[&RelativePath],
    need_porter: bool,
    force_rebuild: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<RetrievalDb, SearchError> {
    let cache = root.join(CACHE);
    fs::create_dir_all(&cache).map_err(|error| SearchError::Cache {
        path: cache.clone(),
        error,
    })?;
    let shared = lock_index(&cache, context, fs::File::try_lock_shared)?;
    let original = fs::symlink_metadata(cache.join(RETRIEVAL_DATABASE)).ok();
    // Serialize initial WAL creation and explicit rebuilds under the exclusive
    // cache lock so peers never race WAL upgrade or half-replaced files.
    let lock = if !force_rebuild && original.as_ref().is_some_and(|file| file.len() > 0) {
        shared
    } else {
        drop(shared);
        lock_index(&cache, context, fs::File::try_lock)?
    };

    if force_rebuild {
        let checked = check_retrieval_files(&cache)?;
        if checked.readonly || checked.rollback {
            return Err(SearchError::UnknownDatabase);
        }
        discard_retrieval_files(&cache)?;
        let mut connection = open_retrieval(&cache, false, context)?;
        refresh_retrieval(&mut connection, root, files, need_porter, context, notices)?;
        return Ok(RetrievalDb {
            connection,
            _lock: Some(lock),
        });
    }

    let mut run = || -> Result<Connection, SearchError> {
        let mut connection = open_retrieval(&cache, true, context)?;
        refresh_retrieval(&mut connection, root, files, need_porter, context, notices)?;
        Ok(connection)
    };
    match run() {
        Ok(connection) => Ok(RetrievalDb {
            connection,
            _lock: Some(lock),
        }),
        Err(SearchError::Index(error)) if is_curable(&error) => {
            drop(lock);
            let recovery = lock_index(&cache, context, fs::File::try_lock)?;
            if let Some(original) = original {
                discard_retrieval(&cache, &original)?;
            }
            let connection = run()?;
            Ok(RetrievalDb {
                connection,
                _lock: Some(recovery),
            })
        }
        Err(error) => Err(error),
    }
}

/// Writes an immutable, crash-safe snapshot of `connection` under
/// `.wiki/cache/snapshots/<snapshot_id>.v5.db` and returns its `snapshot_id`.
pub(crate) fn create_snapshot(
    root: &Path,
    connection: &Connection,
    files: &[&RelativePath],
    context: Context<'_>,
) -> Result<String, SearchError> {
    let snapshot_id = compute_manifest_digest(root, files, context)?;
    let snap_dir = root.join(CACHE).join(SNAPSHOTS_DIR);
    fs::create_dir_all(&snap_dir).map_err(|error| SearchError::Cache {
        path: snap_dir.clone(),
        error,
    })?;
    let final_path = snap_dir.join(format!("{snapshot_id}.v5.db"));
    if let Ok(meta) = fs::symlink_metadata(&final_path) {
        if meta.is_symlink() || (meta.is_file() && meta.nlink() > 1) {
            return Err(SearchError::LinkedDatabase);
        }
        if meta.is_file() {
            return Ok(snapshot_id);
        }
    }
    let seq = SNAPSHOT_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = snap_dir.join(format!(".{snapshot_id}.{}.{seq}.tmp", std::process::id()));
    let _ = fs::remove_file(&tmp_path);
    let tmp_str = tmp_path.to_str().ok_or_else(|| SearchError::Cache {
        path: tmp_path.clone(),
        error: io::Error::other("snapshot path is not valid UTF-8"),
    })?;
    connection.execute("VACUUM INTO ?", (tmp_str,))?;
    fs::rename(&tmp_path, &final_path).map_err(|error| SearchError::Cache {
        path: final_path,
        error,
    })?;
    Ok(snapshot_id)
}

/// Collects summary counts from an open Schema v5 database.
pub(crate) fn read_stats(
    connection: &Connection,
    snapshot_id: Option<String>,
) -> Result<RetrievalBuildStats, SearchError> {
    let pages: i64 = connection.query_row("SELECT COUNT(*) FROM pages", (), |r| r.get(0))?;
    let chunks: i64 = connection.query_row("SELECT COUNT(*) FROM chunks", (), |r| r.get(0))?;
    let entities: i64 = connection.query_row("SELECT COUNT(*) FROM entities", (), |r| r.get(0))?;
    let edges: i64 = connection.query_row("SELECT COUNT(*) FROM edges", (), |r| r.get(0))?;
    let porter_enabled = is_porter_enabled(connection)?;
    Ok(RetrievalBuildStats {
        pages: usize::try_from(pages).unwrap_or(0),
        chunks: usize::try_from(chunks).unwrap_or(0),
        entities: usize::try_from(entities).unwrap_or(0),
        edges: usize::try_from(edges).unwrap_or(0),
        porter_enabled,
        snapshot_id,
    })
}

/// Returns whether `notes_porter_fts` has been populated for this database.
pub(crate) fn is_porter_enabled(connection: &Connection) -> Result<bool, SearchError> {
    let value: Option<String> = connection
        .prepare("SELECT value FROM meta WHERE key = 'porter_enabled'")?
        .query_map((), |row| row.get::<_, Option<String>>(0))?
        .next()
        .transpose()?
        .flatten();
    Ok(value.as_deref() == Some("1"))
}

/// Validates a snapshot identifier (8..=64 lowercase ASCII hex chars).
fn is_valid_snapshot_id(value: &str) -> bool {
    (8..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Computes a deterministic 16-hex-char manifest digest over `(path, mtime_ns, size)`.
fn compute_manifest_digest(
    root: &Path,
    files: &[&RelativePath],
    context: Context<'_>,
) -> Result<String, SearchError> {
    let mut sorted: Vec<&RelativePath> = files.to_vec();
    sorted.sort_unstable_by(|l, r| l.as_str().cmp(r.as_str()));
    sorted.dedup();
    let mut hasher = Sha256::new();
    hasher.update(RETRIEVAL_SCHEMA_VERSION.as_bytes());
    for file in sorted {
        context.check_interrupt()?;
        let Ok(meta) = fs::symlink_metadata(root.join(file.as_str())) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        hasher.update(file.as_str().as_bytes());
        hasher.update([0_u8]);
        hasher.update(meta.mtime().to_le_bytes());
        hasher.update(meta.mtime_nsec().to_le_bytes());
        hasher.update(meta.size().to_le_bytes());
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Refuses symlinks, hardlinks, and non-files at `.wiki/cache/retrieval.v5.db`
/// and its SQLite companion files, matching `search::check_files`.
fn check_retrieval_files(cache: &Path) -> Result<RetrievalFiles, SearchError> {
    let mut database = None;
    let mut empty = true;
    let mut pending = false;
    let mut rollback = false;
    let mut companion = false;
    let mut readonly = false;
    for suffix in DATABASE_SUFFIXES.into_iter().rev() {
        let path = cache.join(format!("{RETRIEVAL_DATABASE}{suffix}"));
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(SearchError::Cache { path, error }),
        };
        if metadata.is_symlink() || (metadata.is_file() && metadata.nlink() > 1) {
            return Err(SearchError::LinkedDatabase);
        }
        if !metadata.is_file() {
            return Err(SearchError::NotFile { suffix });
        }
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
    Ok(RetrievalFiles {
        database,
        pending,
        rollback,
        readonly,
    })
}

/// Opens `.wiki/cache/retrieval.v5.db`, creating `.wiki/cache/.gitignore` when missing.
/// When the cache or WAL is read-only, falls back to a private temporary database
/// rather than unlinking files another reader or writer may be using.
fn open_retrieval(
    cache: &Path,
    allow_readonly_fallback: bool,
    context: Context<'_>,
) -> Result<Connection, SearchError> {
    let files = check_retrieval_files(cache)?;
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
        if allow_readonly_fallback {
            let connection = Connection::open("")?;
            connection.execute_batch(
                "PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;",
            )?;
            return Ok(connection);
        }
        return Err(SearchError::UnknownDatabase);
    }
    if files.pending && files.database.is_some() {
        // Verify we can open cleanly without discarding a live journal.
        let probe = Connection::open_with_flags(
            cache.join(RETRIEVAL_DATABASE),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        probe.busy_timeout(BUSY_TIMEOUT)?;
    }
    Ok(connect_retrieval(&cache.join(RETRIEVAL_DATABASE))?)
}

/// Safely removes `.wiki/cache/retrieval.v5.db` and its WAL companion files
/// during corruption recovery only if the database inode is unchanged, writable,
/// and has no rollback journal.
fn discard_retrieval(cache: &Path, original: &fs::Metadata) -> Result<(), SearchError> {
    let before = Some((original.dev(), original.ino()));
    let files = check_retrieval_files(cache)?;
    if files.database != before {
        return Ok(());
    }
    if files.readonly || files.rollback {
        return Err(SearchError::UnknownDatabase);
    }
    discard_retrieval_files(cache)
}

/// Removes `.wiki/cache/retrieval.v5.db` and its WAL companion files after
/// callers have verified safety under the exclusive cache lock.
fn discard_retrieval_files(cache: &Path) -> Result<(), SearchError> {
    for suffix in DATABASE_SUFFIXES.into_iter().rev() {
        let path = cache.join(format!("{RETRIEVAL_DATABASE}{suffix}"));
        match fs::remove_file(&path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(SearchError::Cache { path, error });
            }
            _ => {}
        }
    }
    Ok(())
}

/// Connects to the Schema v5 SQLite database with tuned pragmas.
fn connect_retrieval(path: &Path) -> Result<Connection, rusqlite::Error> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let mode: String = connection.query_row("PRAGMA journal_mode", (), |row| row.get(0))?;
    if mode != "wal" {
        connection.execute_batch("PRAGMA page_size=8192;")?;
        connection.query_row("PRAGMA journal_mode=WAL", (), |_| Ok(()))?;
    }
    connection.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;",
    )?;
    Ok(connection)
}

/// Returns whether a Schema v5 database corruption error is curable by rebuild.
/// Read-only or lock errors never justify unlinking a cache database.
fn is_curable(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// Read-only freshness check for `.wiki/cache/retrieval.v5.db`.
fn is_current(
    connection: &Connection,
    present: &HashMap<&str, PagePresent<'_>>,
    need_porter: bool,
    context: Context<'_>,
) -> Result<bool, SearchError> {
    context.check_interrupt()?;
    let result: Result<bool, rusqlite::Error> = (|| {
        let version: Option<String> = connection
            .prepare("SELECT value FROM meta WHERE key = 'schema_version'")?
            .query_map((), |row| row.get::<_, Option<String>>(0))?
            .next()
            .transpose()?
            .flatten();
        if version.as_deref() != Some(RETRIEVAL_SCHEMA_VERSION) {
            return Ok(false);
        }
        if need_porter {
            let porter: Option<String> = connection
                .prepare("SELECT value FROM meta WHERE key = 'porter_enabled'")?
                .query_map((), |row| row.get::<_, Option<String>>(0))?
                .next()
                .transpose()?
                .flatten();
            if porter.as_deref() != Some("1") {
                return Ok(false);
            }
        }
        let mut statement = connection.prepare("SELECT path, mtime_ns, size FROM pages")?;
        let mut rows = statement.query(())?;
        let mut count = 0_usize;
        while let Some(row) = rows.next()? {
            if count & 0xfff == 0 && context.check_interrupt().is_err() {
                return Ok(false);
            }
            let path = row.get_ref(0)?.as_str()?;
            let sig = FileSig {
                mtime_ns: row.get(1)?,
                size: row.get(2)?,
            };
            if present.get(path).map(|p| p.sig) != Some(sig) {
                return Ok(false);
            }
            count += 1;
        }
        Ok(count == present.len())
    })();
    context.check_interrupt()?;
    match result {
        Ok(current) => Ok(current),
        Err(rusqlite::Error::SqliteFailure(failure, _))
            if failure.extended_code == SQLITE_ERROR =>
        {
            Ok(false)
        }
        Err(error) => Err(error.into()),
    }
}

/// Incrementally reconciles `.wiki/cache/retrieval.v5.db` with `files`.
fn refresh_retrieval(
    connection: &mut Connection,
    root: &Path,
    files: &[&RelativePath],
    need_porter: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<(), SearchError> {
    let mut sorted: Vec<&RelativePath> = files.to_vec();
    sorted.sort_unstable_by(|left, right| left.as_str().split('/').cmp(right.as_str().split('/')));
    sorted.dedup();

    let stats = parallel::map(&sorted, context, |path| {
        let Ok(metadata) = fs::symlink_metadata(root.join(path.as_str())) else {
            return Ok::<_, SearchError>(None);
        };
        if !metadata.is_file() {
            return Ok(None);
        }
        let mtime = mtime_ns(metadata.mtime(), metadata.mtime_nsec());
        let size = i64::try_from(metadata.size()).expect("file size should fit i64");
        Ok(Some((
            path.as_str(),
            *path,
            FileSig {
                mtime_ns: mtime,
                size,
            },
        )))
    })?;

    let mut present: HashMap<&str, PagePresent<'_>> = HashMap::with_capacity(stats.len());
    for (key, file, sig) in stats.into_iter().flatten() {
        present.insert(
            key,
            PagePresent {
                file,
                sig,
                page_id: None,
                unchanged: false,
            },
        );
    }

    if is_current(connection, &present, need_porter, context)? {
        return Ok(());
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure_schema(&transaction)?;

    let porter_already: bool = transaction
        .prepare("SELECT value FROM meta WHERE key = 'porter_enabled'")?
        .query_map((), |row| row.get::<_, Option<String>>(0))?
        .next()
        .transpose()?
        .flatten()
        .as_deref()
        == Some("1");
    let enable_porter = porter_already || need_porter;
    let backfill_porter = need_porter && !porter_already;

    let mut removed_page_ids: Vec<i64> = Vec::new();
    {
        let mut stmt = transaction.prepare("SELECT id, path, mtime_ns, size FROM pages")?;
        let mut rows = stmt.query(())?;
        while let Some(row) = rows.next()? {
            let page_id: i64 = row.get(0)?;
            let path = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
            let sig = FileSig {
                mtime_ns: row.get(2)?,
                size: row.get(3)?,
            };
            if let Some(entry) = present.get_mut(path) {
                entry.page_id = Some(page_id);
                if entry.sig == sig {
                    entry.unchanged = true;
                }
            } else {
                removed_page_ids.push(page_id);
            }
        }
    }

    // Delete removed pages (explicitly deleting FTS5 virtual rows first!).
    for page_id in &removed_page_ids {
        delete_page_and_fts(&transaction, *page_id)?;
    }

    let mut changed: Vec<&str> = present
        .iter()
        .filter(|(_, entry)| !entry.unchanged)
        .map(|(&path, _)| path)
        .collect();
    changed.sort_unstable();

    let extracted = parallel::map(&changed, context, |&path| {
        let entry = present[path];
        extract_page_file(root, entry.file)
    })?;

    // Track entity cache and wikilinks for deferred cross-page edge resolution.
    let mut entity_cache: HashMap<(String, String), i64> = HashMap::new();
    {
        let mut stmt = transaction.prepare("SELECT id, kind, normalized FROM entities")?;
        let mut rows = stmt.query(())?;
        while let Some(row) = rows.next()? {
            entity_cache.insert((row.get(1)?, row.get(2)?), row.get(0)?);
        }
    }

    let mut pending_wikilinks: Vec<(i64, String, String)> = Vec::new();
    let mut pending_notices: Vec<Notice> = Vec::new();

    for (&path, outcome) in changed.iter().zip(extracted) {
        let entry = present[path];
        if let Some(old_id) = entry.page_id {
            delete_page_and_fts(&transaction, old_id)?;
        }
        let ReadPageOutcome::Extracted(page) = outcome else {
            pending_notices.push(Notice::ReadSkip {
                path: path.to_owned(),
            });
            continue;
        };
        let folder = PurePath::parent_of(path);
        transaction.execute(
            "INSERT INTO pages(path, folder, mtime_ns, size, digest, title, event_us, \
             created_us, updated_us, memory_id, sequence) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![
                path,
                folder,
                entry.sig.mtime_ns,
                entry.sig.size,
                &page.digest[..],
                &page.title,
                page.event_us,
                page.created_us,
                page.updated_us,
                page.revision.memory_id.as_deref(),
                page.revision.sequence,
            ],
        )?;
        let page_id = transaction.last_insert_rowid();

        // Explicit `supersedes` links.
        let effective_us = page
            .event_us
            .or(page.updated_us)
            .or(page.created_us)
            .unwrap_or(0);
        for older_id in &page.revision.supersedes {
            if page.revision.memory_id.as_deref() == Some(older_id.as_str()) {
                continue;
            }
            transaction.execute(
                "INSERT OR IGNORE INTO revisions(newer_id, older_memory_id, effective_us) \
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![page_id, older_id.as_str(), effective_us],
            )?;
        }

        // Insert chunks, FTS5 rows, and previous/next sequential edges.
        let mut chunk_ids: Vec<(i64, usize, usize)> = Vec::with_capacity(page.chunks.len());
        let mut prev_chunk_id: Option<i64> = None;
        for chunk in &page.chunks {
            transaction.execute(
                "INSERT INTO chunks(page_id, ordinal, byte_start, byte_end, line_start, line_end, \
                 heading, heading_line, event_us, sequence, role, text) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    page_id,
                    i64::try_from(chunk.ordinal).unwrap_or(0),
                    i64::try_from(chunk.byte_start).unwrap_or(0),
                    i64::try_from(chunk.byte_end).unwrap_or(0),
                    i64::try_from(chunk.line_start).unwrap_or(1),
                    i64::try_from(chunk.line_end).unwrap_or(1),
                    &chunk.heading,
                    chunk.heading_line.and_then(|l| i64::try_from(l).ok()),
                    chunk.event_us,
                    chunk.sequence,
                    chunk.role.as_deref(),
                    &chunk.text,
                ],
            )?;
            let chunk_id = transaction.last_insert_rowid();
            transaction.execute(
                "INSERT INTO notes_chunks_fts(rowid, title, heading, tags, body) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    chunk_id,
                    &page.title,
                    &chunk.heading,
                    &page.tags,
                    &chunk.text
                ],
            )?;
            if enable_porter {
                transaction.execute(
                    "INSERT INTO notes_porter_fts(rowid, title, heading, tags, body) \
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![
                        chunk_id,
                        &page.title,
                        &chunk.heading,
                        &page.tags,
                        &chunk.text
                    ],
                )?;
            }
            if let Some(prev_id) = prev_chunk_id {
                transaction.execute(
                    "INSERT OR IGNORE INTO edges(src, dst, kind, weight) VALUES (?1, ?2, 'next', 0.6)",
                    (prev_id, chunk_id),
                )?;
                transaction.execute(
                    "INSERT OR IGNORE INTO edges(src, dst, kind, weight) VALUES (?1, ?2, 'previous', 0.6)",
                    (chunk_id, prev_id),
                )?;
            }
            prev_chunk_id = Some(chunk_id);
            chunk_ids.push((chunk_id, chunk.line_start, chunk.line_end));
        }

        // Insert entity mentions mapped to their enclosing chunk.
        for anchor in &page.anchors {
            let Some(chunk_id) = chunk_for_line(&chunk_ids, anchor.line) else {
                continue;
            };
            let entity_id = ensure_entity(
                &transaction,
                &mut entity_cache,
                anchor.kind,
                &anchor.normalized,
                &anchor.display,
            )?;
            transaction.execute(
                "INSERT OR IGNORE INTO mentions(entity_id, chunk_id, line) VALUES (?1, ?2, ?3)",
                rusqlite::params![entity_id, chunk_id, i64::try_from(anchor.line).unwrap_or(1)],
            )?;
        }

        // Record wikilinks to resolve into chunk->chunk edges once all pages exist.
        for wl in &page.wikilinks {
            if let Some(chunk_id) = chunk_for_line(&chunk_ids, wl.line) {
                pending_wikilinks.push((chunk_id, path.to_owned(), wl.page_target.clone()));
            }
        }
    }

    // Backfill Porter table for unchanged rows when Porter is newly enabled.
    if backfill_porter {
        transaction.execute("DELETE FROM notes_porter_fts", ())?;
        transaction.execute(
            "INSERT INTO notes_porter_fts(rowid, title, heading, tags, body) \
             SELECT rowid, title, heading, tags, body FROM notes_chunks_fts",
            (),
        )?;
    }

    // Resolve wikilink edges for newly indexed chunks and supersession edges across all pages.
    if !pending_wikilinks.is_empty() || !changed.is_empty() || !removed_page_ids.is_empty() {
        resolve_cross_page_edges(&transaction, &pending_wikilinks)?;
    }

    transaction.execute(
        "INSERT INTO meta(key, value) VALUES('porter_enabled', ?) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        (if enable_porter { "1" } else { "0" },),
    )?;

    transaction.commit()?;
    notices.extend(pending_notices);
    Ok(())
}

/// Deletes a page and explicitly removes its chunks' FTS5 virtual table rows
/// before `ON DELETE CASCADE` removes the chunks.
fn delete_page_and_fts(transaction: &Transaction<'_>, page_id: i64) -> Result<(), rusqlite::Error> {
    let mut stmt = transaction.prepare("SELECT id FROM chunks WHERE page_id = ?1")?;
    let ids: Vec<i64> = stmt
        .query_map((page_id,), |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    if !ids.is_empty() {
        let mut del_chunks =
            transaction.prepare("DELETE FROM notes_chunks_fts WHERE rowid = ?1")?;
        let mut del_porter =
            transaction.prepare("DELETE FROM notes_porter_fts WHERE rowid = ?1")?;
        for id in ids {
            del_chunks.execute((id,))?;
            del_porter.execute((id,))?;
        }
    }
    transaction.execute("DELETE FROM pages WHERE id = ?1", (page_id,))?;
    Ok(())
}

/// Inserts or looks up an entity row using the in-memory `cache`.
fn ensure_entity(
    transaction: &Transaction<'_>,
    cache: &mut HashMap<(String, String), i64>,
    kind: AnchorKind,
    normalized: &str,
    display: &str,
) -> Result<i64, rusqlite::Error> {
    let key = (kind.as_str().to_owned(), normalized.to_owned());
    if let Some(&id) = cache.get(&key) {
        return Ok(id);
    }
    transaction.execute(
        "INSERT OR IGNORE INTO entities(kind, normalized, display) VALUES (?1, ?2, ?3)",
        (kind.as_str(), normalized, display),
    )?;
    let id: i64 = transaction.query_row(
        "SELECT id FROM entities WHERE kind = ?1 AND normalized = ?2",
        (kind.as_str(), normalized),
        |row| row.get(0),
    )?;
    cache.insert(key, id);
    Ok(id)
}

/// Resolves wikilink targets and explicit `supersedes` chains into `edges`.
fn resolve_cross_page_edges(
    transaction: &Transaction<'_>,
    pending_wikilinks: &[(i64, String, String)],
) -> Result<(), rusqlite::Error> {
    // Map normalized page path / stem -> first chunk id of that page.
    let mut path_to_chunk: HashMap<String, i64> = HashMap::new();
    let mut stem_to_chunk: HashMap<String, Option<i64>> = HashMap::new();
    {
        let mut stmt = transaction.prepare(
            "SELECT p.path, c.id FROM pages p \
             JOIN chunks c ON c.page_id = p.id AND c.ordinal = 0",
        )?;
        let mut rows = stmt.query(())?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let chunk_id: i64 = row.get(1)?;
            let no_ext = path.strip_suffix(".md").unwrap_or(&path).to_owned();
            path_to_chunk.insert(text::lower(&path), chunk_id);
            path_to_chunk.insert(text::lower(&no_ext), chunk_id);
            let stem = text::lower(PurePath::stem_of(&path));
            stem_to_chunk
                .entry(stem)
                .and_modify(|existing| *existing = None)
                .or_insert(Some(chunk_id));
        }
    }

    for (src_chunk, src_path, target) in pending_wikilinks {
        let cleaned = target.trim_start_matches('/');
        let key = text::lower(cleaned.strip_suffix(".md").unwrap_or(cleaned));
        let dst = path_to_chunk
            .get(&key)
            .copied()
            .or_else(|| {
                // Try sibling relative to source folder.
                let parent = PurePath::parent_of(src_path);
                if parent.is_empty() {
                    None
                } else {
                    let rel = text::lower(&format!("{parent}/{cleaned}"));
                    path_to_chunk
                        .get(rel.strip_suffix(".md").unwrap_or(&rel))
                        .copied()
                }
            })
            .or_else(|| stem_to_chunk.get(&key).copied().flatten());
        if let Some(dst_chunk) = dst
            && dst_chunk != *src_chunk
        {
            transaction.execute(
                "INSERT OR IGNORE INTO edges(src, dst, kind, weight) \
                 VALUES (?1, ?2, 'wikilink', 1.0)",
                (*src_chunk, dst_chunk),
            )?;
        }
    }

    // Wire `supersedes` edges between ordinal-0 chunks of newer and older pages.
    transaction.execute(
        "INSERT OR IGNORE INTO edges(src, dst, kind, weight) \
         SELECT cn.id, co.id, 'supersedes', 1.0 \
         FROM revisions r \
         JOIN pages po ON po.memory_id = r.older_memory_id \
         JOIN chunks cn ON cn.page_id = r.newer_id AND cn.ordinal = 0 \
         JOIN chunks co ON co.page_id = po.id AND co.ordinal = 0 \
         WHERE cn.id != co.id",
        (),
    )?;

    Ok(())
}

/// Finds the chunk ID containing 1-based physical `line`.
fn chunk_for_line(chunks: &[(i64, usize, usize)], line: usize) -> Option<i64> {
    chunks
        .iter()
        .find(|&&(_, start, end)| line >= start && line <= end)
        .or_else(|| chunks.first())
        .map(|&(id, _, _)| id)
}

/// Ensures Schema v5 tables and indexes exist in `transaction`.
fn ensure_schema(transaction: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    transaction.execute(
        "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        (),
    )?;
    let version: Option<String> = transaction
        .prepare("SELECT value FROM meta WHERE key = 'schema_version'")?
        .query_map((), |row| row.get::<_, Option<String>>(0))?
        .next()
        .transpose()?
        .flatten();
    if version.is_some_and(|v| v != RETRIEVAL_SCHEMA_VERSION) {
        transaction.execute_batch(
            "DROP TABLE IF EXISTS edges;
             DROP TABLE IF EXISTS mentions;
             DROP TABLE IF EXISTS entities;
             DROP TABLE IF EXISTS revisions;
             DROP TABLE IF EXISTS notes_porter_fts;
             DROP TABLE IF EXISTS notes_chunks_fts;
             DROP TABLE IF EXISTS chunks;
             DROP TABLE IF EXISTS pages;",
        )?;
    }
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS pages (
            id INTEGER PRIMARY KEY,
            path TEXT NOT NULL UNIQUE,
            folder TEXT NOT NULL,
            mtime_ns INTEGER NOT NULL,
            size INTEGER NOT NULL,
            digest BLOB NOT NULL,
            title TEXT NOT NULL,
            event_us INTEGER,
            created_us INTEGER,
            updated_us INTEGER,
            memory_id TEXT,
            sequence INTEGER
        );
        CREATE INDEX IF NOT EXISTS pages_event ON pages(event_us, id);
        CREATE INDEX IF NOT EXISTS pages_updated ON pages(updated_us, id);
        CREATE INDEX IF NOT EXISTS pages_memory_id ON pages(memory_id);

        CREATE TABLE IF NOT EXISTS chunks (
            id INTEGER PRIMARY KEY,
            page_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
            ordinal INTEGER NOT NULL,
            byte_start INTEGER NOT NULL,
            byte_end INTEGER NOT NULL,
            line_start INTEGER NOT NULL,
            line_end INTEGER NOT NULL,
            heading TEXT NOT NULL,
            heading_line INTEGER,
            event_us INTEGER,
            sequence INTEGER,
            role TEXT,
            text TEXT NOT NULL,
            UNIQUE(page_id, ordinal),
            CHECK(byte_start <= byte_end),
            CHECK(line_start <= line_end)
        );
        CREATE INDEX IF NOT EXISTS chunks_event ON chunks(event_us, page_id);
        CREATE INDEX IF NOT EXISTS chunks_page_ordinal ON chunks(page_id, ordinal);

        CREATE VIRTUAL TABLE IF NOT EXISTS notes_chunks_fts USING fts5(
            title,
            heading,
            tags,
            body,
            tokenize='unicode61 remove_diacritics 2',
            prefix='2 3'
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS notes_porter_fts USING fts5(
            title,
            heading,
            tags,
            body,
            tokenize='porter unicode61 remove_diacritics 2'
        );

        CREATE TABLE IF NOT EXISTS revisions (
            newer_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
            older_memory_id TEXT NOT NULL,
            effective_us INTEGER NOT NULL,
            PRIMARY KEY(newer_id, older_memory_id)
        );
        CREATE INDEX IF NOT EXISTS revisions_older ON revisions(older_memory_id, effective_us);

        CREATE TABLE IF NOT EXISTS entities (
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            normalized TEXT NOT NULL,
            display TEXT NOT NULL,
            UNIQUE(kind, normalized)
        );

        CREATE TABLE IF NOT EXISTS mentions (
            entity_id INTEGER NOT NULL REFERENCES entities(id) ON DELETE CASCADE,
            chunk_id INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
            line INTEGER NOT NULL,
            PRIMARY KEY(entity_id, chunk_id, line)
        );
        CREATE INDEX IF NOT EXISTS mentions_chunk ON mentions(chunk_id, entity_id);

        CREATE TABLE IF NOT EXISTS edges (
            src INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
            dst INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
            kind TEXT NOT NULL,
            weight REAL NOT NULL,
            PRIMARY KEY(src, dst, kind)
        );
        CREATE INDEX IF NOT EXISTS edges_reverse ON edges(dst, kind, src);",
    )?;
    transaction.execute(
        "INSERT INTO meta(key, value) VALUES('schema_version', ?1) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        (RETRIEVAL_SCHEMA_VERSION,),
    )?;
    Ok(())
}

/// Reads and extracts chunks, metadata, anchors, and wikilinks from one file.
fn extract_page_file(root: &Path, relative: &RelativePath) -> Result<ReadPageOutcome, SearchError> {
    let raw = match read::read_page(root, Path::new(relative.as_str())) {
        Ok(bytes) => bytes,
        Err(ReadError::Os { path, error }) if error.kind() == io::ErrorKind::OutOfMemory => {
            return Err(SearchError::Read(ReadError::Os { path, error }));
        }
        Err(ReadError::Decode { .. } | ReadError::NotFile { .. } | ReadError::IndexLink { .. }) => {
            return Ok(ReadPageOutcome::Unreadable);
        }
        Err(ReadError::Os { .. }) => return Ok(ReadPageOutcome::Failed),
    };
    let digest: [u8; 32] = Sha256::digest(&raw).into();
    let Ok(line_map) = LineMap::from_raw_bytes(&raw) else {
        return Ok(ReadPageOutcome::Unreadable);
    };

    let (frontmatter, body) = wiki_format::parse_page(&line_map.text);
    let body_offset = line_map.text.len() - body.len();
    let body_first_line_idx = line_map
        .line_index_for_decoded_offset(body_offset)
        .unwrap_or(0);

    let title = frontmatter
        .as_ref()
        .and_then(|fm| {
            fm.title()
                .ok()
                .filter(|t| !t.is_empty())
                .or_else(|| fm.name().ok().flatten().filter(|n| !n.is_empty()))
        })
        .unwrap_or_else(|| PurePath::stem_of(relative.as_str()).to_owned());
    let tags = frontmatter
        .as_ref()
        .and_then(|fm| fm.read_field("tags").ok().flatten())
        .map(Cow::into_owned)
        .unwrap_or_default();
    let dates = extract_page_dates(frontmatter.as_ref(), &title);
    let revision = extract_revision_spec(frontmatter.as_ref());

    let chunks = chunk_page(
        &line_map,
        body_first_line_idx,
        dates.event_at,
        revision.sequence,
    );
    let (anchors, wikilinks) = extract_anchors(body, body_first_line_idx + 1);

    Ok(ReadPageOutcome::Extracted(Box::new(ExtractedPage {
        title,
        tags,
        digest,
        event_us: dates.event_at,
        created_us: dates.created_at,
        updated_us: dates.updated_at,
        revision,
        chunks,
        anchors,
        wikilinks,
    })))
}

/// Splits a page into deterministic 256–384 token sub-document chunks with
/// 48-token overlap on oversized splits and a hard 32 KiB UTF-8 ceiling.
pub(crate) fn chunk_page(
    line_map: &LineMap,
    body_first_line_idx: usize,
    page_event_us: Option<i64>,
    page_sequence: Option<i64>,
) -> Vec<ExtractedChunk> {
    if line_map.lines.is_empty() {
        return vec![ExtractedChunk {
            ordinal: 0,
            byte_start: 0,
            byte_end: 0,
            line_start: 1,
            line_end: 1,
            heading: String::new(),
            heading_line: None,
            event_us: page_event_us,
            sequence: page_sequence,
            role: None,
            text: String::new(),
        }];
    }

    let start_idx = body_first_line_idx.min(line_map.lines.len() - 1);
    let mut chunks: Vec<ExtractedChunk> = Vec::new();
    let mut cur_start: Option<usize> = None;
    let mut cur_end = start_idx;
    let mut cur_tokens = 0_usize;
    let mut cur_bytes = 0_usize;
    let mut cur_heading_idx = line_map.lines[start_idx].enclosing_heading;
    let mut fence: Option<(u8, usize, bool)> = None;

    let mut flush = |c_start: usize, c_end: usize| {
        let raw_text = line_map.slice_lines(c_start, c_end);
        let trimmed = text::strip(raw_text);
        if trimmed.is_empty() && !chunks.is_empty() {
            return;
        }
        let heading_rec = line_map.heading_for_line(c_start);
        let heading = heading_rec.map(|h| h.text.clone()).unwrap_or_default();
        let heading_line = heading_rec.map(|h| h.line_number);
        let event_us = heading_rec
            .and_then(|h| h.date.as_ref().map(|(_, ts)| *ts))
            .or(page_event_us);
        let role = detect_role(raw_text);
        let span = line_map.span_for_lines(c_start, c_end);

        // Enforce hard 32 KiB UTF-8 safety ceiling (splitting cleanly on char boundaries).
        if raw_text.len() <= MAX_CHUNK_BYTES {
            let ordinal = chunks.len();
            chunks.push(ExtractedChunk {
                ordinal,
                byte_start: span.byte_start,
                byte_end: span.byte_end,
                line_start: span.line_start,
                line_end: span.line_end,
                heading,
                heading_line,
                event_us,
                sequence: page_sequence,
                role,
                text: raw_text.to_owned(),
            });
        } else {
            let mut offset = 0_usize;
            while offset < raw_text.len() {
                let end =
                    raw_text.floor_char_boundary((offset + MAX_CHUNK_BYTES).min(raw_text.len()));
                let piece = &raw_text[offset..end];
                let ordinal = chunks.len();
                chunks.push(ExtractedChunk {
                    ordinal,
                    byte_start: span.byte_start + offset as u64,
                    byte_end: (span.byte_start + end as u64).min(span.byte_end),
                    line_start: span.line_start,
                    line_end: span.line_end,
                    heading: heading.clone(),
                    heading_line,
                    event_us,
                    sequence: page_sequence,
                    role: role.clone(),
                    text: piece.to_owned(),
                });
                if end >= raw_text.len() {
                    break;
                }
                offset = end;
            }
        }
    };

    for idx in start_idx..line_map.lines.len() {
        let line_text = line_map.slice_lines(idx, idx);
        let line_heading = line_map.lines[idx].enclosing_heading;

        // Track non-transcript code fences so we avoid breaking inside code blocks when small.
        if let Some((fc, fl, is_transcript)) = fence {
            if is_closing_fence(line_text, fc, fl) {
                fence = None;
            } else if !is_transcript {
                // Keep code lines grouped with the active chunk unless hitting hard byte ceiling.
            }
        } else if let Some((fc, fl)) = opening_fence(line_text) {
            let trimmed = line_text.trim_start_matches(' ');
            let info = text::lower(text::strip(&trimmed[fl..]));
            let is_transcript = fc == b'~' && (info == "text" || info.is_empty());
            fence = Some((fc, fl, is_transcript));
        }

        let line_tokens = text::split(line_text).count();
        let line_bytes = line_text.len() + 1;

        let heading_changed = line_heading != cur_heading_idx;
        let is_turn_boundary = is_conversation_turn_start(line_text);
        let is_blank = text::strip(line_text).is_empty();

        if let Some(c_start) = cur_start {
            let exceeds_max = cur_tokens + line_tokens > TARGET_CHUNK_MAX_TOKENS
                || cur_bytes + line_bytes > MAX_CHUNK_BYTES;
            let good_soft_break =
                cur_tokens >= TARGET_CHUNK_MIN_TOKENS && (is_blank || is_turn_boundary);

            if (heading_changed && cur_tokens > 0) || good_soft_break || exceeds_max {
                flush(c_start, cur_end);
                // Carry ~48 tokens of overlap only when splitting within the SAME heading.
                if !heading_changed && exceeds_max {
                    let mut back = cur_end;
                    let mut overlap_tokens = 0_usize;
                    while back > c_start && overlap_tokens < CHUNK_OVERLAP_TOKENS {
                        overlap_tokens += text::split(line_map.slice_lines(back, back)).count();
                        if overlap_tokens >= CHUNK_OVERLAP_TOKENS {
                            break;
                        }
                        back -= 1;
                    }
                    cur_start = Some(back);
                    cur_end = idx;
                    cur_tokens = text::split(line_map.slice_lines(back, idx)).count();
                    cur_bytes = line_map.slice_lines(back, idx).len();
                } else {
                    cur_start = Some(idx);
                    cur_end = idx;
                    cur_tokens = line_tokens;
                    cur_bytes = line_bytes;
                }
                cur_heading_idx = line_heading;
                continue;
            }
            cur_end = idx;
            cur_tokens += line_tokens;
            cur_bytes += line_bytes;
        } else {
            cur_start = Some(idx);
            cur_end = idx;
            cur_tokens = line_tokens;
            cur_bytes = line_bytes;
            cur_heading_idx = line_heading;
        }
    }

    if let Some(c_start) = cur_start {
        flush(c_start, cur_end);
    }

    if chunks.is_empty() {
        let last = line_map.lines.len() - 1;
        let span = line_map.span_for_lines(start_idx, last);
        chunks.push(ExtractedChunk {
            ordinal: 0,
            byte_start: span.byte_start,
            byte_end: span.byte_end,
            line_start: span.line_start,
            line_end: span.line_end,
            heading: String::new(),
            heading_line: None,
            event_us: page_event_us,
            sequence: page_sequence,
            role: None,
            text: line_map.slice_lines(start_idx, last).to_owned(),
        });
    }

    // Deduplicate identical chunk spans (safety guard).
    let mut seen_spans = BTreeSet::new();
    chunks.retain(|c| seen_spans.insert((c.byte_start, c.byte_end, c.line_start, c.line_end)));
    for (ordinal, chunk) in chunks.iter_mut().enumerate() {
        chunk.ordinal = ordinal;
    }
    chunks
}

/// Detects whether a line opens a new conversation turn (`User:`, `Assistant:`,
/// `**User**:`, `[Turn 12]`, etc.).
fn is_conversation_turn_start(line: &str) -> bool {
    let trimmed = text::strip(line);
    let lower = text::lower(trimmed);
    lower.starts_with("user:")
        || lower.starts_with("assistant:")
        || lower.starts_with("system:")
        || lower.starts_with("**user**")
        || lower.starts_with("**assistant**")
        || lower.starts_with("from:")
}

/// Detects the primary speaker role of a chunk when present.
fn detect_role(chunk_text: &str) -> Option<String> {
    for line in text::split_lines(chunk_text).take(4) {
        let lower = text::lower(text::strip(line));
        if lower.starts_with("user:") || lower.starts_with("**user**") {
            return Some("user".to_owned());
        }
        if lower.starts_with("assistant:") || lower.starts_with("**assistant**") {
            return Some("assistant".to_owned());
        }
    }
    None
}

/// Converts `(seconds, nanoseconds)` to signed `i64` nanoseconds since epoch,
/// saturating for extreme filesystem timestamps outside the `i64` nanosecond range.
fn mtime_ns(seconds: i64, nanoseconds: i64) -> i64 {
    i64::try_from(i128::from(seconds) * 1_000_000_000 + i128::from(nanoseconds)).unwrap_or_else(
        |_| {
            seconds
                .saturating_mul(1_000_000_000)
                .saturating_add(nanoseconds)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_multi_heading_page_with_dates_and_overlap() {
        let mut raw = String::from("---\ntitle: Weekly Log\nevent_date: '2024-03-10'\n---\n");
        raw.push_str("## [2024-03-11] (msg 1)\n");
        for i in 0..420 {
            raw.push_str(&format!("word{i} "));
            if i % 20 == 19 {
                raw.push('\n');
            }
        }
        raw.push_str("\n## [2024-03-15] (msg 2)\nShort updated fact about legacy-aggregator.\n");
        let line_map = LineMap::from_raw_bytes(raw.as_bytes()).expect("valid utf-8");
        let (_, body) = wiki_format::parse_page(&line_map.text);
        let body_offset = line_map.text.len() - body.len();
        let body_idx = line_map
            .line_index_for_decoded_offset(body_offset)
            .unwrap_or(0);
        let chunks = chunk_page(&line_map, body_idx, None, None);
        assert!(
            chunks.len() >= 3,
            "long section should split into multiple chunks + second heading"
        );
        assert!(
            chunks
                .last()
                .expect("last")
                .text
                .contains("legacy-aggregator")
        );
        assert!(chunks.last().expect("last").event_us.is_some());

        let empty = LineMap::from_raw_bytes(b"").expect("empty");
        assert_eq!(chunk_page(&empty, 0, None, None).len(), 1);
        let blank_body =
            LineMap::from_raw_bytes(b"---\ntitle: Blank\n---\n\n   \n").expect("blank");
        let blank_chunks = chunk_page(&blank_body, 3, None, None);
        assert_eq!(blank_chunks.len(), 1);

        let huge_line = format!(
            "User: {}\nAssistant: ok\n",
            "a".repeat(MAX_CHUNK_BYTES + 128)
        );
        let huge_map = LineMap::from_raw_bytes(huge_line.as_bytes()).expect("valid");
        let huge_chunks = chunk_page(&huge_map, 0, None, None);
        assert!(huge_chunks.len() >= 2);
        assert!(huge_chunks.iter().all(|c| c.text.len() <= MAX_CHUNK_BYTES));
        assert_eq!(
            detect_role("Assistant: hello"),
            Some("assistant".to_owned())
        );
        assert!(is_conversation_turn_start("**User**: hi"));
        assert!(!is_valid_snapshot_id("short"));
        assert!(!is_valid_snapshot_id("../etc/passwd"));
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test creates temporary wiki files to exercise incremental v5 lifecycle"
    )]
    fn incremental_refresh_delete_schema_upgrade_and_ambiguous_links_work() -> anyhow::Result<()> {
        use std::sync::atomic::AtomicBool;

        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir_all(root.join("a"))?;
        fs::create_dir_all(root.join("b"))?;
        fs::write(root.join("_index.md"), "---\nname: Root\n---\n\n# Root\n")?;
        fs::write(root.join("a/_index.md"), "---\nname: A\n---\n\n# A\n")?;
        fs::write(root.join("b/_index.md"), "---\nname: B\n---\n\n# B\n")?;
        fs::write(
            root.join("a/shared.md"),
            "---\nname: SharedA\n---\n\n```rust\nlet x = 1;\n```\n~~~~text\nhello transcript\n~~~~\n\
             Links [[shared]] and [[unique]] and [[missing_target]].\n",
        )?;
        fs::write(
            root.join("b/shared.md"),
            "Body without frontmatter or heading.\n",
        )?;
        fs::write(
            root.join("unique.md"),
            "---\ntitle: Unique\n---\n\nUnique target body.\n",
        )?;
        fs::write(
            root.join("drop_me.md"),
            "---\ntitle: Drop\n---\n\nWill be deleted.\n",
        )?;
        fs::write(root.join("bad.md"), [0xff_u8, 0xfe_u8])?;

        let running = AtomicBool::new(false);
        let context = Context::new(&running);
        let initial_owned: Vec<RelativePath> = [
            "_index.md",
            "a/_index.md",
            "b/_index.md",
            "a/shared.md",
            "b/shared.md",
            "unique.md",
            "drop_me.md",
            "bad.md",
        ]
        .into_iter()
        .map(|s| RelativePath::walked(s.to_owned()))
        .collect();
        let initial_refs: Vec<&RelativePath> = initial_owned.iter().collect();

        // 1. Initial build with Porter enabled.
        let mut notices = Vec::new();
        let conn = open_and_refresh(root, &initial_refs, true, false, context, &mut notices)?;
        drop(conn);
        assert!(
            notices
                .iter()
                .any(|n| matches!(n, Notice::ReadSkip { path } if path == "bad.md"))
        );

        // 2. Second open with no changes hits `is_current == true` fast path.
        let conn2 = open_and_refresh(root, &initial_refs, true, false, context, &mut notices)?;
        drop(conn2);

        // 3. Modify one page + delete another, then incremental refresh hits `delete_page_and_fts`.
        fs::write(
            root.join("unique.md"),
            "---\ntitle: Unique Revised\n---\n\nRevised unique target body with extra words.\n",
        )?;
        fs::remove_file(root.join("drop_me.md"))?;
        let next_owned: Vec<RelativePath> = [
            "_index.md",
            "a/_index.md",
            "b/_index.md",
            "a/shared.md",
            "b/shared.md",
            "unique.md",
            "bad.md",
        ]
        .into_iter()
        .map(|s| RelativePath::walked(s.to_owned()))
        .collect();
        let next_refs: Vec<&RelativePath> = next_owned.iter().collect();
        let conn3 = open_and_refresh(root, &next_refs, true, false, context, &mut notices)?;
        let count: i64 = conn3.query_row(
            "SELECT COUNT(*) FROM pages WHERE path = 'drop_me.md'",
            (),
            |row| row.get(0),
        )?;
        assert_eq!(count, 0);

        // 4. Snapshot with wrong schema version returns InvalidQuery cleanly.
        let snap_id = create_snapshot(root, &conn3, &next_refs, context)?;
        drop(conn3);
        let snap_path = root
            .join(CACHE)
            .join(SNAPSHOTS_DIR)
            .join(format!("{snap_id}.v5.db"));
        {
            let sc = Connection::open(&snap_path)?;
            sc.execute(
                "UPDATE meta SET value = '99' WHERE key = 'schema_version'",
                (),
            )?;
        }
        assert!(matches!(
            open_snapshot(root, &snap_id),
            Err(SearchError::InvalidQuery { .. })
        ));

        // 5. Old live DB schema version triggers full table drop & clean rebuild.
        let live_path = root.join(CACHE).join("retrieval.v5.db");
        {
            let lc = Connection::open(&live_path)?;
            lc.execute(
                "UPDATE meta SET value = '1' WHERE key = 'schema_version'",
                (),
            )?;
        }
        let conn4 = open_and_refresh(root, &next_refs, false, false, context, &mut notices)?;
        let ver: String = conn4.query_row(
            "SELECT value FROM meta WHERE key = 'schema_version'",
            (),
            |row| row.get(0),
        )?;
        assert_eq!(ver, RETRIEVAL_SCHEMA_VERSION);
        Ok(())
    }
}
