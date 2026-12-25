//! Matching the files in a listing as the tree changes.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::sync::atomic::AtomicBool;

use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::matching;
use wiki_core::matching::Hit;
use wiki_core::matching::MatchError;
use wiki_core::notice::Notice;
use wiki_core::read::ReadError;
use wiki_core::walk::WalkError;

use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;

impl Wiki {
    /// Searches the whole tree and returns the matching source lines.
    fn lines(&self, pattern: &str) -> Result<Vec<Hit>, MatchError> {
        let search = matching::compile(&self.settings, pattern, false)?;
        matching::match_lines(
            &mut self.listing(),
            &search,
            "",
            None,
            false,
            support::running(),
        )
        .result
    }
}

/// Checks that a search keeps changed pages in order and skips paths taken by links.
#[test]
fn changes_after_listing_keep_the_other_hits_in_order() -> TestResult {
    let wiki = Wiki::new(&[
        ("changed.md", "hit old"),
        ("deleted.md", "hit old"),
        ("empty.md", "hit old"),
        ("kept.md", "hit first\nmiss\nhit last\n"),
        ("links/broken.md", "hit old"),
        ("links/inner.md", "hit old"),
        ("links/outer.md", "hit old"),
        ("moved/sub/_index.md", "hit old"),
        ("moved/sub/page.md", "hit old"),
    ])?;
    let context = support::running();
    let search = matching::compile(&wiki.settings, "^hit", false)?;
    let files = wiki.tree()?.search_files(false);

    fs::write(wiki.root.join("changed.md"), "miss\r\nhit new\r\n")?;
    fs::remove_file(wiki.root.join("deleted.md"))?;
    fs::write(wiki.root.join("empty.md"), "")?;
    fs::write(wiki.root.join("added.md"), "hit added")?;
    let outside = wiki.root.with_file_name("outside.md");
    fs::write(&outside, "hit outside")?;
    for (name, target) in [
        ("broken.md", wiki.root.join("missing.md")),
        ("inner.md", wiki.root.join("changed.md")),
        ("outer.md", outside),
    ] {
        let path = wiki.root.join("links").join(name);
        fs::remove_file(&path)?;
        symlink(target, path)?;
    }
    let moved = wiki.root.join("moved");
    let elsewhere = wiki.root.with_file_name("elsewhere");
    fs::rename(&moved, &elsewhere)?;
    fs::write(elsewhere.join("sub/page.md"), "hit outside")?;
    symlink(elsewhere, moved)?;

    let run = matching::find_lines(&wiki.root, &files, &search, None, context);
    assert!(run.notices.is_empty(), "{:?}", run.notices);
    let hits = run.result?;
    let rows: Vec<_> = hits
        .iter()
        .map(|hit| (hit.path.as_str(), hit.line_number, hit.line.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("changed.md", 2, "hit new"),
            ("kept.md", 1, "hit first"),
            ("kept.md", 3, "hit last"),
        ]
    );
    Ok(())
}

/// Checks that only warnings before the first failed read survive, even on several workers.
#[test_case(1; "one worker")]
#[test_case(4; "several workers")]
fn the_first_unreadable_file_limits_the_warnings(workers: usize) -> TestResult {
    let wiki = Wiki::new(&[
        ("before.md", "hit"),
        ("notes/_index.md", "hit"),
        ("notes/after.md", "hit"),
        ("notes/pipe.md", "hit"),
    ])?;
    let context = support::running();
    let search = matching::compile(&wiki.settings, "hit", false)?;
    let files = wiki.tree()?.search_files(false);
    let index = wiki.root.join("notes/_index.md");
    let pipe = wiki.root.join("notes/pipe.md");
    fs::remove_file(&index)?;
    symlink("../before.md", &index)?;
    fs::remove_file(&pipe)?;
    support::fifo(&pipe)?;
    fs::write(wiki.root.join("before.md"), b"hit\xff")?;
    fs::write(wiki.root.join("notes/after.md"), b"\xfe")?;

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()?;
    let find = || pool.install(|| matching::find_lines(&wiki.root, &files, &search, None, context));
    let first = find();
    let before = Notice::ReadSkip {
        path: "before.md".to_owned(),
    };
    assert_eq!(first.notices, std::slice::from_ref(&before));
    assert_eq!(
        first.result.expect_err("the index is a link").to_string(),
        "Cannot read notes/_index.md (a symlink)."
    );

    fs::remove_file(&index)?;
    fs::write(&index, "hit")?;
    let next = find();
    assert_eq!(
        next.notices,
        [
            before,
            Notice::ReadSkip {
                path: "notes/after.md".to_owned()
            }
        ]
    );
    assert_eq!(
        next.result.expect_err("the page is a FIFO").to_string(),
        "Cannot read notes/pipe.md (not a regular file)."
    );
    Ok(())
}

/// Checks that a permission error stops the search and identifies the page or directory.
#[test]
fn permission_errors_name_the_failed_read_or_walk() -> TestResult {
    let wiki = Wiki::new(&[("notes/page.md", "hit")])?;
    let page = wiki.root.join("notes/page.md");
    fs::set_permissions(&page, fs::Permissions::from_mode(0o000))?;
    if fs::File::open(&page).is_ok() {
        return Ok(());
    }
    assert!(matches!(
        wiki.lines("hit"),
        Err(MatchError::Read(ReadError::Os { path, error }))
            if path == page && error.kind() == io::ErrorKind::PermissionDenied
    ));
    fs::set_permissions(&page, fs::Permissions::from_mode(0o644))?;
    let folder = wiki.root.join("notes");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000))?;
    let result = wiki.lines("hit");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755))?;
    assert!(matches!(
        result,
        Err(MatchError::Walk(WalkError::ListFolder { path, error }))
            if path == folder && error.kind() == io::ErrorKind::PermissionDenied
    ));
    Ok(())
}

/// Checks that a match at the far end of a long Unicode line returns the entire line.
#[test]
fn a_long_line_is_neither_split_nor_truncated() -> TestResult {
    const MIB: usize = 1024 * 1024;
    let line = format!("{} é needle!", "x".repeat(MIB));
    let wiki = Wiki::new(&[("long.md", &format!("intro\n{line}\n"))])?;
    for pattern in ["needle!$", r"(?<=é )needle\b"] {
        let hits = wiki.lines(pattern)?;
        assert_eq!(hits.len(), 1, "{pattern}");
        assert_eq!(hits[0].line_number, 2, "{pattern}");
        assert!(hits[0].line == line, "{pattern}");
    }
    Ok(())
}

/// Checks that cancellation stops both scope resolution and reading a known list of pages.
#[test]
fn a_cancelled_match_returns_no_partial_results() -> TestResult {
    let wiki = Wiki::new(&[("notes/page.md", "hit")])?;
    let search = matching::compile(&wiki.settings, "hit", false)?;
    let stop = AtomicBool::new(true);
    let context = Context::new(&stop);
    let files = [RelativePath::new("notes/page.md")?];
    let scoped = matching::match_lines(&mut wiki.listing(), &search, "notes", None, false, context);
    let listed = matching::find_lines(&wiki.root, &files, &search, None, context);
    for run in [scoped, listed] {
        assert!(
            matches!(run.result, Err(MatchError::Interrupted(_))),
            "{:?}",
            run.result
        );
    }
    Ok(())
}
