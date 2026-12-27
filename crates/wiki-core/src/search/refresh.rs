//! Refreshes the page index and ranks against the same SQLite snapshot.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::mpsc;

use rusqlite::Connection;
use rusqlite::OptionalExtension as _;
use rusqlite::Statement;
use rusqlite::Transaction;
use wiki_format::FieldError;
use wiki_pytext::path::PurePath;

use crate::cache;
use crate::cache::Signature;
use crate::cache::Stat;
use crate::cache::signature_params;
use crate::context::Context;
use crate::context::Interrupted;
use crate::evidence::fts_text;
use crate::notice::Notice;
use crate::parallel;
use crate::read;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::search::HEADING;
use crate::search::SearchError;
use crate::search::begin_write;
use crate::search::indexed_title;
use crate::search::schema;
use crate::search::schema::SELECT_FILES;
use crate::search::schema::Schema;
use crate::search::store::BUSY_TIMEOUT;
use crate::timing::Stage;

const KIB: u32 = 1024;
const MIB: u32 = KIB * KIB;

/// Uses a read transaction when the index matches the walk. Otherwise,
/// rechecks the signatures under a write lock before applying changes.
pub(super) fn run<T>(
    connection: &mut Connection,
    root: &Path,
    files: &[&RelativePath],
    context: Context<'_>,
    notices: &mut Vec<Notice>,
    query: impl FnOnce(&Connection) -> Result<T, SearchError>,
) -> Result<T, SearchError> {
    // Read the signatures from one snapshot while the workers stat the
    // same paths. Only the calling thread touches the SQLite connection.
    let snapshot = connection.transaction()?;
    let mut stats = Vec::new();
    let cached = rayon::in_place_scope(|scope| {
        scope.spawn(|_| {
            stats = parallel::map_with_scratch(files, context, PathBuf::new, |path, file| {
                path.clear();
                path.push(root);
                path.push(file.as_str());
                Ok::<_, Interrupted>(cache::stat(path))
            });
        });
        cached_signatures(&snapshot, files, context)
    });
    let stats = stats.into_iter().collect::<Result<Vec<_>, _>>()?;
    let mut skipped = BTreeSet::new();
    for (file, stat) in files.iter().zip(&stats) {
        if *stat == Stat::Failed {
            skipped.insert(file.as_str());
        }
    }
    // The writer would also keep the previous entry after a failed stat.
    let current = cached?.is_some_and(|cached| {
        cached
            .into_iter()
            .zip(&stats)
            .all(|(old, &new)| new == Stat::Failed || old == new)
    });
    let transaction = if current {
        snapshot
    } else {
        drop(snapshot);
        let mut present = present_pages(files, stats);
        let transaction = begin_write(connection, context)?;
        transaction.busy_timeout(BUSY_TIMEOUT)?;
        apply_changes(&transaction, root, &mut present, context, &mut skipped)?;
        transaction
    };
    // Another writer may have an older walk. Keep this snapshot through
    // ranking, and commit a successful refresh even for an invalid query.
    let result = query(&transaction);
    transaction.commit()?;
    notices.extend(skipped.into_iter().map(|path| Notice::ReadSkip {
        path: path.to_owned(),
    }));
    result
}

/// Loads the cached signatures in walk order. A broken index or a path
/// outside the walk needs a refresh regardless of the signatures.
fn cached_signatures(
    connection: &Transaction<'_>,
    files: &[&RelativePath],
    context: Context<'_>,
) -> Result<Option<Vec<Stat>>, SearchError> {
    context.check_interrupt()?;
    if schema::inspect(connection)? != Schema::Current {
        return Ok(None);
    }
    let positions: HashMap<_, _> = files
        .iter()
        .enumerate()
        .map(|(i, file)| (file.as_str(), i))
        .collect();
    let mut cached = vec![Stat::Gone; files.len()];
    let mut statement = connection.prepare(SELECT_FILES)?;
    let mut rows = statement.query(())?;
    let mut documents = 0;
    while let Some(row) = rows.next()? {
        context.check_interrupt()?;
        let (path, signature, rowid) = schema::file_row(row)?;
        let Some(&i) = positions.get(path) else {
            return Ok(None);
        };
        cached[i] = Stat::Present(signature);
        documents += i64::from(rowid.is_some());
    }
    Ok((documents == schema::document_count(connection)?).then_some(cached))
}

/// A walked page with its old posting ID, if any, filled in under the lock.
struct Page<'a> {
    file: &'a RelativePath,
    signature: Signature,
    unchanged: bool,
    fts_rowid: Option<i64>,
}

/// Two paths that normalize to the same Unicode spelling can name distinct
/// pages, even in different scopes. Key the index by the spelling on disk.
fn present_pages<'a>(files: &[&'a RelativePath], stats: Vec<Stat>) -> HashMap<&'a str, Page<'a>> {
    let mut present = HashMap::with_capacity(stats.len());
    for (&file, stat) in files.iter().zip(stats) {
        if let Stat::Present(signature) = stat {
            present.insert(
                file.as_str(),
                Page {
                    file,
                    signature,
                    unchanged: false,
                    fts_rowid: None,
                },
            );
        }
    }
    present
}

/// Larger refreshes can keep more reads in flight while SQLite writes.
/// The page limit bounds batches even when all the files are empty.
struct RefreshBudget {
    cache_mib: Option<u32>,
    batch_pages: usize,
    queue_depth: usize,
}

impl RefreshBudget {
    fn for_changes(changed: &[&Page<'_>]) -> Self {
        const SMALL: RefreshBudget = RefreshBudget {
            cache_mib: None,
            batch_pages: 256,
            queue_depth: 1,
        };
        const LARGE: RefreshBudget = RefreshBudget {
            cache_mib: Some(16),
            batch_pages: 512,
            queue_depth: 2,
        };
        let bytes = changed.iter().fold(0_u64, |bytes, page| {
            bytes.saturating_add(page.signature.size)
        });
        match bytes / u64::from(MIB) {
            128.. => Self {
                cache_mib: Some(32),
                ..LARGE
            },
            32.. => LARGE,
            8.. => Self {
                cache_mib: Some(4),
                ..SMALL
            },
            _ => SMALL,
        }
    }
}

/// Rechecks the index under its write lock and applies all changes together.
fn apply_changes<'a>(
    transaction: &Transaction<'_>,
    root: &Path,
    present: &mut HashMap<&'a str, Page<'a>>,
    context: Context<'_>,
    skipped: &mut BTreeSet<&'a str>,
) -> Result<(), SearchError> {
    schema::ensure(transaction)?;
    let mut removed: Vec<(String, Option<i64>)> = Vec::new();
    let mut index_empty = true;
    {
        let mut statement = transaction.prepare(SELECT_FILES)?;
        let mut rows = statement.query(())?;
        while let Some(row) = rows.next()? {
            context.check_interrupt()?;
            index_empty = false;
            let (path, signature, fts_rowid) = schema::file_row(row)?;
            if let Some(entry) = present.get_mut(path) {
                entry.fts_rowid = fts_rowid;
                entry.unchanged = entry.signature == signature;
            } else if !skipped.contains(path) {
                removed.push((path.to_owned(), fts_rowid));
            }
        }
    }

    let mut changed: Vec<_> = present.values().filter(|page| !page.unchanged).collect();
    changed.sort_unstable_by_key(|page| page.file.as_str());
    let budget = RefreshBudget::for_changes(&changed);
    if let Some(mib) = budget.cache_mib {
        // SQLite interprets a negative cache size in KiB.
        let kib = mib * KIB;
        transaction.execute_batch(&format!("PRAGMA cache_size=-{kib};"))?;
    }
    if !removed.is_empty() {
        delete_pages(transaction, removed, context)?;
    }
    if changed.is_empty() {
        return Ok(());
    }

    // Each batch has the same byte budget as the FTS5 hash. For small
    // edits, use the default 1 MiB budget and leave an existing hash alone.
    let batch_bytes = budget.cache_mib.unwrap_or(1) * MIB;
    let hash_bytes = (index_empty || budget.cache_mib.is_some()).then_some(batch_bytes);
    let mut writer = PageWriter::prepare(transaction, hash_bytes)?;
    let (batches, oversized) = page_batches(&changed, budget.batch_pages, u64::from(batch_bytes));
    let read = |pages: &[&Page<'_>]| {
        context.time(
            || Stage::Read,
            || parallel::map(pages, context, |page| read_page(root, page.file)),
        )
    };
    let mut write = |pages: &[&Page<'a>], reads| {
        context.check_interrupt()?;
        writer.write_batch(pages, reads, skipped)
    };
    // Read oversized pages alone. Never block a pool worker waiting for
    // another worker in the same pool.
    if oversized || batches.len() == 1 || rayon::current_thread_index().is_some() {
        for pages in batches {
            write(pages, read(pages)?)?;
        }
        return Ok(());
    }

    // Overlap reads with the single SQLite writer, in path order.
    rayon::in_place_scope(|scope| {
        let (sender, receiver) = mpsc::sync_channel(budget.queue_depth);
        scope.spawn(move |_| {
            for pages in batches {
                let reads = read(pages);
                let failed = reads.is_err();
                if sender.send((pages, reads)).is_err() || failed {
                    break;
                }
            }
        });
        // Returning drops the receiver before the scope joins the
        // reader, so a failed write wakes a reader blocked in send.
        for (pages, reads) in receiver {
            write(pages, reads?)?;
        }
        Ok(())
    })
}

fn delete_pages(
    transaction: &Transaction<'_>,
    mut removed: Vec<(String, Option<i64>)>,
    context: Context<'_>,
) -> Result<(), SearchError> {
    removed.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    let mut delete_fts =
        transaction.prepare("DELETE FROM notes_fts WHERE rowid = ? AND path = ?")?;
    let mut delete_file = transaction.prepare("DELETE FROM files WHERE path = ?")?;
    for (path, rowid) in removed {
        context.check_interrupt()?;
        if let Some(rowid) = rowid
            && delete_fts.execute((rowid, &path))? == 0
        {
            return Err(SearchError::MissingDocument);
        }
        delete_file.execute((path.as_str(),))?;
    }
    Ok(())
}

/// Splits changed pages in path order at either the page or the byte
/// limit. Returns whether a single page exceeds the budget.
fn page_batches<'a, 'file>(
    changed: &'a [&'a Page<'file>],
    pages: usize,
    bytes: u64,
) -> (Vec<&'a [&'a Page<'file>]>, bool) {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut used = 0_u64;
    let mut oversized = false;
    for (end, page) in changed.iter().enumerate() {
        let size = page.signature.size;
        if end > start && (end - start == pages || used.saturating_add(size) > bytes) {
            batches.push(&changed[start..end]);
            start = end;
            used = 0;
        }
        oversized |= size > bytes;
        used += size;
    }
    if start < changed.len() {
        batches.push(&changed[start..]);
    }
    (batches, oversized)
}

/// Permanent read failures can be cached until the file changes. Transient
/// I/O failures need another attempt even when the signature stays the same.
enum Read {
    Fields(Fields),
    Unreadable,
    Retry,
}

fn read_page(root: &Path, file: &RelativePath) -> Result<Read, SearchError> {
    match read::read_text(root, file) {
        Ok(text) => fields(file, text)
            .map(Read::Fields)
            .map_err(|error| SearchError::ReadField {
                path: file.clone(),
                error,
            }),
        Err(ReadError::Os { path, error }) if error.kind() == io::ErrorKind::OutOfMemory => {
            Err(SearchError::Read(ReadError::Os { path, error }))
        }
        Err(ReadError::Decode { .. } | ReadError::NotFile { .. } | ReadError::IndexLink { .. }) => {
            Ok(Read::Unreadable)
        }
        Err(ReadError::Os { .. }) => Ok(Read::Retry),
    }
}

/// Keeps the decoded page so FTS5 can borrow the body without copying it.
struct Fields {
    title: String,
    desc: String,
    headings: String,
    tags: String,
    source: String,
    body_start: usize,
}

fn fields(path: &RelativePath, text: String) -> Result<Fields, FieldError> {
    let (frontmatter, body) = wiki_format::parse_page(&text);
    let body_start = text.len() - body.len();
    debug_assert_eq!(&text[body_start..], body);
    let stem = PurePath::stem_of(path.as_str());
    let (title, desc, tags) = match frontmatter {
        Some(frontmatter) => {
            let title = indexed_title(stem, &frontmatter)?.text;
            let desc = frontmatter.desc()?.unwrap_or_default().into_owned();
            let tags = frontmatter
                .read_field("tags")?
                .unwrap_or_default()
                .into_owned();
            (title, desc, tags)
        }
        None => (stem.to_owned(), String::new(), String::new()),
    };
    let headings = HEADING
        .finditer(body)
        .map(|heading| {
            heading
                .get(1)
                .expect("the heading pattern captures its text")
        })
        .collect::<Vec<_>>()
        .join(" ");
    Ok(Fields {
        title,
        desc,
        headings,
        tags,
        source: text,
        body_start,
    })
}

/// Reuses the same statements across all batches in the refresh.
struct PageWriter<'tx> {
    connection: &'tx Connection,
    /// Apply the new hash size on the first full-text write only.
    hash_bytes: Option<u32>,
    same_fts: Statement<'tx>,
    upsert_file: Statement<'tx>,
    replace_fts: Statement<'tx>,
}

impl<'tx> PageWriter<'tx> {
    fn prepare(
        transaction: &'tx Transaction<'_>,
        hash_bytes: Option<u32>,
    ) -> Result<Self, rusqlite::Error> {
        Ok(Self {
            connection: transaction,
            hash_bytes,
            same_fts: transaction.prepare(
                "SELECT title IS ? AND desc IS ? AND headings IS ? AND tags IS ? \
                AND body IS ? AND folder IS ? FROM notes_fts WHERE path = ? AND rowid = ?",
            )?,
            upsert_file: transaction.prepare(
                "INSERT INTO files(mtime_sec, mtime_nsec, ctime_sec, ctime_nsec,
                    size, dev, ino, path, fts_rowid) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(path) DO UPDATE SET
                    mtime_sec=excluded.mtime_sec, mtime_nsec=excluded.mtime_nsec,
                    ctime_sec=excluded.ctime_sec, ctime_nsec=excluded.ctime_nsec,
                    size=excluded.size, dev=excluded.dev, ino=excluded.ino,
                    fts_rowid=excluded.fts_rowid",
            )?,
            replace_fts: transaction.prepare(
                "INSERT OR REPLACE INTO notes_fts(title, desc, headings, tags, body, folder, path, rowid) \
                VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )?,
        })
    }

    fn write_batch<'a>(
        &mut self,
        pages: &[&Page<'a>],
        reads: Vec<Read>,
        skipped: &mut BTreeSet<&'a str>,
    ) -> Result<(), SearchError> {
        for (page, read) in pages.iter().zip(reads) {
            let path = page.file.as_str();
            let fts_rowid = match read {
                Read::Fields(fields) => Some(self.write_document(path, page.fts_rowid, &fields)?),
                Read::Unreadable | Read::Retry => {
                    skipped.insert(path);
                    // Preserve the last searchable text and its old signature.
                    // Cache only a permanent failure with no text to preserve.
                    if page.fts_rowid.is_some() || matches!(read, Read::Retry) {
                        continue;
                    }
                    None
                }
            };
            let signature = page.signature;
            self.upsert_file
                .execute(signature_params![signature, path, fts_rowid])?;
        }
        Ok(())
    }

    fn write_document(
        &mut self,
        path: &str,
        rowid: Option<i64>,
        fields: &Fields,
    ) -> Result<i64, SearchError> {
        let headings = fts_text(&fields.headings);
        let body = fts_text(&fields.source[fields.body_start..]);
        let row = (
            &fields.title,
            &fields.desc,
            &headings,
            &fields.tags,
            &body,
            PurePath::parent_of(path),
            path,
            rowid,
        );
        // Both chmod and an edit that restores mtime change ctime.
        // Reread either way, but only retokenize changed text.
        if let Some(rowid) = rowid
            && self
                .same_fts
                .query_row(row, |row| row.get(0))
                .optional()?
                .ok_or(SearchError::MissingDocument)?
        {
            return Ok(rowid);
        }
        if let Some(bytes) = self.hash_bytes.take() {
            self.connection.execute(
                "INSERT INTO notes_fts(notes_fts, rank) VALUES('hashsize', ?)",
                (i64::from(bytes),),
            )?;
        }
        self.replace_fts.execute(row)?;
        Ok(self.connection.last_insert_rowid())
    }
}
