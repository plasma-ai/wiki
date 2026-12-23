//! Expand a diverse set of search hits through links and shared entities.

use std::collections::BTreeSet;
use std::collections::HashMap;

use rusqlite::Connection;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

use super::DEFAULT_GRAPH_DECAY;
use super::Eligibility;
use super::ExpansionOptions;
use crate::context::Context;
use crate::search::SearchError;

/// Break weight ties by source position. Row IDs can change on refresh.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct GraphNode {
    path: String,
    ordinal: i64,
    id: i64,
}

fn graph_node(row: &rusqlite::Row<'_>) -> rusqlite::Result<GraphNode> {
    Ok(GraphNode {
        path: row.get(0)?,
        ordinal: row.get(1)?,
        id: row.get(2)?,
    })
}

/// Performs bounded multi-hop graph traversal (`wikilink`, `supersedes`,
/// `previous`, `next`, plus optional on-demand entity co-mentions) strictly
/// within the active scope and temporal snapshot.
///
/// Returns `chunk_id -> 1-based graph rank`.
pub(super) fn expand(
    connection: &Connection,
    seeds: &[i64],
    eligibility: Eligibility<'_>,
    options: ExpansionOptions,
    context: Context<'_>,
) -> Result<HashMap<i64, usize>, SearchError> {
    if seeds.is_empty() || (options.hops == 0 && !options.entities) {
        return Ok(HashMap::new());
    }
    let effective_hops = options.hops.max(u8::from(options.entities)).min(2);
    let total_pages: i64 = connection.query_row("SELECT COUNT(*) FROM pages", (), |r| r.get(0))?;
    // Skip ubiquitous entities that appear in >25% of pages (with floor of 12 mentions).
    let max_entity_df = (total_pages / 4).max(12);

    let mut scores: HashMap<GraphNode, f64> = HashMap::new();
    let mut visited: BTreeSet<i64> = seeds.iter().copied().collect();
    let mut frontier: Vec<(i64, f64)> = seeds.iter().map(|&id| (id, 1.0)).collect();

    for hop in 0..effective_hops {
        let decay = if hop == 0 { 1.0 } else { DEFAULT_GRAPH_DECAY };
        let mut next_frontier: Vec<(GraphNode, f64)> = Vec::new();
        for (src, src_weight) in &frontier {
            context.check_interrupt()?;
            if visited.len() >= options.max_nodes {
                break;
            }
            let neighbors = fetch_eligible_neighbors(
                connection,
                *src,
                eligibility,
                options.entities,
                max_entity_df,
                options.fanout,
            )?;
            for (dst, edge_weight) in neighbors {
                if visited.len() >= options.max_nodes && !visited.contains(&dst.id) {
                    continue;
                }
                let contribution = src_weight * edge_weight * decay;
                if visited.insert(dst.id) {
                    next_frontier.push((dst.clone(), contribution));
                }
                *scores.entry(dst).or_default() += contribution;
            }
        }
        next_frontier.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
        next_frontier.truncate(options.seeds);
        frontier = next_frontier
            .into_iter()
            .map(|(node, weight)| (node.id, weight))
            .collect();
        if frontier.is_empty() {
            break;
        }
    }

    // Rank discovered non-seed (and reinforced) chunks deterministically.
    let mut ranked: Vec<_> = scores.into_iter().collect();
    ranked.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
    ranked.truncate(12);
    Ok(ranked
        .into_iter()
        .enumerate()
        .map(|(idx, (node, _))| (node.id, idx + 1))
        .collect())
}

/// Fetches up to `fanout` eligible neighbor chunks of `src_chunk` across
/// structural `edges` and (optionally) rare shared entity `mentions`.
fn fetch_eligible_neighbors(
    connection: &Connection,
    src_chunk: i64,
    eligibility: Eligibility<'_>,
    include_entities: bool,
    max_entity_df: i64,
    fanout: usize,
) -> Result<Vec<(GraphNode, f64)>, SearchError> {
    let mut acc: HashMap<GraphNode, f64> = HashMap::new();
    let fanout_i64 = i64::try_from(fanout).unwrap_or(i64::MAX);

    // 1. Count each neighbor once per seed before limiting the fanout.
    // Each adjacent pair has both a next edge and a previous edge.
    let mut edge_sql = String::from(
        "SELECT p.path, c.ordinal, c.id, MAX(e.weight) AS weight \
         FROM edges e \
         JOIN chunks c ON c.id = CASE WHEN e.src = ? THEN e.dst ELSE e.src END \
         JOIN pages p ON p.id = c.page_id \
         WHERE (e.src = ? OR e.dst = ?) AND c.id != ?",
    );
    let mut edge_params = vec![
        Value::Integer(src_chunk),
        Value::Integer(src_chunk),
        Value::Integer(src_chunk),
        Value::Integer(src_chunk),
    ];
    eligibility.append(&mut edge_sql, &mut edge_params);
    edge_sql.push_str(" GROUP BY c.id ORDER BY weight DESC, p.path, c.ordinal LIMIT ?");
    edge_params.push(Value::Integer(fanout_i64));

    {
        let mut stmt = connection.prepare(&edge_sql)?;
        let rows = stmt.query_map(params_from_iter(edge_params), |row| {
            Ok((graph_node(row)?, row.get::<_, f64>(3)?))
        })?;
        for item in rows {
            let (dst, weight) = item?;
            acc.insert(dst, weight);
        }
    }

    // 2. On-demand entity co-mention neighbors (inverted index; zero quadratic cliques).
    if include_entities {
        // Overlapping chunks can carry the same mention. Only a different
        // source line or page gives a second mention of the entity.
        let mut ent_sql = String::from(
            "SELECT p.path, c.ordinal, c.id, COUNT(DISTINCT m2.entity_id) AS shared \
             FROM mentions m1 \
             JOIN chunks src ON src.id = m1.chunk_id \
             JOIN mentions m2 ON m2.entity_id = m1.entity_id AND m2.chunk_id != m1.chunk_id \
             JOIN chunks c ON c.id = m2.chunk_id \
             JOIN pages p ON p.id = c.page_id \
             WHERE m1.chunk_id = ? \
               AND (src.page_id != c.page_id OR m1.line != m2.line) \
               AND (SELECT COUNT(DISTINCT c3.page_id) FROM mentions m3 JOIN chunks c3 ON c3.id = m3.chunk_id WHERE m3.entity_id = m1.entity_id) <= ?",
        );
        let mut ent_params = vec![Value::Integer(src_chunk), Value::Integer(max_entity_df)];
        eligibility.append(&mut ent_sql, &mut ent_params);
        ent_sql.push_str(" GROUP BY c.id ORDER BY shared DESC, p.path, c.ordinal LIMIT ?");
        ent_params.push(Value::Integer(fanout_i64));

        let mut stmt = connection.prepare(&ent_sql)?;
        let rows = stmt.query_map(params_from_iter(ent_params), |row| {
            Ok((graph_node(row)?, row.get::<_, i64>(3)?))
        })?;
        for item in rows {
            let (dst, shared) = item?;
            let shared_f = f64::from(u32::try_from(shared).unwrap_or(1));
            *acc.entry(dst).or_insert(0.0) += (0.5 * shared_f).min(1.5);
        }
    }

    let mut out: Vec<_> = acc.into_iter().collect();
    out.sort_by(|l, r| r.1.total_cmp(&l.1).then_with(|| l.0.cmp(&r.0)));
    out.truncate(fanout);
    Ok(out)
}

/// Selects up to `max_seeds` graph-expansion seed chunk IDs prioritizing one
/// top-ranked chunk per distinct page before taking a second chunk from any
/// page.
pub(super) fn select_seeds(
    connection: &Connection,
    candidates: &[i64],
    max_seeds: usize,
) -> Result<Vec<i64>, SearchError> {
    if candidates.is_empty() || max_seeds == 0 {
        return Ok(Vec::new());
    }
    let mut unique: Vec<i64> = Vec::with_capacity(candidates.len());
    let mut seen = BTreeSet::new();
    for &cid in candidates {
        if seen.insert(cid) {
            unique.push(cid);
        }
    }
    let mut chunk_to_page = HashMap::with_capacity(unique.len());
    for batch in unique.chunks(500) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!("SELECT id, page_id FROM chunks WHERE id IN ({placeholders})");
        let mut stmt = connection.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(batch), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (cid, pid) = row?;
            chunk_to_page.insert(cid, pid);
        }
    }

    let mut chosen = Vec::with_capacity(max_seeds.min(unique.len()));
    let mut seen_pages = BTreeSet::new();
    // Pass 1: one best chunk per distinct page.
    for &cid in &unique {
        if let Some(&pid) = chunk_to_page.get(&cid)
            && seen_pages.insert(pid)
        {
            chosen.push(cid);
            if chosen.len() >= max_seeds {
                return Ok(chosen);
            }
        }
    }
    // Pass 2: fill any remaining seed slots with next-best chunks.
    let chosen_set: BTreeSet<i64> = chosen.iter().copied().collect();
    for &cid in &unique {
        if !chosen_set.contains(&cid) {
            chosen.push(cid);
            if chosen.len() >= max_seeds {
                break;
            }
        }
    }
    Ok(chosen)
}
