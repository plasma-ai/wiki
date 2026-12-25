//! Reconciles a walk with indexed pages and cached decoding failures.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::io;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::Transaction;

use crate::cache;
use crate::cache::Signature;
use crate::cache::Stat;
use crate::context::Context;
use crate::context::Interrupted;
use crate::notice::Notice;
use crate::parallel;
use crate::read::ReadError;
use crate::relative::RelativePath;
use crate::retrieval_index::PageDigest;
use crate::retrieval_index::chunks;
use crate::retrieval_index::writer;
use crate::retrieval_index::writer::PageWriter;
use crate::search::SearchError;
use crate::settings::TimestampPolicy;

/// Bound the input held for parallel extraction. One oversized page gets
/// its own batch. A separate count limit covers small and empty files.
const BATCH_BYTES: u64 = 16 * 1024 * 1024;
const BATCH_PAGES: usize = 256;

/// A file on disk, with its previous entry if the signature changed.
struct Pending<'a> {
    file: &'a RelativePath,
    signature: Signature,
    previous: Option<(i64, PageDigest)>,
}

/// The work left to bring an index up to date.
pub(super) struct Survey<'a> {
    pending: HashMap<&'a str, Pending<'a>>,
    removed: Vec<i64>,
    skipped: BTreeSet<&'a str>,
    invalid_utf8: BTreeMap<String, Signature>,
    invalid_utf8_changed: bool,
}

impl<'a> Survey<'a> {
    /// Records each path with its exact spelling on disk.
    pub(super) fn read(
        root: &Path,
        files: &[&'a RelativePath],
        context: Context<'_>,
    ) -> Result<Self, SearchError> {
        let stats = parallel::map(files, context, |file| {
            Ok::<_, Interrupted>(cache::stat(&root.join(file.as_str())))
        })?;
        let mut pending = HashMap::with_capacity(files.len());
        let mut skipped = BTreeSet::new();
        for (&file, stat) in files.iter().zip(stats) {
            let path = file.as_str();
            match stat {
                Stat::Present(signature) => {
                    pending.insert(
                        path,
                        Pending {
                            file,
                            signature,
                            previous: None,
                        },
                    );
                }
                Stat::Gone => {}
                Stat::Failed => {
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

    /// Keeps the old digest only for pages whose signatures changed.
    pub(super) fn reconcile(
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

        self.reconcile_decode_failures(connection)?;
        Ok(())
    }

    /// Keeps decode failures out of page counts and snapshot IDs. If the
    /// saved list is damaged, retry the files and replace the list.
    fn reconcile_decode_failures(&mut self, connection: &Connection) -> rusqlite::Result<()> {
        let mut statement =
            connection.prepare("SELECT value FROM meta WHERE key='invalid_utf8'")?;
        let mut rows = statement.query(())?;
        let Some(row) = rows.next()? else {
            return Ok(());
        };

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
        Ok(())
    }

    pub(super) fn has_changes(&self) -> bool {
        !self.pending.is_empty() || !self.removed.is_empty() || self.invalid_utf8_changed
    }

    /// Extracts pages in parallel and writes them in path order.
    pub(super) fn refresh(
        &mut self,
        transaction: &Transaction<'_>,
        root: &Path,
        policy: &TimestampPolicy,
        porter: bool,
        context: Context<'_>,
    ) -> Result<(), SearchError> {
        for &id in &self.removed {
            context.check_interrupt()?;
            writer::remove_page(transaction, id)?;
        }
        let mut graph_changed = !self.removed.is_empty();
        let mut entries: Vec<_> = self.pending.values().collect();
        entries.sort_unstable_by_key(|entry| entry.file.as_str());
        let mut writer = PageWriter::prepare(transaction, porter)?;
        let mut remaining = entries.as_slice();
        while !remaining.is_empty() {
            let (batch, rest) = remaining.split_at(batch_size(remaining));
            remaining = rest;
            let reads = parallel::map(batch, context, |entry| {
                Ok::<_, Interrupted>(chunks::extract(root, entry.file, policy))
            })?;
            for (entry, read) in batch.iter().zip(reads) {
                context.check_interrupt()?;
                let path = entry.file.as_str();
                let page = match read {
                    Ok(page) => Some(page),
                    Err(error) => {
                        if let ReadError::Os { error: cause, .. } = &error
                            && cause.kind() == io::ErrorKind::OutOfMemory
                        {
                            return Err(SearchError::Read(error));
                        }
                        self.skipped.insert(path);
                        // A transient I/O error keeps the old row. A file that
                        // cannot hold a page must lose its stale passages.
                        match error {
                            ReadError::Os { .. } => continue,
                            ReadError::Decode { .. } => {
                                self.invalid_utf8.insert(path.to_owned(), entry.signature);
                                self.invalid_utf8_changed = true;
                            }
                            ReadError::NotFile { .. } | ReadError::IndexLink { .. } => {}
                        }
                        None
                    }
                };

                if let Some((id, digest)) = entry.previous {
                    if page.as_ref().is_some_and(|page| page.digest == digest) {
                        writer::update_signature(transaction, id, entry.signature)?;
                        continue;
                    }
                    writer::remove_page(transaction, id)?;
                    graph_changed = true;
                }
                if let Some(page) = page {
                    writer.insert_page(path, entry.signature, &page, context)?;
                    graph_changed = true;
                }
            }
        }
        if self.invalid_utf8_changed {
            self.save_decode_failures(transaction)?;
        }
        if graph_changed {
            writer::refresh_graph(transaction, context)?;
        }
        Ok(())
    }

    fn save_decode_failures(&self, transaction: &Transaction<'_>) -> rusqlite::Result<()> {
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
        Ok(())
    }

    pub(super) fn report(self, notices: &mut Vec<Notice>) {
        notices.extend(self.skipped.into_iter().map(|path| Notice::ReadSkip {
            path: path.to_owned(),
        }));
    }
}

fn batch_size(entries: &[&Pending<'_>]) -> usize {
    let mut bytes = 0_u64;
    let mut count = 0;
    for entry in entries.iter().take(BATCH_PAGES) {
        bytes = bytes.saturating_add(entry.signature.size);
        if count > 0 && bytes > BATCH_BYTES {
            break;
        }
        count += 1;
    }
    count
}
