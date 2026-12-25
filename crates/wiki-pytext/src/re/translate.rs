//! Native spelling of Python regex syntax.
//!
//! Emit code points and ranges explicitly. Native `\w`, `\d`, `\s` and
//! `\b` use different character sets, and native character classes would
//! interpret literal `&&` and `--` as set operations.

use std::fmt::Write as _;
use std::sync::LazyLock;
use std::sync::OnceLock;

use crate::re::engine::SIZE_LIMIT;
use crate::re::tree::At;
use crate::re::tree::Category;
use crate::re::tree::Node;
use crate::re::tree::Tree;

mod charset;

/// Each Unicode boundary tests the word class on both sides, twice.
const WORD_COPIES_PER_BOUNDARY: usize = 4;

/// Skip single characters and single runs when building a filter for
/// alternatives with gaps. Shorter arms use the regular line search.
const MIN_LITERAL_CHARS: usize = 2;
const MIN_LITERAL_RUNS: usize = 2;

const ASCII_CODE_POINTS: usize = 128;

/// A class no character is in, for what never matches.
const NOTHING: &str = r"[^\x{0}-\x{10FFFF}]";

/// The class of the word characters, as `\b` and `\B` read it.
static WORD: LazyLock<String> = LazyLock::new(|| {
    let mut text = String::new();
    charset::category(Category::Word).write(&mut text);
    text
});

/// Case-folded ASCII letters can include non-ASCII characters. Cache the
/// spelling once per ASCII code point across all compiled forms.
static FOLDED: [OnceLock<String>; ASCII_CODE_POINTS] =
    [const { OnceLock::new() }; ASCII_CODE_POINTS];

/// How a translation treats zero-width assertions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Assertions {
    /// Unicode word boundaries and Python's final-newline exception for `$`.
    Exact,
    /// ASCII word boundaries and `$` at the end of the text.
    AsciiEnd,
    /// ASCII word boundaries and `$` at line ends.
    AsciiLine,
    /// Keep anchors, with `$` at the end of the text. Drop lookarounds
    /// and word boundaries so every matching line passes the filter.
    LineFilter,
    /// Drop all assertions so matches still pass across a whole file.
    TextFilter,
}

/// A native spelling too large to pass to the compiler.
#[derive(Debug, thiserror::Error)]
#[error("the translated pattern exceeds the size limit of {SIZE_LIMIT} bytes")]
pub(super) struct SizeError;

/// Groups alternatives so the compiler can prepend or append anchors.
pub(super) fn pattern(tree: &Tree, assertions: Assertions) -> Result<String, SizeError> {
    // Count every original boundary, even if the tree shares one across
    // several arms. Avoid building the Unicode class for other patterns.
    if assertions == Assertions::Exact
        && tree.uses.boundaries > 0
        && tree.uses.boundaries > SIZE_LIMIT / WORD.len() / WORD_COPIES_PER_BOUNDARY
    {
        return Err(SizeError);
    }
    let mut writer = Writer::new(assertions);
    writer.node(&tree.root)?;
    Ok(writer.text)
}

/// Returns whether a match neither consumes a newline nor depends on its
/// surroundings. The caller separately checks that it consumes some text.
pub(super) fn within_line(node: &Node) -> bool {
    let newline = u32::from('\n');
    match node {
        // A newline has no case variants.
        Node::Literal { code, negated, .. } => (*code == newline) == *negated,
        Node::Any { dot_all } => !dot_all,
        Node::Class(class) => !charset::members(class).contains(newline),
        Node::Group(node) | Node::Repeat { node, .. } => within_line(node),
        Node::Concat(nodes) | Node::Branch(nodes) => nodes.iter().all(within_line),
        Node::At(_) | Node::Look { .. } | Node::Backreference(_) => false,
        Node::Failure => true,
    }
}

/// Collects required literal runs from alternatives with gaps. A match
/// must contain all the runs of at least one arm. Never descend into an
/// optional item or assertion to infer a required run.
pub(super) fn literal_groups(node: &Node) -> Option<Vec<Vec<String>>> {
    match node {
        Node::Group(node) | Node::Repeat { node, min: 1.., .. } => literal_groups(node),
        Node::Concat(nodes) => nodes.iter().find_map(literal_groups),
        Node::Branch(arms) => arms.iter().map(literals).collect(),
        _ => None,
    }
}

/// Uses the same spelling as the pattern for Unicode and scoped flags.
/// Skip short runs and arms with no repeat, where the automaton is cheap.
fn literals(arm: &Node) -> Option<Vec<String>> {
    let Node::Concat(nodes) = arm else {
        return None;
    };
    if !nodes.iter().any(|node| matches!(node, Node::Repeat { .. })) {
        return None;
    }
    let mut runs = Vec::new();
    for run in nodes.split(|node| !matches!(node, Node::Literal { negated: false, .. })) {
        if run.len() < MIN_LITERAL_CHARS {
            continue;
        }
        let mut writer = Writer::new(Assertions::TextFilter);
        for node in run {
            writer.node(node).ok()?;
        }
        runs.push(writer.text);
    }
    (runs.len() >= MIN_LITERAL_RUNS).then_some(runs)
}

struct Writer {
    text: String,
    assertions: Assertions,
    /// How many look-behinds hold the node being written.
    look_behinds: usize,
}

impl Writer {
    fn new(assertions: Assertions) -> Self {
        Self {
            text: String::new(),
            assertions,
            look_behinds: 0,
        }
    }

    fn node(&mut self, node: &Node) -> Result<(), SizeError> {
        match node {
            Node::Literal {
                code,
                negated,
                ignore_case,
            } => {
                if *negated {
                    charset::literal(*code, *ignore_case)
                        .complement()
                        .write(&mut self.text);
                } else if *ignore_case && let Some(entry) = FOLDED.get(*code as usize) {
                    self.text.push_str(entry.get_or_init(|| {
                        let mut text = String::new();
                        charset::literal(*code, true).write(&mut text);
                        text
                    }));
                } else {
                    charset::literal(*code, *ignore_case).write(&mut self.text);
                }
            }
            Node::Any { dot_all: true } => self.text.push_str(r"[\x{0}-\x{10FFFF}]"),
            Node::Any { dot_all: false } => self.text.push_str(r"[^\x{A}]"),
            Node::Class(class) => charset::members(class).write(&mut self.text),
            Node::At(place) => self.at(*place),
            Node::Group(node) => {
                self.text.push('(');
                self.node(node)?;
                self.text.push(')');
            }
            Node::Concat(nodes) => {
                for node in nodes {
                    self.node(node)?;
                }
            }
            Node::Branch(nodes) => {
                self.text.push_str("(?:");
                for (index, node) in nodes.iter().enumerate() {
                    if index > 0 {
                        self.text.push('|');
                    }
                    self.node(node)?;
                }
                self.text.push(')');
            }
            Node::Repeat {
                min,
                max,
                lazy,
                node,
            } => self.repeat(*min, *max, *lazy, node)?,
            Node::Look { .. }
                if matches!(
                    self.assertions,
                    Assertions::LineFilter | Assertions::TextFilter
                ) => {}
            Node::Look {
                behind,
                negated,
                node,
            } => {
                self.text.push_str(match (behind, negated) {
                    (false, false) => "(?=",
                    (false, true) => "(?!",
                    (true, false) => "(?<=",
                    (true, true) => "(?<!",
                });
                if *behind {
                    self.look_behinds += 1;
                    self.node(node)?;
                    self.look_behinds -= 1;
                } else {
                    self.node(node)?;
                }
                self.text.push(')');
            }
            Node::Backreference(group) => {
                let _ = write!(self.text, r"\{group}");
            }
            Node::Failure => self.text.push_str(NOTHING),
        }
        if self.text.len() > SIZE_LIMIT {
            return Err(SizeError);
        }
        Ok(())
    }

    /// Native engines reject quantifiers on zero-width assertions. An
    /// optional item becomes a choice between the item and an empty arm,
    /// in the order specified by its greediness.
    fn repeat(
        &mut self,
        min: u32,
        max: Option<u32>,
        lazy: bool,
        node: &Node,
    ) -> Result<(), SizeError> {
        match (min, max) {
            (1, Some(1)) => self.node(node)?,
            (_, Some(0)) => {
                // The item never runs, but its groups must still count.
                // A look-behind also needs a fixed width of zero, so use
                // a negative lookahead of an impossible match there.
                self.text
                    .push_str(if self.look_behinds > 0 { "(?!" } else { "(?:|" });
                self.text.push_str(NOTHING);
                self.node(node)?;
                self.text.push(')');
            }
            (_, Some(1)) => {
                self.text.push_str(if lazy { "(?:|" } else { "(?:" });
                self.node(node)?;
                self.text.push_str(if lazy { ")" } else { "|)" });
            }
            _ => {
                let atom = matches!(
                    node,
                    Node::Literal { .. }
                        | Node::Any { .. }
                        | Node::Class(_)
                        | Node::Group(_)
                        | Node::Branch(_)
                        | Node::Failure
                );
                if atom {
                    self.node(node)?;
                } else {
                    self.text.push_str("(?:");
                    self.node(node)?;
                    self.text.push(')');
                }
                match max {
                    None => {
                        let _ = write!(self.text, "{{{min},}}");
                    }
                    Some(max) => {
                        let _ = write!(self.text, "{{{min},{max}}}");
                    }
                }
                if lazy {
                    self.text.push('?');
                }
            }
        }
        Ok(())
    }

    fn at(&mut self, place: At) {
        match (place, self.assertions) {
            (_, Assertions::TextFilter)
            | (At::Boundary | At::NotBoundary, Assertions::LineFilter) => {}
            (At::StartOfText, _) => self.text.push_str(r"\A"),
            (At::StartOfLine, _) => self.text.push_str("(?m:^)"),
            (At::EndOfText, _) | (At::Dollar, Assertions::AsciiEnd | Assertions::LineFilter) => {
                self.text.push_str(r"\z");
            }
            (At::EndOfLine, _) | (At::Dollar, Assertions::AsciiLine) => {
                self.text.push_str("(?m:$)");
            }
            (At::Dollar, Assertions::Exact) => self.text.push_str(r"(?=\x{A}?\z)"),
            (At::Boundary, Assertions::AsciiEnd | Assertions::AsciiLine) => {
                self.text.push_str(r"(?-u:\b)");
            }
            (At::NotBoundary, Assertions::AsciiEnd | Assertions::AsciiLine) => {
                self.text.push_str(r"(?-u:\B)");
            }
            (At::Boundary, Assertions::Exact) => {
                let word = WORD.as_str();
                let _ = write!(self.text, "(?:(?<={word})(?!{word})|(?<!{word})(?={word}))");
            }
            (At::NotBoundary, Assertions::Exact) => {
                let word = WORD.as_str();
                let _ = write!(self.text, "(?:(?<={word})(?={word})|(?<!{word})(?!{word}))");
            }
        }
    }
}
