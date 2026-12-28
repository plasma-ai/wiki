//! Chronological samples for queries about the full conversation.

use std::collections::BTreeMap;

use crate::evidence::conversation::CONTEXT_CHARS;
use crate::evidence::conversation::ConversationOptions;
use crate::evidence::conversation::Excerpt;
use crate::evidence::conversation::Role;
use crate::evidence::conversation::Turn;
use crate::evidence::conversation::excerpt;

/// Leaves enough room per interval for a speaker label and a short sentence.
const MIN_SHARE_CHARS: usize = 64;

/// Sample at most once per pair of turns, rounding up for an odd turn.
const TURNS_PER_SAMPLE: usize = 2;

/// Adds an excerpt per interval and returns the characters spent.
pub(super) fn add(
    turns: &[Turn<'_>],
    first: usize,
    allowance: usize,
    options: &ConversationOptions<'_>,
    selected: &mut BTreeMap<usize, Excerpt>,
) -> usize {
    let buckets = options
        .outline_buckets
        .min(options.max_passages)
        .min(turns.len().div_ceil(TURNS_PER_SAMPLE))
        .min(allowance / MIN_SHARE_CHARS);
    if buckets == 0 {
        return 0;
    }

    let preferred = if options.prefer_assistant {
        Role::Assistant
    } else {
        Role::User
    };
    let mut samples = Vec::with_capacity(buckets);
    for bucket in 0..buckets {
        let start = bucket * turns.len() / buckets;
        let end = (bucket + 1) * turns.len() / buckets;
        // When each interval needs its own passage, the primary hit already
        // represents its interval. A discarded sample would shorten that hit.
        if buckets == options.max_passages && (start..end).contains(&first) {
            continue;
        }
        let mut best = None;
        for (i, turn) in turns[start..end].iter().enumerate() {
            // Prefer a direct match. On equal evidence, take the later turn
            // so the last interval can include the outcome.
            let preferred_speaker = turn.role == preferred;
            let priority = (
                options.focused && preferred_speaker && turn.score.direct,
                turn.score.lexical,
                preferred_speaker,
                turn.score.total,
            );
            if best.is_none_or(|(_, previous)| priority >= previous) {
                best = Some((start + i, priority));
            }
        }
        let (i, _) = best.expect("each bucket spans at least one turn");
        if i == first {
            continue;
        }
        let cost = turns[i].text.chars().take(CONTEXT_CHARS).count() + 1;
        samples.push((cost, i));
    }

    // Keep short events whole, then divide the rest evenly among long turns.
    // Each share pays for the separator preceding its text.
    samples.sort_unstable();
    let mut remaining = allowance;
    for (n, &(cost, i)) in samples.iter().enumerate() {
        let left = samples.len() - n;
        let available = (remaining - (left - 1) * MIN_SHARE_CHARS).min(CONTEXT_CHARS);
        let share = if cost <= available {
            cost
        } else {
            (remaining / left).min(CONTEXT_CHARS)
        };
        let excerpt = excerpt::clip(&turns[i], share - 1, options);
        remaining -= excerpt.text.chars().count() + 1;
        selected.insert(i, excerpt);
    }
    allowance - remaining
}
