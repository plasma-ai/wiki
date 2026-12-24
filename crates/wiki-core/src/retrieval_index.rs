//! The optional passage index. Whole-page searches do not build it.
//! Refreshes reconcile file signatures, postings and cross-page links in
//! one transaction. A reader keeps a snapshot until it finishes ranking.

mod chunks;
mod store;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use rusqlite::Connection;
use rusqlite::ErrorCode;
use rusqlite::Transaction;
use rusqlite::TransactionBehavior;
use rusqlite::params;
use wiki_pytext::path::PurePath;

use self::chunks::Page;
use crate::cache::Signature;
use crate::context::Context;
use crate::evidence::fts_text;
use crate::notice::Notice;
use crate::parallel;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::search::SearchError;
use crate::search::lock_index;
use crate::settings::TimestampPolicy;
use crate::settings::WIKI_DIR;

/// The directory of immutable passage indexes in the cache folder.
pub(crate) const SNAPSHOTS_DIR: &str = "snapshots";

/// Version of the passage tables and the data extracted into them.
pub const RETRIEVAL_SCHEMA_VERSION: &str = "8";

/// A larger page is extracted alone. Limit the file count too, in case
/// many files are empty.
const BATCH_BYTES: u64 = 16 * 1024 * 1024;
const BATCH_PAGES: usize = 256;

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
    /// Whether the secondary stemmed index is populated.
    pub porter_enabled: bool,
    /// The identifier of the snapshot, if requested.
    pub snapshot_id: Option<String>,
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
    if id.len() != 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(SearchError::InvalidSnapshotId(id.to_owned()));
    }
    let folder = store::snapshot_dir(&store::cache_dir(root)?)?;
    store::snapshot(&folder.join(database_name(Some(id))), id, context)
}

/// Rebuilds the index from scratch and optionally publishes a snapshot
/// before a peer can change the database. Retrieval locks the wiki's
/// settings directory so page search can still lock the cache directory.
pub(crate) fn rebuild(
    root: &Path,
    files: &[&RelativePath],
    policy: &TimestampPolicy,
    include_porter: bool,
    write_snapshot: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<RetrievalBuildStats, SearchError> {
    let cache = store::cache_dir(root)?;
    fs::create_dir_all(&cache).map_err(store::failure(&cache))?;
    let _lock = lock_index(&root.join(WIKI_DIR), context, fs::File::try_lock)?;
    let mut survey = Survey::read(root, files, context)?;
    let folder = write_snapshot
        .then(|| store::snapshot_dir(&cache))
        .transpose()?;
    let connection = store::open(&cache, true, context, notices)?;
    let transaction = begin_write(&connection, context)?;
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
    let count = |sql| {
        connection
            .query_row(sql, (), |row| row.get::<_, i64>(0))
            .map(|n| usize::try_from(n).expect("a row count fits memory"))
    };
    Ok(RetrievalBuildStats {
        pages: count("SELECT count(*) FROM pages")?,
        chunks: count("SELECT count(*) FROM chunks")?,
        entities: count("SELECT count(*) FROM entities")?,
        edges: count("SELECT count(*) FROM edges")?,
        porter_enabled: include_porter,
        snapshot_id,
    })
}

/// Hold the retrieval lock until a read transaction pins the refreshed state.
/// A second refresh may then proceed while this query reads its snapshot.
pub(crate) fn open_and_refresh(
    root: &Path,
    files: &[&RelativePath],
    policy: &TimestampPolicy,
    need_porter: bool,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Connection, SearchError> {
    let cache = store::cache_dir(root)?;
    fs::create_dir_all(&cache).map_err(store::failure(&cache))?;
    let _lock = lock_index(&root.join(WIKI_DIR), context, fs::File::try_lock)?;
    let mut survey = Survey::read(root, files, context)?;
    let connection = store::open(&cache, false, context, notices)?;
    connection.execute_batch("BEGIN")?;
    let porter = is_porter_enabled(&connection)?;
    let key = store::timestamp_key(policy);
    let same_policy: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key='timestamp' AND value=?)",
        [&key],
        |row| row.get(0),
    )?;
    // A different clock can change passage and revision dates without
    // changing any file's signature or digest.
    if same_policy {
        survey.reconcile(&connection, context)?;
    }
    if !same_policy
        || !survey.pending.is_empty()
        || !survey.removed.is_empty()
        || survey.invalid_utf8_changed
        || need_porter && !porter
    {
        connection.execute_batch("ROLLBACK")?;
        let transaction = begin_write(&connection, context)?;
        if !same_policy {
            reset(&transaction, &key)?;
        }
        survey.refresh(&transaction, root, policy, porter, context)?;
        if need_porter && !porter {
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

/// Clear the old postings and record the policy used for the new dates.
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

/// Checks for an interrupt between short waits for a SQLite writer.
fn begin_write<'a>(
    connection: &'a Connection,
    context: Context<'_>,
) -> Result<Transaction<'a>, SearchError> {
    let deadline = Instant::now() + Duration::from_secs(30);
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

/// Returns whether the index has a Porter entry for each chunk.
pub(crate) fn is_porter_enabled(connection: &Connection) -> Result<bool, SearchError> {
    Ok(connection.query_row(
        "SELECT value = '1' FROM meta WHERE key = 'porter_enabled'",
        (),
        |row| row.get(0),
    )?)
}

/// A file on disk, with its previous entry if the signature changed.
struct Pending<'a> {
    file: &'a RelativePath,
    signature: Signature,
    previous: Option<(i64, [u8; 32])>,
}

/// The work left to bring an index up to date.
struct Survey<'a> {
    pending: HashMap<&'a str, Pending<'a>>,
    removed: Vec<i64>,
    skipped: BTreeSet<&'a str>,
    invalid_utf8: BTreeMap<String, Signature>,
    invalid_utf8_changed: bool,
}

impl<'a> Survey<'a> {
    /// Compare names exactly as spelled on disk. A transient metadata error
    /// keeps the previous page until it can be read again.
    fn read(
        root: &Path,
        files: &[&'a RelativePath],
        context: Context<'_>,
    ) -> Result<Self, SearchError> {
        let stats = parallel::map(files, context, |file| {
            Ok::<_, SearchError>(
                fs::symlink_metadata(root.join(file.as_str())).map(|metadata| {
                    metadata
                        .is_file()
                        .then(|| Signature::from_metadata(&metadata))
                }),
            )
        })?;
        let mut pending = HashMap::with_capacity(files.len());
        let mut skipped = BTreeSet::new();
        for (&file, stat) in files.iter().zip(stats) {
            let path = file.as_str();
            match stat {
                Ok(Some(signature)) => {
                    pending.insert(
                        path,
                        Pending {
                            file,
                            signature,
                            previous: None,
                        },
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => {
                    skipped.insert(path);
                }
            }
        }
        Ok(Self {
            pending,
            removed: Vec::new(),
            skipped,
            invalid_utf8: BTreeMap::new(),
            invalid_utf8_changed: false,
        })
    }

    /// Drop unchanged pages from the work list. Store the old digest only
    /// for files we need to read.
    fn reconcile(
        &mut self,
        connection: &Connection,
        context: Context<'_>,
    ) -> Result<(), SearchError> {
        let mut statement = connection.prepare(
            "SELECT id, path, mtime_sec, mtime_nsec, ctime_sec, ctime_nsec,
             dev, ino, size, digest FROM pages",
        )?;
        let mut rows = statement.query(())?;
        while let Some(row) = rows.next()? {
            context.check_interrupt()?;
            let path = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
            let Some(entry) = self.pending.get_mut(path) else {
                if !self.skipped.contains(path) {
                    self.removed.push(row.get(0)?);
                }
                continue;
            };
            let signature = Signature {
                mtime: (row.get(2)?, row.get(3)?),
                ctime: (row.get(4)?, row.get(5)?),
                dev: row.get::<_, i64>(6)?.cast_unsigned(),
                ino: row.get::<_, i64>(7)?.cast_unsigned(),
                size: row.get::<_, i64>(8)?.cast_unsigned(),
            };
            if signature == entry.signature {
                self.pending.remove(path);
            } else {
                entry.previous = Some((row.get(0)?, row.get(9)?));
            }
        }

        // Keep decode failures out of page counts and snapshot IDs. Retry
        // the files on disk if the saved list of signatures is damaged.
        let mut statement =
            connection.prepare("SELECT value FROM meta WHERE key='invalid_utf8'")?;
        let mut rows = statement.query(())?;
        if let Some(row) = rows.next()? {
            let bytes = row.get_ref(0)?.as_bytes().map_err(rusqlite::Error::from)?;
            self.invalid_utf8 = serde_json::from_slice(bytes).unwrap_or_default();
            let count = self.invalid_utf8.len();
            self.invalid_utf8.retain(|path, signature| {
                let path = path.as_str();
                if let Some(entry) = self.pending.get(path)
                    && entry.previous.is_none()
                    && entry.signature == *signature
                {
                    self.skipped.insert(entry.file.as_str());
                    self.pending.remove(path);
                }
                self.skipped.contains(path)
            });
            self.invalid_utf8_changed = count == 0 || self.invalid_utf8.len() != count;
        }
        Ok(())
    }

    /// Extract a bounded batch at a time, then write in path order. Files
    /// with only a metadata change keep their chunk and posting rows.
    fn refresh(
        &mut self,
        transaction: &Transaction<'_>,
        root: &Path,
        policy: &TimestampPolicy,
        porter: bool,
        context: Context<'_>,
    ) -> Result<(), SearchError> {
        for &id in &self.removed {
            context.check_interrupt()?;
            remove_page(transaction, id)?;
        }
        let mut changed = !self.removed.is_empty();
        let mut entries: Vec<_> = self.pending.values().collect();
        entries.sort_unstable_by_key(|entry| entry.file.as_str());
        let mut statements = WriteStatements::prepare(transaction, porter)?;
        let mut remaining = entries.as_slice();
        while !remaining.is_empty() {
            let mut bytes = 0_u64;
            let mut count = 0;
            for entry in remaining.iter().take(BATCH_PAGES) {
                bytes = bytes.saturating_add(entry.signature.size);
                if count > 0 && bytes > BATCH_BYTES {
                    break;
                }
                count += 1;
            }
            let (batch, rest) = remaining.split_at(count);
            remaining = rest;
            let reads = parallel::map(batch, context, |entry| {
                Ok::<_, SearchError>(chunks::extract(root, entry.file, policy))
            })?;
            for (entry, page) in batch.iter().zip(reads) {
                context.check_interrupt()?;
                let path = entry.file.as_str();
                let page = match page {
                    Ok(page) => page,
                    Err(ReadError::Os { path: file, error })
                        if error.kind() == io::ErrorKind::OutOfMemory =>
                    {
                        return Err(SearchError::Read(ReadError::Os { path: file, error }));
                    }
                    Err(error) => {
                        self.skipped.insert(path);
                        if matches!(error, ReadError::Decode { .. }) {
                            self.invalid_utf8.insert(path.to_owned(), entry.signature);
                            self.invalid_utf8_changed = true;
                        }
                        // An IO error can be transient. A new file that is no
                        // longer text must not keep its previous passages.
                        if !matches!(error, ReadError::Os { .. })
                            && let Some((id, _)) = entry.previous
                        {
                            remove_page(transaction, id)?;
                            changed = true;
                        }
                        continue;
                    }
                };
                let signature = entry.signature;
                if let Some((id, digest)) = entry.previous {
                    if digest == page.digest {
                        transaction.execute(
                            "UPDATE pages SET mtime_sec=?, mtime_nsec=?, ctime_sec=?, ctime_nsec=?,
                             dev=?, ino=?, size=? WHERE id=?",
                            (
                                signature.mtime.0,
                                signature.mtime.1,
                                signature.ctime.0,
                                signature.ctime.1,
                                signature.dev.cast_signed(),
                                signature.ino.cast_signed(),
                                signature.size.cast_signed(),
                                id,
                            ),
                        )?;
                        continue;
                    }
                    remove_page(transaction, id)?;
                }
                statements.insert_page(path, signature, &page, context)?;
                changed = true;
            }
        }
        if self.invalid_utf8_changed {
            if self.invalid_utf8.is_empty() {
                transaction.execute("DELETE FROM meta WHERE key='invalid_utf8'", ())?;
            } else {
                let saved = serde_json::to_string(&self.invalid_utf8)
                    .expect("string keys and integer fields should serialize to JSON");
                transaction.execute(
                    "INSERT OR REPLACE INTO meta(key, value) VALUES('invalid_utf8', ?)",
                    [saved],
                )?;
            }
        }
        if changed {
            transaction.execute(
                "DELETE FROM entities WHERE NOT EXISTS (
                    SELECT 1 FROM mentions WHERE entity_id = entities.id
                 )",
                (),
            )?;
            resolve_cross_page_edges(transaction, context)?;
        }
        Ok(())
    }

    fn report(self, notices: &mut Vec<Notice>) {
        notices.extend(self.skipped.into_iter().map(|path| Notice::ReadSkip {
            path: path.to_owned(),
        }));
    }
}

/// Delete virtual rows before the foreign key cascades to the chunks.
fn remove_page(transaction: &Transaction<'_>, id: i64) -> rusqlite::Result<()> {
    transaction.execute(
        "DELETE FROM notes_chunks_fts WHERE rowid IN (SELECT id FROM chunks WHERE page_id=?)",
        [id],
    )?;
    transaction.execute(
        "DELETE FROM notes_porter_fts WHERE rowid IN (SELECT id FROM chunks WHERE page_id=?)",
        [id],
    )?;
    transaction.execute("DELETE FROM pages WHERE id=?", [id])?;
    Ok(())
}

fn sql_index(index: usize) -> i64 {
    i64::try_from(index).expect("an index into a page fits in i64")
}

/// Prepare once per refresh, including for wikis with many batches.
struct WriteStatements<'tx> {
    page: rusqlite::Statement<'tx>,
    revision: rusqlite::Statement<'tx>,
    chunk: rusqlite::Statement<'tx>,
    fts: rusqlite::Statement<'tx>,
    porter: Option<rusqlite::Statement<'tx>>,
    adjacent: rusqlite::Statement<'tx>,
    entity: rusqlite::Statement<'tx>,
    mention: rusqlite::Statement<'tx>,
    wikilink: rusqlite::Statement<'tx>,
}

impl<'tx> WriteStatements<'tx> {
    fn prepare(transaction: &'tx Transaction<'_>, porter: bool) -> rusqlite::Result<Self> {
        Ok(Self {
            page: transaction.prepare(
                "INSERT INTO pages(path, folder, mtime_sec, mtime_nsec, ctime_sec, ctime_nsec,
                    dev, ino, size, digest, title, event_us, created_us, updated_us, memory_id)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?,
            revision: transaction.prepare(
                "INSERT OR IGNORE INTO revisions(newer_id, older_memory_id, effective_us)
                 VALUES (?, ?, ?)",
            )?,
            chunk: transaction.prepare(
                "INSERT INTO chunks(page_id, ordinal, byte_start, byte_end, line_start, line_end,
                    heading, heading_line, heading_start, heading_end, event_us, match_field, text)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?,
            fts: transaction.prepare(
                "INSERT INTO notes_chunks_fts(rowid, title, heading, tags, body, desc)
                 VALUES (?, ?, ?, ?, ?, ?)",
            )?,
            porter: if porter {
                Some(transaction.prepare(
                    "INSERT INTO notes_porter_fts(rowid, title, heading, tags, body, desc)
                     VALUES (?, ?, ?, ?, ?, ?)",
                )?)
            } else {
                None
            },
            adjacent: transaction.prepare(
                "INSERT INTO edges(src, dst, kind, weight)
                 VALUES (?1, ?2, 'next', 0.6), (?2, ?1, 'previous', 0.6)",
            )?,
            entity: transaction
                .prepare("INSERT OR IGNORE INTO entities(kind, normalized) VALUES (?, ?)")?,
            mention: transaction.prepare(
                "INSERT OR IGNORE INTO mentions(entity_id, chunk_id, line, display)
                 SELECT id, ?, ?, ? FROM entities WHERE kind=? AND normalized=?",
            )?,
            wikilink: transaction
                .prepare("INSERT OR IGNORE INTO wikilinks(src, target) VALUES (?, ?)")?,
        })
    }

    /// Index one page together with its chunks and local graph.
    fn insert_page(
        &mut self,
        path: &str,
        signature: Signature,
        page: &Page,
        context: Context<'_>,
    ) -> Result<(), SearchError> {
        let page_id = self.page.insert(params![
            path,
            PurePath::parent_of(path),
            signature.mtime.0,
            signature.mtime.1,
            signature.ctime.0,
            signature.ctime.1,
            signature.dev.cast_signed(),
            signature.ino.cast_signed(),
            signature.size.cast_signed(),
            &page.digest,
            &page.title,
            page.event_us,
            page.created_us,
            page.updated_us,
            page.revision.memory_id
        ])?;

        // A successor retires the old version when its first body passage
        // is available. Only a page without content relies on metadata alone.
        let page_date = page.event_us.max(page.created_us);
        let effective = page
            .chunks
            .iter()
            .filter(|chunk| chunk.field.is_none())
            .filter_map(|chunk| page_date.max(chunk.event_us))
            .min()
            .or(page_date);
        for older in &page.revision.supersedes {
            if page.revision.memory_id.as_ref() != Some(older) {
                self.revision.execute((page_id, older, effective))?;
            }
        }

        let mut ids = Vec::with_capacity(page.chunks.len());
        for (ordinal, chunk) in page.chunks.iter().enumerate() {
            context.check_interrupt()?;
            let id = self.chunk.insert(params![
                page_id,
                sql_index(ordinal),
                chunk.span.byte_start.cast_signed(),
                chunk.span.byte_end.cast_signed(),
                sql_index(chunk.span.line_start),
                sql_index(chunk.span.line_end),
                chunk.heading,
                chunk.heading_span.map(|span| sql_index(span.line_start)),
                chunk.heading_span.map(|span| span.byte_start.cast_signed()),
                chunk.heading_span.map(|span| span.byte_end.cast_signed()),
                chunk.event_us,
                chunk.field,
                chunk.text
            ])?;
            let heading = fts_text(&chunk.heading);
            let text = fts_text(&chunk.text);
            let value = |field| (chunk.field == field).then_some(text.as_ref());
            let fields = (
                id,
                value(Some("title")),
                &heading,
                value(Some("tags")),
                value(None),
                value(Some("desc")),
            );
            self.fts.execute(fields)?;
            if let Some(porter) = &mut self.porter {
                porter.execute(fields)?;
            }
            // Only body chunks are adjacent or contain links and mentions.
            if chunk.field.is_some() {
                continue;
            }
            if let Some(&previous) = ids.last() {
                self.adjacent.execute((previous, id))?;
            }
            ids.push(id);
        }

        // A line can be shared by overlapping passages or split into
        // several pieces. Use the original bytes to find all intersections.
        let chunks = &page.chunks[..ids.len()];
        let containing = |bytes: &Range<u64>| {
            let first = chunks.partition_point(|chunk| chunk.span.byte_end <= bytes.start);
            let end = chunks.partition_point(|chunk| chunk.span.byte_start < bytes.end);
            &ids[first..end]
        };
        for anchor in &page.anchors {
            let kind = anchor.kind.as_str();
            self.entity.execute((kind, &anchor.normalized))?;
            // A map counts one mention per line. Only the first chunk
            // carries its spelling, but every chunk can follow it.
            let mut display = Some(&anchor.display);
            for id in anchor.occurrences.iter().flat_map(containing) {
                self.mention.execute((
                    id,
                    sql_index(anchor.line),
                    display.take(),
                    kind,
                    &anchor.normalized,
                ))?;
            }
        }
        for link in &page.wikilinks {
            for id in containing(&link.bytes) {
                self.wikilink.execute((id, &link.page_target))?;
            }
        }
        Ok(())
    }
}

/// A target may have changed even if the referring page did not. Resolve
/// every stored link after all changed pages have their new chunk IDs.
fn resolve_cross_page_edges(
    transaction: &Transaction<'_>,
    context: Context<'_>,
) -> Result<(), SearchError> {
    transaction.execute(
        "DELETE FROM edges WHERE kind IN ('wikilink', 'supersedes')",
        (),
    )?;
    // Like lint, read a target from the root, trying its page form before
    // its literal filename. A miss stays unresolved until that path exists.
    context.check_interrupt()?;
    transaction.execute(
        "INSERT OR IGNORE INTO edges(src, dst, kind, weight)
         SELECT w.src, c.id, 'wikilink', 1.0
         FROM wikilinks w
         LEFT JOIN pages page ON page.path = w.target || '.md'
         LEFT JOIN pages file ON file.path = w.target
         JOIN chunks c ON c.page_id = coalesce(page.id, file.id) AND c.ordinal = 0
         WHERE w.src != c.id",
        (),
    )?;
    context.check_interrupt()?;
    transaction.execute(
        "INSERT OR IGNORE INTO edges(src, dst, kind, weight)
         SELECT cn.id, co.id, 'supersedes', 1.0
         FROM revisions r JOIN pages po ON po.memory_id = r.older_memory_id
         JOIN chunks cn ON cn.page_id = r.newer_id AND cn.ordinal = 0
         JOIN chunks co ON co.page_id = po.id AND co.ordinal = 0
         WHERE cn.id != co.id",
        (),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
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
        let warm = read(&[&source, &target])?;
        fs::write(root.join(target.as_str()), [0xff])?;
        let removed = read(&[&source, &target])?;

        // An unchanged decode failure still warns but needs no write lock.
        let writer = Connection::open(store::cache_dir(&root)?.join(database_name(None)))?;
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
}
