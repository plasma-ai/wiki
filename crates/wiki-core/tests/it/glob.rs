//! Tests for the globs of exclude patterns and the lookups of a wiki's list:
//! what the function differential cannot show.
//!
//! The differential holds a glob's verdict on a path, and the pattern a list
//! names for a path, to v1's on drawn cases and on every path of the
//! corpora. These tests pin the rest: that no text panics as a glob or a
//! path, and that the lookups by text, which stand in for most globs, name
//! the pattern a plain scan of the list in its order names.

use proptest::prelude::*;
use test_case::test_case;
use wiki_core::exclusion::Exclusions;
use wiki_core::glob;

use crate::support;

/// The pieces a drawn glob is made of: wildcards, the brackets and the
/// characters a class reads otherwise, separators, escapes and names.
const GLOB: &[&str] = &[
    "*",
    "**",
    "?",
    "[",
    "]",
    "!",
    "^",
    "-",
    "&",
    "~",
    "|",
    "/",
    "\\",
    "\n",
    " ",
    "a",
    "b",
    "z",
    ".",
    "0",
    "\u{e9}",
    "\u{1f600}",
    "[!",
    "[]",
    "[a-z]",
    "[z-a]",
    "[.-0]",
    "**/",
    "/**",
];

/// The pieces a drawn path is made of: names, among them ones a glob of
/// [`GLOB`] names, and separators, doubled now and then.
const PATH: &[&str] = &[
    "a",
    "b",
    "z",
    "ab",
    "a.b",
    "\u{e9}",
    "\u{1f600}",
    "\n",
    " ",
    "*",
    "[",
    "-",
    "/",
    "/",
    "/",
    "//",
];

/// Returns the pattern of `patterns` that a scan of the list in its order
/// finds to match `relative` or a parent of it below the root: each
/// pattern's glob put to the path and to each text before a `/` in it that
/// is not empty.
fn scanned<'a>(patterns: &'a [String], relative: &str) -> Option<&'a str> {
    let mut candidates = Vec::new();
    let mut candidate = relative;
    while !candidate.is_empty() {
        candidates.push(candidate);
        candidate = candidate.rfind('/').map_or("", |at| &candidate[..at]);
    }
    patterns
        .iter()
        .find(|pattern| {
            let glob = glob::translate(pattern);
            candidates.iter().any(|candidate| glob.is_match(candidate))
        })
        .map(String::as_str)
}

/// Checks that a run of folders spans no newline, may be absent and
/// otherwise needs at least one character, which can itself be a slash.
#[test_case("**/a/**/b", "a/b", true; "no folders")]
#[test_case("**/a/**/b", "a//b", false; "empty folder")]
#[test_case("**/a/**/b", "a///b", true; "slash between empty folders")]
#[test_case("**/a/**/b", "a/x\ny/b", false; "newline in a folder")]
#[test_case("**/*/**/b", "x/\n/y/b", true; "folders after a newline")]
#[test_case("**/a/**/b/**", "a/b/", false; "empty rest")]
#[test_case("**/a/**/b/**", "a/b//", true; "slash in the rest")]
#[test_case("**/a/**", "x/a/b\nc", false; "newline in the rest")]
#[test_case("**/a/**/*/**", "a/x/\n/y", true; "rest after a newline")]
fn folder_runs_match_whole_segments(pattern: &str, path: &str, matches: bool) {
    assert_eq!(glob::translate(pattern).is_match(path), matches);
}

/// Checks that many runs can start at many places on a deep path.
/// The final segment matches even where the preceding one is missing.
#[test]
fn folder_runs_on_a_deep_path() {
    let path = "a/".repeat(10_000) + "c";
    let runs = "**/a/".repeat(14);
    assert!(!glob::translate(&format!("{runs}b/c")).is_match(&path));
    assert!(glob::translate(&format!("{runs}**")).is_match(&path));
}

proptest! {
    /// Checks that no text makes a glob panic: every text translates, and
    /// its glob tests every path.
    #[test]
    fn any_text_is_a_glob(
        pattern in prop::collection::vec(prop::sample::select(GLOB), 0..12),
        path in prop::collection::vec(prop::sample::select(PATH), 0..8),
        text in any::<String>(),
    ) {
        let pattern = pattern.concat();
        let path = path.concat();
        support::ran(glob::translate(&pattern).is_match(&path));
        support::ran(glob::translate(&text).is_match(&path));
        support::ran(glob::translate(&pattern).is_match(&text));
        support::ran(glob::literal(&text));
    }

    /// Checks that the lookups of a list name the pattern a plain scan of
    /// the list names, for lists whose globs hold no wildcard, hold one, or
    /// name one text twice.
    #[test]
    fn the_lookups_name_what_a_scan_names(
        patterns in prop::collection::vec(
            prop::collection::vec(prop::sample::select(GLOB), 1..5),
            0..8,
        ),
        paths in prop::collection::vec(
            prop::collection::vec(prop::sample::select(PATH), 0..6),
            1..8,
        ),
    ) {
        let patterns: Vec<String> = patterns.iter().map(|pieces| pieces.concat()).collect();
        let exclusions = Exclusions::new(patterns.clone());
        for path in paths.iter().map(|pieces| pieces.concat()) {
            prop_assert_eq!(exclusions.excluded_by(&path), scanned(&patterns, &path), "{:?}", path);
        }
    }
}
