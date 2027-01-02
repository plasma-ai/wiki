//! Selects dialogue in relevance order and returns it in reading order.

use wiki_pytext::text;

use crate::evidence::conversation::CONTEXT_CHARS;
use crate::evidence::conversation::ConversationOptions;
use crate::evidence::conversation::Role;
use crate::evidence::conversation::Selection;
use crate::evidence::conversation::Turn;
use crate::evidence::conversation::excerpt;
use crate::evidence::conversation::outline;

/// Avoid starting an unrelated fragment when space is tight.
const MIN_PARTIAL_CHARS: usize = 256;

fn asks(turn: &Turn<'_>) -> bool {
    text::rstrip(turn.text).ends_with('?')
}

/// A new question belongs to the next exchange.
fn follows_reply(turn: &Turn<'_>, reply: &Turn<'_>) -> bool {
    reply.role == Role::Assistant && turn.role == Role::User && turn.follows(reply) && !asks(turn)
}

/// Named participants can both have the user role. A new question starts
/// its own exchange, even if the previous speaker asked a question too.
fn reply_to(turns: &[Turn<'_>], i: usize) -> Option<usize> {
    let prompt = &turns[i];
    let next = turns.get(i + 1)?;
    let responds = match next.role {
        Role::Assistant => prompt.role == Role::User,
        Role::User => prompt.role != Role::System && asks(prompt) && !asks(next),
        Role::System => false,
    };
    (responds && next.follows(prompt)).then_some(i + 1)
}

/// The strongest hit may be the prompt or the reply. A user's answer to
/// a clarification can finish the exchange without repeating the topic.
struct Exchange {
    first: usize,
    partner: Option<usize>,
    reply: Option<usize>,
    follow_up: Option<usize>,
}

impl Exchange {
    fn around(turns: &[Turn<'_>], first: usize, options: &ConversationOptions<'_>) -> Self {
        let prompt = first
            .checked_sub(1)
            .filter(|&i| reply_to(turns, i).is_some());
        let reply = match turns[first].role {
            Role::Assistant => Some(first),
            Role::User if prompt.is_none() => reply_to(turns, first),
            _ => None,
        };
        let partner = prompt.or(reply.filter(|&i| i != first));
        let follow_up = reply.and_then(|i| {
            let next = turns.get(i + 1)?;
            (options.focused && options.outline_buckets == 0 && follows_reply(next, &turns[i]))
                .then_some(i + 1)
        });
        Self {
            first,
            partner,
            reply,
            follow_up,
        }
    }

    /// Keep the user's decision when shortening a prompt or reply. The
    /// selected turn still needs its speaker and the complete indexed word.
    fn leave_room(&self, turns: &[Turn<'_>], i: usize, available: usize, limit: usize) -> usize {
        let Some(j) = self.follow_up else {
            return limit;
        };
        let turn = &turns[i];
        if (i != self.first && Some(i) != self.reply) || turn.char_count() <= limit {
            return limit;
        }
        let spare = excerpt::body_budget(turn.speaker(), available)
            .saturating_sub(turn.anchor_chars().max(1));
        let mut cost = turns[j].char_count() + 1;
        if cost > spare {
            // Two long matches can share the space. Unmatched context
            // is useful only when it fits as a whole statement.
            if !turns[j].matched() {
                return limit;
            }
            cost = spare.min(available / 2);
        }
        if i == self.first
            && let Some(k) = self.partner
        {
            let pair = cost + turns[k].char_count() + 1;
            if pair <= spare {
                cost = pair;
            }
        }
        limit.min(available - cost)
    }
}

/// Look for the user's own account on either side of a matching assistant.
fn beside_match(turns: &[Turn<'_>], i: usize) -> bool {
    (i > 0 && turns[i - 1].matched() && follows_reply(&turns[i], &turns[i - 1]))
        || turns.get(i + 1).is_some_and(|next| {
            next.role == Role::Assistant && next.matched() && next.follows(&turns[i])
        })
}

/// Indexed matches come first. Score ties keep source order.
fn ranked(turns: &[Turn<'_>], focused: bool) -> Vec<usize> {
    let mut order: Vec<_> = (0..turns.len())
        .filter(|&i| {
            let turn = &turns[i];
            turn.matched()
                || (!focused && turn.score.total > 0.0)
                || (turn.role == Role::User && beside_match(turns, i))
        })
        .collect();
    order.sort_by(|&a, &b| {
        turns[a]
            .anchor
            .is_empty()
            .cmp(&turns[b].anchor.is_empty())
            .then_with(|| turns[b].score.total.total_cmp(&turns[a].score.total))
    });
    order
}

pub(super) fn select(
    turns: &[Turn<'_>],
    budget: usize,
    context_chars: usize,
    options: &ConversationOptions<'_>,
) -> Selection {
    let order = ranked(turns, options.focused);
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
            ..Selection::default()
        };
    }

    let exchange = Exchange::around(turns, first, options);
    let primary = [Some(first), exchange.partner, exchange.follow_up];
    let users = order
        .iter()
        .copied()
        .filter(|&i| options.focused && turns[i].role == Role::User && !primary.contains(&Some(i)));
    let context = if options.focused {
        context_chars.max(CONTEXT_CHARS).min(budget)
    } else {
        budget
    };

    // Each outline sample pays for its own separator. Keep space for the hit.
    let mut selection = Selection::default();
    let selected = &mut selection.excerpts;
    let allowance = (budget / 2).min(budget.saturating_sub(turns[first].anchor_chars()));
    let mut used = outline::add(turns, first, allowance, options, selected);

    // Complete the exchange, then add user statements before other matches.
    let sequence = primary
        .into_iter()
        .flatten()
        .chain(users.clone())
        .chain(order.iter().copied());
    for i in sequence {
        if used >= budget {
            break;
        }
        if selected.contains_key(&i) {
            continue;
        }
        let turn = &turns[i];
        // An answer without its clarification can reverse the meaning.
        if Some(i) == exchange.follow_up && !turn.matched() && !selected.contains_key(&(i - 1)) {
            continue;
        }
        let charged = used + usize::from(i != first);
        let support = context.saturating_sub(charged);
        let available = if primary.contains(&Some(i)) || turn.role == Role::User {
            budget.saturating_sub(charged)
        } else {
            support
        };
        if available == 0 {
            continue;
        }
        let limit = if Some(i) == exchange.reply && options.focused {
            // A long reply should leave room for the user's own statements.
            let reserve = exchange
                .partner
                .into_iter()
                .chain(users.clone().filter(|_| !options.prefer_assistant))
                .filter(|&j| j != i && !selected.contains_key(&j))
                .map(|j| turns[j].char_count() + 1)
                .filter(|&cost| cost <= available.saturating_sub(CONTEXT_CHARS))
                .sum::<usize>();
            let limit = support
                .saturating_sub(reserve)
                .max(CONTEXT_CHARS)
                .min(available);
            if limit < support {
                selection.reply_limit = Some((i, support));
            }
            limit
        } else if i == first && turn.char_count() > available {
            (available / 2).max(MIN_PARTIAL_CHARS).min(available)
        } else if options.focused && turn.role == Role::Assistant && !options.prefer_assistant {
            CONTEXT_CHARS
        } else {
            available
        };
        let limit = exchange.leave_room(turns, i, available, limit);
        let limit = turn.excerpt_limit(available, limit);
        if i != first && turn.char_count() > limit {
            let can_clip = Some(i) == exchange.reply
                || (turn.matched()
                    && (Some(i) == exchange.follow_up || limit >= MIN_PARTIAL_CHARS));
            if !can_clip || excerpt::body_budget(turn.speaker(), limit) == 0 {
                continue;
            }
        }
        let excerpt = excerpt::clip(turn, limit, options);
        used = charged + excerpt.text.chars().count();
        selected.insert(i, excerpt);
    }

    // Secondary questions can have short answers with no search terms.
    for i in order {
        if used >= context {
            break;
        }
        if turns[i].matched()
            && selected.contains_key(&i)
            && let Some(j) = reply_to(turns, i)
            && !selected.contains_key(&j)
            && turns[j].char_count() <= CONTEXT_CHARS.min(context - used - 1)
        {
            used += turns[j].char_count() + 1;
            selected.insert(j, turns[j].whole());
        }
    }
    // Dropping a response between two selected turns would split the citation.
    selection.optional_response = exchange.follow_up.filter(|&i| {
        let connected = selected.contains_key(&(i + 1)) && turns[i + 1].follows(&turns[i]);
        !connected && !turns[i].matched() && selected.contains_key(&i)
    });
    selection
}
