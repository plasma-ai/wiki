//! SQLite ownership and file checks for the passage index and its snapshots.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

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

use super::RETRIEVAL_DATABASE;
use super::RETRIEVAL_SCHEMA_VERSION;
use super::SNAPSHOTS_DIR;
use super::is_porter_enabled;
use crate::context::Context;
use crate::counts::CACHE;
use crate::counts::GITIGNORE;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::search::SearchError;
use crate::settings::TimestampPolicy;

/// Keep the link target even while that page is absent. A refresh can
/// add the target without rereading the page that links to it.
const TABLES: &str = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE pages (
        id INTEGER PRIMARY KEY,
        path TEXT NOT NULL UNIQUE,
        folder TEXT NOT NULL,
        mtime_sec INTEGER NOT NULL, mtime_nsec INTEGER NOT NULL,
        ctime_sec INTEGER NOT NULL, ctime_nsec INTEGER NOT NULL,
        dev INTEGER NOT NULL, ino INTEGER NOT NULL,
        size INTEGER NOT NULL,
        digest BLOB NOT NULL,
        title TEXT NOT NULL,
        event_us INTEGER,
        created_us INTEGER,
        updated_us INTEGER,
        memory_id TEXT
    );
    CREATE INDEX pages_event ON pages(event_us, id);
    CREATE INDEX pages_updated ON pages(updated_us, id);
    CREATE INDEX pages_memory_id ON pages(memory_id);

    CREATE TABLE chunks (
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
        match_field TEXT,
        text TEXT NOT NULL,
        UNIQUE(page_id, ordinal),
        CHECK(byte_start <= byte_end),
        CHECK(line_start <= line_end)
    );
    CREATE INDEX chunks_event ON chunks(event_us, page_id);

    CREATE VIRTUAL TABLE notes_chunks_fts USING fts5(
        title,
        heading,
        tags,
        body,
        desc,
        tokenize='unicode61 remove_diacritics 2',
        prefix='2 3'
    );

    CREATE VIRTUAL TABLE notes_porter_fts USING fts5(
        title,
        heading,
        tags,
        body,
        desc,
        tokenize='porter unicode61 remove_diacritics 2'
    );

    CREATE TABLE wikilinks (
        src INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
        target TEXT NOT NULL,
        PRIMARY KEY(src, target)
    );

    CREATE TABLE revisions (
        newer_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
        older_memory_id TEXT NOT NULL,
        effective_us INTEGER,
        PRIMARY KEY(newer_id, older_memory_id)
    );
    CREATE INDEX revisions_older ON revisions(older_memory_id, effective_us);

    CREATE TABLE entities (
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL,
        normalized TEXT NOT NULL,
        UNIQUE(kind, normalized)
    );

    CREATE TABLE mentions (
        entity_id INTEGER NOT NULL REFERENCES entities(id) ON DELETE CASCADE,
        chunk_id INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
        line INTEGER NOT NULL,
        display TEXT NOT NULL,
        PRIMARY KEY(entity_id, chunk_id, line)
    );
    CREATE INDEX mentions_chunk ON mentions(chunk_id, entity_id);

    CREATE TABLE edges (
        src INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
        dst INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
        kind TEXT NOT NULL,
        weight REAL NOT NULL,
        PRIMARY KEY(src, dst, kind)
    );
    CREATE INDEX edges_reverse ON edges(dst, kind, src);";

/// Returns a failure naming the cache file being accessed.
pub(super) fn failure(path: &Path) -> impl FnOnce(io::Error) -> SearchError {
    |error| SearchError::Cache {
        path: path.to_owned(),
        error,
    }
}

/// Resolve a user-relocated cache as a unit. SQLite must never follow a
/// symlink on a database filename or its derived journals.
pub(super) fn cache_dir(root: &Path) -> Result<PathBuf, SearchError> {
    let cache = root.join(CACHE);
    path::realpath(&cache, Path::new("/")).map_err(|error| failure(&cache)(io::Error::other(error)))
}

#[derive(Default)]
struct Files {
    populated: bool,
    readonly: bool,
    journal: bool,
}

/// Reject links, pipes and orphan journals before SQLite touches any file.
fn inspect(path: &Path, snapshot: bool) -> Result<Files, SearchError> {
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
            return Err(failure(&file)(io::Error::other("linked retrieval file")));
        }
        if !metadata.is_file() {
            return Err(failure(&file)(io::Error::other("not a regular file")));
        }
        if suffix.is_empty() {
            files.populated = metadata.len() > 0;
        } else if snapshot || !files.populated {
            return Err(failure(&file)(io::Error::other(
                "unexpected SQLite journal",
            )));
        } else {
            files.journal = true;
        }
        files.readonly |= matches!(
            access(&file, Access::WRITE_OK),
            Err(Errno::ACCESS | Errno::ROFS)
        );
    }
    Ok(files)
}

/// Read all declared tables and indexes, including the tables FTS5 owns.
fn definitions(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    connection
        .prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")?
        .query_map((), |row| row.get(0))?
        .collect()
}

/// Require the entire catalog before enabling WAL or clearing any tables.
fn validate(connection: &Connection, path: &Path) -> Result<(), SearchError> {
    static EXPECTED: OnceLock<Vec<String>> = OnceLock::new();
    let expected = if let Some(tables) = EXPECTED.get() {
        tables
    } else {
        let reference = Connection::open_in_memory()?;
        reference.execute_batch(TABLES)?;
        let tables = definitions(&reference)?;
        EXPECTED.get_or_init(|| tables)
    };
    let invalid = || failure(path)(io::Error::other("unrecognized retrieval database"));
    if &definitions(connection)? != expected {
        return Err(invalid());
    }
    let owned: bool = connection.query_row(
        "SELECT application_id = 0 AND user_version = 0
         AND EXISTS(SELECT 1 FROM meta WHERE key = 'schema_version' AND value = ?)
         AND NOT EXISTS(SELECT 1 FROM meta WHERE key IS NULL
                        OR key NOT IN ('schema_version', 'porter_enabled', 'timestamp'))
         FROM pragma_application_id, pragma_user_version",
        [RETRIEVAL_SCHEMA_VERSION],
        |row| row.get(0),
    )?;
    if !owned {
        return Err(invalid());
    }
    Ok(())
}

/// Opens an existing database without creating it or changing its journal mode.
fn read_only(path: &Path, files: &Files) -> Result<Connection, SearchError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let connection = if files.journal {
        // A live WAL can contain part of the catalog.
        Connection::open_with_flags(path, flags)?
    } else {
        // Even a read-only open can create -wal and -shm beside an unrelated
        // database. Without a journal, read just the file under the cache lock.
        let mut uri = String::from("file:");
        for &byte in path.as_os_str().as_encoded_bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'-' | b'_') {
                uri.push(char::from(byte));
            } else {
                write!(uri, "%{byte:02X}").expect("writing to a string cannot fail");
            }
        }
        uri.push_str("?immutable=1");
        Connection::open_with_flags(uri, flags | OpenFlags::SQLITE_OPEN_URI)?
    };
    connection.execute_batch("BEGIN")?;
    validate(&connection, path)?;
    Ok(connection)
}

/// A search can use a temporary index on a read-only volume or an
/// unreadable header. A rebuild must succeed at the requested path.
pub(super) fn open(
    cache: &Path,
    rebuild: bool,
    context: Context<'_>,
) -> Result<Connection, SearchError> {
    let path = cache.join(RETRIEVAL_DATABASE);
    let files = inspect(&path, false)?;
    let mut temporary = files.readonly && !rebuild;
    if files.populated {
        match read_only(&path, &files) {
            Ok(_) => {}
            Err(SearchError::Index(error))
                if !rebuild && error.sqlite_error_code() == Some(ErrorCode::NotADatabase) =>
            {
                temporary = true;
            }
            Err(error) => return Err(error),
        }
    }
    if files.readonly && rebuild {
        return Err(failure(&path)(io::Error::other(
            "read-only retrieval index",
        )));
    }
    let connection = if temporary {
        Connection::open("")?
    } else {
        let gitignore = cache.join(".gitignore");
        if !gitignore.exists() {
            filesystem::write_new(&gitignore, GITIGNORE.as_bytes(), context).map_err(|error| {
                match error {
                    WriteAtomicError::Interrupted(interrupted) => {
                        SearchError::Interrupted(interrupted)
                    }
                    error => SearchError::Gitignore(error),
                }
            })?;
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let flags = if files.populated {
            flags
        } else {
            flags | OpenFlags::SQLITE_OPEN_CREATE
        };
        Connection::open_with_flags(&path, flags)?
    };
    connection.busy_timeout(Duration::from_millis(50))?;
    if !temporary {
        connection.query_row("PRAGMA journal_mode=WAL", (), |_| Ok(()))?;
    }
    connection.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY;",
    )?;
    if temporary || !files.populated {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(TABLES)?;
        transaction.execute(
            "INSERT INTO meta(key, value) VALUES('schema_version', ?), ('porter_enabled', '0')",
            [RETRIEVAL_SCHEMA_VERSION],
        )?;
        transaction.commit()?;
    }
    Ok(connection)
}

/// Snapshots can move together with the cache, never independently through a link.
pub(super) fn snapshot_dir(cache: &Path) -> Result<PathBuf, SearchError> {
    let folder = cache.join(SNAPSHOTS_DIR);
    match fs::symlink_metadata(&folder) {
        Ok(metadata) if metadata.is_symlink() => {
            return Err(failure(&folder)(io::Error::other(
                "linked snapshot directory",
            )));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(failure(&folder)(io::Error::other("not a directory")));
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(failure(&folder)(error));
        }
        _ => {}
    }
    Ok(folder)
}

/// A wiki's settings and zone file together determine the instant a stamp names.
pub(super) fn timestamp_key(policy: &TimestampPolicy) -> String {
    let mut hash = Sha256::new();
    hash.update(&policy.format_text);
    hash.update([0]);
    hash.update(policy.zone.tzif());
    hex(hash)
}

/// Hash the indexed content in path order. Re-reading live file metadata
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
        hash.update(row.get::<_, [u8; 32]>(1)?);
    }
    Ok(hex(hash))
}

/// Finish a digest and write its lowercase hexadecimal representation.
fn hex(hash: Sha256) -> String {
    let mut id = String::with_capacity(64);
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
    let files = inspect(file, true)?;
    if !files.populated {
        return Err(failure(file)(io::Error::other(
            "retrieval snapshot not found",
        )));
    }
    let connection = read_only(file, &files)?;
    if manifest(&connection, context)? != id {
        return Err(failure(file)(io::Error::other(
            "retrieval snapshot has a different ID",
        )));
    }
    Ok(connection)
}

/// Publish a complete, single-file snapshot in the same folder. The cache
/// is reproducible, so publication is atomic but does not force a disk sync.
pub(super) fn publish(
    folder: &Path,
    connection: &Connection,
    context: Context<'_>,
) -> Result<String, SearchError> {
    let id = manifest(connection, context)?;
    fs::create_dir_all(folder).map_err(failure(folder))?;
    let file = folder.join(format!("{id}.v7.db"));
    if inspect(&file, true)?.populated {
        snapshot(&file, &id, context)?;
        return Ok(id);
    }
    let staged = NamedTempFile::new_in(folder).map_err(failure(folder))?;
    let name = staged
        .path()
        .to_str()
        .ok_or_else(|| failure(folder)(io::Error::other("snapshot path is not valid UTF-8")))?;
    connection.execute("VACUUM INTO ?", [name])?;
    snapshot(staged.path(), &id, context)?;
    context.check_interrupt()?;
    staged
        .persist_noclobber(&file)
        .map_err(|error| failure(&file)(error.error))?;
    Ok(id)
}
