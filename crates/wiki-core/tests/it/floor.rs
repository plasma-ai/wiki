//! The walk and page reads measured by the floor of a run.

use std::fs;
use std::sync::atomic::AtomicBool;

use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::exclusion::Exclusions;
use wiki_core::floor;
use wiki_core::floor::Floor;
use wiki_core::floor::FloorError;
use wiki_core::timing::Stage;
use wiki_core::timing::Timings;

use crate::support;
use crate::support::TestResult;

/// Checks that the measured walk counts only the scope's searchable files on any pool.
#[test]
fn scoped_totals_include_unreadable_pages_and_indexes() -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path().canonicalize()?;
    support::files(
        &root,
        &[
            ("_index.md", "Outside the scope.\n"),
            ("docs/_index.md", "---\nname: docs\n---\n"),
            ("docs/intro.md", "# Bare\n"),
            ("docs/chapter/page.md", "---\nname: page\n---\n"),
            ("docs/chapter/notes.txt", "Not a page.\n"),
            ("docs/drafts/page.md", "Excluded.\n"),
            ("docs/build/log.md", "Ignored.\n"),
            (".gitignore", "build/\n"),
        ],
    )?;
    fs::write(root.join("docs/chapter/bad.md"), b"\xff")?;
    let git = support::git();
    let init = git
        .run(&root, &["init", "-q"], None, support::running())?
        .expect("git should be installed");
    assert!(init.status.success(), "{init:?}");

    let scope = RelativePath::new("docs")?;
    let exclusions = Exclusions::new(vec!["docs/drafts".to_owned()]);
    let expected = Floor {
        folders: 2,
        files: 4,
        blocks: 2,
        unread: 1,
    };
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?;
        let timings = Timings::default();
        let context = support::running().with_timings(&timings);
        let Run { result, notices } =
            pool.install(|| floor::floor(&root, &scope, &exclusions, &git, context));
        assert_eq!(result?, expected, "on {threads} threads");
        assert!(notices.is_empty(), "{notices:?}");

        let stages: Vec<_> = timings
            .into_timings()
            .into_iter()
            .map(|timing| timing.stage)
            .collect();
        assert!(
            matches!(
                stages.as_slice(),
                [Stage::Git { .. }, .., Stage::Walk, Stage::Read]
            ),
            "{stages:?}"
        );
    }
    Ok(())
}

/// Checks that an interrupted walk returns no partial totals.
#[test]
fn interrupted_walk_stops_the_floor() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let run = floor::floor(
        temp.path(),
        &RelativePath::root(),
        &Exclusions::new(Vec::new()),
        &support::git(),
        Context::new(&STOPPED),
    );
    assert!(
        matches!(run.result, Err(FloorError::Interrupted(_))),
        "{run:?}"
    );
    Ok(())
}
