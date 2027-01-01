//! Selects dialogue in relevance order and returns it in reading order.

use wiki_pytext::text;

use crate::evidence::ConversationTerm;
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

/// Marks query terms that actually survive in `excerpt`, returning true if
/// any previously uncovered term is now represented.
fn mark_excerpt_terms(
    turn: &Turn<'_>,
    excerpt: &Excerpt,
    options: &ConversationOptions<'_>,
    covered: &mut [bool],
) -> bool {
    let mut gained = false;
    for &idx in &turn.score.terms {
        if covered[idx] {
            continue;
        }
        let present = excerpt.windows.is_empty()
            || excerpt.windows.iter().any(|w| {
                options.weighted_terms[idx]
                    .0
                    .find_in(turn, w.clone())
                    .is_some()
            });
        if present {
            covered[idx] = true;
            gained = true;
        }
    }
    gained
}

/// Sums the weights of query terms in `turn` not yet represented in `covered`.
fn uncovered_weight(turn: &Turn<'_>, covered: &[bool], terms: &[(ConversationTerm, f64)]) -> f64 {
    turn.score
        .terms
        .iter()
        .filter(|&&idx| !covered[idx])
        .filter_map(|&idx| terms.get(idx).map(|(_, weight)| *weight))
        .sum()
}

/// Checks that widening an excerpt keeps every previously quoted source range.
fn keeps_windows(current: &Excerpt, wider: &Excerpt) -> bool {
    wider.windows.is_empty()
        || current.windows.iter().all(|old| {
            wider
                .windows
                .iter()
                .any(|new| new.start <= old.start && old.end <= new.end)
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

struct SelectContext<'a> {
    turns: &'a [Turn<'a>],
    exchange: Exchange,
    primary: [Option<usize>; 3],
    users: Vec<usize>,
    budget: usize,
    context: usize,
    options: &'a ConversationOptions<'a>,
}

impl<'a> SelectContext<'a> {
    /// Attempts to fit `i` into `selection` under the active page and context limits.
    /// When `coverage_covered` is `Some`, caps the initial excerpt at `CONTEXT_CHARS`
    /// and prioritizes uncovered query terms.
    fn build_excerpt(
        &self,
        i: usize,
        used: usize,
        selection: &mut Selection,
        coverage_covered: Option<&[bool]>,
    ) -> Option<(usize, Excerpt)> {
        let selected = &selection.excerpts;
        if selected.contains_key(&i) {
            return None;
        }
        let turn = &self.turns[i];
        // An answer without its clarification can reverse the meaning.
        if Some(i) == self.exchange.follow_up && !turn.matched() && !selected.contains_key(&(i - 1))
        {
            return None;
        }
        let charged = used + usize::from(i != self.exchange.first);
        let support = self.context.saturating_sub(charged);
        let available = if self.primary.contains(&Some(i)) || turn.role == Role::User {
            self.budget.saturating_sub(charged)
        } else {
            support
        };
        if available == 0 {
            return None;
        }
        let limit = if Some(i) == self.exchange.reply && self.options.focused {
            // A long reply should leave room for the user's own statements.
            let reserve = self
                .exchange
                .partner
                .into_iter()
                .chain(
                    self.users
                        .iter()
                        .copied()
                        .filter(|_| !self.options.prefer_assistant),
                )
                .filter(|&j| j != i && !selected.contains_key(&j))
                .map(|j| self.turns[j].char_count() + 1)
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
        } else if i == self.exchange.first && turn.char_count() > available {
            (available / 2).max(MIN_PARTIAL_CHARS).min(available)
        } else if coverage_covered.is_some() {
            // Keep reserved coverage turns compact so they do not crowd out
            // stronger matches; spare budget expands them below.
            CONTEXT_CHARS.min(available)
        } else if self.options.focused
            && turn.role == Role::Assistant
            && !self.options.prefer_assistant
        {
            CONTEXT_CHARS
        } else {
            available
        };
        let limit = self.exchange.leave_room(self.turns, i, available, limit);
        let limit = turn.excerpt_limit(available, limit);
        if i != self.exchange.first && turn.char_count() > limit {
            let can_clip = Some(i) == self.exchange.reply
                || (turn.matched()
                    && (Some(i) == self.exchange.follow_up || limit >= MIN_PARTIAL_CHARS));
            if !can_clip || excerpt::body_budget(turn.speaker(), limit) == 0 {
                return None;
            }
        }
        let excerpt = excerpt::clip_preferring(turn, limit, self.options, coverage_covered);
        Some((charged, excerpt))
    }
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
        let mut selection = Selection {
            excerpts: turns
                .iter()
                .enumerate()
                .map(|(i, t)| (i, t.whole()))
                .collect(),
            ..Selection::default()
        };
        if options.capture_trace {
            selection.trace.outline = (0..turns.len()).collect();
        }
        return selection;
    }

    let exchange = Exchange::around(turns, first, options);
    let primary = [Some(first), exchange.partner, exchange.follow_up];
    let users: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&i| options.focused && turns[i].role == Role::User && !primary.contains(&Some(i)))
        .collect();
    let context = if options.focused {
        context_chars.max(CONTEXT_CHARS).min(budget)
    } else {
        budget
    };
    let ctx = SelectContext {
        turns,
        exchange,
        primary,
        users,
        budget,
        context,
        options,
    };

    // Each outline sample pays for its own separator. Keep space for the hit.
    let mut selection = Selection::default();
    let allowance = (budget / 2).min(budget.saturating_sub(turns[first].anchor_chars()));
    let mut used = outline::add(turns, first, allowance, options, &mut selection.excerpts);
    if options.capture_trace {
        selection
            .trace
            .outline
            .extend(selection.excerpts.keys().copied());
    }

    // Place the primary exchange first so coverage reflects actually kept text.
    for i in ctx.primary.into_iter().flatten() {
        if let Some((charged, excerpt)) = ctx.build_excerpt(i, used, &mut selection, None) {
            used = charged + excerpt.text.chars().count();
            selection.excerpts.insert(i, excerpt);
            if options.capture_trace {
                selection.trace.primary.push(i);
            }
        }
    }

    // Reserve concise excerpts for turns that introduce uncovered query terms
    // before filling the remaining budget with redundant hits.
    let mut coverage_selected: Vec<(usize, Vec<bool>)> = Vec::new();
    if options.focused && !options.weighted_terms.is_empty() && used + 1 < budget {
        let mut covered = vec![false; options.weighted_terms.len()];
        for (&idx, excerpt) in &selection.excerpts {
            mark_excerpt_terms(&turns[idx], excerpt, options, &mut covered);
        }
        let mut candidates: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&i| {
                !selection.excerpts.contains_key(&i)
                    && (turns[i].role == Role::User || used + 1 < context)
                    && turns[i].score.terms.iter().any(|&t| !covered[t])
            })
            .collect();
        let preferred_role = if options.prefer_assistant {
            Role::Assistant
        } else {
            Role::User
        };
        let mut ranked_candidates: Vec<(usize, usize, bool, f64, f64)> = Vec::new();
        let mut rejected = vec![false; turns.len()];
        let mut dirty = true;
        while used + 1 < budget {
            if dirty {
                ranked_candidates.clear();
                for (pos, &i) in candidates.iter().enumerate() {
                    if rejected[i] || (turns[i].role != Role::User && used + 1 >= context) {
                        continue;
                    }
                    let gain = uncovered_weight(&turns[i], &covered, options.weighted_terms);
                    if gain > 0.0 {
                        ranked_candidates.push((
                            pos,
                            i,
                            turns[i].role == preferred_role,
                            gain,
                            turns[i].score.total,
                        ));
                    }
                }
                // Sort ascending so `pop()` yields the highest-priority candidate
                // and breaks ties by earlier `pos` in `candidates` (rank order).
                ranked_candidates.sort_by(|a, b| {
                    a.2.cmp(&b.2)
                        .then_with(|| a.3.total_cmp(&b.3))
                        .then_with(|| a.4.total_cmp(&b.4))
                        .then_with(|| b.0.cmp(&a.0))
                });
                dirty = false;
            }
            let Some((_, i, _, _, _)) = ranked_candidates.pop() else {
                break;
            };
            if turns[i].role != Role::User && used + 1 >= context {
                rejected[i] = true;
                continue;
            }
            let snapshot = covered.clone();
            if let Some((charged, excerpt)) =
                ctx.build_excerpt(i, used, &mut selection, Some(&snapshot))
                && mark_excerpt_terms(&turns[i], &excerpt, options, &mut covered)
            {
                used = charged + excerpt.text.chars().count();
                selection.excerpts.insert(i, excerpt);
                if options.capture_trace {
                    selection.trace.coverage_reserved.push(i);
                }
                coverage_selected.push((i, snapshot));
                candidates.retain(|&c| {
                    c != i
                        && !rejected[c]
                        && (turns[c].role == Role::User || used + 1 < context)
                        && turns[c].score.terms.iter().any(|&t| !covered[t])
                });
                dirty = true;
            } else {
                rejected[i] = true;
            }
        }
    }

    // Fill the remaining budget with user statements, then all ranked matches.
    for i in ctx.users.iter().copied().chain(order.iter().copied()) {
        if used + 1 >= ctx.budget {
            break;
        }
        if let Some((charged, excerpt)) = ctx.build_excerpt(i, used, &mut selection, None) {
            used = charged + excerpt.text.chars().count();
            selection.excerpts.insert(i, excerpt);
        }
    }

    let selected = &mut selection.excerpts;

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

    // Expand clipped coverage turns within their role cap when spare budget remains,
    // keeping every previously quoted range intact.
    for (i, covered_before) in coverage_selected {
        if used >= budget {
            break;
        }
        let cap = match turns[i].role {
            Role::User => budget,
            Role::Assistant if options.prefer_assistant => context,
            Role::Assistant | Role::System => continue,
        };
        let spare = cap.saturating_sub(used);
        if spare == 0 {
            continue;
        }
        let Some(current) = selected.get(&i) else {
            continue;
        };
        if current.windows.is_empty() {
            continue;
        }
        let turn = &turns[i];
        let current_chars = current.text.chars().count();
        let target = current_chars + spare;
        let wider = excerpt::clip_preferring(turn, target, options, Some(&covered_before));
        let new_chars = wider.text.chars().count();
        if new_chars > current_chars
            && new_chars - current_chars <= spare
            && keeps_windows(current, &wider)
        {
            used += new_chars - current_chars;
            selected.insert(i, wider);
            if options.capture_trace {
                selection.trace.coverage_expanded.push(i);
            }
        }
    }
    // Dropping a response between two selected turns would split the citation.
    selection.optional_response = ctx.exchange.follow_up.filter(|&i| {
        let connected = selected.contains_key(&(i + 1)) && turns[i + 1].follows(&turns[i]);
        !connected && !turns[i].matched() && selected.contains_key(&i)
    });
    selection
}
