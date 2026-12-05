//! The exclude patterns of a wiki, and the pattern that excludes a path.

use std::collections::HashMap;

use crate::glob;
use crate::glob::Glob;
use crate::glob::Segments;

/// The `exclude.patterns` of a wiki's settings, ready to test a path with.
///
/// It holds each pattern with its glob in the order the settings list them,
/// as v1's `_exclude_policy` does, and the three lookups v1's
/// `_exclude_lookup` builds from them: the anchored patterns that hold no
/// wildcard by their text, the floating ones by their name, and the patterns
/// that hold a wildcard with their places in the list. A text listed twice
/// keeps its first place. The patterns are taken as given; the settings
/// check refuses the ones v1 refuses before they reach it.
#[derive(Debug, Clone)]
pub struct Exclusions {
    /// Each pattern as written, with its glob, in the order of the list.
    exclusions: Vec<Exclusion>,
    /// The place of each anchored pattern that holds no wildcard, by its
    /// text.
    anchored: HashMap<String, usize>,
    /// The place of each floating pattern that holds no wildcard, by its
    /// name.
    floating: HashMap<String, usize>,
    /// The place of each pattern that holds a wildcard, in the order of the
    /// list.
    wildcards: Vec<usize>,
}

/// One pattern of the list.
#[derive(Debug, Clone)]
struct Exclusion {
    /// The pattern as written, which a message names.
    pattern: String,
    /// What it matches.
    glob: Glob,
}

impl Exclusions {
    /// Reads `patterns`, a wiki's `exclude.patterns` in their order.
    pub fn new(patterns: Vec<String>) -> Self {
        let mut anchored = HashMap::new();
        let mut floating = HashMap::new();
        let mut wildcards = Vec::new();
        for (place, pattern) in patterns.iter().enumerate() {
            match glob::literal(pattern) {
                None => wildcards.push(place),
                Some(literal) if literal.floating => {
                    floating.entry(literal.text.to_owned()).or_insert(place);
                }
                Some(literal) => {
                    anchored.entry(literal.text.to_owned()).or_insert(place);
                }
            }
        }
        let exclusions = patterns
            .into_iter()
            .map(|pattern| Exclusion {
                glob: glob::translate(&pattern),
                pattern,
            })
            .collect();
        Self {
            exclusions,
            anchored,
            floating,
            wildcards,
        }
    }

    /// Returns the pattern, as written, that excludes the root-relative path
    /// `relative`, as v1's `_excluded_by` does; `None` where no pattern does.
    ///
    /// A pattern excludes a path it matches, and every path below a folder it
    /// matches: it is tested on the path and on each ancestor of it below the
    /// root, and never on the root, whose path is empty. Where several
    /// patterns match, the first in the list is the one named.
    pub fn excluded_by(&self, relative: &str) -> Option<&str> {
        if self.exclusions.is_empty() {
            return None;
        }
        let mut first = self.exclusions.len();
        let mut candidate = relative;
        while !candidate.is_empty() {
            if let Some(&place) = self.anchored.get(candidate) {
                first = first.min(place);
            }
            let (parent, name) = match candidate.rfind('/') {
                Some(at) => (Some(&candidate[..at]), &candidate[at + 1..]),
                None => (None, candidate),
            };
            if let Some(&place) = self.floating.get(name) {
                // NOTE: v1's regex of a bare name reaches below the root
                // through the run `.+`, which is never empty and never spans
                // a newline, so the name counts only under such a parent.
                if parent.is_none_or(|parent| !parent.is_empty() && !parent.contains('\n')) {
                    first = first.min(place);
                }
            }
            candidate = parent.unwrap_or("");
        }
        // Only a pattern listed before the first one looked up can be named
        // in its place.
        let mut segments = Segments::new(relative);
        for &place in &self.wildcards {
            if place > first {
                break;
            }
            if self.exclusions[place].glob.is_match_within(&mut segments) {
                return Some(&self.exclusions[place].pattern);
            }
        }
        self.exclusions
            .get(first)
            .map(|exclusion| exclusion.pattern.as_str())
    }
}
