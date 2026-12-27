//! Interpret natural-language queries for the optional ranking modes.

mod weights;

use std::collections::BTreeSet;

use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::evidence::ConversationTerm;
pub(super) use crate::retrieval::terms::weights::Weights;
use crate::search::quoted;
use crate::temporal::TemporalIntent;

const MIN_WORD_BYTES: usize = 2;

/// A content word keeps its prefix flag for every index lookup.
pub(super) struct Word {
    text: String,
    prefix: bool,
}

impl Word {
    /// ASCII letters and digits form one complete token in both indexes.
    fn is_complete_ascii_word(&self) -> bool {
        !self.prefix && self.text.bytes().all(|b| b.is_ascii_alphanumeric())
    }

    fn expression(&self) -> String {
        let mut expression = quoted(&self.text);
        if self.prefix {
            expression.push('*');
        }
        expression
    }

    fn is_framing(&self) -> bool {
        const FRAMING_ONLY: &[&str] = &[
            "happened",
            "occurred",
            "first",
            "earlier",
            "later",
            "came",
            "event",
            "events",
            "between",
            "compare",
            "comparison",
            "difference",
            "different",
            "many",
            "much",
            "total",
            "count",
            "number",
            "times",
            "order",
            "sequence",
            "timeline",
            "before",
            "after",
        ];

        !self.prefix
            && FRAMING_ONLY
                .iter()
                .any(|term| self.text.eq_ignore_ascii_case(term))
    }
}

/// Without corpus frequencies, favor longer terms, names and numbers.
pub(super) fn literal_terms(words: Vec<Word>) -> Vec<(ConversationTerm, f64)> {
    const LONG_TERM_BYTES: usize = 6;
    const LONG_TERM_WEIGHT: f64 = 1.5;
    const NAME_OR_NUMBER_BONUS: f64 = 0.5;

    words
        .into_iter()
        .map(|word| word.text)
        .filter(|term| term.len() >= MIN_WORD_BYTES)
        .map(|mut term| {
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
            term.make_ascii_lowercase();
            (ConversationTerm::Literal(term), weight)
        })
        .collect()
}

/// Extracts distinct terms for conversation scoring and facets.
///
/// Negations and time operators such as `not` and `before` are significant.
/// Keep the final prefix even if it repeats a word or matches a stopword.
pub(super) fn content_words(query_text: &str, prefix: bool) -> Vec<Word> {
    // Keep sorted for binary search.
    const STOPWORDS: &[&str] = &[
        "a", "about", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be", "been",
        "being", "both", "but", "by", "can", "could", "did", "do", "does", "doing", "done", "each",
        "for", "from", "get", "got", "had", "has", "have", "having", "he", "her", "here", "hers",
        "him", "his", "how", "i", "if", "in", "into", "is", "it", "its", "just", "know", "like",
        "many", "may", "me", "might", "more", "most", "much", "my", "of", "on", "one", "only",
        "or", "other", "our", "out", "over", "own", "please", "remember", "said", "say", "she",
        "should", "so", "some", "such", "tell", "than", "that", "the", "their", "them", "then",
        "there", "these", "they", "this", "those", "through", "to", "too", "under", "up", "us",
        "very", "was", "we", "were", "what", "when", "where", "which", "while", "who", "whom",
        "why", "will", "with", "would", "you", "your", "yours",
    ];

    let punctuation = |ch| matches!(ch, '\'' | '\u{2019}' | '-' | '_');
    let mut words = query_text
        .split(|ch| !unicode::ALNUM.contains(ch) && !punctuation(ch))
        .map(|word| word.trim_matches(punctuation))
        .filter(|word| !word.is_empty())
        .peekable();

    let mut terms = Vec::new();
    let mut seen = BTreeSet::new();
    while let Some(word) = words.next() {
        let prefix = prefix && words.peek().is_none();
        // Strip possessives so "Donald's" matches the indexed token "Donald".
        let word = word
            .strip_suffix(['s', 'S'])
            .and_then(|stem| stem.strip_suffix(['\'', '\u{2019}']))
            .unwrap_or(word)
            .trim_end_matches(punctuation);
        if word.is_empty() || !prefix && word.len() < MIN_WORD_BYTES {
            continue;
        }
        if !prefix {
            let lower = word.to_ascii_lowercase();
            if STOPWORDS.binary_search(&lower.as_str()).is_ok() || !seen.insert(lower) {
                continue;
            }
        }
        terms.push(Word {
            text: word.to_owned(),
            prefix,
        });
    }
    terms
}

/// Builds a disjunction of content words for each distinct part of a comparison.
pub(super) fn facets(query_text: &str, prefix: bool) -> Vec<String> {
    const MAX_FACETS: usize = 4;
    const MAX_WORDS_PER_FACET: usize = 6;

    let clauses = split_clauses(query_text);
    let mut facets: Vec<String> = Vec::new();
    for (index, clause) in clauses.iter().enumerate() {
        let terms = content_words(clause, prefix && index + 1 == clauses.len());
        // Ignore empty clauses and framing such as "Which happened first".
        if terms.iter().all(Word::is_framing) {
            continue;
        }
        let mut quoted: Vec<_> = terms
            .iter()
            .take(MAX_WORDS_PER_FACET)
            .map(Word::expression)
            .collect();
        // Reserve the final slot for a prefix even in a long clause.
        if terms.len() > MAX_WORDS_PER_FACET
            && let Some(last) = terms.last().filter(|word| word.prefix)
        {
            quoted[MAX_WORDS_PER_FACET - 1] = last.expression();
        }
        let expression = quoted.join(" OR ");
        if facets
            .iter()
            .any(|facet| facet.eq_ignore_ascii_case(&expression))
        {
            continue;
        }
        facets.push(expression);
        if facets.len() == MAX_FACETS {
            break;
        }
    }
    facets
}

fn split_clauses(query: &str) -> Vec<&str> {
    let mut clauses = vec![query];
    for delimiter in [
        " versus ",
        " vs. ",
        " vs ",
        " compared to ",
        " compared with ",
        " or ",
        " and ",
        " before ",
        " after ",
        " between ",
        ", ",
        "; ",
    ] {
        let mut parts = Vec::new();
        let mut add = |part| {
            let part = text::strip(part);
            if !part.is_empty() {
                parts.push(part);
            }
        };
        for clause in clauses {
            let mut start = 0;
            // ASCII case conversion keeps offsets into the original spelling.
            for (at, _) in clause.to_ascii_lowercase().match_indices(delimiter) {
                let after = at + delimiter.len();
                if delimiter == ", " && is_date_comma(&clause[..at], &clause[after..]) {
                    continue;
                }
                add(&clause[start..at]);
                start = after;
            }
            add(&clause[start..]);
        }
        clauses = parts;
    }
    clauses
}

/// Keeps a day and four-digit year together, as in `September 15, 2035`.
fn is_date_comma(before: &str, after: &str) -> bool {
    before.as_bytes().last().is_some_and(u8::is_ascii_digit)
        && after
            .get(..4)
            .is_some_and(|year| year.bytes().all(|b| b.is_ascii_digit()))
}

fn is_word_char(ch: char) -> bool {
    unicode::ALNUM.contains(ch) || ch == '_'
}

/// Matches whole words and phrases so "concurrent" does not trigger "current".
fn has_cue(lower: &str, cues: &[&str]) -> bool {
    cues.iter().any(|&cue| {
        lower.match_indices(cue).any(|(start, _)| {
            !lower[..start].ends_with(is_word_char)
                && !lower[start + cue.len()..].starts_with(is_word_char)
        })
    })
}

/// Chooses chronological display for `--order adaptive` after ranking.
pub(super) fn chronological(query_text: &str, temporal_intent: Option<&TemporalIntent>) -> bool {
    if let Some(intent) = temporal_intent {
        // For a specific day, keep exact matches ahead of older sessions.
        return !matches!(intent, TemporalIntent::OnDate { .. });
    }
    let lower = query_text.to_ascii_lowercase();
    // A reminder or recommendation takes precedence over a cue like "when".
    const RELEVANCE_FIRST_CUES: &[&str] = &[
        "any suggestions",
        "any tips",
        "can you recommend",
        "what should i",
        "previous conversation about",
        "remind me",
    ];
    if has_cue(&lower, RELEVANCE_FIRST_CUES) {
        return false;
    }
    const CHRONOLOGICAL_CUES: &[&str] = &[
        "when",
        "how many days",
        "how many weeks",
        "how many months",
        "how many years",
        "how long",
        "ago",
        "order",
        "earliest",
        "latest",
        "first",
        "last",
        "before",
        "after",
        "between",
        "timeline",
        "sequence",
        "since",
        "until",
        "as of",
        "currently",
        "current",
        "now",
        "updated",
        "changed",
        "change",
        "moved",
        "previously",
        "used to",
        "originally",
        "switched",
        "instead",
        "ever",
        "in total",
        "all the",
        "summarize",
        "summary",
        "overview",
        "throughout",
        "across our",
        "started",
        "finished",
        "completed",
    ];
    const PREFIXES: &[&str] = &["chronolog", "relocat", "contradict"];
    has_cue(&lower, CHRONOLOGICAL_CUES)
        || lower
            .split(|ch| !is_word_char(ch))
            .any(|word| PREFIXES.iter().any(|prefix| word.starts_with(prefix)))
}

/// Detects requests for the latest state, where recency breaks ties.
pub(super) fn current_state(query_text: &str) -> bool {
    const CUES: &[&str] = &[
        "currently",
        "current",
        "now",
        "latest",
        "recent relocation",
        "recently moved",
        "updated",
        "newest",
    ];
    has_cue(&query_text.to_ascii_lowercase(), CUES)
}

/// Detects requests for a timeline or summary in `--outline` mode.
pub(super) fn outline(query_text: &str) -> bool {
    const CUES: &[&str] = &[
        "order in which",
        "walk me through the order",
        "list the order",
        "in order",
        "earliest to latest",
        "chronological",
        "timeline",
        "sequence",
        "summarize",
        "summary",
        "overview",
        "throughout our conversation",
        "across our conversation",
    ];
    has_cue(&query_text.to_ascii_lowercase(), CUES)
}

/// Detects questions that call for a number or date.
pub(super) fn operand(query_text: &str) -> bool {
    const CUES: &[&str] = &[
        "how many",
        "how much",
        "how long",
        "what year",
        "which year",
        "what date",
        "when",
        "total",
        "income",
        "salary",
        "budget",
        "amount",
        "cost",
        "price",
        "weight",
        "age",
        "days",
        "weeks",
        "months",
        "years",
    ];
    has_cue(&query_text.to_ascii_lowercase(), CUES)
}

/// Detects references to a previous assistant response.
pub(super) fn assistant_recall(query_text: &str) -> bool {
    const CUES: &[&str] = &[
        "previous conversation",
        "remind me",
        "you suggested",
        "you recommended",
        "did you help",
        "did you mention",
        "you told me",
        "earlier conversation",
    ];
    has_cue(&query_text.to_ascii_lowercase(), CUES)
}
