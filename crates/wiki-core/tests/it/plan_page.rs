//! Tests for stage A of the plan for pages: every page of a walk read once
//! and planned on the ambient pool.
//!
//! What a page's plan writes is held to v1's by the probe's `plan_page`, on
//! every page of the corpora and on drawn pages. These tests pin what it
//! cannot show: that the stage's answers do not turn on the size of the
//! pool, a page gone since the walk, which texts the stage keeps, which
//! failure it reports, and the interrupt.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::PageStage;
use wiki_core::plan::PlanError;
use wiki_core::plan::PlanPageError;
use wiki_core::plan::Position;
use wiki_core::read::ReadError;
use wiki_core::walk::Folder;
use wiki_core::walk::Tree;

use crate::support::TestResult;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// The flag of a run that has been asked to stop.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The stamp of a test's run.
const NOW: &str = "2026-01-02T03:04:05Z";

/// How many folders the test's tree holds below its root, each with the
/// pages of [`PAGES`].
const FOLDERS: usize = 30;

/// The pages of each folder of the test's tree: a page the plan leaves as
/// it is, one it repairs, one it adopts, one it keeps as written, one with
/// carriage returns, one a byte order mark opens, one with a merge conflict
/// and one that shows a conflict's marker inside a `no-lint` region.
const PAGES: &[(&str, &str)] = &[
    (
        "kept.md",
        "---\nname: {name}\ndesc: A page.\ncreated: c\nupdated: u\n---\n\n# {name}\n",
    ),
    ("repaired.md", "---\nname: old\n---\n\n# Old\n"),
    ("adopted.md", "# A heading\n\nText.\n"),
    ("listed.md", "---\n- an item\n---\n\nText.\n"),
    ("crlf.md", "# Lines\r\n\r\nText.\r\n"),
    ("marked.md", "\u{feff}\u{feff}Text with no heading.\n"),
    (
        "conflicted.md",
        "# C\n\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> branch\n",
    ),
    (
        "tutorial.md",
        "# T\n\n<!-- start: no-lint -->\n<<<<<<< HEAD\n<!-- end: no-lint -->\n",
    ),
];

/// A temporary folder that holds a wiki's root.
struct Sandbox {
    _guard: TempDir,
    /// The root, resolved.
    root: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox with an empty root.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made"
    )]
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("wiki");
        fs::create_dir(&root)?;
        Ok(Self {
            _guard: guard,
            root,
        })
    }

    /// Writes each file of `files`, a path below the root and its bytes,
    /// with the folders it is in, and returns the walk of one folder that
    /// holds them, in their order.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fn tree(&self, files: &[(&str, &[u8])]) -> TestResult<Tree> {
        for (relative, data) in files {
            let path = self.root.join(relative);
            fs::create_dir_all(path.parent().unwrap_or(&self.root))?;
            fs::write(path, data)?;
        }
        Ok(Tree {
            folders: vec![Folder {
                path: RelativePath::root(),
                index: false,
                folders: Vec::new(),
                files: files
                    .iter()
                    .map(|(relative, _)| RelativePath::new(*relative))
                    .collect::<Result<_, _>>()?,
            }],
            excluded: Vec::new(),
        })
    }
}

/// Writes the test's tree below `root`: [`FOLDERS`] folders, each with the
/// pages of [`PAGES`] and a file that is no page, and returns its walk.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn wide_tree(root: &Path) -> TestResult<Tree> {
    let mut folders = vec![Folder {
        path: RelativePath::root(),
        index: false,
        folders: Vec::new(),
        files: Vec::new(),
    }];
    for number in 0..FOLDERS {
        let name = format!("f{number}");
        fs::create_dir(root.join(&name))?;
        let mut files = Vec::new();
        for (page, text) in PAGES {
            let text = text.replace("{name}", &format!("{name}/kept"));
            fs::write(root.join(&name).join(page), text)?;
            files.push(RelativePath::new(format!("{name}/{page}"))?);
        }
        fs::write(root.join(&name).join("notes.log"), "no page\n")?;
        files.push(RelativePath::new(format!("{name}/notes.log"))?);
        folders[0].folders.push(RelativePath::new(name.as_str())?);
        folders.push(Folder {
            path: RelativePath::new(name.as_str())?,
            index: false,
            folders: Vec::new(),
            files,
        });
    }
    Ok(Tree {
        folders,
        excluded: Vec::new(),
    })
}

/// Runs stage A for the pages of `tree` below `root` inside a pool of
/// `threads` threads of its own.
fn stage_on(
    threads: usize,
    root: &Path,
    tree: &Tree,
    listed: &Listed,
    context: Context<'_>,
) -> TestResult<Result<Vec<Option<PageStage>>, PlanError>> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    Ok(pool.install(|| plan::stage_pages(root, tree, NOW, false, listed, context)))
}

/// Checks that one thread and four hand on the same records, each page at
/// its place in the walk's order with its own notices and whether it holds
/// a merge conflict, and that a file that is no page is not planned.
#[test]
fn the_stage_does_not_turn_on_the_size_of_the_pool() -> TestResult {
    let sandbox = Sandbox::new()?;
    let tree = wide_tree(&sandbox.root)?;
    let listed = Listed::new(["f3/kept.md"]);
    let one = stage_on(1, &sandbox.root, &tree, &listed, Context::new(&RUNNING))??;
    let four = stage_on(4, &sandbox.root, &tree, &listed, Context::new(&RUNNING))??;
    assert_eq!(one, four);
    assert_eq!(one.len(), FOLDERS * PAGES.len());
    for (number, stage) in one.iter().enumerate() {
        let stage = stage
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("page {number} should be planned"))?;
        let (page, _) = PAGES[number % PAGES.len()];
        let folder = number / PAGES.len();
        assert_eq!(stage.staged.position, Position::Page(number));
        assert_eq!(stage.staged.path.as_str(), format!("f{folder}/{page}"));
        let kinds: Vec<&str> = stage.staged.notices.iter().map(Notice::kind).collect();
        assert_eq!(stage.staged.conflicted, page == "conflicted.md", "{page}");
        let expected: &[&str] = match page {
            "kept.md" | "repaired.md" => &[],
            "listed.md" => &["frontmatter_malformed"],
            _ => &["page_adopt"],
        };
        assert_eq!(kinds, expected, "{page}");
    }
    Ok(())
}

/// Checks that a page the stage leaves as it is keeps no text unless git
/// lists it, and that a page it rewrites, or whose bytes hold a carriage
/// return, keeps its texts.
#[test]
fn the_stage_keeps_a_text_only_for_a_later_step() -> TestResult {
    let sandbox = Sandbox::new()?;
    let tree = wide_tree(&sandbox.root)?;
    let listed = Listed::new(["f3/kept.md"]);
    let staged = stage_on(4, &sandbox.root, &tree, &listed, Context::new(&RUNNING))??;
    for stage in staged.into_iter().flatten() {
        let path = stage.staged.path.as_str();
        let kept = stage.staged.kept.as_ref();
        if path == "f3/kept.md" {
            let kept = kept.ok_or_else(|| anyhow::anyhow!("a listed page keeps its text"))?;
            assert!(!kept.changes(), "{path}");
        } else if path.ends_with("/kept.md") || path.ends_with("/listed.md") {
            assert!(kept.is_none(), "{path} keeps no text");
        } else {
            let kept = kept.ok_or_else(|| anyhow::anyhow!("{path} keeps its texts"))?;
            assert!(kept.changes(), "{path}");
        }
    }
    Ok(())
}

/// Checks that a page that is gone since the walk, or that a link or a
/// folder now stands for, plans as absent, and that the pages around it
/// keep their places.
#[test]
fn a_page_gone_since_the_walk_plans_as_absent() -> TestResult {
    let sandbox = Sandbox::new()?;
    let text: &[u8] = b"# A\n";
    let tree = sandbox.tree(&[
        ("a.md", text),
        ("gone.md", text),
        ("linked.md", text),
        ("folder.md", text),
        ("z.md", text),
    ])?;
    fs::remove_file(sandbox.root.join("gone.md"))?;
    fs::remove_file(sandbox.root.join("linked.md"))?;
    unix::fs::symlink(sandbox.root.join("a.md"), sandbox.root.join("linked.md"))?;
    fs::remove_file(sandbox.root.join("folder.md"))?;
    fs::create_dir(sandbox.root.join("folder.md"))?;
    let staged = stage_on(
        4,
        &sandbox.root,
        &tree,
        &Listed::default(),
        Context::new(&RUNNING),
    )??;
    let planned: Vec<Option<Position>> = staged
        .iter()
        .map(|stage| stage.as_ref().map(|stage| stage.staged.position))
        .collect();
    assert_eq!(
        planned,
        [
            Some(Position::Page(0)),
            None,
            None,
            None,
            Some(Position::Page(4))
        ]
    );
    Ok(())
}

/// Checks that the stage reports the failure of the first page in the
/// walk's order, whichever thread meets one first: bytes that are not
/// UTF-8, named by the page, or a block whose repair meets a field with no
/// colon, in Python's words for v1's `IndexError`.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn the_stage_reports_the_first_failure_in_the_walks_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    let unread: &[u8] = b"\xff";
    let marked = "---\n\u{feff}\u{feff}\u{feff}\nname: n\n---\n";
    let ok: &[u8] = b"# A\n";
    let tree = sandbox.tree(&[("a.md", ok), ("b.md", marked.as_bytes()), ("c.md", unread)])?;
    for threads in [1, 4] {
        let failed = stage_on(
            threads,
            &sandbox.root,
            &tree,
            &Listed::default(),
            Context::new(&RUNNING),
        )?;
        match failed {
            Err(PlanError::Page(error @ PlanPageError::NoKeyLine { .. })) => {
                assert_eq!(error.to_string(), "list index out of range");
            }
            other => anyhow::bail!("{other:?} should be the plan's failure"),
        }
    }
    fs::write(sandbox.root.join("b.md"), ok)?;
    let failed = stage_on(
        4,
        &sandbox.root,
        &tree,
        &Listed::default(),
        Context::new(&RUNNING),
    )?;
    match failed {
        Err(PlanError::Read(error @ ReadError::Decode { .. })) => {
            assert_eq!(
                error.to_string(),
                "c.md: not valid UTF-8 at byte 0; re-save the file as UTF-8"
            );
        }
        other => anyhow::bail!("{other:?} should be the read's failure"),
    }
    Ok(())
}

/// Checks that a page the stage may not read fails it with the error of
/// the read, named by the page's path, as Python words it.
#[test]
fn a_page_that_cannot_be_read_fails_the_stage() -> TestResult {
    let sandbox = Sandbox::new()?;
    let tree = sandbox.tree(&[("shut.md", b"# A\n")])?;
    let shut = sandbox.root.join("shut.md");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000))?;
    let failed = stage_on(
        1,
        &sandbox.root,
        &tree,
        &Listed::default(),
        Context::new(&RUNNING),
    );
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o644))?;
    match failed? {
        Err(PlanError::Read(error @ ReadError::Os { .. })) => {
            assert_eq!(
                error.to_string(),
                format!("[Errno 13] Permission denied: '{}'", shut.display())
            );
        }
        other => anyhow::bail!("{other:?} should be the read's failure"),
    }
    Ok(())
}

/// Checks that a run asked to stop plans no page and returns the
/// interrupt.
#[test]
fn a_stopped_run_plans_no_page() -> TestResult {
    let sandbox = Sandbox::new()?;
    let tree = wide_tree(&sandbox.root)?;
    let stopped = stage_on(
        4,
        &sandbox.root,
        &tree,
        &Listed::default(),
        Context::new(&STOPPED),
    )?;
    assert!(matches!(stopped, Err(PlanError::Interrupted(_))));
    Ok(())
}
