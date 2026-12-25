//! Expand search hits through links and shared entities.

use std::collections::BTreeSet;
use std::collections::HashMap;

use rusqlite::Connection;
use rusqlite::Statement;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

use super::CHUNK_ID_BATCH;
use super::MAX_HOPS;
use super::PassageQuery;
use super::lookup::Matches;
use crate::context::Context;
use crate::search::SearchError;

/// Only the strongest graph matches contribute to the final ranking.
const MAX_GRAPH_HITS: usize = 12;
const SECOND_HOP_DECAY: f64 = 0.5;

/// Returns chunk IDs in graph rank order, including seeds reached by another path.
///
/// Neighbors must pass the same filters as direct matches. Enabling shared
/// entities implies at least one hop.
pub(super) fn expand(
    search: &PassageQuery<'_>,
    hits: &Matches,
    context: Context<'_>,
) -> Result<Vec<i64>, SearchError> {
    let options = search.options.expansion;
    let hops = options.hops.clamp(u8::from(options.entities), MAX_HOPS);
    let seed_count = options.seeds.min(options.max_nodes);
    if hops == 0 || seed_count == 0 {
        return Ok(Vec::new());
    }
    let seeds = select_seeds(search.connection, hits, seed_count)?;
    if seeds.is_empty() {
        return Ok(Vec::new());
    }

    let mut graph = Graph::prepare(search)?;
    let mut scores = HashMap::new();
    let mut visited: BTreeSet<_> = seeds.iter().copied().collect();
    let mut frontier: Vec<_> = seeds.into_iter().map(|id| (id, 1.0)).collect();
    for hop in 0..hops {
        let decay = if hop == 0 { 1.0 } else { SECOND_HOP_DECAY };
        let mut next = Vec::new();
        for (source, weight) in frontier {
            context.check_interrupt()?;
            if visited.len() >= options.max_nodes {
                break;
            }
            for (node, edge) in graph.neighbors(source)? {
                // Once the budget fills, the remaining edges from this source
                // can still reinforce a node already in the graph.
                if visited.len() >= options.max_nodes && !visited.contains(&node.id) {
                    continue;
                }
                let contribution = weight * edge * decay;
                // Only the first path continues to the next hop. All paths score.
                if visited.insert(node.id) && hop + 1 < hops {
                    next.push((node.clone(), contribution));
                }
                *scores.entry(node).or_default() += contribution;
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = strongest(next, options.seeds)
            .into_iter()
            .map(|(node, weight)| (node.id, weight))
            .collect();
    }
    Ok(strongest(scores.into_iter().collect(), MAX_GRAPH_HITS)
        .into_iter()
        .map(|(node, _)| node.id)
        .collect())
}

/// Alternates channels and takes the best hit per page before filling spare slots.
fn select_seeds(
    connection: &Connection,
    hits: &Matches,
    limit: usize,
) -> Result<Vec<i64>, SearchError> {
    let ranks = hits.lexical.len().max(hits.stemmed.len());
    let mut candidates = Vec::with_capacity(ranks);
    let mut seen = BTreeSet::new();
    for rank in 0..ranks {
        for channel in [&hits.lexical, &hits.stemmed] {
            if let Some(&(id, _)) = channel.get(rank)
                && seen.insert(id)
            {
                candidates.push(id);
            }
        }
    }

    let mut pages = HashMap::with_capacity(candidates.len());
    for batch in candidates.chunks(CHUNK_ID_BATCH) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!("SELECT id, page_id FROM chunks WHERE id IN ({placeholders})");
        let mut stmt = connection.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(batch), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (id, page) = row?;
            pages.insert(id, page);
        }
    }

    let mut seeds = Vec::with_capacity(limit.min(candidates.len()));
    let mut seen_pages = BTreeSet::new();
    let mut extra = Vec::new();
    for id in candidates {
        if let Some(&page) = pages.get(&id)
            && seen_pages.insert(page)
        {
            seeds.push(id);
            if seeds.len() == limit {
                return Ok(seeds);
            }
        } else if extra.len() < limit {
            extra.push(id);
        }
    }
    seeds.extend(extra.into_iter().take(limit - seeds.len()));
    Ok(seeds)
}

/// Source position breaks weight ties because row IDs can change on refresh.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Node {
    path: String,
    ordinal: i64,
    id: i64,
}

fn node(row: &rusqlite::Row<'_>) -> rusqlite::Result<Node> {
    Ok(Node {
        path: row.get(0)?,
        ordinal: row.get(1)?,
        id: row.get(2)?,
    })
}

fn strongest(mut nodes: Vec<(Node, f64)>, limit: usize) -> Vec<(Node, f64)> {
    nodes.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    nodes.truncate(limit);
    nodes
}

/// Both neighbor queries share the search filters and vary only by source chunk.
struct Graph<'a> {
    edges: Statement<'a>,
    mentions: Option<Statement<'a>>,
    params: Vec<Value>,
    fanout: usize,
}

impl<'a> Graph<'a> {
    fn prepare(search: &PassageQuery<'a>) -> Result<Self, SearchError> {
        let options = search.options.expansion;
        let mut filters = String::new();
        let mut params = Vec::new();
        search.eligibility.append(&mut filters, &mut params);
        params.push(Value::Integer(
            i64::try_from(options.fanout).unwrap_or(i64::MAX),
        ));

        // Each adjacent pair has both a next edge and a previous edge.
        // Count the neighbor once before limiting the fanout.
        let edges = search.connection.prepare(&format!(
            "SELECT p.path, c.ordinal, c.id, MAX(e.weight) AS weight
             FROM edges e
             JOIN chunks c ON c.id = CASE WHEN e.src = ?1 THEN e.dst ELSE e.src END
             JOIN pages p ON p.id = c.page_id
             WHERE (e.src = ?1 OR e.dst = ?1) AND c.id != ?1{filters}
             GROUP BY c.id ORDER BY weight DESC, p.path, c.ordinal LIMIT ?"
        ))?;
        let mentions = if options.entities {
            // Skip entities on more than a quarter of the wiki's pages,
            // with a floor for small wikis. Overlapping chunks can share a
            // mention, so require a different page or source line.
            const PAGE_DIVISOR: usize = 4;
            const MIN_PAGE_LIMIT: usize = 12;
            Some(search.connection.prepare(&format!(
                "SELECT p.path, c.ordinal, c.id, COUNT(DISTINCT m2.entity_id) AS shared
                 FROM mentions m1
                 JOIN chunks src ON src.id = m1.chunk_id
                 JOIN mentions m2 ON m2.entity_id = m1.entity_id AND m2.chunk_id != m1.chunk_id
                 JOIN chunks c ON c.id = m2.chunk_id
                 JOIN pages p ON p.id = c.page_id
                 WHERE m1.chunk_id = ?1
                   AND (src.page_id != c.page_id OR m1.line != m2.line)
                   AND (SELECT COUNT(DISTINCT c3.page_id) FROM mentions m3
                        JOIN chunks c3 ON c3.id = m3.chunk_id
                        WHERE m3.entity_id = m1.entity_id)
                       <= MAX({MIN_PAGE_LIMIT}, (SELECT COUNT(*) FROM pages) / {PAGE_DIVISOR}){filters}
                 GROUP BY c.id ORDER BY shared DESC, p.path, c.ordinal LIMIT ?"
            ))?)
        } else {
            None
        };
        Ok(Self {
            edges,
            mentions,
            params,
            fanout: options.fanout,
        })
    }

    /// Combines link weights with a bounded bonus for distinct shared entities.
    fn neighbors(&mut self, source: i64) -> Result<Vec<(Node, f64)>, SearchError> {
        const WEIGHT_PER_ENTITY: f64 = 0.5;
        const MAX_ENTITY_WEIGHT: f64 = 1.5;

        let source = Value::Integer(source);
        let bindings = || params_from_iter(std::iter::once(&source).chain(&self.params));
        let mut weights: HashMap<Node, f64> = self
            .edges
            .query_map(bindings(), |row| Ok((node(row)?, row.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;

        // Find shared mentions on demand so the index need not store every pair.
        if let Some(mentions) = &mut self.mentions {
            let rows =
                mentions.query_map(bindings(), |row| Ok((node(row)?, row.get::<_, i64>(3)?)))?;
            for row in rows {
                let (node, shared) = row?;
                let shared = f64::from(u32::try_from(shared).unwrap_or(1));
                *weights.entry(node).or_default() +=
                    (WEIGHT_PER_ENTITY * shared).min(MAX_ENTITY_WEIGHT);
            }
        }
        Ok(strongest(weights.into_iter().collect(), self.fanout))
    }
}
