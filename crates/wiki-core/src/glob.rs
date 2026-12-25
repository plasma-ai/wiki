//! Gitignore-style globs for root-relative paths.
//!
//! Only `/` separates names. Newlines are ordinary characters.

use std::mem;
use std::sync::LazyLock;

use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;

use crate::glob::segment::Segment;

mod segment;

/// A run of stars that collapses to one inside a segment.
pub static STAR_RUN: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\*{2,}", Flags::default()).expect("the gateway should compile the star run")
});

/// Characters escaped in Python's regex translation to avoid set operations.
/// The comparison probe exposes this pattern. Native classes treat these
/// characters as literals.
pub static SET_OPERATOR: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"([&~|])", Flags::default()).expect("the gateway should compile the set operator")
});

/// A compiled glob that matches a path from start to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glob {
    parts: Vec<Part>,
}

impl Glob {
    /// Returns whether the glob matches all of `candidate`.
    pub fn is_match(&self, candidate: &str) -> bool {
        let mut segments = Segments::new(candidate);
        let matched = self.reach(&mut segments);
        matched[matched.len() - 1]
    }

    /// Tests the path and each nonempty ancestor in one pass.
    pub(crate) fn is_match_within(&self, segments: &mut Segments<'_>) -> bool {
        // An empty first segment ends at the root, which is never excluded.
        let start = usize::from(segments.names[0].is_empty());
        self.reach(segments)[start..].contains(&true)
    }

    /// Tracks which path prefixes match after each part. Overlapping runs
    /// of `**` can reach the same boundary without causing backtracking.
    fn reach<'s>(&self, segments: &'s mut Segments<'_>) -> &'s [bool] {
        let Segments {
            names,
            reachable,
            next,
        } = segments;
        reachable.fill(false);
        reachable[0] = true;
        for part in &self.parts {
            match part {
                Part::Folders | Part::Rest => {
                    // Folders may consume nothing or end after a slash.
                    // Rest must consume at least one character and ends
                    // at the segment itself.
                    let ends = if matches!(part, Part::Folders) {
                        next.copy_from_slice(reachable);
                        &mut next[1..]
                    } else {
                        next.fill(false);
                        &mut next[..]
                    };
                    // A run from any earlier segment includes a slash, even
                    // if all the names in between are empty.
                    let mut earlier = false;
                    for (end, matched) in ends.iter_mut().enumerate() {
                        *matched |= earlier || (reachable[end] && !names[end].is_empty());
                        earlier |= reachable[end];
                    }
                }
                Part::Separator => {
                    next[0] = false;
                    next[1..].copy_from_slice(&reachable[..names.len() - 1]);
                }
                Part::Segment(segment) => {
                    for i in 0..names.len() {
                        next[i] = reachable[i] && segment.is_match(names[i]);
                    }
                }
            }
            mem::swap(reachable, next);
        }
        reachable
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// An optional run of folders, including the trailing slash.
    Folders,
    /// A nonempty run at the end of the path.
    Rest,
    Separator,
    Segment(Segment),
}

/// A path split once with scratch space reused across all candidate globs.
pub(crate) struct Segments<'a> {
    names: Vec<&'a str>,
    reachable: Vec<bool>,
    next: Vec<bool>,
}

impl<'a> Segments<'a> {
    pub(crate) fn new(path: &'a str) -> Self {
        let names: Vec<&str> = path.split('/').collect();
        let count = names.len();
        Self {
            names,
            reachable: vec![false; count],
            next: vec![false; count],
        }
    }
}

/// Compiles a gitignore-style pattern for a root-relative path.
///
/// After removing one trailing `/`, a slash anywhere anchors the glob at
/// the root. A single name without slashes matches at any depth. A whole
/// `**` segment spans zero or more folders, except that a trailing `/**`
/// requires a nonempty descendant path. Inside a name, `*`, `?` and
/// character classes cannot cross `/`. Embedded runs of stars act as one.
/// Every input is a valid pattern.
pub fn translate(pattern: &str) -> Glob {
    let (pattern, floating) = scope(pattern);
    let mut parts = Vec::new();
    if floating {
        parts.push(Part::Folders);
    }
    let mut segments = pattern.split('/').peekable();
    while let Some(segment) = segments.next() {
        match (segment, segments.peek().copied()) {
            // Consecutive double stars span the same folders as one.
            ("**", Some("**")) => continue,
            ("**", Some(_)) => parts.push(Part::Folders),
            ("**", None) => parts.push(Part::Rest),
            (_, next) => {
                parts.push(Part::Segment(Segment::new(segment)));
                if next.is_some() {
                    parts.push(Part::Separator);
                }
            }
        }
    }
    Glob { parts }
}

/// A pattern that can be matched by equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Literal<'a> {
    /// The pattern without one trailing slash and one leading slash.
    pub text: &'a str,
    /// A floating literal matches a name at any depth. An anchored one
    /// matches the entire path.
    pub floating: bool,
}

/// Returns a literal for direct lookup, or `None` for any pattern
/// containing `*`, `?` or `[`.
pub fn literal(pattern: &str) -> Option<Literal<'_>> {
    if pattern.contains(['*', '?', '[']) {
        return None;
    }
    let (text, floating) = scope(pattern);
    Some(Literal { text, floating })
}

/// Strips the optional trailing slash before deciding whether a name floats.
fn scope(pattern: &str) -> (&str, bool) {
    let pattern = pattern.strip_suffix('/').unwrap_or(pattern);
    match pattern.strip_prefix('/') {
        Some(rest) => (rest, false),
        None => (pattern, !pattern.contains('/')),
    }
}
