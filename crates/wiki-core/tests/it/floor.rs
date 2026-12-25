//! The walk and page reads measured by the floor of a run.

use std::fs;
use std::sync::atomic::AtomicBool;

use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::floor;
use wiki_core::floor::Floor;
use wiki_core::floor::FloorError;
use wiki_core::timing::Stage;
use wiki_core::timing::Timings;

use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;

/// Checks that the floor counts searchable files in scope, including indexes
/// and unreadable pages, and returns no partial totals on interruption.
#[test]
fn scoped_totals_include_unreadable_pages_and_indexes() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let wiki = Wiki::new(&[
        (
            ".wiki/settings.json",
            r#"{"exclude":{"patterns":["docs/drafts"]}}"#,
        ),
        (".gitignore", "build/\n"),
        ("_index.md", "Outside the scope.\n"),
        ("docs/_index.md", "---\nname: docs\n---\n"),
        ("docs/intro.md", "# Bare\n"),
        ("docs/chapter/page.md", "---\nname: page\n---\n"),
        ("docs/chapter/notes.txt", "Not a page.\n"),
        ("docs/drafts/page.md", "Excluded.\n"),
        ("docs/build/log.md", "Ignored.\n"),
    ])?;
    fs::write(wiki.root.join("docs/chapter/bad.md"), b"\xff")?;
    let init = wiki
        .git
        .run(&wiki.root, &["init", "-q"], None, support::running())?
        .expect("git should be installed");
    assert!(init.status.success(), "{init:?}");

    let scope = RelativePath::new("docs")?;
    let exclusions = &wiki.settings.exclude()?.exclusions;
    let measure = |context| floor::floor(&wiki.root, &scope, exclusions, &wiki.git, context);
    let run = measure(Context::new(&STOPPED));
    assert!(
        matches!(run.result, Err(FloorError::Interrupted(_))),
        "{run:?}"
    );

    let timings = Timings::default();
    let run = measure(support::running().with_timings(&timings));
    assert!(run.notices.is_empty(), "{:?}", run.notices);
    assert_eq!(
        run.result?,
        Floor {
            folders: 2,
            files: 4,
            blocks: 2,
            unread: 1,
        }
    );
    let stages: Vec<_> = timings
        .into_timings()
        .into_iter()
        .map(|timing| timing.stage)
        .collect();
    assert!(stages.ends_with(&[Stage::Walk, Stage::Read]), "{stages:?}");
    Ok(())
}
