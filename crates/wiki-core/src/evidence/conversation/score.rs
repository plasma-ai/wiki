//! Lexical matches, indexed overlap and the value of neighboring turns.

use crate::evidence::conversation::ConversationEvidence;
use crate::evidence::conversation::ConversationOptions;
use crate::evidence::conversation::ConversationTerm;
use crate::evidence::conversation::Role;
use crate::evidence::conversation::Score;
use crate::evidence::conversation::Turn;

/// Without corpus frequencies, favor longer terms, names and numbers.
pub(super) fn literal_terms(query_terms: &[String]) -> Vec<(ConversationTerm, f64)> {
    const MIN_TERM_BYTES: usize = 2;
    const LONG_TERM_BYTES: usize = 6;
    const LONG_TERM_WEIGHT: f64 = 1.5;
    const NAME_OR_NUMBER_BONUS: f64 = 0.5;

    query_terms
        .iter()
        .filter(|term| term.len() >= MIN_TERM_BYTES)
        .map(|term| {
            let mut weight = if term.len() >= LONG_TERM_BYTES {
                LONG_TERM_WEIGHT
            } else {
                1.0
            };
            if term
                .bytes()
                .any(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
            {
                weight += NAME_OR_NUMBER_BONUS;
            }
            (ConversationTerm::Literal(term.to_ascii_lowercase()), weight)
        })
        .collect()
}

/// Scores only the turns still eligible after excluding indexed passages.
pub(super) fn turns(
    turns: &mut [Turn<'_>],
    evidence: &ConversationEvidence<'_>,
    options: &ConversationOptions<'_>,
) {
    let mut previous: Option<&mut Turn<'_>> = None;
    for turn in turns {
        let lexical = options
            .weighted_terms
            .iter()
            .filter(|(term, _)| term.find(&turn.lower, turn.offset).is_some())
            .map(|(_, weight)| *weight)
            .sum::<f64>();
        let overlap = evidence
            .scored_spans
            .iter()
            .filter(|&&(start, end, _)| turn.span.byte_start < end && turn.span.byte_end > start)
            .map(|&(_, _, score)| score)
            .fold(0.0, f64::max);
        turn.score = if options.focused {
            focused(turn, options, lexical, overlap)
        } else {
            const CHUNK_BONUS: f64 = 6.0;
            Score {
                lexical,
                total: lexical + if overlap > 0.0 { CHUNK_BONUS } else { 0.0 },
                direct: overlap > 0.0,
            }
        };
        if let Some(prior) = previous
            && turn.follows(prior)
        {
            boost_neighbors(prior, turn, options);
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
) -> Score {
    const MATCH_WEIGHT: f64 = 2.5;
    const CONTEXT_WEIGHT: f64 = 0.45;
    const OPERAND_BONUS: f64 = 0.75;
    const ASSISTANT_BONUS: f64 = 0.6;

    let total = if lexical > 0.0 {
        let mut total = lexical + MATCH_WEIGHT * overlap;
        if options.prefer_operands && has_digit(&turn.lower) {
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
    }
}

pub(super) fn has_digit(lower: &str) -> bool {
    lower.bytes().any(|b| b.is_ascii_digit())
}

/// Only direct matches boost their neighbors. Focused search preserves the
/// full bonus for the original question and for explicitly requested replies.
fn boost_neighbors(
    previous: &mut Turn<'_>,
    current: &mut Turn<'_>,
    options: &ConversationOptions<'_>,
) {
    const PREVIOUS_BONUS: f64 = 2.0;
    const NEXT_BONUS: f64 = 2.5;
    const FOCUSED_PREVIOUS_BONUS: f64 = 1.2;
    const FOCUSED_NEXT_BONUS: f64 = 1.6;

    if current.score.direct {
        let question = previous.role == Role::User && current.role == Role::Assistant;
        previous.score.total += if options.focused && !question {
            FOCUSED_PREVIOUS_BONUS
        } else {
            PREVIOUS_BONUS
        };
    }
    if previous.score.direct {
        let reply = options.prefer_assistant && current.role == Role::Assistant;
        current.score.total += if options.focused && !reply {
            FOCUSED_NEXT_BONUS
        } else {
            NEXT_BONUS
        };
    }
}
