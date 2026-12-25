//! Chronological samples for queries about the full conversation.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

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

/// On larger transcripts, reuse the existing scores instead of scanning
/// every turn again for novelty and milestone cues.
const DETAILED_SCAN_BYTES: usize = 2_000_000;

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
        .min(turns.len().div_ceil(TURNS_PER_SAMPLE))
        .min(allowance / MIN_SHARE_CHARS);
    if buckets == 0 {
        return 0;
    }

    let detailed = turns.iter().map(|turn| turn.text.len()).sum::<usize>() <= DETAILED_SCAN_BYTES;
    let mut samples = Vec::with_capacity(buckets);
    let mut seen = BTreeSet::new();
    for bucket in 0..buckets {
        let start = bucket * turns.len() / buckets;
        let end = (bucket + 1) * turns.len() / buckets;
        let mut best = None;
        for (i, turn) in turns[start..end].iter().enumerate() {
            let matched_user = options.focused
                && !options.prefer_assistant
                && turn.role == Role::User
                && turn.score.direct;
            let score = sample_score(turn, detailed, &seen);
            if best.is_none_or(|(_, prev)| (matched_user, score) > prev) {
                best = Some((start + i, (matched_user, score)));
            }
        }
        let (i, _) = best.expect("each bucket spans at least one turn");
        if i == first {
            continue;
        }
        if detailed {
            seen.extend(novelty_tokens(&turns[i].lower));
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

fn sample_score(turn: &Turn<'_>, detailed: bool, seen: &BTreeSet<&str>) -> f64 {
    const LEXICAL_WEIGHT: f64 = 2.0;
    const TOTAL_WEIGHT: f64 = 0.5;
    const USER_BONUS: f64 = 1.5;
    const MILESTONE_BONUS: f64 = 0.5;

    let mut score = turn.score.lexical * LEXICAL_WEIGHT + turn.score.total * TOTAL_WEIGHT;
    if turn.role == Role::User {
        score += USER_BONUS;
    }
    if detailed {
        score += lexical_novelty(&turn.lower, seen);
        if has_milestone_cue(&turn.lower) {
            score += MILESTONE_BONUS;
        }
    }
    score
}

fn has_milestone_cue(lower: &str) -> bool {
    const CUES: &[&str] = &[
        "started",
        "starting",
        "finished",
        "completed",
        "decided",
        "moved",
        "set up",
        "setting up",
        "implemented",
        "implementing",
        "added",
        "adding",
        "switched",
        "updated",
        "planned",
        "launched",
        "visited",
        "bought",
        "first ",
        "next ",
        "finally",
    ];
    CUES.iter().any(|cue| lower.contains(cue))
}

/// Weights a sample by the fraction of words new to the outline.
fn lexical_novelty(lower: &str, seen: &BTreeSet<&str>) -> f64 {
    const NOVELTY_WEIGHT: f64 = 1.2;

    let mut total = 0.0;
    let mut novel = 0.0;
    for token in novelty_tokens(lower) {
        total += 1.0;
        if !seen.contains(token) {
            novel += 1.0;
        }
    }
    if total == 0.0 {
        0.0
    } else {
        NOVELTY_WEIGHT * novel / total
    }
}

fn novelty_tokens(lower: &str) -> impl Iterator<Item = &str> {
    const MIN_WORD_BYTES: usize = 5;

    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| token.len() >= MIN_WORD_BYTES)
}
