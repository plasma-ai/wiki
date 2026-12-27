//! Entity mentions and topic frequencies within a folder and date range.

use std::collections::HashMap;

use rusqlite::Connection;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use serde::Serialize;

use super::Eligibility;
use super::VersionFilter;
use super::coordinate;
use super::fresh_lines;
use super::open_index;
use crate::anchors::extract_topic_terms;
use crate::anchors::normalize_entity_name;
use crate::context::Context;
use crate::relative::RelativePath;
use crate::run::Run;
use crate::search::SearchError;
use crate::settings::Settings;
use crate::temporal::TimeFilter;
use crate::temporal::format_date;
use crate::walk::Listing;

/// A source location in an entity map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EntityMention {
    /// Page path below wiki root.
    pub path: String,
    /// 1-based physical line number of the mention.
    pub line: usize,
    /// Normalized event date (`YYYY-MM-DD`) when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_date: Option<String>,
}

/// An entity and its sources in `wiki map --entities` or `--entity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EntitySummary {
    /// Entity kind (`wikilink`, `email`, `handle`, `ticket`, `identifier`, `proper`).
    pub kind: String,
    /// Normalized lookup key.
    pub normalized: String,
    /// Original display spelling.
    pub display: String,
    /// Total matching mentions in scope.
    pub mentions_count: usize,
    /// Sample locations ordered by date, path and line.
    pub mentions: Vec<EntityMention>,
}

/// A topic ranked by frequency and specificity in `wiki map --topics`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopicSummary {
    /// Topic keyword.
    pub term: String,
    /// TF-IDF weight: `ln(1 + occurrences) * ln((1 + total_pages) / (1 + pages))`.
    pub score: f64,
    /// Total occurrences across matching pages.
    pub occurrences: usize,
    /// Distinct pages mentioning `term`.
    pub pages: usize,
}

/// Lists the most frequently mentioned entities in scope.
///
/// A substring filter on normalized names allows a larger sample of locations.
/// Counts include every matching mention.
///
/// # Errors
///
/// Returns [`SearchError`] if settings or scope are invalid, the walk or index
/// lookup fails, or the operation is interrupted.
pub fn map_entities(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    entity_filter: Option<&str>,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
) -> Run<Vec<EntitySummary>, SearchError> {
    const OVERVIEW_MENTIONS: i64 = 5;
    const DETAIL_MENTIONS: i64 = 50;

    Run::collect(|notices| {
        settings.validate().map_err(SearchError::Settings)?;
        let (connection, scope) = open_index(listing, settings, name, false, context, notices)?;
        let eligibility = map_eligibility(&scope, time);
        let entities = entity_counts(&connection, eligibility, entity_filter, limit)?;

        let sample = if entity_filter.is_some() {
            DETAIL_MENTIONS
        } else {
            OVERVIEW_MENTIONS
        };
        let mut sql = String::from(
            "SELECT p.path, m.line, COALESCE(c.event_us, p.event_us, p.created_us) AS event
             FROM mentions m
             JOIN chunks c ON c.id = m.chunk_id
             JOIN pages p ON p.id = c.page_id
             WHERE m.entity_id = ? AND m.display IS NOT NULL",
        );
        let mut params = Vec::new();
        eligibility.append(&mut sql, &mut params);
        sql.push_str(" ORDER BY event, p.path, m.line LIMIT ?");
        params.push(Value::Integer(sample));

        // Prepare the lookup only after the first interrupt check, and only
        // if there are entities to show.
        let mut statement = None;
        let mut summaries = Vec::with_capacity(entities.len());
        for (id, mut entity) in entities {
            context.check_interrupt()?;
            let statement = match &mut statement {
                Some(statement) => statement,
                None => statement.insert(connection.prepare(&sql)?),
            };
            let id = Value::Integer(id);
            let bindings = params_from_iter(std::iter::once(&id).chain(&params));
            entity.mentions = statement
                .query_map(bindings, mention)?
                .collect::<rusqlite::Result<_>>()?;
            summaries.push(entity);
        }
        Ok(summaries)
    })
}

fn entity_counts(
    connection: &Connection,
    eligibility: Eligibility<'_>,
    entity_filter: Option<&str>,
    limit: usize,
) -> rusqlite::Result<Vec<(i64, EntitySummary)>> {
    let mut sql = String::from(
        "SELECT e.id, e.kind, e.normalized, MIN(m.display), COUNT(*) AS mentions
         FROM entities e
         JOIN mentions m ON m.entity_id = e.id
         JOIN chunks c ON c.id = m.chunk_id
         JOIN pages p ON p.id = c.page_id
         WHERE m.display IS NOT NULL",
    );
    let mut params = Vec::new();
    if let Some(target) = entity_filter {
        let normalized = normalize_entity_name(target);
        if normalized.is_empty() {
            return Ok(Vec::new());
        }
        sql.push_str(" AND instr(e.normalized, ?) > 0");
        params.push(Value::Text(normalized));
    }
    eligibility.append(&mut sql, &mut params);
    sql.push_str(" GROUP BY e.id ORDER BY mentions DESC, e.normalized, e.kind LIMIT ?");
    params.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));

    let mut statement = connection.prepare(&sql)?;
    statement
        .query_map(params_from_iter(params), |row| {
            let id = row.get(0)?;
            let entity = EntitySummary {
                kind: row.get(1)?,
                normalized: row.get(2)?,
                display: row.get(3)?,
                mentions_count: usize::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                mentions: Vec::new(),
            };
            Ok((id, entity))
        })?
        .collect()
}

fn mention(row: &rusqlite::Row<'_>) -> rusqlite::Result<EntityMention> {
    let line: i64 = row.get(1)?;
    let event: Option<i64> = row.get(2)?;
    Ok(EntityMention {
        path: row.get(0)?,
        line: usize::try_from(line).unwrap_or(1),
        event_date: event.and_then(format_date),
    })
}

/// Lists topics weighted by their frequency across the pages in scope.
///
/// Only body text contributes. A line shared by adjacent chunks counts once.
///
/// # Errors
///
/// Returns [`SearchError`] if settings or scope are invalid, the walk or index
/// lookup fails, or the operation is interrupted.
pub fn map_topics(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
) -> Run<Vec<TopicSummary>, SearchError> {
    Run::collect(|notices| {
        settings.validate().map_err(SearchError::Settings)?;
        let (connection, scope) = open_index(listing, settings, name, false, context, notices)?;
        let mut sql = String::from(
            "SELECT c.page_id, c.text, c.line_start, c.line_end, c.byte_start, c.byte_end
             FROM chunks c
             JOIN pages p ON p.id = c.page_id
             WHERE c.match_field IS NULL",
        );
        let mut params = Vec::new();
        map_eligibility(&scope, time).append(&mut sql, &mut params);
        sql.push_str(" ORDER BY c.page_id, c.ordinal");

        let mut statement = connection.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(params))?;
        let mut counts = TopicCounts::default();
        let mut pending = String::new();
        let mut previous = None;
        while let Some(row) = rows.next()? {
            context.check_interrupt()?;
            let page: i64 = row.get(0)?;
            let content: String = row.get(1)?;
            let line_start: usize = coordinate(row, 2)?;
            let line_end: usize = coordinate(row, 3)?;
            let byte_start: i64 = row.get(4)?;
            let byte_end: i64 = row.get(5)?;

            let new_page = previous.is_none_or(|(id, _, _)| id != page);
            if new_page {
                counts.pages += 1;
            }
            // Contiguous byte ranges split a physical line, possibly inside
            // a word. Join them before tokenizing. Other chunks can overlap
            // by whole lines, which count only once.
            let mut overlap_end = 0;
            if let Some((old_page, old_line, old_byte)) = previous
                && (new_page || old_byte != byte_start)
            {
                counts.record(old_page, &pending);
                pending.clear();
                if !new_page {
                    overlap_end = old_line;
                }
            }
            pending.push_str(fresh_lines(&content, line_start, overlap_end));
            previous = Some((page, line_end, byte_end));
        }
        if let Some((page, _, _)) = previous {
            counts.record(page, &pending);
        }
        Ok(counts.ranked(limit))
    })
}

fn map_eligibility(scope: &RelativePath, time: TimeFilter) -> Eligibility<'_> {
    Eligibility {
        scope,
        version: VersionFilter {
            time,
            ..VersionFilter::default()
        },
        tag: None,
    }
}

#[derive(Default)]
struct TopicCounts {
    pages: usize,
    terms: HashMap<String, Frequency>,
}

#[derive(Default)]
struct Frequency {
    occurrences: usize,
    pages: usize,
    last_page: Option<i64>,
}

impl TopicCounts {
    fn record(&mut self, page: i64, content: &str) {
        for term in extract_topic_terms(content) {
            let frequency = self.terms.entry(term).or_default();
            frequency.occurrences += 1;
            // Chunks arrive in page order, so one page ID per term suffices.
            if frequency.last_page != Some(page) {
                frequency.pages += 1;
                frequency.last_page = Some(page);
            }
        }
    }

    fn ranked(self, limit: usize) -> Vec<TopicSummary> {
        // Keep common terms in small collections. Compare page shares exactly
        // so a term at the cutoff still qualifies.
        const MIN_PAGES_TO_FILTER: usize = 5;
        const MAX_PAGE_SHARE: (usize, usize) = (4, 5);
        let (numerator, denominator) = MAX_PAGE_SHARE;
        let count = |value| f64::from(u32::try_from(value).unwrap_or(u32::MAX));
        let total = count(self.pages);

        let mut topics = Vec::with_capacity(self.terms.len());
        for (term, frequency) in self.terms {
            let Frequency {
                occurrences, pages, ..
            } = frequency;
            if self.pages >= MIN_PAGES_TO_FILTER && pages * denominator > self.pages * numerator {
                continue;
            }
            let score =
                (1.0 + count(occurrences)).ln() * ((1.0 + total) / (1.0 + count(pages))).ln();
            topics.push(TopicSummary {
                term,
                occurrences,
                pages,
                score,
            });
        }

        topics.sort_by(|left, right| {
            right
                .score
                .total_cmp(&left.score)
                .then_with(|| right.occurrences.cmp(&left.occurrences))
                .then_with(|| left.term.cmp(&right.term))
        });
        topics.truncate(limit.max(1));
        topics
    }
}
