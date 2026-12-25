//! Allocates dialogue characters by relevance, returning turns in source order.

use std::collections::BTreeMap;

use wiki_pytext::text;

use crate::evidence::conversation::CONTEXT_CHARS;
use crate::evidence::conversation::ConversationOptions;
use crate::evidence::conversation::Excerpt;
use crate::evidence::conversation::Role;
use crate::evidence::conversation::Turn;
use crate::evidence::conversation::excerpt;
use crate::evidence::conversation::outline;

/// Soft caps for competing turns. A complete indexed word can exceed
/// a turn's share, but never the remaining character budget.
const REPLY_PERCENT: usize = 30;
const FIRST_TURN_PERCENT: usize = 65;
const USER_PERCENT: usize = 70;
const USER_PERCENT_FOR_ASSISTANT_RECALL: usize = 55;
const MIN_PARTIAL_CHARS: usize = 256;

/// Outlines take a share of the original page budget, including any prose.
const OUTLINE_PERCENT: usize = 45;

/// Reserves the strongest match, then samples the outline, includes whole
/// user statements and fills in their replies.
pub(super) fn select(
    turns: &[Turn<'_>],
    budget: usize,
    page_budget: usize,
    options: &ConversationOptions<'_>,
    may_add_prose: bool,
) -> BTreeMap<usize, Excerpt> {
    // Prioritize indexed matches and break score ties by source order.
    let mut order: Vec<_> = (0..turns.len()).collect();
    order.sort_by(|&a, &b| {
        turns[a]
            .anchor
            .is_empty()
            .cmp(&turns[b].anchor.is_empty())
            .then_with(|| turns[b].score.total.total_cmp(&turns[a].score.total))
    });
    let Some(&first) = order
        .iter()
        .find(|&&i| !turns[i].anchor.is_empty() || turns[i].score.direct)
    else {
        return BTreeMap::new();
    };
    if options.outline_buckets > 0 && turns_fit(turns.iter(), budget) {
        return turns
            .iter()
            .enumerate()
            .map(|(i, turn)| (i, turn.whole()))
            .collect();
    }

    let reply_limit = reply_limit(turns, budget, options);
    let turn = &turns[first];
    let len = turn.text.chars().count();
    let cap = if turn.role == Role::Assistant && len > reply_limit {
        reply_limit
    } else if len <= budget {
        budget
    } else {
        share(budget, FIRST_TURN_PERCENT).max(MIN_PARTIAL_CHARS)
    };
    let excerpt = excerpt::clip(turn, turn.excerpt_limit(budget, cap), options);
    let mut used = excerpt.text.chars().count();
    let mut selected = BTreeMap::from([(first, excerpt)]);
    let allowance = share(page_budget, OUTLINE_PERCENT).min(budget - used);
    used += outline::add(turns, first, allowance, options, &mut selected);

    // User statements can fill an outline. Otherwise leave space for replies.
    let user_budget = if options.prefer_assistant {
        share(budget, USER_PERCENT_FOR_ASSISTANT_RECALL)
    } else if selected.len() > 1 {
        budget
    } else {
        share(budget, USER_PERCENT)
    };
    for i in order {
        let turn = &turns[i];
        if turn.score.total <= 0.0 || turn.role != Role::User || selected.contains_key(&i) {
            continue;
        }
        let cost = turn.text.chars().count() + 1;
        if used + cost <= user_budget {
            selected.insert(i, turn.whole());
            used += cost;
        }
    }

    let remaining = add_context(turns, budget - used, reply_limit, options, &mut selected);
    // Another matching section has priority over extra context for this exchange.
    if options.focused
        && !may_add_prose
        && options.outline_buckets == 0
        && !turn.anchor.is_empty()
        && remaining > 0
    {
        complete_exchange(turns, first, remaining.min(CONTEXT_CHARS), &mut selected);
    }
    selected
}

fn share(chars: usize, percent: usize) -> usize {
    chars.saturating_mul(percent) / 100
}

/// Charges one separator per turn except the first.
fn turns_fit<'a>(turns: impl Iterator<Item = &'a Turn<'a>>, budget: usize) -> bool {
    let mut remaining = budget + 1;
    for turn in turns {
        let cost = turn.text.chars().count() + 1;
        if cost > remaining {
            return false;
        }
        remaining -= cost;
    }
    true
}

/// Keeps replies whole when relevant exchanges fit or the query asks
/// for a recommendation. Otherwise leave room for statements and events.
fn reply_limit(turns: &[Turn<'_>], budget: usize, options: &ConversationOptions<'_>) -> usize {
    let relevant = turns
        .iter()
        .filter(|turn| turn.score.direct || turn.score.total > 0.0);
    if !options.focused
        || options.prefer_assistant
        || (options.outline_buckets == 0 && turns_fit(relevant, budget))
    {
        usize::MAX
    } else {
        share(budget, REPLY_PERCENT).max(CONTEXT_CHARS)
    }
}

/// Completes exchanges before clipping another oversized turn. In focused
/// mode, sharing a chunk alone cannot start a new exchange.
fn add_context(
    turns: &[Turn<'_>],
    mut remaining: usize,
    reply_limit: usize,
    options: &ConversationOptions<'_>,
    selected: &mut BTreeMap<usize, Excerpt>,
) -> usize {
    const ADJACENT_BONUS: f64 = 1.5;

    let adjacent = |i: usize, selected: &BTreeMap<usize, Excerpt>| {
        (i > 0 && selected.contains_key(&(i - 1)) && turns[i].follows(&turns[i - 1]))
            || (selected.contains_key(&(i + 1)) && turns[i + 1].follows(&turns[i]))
    };
    let paired_score = |i: usize, selected: &BTreeMap<usize, Excerpt>| {
        turns[i].score.total
            + if adjacent(i, selected) {
                ADJACENT_BONUS
            } else {
                0.0
            }
    };
    let relevant = |i: usize, selected: &BTreeMap<usize, Excerpt>| {
        !options.focused
            || options.prefer_assistant
            || turns[i].score.direct
            || !turns[i].anchor.is_empty()
            || adjacent(i, selected)
    };
    let mut order: Vec<_> = (0..turns.len())
        .filter(|i| !selected.contains_key(i))
        .collect();
    order.sort_by(|&a, &b| paired_score(b, selected).total_cmp(&paired_score(a, selected)));
    for &i in &order {
        let turn = &turns[i];
        if turn.score.total <= 0.0 || !relevant(i, selected) {
            continue;
        }
        let len = turn.text.chars().count();
        if len < remaining && (turn.role != Role::Assistant || len <= reply_limit) {
            remaining -= len + 1;
            selected.insert(i, turn.whole());
        }
    }

    // Recompute adjacency after adding whole turns. Give any spare space
    // to the strongest remaining turn, breaking ties by source order.
    if remaining <= 1 {
        return remaining;
    }
    let Some(i) = order
        .into_iter()
        .filter(|&i| !selected.contains_key(&i) && relevant(i, selected))
        .max_by(|&a, &b| {
            paired_score(a, selected)
                .total_cmp(&paired_score(b, selected))
                .then(b.cmp(&a))
        })
        .filter(|&i| paired_score(i, selected) > 0.0)
    else {
        return remaining;
    };
    let turn = &turns[i];
    let cap = if turn.role == Role::Assistant {
        turn.excerpt_limit(remaining - 1, reply_limit)
    } else {
        remaining - 1
    };
    // A short reply can complete a question if its text fits after the label.
    let reply = options.focused
        && turn.role == Role::Assistant
        && i > 0
        && turns[i - 1].role == Role::User
        && turn.follows(&turns[i - 1])
        && selected.contains_key(&(i - 1));
    if remaining > MIN_PARTIAL_CHARS || (reply && excerpt::body_budget(turn.speaker(), cap) > 0) {
        let excerpt = excerpt::clip(turn, cap, options);
        remaining -= excerpt.text.chars().count() + 1;
        selected.insert(i, excerpt);
    }
    remaining
}

/// Finishes the strongest exchange without displacing any selected sentences.
fn complete_exchange(
    turns: &[Turn<'_>],
    first: usize,
    mut remaining: usize,
    selected: &mut BTreeMap<usize, Excerpt>,
) {
    // The indexed match can be the question or the reply.
    let i = first + usize::from(turns[first].role == Role::User);
    let Some(excerpt) = selected.get_mut(&i) else {
        return;
    };
    let reply = &turns[i];
    if reply.role != Role::Assistant || (i != first && !reply.follows(&turns[first])) {
        return;
    }
    if !excerpt.windows.is_empty() {
        remaining += excerpt.text.chars().count();
        let cost = reply.text.chars().count();
        if cost > remaining {
            return;
        }
        *excerpt = reply.whole();
        remaining -= cost;
    }

    // The user can answer a clarification without repeating the topic.
    if text::rstrip(reply.text).ends_with('?')
        && let Some(answer) = turns.get(i + 1)
        && answer.role == Role::User
        && answer.follows(reply)
        && answer.text.chars().count() < remaining
    {
        selected.entry(i + 1).or_insert_with(|| answer.whole());
    }
}
