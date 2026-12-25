//! Native regex compilation, lazy specialization and capture spans.

use std::ops::Range;
use std::sync::OnceLock;

use crate::re::CompileError;
use crate::re::translate;
use crate::re::translate::Assertions;
use crate::re::tree::Tree;
use crate::unicode;

const MIB: usize = 1 << 20;

/// Byte limit for both the translation and the native compiler's output.
pub(super) const SIZE_LIMIT: usize = 100 * MIB;

/// Each worker can fill a lazy automaton cache for each compiled form.
pub(super) const DFA_LIMIT: usize = 8 * MIB;

/// A pattern always has one search engine that works on any input.
/// Other anchors and faster forms for particular inputs compile on demand.
#[derive(Debug)]
pub(super) struct Compiled {
    pub(super) tree: Tree,
    search: Engine,
    start: OnceLock<Engine>,
    whole: OnceLock<Engine>,
    ascii_end: Fitted,
    ascii_line: Fitted,
    /// After an empty match, Python retries at the same offset with empty
    /// matches excluded. Only patterns that can consume zero or more
    /// characters need a separate engine for that search.
    pub(super) advancing: Option<Engine>,
}

impl Compiled {
    pub(super) fn new(tree: Tree) -> Result<Self, CompileError> {
        let native = translate::pattern(&tree, Assertions::Exact)
            .map_err(|error| CompileError::Native(Box::new(error)))?;
        let advancing = advancing(&tree, &native)?;
        let search = exact(&tree, &native, Anchor::Search, SIZE_LIMIT)?;
        Ok(Self {
            tree,
            search,
            start: OnceLock::new(),
            whole: OnceLock::new(),
            ascii_end: Fitted::default(),
            ascii_line: Fitted::default(),
            advancing,
        })
    }

    pub(super) fn engine(&self, anchor: Anchor, text: &str) -> &Engine {
        if let Some((forms, assertions)) = self.fit(text)
            && let Some(engine) = forms.engine(&self.tree, assertions, anchor)
        {
            return engine;
        }
        // The backtracking engine anchors the start at search time.
        let slot = match anchor {
            Anchor::Search => return &self.search,
            Anchor::Start if matches!(self.search, Engine::Backtracking(_)) => return &self.search,
            Anchor::Start => &self.start,
            Anchor::Whole => &self.whole,
        };
        slot.get_or_init(|| {
            // Only anchors differ from the accepted translation. Adding
            // them must not put a valid pattern over the compiler's limit.
            exact(&self.tree, self.exact_pattern(), anchor, usize::MAX)
                .expect("the exact pattern should also compile with anchors")
        })
    }

    /// A native ASCII boundary works when all word characters are ASCII.
    /// A non-multiline `$` can use a native anchor unless a final newline
    /// and an interior newline would need different treatment.
    fn fit(&self, text: &str) -> Option<(&Fitted, Assertions)> {
        let uses = self.tree.uses;
        if matches!(self.search, Engine::Automaton(_)) || uses.requires_backtracking() {
            return None;
        }
        if uses.boundaries > 0
            && !text.is_ascii()
            && text
                .chars()
                .any(|c| !c.is_ascii() && unicode::ALNUM.contains(c))
        {
            return None;
        }
        if uses.dollar
            && let Some(rest) = text.strip_suffix('\n')
        {
            return (!rest.contains('\n')).then_some((&self.ascii_line, Assertions::AsciiLine));
        }
        Some((&self.ascii_end, Assertions::AsciiEnd))
    }

    /// Both engines retain the original native spelling. Reuse it for
    /// anchors and retries instead of expanding Unicode classes again.
    fn exact_pattern(&self) -> &str {
        match &self.search {
            Engine::Automaton(regex) => regex.as_str(),
            Engine::Backtracking(regex) => regex.as_str(),
        }
    }

    /// A bounded round uses the same translation as the final line search.
    pub(super) fn bounded(&self, backtrack_limit: usize) -> Engine {
        let regex = backtracking(self.exact_pattern(), SIZE_LIMIT)
            .backtrack_limit(backtrack_limit)
            .build()
            .expect("the exact pattern should also compile with a backtrack limit");
        Engine::Backtracking(regex)
    }
}

/// A fitted automaton can unroll a counted repeat that the backtracking
/// engine keeps as a loop. Cache a failed compilation too, so later calls
/// fall back to the exact engine without retrying.
#[derive(Debug, Default)]
struct Fitted {
    search: OnceLock<Option<Engine>>,
    start: OnceLock<Option<Engine>>,
    whole: OnceLock<Option<Engine>>,
}

impl Fitted {
    fn engine(&self, tree: &Tree, assertions: Assertions, anchor: Anchor) -> Option<&Engine> {
        let slot = match anchor {
            Anchor::Search => &self.search,
            Anchor::Start => &self.start,
            Anchor::Whole => &self.whole,
        };
        slot.get_or_init(|| {
            let native = translate::pattern(tree, assertions).ok()?;
            anchor.compile_automaton(&native, SIZE_LIMIT).ok()
        })
        .as_ref()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Anchor {
    Search,
    Start,
    Whole,
}

impl Anchor {
    fn compile_automaton(self, native: &str, size_limit: usize) -> Result<Engine, regex::Error> {
        let regex = match self {
            Self::Search => automaton(native, size_limit),
            Self::Start => automaton(&format!(r"\A{native}"), size_limit),
            Self::Whole => automaton(&format!(r"\A{native}\z"), size_limit),
        }?;
        Ok(Engine::Automaton(regex))
    }
}

fn exact(
    tree: &Tree,
    native: &str,
    anchor: Anchor,
    size_limit: usize,
) -> Result<Engine, NativeError> {
    let uses = tree.uses;
    if uses.requires_backtracking() || uses.boundaries > 0 || uses.dollar {
        let builder = match anchor {
            Anchor::Search | Anchor::Start => backtracking(native, size_limit),
            Anchor::Whole => backtracking(&format!(r"{native}\z"), size_limit),
        };
        Ok(Engine::Backtracking(builder.build()?))
    } else {
        Ok(anchor.compile_automaton(native, size_limit)?)
    }
}

fn advancing(tree: &Tree, native: &str) -> Result<Option<Engine>, NativeError> {
    if tree.width.lo > 0 || tree.width.hi == 0 {
        return Ok(None);
    }
    match backtracking(native, SIZE_LIMIT)
        .find_not_empty(true)
        .build()
    {
        Ok(regex) => Ok(Some(Engine::Backtracking(regex))),
        Err(fancy_regex::Error::CompileError(cause))
            if matches!(*cause, fancy_regex::CompileError::PatternCanNeverMatch) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "only translated Python patterns and filters reach this builder"
)]
pub(super) fn automaton(native: &str, size_limit: usize) -> Result<regex::Regex, regex::Error> {
    regex::RegexBuilder::new(native)
        .size_limit(size_limit)
        .dfa_size_limit(DFA_LIMIT)
        .build()
}

#[expect(
    clippy::disallowed_methods,
    reason = "only translated Python patterns reach this builder"
)]
fn backtracking(native: &str, size_limit: usize) -> fancy_regex::RegexBuilder {
    let mut builder = fancy_regex::RegexBuilder::new(native);
    // Python has no backtrack limit. Only cancellable line searches set one.
    // NOTE: Native rewrites change Python's match order. On `aaaa`, rewriting
    // `(a+?)*a` to `(a+?)?a` shortens the match to `aa`. On `aab`, rewriting
    // `a{2,}b*?a*` to `a{2,}(?:b+?a*)?` extends the match past `aa`.
    builder
        .backtrack_limit(usize::MAX)
        .delegate_size_limit(size_limit)
        .delegate_dfa_size_limit(DFA_LIMIT)
        .optimize(false);
    builder
}

#[derive(Debug, thiserror::Error)]
enum NativeError {
    #[error(transparent)]
    Automaton(#[from] regex::Error),
    #[error(transparent)]
    Backtracking(#[from] fancy_regex::Error),
}

impl From<NativeError> for CompileError {
    fn from(error: NativeError) -> Self {
        Self::Native(Box::new(error))
    }
}

/// A compiled native pattern.
#[derive(Debug)]
pub(super) enum Engine {
    Automaton(regex::Regex),
    Backtracking(fancy_regex::Regex),
}

/// Byte ranges for the whole match and groups 1 through N. An absent
/// group is distinct from a group that captured the empty string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spans {
    pub(super) whole: Range<usize>,
    pub(super) groups: Vec<Option<Range<usize>>>,
}

impl Engine {
    pub(super) fn is_match(&self, text: &str) -> Result<bool, SearchError> {
        match self {
            Self::Automaton(regex) => Ok(regex.is_match(text)),
            Self::Backtracking(regex) => regex.is_match(text).map_err(SearchError),
        }
    }

    /// Searches from byte offset `at`. For an anchored search the match
    /// must start there. Automata encode anchors in the pattern itself.
    pub(super) fn search(
        &self,
        text: &str,
        at: usize,
        groups: usize,
        anchor: Anchor,
    ) -> Result<Option<Spans>, SearchError> {
        match self {
            Self::Automaton(regex) if groups == 0 => {
                Ok(regex.find_at(text, at).map(|found| Spans {
                    whole: found.range(),
                    groups: Vec::new(),
                }))
            }
            Self::Automaton(regex) => {
                let mut locations = regex.capture_locations();
                let found = regex.captures_read_at(&mut locations, text, at);
                Ok(found.map(|found| Spans {
                    whole: found.range(),
                    groups: (1..=groups)
                        .map(|group| locations.get(group).map(|(start, end)| start..end))
                        .collect(),
                }))
            }
            Self::Backtracking(regex) => {
                let input = fancy_regex::RegexInput::new(text)
                    .from_pos(at)
                    .anchored(anchor != Anchor::Search);
                if groups == 0 {
                    let found = regex.find_input(input).map_err(SearchError)?;
                    return Ok(found.map(|found| Spans {
                        whole: found.range(),
                        groups: Vec::new(),
                    }));
                }
                let captures = regex.captures_input(input).map_err(SearchError)?;
                Ok(captures.and_then(|captures| {
                    Some(Spans {
                        whole: captures.get(0)?.range(),
                        groups: (1..=groups)
                            .map(|group| captures.get(group).map(|found| found.range()))
                            .collect(),
                    })
                }))
            }
        }
    }
}

/// The backtracking engine exhausted its stack of possible continuations.
///
/// Python has no equivalent limit.
#[derive(Debug, thiserror::Error)]
#[error("the backtracking engine ran out of its stack")]
pub struct SearchError(#[source] fancy_regex::Error);

impl SearchError {
    /// Only a round's backtrack limit permits a retry. Stack exhaustion is final.
    pub(super) fn reached_backtrack_limit(&self) -> bool {
        matches!(
            self.0,
            fancy_regex::Error::RuntimeError(fancy_regex::RuntimeError::BacktrackLimitExceeded)
        )
    }
}
