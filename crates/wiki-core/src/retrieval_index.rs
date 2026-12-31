//! The optional passage index.
//!
//! Whole-page searches skip this index. A refresh commits page signatures,
//! postings and links together. Each query holds a read transaction
//! through ranking.

use std::path::Path;

use rusqlite::Connection;
use rusqlite::Transaction;

use crate::context::Context;
use crate::notice::Notice;
use crate::relative::RelativePath;
use crate::retrieval_index::refresh::Survey;
use crate::retrieval_index::store::LockedCache;
use crate::retrieval_index::store::OpenMode;
use crate::search;
use crate::search::SearchError;
use crate::settings::TimestampPolicy;

mod chunks;
mod refresh;
mod schema;
mod store;
mod writer;

/// Indexed passages and query words must have the same token boundaries and stems.
pub(crate) fn tokenizer(use_porter: bool) -> String {
    let stemmer = if use_porter { "porter " } else { "" };
    format!("{stemmer}unicode61 remove_diacritics 2")
}

/// The directory of immutable passage indexes in the cache folder.
pub(crate) const SNAPSHOTS_DIR: &str = "snapshots";

/// Version of the passage tables and the data extracted into them.
pub const RETRIEVAL_SCHEMA_VERSION: &str = "9";

/// The raw SHA-256 digest stored in each page row.
pub(crate) type PageDigest = [u8; 32];

/// Two lowercase hexadecimal digits per byte of the SHA-256 manifest.
pub(crate) const SNAPSHOT_ID_LEN: usize = 2 * size_of::<PageDigest>();

/// Summary of a passage index after a successful rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalBuildStats {
    /// Total indexed pages.
    pub pages: usize,
    /// Total indexed passages.
    pub chunks: usize,
    /// Total distinct entities.
    pub entities: usize,
    /// Total links between chunks.
    pub edges: usize,
    /// The identifier of the snapshot, if requested.
    pub snapshot_id: Option<String>,
}

impl RetrievalBuildStats {
    fn read(connection: &Connection, snapshot_id: Option<String>) -> Result<Self, SearchError> {
        let count = |sql| {
            connection
                .query_row(sql, (), |row| row.get::<_, i64>(0))
                .map(|n| usize::try_from(n).expect("a row count fits memory"))
        };
        Ok(Self {
            pages: count("SELECT count(*) FROM pages")?,
            chunks: count("SELECT count(*) FROM chunks")?,
            entities: count("SELECT count(*) FROM entities")?,
            edges: count("SELECT count(*) FROM edges")?,
            snapshot_id,
        })
    }
}

/// Why a passage index or snapshot cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum RetrievalFileError {
    /// A link may point at a database outside the cache.
    #[error("linked retrieval file")]
    Linked,
    /// SQLite needs a regular file.
    #[error("not a regular file")]
    NotFile,
    /// The journal cannot be identified as part of this index.
    #[error(
        "unexpected SQLite journal. Stop searches and move the database and its journals aside together."
    )]
    Journal,
    /// The tables or metadata do not identify this index.
    #[error("unrecognized retrieval database")]
    Unrecognized,
    /// SQLite cannot read the database header.
    #[error(
        "unreadable header. Stop searches and move the database and its journals aside to rebuild it."
    )]
    Header,
    /// An explicit rebuild needs write access.
    #[error("read-only retrieval index")]
    ReadOnly,
    /// Snapshots cannot move independently of the cache.
    #[error("linked snapshot directory")]
    LinkedDirectory,
    /// Another file occupies the snapshot directory.
    #[error("not a directory")]
    NotDirectory,
    /// The requested snapshot is missing or empty.
    #[error("retrieval snapshot not found")]
    MissingSnapshot,
    /// The contents do not match the requested ID.
    #[error("retrieval snapshot has a different ID")]
    SnapshotId,
    /// SQLite needs a text path for the snapshot.
    #[error("snapshot path is not valid UTF-8")]
    SnapshotPath,
}

impl RetrievalFileError {
    fn at(self, path: &Path) -> SearchError {
        SearchError::RetrievalFile {
            path: path.to_owned(),
            error: self,
        }
    }
}

/// Names the live passage index or a snapshot of the same schema.
pub(crate) fn database_name(snapshot: Option<&str>) -> String {
    let stem = snapshot.unwrap_or("retrieval");
    format!("{stem}.v{RETRIEVAL_SCHEMA_VERSION}.db")
}

/// Opens a snapshot without walking the wiki or reading the live cache.
pub(crate) fn open_snapshot(
    root: &Path,
    id: &str,
    context: Context<'_>,
) -> Result<Connection, SearchError> {
    if id.len() != SNAPSHOT_ID_LEN || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(SearchError::InvalidSnapshotId(id.to_owned()));
    }
    let folder = store::snapshot_dir(&store::cache_dir(root)?)?;
    store::snapshot(&folder.join(database_name(Some(id))), id, context)
}

/// Rebuilds the index and holds the lock through snapshot publication.
pub(crate) fn rebuild(
    root: &Path,
    files: &[&RelativePath],
    policy: &TimestampPolicy,
    include_porter: bool,
    write_snapshot: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<RetrievalBuildStats, SearchError> {
    let cache = LockedCache::acquire(root, context)?;
    let mut survey = Survey::read(root, files, context)?;
    let folder = write_snapshot
        .then(|| store::snapshot_dir(&cache.dir))
        .transpose()?;
    let connection = cache.open(OpenMode::Rebuild, context, notices)?;
    let transaction = search::begin_write(&connection, context)?;
    reset(&transaction, &store::timestamp_key(policy))?;
    survey.refresh(&transaction, root, policy, include_porter, context)?;
    transaction.execute(
        "UPDATE meta SET value = ? WHERE key = 'porter_enabled'",
        [if include_porter { "1" } else { "0" }],
    )?;
    transaction.commit()?;
    survey.report(notices);
    let snapshot_id = folder
        .map(|folder| store::publish(&folder, &connection, context))
        .transpose()?;
    RetrievalBuildStats::read(&connection, snapshot_id)
}

/// Pins a read transaction before releasing the retrieval lock.
///
/// Another refresh can proceed while the query ranks this snapshot.
pub(crate) fn open_and_refresh(
    root: &Path,
    files: &[&RelativePath],
    policy: &TimestampPolicy,
    need_porter: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Connection, SearchError> {
    let cache = LockedCache::acquire(root, context)?;
    let mut survey = Survey::read(root, files, context)?;
    let connection = cache.open(OpenMode::Search, context, notices)?;
    connection.execute_batch("BEGIN")?;
    let porter = is_porter_enabled(&connection)?;
    let add_porter = need_porter && !porter;
    let key = store::timestamp_key(policy);
    let same_policy: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key='timestamp' AND value=?)",
        [&key],
        |row| row.get(0),
    )?;
    // A new timestamp policy can change dates even for identical files.
    if same_policy {
        survey.reconcile(&connection, context)?;
    }
    if !same_policy || survey.has_changes() || add_porter {
        connection.execute_batch("ROLLBACK")?;
        let transaction = search::begin_write(&connection, context)?;
        if !same_policy {
            reset(&transaction, &key)?;
        }
        survey.refresh(&transaction, root, policy, porter, context)?;
        if add_porter {
            transaction.execute_batch(
                "INSERT INTO notes_porter_fts(rowid, title, heading, tags, body, desc)
                 SELECT rowid, title, heading, tags, body, desc FROM notes_chunks_fts;
                 UPDATE meta SET value='1' WHERE key='porter_enabled';",
            )?;
        }
        transaction.commit()?;
        // BEGIN alone defers the snapshot until the first actual read.
        connection.execute_batch("BEGIN; SELECT 1 FROM meta LIMIT 1;")?;
    }
    survey.report(notices);
    Ok(connection)
}

/// Clears the old postings and records the policy used for the new dates.
fn reset(transaction: &Transaction<'_>, key: &str) -> rusqlite::Result<()> {
    transaction.execute_batch(
        "DELETE FROM notes_chunks_fts;
         DELETE FROM notes_porter_fts;
         DELETE FROM pages;
         DELETE FROM entities;
         DELETE FROM meta WHERE key='invalid_utf8';",
    )?;
    transaction.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES('timestamp', ?)",
        [key],
    )?;
    Ok(())
}

/// Returns whether the index has a Porter entry for each chunk.
pub(crate) fn is_porter_enabled(connection: &Connection) -> Result<bool, SearchError> {
    Ok(connection.query_row(
        "SELECT value = '1' FROM meta WHERE key = 'porter_enabled'",
        (),
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::settings::Settings;

    /// A referring page stays unchanged as the linked page appears and
    /// disappears. Each live reader must see one complete graph throughout.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes temporary pages in a fresh tempdir"
    )]
    fn each_reader_keeps_its_graph_during_refresh() -> anyhow::Result<()> {
        let running = AtomicBool::new(false);
        let context = Context::new(&running);
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("notes?mode=ro#100%");
        fs::create_dir(&root)?;
        let source = RelativePath::new("source.md")?;
        let target = RelativePath::new("target.md")?;
        fs::write(root.join(source.as_str()), "See [[target]]")?;
        let mut notices = Vec::new();
        let settings = Settings::new(root.clone(), Vec::new());
        let policy = settings.timestamp()?;
        let mut read = |files: &[&RelativePath]| {
            open_and_refresh(&root, files, policy, false, context, &mut notices)
        };
        let links = |connection: &Connection| {
            connection.query_row(
                "SELECT count(*) FROM edges WHERE kind='wikilink'",
                (),
                |row| row.get::<_, i64>(0),
            )
        };
        let original = read(&[&source])?;
        fs::write(root.join(target.as_str()), "Destination")?;
        let added = read(&[&source, &target])?;
        // Neither unchanged pages nor cached decode failures need a write lock.
        let writer = Connection::open(store::cache_dir(&root)?.join(database_name(None)))?;
        writer.execute_batch("BEGIN IMMEDIATE")?;
        let warm = read(&[&source, &target])?;
        writer.execute_batch("ROLLBACK")?;

        fs::write(root.join(target.as_str()), [0xff])?;
        let removed = read(&[&source, &target])?;

        writer.execute_batch("BEGIN IMMEDIATE")?;
        let skipped = read(&[&source, &target])?;
        writer.execute_batch("ROLLBACK")?;
        fs::write(root.join(target.as_str()), "Repaired")?;
        let repaired = read(&[&source, &target])?;

        assert_eq!(links(&original)?, 0);
        assert_eq!(links(&added)?, 1);
        assert_eq!(links(&warm)?, 1);
        assert_eq!(links(&removed)?, 0);
        assert_eq!(links(&skipped)?, 0);
        assert_eq!(links(&repaired)?, 1);
        let warning = Notice::ReadSkip {
            path: target.as_str().to_owned(),
        };
        assert_eq!(notices, [warning.clone(), warning]);
        Ok(())
    }

    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes temporary pages in a fresh tempdir"
    )]
    fn open_and_refresh_populates_porter_atomically_on_demand() -> anyhow::Result<()> {
        let running = AtomicBool::new(false);
        let context = Context::new(&running);
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("on_demand_porter");
        fs::create_dir(&root)?;
        let p1 = RelativePath::new("s1.md")?;
        let p2 = RelativePath::new("s2.md")?;
        fs::write(root.join(p1.as_str()), "user: I attended jazz concerts.\n")?;
        fs::write(root.join(p2.as_str()), "user: Orchard invoice ready.\n")?;
        let mut notices = Vec::new();
        let settings = Settings::new(root.clone(), Vec::new());
        let policy = settings.timestamp()?;

        let read_ids = |conn: &Connection, table: &str| -> rusqlite::Result<Vec<i64>> {
            let mut stmt = conn.prepare(&format!("SELECT rowid FROM {table} ORDER BY rowid"))?;
            stmt.query_map((), |r| r.get(0))?.collect()
        };

        let cold = open_and_refresh(&root, &[&p1, &p2], policy, false, context, &mut notices)?;
        assert!(!is_porter_enabled(&cold)?);
        assert!(read_ids(&cold, "notes_porter_fts")?.is_empty());
        drop(cold);

        let populated = open_and_refresh(&root, &[&p1, &p2], policy, true, context, &mut notices)?;
        assert!(is_porter_enabled(&populated)?);
        let exact_ids = read_ids(&populated, "notes_chunks_fts")?;
        assert!(!exact_ids.is_empty());
        assert_eq!(read_ids(&populated, "notes_porter_fts")?, exact_ids);

        // Removing a page while keeping the earlier reader open must leave the
        // earlier pinned view intact and keep both tables in sync on the new view.
        fs::remove_file(root.join(p2.as_str()))?;
        let after_delete = open_and_refresh(&root, &[&p1], policy, false, context, &mut notices)?;
        assert!(is_porter_enabled(&after_delete)?);
        assert_eq!(read_ids(&populated, "notes_porter_fts")?, exact_ids);
        let remaining_exact = read_ids(&after_delete, "notes_chunks_fts")?;
        assert!(remaining_exact.len() < exact_ids.len());
        assert_eq!(
            read_ids(&after_delete, "notes_porter_fts")?,
            remaining_exact
        );
        Ok(())
    }
}
