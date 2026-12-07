//! Tests for the plan of a run: the indexes it builds from the pages and
//! the folders below them, through the stages a run is made of.
//!
//! What a plan writes is held to v1's by the probe's `plan`, on the fixture
//! families and the corpora, as they are and with every index deleted. These
//! tests pin what it cannot show: v1's tests that change the tree in the
//! middle of a plan, under v1's names less `test_`, each at the seam between
//! the two stages where v1's change lands; that the plan does not turn on
//! the size of the pool; which failure it reports; and the interrupt.

#[cfg(target_os = "linux")]
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::git::Git;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::Plan;
use wiki_core::plan::PlanError;
use wiki_core::plan::PlanPageError;
use wiki_core::read::ReadError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;

use crate::support;
use crate::support::TestResult;

/// The flag of a run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The stamp of a test's run.
const NOW: &str = "2026-01-02T03:04:05Z";

/// The folders of v1's flat tree of a folder replaced after the walk.
const FLAT: &[(&str, &[&str])] = &[("doomed", &["gone"]), ("notes", &["alpha"])];

/// The folders of v1's nested tree of a folder replaced after the walk.
const NESTED: &[(&str, &[&str])] = &[
    ("doomed", &["gone"]),
    ("doomed/sub", &["deep"]),
    ("notes", &["alpha"]),
    ("notes/sub", &["beta"]),
];

/// The folders of v1's tree whose leaf folder is made unreadable.
const LEAF: &[(&str, &[&str])] = &[
    ("core", &["design"]),
    ("core/sub", &["deep"]),
    ("other", &["alpha"]),
];

/// The folders of v1's tree whose middle folder is made unreadable.
const UNREADABLE_NESTED: &[(&str, &[&str])] = &[
    ("core", &["design"]),
    ("core/sub", &["deep"]),
    ("core/sub/leaf", &["tip"]),
];

/// A temporary folder that holds a test's wiki.
struct Sandbox {
    _guard: TempDir,
    /// The wiki's root, resolved.
    root: PathBuf,
    /// How a run runs git.
    git: Git,
}

impl Sandbox {
    /// Makes a sandbox whose wiki holds a folder for each of `folders`, each
    /// with an index that has a desc and an overview and with its pages,
    /// each with a desc, and plans it and writes the plan until it changes
    /// nothing: v1's `_make_wiki` of `tests/test_core/_helpers.py`.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made and writes the files of its tree"
    )]
    fn new(folders: &[(&str, &[&str])]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("wiki");
        fs::create_dir_all(root.join(".wiki"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        fs::write(
            root.join("_index.md"),
            "---\nname: root\ndesc: The root wiki.\n---\n\n# root\n\n***\n\nRoot overview.\n",
        )?;
        for (folder, pages) in folders {
            fs::create_dir_all(root.join(folder))?;
            fs::write(
                root.join(folder).join("_index.md"),
                format!(
                    "---\nname: {folder}\ndesc: The {folder} section.\n---\n\n# {folder}\n\n***\n\nOverview of {folder}.\n"
                ),
            )?;
            for page in *pages {
                fs::write(
                    root.join(folder).join(format!("{page}.md")),
                    format!(
                        "---\nname: {page}\ndesc: The {page} page.\n---\n\n# {page}\n\nContent for {page}.\n"
                    ),
                )?;
            }
        }
        let git = support::git();
        let sandbox = Self {
            _guard: guard,
            root,
            git,
        };
        sandbox.converge()?;
        Ok(sandbox)
    }

    /// Returns the path of `relative` below the root.
    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Walks the wiki from its root.
    fn walk(&self) -> TestResult<Tree> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = self.listing(&settings);
        Ok(listing
            .walk(&RelativePath::root(), support::running())
            .result?)
    }

    /// Returns a listing of the wiki under `settings`.
    fn listing<'s>(&'s self, settings: &'s Settings) -> Listing<'s> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(settings),
            &self.git,
        )
    }

    /// Plans `tree`, a walk of the wiki, under `context`.
    fn plan(&self, tree: Tree, context: Context<'_>) -> Run<Plan, PlanError> {
        self.plan_titled(tree, false, context)
    }

    /// Plans `tree`, a walk of the wiki, under `context`, where
    /// `titles_required` says whether every file needs a title.
    fn plan_titled(
        &self,
        tree: Tree,
        titles_required: bool,
        context: Context<'_>,
    ) -> Run<Plan, PlanError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = self.listing(&settings);
        plan::plan(
            &mut listing,
            &settings,
            tree,
            NOW.to_owned(),
            titles_required,
            &Listed::default(),
            context,
        )
    }

    /// Plans the wiki whole, as it stands.
    fn plan_whole(&self) -> TestResult<Plan> {
        let tree = self.walk()?;
        Ok(self.plan(tree, support::running()).result?)
    }

    /// Makes the page `notes/late.md` and a row to it in the index of
    /// `notes`, as a run that comes after a walk finds them.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a page and a row of the tree it builds"
    )]
    fn late_row(&self) -> TestResult {
        fs::write(self.path("notes/late.md"), "---\nname: late\n---\n")?;
        let index = self.path("notes/_index.md");
        let text = fs::read_to_string(&index)?;
        fs::write(
            &index,
            text.replacen("\n\n***\n", "\n\n[[notes/late|late]]: Late.\n\n***\n", 1),
        )?;
        Ok(())
    }

    /// Plans the wiki and writes each file the plan changes, until a plan
    /// changes none.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fn converge(&self) -> TestResult {
        for _ in 0..3 {
            let plan = self.plan_whole()?;
            let changes: Vec<(String, String)> = plan
                .changes()
                .map(|(path, kept)| (path.as_str().to_owned(), kept.text().to_owned()))
                .collect();
            if changes.is_empty() {
                return Ok(());
            }
            for (path, text) in changes {
                fs::write(self.path(&path), text)?;
            }
        }
        anyhow::bail!("the wiki should converge in three plans")
    }
}

/// Returns the lines of the notices of `plan`.
fn lines(plan: &Plan) -> Vec<String> {
    plan.notices().iter().map(Notice::description).collect()
}

/// Returns the paths of the files `plan` would write.
fn changed(plan: &Plan) -> Vec<String> {
    plan.changes()
        .map(|(path, _)| path.as_str().to_owned())
        .collect()
}

/// Returns the paths of every file of `plan`.
fn planned(plan: &Plan) -> Vec<String> {
    plan.files()
        .map(|(_, path)| path.as_str().to_owned())
        .collect()
}

/// Checks that a walked folder replaced by a file or a link before the plan
/// is never planned through: it plans as absent, its walked subtree with
/// it, and the same run prunes the parent's row.
#[test_case(FLAT, "file" ; "flat file")]
#[test_case(FLAT, "symlink" ; "flat symlink")]
#[test_case(NESTED, "file" ; "nested file")]
#[test_case(NESTED, "symlink" ; "nested symlink")]
fn update_survives_folder_replaced_after_walk(
    folders: &[(&str, &[&str])],
    replacement: &str,
) -> TestResult {
    let sandbox = Sandbox::new(folders)?;
    let tree = sandbox.walk()?;
    let doomed = sandbox.path("doomed");
    fs::remove_dir_all(&doomed)?;
    if replacement == "file" {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the file that takes a folder's place"
        )]
        fs::write(&doomed, "raw\n")?;
    } else {
        unix::fs::symlink(sandbox.path("notes"), &doomed)?;
    }
    let plan = sandbox.plan(tree, support::running()).result?;
    assert!(
        lines(&plan)
            .iter()
            .any(|line| line.starts_with("Pruned link: [[doomed/_index|doomed/]]")),
        "{:?}",
        lines(&plan)
    );
    assert!(planned(&plan).iter().all(|path| !path.contains("doomed")));
    assert_eq!(changed(&plan), ["_index.md"]);
    Ok(())
}

/// Checks that a page deleted after the walk lists it, before the page
/// pass reads it or as its read begins, plans as absent, and that the same
/// run prunes its row: the engine reads a page once, so either delete lands
/// before that read.
#[test]
fn update_survives_page_deleted_mid_page_pass() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "doomed"])])?;
    let tree = sandbox.walk()?;
    fs::remove_file(sandbox.path("notes/doomed.md"))?;
    let plan = sandbox.plan(tree, support::running()).result?;
    assert_eq!(
        lines(&plan),
        ["Pruned link: [[notes/doomed|doomed]] from notes/_index.md"]
    );
    assert_eq!(changed(&plan), ["notes/_index.md"]);
    Ok(())
}

/// Checks that a page deleted after the page pass, as the index pass reads
/// it, keeps its row in this run, which reads its desc as absent, and that
/// the next run prunes it.
#[test]
fn update_survives_page_deleted_mid_plan() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["doomed", "readme"])])?;
    let tree = plan::judge(&sandbox.root, sandbox.walk()?);
    let context = support::running();
    let listed = Listed::default();
    let pages = plan::stage_pages(&sandbox.root, &tree, NOW, false, &listed, context)?;
    let drafts = plan::stage_index_blocks(&sandbox.root, &tree, NOW, false, context)?;
    fs::remove_file(sandbox.path("notes/doomed.md"))?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let indexes = plan::stage_index_rows(
        &sandbox.root,
        &tree,
        &pages,
        drafts,
        NOW,
        &settings,
        &listed,
        context,
    )?;
    let mut listing = sandbox.listing(&settings);
    let plan = plan::finish(&mut listing, NOW.to_owned(), pages, indexes, context).result?;
    assert!(lines(&plan).is_empty(), "{:?}", lines(&plan));
    assert!(changed(&plan).is_empty());
    let plan = sandbox.plan_whole()?;
    assert_eq!(
        lines(&plan),
        ["Pruned link: [[notes/doomed|doomed]] from notes/_index.md"]
    );
    Ok(())
}

/// Checks that the pass fails the plan at a pruned row whose cause git cannot
/// be asked: a run asked to stop as it asks returns the interrupt, and a
/// `git` that cannot be started the walk's failure. The row is to a page
/// made after the walk, which the walk's listing does not hold, so the row
/// is pruned and git is asked whether it ignores the page.
#[test_case(true ; "stopped")]
#[test_case(false ; "git that cannot start")]
fn a_pruned_rows_cause_that_cannot_be_asked_fails_the_plan(stopped: bool) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let tree = plan::judge(&sandbox.root, sandbox.walk()?);
    sandbox.late_row()?;
    let context = support::running();
    let listed = Listed::default();
    let pages = plan::stage_pages(&sandbox.root, &tree, NOW, false, &listed, context)?;
    let drafts = plan::stage_index_blocks(&sandbox.root, &tree, NOW, false, context)?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let indexes = plan::stage_index_rows(
        &sandbox.root,
        &tree,
        &pages,
        drafts,
        NOW,
        &settings,
        &listed,
        context,
    )?;
    // A `git` on the path that may not be run is found, but cannot start.
    let bin = sandbox
        .root
        .parent()
        .ok_or_else(|| anyhow::anyhow!("the root is in a folder"))?
        .join("bin");
    fs::create_dir_all(&bin)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a `git` no one may run"
    )]
    fs::write(bin.join("git"), "#!/bin/sh\n")?;
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o644))?;
    let unstartable = Git::new([(OsString::from("PATH"), bin.into_os_string())]);
    let (git, context) = if stopped {
        (&sandbox.git, Context::new(&STOPPED))
    } else {
        (&unstartable, context)
    };
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Settings(&settings),
        git,
    );
    let failed = plan::finish(&mut listing, NOW.to_owned(), pages, indexes, context).result;
    match failed {
        Err(PlanError::Interrupted(_)) if stopped => {}
        Err(PlanError::Walk(_)) if !stopped => {}
        other => anyhow::bail!("{other:?} should be the failure to ask git"),
    }
    Ok(())
}

/// Checks that a walked page replaced by a link or a folder before the plan
/// reads it is never planned through: it plans as absent, the same run
/// prunes its row, and a link is named as the cause.
#[test_case("symlink" ; "symlink")]
#[test_case("directory" ; "directory")]
fn update_survives_page_replaced_after_walk(replacement: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"])])?;
    let secret = sandbox
        .root
        .parent()
        .ok_or_else(|| anyhow::anyhow!("the root is in a folder"))?
        .join("secret.md");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes a page outside the wiki"
    )]
    fs::write(&secret, "# secret\n\nTOP SECRET\n")?;
    let tree = sandbox.walk()?;
    let page = sandbox.path("notes/alpha.md");
    fs::remove_file(&page)?;
    if replacement == "symlink" {
        unix::fs::symlink(&secret, &page)?;
    } else {
        fs::create_dir(&page)?;
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes a page in the folder that takes a page's place"
        )]
        fs::write(page.join("late.md"), "# late\n\nLate.\n")?;
    }
    let plan = sandbox.plan(tree, support::running()).result?;
    let mut expected = Vec::new();
    if replacement == "symlink" {
        expected.push(
            "Link targets a symlink: [[notes/alpha|alpha]] in notes/_index.md (symlinked files are not indexed)",
        );
    }
    expected.push("Pruned link: [[notes/alpha|alpha]] from notes/_index.md");
    assert_eq!(lines(&plan), expected);
    assert!(planned(&plan).iter().all(|path| !path.contains("alpha")));
    assert_eq!(fs::read(&secret)?, b"# secret\n\nTOP SECRET\n");
    Ok(())
}

/// Checks that a root replaced by a file or a link to another wiki before
/// the plan is never planned or read through: the plan holds no file.
#[test_case("file" ; "file")]
#[test_case("symlink" ; "symlink")]
fn update_survives_root_replaced_after_walk(replacement: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let other = Sandbox::new(&[("notes", &["alpha"])])?;
    let tree = sandbox.walk()?;
    fs::remove_dir_all(&sandbox.root)?;
    if replacement == "file" {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the file that takes the root's place"
        )]
        fs::write(&sandbox.root, "raw\n")?;
    } else {
        unix::fs::symlink(&other.root, &sandbox.root)?;
    }
    let plan = sandbox.plan(tree, support::running()).result?;
    assert!(planned(&plan).is_empty());
    assert!(lines(&plan).is_empty());
    Ok(())
}

/// Checks that a walked folder deleted before the plan is judged gone: it
/// is planned as absent, and its row is pruned from its parent in the same
/// run.
#[test]
fn a_folder_deleted_before_the_plan_is_pruned_in_the_same_run() -> TestResult {
    let sandbox = Sandbox::new(&[("doomed", &["gone"]), ("notes", &["alpha"])])?;
    let tree = sandbox.walk()?;
    fs::remove_dir_all(sandbox.path("doomed"))?;
    let plan = sandbox.plan(tree, support::running()).result?;
    assert_eq!(
        lines(&plan),
        ["Pruned link: [[doomed/_index|doomed/]] from _index.md"]
    );
    assert!(planned(&plan).iter().all(|path| !path.contains("doomed")));
    Ok(())
}

/// Checks that a folder deleted after the page pass, as the index pass
/// reads its index, never fails the plan: the engine lists a folder once,
/// in the walk, so this run plans a fresh index for it from that listing,
/// with a row for the page stage A planned, and keeps its parent's row, and
/// the next run prunes the row (D8).
#[test]
fn update_survives_folder_deleted_mid_index_read() -> TestResult {
    let sandbox = Sandbox::new(&[("doomed", &["gone"]), ("notes", &["alpha"])])?;
    let tree = plan::judge(&sandbox.root, sandbox.walk()?);
    let context = support::running();
    let listed = Listed::default();
    let pages = plan::stage_pages(&sandbox.root, &tree, NOW, false, &listed, context)?;
    fs::remove_dir_all(sandbox.path("doomed"))?;
    let drafts = plan::stage_index_blocks(&sandbox.root, &tree, NOW, false, context)?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let indexes = plan::stage_index_rows(
        &sandbox.root,
        &tree,
        &pages,
        drafts,
        NOW,
        &settings,
        &listed,
        context,
    )?;
    let mut listing = sandbox.listing(&settings);
    let plan = plan::finish(&mut listing, NOW.to_owned(), pages, indexes, context).result?;
    assert_eq!(
        lines(&plan),
        [
            "New index: doomed/_index.md (fill in its desc)",
            "New link: [[doomed/gone|gone]] in doomed/_index.md",
        ]
    );
    assert_eq!(changed(&plan), ["doomed/_index.md"]);
    let plan = sandbox.plan_whole()?;
    assert_eq!(
        lines(&plan),
        ["Pruned link: [[doomed/_index|doomed/]] from _index.md"]
    );
    Ok(())
}

/// Checks that a walked folder made unreadable before the plan fails it at
/// the read of the folder's index, named by its path, as Python words the
/// error, and that its pages plan as absent before it.
#[test_case(LEAF ; "leaf")]
#[test_case(UNREADABLE_NESTED ; "nested")]
fn update_fails_on_folder_unreadable_before_plan(folders: &[(&str, &[&str])]) -> TestResult {
    let sandbox = Sandbox::new(folders)?;
    let tree = sandbox.walk()?;
    let sub = sandbox.path("core/sub");
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o000))?;
    let failed = sandbox.plan(tree, support::running()).result;
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o700))?;
    match failed {
        Err(PlanError::Read(error @ ReadError::Os { .. })) => {
            let index = sandbox.path("core/sub/_index.md");
            assert_eq!(
                error.to_string(),
                format!("[Errno 13] Permission denied: '{}'", index.display())
            );
        }
        other => anyhow::bail!("{other:?} should be the read's failure"),
    }
    assert!(sandbox.plan_whole()?.changes().next().is_none());
    Ok(())
}

/// Checks that a wiki whose indexes are all deleted plans each again, deepest
/// first, each announced and with a row for each of its entries, and that
/// one thread and four plan the same files, texts and notices.
#[test]
fn the_plan_does_not_turn_on_the_size_of_the_pool() -> TestResult {
    let folders: Vec<(String, Vec<String>)> = (0..12)
        .map(|number| {
            let pages = (0..6).map(|page| format!("p{page}")).collect();
            (format!("f{number:02}"), pages)
        })
        .collect();
    let folders: Vec<(&str, Vec<&str>)> = folders
        .iter()
        .map(|(folder, pages)| (folder.as_str(), pages.iter().map(String::as_str).collect()))
        .collect();
    let folders: Vec<(&str, &[&str])> = folders
        .iter()
        .map(|(folder, pages)| (*folder, pages.as_slice()))
        .collect();
    let sandbox = Sandbox::new(&folders)?;
    for (folder, _) in &folders {
        fs::remove_file(sandbox.path(&format!("{folder}/_index.md")))?;
    }
    fs::remove_file(sandbox.path("_index.md"))?;
    let mut answers = Vec::new();
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?;
        let plan = pool.install(|| sandbox.plan_whole())?;
        let texts: Vec<(String, Option<String>)> = plan
            .files()
            .map(|(position, path)| {
                let text = plan.kept(position).map(|kept| kept.text().to_owned());
                (path.as_str().to_owned(), text)
            })
            .collect();
        answers.push((texts, lines(&plan)));
    }
    assert_eq!(answers[0], answers[1]);
    let (texts, notices) = &answers[0];
    let indexes: Vec<&str> = texts
        .iter()
        .map(|(path, _)| path.as_str())
        .filter(|path| path.ends_with("_index.md"))
        .collect();
    assert_eq!(indexes.first(), Some(&"f11/_index.md"));
    assert_eq!(indexes.last(), Some(&"_index.md"));
    assert_eq!(indexes.len(), folders.len() + 1);
    let created = notices
        .iter()
        .filter(|line| line.starts_with("New index: "))
        .count();
    assert_eq!(created, folders.len() + 1);
    let root = texts
        .last()
        .and_then(|(_, text)| text.as_deref())
        .ok_or_else(|| anyhow::anyhow!("the root's index is planned"))?;
    assert!(root.contains("[[f00/_index|f00/]]: ...\n"), "{root}");
    Ok(())
}

/// Checks that the plan reports v1's first failure: a page's before any
/// index's, and the deepest index's before its parent's, whichever thread
/// meets one first.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn the_plan_reports_the_first_failure_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"]), ("notes/deep", &["beta"])])?;
    let marked = "---\n\u{feff}\u{feff}\u{feff}\nname: n\n---\n";
    fs::write(sandbox.path("_index.md"), b"\xff")?;
    fs::write(sandbox.path("notes/deep/_index.md"), marked)?;
    for threads in [1, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?;
        let failed = pool.install(|| {
            let tree = sandbox.walk()?;
            Ok::<_, anyhow::Error>(sandbox.plan(tree, support::running()).result)
        })?;
        match failed {
            Err(PlanError::Index(error @ PlanPageError::NoKeyLine { .. })) => {
                assert_eq!(error.to_string(), "list index out of range");
            }
            other => anyhow::bail!("{other:?} should be the deepest index's failure"),
        }
    }
    fs::write(sandbox.path("notes/alpha.md"), b"\xff")?;
    match sandbox.plan(sandbox.walk()?, support::running()).result {
        Err(PlanError::Read(error @ ReadError::Decode { .. })) => {
            assert_eq!(
                error.to_string(),
                "notes/alpha.md: not valid UTF-8 at byte 0; re-save the file as UTF-8"
            );
        }
        other => anyhow::bail!("{other:?} should be the page's failure"),
    }
    Ok(())
}

/// Checks that a row whose folder's index is a link out of the root keeps
/// its own desc, though its label takes the category the file there gives,
/// as v1 reads the planned text of that index and checks only the desc's
/// page against the root.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the file outside the wiki that a link leads to"
)]
fn a_row_whose_index_leads_out_of_the_root_keeps_its_desc() -> TestResult {
    let sandbox = Sandbox::new(&[("ext", &["p"])])?;
    let outside = sandbox
        .root
        .parent()
        .ok_or_else(|| anyhow::anyhow!("the root is in a folder"))?
        .join("outside.md");
    fs::write(
        &outside,
        "---\nname: outside\ndesc: Outside.\ncategory: far\n---\n",
    )?;
    let index = sandbox.path("ext/_index.md");
    fs::remove_file(&index)?;
    unix::fs::symlink(&outside, &index)?;
    let plan = sandbox.plan_whole()?;
    let root = plan
        .changes()
        .find(|(path, _)| path.as_str() == "_index.md")
        .map(|(_, kept)| kept.text().to_owned())
        .ok_or_else(|| anyhow::anyhow!("the root's index changes"))?;
    assert!(
        root.contains("[[ext/_index|[far] ext/]]: The ext section.\n"),
        "{root}"
    );
    Ok(())
}

/// Checks that a plan from a folder below a link out of the root keeps a
/// row's own desc, as v1 resolves the row's page whole and finds it outside
/// the root, though no file on the way but the folder above the walk is a
/// link.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files outside the wiki that a link leads to"
)]
fn a_plan_below_a_link_out_of_the_root_keeps_its_rows_descs() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let outside = sandbox
        .root
        .parent()
        .ok_or_else(|| anyhow::anyhow!("the root is in a folder"))?
        .join("outside");
    fs::create_dir_all(outside.join("area"))?;
    fs::write(
        outside.join("area/page.md"),
        "---\nname: page\ndesc: Outside.\n---\n",
    )?;
    fs::write(
        outside.join("area/_index.md"),
        "---\nname: area\n---\n\n# area\n\n[[out/area/page|page]]: Kept.\n\n***\n",
    )?;
    unix::fs::symlink(&outside, sandbox.path("out"))?;
    let settings = Settings::new(sandbox.root.clone(), Vec::new());
    let mut listing = sandbox.listing(&settings);
    let context = support::running();
    let scope = RelativePath::new("out/area")?;
    let tree = listing.walk(&scope, context).result?;
    let plan = plan::plan(
        &mut listing,
        &settings,
        tree,
        NOW.to_owned(),
        false,
        &Listed::default(),
        context,
    )
    .result?;
    assert!(lines(&plan).is_empty(), "{:?}", lines(&plan));
    let index = plan
        .changes()
        .find(|(path, _)| path.as_str() == "out/area/_index.md")
        .map(|(_, kept)| kept.text().to_owned())
        .ok_or_else(|| anyhow::anyhow!("the index below the link changes"))?;
    assert!(index.contains("[[out/area/page|page]]: Kept.\n"), "{index}");
    Ok(())
}

/// Checks that where titles are required an index with an authored title
/// keeps it, and takes it for its heading, while one with none is given the
/// placeholder.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the index it plans"
)]
fn a_required_title_is_seeded_only_where_none_is_authored() -> TestResult {
    let sandbox = Sandbox::new(&[("titled", &["p"]), ("bare", &["q"])])?;
    fs::write(
        sandbox.path("titled/_index.md"),
        "---\nname: titled\ntitle: Mine\ndesc: The titled section.\ncreated: c\nupdated: u\n---\n\n# titled\n\n***\n",
    )?;
    let tree = sandbox.walk()?;
    let plan = sandbox.plan_titled(tree, true, support::running()).result?;
    let text = |name: &str| {
        plan.changes()
            .find(|(path, _)| path.as_str() == name)
            .map(|(_, kept)| kept.text().to_owned())
            .ok_or_else(|| anyhow::anyhow!("{name} changes"))
    };
    let titled = text("titled/_index.md")?;
    assert!(
        titled.starts_with("---\nname: titled\ntitle: Mine\n"),
        "{titled}"
    );
    assert!(titled.contains("\n# Mine\n"), "{titled}");
    let bare = text("bare/_index.md")?;
    assert!(bare.starts_with("---\nname: bare\ntitle: null\n"), "{bare}");
    Ok(())
}

/// Checks that an index lists the parent's row, then each row with a
/// category, by its category and then its name, then the rest by their
/// labels, as v1's `_sort_links` orders them on the same tree.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the categories of the pages it plans"
)]
fn an_index_lists_its_rows_by_category_and_then_name() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["a", "b", "c", "d"])])?;
    for (page, category) in [("a", "zeta"), ("c", "alpha"), ("d", "alpha")] {
        fs::write(
            sandbox.path(&format!("notes/{page}.md")),
            format!(
                "---\nname: {page}\ndesc: The {page} page.\ncategory: {category}\n---\n\n# {page}\n\nContent for {page}.\n"
            ),
        )?;
    }
    let plan = sandbox.plan_whole()?;
    let index = plan
        .changes()
        .find(|(path, _)| path.as_str() == "notes/_index.md")
        .map(|(_, kept)| kept.text().to_owned())
        .ok_or_else(|| anyhow::anyhow!("the index of notes changes"))?;
    let rows: Vec<&str> = index
        .lines()
        .filter(|line| line.starts_with("[["))
        .collect();
    assert_eq!(
        rows,
        [
            "[[_index|..]]",
            "[[notes/c|[alpha] c]]: The c page.",
            "[[notes/d|[alpha] d]]: The d page.",
            "[[notes/a|[zeta] a]]: The a page.",
            "[[notes/b|b]]: The b page.",
        ]
    );
    Ok(())
}

/// Checks that a root folder whose name is not UTF-8, and whose index gives
/// no name, fails the plan at its index, where the wiki takes its name from
/// the folder (D13): only a Linux file system holds such a name.
#[cfg(target_os = "linux")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made and writes the files of its tree"
)]
fn a_root_whose_name_is_not_utf8_fails_the_plan() -> TestResult {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard
        .path()
        .canonicalize()?
        .join(OsStr::from_bytes(b"caf\xe9"));
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(root.join("p.md"), "---\nname: p\n---\n")?;
    let git = support::git();
    let settings = Settings::new(root.clone(), Vec::new());
    let mut listing = Listing::new(root, PatternSource::Settings(&settings), &git);
    let context = support::running();
    let tree = listing.walk(&RelativePath::root(), context).result?;
    let failed = plan::plan(
        &mut listing,
        &settings,
        tree,
        NOW.to_owned(),
        false,
        &Listed::default(),
        context,
    )
    .result;
    match failed {
        Err(PlanError::RootName(error)) => assert!(
            error.to_string().ends_with(
                ": the name of the wiki's folder is not valid UTF-8 at byte 3; rename it in UTF-8"
            ),
            "{error}"
        ),
        other => anyhow::bail!("{other:?} should be the root's name"),
    }
    Ok(())
}

/// Checks that a run asked to stop plans nothing and returns the interrupt.
#[test]
fn a_stopped_run_plans_nothing() -> TestResult {
    let sandbox = Sandbox::new(FLAT)?;
    let tree = sandbox.walk()?;
    let stopped = sandbox.plan(tree, Context::new(&STOPPED)).result;
    assert!(matches!(stopped, Err(PlanError::Interrupted(_))));
    Ok(())
}
