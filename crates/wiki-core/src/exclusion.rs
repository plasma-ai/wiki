//! Ordered exclusion rules for paths below a wiki root.

use std::collections::HashMap;

use crate::glob;
use crate::glob::Glob;
use crate::glob::Segments;

/// A wiki's `exclude.patterns`, compiled for repeated lookups.
///
/// Literal paths and names are indexed separately. All matches refer back
/// to positions in the original list so the first rule wins across kinds
/// and diagnostics preserve its spelling.
#[derive(Debug, Clone)]
pub struct Exclusions {
    patterns: Vec<String>,
    anchored: HashMap<String, usize>,
    floating: HashMap<String, usize>,
    wildcards: Vec<(usize, Glob)>,
}

impl Exclusions {
    /// Compiles the patterns in settings order.
    pub fn new(patterns: Vec<String>) -> Self {
        let mut anchored = HashMap::new();
        let mut floating = HashMap::new();
        let mut wildcards = Vec::new();
        for (index, pattern) in patterns.iter().enumerate() {
            if let Some(literal) = glob::literal(pattern) {
                let lookup = if literal.floating {
                    &mut floating
                } else {
                    &mut anchored
                };
                lookup.entry(literal.text.to_owned()).or_insert(index);
            } else {
                wildcards.push((index, glob::translate(pattern)));
            }
        }
        Self {
            patterns,
            anchored,
            floating,
            wildcards,
        }
    }

    /// Returns the first pattern matching the path or one of its ancestors.
    ///
    /// A matching folder excludes all descendants. The root itself is
    /// never excluded.
    pub fn excluded_by(&self, relative: &str) -> Option<&str> {
        if self.patterns.is_empty() {
            return None;
        }
        let first = self.first_literal(relative);
        // Only earlier wildcards can beat the first literal. Split the
        // path on demand and reuse the same buffers for every wildcard.
        let mut segments = None;
        for (index, glob) in &self.wildcards {
            if *index >= first {
                break;
            }
            if glob.is_match_within(segments.get_or_insert_with(|| Segments::new(relative))) {
                return Some(&self.patterns[*index]);
            }
        }
        self.patterns.get(first).map(String::as_str)
    }

    /// Returns the position of the first matching literal, or the end of
    /// the list if none matches.
    fn first_literal(&self, mut path: &str) -> usize {
        let mut first = self.patterns.len();
        while !path.is_empty() {
            if let Some(&index) = self.anchored.get(path) {
                first = first.min(index);
            }
            let (parent, name) = match path.rsplit_once('/') {
                // A floating glob accepts a bare name or a nonempty prefix
                // followed by a slash. A leading slash alone cannot match.
                Some(("", _)) => break,
                Some(parts) => parts,
                None => ("", path),
            };
            if let Some(&index) = self.floating.get(name) {
                first = first.min(index);
            }
            path = parent;
        }
        first
    }
}
