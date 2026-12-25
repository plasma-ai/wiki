//! Opening and recovering the page database. The page and passage indexes
//! share the lock waits, but lock different directories.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use rusqlite::Connection;
use rusqlite::ErrorCode;
use rusqlite::OpenFlags;
use rusqlite::Transaction;
use rusqlite::TransactionBehavior;
use rustix::fs::Access;
use rustix::fs::access;
use rustix::io::Errno;

use crate::context::Context;
use crate::counts::CACHE;
use crate::counts::GITIGNORE;
use crate::filesystem;
use crate::filesystem::FileId;
use crate::filesystem::WriteAtomicError;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::search::DATABASE;
use crate::search::SearchError;
use crate::search::refresh;
use crate::search::schema;
use crate::tracked::INDEX_SUFFIXES;

/// A competing search may hold the lock for an entire rebuild.
pub(super) const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// SQLite returns control between short waits so a signal can stop the writer.
pub(crate) const BUSY_POLL: Duration = Duration::from_millis(50);

/// Directory locks are nonblocking. Sleep between attempts to avoid spinning.
const LOCK_POLL: Duration = Duration::from_millis(10);

/// SQLite page size for a new index, set before enabling write-ahead logging.
const PAGE_BYTES: usize = 8 * 1024;

/// Holds the shared cache lock through ranking and takes exclusive access
/// only for initial creation or a single recovery attempt.
pub(super) fn with_index<T>(
    root: &Path,
    files: &[&RelativePath],
    context: Context<'_>,
    notices: &mut Vec<Notice>,
    select: impl Fn(&Connection) -> Result<T, SearchError>,
) -> Result<T, SearchError> {
    let cache = root.join(CACHE);
    fs::create_dir_all(&cache).map_err(|error| SearchError::Cache {
        path: cache.clone(),
        error,
    })?;
    let shared = lock_index(&cache, context, fs::File::try_lock_shared)?;
    let original = fs::symlink_metadata(cache.join(DATABASE)).ok();
    // Two readers switching SQLite to WAL can both hold read locks,
    // so SQLite fails the upgrade without waiting. Serialize creation
    // before a peer can see a journal beside an empty file.
    let lock = if original.as_ref().is_some_and(|file| file.len() > 0) {
        shared
    } else {
        drop(shared);
        lock_index(&cache, context, fs::File::try_lock)?
    };
    let mut run = || {
        let mut connection = open(&cache, context)?;
        refresh::run(&mut connection, root, files, context, notices, &select)
    };
    match run() {
        Err(error) if is_corrupt(&error) => {
            drop(lock);
            let _recovery = lock_index(&cache, context, fs::File::try_lock)?;
            if let Some(original) = original {
                discard(&cache, FileId::of(&original))?;
            }
            run()
        }
        result => result,
    }
}

/// A missing document is corruption. A busy database or an I/O failure
/// never justifies removing a file.
fn is_corrupt(error: &SearchError) -> bool {
    match error {
        SearchError::MissingDocument => true,
        SearchError::Index(error) => matches!(
            error.sqlite_error_code(),
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
        ),
        _ => false,
    }
}

/// Locks the directory that coordinates access to this index.
pub(crate) fn lock_index(
    path: &Path,
    context: Context<'_>,
    acquire: fn(&fs::File) -> Result<(), fs::TryLockError>,
) -> Result<fs::File, SearchError> {
    let failure = |error| SearchError::Cache {
        path: path.to_path_buf(),
        error,
    };
    let directory = fs::File::open(path).map_err(failure)?;
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        context.check_interrupt()?;
        match acquire(&directory) {
            Ok(()) => return Ok(directory),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(LOCK_POLL);
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(failure(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the index is busy, retry after the other operation finishes",
                )));
            }
            Err(error) => return Err(failure(error.into())),
        }
    }
}

/// Starts an immediate transaction, checking for interrupts between waits.
///
/// Call outside a transaction. Only lock contention is retryable. The
/// connection keeps the short poll timeout until the caller changes it.
pub(crate) fn begin_write<'a>(
    connection: &'a Connection,
    context: Context<'_>,
) -> Result<Transaction<'a>, SearchError> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    connection.busy_timeout(BUSY_POLL)?;
    loop {
        context.check_interrupt()?;
        match Transaction::new_unchecked(connection, TransactionBehavior::Immediate) {
            Err(error)
                if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                    && Instant::now() < deadline => {}
            result => return Ok(result?),
        }
    }
}

/// Opens a private temporary database when the index is read-only.
/// Even a read-only log can have a live writer.
fn open(cache: &Path, context: Context<'_>) -> Result<Connection, SearchError> {
    let files = check_files(cache)?;
    if files.pending || (files.readonly && files.database.is_some()) {
        // Closing the last writable handle can copy a pending log back
        // into the database, even if our only statements were reads.
        let mut connection = open_read_only(cache)?;
        if files.readonly {
            // A damaged local header need not prevent a temporary rebuild.
            // The directory may be writable even when the index is not.
            check_recovery(cache, &mut connection)?;
        } else {
            schema::inspect(&connection.transaction()?)?;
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

fn open_read_only(cache: &Path) -> rusqlite::Result<Connection> {
    let connection =
        Connection::open_with_flags(cache.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    Ok(connection)
}

/// Changing journal mode writes the header, so establish ownership first.
pub(super) fn connect(path: &Path) -> Result<Connection, SearchError> {
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let mode: String = connection.query_row("PRAGMA journal_mode", (), |row| row.get(0))?;
    if mode != "wal" {
        schema::inspect(&connection.transaction()?)?;
        connection.execute_batch(&format!("PRAGMA page_size={PAGE_BYTES};"))?;
        connection.query_row("PRAGMA journal_mode=WAL", (), |_| Ok(()))?;
    }
    connection.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;")?;
    Ok(connection)
}

/// SQLite derives journal names from the database path. The whole cache
/// may be linked, but its individual files must stay together.
#[derive(Default)]
struct IndexFiles {
    /// The device and inode of the database, if it exists.
    database: Option<FileId>,
    /// Whether a journal holds changes that SQLite could apply.
    pending: bool,
    /// Whether the rollback journal holds data that must stay with the database.
    rollback: bool,
    /// Whether the database or its write-ahead log is read-only.
    readonly: bool,
}

fn check_files(cache: &Path) -> Result<IndexFiles, SearchError> {
    let mut files = IndexFiles::default();
    let mut populated = false;
    let mut companion = false;
    // Sample the database last. A peer creating it can publish a journal
    // between probes of an absent database and its companions.
    for suffix in INDEX_SUFFIXES.into_iter().rev() {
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
        files.readonly |= suffix != "-journal"
            && matches!(
                access(&path, Access::WRITE_OK),
                Err(Errno::ACCESS | Errno::ROFS)
            );
        if suffix.is_empty() {
            files.database = Some(FileId::of(&metadata));
            populated = metadata.len() > 0;
        } else if metadata.len() != 0 {
            companion = true;
            files.pending |= suffix != "-shm";
            files.rollback |= suffix == "-journal";
        }
    }
    // Opening an empty database can delete an orphan journal.
    if companion && !populated {
        return Err(SearchError::UnknownDatabase);
    }
    Ok(files)
}

/// Checks that the database belongs to the wiki or has an unreadable
/// header at the wiki's own cache path. A corrupt catalog cannot identify
/// our index, so leave the files in place if the catalog is unreadable.
fn check_recovery(cache: &Path, connection: &mut Connection) -> Result<(), SearchError> {
    match schema::inspect(&connection.transaction()?) {
        Err(SearchError::Index(error))
            if error.sqlite_error_code() == Some(ErrorCode::NotADatabase)
                && !cache.is_symlink()
                && !cache.parent().is_some_and(Path::is_symlink) =>
        {
            Ok(())
        }
        Err(error) if is_corrupt(&error) => Err(SearchError::UnknownDatabase),
        result => result.map(|_| ()),
    }
}

/// Removes the database and its write-ahead log under the exclusive lock.
/// Never separate a pending rollback journal from its database.
fn discard(cache: &Path, original: FileId) -> Result<(), SearchError> {
    // A peer may already have rebuilt the database while we waited.
    if check_files(cache)?.database != Some(original) {
        return Ok(());
    }
    check_recovery(cache, &mut open_read_only(cache)?)?;
    let files = check_files(cache)?;
    if files.database != Some(original) || files.readonly || files.rollback {
        return Err(SearchError::UnknownDatabase);
    }
    for suffix in ["-shm", "-wal", ""] {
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
