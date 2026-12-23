//! Entity mentions and topic frequencies within a folder and date range.

use std::collections::HashMap;

use rusqlite::params_from_iter;
use rusqlite::types::Value;

use super::VersionFilter;
use super::append_eligibility_filters;
use super::coordinate;
use super::fresh_lines;
use super::open_index;
use crate::anchors::extract_topic_terms;
use crate::anchors::normalize_entity_name;
use crate::context::Context;
use crate::notice::Notice;
use crate::run::Run;
use crate::search::SearchError;
use crate::settings::Settings;
use crate::temporal::TimeFilter;
use crate::temporal::format_date;
use crate::walk::Listing;

/// One evidence-backed mention of an entity in `wiki map --entities` / `--entity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityMention {
    /// Page path below wiki root.
    pub path: String,
    /// 1-based physical line number of the mention.
    pub line: usize,
    /// Normalized event date (`YYYY-MM-DD`) when available.
    pub event_date: Option<String>,
}

/// One entity summary entry returned by `wiki map --entities` or `--entity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntitySummary {
    /// Entity kind (`wikilink`, `email`, `handle`, `ticket`, `identifier`, `proper`).
    pub kind: String,
    /// Normalized lookup key.
    pub normalized: String,
    /// Original display spelling.
    pub display: String,
    /// Total matching mentions in scope.
    pub mentions_count: usize,
    /// Sample evidence-backed mention locations (chronological / path ordered).
    pub mentions: Vec<EntityMention>,
}

/// One corpus-weighted topic entry returned by `wiki map --topics`.
#[derive(Debug, Clone, PartialEq)]
pub struct TopicSummary {
    /// Topic keyword.
    pub term: String,
    /// Total occurrences across matching pages.
    pub occurrences: usize,
    /// Distinct pages mentioning `term`.
    pub pages: usize,
    /// TF-IDF weight: `ln(1 + occurrences) * ln((1 + total_pages) / (1 + pages))`.
    pub score: f64,
}

/// Lists the most frequently mentioned entities in scope.
///
/// # Errors
///
/// Returns [`SearchError`] on settings, scope, walk, or SQLite failures.
pub fn map_entities(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    entity_filter: Option<&str>,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
) -> Run<Vec<EntitySummary>, SearchError> {
    let mut notices = Vec::new();
    let result = map_entities_inner(
        listing,
        settings,
        name,
        entity_filter,
        limit,
        time,
        context,
        &mut notices,
    );
    Run { result, notices }
}

/// Lists topics weighted by their frequency across the pages in scope.
///
/// # Errors
///
/// Returns [`SearchError`] on settings, scope, walk, or SQLite failures.
pub fn map_topics(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
) -> Run<Vec<TopicSummary>, SearchError> {
    let mut notices = Vec::new();
    let result = map_topics_inner(listing, settings, name, limit, time, context, &mut notices);
    Run { result, notices }
}

/// Internal implementation of [`map_entities`].
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper threading entity map filters and notice buffer"
)]
fn map_entities_inner(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    entity_filter: Option<&str>,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<EntitySummary>, SearchError> {
    settings.validate().map_err(SearchError::Settings)?;
    let (connection, scope) = open_index(listing, settings, name, false, context, notices)?;

    let version = VersionFilter {
        time,
        ..VersionFilter::default()
    };
    let mut sql = String::from(
        "SELECT e.id, e.kind, e.normalized, MIN(m.display), COUNT(*) AS cnt \
         FROM entities e \
         JOIN mentions m ON m.entity_id = e.id \
         JOIN chunks c ON c.id = m.chunk_id \
         JOIN pages p ON p.id = c.page_id \
         WHERE m.display IS NOT NULL",
    );
    let mut params: Vec<Value> = Vec::new();
    if let Some(target) = entity_filter {
        let norm = normalize_entity_name(target);
        if norm.is_empty() {
            return Ok(Vec::new());
        }
        sql.push_str(" AND instr(e.normalized, ?) > 0");
        params.push(Value::Text(norm));
    }
    append_eligibility_filters(&mut sql, &mut params, &scope, version);
    sql.push_str(" GROUP BY e.id ORDER BY cnt DESC, e.normalized, e.kind LIMIT ?");
    params.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));

    let mut stmt = connection.prepare(&sql)?;
    let entities: Vec<(i64, String, String, String, i64)> = stmt
        .query_map(params_from_iter(params), |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    let max_mentions_per_entity = if entity_filter.is_some() {
        50_i64
    } else {
        5_i64
    };
    let mut out = Vec::with_capacity(entities.len());
    for (entity_id, kind, normalized, display, cnt) in entities {
        context.check_interrupt()?;
        let mut m_sql = String::from(
            "SELECT p.path, m.line, COALESCE(c.event_us, p.event_us, p.created_us) AS ev \
             FROM mentions m \
             JOIN chunks c ON c.id = m.chunk_id \
             JOIN pages p ON p.id = c.page_id \
             WHERE m.entity_id = ? AND m.display IS NOT NULL",
        );
        let mut m_params = vec![Value::Integer(entity_id)];
        append_eligibility_filters(&mut m_sql, &mut m_params, &scope, version);
        m_sql.push_str(" ORDER BY ev ASC, p.path ASC, m.line ASC LIMIT ?");
        m_params.push(Value::Integer(max_mentions_per_entity));

        let mut m_stmt = connection.prepare(&m_sql)?;
        let mentions = m_stmt
            .query_map(params_from_iter(m_params), |row| {
                let line: i64 = row.get(1)?;
                let ev: Option<i64> = row.get(2)?;
                Ok(EntityMention {
                    path: row.get(0)?,
                    line: usize::try_from(line).unwrap_or(1),
                    event_date: ev.and_then(format_date),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        out.push(EntitySummary {
            kind,
            normalized,
            display,
            mentions_count: usize::try_from(cnt).unwrap_or(0),
            mentions,
        });
    }
    Ok(out)
}

/// Internal implementation of [`map_topics`].
fn map_topics_inner(
    listing: &mut Listing<'_>,
    settings: &Settings,
    name: &str,
    limit: usize,
    time: TimeFilter,
    context: Context<'_>,
    notices: &mut Vec<Notice>,
) -> Result<Vec<TopicSummary>, SearchError> {
    settings.validate().map_err(SearchError::Settings)?;
    let (connection, scope) = open_index(listing, settings, name, false, context, notices)?;

    let version = VersionFilter {
        time,
        ..VersionFilter::default()
    };
    let mut sql = String::from(
        "SELECT c.page_id, c.text, c.line_start, c.line_end, c.byte_start, c.byte_end \
         FROM chunks c \
         JOIN pages p ON p.id = c.page_id \
         WHERE c.match_field IS NULL",
    );
    let mut params = Vec::new();
    append_eligibility_filters(&mut sql, &mut params, &scope, version);

    sql.push_str(" ORDER BY c.page_id, c.ordinal");
    let mut stmt = connection.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(params))?;

    // Restore hard-split lines before tokenizing, and count each line in
    // an overlapping pair of chunks only once.
    #[derive(Default)]
    struct Frequency {
        occurrences: usize,
        pages: usize,
        last_page: Option<i64>,
    }
    let mut total_pages = 0_usize;
    let mut counts: HashMap<String, Frequency> = HashMap::new();
    let mut pending = String::new();
    let mut previous = None;
    let mut count = |page_id: i64, content: &str| {
        for term in extract_topic_terms(content) {
            let frequency = counts.entry(term).or_default();
            frequency.occurrences += 1;
            if frequency.last_page != Some(page_id) {
                frequency.pages += 1;
                frequency.last_page = Some(page_id);
            }
        }
    };

    while let Some(row) = rows.next()? {
        context.check_interrupt()?;
        let page: i64 = row.get(0)?;
        let content: String = row.get(1)?;
        let line_start: usize = coordinate(row, 2)?;
        let line_end: usize = coordinate(row, 3)?;
        let byte_start: i64 = row.get(4)?;
        let byte_end: i64 = row.get(5)?;
        let mut overlap_end = 0;

        if let Some((old_page, old_line, old_byte)) = previous {
            if old_page != page || old_byte != byte_start {
                count(old_page, &pending);
                pending.clear();
                if old_page == page {
                    overlap_end = old_line;
                } else {
                    total_pages += 1;
                }
            }
        } else {
            total_pages += 1;
        }
        pending.push_str(fresh_lines(&content, line_start, overlap_end));
        previous = Some((page, line_end, byte_end));
    }
    if let Some((page, _, _)) = previous {
        count(page, &pending);
    }

    let total_f = f64::from(u32::try_from(total_pages).unwrap_or(u32::MAX));

    let mut topics = Vec::with_capacity(counts.len());
    for (term, frequency) in counts {
        let occ = frequency.occurrences;
        let df = frequency.pages;
        // Reject ubiquitous terms present in >80% of pages when corpus has >= 5 pages.
        if total_pages >= 5 && df * 5 > total_pages * 4 {
            continue;
        }
        let occ_f = f64::from(u32::try_from(occ).unwrap_or(u32::MAX));
        let df_f = f64::from(u32::try_from(df).unwrap_or(u32::MAX));
        let score = (1.0 + occ_f).ln() * ((1.0 + total_f) / (1.0 + df_f)).ln();
        topics.push(TopicSummary {
            term,
            occurrences: occ,
            pages: df,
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
    Ok(topics)
}
