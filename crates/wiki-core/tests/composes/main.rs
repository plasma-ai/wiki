//! The count of composes of a plan, in a binary of its own: the count is
//! the process's, so no other test may compose a block beside it.

#![forbid(unsafe_code)]

use std::env;
use std::ffi::OsString;
use std::fs;
use std::iter;
use std::path::Path;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;

use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::git::Git;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::Plan;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_format::Block;

/// The flag of a run that is never asked to stop.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Held by each case for its whole run, so no two compose at once where
/// the cases share a process.
static SERIAL: Mutex<()> = Mutex::new(());

/// The stamp of the test's run.
const NOW: &str = "2026-01-02T03:04:05Z";

/// A stamp before the test's run.
const BEFORE: &str = "2025-01-01T00:00:00Z";

/// The folders of the test's tree, each with the pages of [`PAGES`].
const FOLDERS: &[&str] = &["core", "core/store", "notes", "notes/deep"];

/// The pages of each folder: one with a category and a desc of two lines
/// and one with a desc of one line, each stamped before the run, one
/// stamped with the run's own stamp, and a file that is no page.
const PAGES: &[(&str, &str)] = &[
    (
        "alpha.md",
        "---\nname: {folder}/alpha\ndesc: |-\n  The alpha page,\n  on two lines.\ncategory: store\ncreated: 2025-01-01T00:00:00Z\nupdated: 2025-01-01T00:00:00Z\n---\n\n# {folder}/alpha\n\nText.\n",
    ),
    (
        "beta.md",
        "---\nname: {folder}/beta\ndesc: The beta page.\ncreated: 2025-01-01T00:00:00Z\nupdated: 2025-01-01T00:00:00Z\n---\n\n# {folder}/beta\n\nText.\n",
    ),
    (
        "now.md",
        "---\nname: {folder}/now\ndesc: Stamped now.\ncreated: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n# {folder}/now\n\nText.\n",
    ),
    ("data.csv", "a,b\n"),
];

/// Checks that a plan of a converged tree composes each distinct block text
/// of each file once. A file stamped before the run composes its block as
/// read and as a write leaves it, `before` texts, and one stamped with the
/// run's stamp, where the two are one, `by_run`. Where titles are required,
/// the repair drops the placeholder title and the seed writes it back to
/// the block as read, so a file stamped before the run composes the block
/// with no title and that block restamped too. Every other read of a block,
/// the fields an index reads of each file in its folder among them, takes
/// what was composed already. The indexes are those the plans that converge
/// the tree make, stamped with the run's stamp, or `aged` with an earlier
/// one, as the indexes of a wiki are.
#[test_case(false, false, 2, 1 ; "indexes stamped by the run")]
#[test_case(false, true, 2, 1 ; "indexes stamped before the run")]
#[test_case(true, false, 4, 2 ; "titles required, indexes stamped by the run")]
#[test_case(true, true, 4, 2 ; "titles required, indexes stamped before the run")]
fn a_converged_tree_composes_each_distinct_text_once(
    titles_required: bool,
    aged: bool,
    before: u64,
    by_run: u64,
) -> anyhow::Result<()> {
    let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    let (composed, files) = composed(titles_required, aged)?;
    let indexes = FOLDERS.len() + 1;
    assert_eq!(files, FOLDERS.len() * 3 + indexes);
    let pages = u64::try_from(FOLDERS.len())? * (2 * before + by_run);
    let indexes = u64::try_from(indexes)? * if aged { before } else { by_run };
    assert_eq!(composed, pages + indexes);
    Ok(())
}

/// Builds the test's tree, plans it and writes what each plan changes until
/// one changes nothing, stamps each index before the run where `aged` says
/// so, and returns how many blocks one plan of the tree then composes and
/// how many files the plan holds, where `titles_required` says whether
/// every file needs a title.
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made, finds git on its own `PATH`, and writes the files of its tree"
)]
fn composed(titles_required: bool, aged: bool) -> anyhow::Result<(u64, usize)> {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().canonicalize()?.join("wiki");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    for folder in FOLDERS {
        fs::create_dir_all(root.join(folder))?;
        for (name, text) in PAGES {
            fs::write(
                root.join(folder).join(name),
                text.replace("{folder}", folder),
            )?;
        }
    }
    let git = Git::new([(
        OsString::from("PATH"),
        env::var_os("PATH").unwrap_or_default(),
    )]);
    // Converge the tree: write what each plan changes until one changes
    // nothing.
    let mut converged = false;
    for _ in 0..3 {
        let plan = planned(&root, &git, titles_required)?;
        let changes: Vec<(String, String)> = plan
            .changes()
            .map(|(path, kept)| (path.as_str().to_owned(), kept.text().to_owned()))
            .collect();
        if changes.is_empty() {
            converged = true;
            break;
        }
        for (path, text) in changes {
            fs::write(root.join(path), text)?;
        }
    }
    assert!(converged, "the tree should converge in three plans");
    // Stamp each index before the run, which a plan keeps as it reads it.
    if aged {
        let indexes = iter::once("_index.md".to_owned())
            .chain(FOLDERS.iter().map(|folder| format!("{folder}/_index.md")));
        for index in indexes {
            let path = root.join(&index);
            let text = fs::read_to_string(&path)?;
            let stamped = format!("updated: {NOW}\n");
            assert!(text.contains(&stamped), "{index} holds the run's stamp");
            fs::write(
                &path,
                text.replace(&stamped, &format!("updated: {BEFORE}\n")),
            )?;
        }
    }
    let before = Block::compose_count();
    let plan = planned(&root, &git, titles_required)?;
    let composed = Block::compose_count() - before;
    assert!(plan.changes().next().is_none());
    Ok((composed, plan.files().count()))
}

/// Plans the wiki at `root` whole, as it stands, where `titles_required`
/// says whether every file needs a title.
fn planned(root: &Path, git: &Git, titles_required: bool) -> anyhow::Result<Plan> {
    let settings = Settings::new(root.to_path_buf(), Vec::new());
    let mut listing = Listing::new(root.to_path_buf(), PatternSource::Settings(&settings), git);
    let context = Context::new(&RUNNING);
    let tree = listing.walk(&RelativePath::root(), context).result?;
    let plan = plan::plan(
        &mut listing,
        &settings,
        tree,
        NOW.to_owned(),
        titles_required,
        &Listed::default(),
        context,
    );
    Ok(plan.result?)
}
