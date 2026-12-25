//! How a wiki's exclusions match paths and name the rule that applied.

use proptest::prelude::*;
use test_case::test_case;
use wiki_core::exclusion::Exclusions;
use wiki_core::glob;

/// Checks that each rule excludes the matching path, including its descendants.
#[test_case("*", "file", ""; "the root stays visible")]
#[test_case("/scratch.md", "scratch.md", "a/scratch.md"; "root file")]
#[test_case("a/*.md", "a/page.md", "x/a/page.md"; "slash anchors a wildcard")]
#[test_case("*.md", "a\nb/page.md", "a/page.MD"; "case matters")]
#[test_case("vendor/", "src/vendor/lib/a", "src/vendored/lib/a"; "trailing slash floats")]
#[test_case("vendor/**", "vendor/a\nb/file.md", "vendor"; "only contents")]
#[test_case("a/**/b", "a/x/y/b", "a/x/y/bc"; "many folders")]
#[test_case("a**b", "ab", "a/x/b"; "embedded stars stay in one segment")]
#[test_case("[!a-c]?", "é🙂", "b1"; "two code points")]
#[test_case("?*.[!a-c]?", "中.é🙂", "中.b1"; "Unicode around an empty star")]
fn excluded_paths(pattern: &str, excluded: &str, kept: &str) {
    let rules = Exclusions::new(vec![pattern.to_owned()]);
    assert_eq!(rules.excluded_by(excluded), Some(pattern));
    assert_eq!(rules.excluded_by(kept), None);
}

/// Checks that the first rule matching the entry or an ancestor wins, as written.
#[test_case(&["vendor", "*.md"], "a\nb/vendor/p.md", "vendor"; "floating literal below a newline")]
#[test_case(&["/src", "*.md"], "src/a.md", "/src"; "ancestor before leaf")]
#[test_case(&["*.md", "/src"], "src/a.md", "*.md"; "leaf before ancestor")]
#[test_case(&["docs", "d*", "docs"], "docs", "docs"; "duplicate after a wildcard")]
#[test_case(&["a/b", "b", "*"], "a/b", "a/b"; "anchored before floating")]
fn first_exclusion(patterns: &[&str], path: &str, expected: &str) {
    let rules = Exclusions::new(patterns.iter().map(|&pattern| pattern.to_owned()).collect());
    assert_eq!(rules.excluded_by(path), Some(expected));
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
#[test_case("[z-a]", "z", false; "reversed range")]
fn segment_boundaries(pattern: &str, path: &str, matches: bool) {
    assert_eq!(glob::translate(pattern).is_match(path), matches);
}

/// Checks that a double star spans a nonempty run, including newlines, or skips it entirely.
#[test_case("a/**/b", "a/b", true; "zero folders")]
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
