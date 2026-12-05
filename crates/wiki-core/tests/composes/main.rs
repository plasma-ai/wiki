//! The count of composes of a plan, in a binary of its own: the count is
//! the process's, so no other test may compose a block beside it.

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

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

/// The stamp of the test's run.
const NOW: &str = "2026-01-02T03:04:05Z";

/// The folders of the test's tree, each with the pages of [`PAGES`].
const FOLDERS: &[&str] = &["core", "core/store", "notes", "notes/deep"];

/// The pages of each folder: one with a category and a desc of two lines,
/// one whose desc the index's row holds wrapped otherwise, one stamped with
/// the run's own stamp, and a file that is no page.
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
/// of each file once: the block as read, and the block as a write leaves
/// it, which is one text where the write's stamp is the one the block
/// holds. Every other read of a block, the fields an index reads of each
/// file in its folder among them, takes what was composed already.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made, finds git on its own `PATH`, and writes the files of its tree"
)]
fn a_converged_tree_composes_each_distinct_text_once() -> anyhow::Result<()> {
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
        let plan = planned(&root, &git)?;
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
    let before = Block::compose_count();
    let plan = planned(&root, &git)?;
    let composed = Block::compose_count() - before;
    assert!(plan.changes().next().is_none());
    let mut distinct = 0;
    for (_, path) in plan.files() {
        let text = fs::read_to_string(root.join(path.as_str()))?;
        let (block, _) = wiki_format::parse_page(&text);
        let block = block.ok_or_else(|| anyhow::anyhow!("{path} holds a block"))?;
        let written = block.restamp_updated(NOW)?;
        let texts: HashSet<&str> = [block.as_str(), written.as_str()].into_iter().collect();
        distinct += texts.len();
    }
    assert_eq!(plan.files().count(), FOLDERS.len() * 3 + FOLDERS.len() + 1);
    assert_eq!(composed, u64::try_from(distinct)?);
    Ok(())
}

/// Plans the wiki at `root` whole, as it stands.
fn planned(root: &Path, git: &Git) -> anyhow::Result<Plan> {
    let settings = Settings::new(root.to_path_buf(), Vec::new());
    let mut listing = Listing::new(root.to_path_buf(), PatternSource::Settings(&settings), git);
    let context = Context::new(&RUNNING);
    let tree = listing.walk(&RelativePath::root(), context).result?;
    let plan = plan::plan(
        &mut listing,
        &settings,
        tree,
        NOW.to_owned(),
        false,
        &Listed::default(),
        context,
    );
    Ok(plan.result?)
}
