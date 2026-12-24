//! How a wiki's exclusions match paths and name the rule that applied.

use proptest::prelude::*;
use test_case::test_case;
use wiki_core::exclusion::Exclusions;
use wiki_core::glob;

/// Checks that the first rule matching the entry or an ancestor wins, as written.
#[test_case(&["*"], "", None; "the root")]
#[test_case(&["/scratch.md"], "scratch.md", Some("/scratch.md"); "root file")]
#[test_case(&["/scratch.md"], "a/scratch.md", None; "same leaf below root")]
#[test_case(&["a/*.md"], "x/a/page.md", None; "slash anchors a wildcard")]
#[test_case(&["*.md"], "a/page.MD", None; "case matters")]
#[test_case(&["vendor/"], "src/vendor/lib/a", Some("vendor/"); "trailing slash floats")]
#[test_case(&["vendor/**"], "vendor", None; "keeps the folder")]
#[test_case(&["vendor/**"], "vendor/a/b", Some("vendor/**"); "drops its contents")]
#[test_case(&["vendor/**"], "vendor/a\nb.md", Some("vendor/**"); "newline in a page")]
#[test_case(&["vendor", "*.md"], "a\nb/vendor/p.md", Some("vendor"); "floating literal below a newline")]
#[test_case(&["*.md"], "a\nb/page.md", Some("*.md"); "floating wildcard below a newline")]
#[test_case(&["a/**/b"], "a/b", Some("a/**/b"); "zero folders")]
#[test_case(&["a/**/b"], "a/x/y/b", Some("a/**/b"); "many folders")]
#[test_case(&["a**b"], "a/x/b", None; "embedded stars stay in one segment")]
#[test_case(&["a**b"], "ab", Some("a**b"); "embedded stars may be empty")]
#[test_case(&["[!a-c]?"], "é🙂", Some("[!a-c]?"); "two code points")]
#[test_case(&["[!a-c]?"], "b1", None; "negated range")]
#[test_case(&["[z-a]"], "z", None; "reversed range")]
#[test_case(&["/src", "*.md"], "src/a.md", Some("/src"); "ancestor before leaf")]
#[test_case(&["*.md", "/src"], "src/a.md", Some("*.md"); "leaf before ancestor")]
#[test_case(&["docs", "d*", "docs"], "docs", Some("docs"); "duplicate after a wildcard")]
#[test_case(&["a/b", "b", "*"], "a/b", Some("a/b"); "anchored before floating")]
fn first_exclusion(patterns: &[&str], path: &str, expected: Option<&str>) {
    let exclusions = Exclusions::new(patterns.iter().map(|&pattern| pattern.to_owned()).collect());
    assert_eq!(exclusions.excluded_by(path), expected);
}

/// Checks that segment patterns stay within one name even when a range includes a slash.
#[test_case("[!]-a]x", "^x", false; "range starting at a bracket")]
#[test_case("[a-c-e]", "-", true; "hyphen after a range")]
#[test_case("a[.-0]c", "a/c", false; "slash inside a range")]
#[test_case("[!]", "[!]", true; "unclosed negation")]
#[test_case("[ab-]", "-", true; "trailing hyphen")]
#[test_case("x[!z-a]", "xq", true; "empty negated range")]
#[test_case("[b-a!-z]", "-", false; "hyphen after dropping a reversed range")]
#[test_case("a*b*c", "ab", false; "missing suffix")]
#[test_case("a*b*c*d", "axbcyd", true; "empty middle run")]
#[test_case("x", "a\nb/x", true; "newline in parent")]
fn segment_boundaries(pattern: &str, path: &str, matches: bool) {
    assert_eq!(glob::translate(pattern).is_match(path), matches);
}

/// Checks that a double star spans a nonempty run, including newlines, or skips it entirely.
#[test_case("**/a/**/b", "a//b", false; "empty folder")]
#[test_case("**/a/**/b", "a///b", true; "slash between empty folders")]
#[test_case("**/a/**/b", "a/x\ny/b", true; "newline in a folder")]
#[test_case("**/*/**/b", "x/\n/y/b", true; "folders after a newline")]
#[test_case("**/a/**/b/**", "a/b/", false; "empty rest")]
#[test_case("**/a/**/b/**", "a/b//", true; "slash in the rest")]
#[test_case("**/a/**", "x/a/b\nc", true; "newline in the rest")]
#[test_case("**/a/**/*/**", "a/x/\n/y", true; "rest after a newline")]
fn double_star_boundaries(pattern: &str, path: &str, matches: bool) {
    assert_eq!(glob::translate(pattern).is_match(path), matches);
}

/// Checks that overlapping runs on a deep path still require the final literal.
#[test]
fn deep_path_with_many_possible_matches() {
    let path = "a/".repeat(10_000) + "c";
    let runs = "**/a/".repeat(14);
    assert!(!glob::translate(&format!("{runs}b/c")).is_match(&path));
    assert!(glob::translate(&format!("{runs}**")).is_match(&path));
}

proptest! {
    /// Checks that lookup agrees with an ordered scan of the path and its ancestors.
    #[test]
    fn lookup_agrees_with_an_ordered_scan(
        patterns in prop::collection::vec(prop_oneof![
            1 => any::<String>(),
            5 => prop::collection::vec(prop::sample::select(vec![
                "a", "b", "z", "é", "🙂", "*", "**", "?", "[", "]", "!", "^",
                "-", "&", "~", "|", "/", "\\", "\n", " ", "[!", "[]", "[a-z]",
                "[z-a]", "[.-0]", "**/", "/**",
            ]), 0..12).prop_map(|parts| parts.concat()),
        ], 1..8),
        path in prop_oneof![
            1 => any::<String>(),
            5 => prop::collection::vec(prop::sample::select(vec![
                "a", "b", "z", "ab", "a.b", "é", "🙂", "\n", " ", "*", "[", "-", "/", "/", "//",
            ]), 0..8).prop_map(|parts| parts.concat()),
        ],
    ) {
        let exclusions = Exclusions::new(patterns.clone());
        let ends = path.match_indices('/').map(|(at, _)| at).chain([path.len()]);
        let first = patterns.iter().find(|pattern| {
            let glob = glob::translate(pattern);
            ends.clone().any(|end| end > 0 && glob.is_match(&path[..end]))
        });
        prop_assert_eq!(exclusions.excluded_by(&path), first.map(String::as_str));
    }
}
