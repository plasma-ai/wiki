//! Tests for the notices: one row for each kind, and for each branch of a
//! line, with v1's answers.
//!
//! The differential holds every kind to v1's event on drawn fields (the
//! probe's `notice`), so this table pins what coverage counts: each kind's
//! line, its row of `lint --json` and its level once, and each optional
//! field set, empty and unset. Each answer is v1's, from the oracle's
//! interpreter.

use wiki_core::notice::Level;
use wiki_core::notice::Notice;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;

/// A notice, and what v1 makes of it.
struct Row {
    /// The notice.
    notice: Notice,
    /// The line v1 prints for it.
    line: &'static str,
    /// The text of its row of `lint --json`, as `json.dumps` writes it.
    row: &'static str,
    /// The level v1 logs it at.
    level: Level,
}

/// Returns the rows, in the order of v1's kinds.
#[rustfmt::skip]
fn rows() -> Vec<Row> {
    vec![
        Row {
            notice: Notice::IndexCreate { path: "a/_index.md".to_owned() },
            line: "New index: a/_index.md (fill in its desc)",
            row: r#"{"severity": "note", "kind": "index_create", "path": "a/_index.md", "text": "New index: a/_index.md (fill in its desc)"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::PageAdopt { path: "a.md".to_owned(), title: Some("A".to_owned()) },
            line: "Adopted bare page: a.md (frontmatter added; title: seeded from its H1)",
            row: r#"{"severity": "note", "kind": "page_adopt", "path": "a.md", "title": "A", "text": "Adopted bare page: a.md (frontmatter added; title: seeded from its H1)"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::PageAdopt { path: "a.md".to_owned(), title: Some("".to_owned()) },
            line: "Adopted bare page: a.md (frontmatter added)",
            row: r#"{"severity": "note", "kind": "page_adopt", "path": "a.md", "title": "", "text": "Adopted bare page: a.md (frontmatter added)"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::PageAdopt { path: "a.md".to_owned(), title: None },
            line: "Adopted bare page: a.md (frontmatter added)",
            row: r#"{"severity": "note", "kind": "page_adopt", "path": "a.md", "text": "Adopted bare page: a.md (frontmatter added)"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::Restamp { path: "a.md".to_owned() },
            line: "Restamped a.md: edited since its updated: stamp",
            row: r#"{"severity": "note", "kind": "restamp", "path": "a.md", "text": "Restamped a.md: edited since its updated: stamp"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::LinkAdd { path: "_index.md".to_owned(), target: "a".to_owned(), label: "A".to_owned() },
            line: "New link: [[a|A]] in _index.md",
            row: r#"{"severity": "note", "kind": "link_add", "path": "_index.md", "target": "a", "label": "A", "text": "New link: [[a|A]] in _index.md"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::LinkPrune { path: "_index.md".to_owned(), target: "a".to_owned(), label: "A".to_owned() },
            line: "Pruned link: [[a|A]] from _index.md",
            row: r#"{"severity": "note", "kind": "link_prune", "path": "_index.md", "target": "a", "label": "A", "text": "Pruned link: [[a|A]] from _index.md"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::DescOverwrite { path: "_index.md".to_owned(), target: "a".to_owned(), label: "A".to_owned(), page: Some("b/a.md".to_owned()) },
            line: "Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in b/a.md)",
            row: r#"{"severity": "note", "kind": "desc_overwrite", "path": "_index.md", "target": "a", "label": "A", "page": "b/a.md", "text": "Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in b/a.md)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::DescOverwrite { path: "_index.md".to_owned(), target: "a".to_owned(), label: "A".to_owned(), page: Some("".to_owned()) },
            line: "Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in a.md)",
            row: r#"{"severity": "note", "kind": "desc_overwrite", "path": "_index.md", "target": "a", "label": "A", "page": "", "text": "Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in a.md)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::DescOverwrite { path: "_index.md".to_owned(), target: "a".to_owned(), label: "A".to_owned(), page: None },
            line: "Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in a.md)",
            row: r#"{"severity": "note", "kind": "desc_overwrite", "path": "_index.md", "target": "a", "label": "A", "text": "Overwrote desc: [[a|A]] in _index.md (the page frontmatter desc wins; edit it in a.md)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::NameSkip { path: "a b.md".to_owned(), reason: "contains a space".to_owned() },
            line: "Skipping a b.md: invalid name (contains a space)",
            row: r#"{"severity": "note", "kind": "name_skip", "path": "a b.md", "reason": "contains a space", "text": "Skipping a b.md: invalid name (contains a space)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::SymlinkSkip { path: "_index.md".to_owned(), target: "a".to_owned(), label: "A".to_owned() },
            line: "Link targets a symlink: [[a|A]] in _index.md (symlinked files are not indexed)",
            row: r#"{"severity": "note", "kind": "symlink_skip", "path": "_index.md", "target": "a", "label": "A", "text": "Link targets a symlink: [[a|A]] in _index.md (symlinked files are not indexed)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::ExcludeSkip { path: "_index.md".to_owned(), target: "a".to_owned(), label: "A".to_owned(), pattern: "it's".to_owned() },
            line: "Link targets an excluded path: [[a|A]] in _index.md (excluded by exclude.patterns \"it's\"; excluded paths are not indexed)",
            row: r#"{"severity": "note", "kind": "exclude_skip", "path": "_index.md", "target": "a", "label": "A", "pattern": "it's", "text": "Link targets an excluded path: [[a|A]] in _index.md (excluded by exclude.patterns \"it's\"; excluded paths are not indexed)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::GitignoreSkip { path: "_index.md".to_owned(), target: "a".to_owned(), label: "A".to_owned() },
            line: "Link targets a gitignored path: [[a|A]] in _index.md (gitignored paths are not indexed)",
            row: r#"{"severity": "note", "kind": "gitignore_skip", "path": "_index.md", "target": "a", "label": "A", "text": "Link targets a gitignored path: [[a|A]] in _index.md (gitignored paths are not indexed)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::GitFenceUnavailable,
            line: "Gitignore fence unavailable: `git check-ignore` failed inside the enclosing repository (is git installed?); indexing proceeds unfenced, so paths the repository ignores are adopted",
            row: r#"{"severity": "note", "kind": "git_fence_unavailable", "text": "Gitignore fence unavailable: `git check-ignore` failed inside the enclosing repository (is git installed?); indexing proceeds unfenced, so paths the repository ignores are adopted"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::PathUntrackable { path: b"a.md".to_vec(), source: b".gitignore".to_vec(), line: 3, pattern: b"*.md".to_vec() },
            line: "a.md: indexed, but this machine's git ignores it (.gitignore:3 '*.md'); its generated row ships where the file cannot, so every other clone reds on a broken link",
            row: r#"{"severity": "note", "kind": "path_untrackable", "path": "a.md", "source": ".gitignore", "line": 3, "pattern": "*.md", "text": "a.md: indexed, but this machine's git ignores it (.gitignore:3 '*.md'); its generated row ships where the file cannot, so every other clone reds on a broken link"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::PathUntrackable { path: b"a.md".to_vec(), source: b".gitignore".to_vec(), line: 3, pattern: br"a\udc80.md".to_vec() },
            line: r"a.md: indexed, but this machine's git ignores it (.gitignore:3 'a\\udc80.md'); its generated row ships where the file cannot, so every other clone reds on a broken link",
            row: r#"{"severity": "note", "kind": "path_untrackable", "path": "a.md", "source": ".gitignore", "line": 3, "pattern": "a\\udc80.md", "text": "a.md: indexed, but this machine's git ignores it (.gitignore:3 'a\\\\udc80.md'); its generated row ships where the file cannot, so every other clone reds on a broken link"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::MergeDriverUnconfigured,
            line: ".gitattributes maps merge=wiki but merge.wiki.driver is not configured; run `wiki config` to register the driver (index and page merges fall back to a plain text merge until then)",
            row: r#"{"severity": "note", "kind": "merge_driver_unconfigured", "text": ".gitattributes maps merge=wiki but merge.wiki.driver is not configured; run `wiki config` to register the driver (index and page merges fall back to a plain text merge until then)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::PageMergeUnmapped,
            line: ".gitattributes maps _index.md files to merge=wiki but not the wiki's pages; run `wiki config` to map them (pages merge as plain text, and conflict on their updated: lines, until then)",
            row: r#"{"severity": "note", "kind": "page_merge_unmapped", "text": ".gitattributes maps _index.md files to merge=wiki but not the wiki's pages; run `wiki config` to map them (pages merge as plain text, and conflict on their updated: lines, until then)"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::WriteSkip { path: "a.md".to_owned() },
            line: "Skipping a.md: changed during update; re-run `wiki update`",
            row: r#"{"severity": "note", "kind": "write_skip", "path": "a.md", "text": "Skipping a.md: changed during update; re-run `wiki update`"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::ReadSkip { path: "a.md".to_owned() },
            line: "Skipping a.md: unreadable, or not valid UTF-8",
            row: r#"{"severity": "note", "kind": "read_skip", "path": "a.md", "text": "Skipping a.md: unreadable, or not valid UTF-8"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::FrontmatterMalformed { path: "a.md".to_owned(), reason: "no closing ---".to_owned() },
            line: "Malformed frontmatter (no closing ---) in a.md",
            row: r#"{"severity": "note", "kind": "frontmatter_malformed", "path": "a.md", "reason": "no closing ---", "text": "Malformed frontmatter (no closing ---) in a.md"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::IndexTruncated { path: "_index.md".to_owned() },
            line: "Empty or truncated index (no frontmatter) in _index.md; restore it from git or delete it to rebuild",
            row: r#"{"severity": "note", "kind": "index_truncated", "path": "_index.md", "text": "Empty or truncated index (no frontmatter) in _index.md; restore it from git or delete it to rebuild"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::IndexMarkerless { path: "_index.md".to_owned() },
            line: "_index.md is missing its *** delimiter; run `wiki update`",
            row: r#"{"severity": "note", "kind": "index_markerless", "path": "_index.md", "text": "_index.md is missing its *** delimiter; run `wiki update`"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::SettingsRestore { path: ".wiki/settings.json".to_owned() },
            line: "Restored missing .wiki/settings.json ({} -- all defaults)",
            row: r#"{"severity": "note", "kind": "settings_restore", "path": ".wiki/settings.json", "text": "Restored missing .wiki/settings.json ({} -- all defaults)"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::SettingsWarning { path: ".wiki/settings.json".to_owned(), key: "k".to_owned(), reason: "unknown key 'k'".to_owned() },
            line: ".wiki/settings.json: unknown key 'k'",
            row: r#"{"severity": "note", "kind": "settings_warning", "path": ".wiki/settings.json", "key": "k", "reason": "unknown key 'k'", "text": ".wiki/settings.json: unknown key 'k'"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::CacheRestore { path: ".wiki/cache".to_owned() },
            line: "Recreated .wiki/cache/ (derived counts cache)",
            row: r#"{"severity": "note", "kind": "cache_restore", "path": ".wiki/cache", "text": "Recreated .wiki/cache/ (derived counts cache)"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::DescMissing { path: "a.md".to_owned() },
            line: "a.md: Needs desc",
            row: r#"{"severity": "note", "kind": "desc_missing", "path": "a.md", "text": "a.md: Needs desc"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::DescLong { path: "a.md".to_owned(), length: 501 },
            line: "a.md: Desc is 501 chars; keep descs under 500",
            row: r#"{"severity": "note", "kind": "desc_long", "path": "a.md", "length": 501, "text": "a.md: Desc is 501 chars; keep descs under 500"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::ContentEmpty { path: "a.md".to_owned() },
            line: "a.md: Empty content",
            row: r#"{"severity": "note", "kind": "content_empty", "path": "a.md", "text": "a.md: Empty content"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::CrlfNotice { path: "a.md".to_owned() },
            line: "a.md: CRLF line endings; update will normalize",
            row: r#"{"severity": "note", "kind": "crlf_notice", "path": "a.md", "text": "a.md: CRLF line endings; update will normalize"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::ContentControlCharacter { path: "a.md".to_owned(), line: 2, character: "U+0007".to_owned(), count: 1 },
            line: "a.md: Control character in content (line 2): U+0007",
            row: r#"{"severity": "note", "kind": "content_control_character", "path": "a.md", "line": 2, "character": "U+0007", "count": 1, "text": "a.md: Control character in content (line 2): U+0007"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::ContentControlCharacter { path: "a.md".to_owned(), line: 2, character: "U+0007".to_owned(), count: 3 },
            line: "a.md: Control character in content (line 2): U+0007, the first of 3",
            row: r#"{"severity": "note", "kind": "content_control_character", "path": "a.md", "line": 2, "character": "U+0007", "count": 3, "text": "a.md: Control character in content (line 2): U+0007, the first of 3"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::LinkStale { path: "a.md".to_owned(), target: "x".to_owned(), canonical: Some("y/x".to_owned()) },
            line: "a.md: Stale link [[x]] (use [[y/x]])",
            row: r#"{"severity": "note", "kind": "link_stale", "path": "a.md", "target": "x", "canonical": "y/x", "text": "a.md: Stale link [[x]] (use [[y/x]])"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::LinkStale { path: "a.md".to_owned(), target: "x".to_owned(), canonical: Some("".to_owned()) },
            line: "a.md: Stale link [[x]]",
            row: r#"{"severity": "note", "kind": "link_stale", "path": "a.md", "target": "x", "canonical": "", "text": "a.md: Stale link [[x]]"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::LinkStale { path: "a.md".to_owned(), target: "x".to_owned(), canonical: None },
            line: "a.md: Stale link [[x]]",
            row: r#"{"severity": "note", "kind": "link_stale", "path": "a.md", "target": "x", "text": "a.md: Stale link [[x]]"}"#,
            level: Level::Info,
        },
        Row {
            notice: Notice::LinkFolderMissing { folder: "../ext".to_owned() },
            line: "links.external entry '../ext' names no folder on this machine; links into it are not checked",
            row: r#"{"severity": "note", "kind": "link_folder_missing", "folder": "../ext", "text": "links.external entry '../ext' names no folder on this machine; links into it are not checked"}"#,
            level: Level::Warning,
        },
        Row {
            notice: Notice::ResolverNotice { text: "/w/a: inside the wiki at /w; using that root".to_owned(), diagnostic: "/w/a: inside the wiki at /w; using that root".to_owned() },
            line: "/w/a: inside the wiki at /w; using that root",
            row: r#"{"severity": "note", "kind": "resolver_notice", "text": "/w/a: inside the wiki at /w; using that root"}"#,
            level: Level::Warning,
        },
    ]
}

/// Checks that every notice of the table gives v1's line, row and level.
#[test]
fn every_notice_answers_as_v1_does() {
    let options = DumpOptions {
        ensure_ascii: false,
        ..DumpOptions::default()
    };
    let wrong: Vec<_> = rows()
        .into_iter()
        .filter_map(|row| {
            let line = row.notice.description();
            let written = json::dumps(&row.notice.row(), options);
            let level = row.notice.level();
            let right = (line == row.line) && (written == row.row) && (level == row.level);
            (!right).then_some((row.notice, line, written, level))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}
