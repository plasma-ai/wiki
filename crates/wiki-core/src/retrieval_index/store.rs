//! SQLite ownership and file checks for the passage index and its snapshots.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::io::Read as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use rusqlite::Connection;
use rusqlite::ErrorCode;
use rusqlite::OpenFlags;
use rustix::fs::Access;
use rustix::fs::access;
use rustix::io::Errno;
use sha2::Digest as _;
use sha2::Sha256;
use tempfile::NamedTempFile;
use wiki_pytext::path;

use crate::cache;
use crate::cache::CACHE;
use crate::context::Context;
use crate::notice::Notice;
use crate::retrieval_index::PageDigest;
use crate::retrieval_index::RETRIEVAL_SCHEMA_VERSION;
use crate::retrieval_index::RetrievalFileError;
use crate::retrieval_index::SNAPSHOT_ID_LEN;
use crate::retrieval_index::SNAPSHOTS_DIR;
use crate::retrieval_index::database_name;
use crate::retrieval_index::is_porter_enabled;
use crate::retrieval_index::schema;
use crate::search;
use crate::search::SearchError;
use crate::settings::TimestampPolicy;
use crate::settings::WIKI_DIR;

/// SQLite write-ahead logs start with a fixed header. The magic number
/// identifies the byte order of the checksums.
const WAL_HEADER_BYTES: u64 = 32;
const WAL_MAGIC: [u32; 2] = [0x377f_0682, 0x377f_0683];

/// SQLite maps the shared memory file in whole regions.
const SHM_REGION_BYTES: u64 = 32 * 1024;

/// Returns a failure naming the cache file being accessed.
fn failure(path: &Path) -> impl FnOnce(io::Error) -> SearchError {
    |error| SearchError::Cache {
        path: path.to_owned(),
        error,
    }
}

/// Resolves the cache directory as a unit. A database and its journals
/// may move together through a directory link.
pub(super) fn cache_dir(root: &Path) -> Result<PathBuf, SearchError> {
    let cache = root.join(CACHE);
    path::realpath(&cache, Path::new("/")).map_err(|error| failure(&cache)(io::Error::other(error)))
}

#[derive(Clone, Copy)]
pub(super) enum OpenMode {
    Search,
    Rebuild,
}

/// The retrieval lock is on the settings directory so page search can
/// independently lock the cache directory.
pub(super) struct LockedCache {
    pub(super) dir: PathBuf,
    _lock: fs::File,
}

impl LockedCache {
    pub(super) fn acquire(root: &Path, context: Context<'_>) -> Result<Self, SearchError> {
        let dir = cache_dir(root)?;
        fs::create_dir_all(&dir).map_err(failure(&dir))?;
        let lock = search::lock_index(&root.join(WIKI_DIR), context, fs::File::try_lock)?;
        Ok(Self { dir, _lock: lock })
    }

    pub(super) fn open(
        &self,
        mode: OpenMode,
        context: Context<'_>,
        notices: &mut Vec<Notice>,
    ) -> Result<Connection, SearchError> {
        let database = database_name(None);
        let path = self.dir.join(&database);
        let mut files = inspect(&path, IndexKind::Live)?;
        // SQLite needs write access to the directory to create its journals.
        files.readonly |= is_read_only(&self.dir);
        let fallback = validate_live(&path, &files, mode)?;
        let connection = if let Some(reason) = fallback {
            notices.push(Notice::TemporaryRetrievalIndex {
                path: format!("{CACHE}/{database}"),
                reason: reason.to_owned(),
            });
            Connection::open("")?
        } else {
            self.open_writable(&path, files.populated, context)?
        };
        connection.busy_timeout(search::BUSY_POLL)?;
        connection.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;",
        )?;
        if fallback.is_some() || !files.populated {
            schema::create(&connection)?;
        }
        // NOTE: Commit the catalog to the main file before switching to WAL.
        // Readers must be able to identify this index without opening its log.
        if fallback.is_none() {
            connection.query_row("PRAGMA journal_mode=WAL", (), |_| Ok(()))?;
        }
        Ok(connection)
    }

    fn open_writable(
        &self,
        path: &Path,
        populated: bool,
        context: Context<'_>,
    ) -> Result<Connection, SearchError> {
        cache::ensure_gitignore(&self.dir, context).map_err(SearchError::gitignore)?;
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        if !populated {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        Ok(Connection::open_with_flags(path, flags)?)
    }
}

/// Verifies ownership before allowing a write. Only a search can fall back
/// to a temporary index, and an unreadable header takes priority over
/// missing write access.
fn validate_live(
    path: &Path,
    files: &Files,
    mode: OpenMode,
) -> Result<Option<&'static str>, SearchError> {
    if files.populated {
        match open_read_only(path, files) {
            Ok(_) => {}
            Err(SearchError::Index(error))
                if error.sqlite_error_code() == Some(ErrorCode::NotADatabase) =>
            {
                return match mode {
                    OpenMode::Rebuild => Err(RetrievalFileError::Header.at(path)),
                    OpenMode::Search => Ok(Some(
                        "has an unreadable header. Stop searches and move the database and its \
                         journals aside to rebuild it.",
                    )),
                };
            }
            Err(error) => return Err(error),
        }
    }
    if !files.readonly {
        return Ok(None);
    }
    match mode {
        OpenMode::Rebuild => Err(RetrievalFileError::ReadOnly.at(path)),
        OpenMode::Search => Ok(Some(
            "is read-only. Restore write access to reuse the index.",
        )),
    }
}

fn is_read_only(path: &Path) -> bool {
    matches!(
        access(path, Access::WRITE_OK),
        Err(Errno::ACCESS | Errno::ROFS)
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IndexKind {
    Live,
    Snapshot,
}

#[derive(Default)]
struct Files {
    populated: bool,
    readonly: bool,
    wal: bool,
}

/// SQLite can discard an unrecognized log. Verify its header first.
fn has_wal_header(path: &Path) -> io::Result<bool> {
    let mut file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() > 1 || metadata.len() < WAL_HEADER_BYTES {
        return Ok(false);
    }
    let mut magic = [0; size_of::<u32>()];
    file.read_exact(&mut magic)?;
    Ok(WAL_MAGIC.contains(&u32::from_be_bytes(magic)))
}

/// Rejects links, pipes and orphan journals before SQLite touches any file.
///
/// The suffix list visits the database before the log and the log before
/// the shared memory file. Each must exist to admit the next.
fn inspect(path: &Path, kind: IndexKind) -> Result<Files, SearchError> {
    let mut files = Files::default();
    for suffix in crate::tracked::INDEX_SUFFIXES {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let file = PathBuf::from(name);
        let metadata = match fs::symlink_metadata(&file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(failure(&file)(error)),
        };
        if metadata.is_symlink() || metadata.is_file() && metadata.nlink() > 1 {
            return Err(RetrievalFileError::Linked.at(&file));
        }
        if !metadata.is_file() {
            return Err(RetrievalFileError::NotFile.at(&file));
        }
        let unexpected = || RetrievalFileError::Journal.at(&file);
        match suffix {
            "" => files.populated = metadata.len() > 0,
            "-wal" if kind == IndexKind::Live && files.populated => {
                // The log starts empty. The last reader can remove it while
                // we inspect it, even with the retrieval lock held.
                if metadata.len() > 0 {
                    match has_wal_header(&file) {
                        Ok(true) => {}
                        Ok(false) => return Err(unexpected()),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                        Err(error) => return Err(failure(&file)(error)),
                    }
                }
                files.wal = true;
            }
            // Closing the shared memory file here would release SQLite's locks.
            "-shm" if files.wal && metadata.len().is_multiple_of(SHM_REGION_BYTES) => {}
            _ => return Err(unexpected()),
        }
        files.readonly |= is_read_only(&file);
    }
    Ok(files)
}

/// Opens an existing database without creating it or changing its journal mode.
fn open_read_only(path: &Path, files: &Files) -> Result<Connection, SearchError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    // Even a read-only SQLite connection can rewrite the shared memory
    // file. Check the main file by itself before attaching any journals.
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'-' | b'_') {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").expect("writing to a string cannot fail");
        }
    }
    uri.push_str("?immutable=1");
    let main = Connection::open_with_flags(uri, flags | OpenFlags::SQLITE_OPEN_URI)?;
    let connection = if files.wal && !files.readonly {
        schema::validate(&main, path)?;
        drop(main);
        // The log can contain changes to the catalog. Check those too.
        Connection::open_with_flags(path, flags)?
    } else {
        main
    };
    connection.execute_batch("BEGIN")?;
    schema::validate(&connection, path)?;
    Ok(connection)
}

/// A link can move the entire cache but cannot redirect its snapshots.
pub(super) fn snapshot_dir(cache: &Path) -> Result<PathBuf, SearchError> {
    let folder = cache.join(SNAPSHOTS_DIR);
    match fs::symlink_metadata(&folder) {
        Ok(metadata) if metadata.is_symlink() => {
            Err(RetrievalFileError::LinkedDirectory.at(&folder))
        }
        Ok(metadata) if !metadata.is_dir() => Err(RetrievalFileError::NotDirectory.at(&folder)),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failure(&folder)(error)),
        _ => Ok(folder),
    }
}

/// Identifies the rules for converting stored stamps to indexed instants.
pub(super) fn timestamp_key(policy: &TimestampPolicy) -> String {
    let mut hash = Sha256::new();
    // Without a year, only independent ISO dates can supply an instant.
    // Neither the display format nor the zone affects their interpretation.
    if policy.format.has_year() {
        hash.update(policy.format.as_str());
        hash.update([0]);
        // Local stamps depend on both the zone file and the rule for
        // skipped or repeated times in `DateTime::assume_zone`.
        if !policy.format.has_offset()
            && let Some(data) = policy.zone.tzif()
        {
            hash.update(b"prefer-offset-before-transition\0");
            hash.update(data);
        }
    }
    hex(hash)
}

/// Hashes the indexed content in path order. Re-reading live file metadata
/// after indexing would name a different revision if an editor raced us.
fn manifest(connection: &Connection, context: Context<'_>) -> Result<String, SearchError> {
    let mut hash = Sha256::new();
    hash.update(RETRIEVAL_SCHEMA_VERSION);
    hash.update([u8::from(is_porter_enabled(connection)?)]);
    let key: String =
        connection.query_row("SELECT value FROM meta WHERE key='timestamp'", (), |row| {
            row.get(0)
        })?;
    hash.update(key);
    let mut statement = connection.prepare("SELECT path, digest FROM pages ORDER BY path")?;
    let mut rows = statement.query(())?;
    while let Some(row) = rows.next()? {
        context.check_interrupt()?;
        hash.update(row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?);
        hash.update([0]);
        hash.update(row.get::<_, PageDigest>(1)?);
    }
    Ok(hex(hash))
}

/// Finishes a digest and writes its lowercase hexadecimal representation.
fn hex(hash: Sha256) -> String {
    let mut id = String::with_capacity(SNAPSHOT_ID_LEN);
    for byte in hash.finalize() {
        write!(id, "{byte:02x}").expect("writing to a string cannot fail");
    }
    id
}

/// Opens only a complete snapshot whose contents identify it by the requested name.
pub(super) fn snapshot(
    file: &Path,
    id: &str,
    context: Context<'_>,
) -> Result<Connection, SearchError> {
    let files = inspect(file, IndexKind::Snapshot)?;
    if !files.populated {
        return Err(RetrievalFileError::MissingSnapshot.at(file));
    }
    let connection = open_read_only(file, &files)?;
    if manifest(&connection, context)? != id {
        return Err(RetrievalFileError::SnapshotId.at(file));
    }
    Ok(connection)
}

/// Publishes a complete, single-file snapshot in the same folder. The cache
/// is reproducible, so publication is atomic but does not force a disk sync.
pub(super) fn publish(
    folder: &Path,
    connection: &Connection,
    context: Context<'_>,
) -> Result<String, SearchError> {
    let id = manifest(connection, context)?;
    fs::create_dir_all(folder).map_err(failure(folder))?;
    let file = folder.join(database_name(Some(&id)));
    if inspect(&file, IndexKind::Snapshot)?.populated {
        snapshot(&file, &id, context)?;
        return Ok(id);
    }
    let staged = NamedTempFile::new_in(folder).map_err(failure(folder))?;
    let name = staged
        .path()
        .to_str()
        .ok_or_else(|| RetrievalFileError::SnapshotPath.at(folder))?;
    connection.execute("VACUUM INTO ?", [name])?;
    snapshot(staged.path(), &id, context)?;
    staged
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o400))
        .map_err(failure(staged.path()))?;
    context.check_interrupt()?;
    staged
        .persist_noclobber(&file)
        .map_err(|error| failure(&file)(error.error))?;
    Ok(id)
}
