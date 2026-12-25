//! Recognition and repair of the page index and its FTS5 backing tables.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::sync::OnceLock;

use rusqlite::Connection;
use rusqlite::ErrorCode;
use rusqlite::Transaction;

use crate::cache::Signature;
use crate::search::SearchError;

/// Bump this when the columns, tokenizer or indexed page fields change.
/// The next search rebuilds the index from the wiki.
const SCHEMA_VERSION: &str = "9";

/// The signatures before version 4 did not hold the rowid.
const FILES_V3: &str = "CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, \
    size INTEGER NOT NULL)";

/// Versions 4 through 6 recorded only modification time and size.
const FILES_V4: &str = "CREATE TABLE files (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, \
    size INTEGER NOT NULL, fts_rowid INTEGER)";

/// The schema objects an application declared, excluding automatic indexes.
const OBJECTS: &str = "SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL";

/// The tables of the index. SQLite adds the backing tables of `notes_fts`.
pub(super) const CREATE_TABLES: &str = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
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
pub(super) const SELECT_FILES: &str = "SELECT path, mtime_sec, mtime_nsec, ctime_sec, ctime_nsec, \
    size, dev, ino, fts_rowid FROM files";

/// Whether the search index can serve a query.
#[derive(PartialEq, Eq)]
pub(super) enum Schema {
    /// Every table is present and of the running version.
    Current,
    /// The database is empty or holds an incomplete or stale index.
    Rebuild,
    /// FTS5 needs its format version even to drop the index.
    MissingConfig,
}

/// Checks ownership before any write.
///
/// Every object must belong to the index. Either the full-text table or
/// the file signatures paired with a known version must identify it.
pub(super) fn inspect(connection: &Transaction<'_>) -> Result<Schema, SearchError> {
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
        read_version(connection)?
    } else {
        None
    };
    let version = version.as_deref();
    if !tables.contains("notes_fts") {
        let known = matches!(
            (legacy.as_deref(), version),
            (Some(FILES_V3), Some("3"))
                | (Some(FILES_V4), Some("4" | "5" | "6"))
                | (None, Some("7" | "8" | SCHEMA_VERSION))
        );
        if !tables.contains("files") || !known {
            return Err(SearchError::UnknownDatabase);
        }
        return Ok(Schema::Rebuild);
    }
    if !tables.contains("notes_fts_config") {
        return Ok(Schema::MissingConfig);
    }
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
    if tables.len() == expected.len() && legacy.is_none() && version == Some(SCHEMA_VERSION) {
        Ok(Schema::Current)
    } else {
        Ok(Schema::Rebuild)
    }
}

/// Refuses unrelated metadata even if the full-text table matches.
fn read_version(connection: &Connection) -> Result<Option<String>, SearchError> {
    match connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key IS NOT 'schema_version'), \
        (SELECT value FROM meta WHERE key = 'schema_version')",
        (),
        |row| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?)),
    ) {
        Ok((true, _)) => Err(SearchError::UnknownDatabase),
        Ok((false, version)) => Ok(version),
        // A damaged page may leave the catalog intact but `meta`
        // unreadable. The full-text table can still identify the index.
        Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseCorrupt) => Ok(None),
        Err(error) => Err(error.into()),
    }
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

/// Rebuilds stale or incomplete tables together under the write lock.
pub(super) fn ensure(transaction: &Transaction<'_>) -> Result<(), SearchError> {
    match inspect(transaction)? {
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

/// FTS5 keeps one document size per searchable page. A lost signature
/// would leave a duplicate on refresh, and a lost document a silent miss.
pub(super) fn document_count(connection: &Connection) -> rusqlite::Result<i64> {
    connection.query_row("SELECT count(*) FROM notes_fts_docsize", (), |row| {
        row.get(0)
    })
}

/// Reads one row of [`SELECT_FILES`]. SQLite integers are signed, so keep
/// the bits of unsigned file metadata intact in both directions.
pub(super) fn file_row<'a>(
    row: &'a rusqlite::Row<'_>,
) -> rusqlite::Result<(&'a str, Signature, Option<i64>)> {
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
