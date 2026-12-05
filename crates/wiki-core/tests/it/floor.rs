//! Tests for the floor of a run: the walk, and the reads of the files a
//! search reads.
//!
//! What the floor finds is held to v1's by the probe's `floor`, so these
//! tests pin what the differential cannot show: that the answer does not
//! turn on the size of the pool, which stages a timed run records, and the
//! interrupt.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::exclusion::Exclusions;
use wiki_core::floor;
use wiki_core::floor::Floor;
use wiki_core::floor::FloorError;
use wiki_core::git::Git;
use wiki_core::timing::Stage;
use wiki_core::timing::Timings;

use crate::support::TestResult;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// How many folders the test's tree holds below its root, each with an
/// index and [`PAGES`] pages.
const FOLDERS: usize = 40;

/// How many pages each folder of the test's tree holds.
const PAGES: usize = 12;

/// Returns the helper of a run that finds git on the tests' own `PATH`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test finds git on its own `PATH`"
)]
fn git() -> Git {
    Git::new([(
        OsString::from("PATH"),
        env::var_os("PATH").unwrap_or_default(),
    )])
}

/// Writes a wiki in a repository of its own, and returns the folder that
/// holds both and the wiki's root, resolved.
///
/// Every folder holds an index and pages, every third page has no block,
/// every fifth is not UTF-8, and a log file beside them is no page; the
/// repository ignores one folder.
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made, and writes the files of its tree"
)]
fn tree() -> TestResult<(TempDir, PathBuf)> {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().canonicalize()?.join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}")?;
    fs::write(guard.path().join(".gitignore"), "ignored/\n")?;
    for folder in 0..FOLDERS {
        let folder = root.join(format!("f{folder}"));
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("_index.md"), "---\nname: f\n---\n")?;
        fs::write(folder.join("notes.log"), "no page\n")?;
        for page in 0..PAGES {
            let data: &[u8] = match page {
                page if page % 5 == 4 => b"\xff\xfe",
                page if page % 3 == 2 => b"# Bare\n",
                _ => b"---\nname: p\n---\n\n# P\n",
            };
            fs::write(folder.join(format!("p{page}.md")), data)?;
        }
    }
    fs::create_dir_all(root.join("ignored"))?;
    fs::write(root.join("ignored/page.md"), "")?;
    let finished = git()
        .run(guard.path(), &["init", "-q"], None, Context::new(&RUNNING))?
        .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
    anyhow::ensure!(finished.status.success(), "git init should succeed");
    Ok((guard, root))
}

/// Runs the floor of the wiki at `root` inside a pool of `threads` threads
/// of its own.
fn floor_on(
    threads: usize,
    root: &Path,
    context: Context<'_>,
) -> TestResult<Run<Floor, FloorError>> {
    let exclusions = Exclusions::new(Vec::new());
    let git = git();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    Ok(pool.install(|| floor::floor(root, &RelativePath::root(), &exclusions, &git, context)))
}

/// Checks that one thread and four find the same: every folder, the index
/// and the pages of each, which hold a block, and which cannot be read.
#[test]
fn the_floor_does_not_turn_on_the_size_of_the_pool() -> TestResult {
    let (_guard, root) = tree()?;
    let expected = Floor {
        folders: FOLDERS + 1,
        files: FOLDERS * (PAGES + 1),
        blocks: FOLDERS * (1 + 6),
        unread: FOLDERS * 2,
    };
    for threads in [1, 4] {
        let Run { result, notices } = floor_on(threads, &root, Context::new(&RUNNING))?;
        assert_eq!(result?, expected, "on {threads} threads");
        assert!(notices.is_empty(), "{notices:?}");
    }
    Ok(())
}

/// Checks that a timed run records the git child of the fence, then the
/// walk that waits for it, then the reads.
#[test]
fn a_timed_floor_records_each_stage() -> TestResult {
    let (_guard, root) = tree()?;
    let timings = Timings::default();
    let Run { result, .. } = floor_on(4, &root, Context::new(&RUNNING).with_timings(&timings))?;
    result?;
    let stages: Vec<Stage> = timings
        .into_timings()
        .into_iter()
        .map(|timing| timing.stage)
        .collect();
    assert!(
        matches!(
            &stages[..],
            [Stage::Git { args }, Stage::Walk, Stage::Read] if args.contains(&"check-ignore".to_owned())
        ),
        "{stages:?}"
    );
    Ok(())
}

/// Checks that a run asked to stop ends the floor with the interrupt, which
/// the walk meets first.
#[test]
fn a_run_asked_to_stop_ends_the_floor() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let (_guard, root) = tree()?;
    let Run { result, .. } = floor_on(4, &root, Context::new(&STOPPED))?;
    assert!(
        matches!(result, Err(FloorError::Interrupted(_))),
        "{result:?}"
    );
    Ok(())
}
