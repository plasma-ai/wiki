//! Writes page rows, search postings and the links between chunks.

use std::ops::Range;

use rusqlite::Statement;
use rusqlite::Transaction;
use rusqlite::params;
use wiki_pytext::path::PurePath;

use crate::cache::Signature;
use crate::context::Context;
use crate::evidence::fts_text;
use crate::retrieval_index::chunks::Chunk;
use crate::retrieval_index::chunks::Page;
use crate::search::SearchError;
use crate::walk::PAGE_SUFFIX;

/// Explicit links and revisions outweigh adjacent passages. The index
/// stores both weights, so changing them requires a rebuild.
const LINK_WEIGHT: f64 = 1.0;
const ADJACENT_WEIGHT: f64 = 0.6;

/// Statements shared by all batches in a refresh.
pub(super) struct PageWriter<'tx> {
    page: Statement<'tx>,
    revision: Statement<'tx>,
    chunk: Statement<'tx>,
    fts: Statement<'tx>,
    porter: Option<Statement<'tx>>,
    adjacent: Statement<'tx>,
    entity: Statement<'tx>,
    mention: Statement<'tx>,
    wikilink: Statement<'tx>,
}

impl<'tx> PageWriter<'tx> {
    pub(super) fn prepare(
        transaction: &'tx Transaction<'_>,
        porter: bool,
    ) -> rusqlite::Result<Self> {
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
                 VALUES (?1, ?2, 'next', ?3), (?2, ?1, 'previous', ?3)",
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

    pub(super) fn insert_page(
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

        self.insert_revisions(page_id, page)?;

        // Extraction appends metadata fields after the body. Only body
        // chunks are adjacent or contain links and mentions.
        let mut body_ids = Vec::with_capacity(page.chunks.len());
        for (ordinal, chunk) in page.chunks.iter().enumerate() {
            context.check_interrupt()?;
            let id = self.insert_chunk(page_id, ordinal, chunk)?;
            if chunk.field.is_some() {
                continue;
            }
            if let Some(&previous) = body_ids.last() {
                self.adjacent.execute((previous, id, ADJACENT_WEIGHT))?;
            }
            body_ids.push(id);
        }
        self.insert_mentions_and_links(page, &body_ids)?;
        Ok(())
    }

    fn insert_revisions(&mut self, page_id: i64, page: &Page) -> rusqlite::Result<()> {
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
        Ok(())
    }

    fn insert_chunk(
        &mut self,
        page_id: i64,
        ordinal: usize,
        chunk: &Chunk,
    ) -> rusqlite::Result<i64> {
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
        Ok(id)
    }

    fn insert_mentions_and_links(&mut self, page: &Page, body_ids: &[i64]) -> rusqlite::Result<()> {
        // A line can be shared by overlapping passages or split into
        // several pieces. Use the original bytes to find all intersections.
        let chunks = &page.chunks[..body_ids.len()];
        let intersecting = |bytes: &Range<u64>| {
            let first = chunks.partition_point(|chunk| chunk.span.byte_end <= bytes.start);
            let end = chunks.partition_point(|chunk| chunk.span.byte_start < bytes.end);
            &body_ids[first..end]
        };
        for anchor in &page.anchors {
            let kind = anchor.kind.as_str();
            self.entity.execute((kind, &anchor.normalized))?;
            // A map counts one mention per line. Only the first chunk
            // carries its spelling, but every chunk can follow it.
            let mut display = Some(&anchor.display);
            for id in anchor.occurrences.iter().flat_map(intersecting) {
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
            for id in intersecting(&link.bytes) {
                self.wikilink.execute((id, &link.page_target))?;
            }
        }
        Ok(())
    }
}

fn sql_index(index: usize) -> i64 {
    i64::try_from(index).expect("an index into a page fits in i64")
}

/// Preserves chunk IDs and postings when only file metadata changed.
pub(super) fn update_signature(
    transaction: &Transaction<'_>,
    id: i64,
    signature: Signature,
) -> rusqlite::Result<()> {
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
    Ok(())
}

/// Deletes the virtual rows before the foreign key cascades to the chunks.
pub(super) fn remove_page(transaction: &Transaction<'_>, id: i64) -> rusqlite::Result<()> {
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

/// Removes unused entities and resolves links against the final chunk IDs.
///
/// A target can change even if the referring page did not.
pub(super) fn refresh_graph(
    transaction: &Transaction<'_>,
    context: Context<'_>,
) -> Result<(), SearchError> {
    transaction.execute(
        "DELETE FROM entities WHERE NOT EXISTS (
            SELECT 1 FROM mentions WHERE entity_id = entities.id
         )",
        (),
    )?;
    transaction.execute(
        "DELETE FROM edges WHERE kind IN ('wikilink', 'supersedes')",
        (),
    )?;
    // Like lint, read a target from the root, trying its page form before
    // its literal filename. A miss stays unresolved until that path exists.
    context.check_interrupt()?;
    transaction.execute(
        "INSERT OR IGNORE INTO edges(src, dst, kind, weight)
         SELECT w.src, c.id, 'wikilink', ?
         FROM wikilinks w
         LEFT JOIN pages page ON page.path = w.target || ?
         LEFT JOIN pages file ON file.path = w.target
         JOIN chunks c ON c.page_id = coalesce(page.id, file.id) AND c.ordinal = 0
         WHERE w.src != c.id",
        (LINK_WEIGHT, PAGE_SUFFIX),
    )?;
    context.check_interrupt()?;
    transaction.execute(
        "INSERT OR IGNORE INTO edges(src, dst, kind, weight)
         SELECT newer.id, older.id, 'supersedes', ?
         FROM revisions r JOIN pages p ON p.memory_id = r.older_memory_id
         JOIN chunks newer ON newer.page_id = r.newer_id AND newer.ordinal = 0
         JOIN chunks older ON older.page_id = p.id AND older.ordinal = 0
         WHERE newer.id != older.id",
        [LINK_WEIGHT],
    )?;
    Ok(())
}
