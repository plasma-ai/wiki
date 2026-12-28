//! Selects dialogue in relevance order and returns it in reading order.

use std::collections::BTreeMap;

use wiki_pytext::text;

use crate::evidence::conversation::CONTEXT_CHARS;
use crate::evidence::conversation::ConversationOptions;
use crate::evidence::conversation::Excerpt;
use crate::evidence::conversation::Role;
use crate::evidence::conversation::Selection;
use crate::evidence::conversation::Turn;
use crate::evidence::conversation::excerpt;
use crate::evidence::conversation::outline;

/// Avoid starting an unrelated fragment when space is tight.
const MIN_PARTIAL_CHARS: usize = 256;

/// Nearby turns that help interpret the strongest match. A user can reject
/// a suggestion or answer a clarification without repeating the topic.
#[derive(Default)]
struct Exchange {
    question: Option<usize>,
    reply: Option<usize>,
    follow_up: Option<usize>,
}

impl Exchange {
    fn around(turns: &[Turn<'_>], first: usize, options: &ConversationOptions<'_>) -> Self {
        if !options.focused {
            return Self::default();
        }
        let turn = &turns[first];
        let asks = |turn: &Turn<'_>| text::rstrip(turn.text).ends_with('?');
        let question = first.checked_sub(1).filter(|&i| {
            let prior = &turns[i];
            turn.follows(prior)
                && match turn.role {
                    Role::Assistant => prior.role == Role::User,
                    Role::User => prior.role != Role::System && asks(prior) && !asks(turn),
                    Role::System => false,
                }
        });
        let next =
            |i: usize| (i + 1 < turns.len() && turns[i + 1].follows(&turns[i])).then_some(i + 1);
        let reply =
            next(first).filter(|&i| turn.role == Role::User && turns[i].role != Role::System);
        let last = reply.unwrap_or(first);
        let follow_up = next(last).filter(|&i| {
            options.outline_buckets == 0
                && turns[last].role == Role::Assistant
                && turns[i].role == Role::User
        });
        Self {
            question,
            reply,
            follow_up,
        }
    }

    /// When a reply needs clipping, leave room for the user's decision
    /// if the reply can still show its label and match.
    fn reply_limit(
        &self,
        turns: &[Turn<'_>],
        selected: &BTreeMap<usize, Excerpt>,
        reply: &Turn<'_>,
        available: usize,
    ) -> usize {
        if reply.char_count() > available
            && let Some(i) = self.follow_up
            && !selected.contains_key(&i)
            && let Some(room) = available.checked_sub(turns[i].char_count() + 1)
            && excerpt::body_budget(reply.speaker(), room) >= reply.anchor_chars().max(1)
        {
            return room;
        }
        available
    }
}

/// A user can give the prompt or the response to a matching assistant turn.
fn beside_match(turns: &[Turn<'_>], i: usize) -> bool {
    let assistant = |turn: &Turn<'_>| turn.role == Role::Assistant && turn.matched();
    (i > 0 && assistant(&turns[i - 1]) && turns[i].follows(&turns[i - 1]))
        || turns
            .get(i + 1)
            .is_some_and(|next| assistant(next) && next.follows(&turns[i]))
}

pub(super) fn select(
    turns: &[Turn<'_>],
    budget: usize,
    context_chars: usize,
    options: &ConversationOptions<'_>,
) -> Selection {
    let relevant =
        |i: usize| turns[i].matched() || (!options.focused && turns[i].score.total > 0.0);
    let mut order: Vec<_> = (0..turns.len())
        .filter(|&i| relevant(i) || (turns[i].role == Role::User && beside_match(turns, i)))
        .collect();
    order.sort_by(|&a, &b| {
        turns[a]
            .anchor
            .is_empty()
            .cmp(&turns[b].anchor.is_empty())
            .then_with(|| turns[b].score.total.total_cmp(&turns[a].score.total))
    });
    let Some(&first) = order.iter().find(|&&i| turns[i].matched()) else {
        return Selection::default();
    };
    if options.outline_buckets > 0
        && turns.iter().map(Turn::char_count).sum::<usize>() + turns.len() - 1 <= budget
    {
        return Selection {
            excerpts: turns
                .iter()
                .enumerate()
                .map(|(i, t)| (i, t.whole()))
                .collect(),
            optional_response: None,
        };
    }

    // Reserve space for what the user said before quoting the assistant.
    let turn = &turns[first];
    let exchange = Exchange::around(turns, first, options);
    let context = if options.focused {
        context_chars.max(CONTEXT_CHARS).min(budget)
    } else {
        budget
    };
    let users = order.iter().copied().filter(|&i| {
        i != first
            && turns[i].role == Role::User
            && (Some(i) != exchange.follow_up || turns[i].matched())
    });
    let cap = if options.focused && turn.role == Role::Assistant {
        let reserve = users
            .clone()
            .filter(|&i| !options.prefer_assistant || Some(i) == exchange.question)
            .map(|i| turns[i].char_count() + 1)
            .filter(|&cost| cost <= budget.saturating_sub(CONTEXT_CHARS))
            .sum::<usize>();
        context.saturating_sub(reserve).max(CONTEXT_CHARS)
    } else if turn.char_count() > budget {
        (budget / 2).max(MIN_PARTIAL_CHARS)
    } else {
        budget
    };
    let excerpt = excerpt::clip(turn, turn.excerpt_limit(budget, cap), options);
    let mut used = excerpt.text.chars().count();
    let mut selected = BTreeMap::from([(first, excerpt)]);
    // Leave at least half the page for the strongest exchange and other hits.
    let allowance = (budget / 2).min(budget - used);
    used += outline::add(turns, first, allowance, options, &mut selected);

    // Keep whole user statements, leaving room for the corresponding reply.
    let reserve = exchange
        .reply
        .filter(|i| !selected.contains_key(i))
        .map_or(0, |i| (turns[i].char_count() + 1).min(CONTEXT_CHARS));
    for i in exchange.question.into_iter().chain(users) {
        let available = if Some(i) == exchange.question {
            budget - used
        } else {
            (budget - used).saturating_sub(reserve)
        };
        if !selected.contains_key(&i) && turns[i].char_count() < available {
            used += turns[i].char_count() + 1;
            selected.insert(i, turns[i].whole());
        }
    }

    // Keep the reply's reservation even if user statements used all the
    // space that relevance would normally allow for supporting dialogue.
    let context = context.max(used + reserve).min(budget);
    if let Some(i) = exchange.reply
        && !selected.contains_key(&i)
        && used + 1 < context
    {
        let reply = &turns[i];
        let cap = exchange.reply_limit(turns, &selected, reply, context - used - 1);
        if reply.char_count() <= cap || excerpt::body_budget(reply.speaker(), cap) > 0 {
            let excerpt = excerpt::clip(reply, cap, options);
            used += excerpt.text.chars().count() + 1;
            selected.insert(i, excerpt);
        }
    }

    if let Some(i) = exchange.follow_up
        && selected.contains_key(&(i - 1))
        && !selected.contains_key(&i)
        && turns[i].char_count() < budget - used
    {
        used += turns[i].char_count() + 1;
        selected.insert(i, turns[i].whole());
    }
    let matches = order
        .into_iter()
        .filter(|&i| relevant(i) && Some(i) != exchange.follow_up);
    add_context(
        turns,
        matches,
        context.saturating_sub(used),
        options,
        &mut selected,
    );

    // Removing a response between two selected turns would split the citation.
    let optional_response = exchange.follow_up.filter(|&i| {
        let connected = selected.contains_key(&(i + 1)) && turns[i + 1].follows(&turns[i]);
        !connected && !turns[i].matched() && selected.contains_key(&i)
    });
    Selection {
        excerpts: selected,
        optional_response,
    }
}

/// Include remaining matches, starting at most one partial excerpt.
fn add_context(
    turns: &[Turn<'_>],
    matches: impl Iterator<Item = usize>,
    mut remaining: usize,
    options: &ConversationOptions<'_>,
    selected: &mut BTreeMap<usize, Excerpt>,
) {
    let mut clipped = false;
    for i in matches {
        if remaining <= 1 {
            break;
        }
        if selected.contains_key(&i) {
            continue;
        }
        let turn = &turns[i];
        let available = remaining - 1;
        let cap = if options.focused && !options.prefer_assistant && turn.role == Role::Assistant {
            turn.excerpt_limit(available, CONTEXT_CHARS)
        } else {
            available
        };
        if turn.char_count() > cap {
            if clipped
                || available < MIN_PARTIAL_CHARS
                || excerpt::body_budget(turn.speaker(), cap) == 0
            {
                continue;
            }
            clipped = true;
        }
        let excerpt = excerpt::clip(turn, cap, options);
        remaining -= excerpt.text.chars().count() + 1;
        selected.insert(i, excerpt);
    }
}
