//! Sentence selection and clipping within one speaker turn.

use std::collections::BTreeSet;
use std::iter;
use std::ops::Range;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::evidence::clip_around;
use crate::evidence::conversation::ConversationOptions;
use crate::evidence::conversation::Excerpt;
use crate::evidence::conversation::Turn;
use crate::evidence::conversation::score;

const LEADING_GAP: &str = "... ";
const INNER_GAP: &str = " ... ";
const TRAILING_GAP: &str = " ...";

/// Focused search can show several separated matches from a long turn.
const FOCUSED_WINDOWS: usize = 3;

/// Keeps the speaker label and the strongest sentences that fit.
pub(super) fn clip(
    turn: &Turn<'_>,
    max_chars: usize,
    options: &ConversationOptions<'_>,
) -> Excerpt {
    clip_preferring(turn, max_chars, options, None)
}

/// Like [`clip`], but downweights terms already covered elsewhere on the page
/// so reserved excerpts prioritize uncovered query terms.
pub(super) fn clip_preferring(
    turn: &Turn<'_>,
    max_chars: usize,
    options: &ConversationOptions<'_>,
    already_covered: Option<&[bool]>,
) -> Excerpt {
    if turn.text.chars().nth(max_chars).is_none() {
        return turn.whole();
    }
    let prefix = turn.speaker();
    let budget = body_budget(prefix, max_chars);
    if budget == 0 || text::strip(&turn.text[prefix.len()..]).is_empty() {
        return centered(turn, turn.anchor.clone(), max_chars);
    }

    let sentences = sentences(turn, prefix.len(), options);
    let selected = select(&sentences, budget, options, already_covered);
    let mut text = String::from(prefix);
    let mut anchor = 0..0;
    let mut windows: Vec<Range<usize>> = Vec::new();
    let mut next = 0;
    for i in selected {
        let sentence = &sentences[i];
        if sentence.chars > budget {
            let has_uncovered = already_covered
                .is_some_and(|cov| sentence.matched.iter().any(|&(term, _)| !cov[term]));
            let focus = if turn.anchor.is_empty() || has_uncovered {
                let pos = sentence.strongest_match(options, already_covered);
                pos..pos
            } else {
                turn.anchor.clone()
            };
            return centered(turn, focus, max_chars);
        }
        if i > next {
            text.push_str(if next == 0 { LEADING_GAP } else { INNER_GAP });
        }
        let end = sentence.offset + sentence.text.len();
        if let Some(window) = windows.last_mut()
            && i == next
        {
            window.end = end;
        } else {
            windows.push(sentence.offset..end);
        }
        if sentence.offset <= turn.anchor.start && turn.anchor.end <= end {
            let start = text.len() + (turn.anchor.start - sentence.offset);
            anchor = start..start + turn.anchor.len();
        }
        text.push_str(sentence.text);
        next = i + 1;
    }
    if next < sentences.len() {
        text.push_str(TRAILING_GAP);
    }
    // Sentence scores can favor a substring or miss a folded accent.
    // Keep the actual indexed match even then, unless a reserved coverage
    // excerpt deliberately kept an uncovered query term instead.
    let keeps_uncovered = already_covered.is_some_and(|cov| {
        windows.iter().any(|w| {
            turn.score.terms.iter().any(|&idx| {
                !cov[idx]
                    && options.weighted_terms[idx]
                        .0
                        .find_in(turn, w.clone())
                        .is_some()
            })
        })
    });
    if anchor.is_empty() && !turn.anchor.is_empty() && !keeps_uncovered {
        return centered(turn, turn.anchor.clone(), max_chars);
    }
    Excerpt {
        text,
        anchor,
        windows,
    }
}

/// Reserves both outer gaps even when only one will be displayed.
pub(super) fn body_budget(prefix: &str, max_chars: usize) -> usize {
    let gaps = LEADING_GAP.chars().count() + TRAILING_GAP.chars().count();
    max_chars.saturating_sub(prefix.chars().count() + gaps)
}

/// Drops the speaker label if it would displace part of the match.
fn centered(turn: &Turn<'_>, focus: Range<usize>, max_chars: usize) -> Excerpt {
    let prefix = turn.speaker();
    let budget = body_budget(prefix, max_chars);
    let prefix = if budget > 0
        && focus.start >= prefix.len()
        && turn.text[focus.clone()].chars().count() <= budget
    {
        prefix
    } else {
        ""
    };
    let base = prefix.len();
    let at = focus.start - base..focus.end - base;
    let mut clip = clip_around(&turn.text[base..], at, max_chars - prefix.chars().count());
    clip.text.insert_str(0, prefix);
    let window = base + clip.source.start..base + clip.source.end;
    Excerpt {
        text: clip.text,
        anchor: base + clip.anchor.start..base + clip.anchor.end,
        windows: vec![window],
    }
}

struct Sentence<'a> {
    /// Start in the original turn, in bytes.
    offset: usize,
    text: &'a str,
    chars: usize,
    /// Term index and first matching byte within the sentence.
    matched: Vec<(usize, usize)>,
    operand: bool,
}

impl Sentence<'_> {
    /// Returns a position in the turn, falling back to the sentence start.
    fn strongest_match(
        &self,
        options: &ConversationOptions<'_>,
        already_covered: Option<&[bool]>,
    ) -> usize {
        let terms = options.weighted_terms;
        let position = self
            .matched
            .iter()
            .max_by(|&&(a, _), &&(b, _)| {
                let a_uncovered = already_covered.is_some_and(|cov| !cov[a]);
                let b_uncovered = already_covered.is_some_and(|cov| !cov[b]);
                a_uncovered
                    .cmp(&b_uncovered)
                    .then_with(|| terms[a].1.total_cmp(&terms[b].1))
            })
            .map_or(0, |&(_, pos)| pos);
        self.offset + position
    }
}

/// Keeps separators verbatim. Only split punctuation before whitespace,
/// so a price, URL or abbreviation can stay in one sentence.
fn sentences<'a>(
    turn: &Turn<'a>,
    body_start: usize,
    options: &ConversationOptions<'_>,
) -> Vec<Sentence<'a>> {
    let body = &turn.text[body_start..];
    let ends = body
        .match_indices(['.', '!', '?', '\n'])
        .filter(|&(at, mark)| {
            mark == "\n"
                || body[at + mark.len()..].starts_with(|ch| unicode::WHITESPACE.contains(ch))
        })
        .map(|(at, mark)| body_start + at + mark.len())
        .chain(iter::once(turn.text.len()));
    let mut sentences = Vec::new();
    let mut start = body_start;
    for end in ends {
        if end == start {
            continue;
        }
        let text = &turn.text[start..end];
        let matched = options
            .weighted_terms
            .iter()
            .enumerate()
            .filter_map(|(i, (term, _))| term.find_in(turn, start..end).map(|pos| (i, pos)))
            .collect();
        sentences.push(Sentence {
            offset: start,
            text,
            chars: text.chars().count(),
            matched,
            operand: options.prefer_operands && score::has_operand(text),
        });
        start = end;
    }
    sentences
}

/// Starts with the strongest sentence, even if it will need clipping.
/// Further windows must fit and favor terms the excerpt does not yet cover.
fn select(
    sentences: &[Sentence<'_>],
    budget: usize,
    options: &ConversationOptions<'_>,
    already_covered: Option<&[bool]>,
) -> BTreeSet<usize> {
    const REPEATED_TERM_WEIGHT: f64 = 0.2;
    const OPERAND_BONUS: f64 = 1.25;

    let terms = options.weighted_terms;
    let mut covered = already_covered.map_or_else(|| vec![false; terms.len()], <[bool]>::to_vec);
    let mut selected = BTreeSet::new();
    let mut windows = Vec::new();
    let mut used = 0;
    let limit = if options.focused { FOCUSED_WINDOWS } else { 1 };
    for _ in 0..limit {
        let gap = if selected.is_empty() {
            0
        } else {
            INNER_GAP.chars().count()
        };
        let mut best: Option<(usize, bool, f64)> = None;
        for (i, sentence) in sentences.iter().enumerate() {
            if !selected.is_empty()
                && (used + sentence.chars + gap > budget
                    || selected.range(i.saturating_sub(1)..=i + 1).next().is_some())
            {
                continue;
            }
            let mut gain = 0.0;
            for &(term, _) in &sentence.matched {
                let weight = terms[term].1;
                gain += if covered[term] {
                    weight * REPEATED_TERM_WEIGHT
                } else {
                    weight
                };
            }
            if sentence.operand && (!sentence.matched.is_empty() || !selected.is_empty()) {
                gain += OPERAND_BONUS;
            }
            let priority = already_covered.is_some()
                && selected.is_empty()
                && sentence.matched.iter().any(|&(term, _)| !covered[term]);
            if (gain > 0.0 || selected.is_empty())
                && best.is_none_or(|(_, prev_priority, prev_gain)| {
                    priority
                        .cmp(&prev_priority)
                        .then_with(|| gain.total_cmp(&prev_gain))
                        .is_gt()
                })
            {
                best = Some((i, priority, gain));
            }
        }
        let Some((i, _, _)) = best else {
            break;
        };
        for &(term, _) in &sentences[i].matched {
            covered[term] = true;
        }
        used += sentences[i].chars + gap;
        selected.insert(i);
        windows.push((i, i));
    }

    // Grow each window one sentence per side, counting overlaps just once.
    loop {
        let mut grew = false;
        for (left, right) in &mut windows {
            if *left > 0
                && used + sentences[*left - 1].chars <= budget
                && selected.insert(*left - 1)
            {
                *left -= 1;
                used += sentences[*left].chars;
                grew = true;
            }
            if *right + 1 < sentences.len()
                && used + sentences[*right + 1].chars <= budget
                && selected.insert(*right + 1)
            {
                *right += 1;
                used += sentences[*right].chars;
                grew = true;
            }
        }
        if !grew {
            return selected;
        }
    }
}
