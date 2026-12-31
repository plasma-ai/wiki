//! Lexical matches, indexed overlap and the value of neighboring turns.

use crate::evidence::conversation::ConversationEvidence;
use crate::evidence::conversation::ConversationOptions;
use crate::evidence::conversation::Role;
use crate::evidence::conversation::Score;
use crate::evidence::conversation::Turn;

/// Scores only the turns still eligible after excluding indexed passages.
pub(super) fn turns(
    turns: &mut [Turn<'_>],
    evidence: &ConversationEvidence<'_>,
    options: &ConversationOptions<'_>,
) {
    let monotonic = turns
        .windows(2)
        .all(|pair| pair[0].offset <= pair[1].offset);
    let mut cursors = if monotonic {
        vec![0usize; options.weighted_terms.len()]
    } else {
        Vec::new()
    };
    let mut previous: Option<&mut Turn<'_>> = None;
    for turn in turns {
        let mut lexical = 0.0;
        let mut terms = Vec::new();
        for (index, (term, weight)) in options.weighted_terms.iter().enumerate() {
            let matched = if monotonic {
                term.find_in_monotonic(turn, &mut cursors[index])
            } else {
                term.find_in(turn, 0..turn.text.len()).is_some()
            };
            if matched {
                lexical += *weight;
                terms.push(index);
            }
        }
        let overlap = evidence
            .scored_spans
            .iter()
            .filter(|&&(start, end, _)| turn.span.byte_start < end && turn.span.byte_end > start)
            .map(|&(_, _, score)| score)
            .fold(0.0, f64::max);
        turn.score = if options.focused {
            focused(turn, options, lexical, overlap, terms)
        } else {
            const CHUNK_BONUS: f64 = 6.0;
            Score {
                lexical,
                total: lexical + if overlap > 0.0 { CHUNK_BONUS } else { 0.0 },
                direct: overlap > 0.0,
                terms,
            }
        };
        if let Some(prior) = previous
            && !options.focused
            && turn.follows(prior)
        {
            boost_neighbors(prior, turn);
        }
        previous = Some(turn);
    }
}

/// Focused search gives lexical matches more weight than chunk overlap.
fn focused(
    turn: &Turn<'_>,
    options: &ConversationOptions<'_>,
    lexical: f64,
    overlap: f64,
    terms: Vec<usize>,
) -> Score {
    const MATCH_WEIGHT: f64 = 2.5;
    const CONTEXT_WEIGHT: f64 = 0.45;
    const OPERAND_BONUS: f64 = 0.75;
    const ASSISTANT_BONUS: f64 = 0.6;

    let total = if lexical > 0.0 {
        let mut total = lexical + MATCH_WEIGHT * overlap;
        if options.prefer_operands && has_operand(turn.text) {
            total += OPERAND_BONUS;
        }
        if options.prefer_assistant && turn.role == Role::Assistant {
            total += ASSISTANT_BONUS;
        }
        total
    } else if options.prefer_operands || options.outline_buckets > 0 {
        // A date, count or milestone can appear without the topic words.
        CONTEXT_WEIGHT * overlap
    } else {
        0.0
    };
    Score {
        lexical,
        total,
        // Filtering query terms can leave only the tokenizer's match.
        direct: lexical > 0.0 || (options.weighted_terms.is_empty() && !turn.anchor.is_empty()),
        terms,
    }
}

pub(super) fn has_operand(text: &str) -> bool {
    text.bytes().any(|b| b.is_ascii_digit())
}

/// Boost a match's context without propagating the bonus to later turns.
fn boost_neighbors(previous: &mut Turn<'_>, current: &mut Turn<'_>) {
    const PREVIOUS_BONUS: f64 = 2.0;
    const NEXT_BONUS: f64 = 2.5;

    if current.score.direct {
        previous.score.total += PREVIOUS_BONUS;
    }
    if previous.score.direct {
        current.score.total += NEXT_BONUS;
    }
}
