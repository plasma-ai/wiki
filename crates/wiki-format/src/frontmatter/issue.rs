//! YAML errors and findings with line numbers in the original file.

use wiki_pytext::text;
use wiki_yaml::Mark;
use wiki_yaml::ReadError;

use crate::frontmatter::FENCE;
use crate::patterns;

// Errors detected while composing nodes from the parser's events.
const UNDEFINED_ALIAS: &str = "found undefined alias";
const DUPLICATE_ANCHOR: &str = "found duplicate anchor";
const SINGLE_DOCUMENT: &str = "expected a single document in the stream";
const ANOTHER_DOCUMENT: &str = "but found another document";

// libyaml discovers these errors after the construct that caused them.
const OPENED_CONTEXTS: [&str; 2] = ["while scanning a simple key", "while parsing a flow"];
const MAPPING_VALUES_PROBLEM: &str = "mapping values are not allowed";

// Match libyaml 0.2.5's wording before correcting the spelling for display.
const ESCAPE_PROBLEMS: [&str; 3] = [
    "found unknown escape character",
    "did not find expected hexdecimal number",
    "found invalid Unicode character escape code",
];

const SCALAR_BREAKS: [&str; 4] = ["#", "-", FENCE, "..."];

/// A problem found while reading a frontmatter block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockIssue {
    /// The line of the file the finding is on, counted from 1. The block
    /// opens the file, so its first fence is line 1.
    pub line: usize,
    /// The parser message or the result of checking a composed key.
    pub reason: String,
    /// What kind of finding it is.
    pub cause: IssueCause,
}

/// The kind of a finding on a frontmatter block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueCause {
    /// The reader rejects the body.
    Parse,
    /// A double-quoted scalar contains an invalid backslash escape.
    Escape,
    /// The body is valid YAML but is not a mapping.
    NonMapping,
    /// A key is a sequence or a mapping.
    NonScalarKey,
    /// A mapping names a key twice.
    DuplicateKey,
}

/// The first failure while composing a YAML document.
#[derive(Debug, thiserror::Error)]
pub(super) enum ComposeError {
    /// The reader rejects the text.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// An alias refers to an unknown anchor.
    #[error("{} at {mark}", UNDEFINED_ALIAS)]
    UndefinedAlias {
        /// Where the alias is.
        mark: Mark,
    },
    /// Two nodes declare the same anchor.
    #[error(
        "{}; first occurrence at {first}, second occurrence at {second}",
        DUPLICATE_ANCHOR
    )]
    DuplicateAnchor {
        /// Where the first node starts.
        first: Mark,
        /// Where the second node starts.
        second: Mark,
    },
    /// A second document follows the first.
    #[error("{} at {first}, {} at {second}", SINGLE_DOCUMENT, ANOTHER_DOCUMENT)]
    SecondDocument {
        /// Where the first document's node starts.
        first: Mark,
        /// Where the second document starts.
        second: Mark,
    },
    /// A tag's percent escapes decode to invalid UTF-8.
    #[error("invalid UTF-8 at byte {offset} of the expanded YAML tag")]
    Tag {
        /// The node that uses this tag.
        mark: Mark,
        /// Byte offset in the tag after expanding directives and escapes.
        offset: usize,
    },
}

impl ComposeError {
    /// Maps a parser position in the YAML body to a one-based file line.
    pub(super) fn into_issue(self, body: &str, offset: usize) -> BlockIssue {
        let end = body.trim_end_matches('\n').len();
        // At end of input a problem mark points beyond the faulty construct.
        // Use its opening mark instead, when the loader supplies one.
        let location =
            |first: Mark, second: Mark| if second.offset >= end { first } else { second };
        let (problem, mark) = match self {
            Self::Read(
                ReadError::Scanner {
                    problem,
                    problem_mark,
                    context,
                }
                | ReadError::Parser {
                    problem,
                    problem_mark,
                    context,
                },
            ) => {
                let mark = match context {
                    Some(context)
                        if OPENED_CONTEXTS
                            .iter()
                            .any(|prefix| context.text.starts_with(prefix)) =>
                    {
                        context.mark
                    }
                    Some(context) => location(context.mark, problem_mark),
                    None => problem_mark,
                };
                (problem, Some(mark))
            }
            Self::Read(ReadError::Reader { problem, .. }) => (problem, None),
            Self::Read(error @ ReadError::Memory) => (error.to_string(), None),
            error @ Self::Tag { mark, .. } => (error.to_string(), Some(mark)),
            Self::UndefinedAlias { mark } => (UNDEFINED_ALIAS.to_owned(), Some(mark)),
            Self::DuplicateAnchor { first, second } => {
                let line = newlines(&body[..first.offset]) + offset + 1;
                (
                    format!("{DUPLICATE_ANCHOR} (first at line {line})"),
                    Some(location(first, second)),
                )
            }
            Self::SecondDocument { first, second } => (
                format!("{SINGLE_DOCUMENT}, {ANOTHER_DOCUMENT}"),
                Some(location(first, second)),
            ),
        };
        let line = match mark {
            Some(mark) => {
                // An unanchored error past the end belongs to the last nonblank
                // line. A mark on trailing spaces still belongs to their line.
                let prefix = if mark.offset < end {
                    &body[..mark.offset]
                } else {
                    text::rstrip(body)
                };
                let line = if problem.starts_with(MAPPING_VALUES_PROBLEM) {
                    colon_line(prefix)
                } else {
                    newlines(prefix)
                };
                line + offset + 1
            }
            None => patterns::NON_PRINTABLE
                .search(body)
                .map_or(1, |found| newlines(&body[..found.start()]) + offset + 1),
        };
        let escape = ESCAPE_PROBLEMS
            .iter()
            .any(|prefix| problem.starts_with(prefix));
        BlockIssue {
            line,
            reason: problem.replace("hexdecimal", "hexadecimal"),
            cause: if escape {
                IssueCause::Escape
            } else {
                IssueCause::Parse
            },
        }
    }
}

/// A colon inside a plain scalar can reveal a missing space in an earlier
/// `key:value`. Point to the first nonblank line of that scalar, unless it
/// belongs to a recognized key. In that case the colon itself is at fault.
fn colon_line(prefix: &str) -> usize {
    let line = newlines(prefix);
    let mut lines = prefix.rsplit('\n');
    let current = lines.next().unwrap_or_default();
    if patterns::KEYED_LINE.match_start(current).is_some() {
        return line;
    }
    let mut first = line;
    for (index, above) in (0..line).rev().zip(lines) {
        if !continues_a_scalar(above) {
            if patterns::KEYED_LINE.match_start(above).is_some() {
                return line;
            }
            break;
        }
        if !text::strip(above).is_empty() {
            first = index;
        }
    }
    first
}

/// Returns whether a line of a body can only be the inside of a plain
/// scalar: a blank line, or one that opens no key, item, comment or marker.
pub fn continues_a_scalar(line: &str) -> bool {
    if text::strip(line).is_empty() {
        return true;
    }
    if SCALAR_BREAKS
        .iter()
        .any(|opening| line.starts_with(opening))
    {
        return false;
    }
    patterns::KEYED_LINE.match_start(line).is_none()
}

fn newlines(text: &str) -> usize {
    text.matches('\n').count()
}
