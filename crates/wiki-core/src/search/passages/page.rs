//! Projects eligible sections into FTS5 and maps matches back to source lines.

use std::num::NonZeroUsize;
use std::ops::Range;

use rusqlite::Connection;
use rusqlite::OptionalExtension as _;
use rusqlite::Statement;
use wiki_format::Frontmatter;
use wiki_pytext::path::PurePath;

use crate::evidence::LineMap;
use crate::evidence::PageMeta;
use crate::evidence::Passage;
use crate::evidence::SourceSpan;
use crate::evidence::choose_sentinels;
use crate::evidence::extract_body_passages;
use crate::evidence::fts_text;
use crate::evidence::locate_highlighted_spans;
use crate::evidence::match_anchor;
use crate::search::HEADING;
use crate::search::SearchError;
use crate::search::SearchOptions;
use crate::search::indexed_title;
use crate::search::page_meta;
use crate::search::passages::CandidateRow;
use crate::settings::TimestampPolicy;

const METADATA: &str = "SELECT title, desc, tags FROM notes_fts WHERE rowid = ?";

/// The ranked query has already computed BM25 across all matching pages.
/// Seek to the selected row for the much larger highlighted fields.
const HIGHLIGHT: &str = "SELECT highlight(notes_fts, 0, ?1, ?2), \
    highlight(notes_fts, 1, ?1, ?2), highlight(notes_fts, 2, ?1, ?2), \
    highlight(notes_fts, 3, ?1, ?2), highlight(notes_fts, 4, ?1, ?2) \
    FROM notes_fts WHERE notes_fts MATCH ?3 AND rowid = ?4";

/// Reuses both statements for all candidates in one ranked query.
pub(super) struct Highlighter<'a> {
    metadata: Statement<'a>,
    highlight: Statement<'a>,
}

impl<'a> Highlighter<'a> {
    pub(super) fn prepare(connection: &'a Connection) -> rusqlite::Result<Self> {
        Ok(Self {
            metadata: connection.prepare(METADATA)?,
            highlight: connection.prepare(HIGHLIGHT)?,
        })
    }

    pub(super) fn passages(
        &mut self,
        page: &Page<'_>,
        id: i64,
        expression: &str,
    ) -> rusqlite::Result<Option<Vec<Passage>>> {
        // The indexed fields include the filename and decoded YAML escapes
        // which need not appear literally in the page.
        let (start, end) = self.metadata.query_row([id], |record| {
            let field = |i| record.get_ref(i)?.as_str().map_err(rusqlite::Error::from);
            Ok(choose_sentinels(&[
                &page.map.text,
                field(0)?,
                field(1)?,
                field(2)?,
            ]))
        })?;
        let Some(fields) = self
            .highlight
            .query_row((&start, &end, expression, id), HighlightedRow::from_row)
            .optional()?
        else {
            return Ok(None);
        };
        let passages = page.passages(&fields, (&start, &end));
        if passages.is_empty() && !page.options.time.is_empty() {
            return Ok(None);
        }
        Ok(Some(passages))
    }
}

struct HighlightedRow {
    title: String,
    desc: String,
    headings: String,
    tags: String,
    body: String,
}

impl HighlightedRow {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            title: row.get(0)?,
            desc: row.get(1)?,
            headings: row.get(2)?,
            tags: row.get(3)?,
            body: row.get(4)?,
        })
    }
}

/// The same decoded source supplies date eligibility and physical citations.
pub(super) struct Page<'a> {
    stem: &'a str,
    map: LineMap<'a>,
    frontmatter: Option<Frontmatter>,
    body_offset: usize,
    options: &'a SearchOptions,
    pub(super) meta: PageMeta,
}

impl<'a> Page<'a> {
    pub(super) fn parse(
        path: &'a str,
        raw: &'a [u8],
        options: &'a SearchOptions,
        policy: &TimestampPolicy,
    ) -> Option<Self> {
        let map = LineMap::from_raw_bytes(raw).ok()?;
        let (frontmatter, body) = wiki_format::parse_page(&map.text);
        let body_offset = map.text.len() - body.len();
        let meta = page_meta(path, frontmatter.as_ref(), policy);
        let time = options.time;
        // A wholly ineligible document would add an empty row to the
        // projected index, changing BM25 statistics for the eligible pages.
        if !time.matches(meta.timestamp())
            && !map
                .headings
                .iter()
                .any(|heading| time.matches(heading.timestamp()))
        {
            return None;
        }
        Some(Self {
            stem: PurePath::stem_of(path),
            map,
            frontmatter,
            body_offset,
            options,
            meta,
        })
    }

    /// Re-evaluates the complete expression on eligible sections together.
    /// Blank whole lines byte for byte so FTS5 still points into the original.
    pub(super) fn project(
        &self,
        connection: &Connection,
        projection: &Connection,
        row: &CandidateRow,
        target: i64,
    ) -> Result<(), SearchError> {
        let map = &self.map;
        let body_offset = self.body_offset;
        let time = self.options.time;
        let page_date = self.meta.timestamp();
        let mut body = map.text.as_bytes()[body_offset..].to_vec();
        for (index, line) in map.lines.iter().enumerate() {
            if line.decoded_start < body_offset {
                continue;
            }
            if !time.matches(map.line_date(index, page_date)) {
                body[line.decoded_start - body_offset..line.decoded_end - body_offset].fill(b' ');
            }
        }
        let body = std::str::from_utf8(&body).expect("whole lines were replaced with ASCII");
        let headings = self
            .heading_spans()
            .map(|(_, span)| &map.text[span])
            .collect::<Vec<_>>()
            .join(" ");
        let (title, desc, tags): (String, String, String) = if time.matches(page_date) {
            connection.query_row(METADATA, [row.rowid], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
        } else {
            (String::new(), String::new(), String::new())
        };
        projection.execute(
            "INSERT OR REPLACE INTO notes_fts(rowid, path, title, desc, headings, tags, body) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            (
                target,
                &row.path,
                title,
                desc,
                fts_text(&headings),
                tags,
                fts_text(body),
            ),
        )?;
        Ok(())
    }

    /// Metadata-only hits cite the matching field when no body window matches.
    fn passages(&self, fields: &HighlightedRow, markers: (&str, &str)) -> Vec<Passage> {
        let limit = self.options.passages.map_or(1, NonZeroUsize::get);
        let passages = extract_body_passages(
            &self.map,
            self.body_offset,
            &fields.body,
            markers,
            limit,
            self.options,
            &self.meta,
        );
        if !passages.is_empty() {
            return passages;
        }
        self.metadata_passages(fields, markers, limit)
    }

    /// Metadata matches belong to individual fields or headings, even when
    /// the index joins several headings into a single column.
    fn metadata_passages(
        &self,
        fields: &HighlightedRow,
        (start, end): (&str, &str),
        limit: usize,
    ) -> Vec<Passage> {
        let mut passages = Vec::new();
        let candidates = [
            ("title", &fields.title),
            ("desc", &fields.desc),
            ("headings", &fields.headings),
            ("tags", &fields.tags),
        ];
        for (field, highlighted) in candidates {
            let matches = locate_highlighted_spans(highlighted, start, end);
            if matches.is_empty() {
                continue;
            }
            if field == "headings" {
                self.append_headings(&matches, limit, &mut passages);
            } else {
                let Some(span) = self.field_span(field, &matches) else {
                    continue;
                };
                let plain = highlighted.replace(start, "").replace(end, "");
                passages.push(Passage {
                    span,
                    heading: None,
                    heading_line: None,
                    event_date: self.meta.event_date.clone(),
                    event_at: self.meta.event_at,
                    anchor: match_anchor(&plain, &matches),
                    text: plain,
                    match_field: Some(field.to_owned()),
                    role: None,
                    resolved_dates: Vec::new(),
                });
            }
            if passages.len() == limit {
                break;
            }
        }
        passages
    }

    fn field_span(&self, field: &str, matches: &[(usize, usize)]) -> Option<SourceSpan> {
        let range = self
            .frontmatter
            .as_ref()
            .and_then(|block| field_source(block, field, self.stem, matches));
        match range {
            Some(range) => self.map.span_for_field(range),
            None => Some(SourceSpan::FILENAME),
        }
    }

    /// The heading pattern can cross blank lines. Filter the original captures
    /// so blanking a section cannot change the text or offsets of later headings.
    fn heading_spans(&self) -> impl Iterator<Item = (usize, Range<usize>)> {
        let map = &self.map;
        let page_date = self.meta.timestamp();
        let time = self.options.time;
        HEADING
            .finditer(&map.text[self.body_offset..])
            .filter_map(move |heading| {
                let capture = heading
                    .span(1)
                    .expect("the heading pattern captures its text");
                let span = self.body_offset + capture.start..self.body_offset + capture.end;
                let line = map.line_index_for_decoded_offset(span.start)?;
                time.matches(map.line_date(line, page_date))
                    .then_some((line, span))
            })
    }

    /// Maps the space-separated captures in the headings column back to
    /// physical lines. Multiple highlights on the same line count only once.
    fn append_headings(
        &self,
        matches: &[(usize, usize)],
        limit: usize,
        passages: &mut Vec<Passage>,
    ) {
        let map = &self.map;
        let mut offset = 0;
        for (line, capture) in self.heading_spans() {
            let base = offset;
            let end = offset + capture.len();
            let first = matches.partition_point(|&(_, end)| end <= offset);
            offset = end + 1;
            let Some(&(left, right)) = matches.get(first) else {
                break;
            };
            if left >= end {
                continue;
            }
            let date = map.heading_for_line(line).and_then(|h| h.date.as_ref());
            // A phrase can span two captures in the headings column.
            let prefix = capture.start - map.lines[line].decoded_start;
            let anchor = prefix + left.saturating_sub(base)..prefix + right.min(end) - base;
            let source = map.slice_lines(line, line);
            if source.get(anchor.clone()).is_none() {
                continue;
            }
            passages.push(Passage {
                span: map.span_for_lines(line, line),
                heading: None,
                heading_line: None,
                event_date: date
                    .map(|(date, _)| date.clone())
                    .or_else(|| self.meta.event_date.clone()),
                event_at: date.map(|(_, at)| *at).or(self.meta.event_at),
                text: source.to_owned(),
                anchor,
                match_field: Some("headings".to_owned()),
                role: None,
                resolved_dates: Vec::new(),
            });
            if passages.len() == limit {
                break;
            }
        }
    }
}

/// The title column joins the filename stem, name and title. Only the last
/// two can point to lines in the page. A match in both spans the two fields
/// in whichever order they appear in the frontmatter.
fn field_source(
    block: &Frontmatter,
    field: &str,
    stem: &str,
    matches: &[(usize, usize)],
) -> Option<Range<usize>> {
    let span = |key| block.field_span(key).unwrap_or(0..block.as_str().len());
    if field != "title" {
        return Some(span(field));
    }
    let title = indexed_title(stem, block).ok()?;
    [("title", title.title), ("name", title.name)]
        .into_iter()
        .filter(|(_, part)| {
            matches
                .iter()
                .any(|&(start, end)| start < part.end && part.start < end)
        })
        .map(|(key, _)| span(key))
        .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
}
