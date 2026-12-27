//! Creation and recognition of the passage index, including FTS5 backing tables.

use std::path::Path;
use std::sync::OnceLock;

use rusqlite::Connection;

use crate::retrieval_index::RETRIEVAL_SCHEMA_VERSION;
use crate::retrieval_index::RetrievalFileError;
use crate::retrieval_index::tokenizer;
use crate::search::SearchError;

/// The exact catalog used both to create and to recognize a passage index.
fn tables() -> String {
    let plain = tokenizer(false);
    let porter = tokenizer(true);
    format!(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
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
        heading_start INTEGER,
        heading_end INTEGER,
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
        tokenize='{plain}',
        prefix='2 3'
    );

    CREATE VIRTUAL TABLE notes_porter_fts USING fts5(
        title,
        heading,
        tags,
        body,
        desc,
        tokenize='{porter}'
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
        display TEXT,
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
    CREATE INDEX edges_reverse ON edges(dst, kind, src);"
    )
}

pub(super) fn create(connection: &Connection) -> rusqlite::Result<()> {
    let transaction = connection.unchecked_transaction()?;
    transaction.execute_batch(&tables())?;
    transaction.execute(
        "INSERT INTO meta(key, value) VALUES('schema_version', ?), ('porter_enabled', '0')",
        [RETRIEVAL_SCHEMA_VERSION],
    )?;
    transaction.commit()
}

/// Requires the entire catalog before enabling WAL or clearing any tables.
pub(super) fn validate(connection: &Connection, path: &Path) -> Result<(), SearchError> {
    static EXPECTED: OnceLock<Vec<String>> = OnceLock::new();
    let expected = if let Some(tables) = EXPECTED.get() {
        tables
    } else {
        let reference = Connection::open_in_memory()?;
        reference.execute_batch(&tables())?;
        let tables = definitions(&reference)?;
        EXPECTED.get_or_init(|| tables)
    };
    let invalid = || RetrievalFileError::Unrecognized.at(path);
    if &definitions(connection)? != expected {
        return Err(invalid());
    }
    let owned: bool = connection.query_row(
        "SELECT application_id = 0 AND user_version = 0
         AND EXISTS(SELECT 1 FROM meta WHERE key = 'schema_version' AND value = ?)
         AND NOT EXISTS(SELECT 1 FROM meta WHERE key IS NULL
                        OR key NOT IN ('schema_version', 'porter_enabled', 'timestamp',
                                       'invalid_utf8'))
         FROM pragma_application_id, pragma_user_version",
        [RETRIEVAL_SCHEMA_VERSION],
        |row| row.get(0),
    )?;
    if !owned {
        return Err(invalid());
    }
    Ok(())
}

/// Reads all declared tables and indexes, including the tables FTS5 owns.
fn definitions(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    connection
        .prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")?
        .query_map((), |row| row.get(0))?
        .collect()
}
