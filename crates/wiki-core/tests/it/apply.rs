//! Tests for the writer of a plan: what it writes and stamps, in what
//! order, and what it leaves as it is.
//!
//! What a write leaves of a tree is held to v1's by the v1 comparison. These
//! tests pin what a command cannot show: a tree changed between the plan
//! and the write, at the seam between the two, and v1's own test of that
//! under its name less `test_`; a write that fails or is asked to stop; and
//! the file the writer never reads again.

use std::fs;
use std::fs::File;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::apply;
use wiki_core::apply::ApplyError;
use wiki_core::filesystem::WriteAtomicError;
use wiki_core::git::Git;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::Plan;
use wiki_core::read::ReadError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

/// The flag of a run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The stamp every file of a test's wiki is written with.
const BUILT: &str = "2026-01-02T03:04:05Z";

/// The stamp of a test's plan, and so of each write that changes a text.
const NOW: &str = "2026-02-03T04:05:06Z";

/// A temporary folder that holds a test's wiki, and the home directory its
/// git reads.
struct Sandbox {
    _guard: TempDir,
    /// The wiki's root, `wiki` below the folder.
    root: PathBuf,
    /// How a run runs git.
    git: Git,
}

impl Sandbox {
    /// Makes a sandbox whose wiki holds a folder for each of `folders`, with
    /// its pages, each file with a desc and stamped [`BUILT`], and plans and
    /// writes it until a plan changes nothing.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made, and writes the files of its tree"
    )]
    fn new(folders: &[(&str, &[&str])]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        let root = top.join("wiki");
        fs::create_dir_all(top.join("home"))?;
        fs::create_dir_all(root.join(".wiki"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        fs::write(
            root.join("_index.md"),
            format!(
                "---\nname: root\ndesc: The root wiki.\nupdated: {BUILT}\n---\n\n# root\n\n***\n\nRoot overview.\n"
            ),
        )?;
        for (folder, pages) in folders {
            fs::create_dir_all(root.join(folder))?;
            fs::write(
                root.join(folder).join("_index.md"),
                format!(
                    "---\nname: {folder}\ndesc: The {folder} section.\nupdated: {BUILT}\n---\n\n# {folder}\n\n***\n\nOverview of {folder}.\n"
                ),
            )?;
            for page in *pages {
                fs::write(
                    root.join(folder).join(format!("{page}.md")),
                    page_text(page),
                )?;
            }
        }
        let git = Git::new(support::vars(&top.join("home"), support::path()));
        let sandbox = Self {
            _guard: guard,
            root,
            git,
        };
        for _ in 0..2 {
            sandbox.write(&sandbox.plan(BUILT)?).result?;
        }
        anyhow::ensure!(
            changed(&sandbox.plan(BUILT)?).is_empty(),
            "the wiki should converge in two writes"
        );
        Ok(sandbox)
    }

    /// Returns the path of `relative` below the root.
    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Returns the path of the file `name` beside the root, outside the
    /// wiki.
    fn outside(&self, name: &str) -> PathBuf {
        self.root.with_file_name(name)
    }

    /// Walks the wiki from its root and plans it under the stamp `now`.
    fn plan(&self, now: &str) -> TestResult<Plan> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        let tree = listing
            .walk(&RelativePath::root(), support::running())
            .result?;
        let planned = plan::plan(
            &mut listing,
            &settings,
            tree,
            now.to_owned(),
            false,
            &Listed::default(),
            support::running(),
        );
        Ok(planned.result?)
    }

    /// Writes `plan`, under a run that is never asked to stop.
    fn write(&self, plan: &Plan) -> Run<Vec<RelativePath>, ApplyError> {
        apply::apply(&self.root, plan, support::running())
    }

    /// Returns the text of the file `relative` holds.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test reads a file of its tree as the bytes it holds"
    )]
    fn text(&self, relative: &str) -> TestResult<String> {
        Ok(fs::read_to_string(self.path(relative))?)
    }

    /// Gives the page `relative` a name that is not its own and the desc
    /// `desc`, so a plan changes the page and the row of its folder's
    /// index.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test edits a file of the tree it builds"
    )]
    fn unsettle(&self, relative: &str, desc: &str) -> TestResult {
        let text = self.text(relative)?;
        let name = text
            .split('\n')
            .find(|line| line.starts_with("name: "))
            .ok_or_else(|| anyhow::anyhow!("{relative} should hold a name"))?;
        let text = text.replacen(name, "name: misnamed", 1).replacen(
            "desc: The ",
            &format!("desc: {desc} "),
            1,
        );
        fs::write(self.path(relative), text)?;
        Ok(())
    }

    /// Returns each name below the root that opens with a dot, but for the
    /// wiki's own folder: a temporary file a write left behind.
    fn leftovers(&self) -> TestResult<Vec<PathBuf>> {
        let mut found = Vec::new();
        let mut folders = vec![self.root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(&folder)? {
                let entry = entry?;
                let name = entry.file_name();
                if name == ".wiki" {
                    continue;
                }
                if name.as_encoded_bytes().starts_with(b".") {
                    found.push(entry.path());
                }
                if entry.file_type()?.is_dir() {
                    folders.push(entry.path());
                }
            }
        }
        Ok(found)
    }
}

/// Returns the text of the page `page`, with a desc and stamped [`BUILT`].
fn page_text(page: &str) -> String {
    format!(
        "---\nname: {page}\ndesc: The {page} page.\nupdated: {BUILT}\n---\n\n# {page}\n\nContent for {page}.\n"
    )
}

/// Returns the paths of `paths`, as text.
fn texts(paths: &[RelativePath]) -> Vec<&str> {
    paths.iter().map(RelativePath::as_str).collect()
}

/// Returns the files `plan` would change.
fn changed(plan: &Plan) -> Vec<&str> {
    plan.changes().map(|(path, _)| path.as_str()).collect()
}

/// Returns the lines of `notices`.
fn lines(notices: &[Notice]) -> Vec<String> {
    notices.iter().map(Notice::description).collect()
}

/// Sets the permission bits of `path` to `mode`.
fn set_mode(path: &Path, mode: u32) -> TestResult {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

/// Checks that a write lands every change of the plan in v1's order, the
/// pages and then the indexes, stamps each file it changes with the plan's
/// stamp and no other file, and leaves nothing for a second plan.
#[test]
fn a_write_lands_the_plan_in_v1_order_and_stamps_what_it_changes() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"]), ("tasks", &["gamma"])])?;
    sandbox.unsettle("tasks/gamma.md", "A changed")?;
    sandbox.unsettle("notes/beta.md", "Another changed")?;
    let plan = sandbox.plan(NOW)?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(
        texts(&result?),
        [
            "notes/beta.md",
            "tasks/gamma.md",
            "tasks/_index.md",
            "notes/_index.md"
        ]
    );
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    assert_eq!(
        sandbox.text("notes/beta.md")?,
        format!(
            "---\nname: notes/beta\ndesc: Another changed beta page.\ncreated: {BUILT}\nupdated: {NOW}\n---\n\n# notes/beta\n\nContent for beta.\n"
        )
    );
    for written in ["tasks/gamma.md", "tasks/_index.md", "notes/_index.md"] {
        let text = sandbox.text(written)?;
        assert!(text.contains(&format!("\nupdated: {NOW}\n")), "{text}");
    }
    for kept in ["notes/alpha.md", "_index.md"] {
        let text = sandbox.text(kept)?;
        assert!(text.contains(&format!("\nupdated: {BUILT}\n")), "{text}");
    }
    assert!(changed(&sandbox.plan(NOW)?).is_empty());
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a file edited between the plan and the write is left as the
/// edit left it and named by the notice, while the rest of the plan is
/// written, and that the next run plans from the edit and keeps it.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test edits a file of the tree it builds"
)]
fn update_preserves_concurrent_edit() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["readme", "other"])])?;
    sandbox.unsettle("notes/readme.md", "A changed")?;
    sandbox.unsettle("notes/other.md", "Another changed")?;
    let plan = sandbox.plan(NOW)?;
    let edited = sandbox.text("notes/readme.md")? + "\nConcurrent paragraph.\n";
    fs::write(sandbox.path("notes/readme.md"), &edited)?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["notes/other.md", "notes/_index.md"]);
    assert_eq!(
        lines(&notices),
        ["Skipping notes/readme.md: changed during update; re-run `wiki update`"]
    );
    assert_eq!(sandbox.text("notes/readme.md")?, edited);

    sandbox.write(&sandbox.plan(NOW)?).result?;
    let text = sandbox.text("notes/readme.md")?;
    assert!(text.contains("\nname: notes/readme\n"), "{text}");
    assert!(text.ends_with("\nConcurrent paragraph.\n"), "{text}");
    assert!(changed(&sandbox.plan(NOW)?).is_empty());
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a file another process gives the planned text between the
/// plan and the write is left as it is with no notice, though it is not
/// the text the plan read: the writer asks whether the file holds the
/// planned text before it asks whether the file changed.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a file of the tree it builds"
)]
fn an_edit_that_lands_on_the_planned_text_draws_no_notice() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let plan = sandbox.plan(NOW)?;
    let (_, kept) = plan
        .changes()
        .find(|(path, _)| path.as_str() == "notes/alpha.md")
        .ok_or_else(|| anyhow::anyhow!("the plan should change the page"))?;
    let planned = kept.text().to_owned();
    fs::write(sandbox.path("notes/alpha.md"), &planned)?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["notes/_index.md"]);
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    // The text holds the stamp the plan read, since nothing wrote it.
    assert_eq!(sandbox.text("notes/alpha.md")?, planned);
    assert!(
        planned.contains(&format!("\nupdated: {BUILT}\n")),
        "{planned}"
    );
    Ok(())
}

/// Checks that a file the plan changes nothing of is not read again: bytes
/// that are not UTF-8, which fail the read of any file the writer reads,
/// land in one between the plan and the write, and the write succeeds, says
/// nothing of the file and leaves the bytes.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a file of the tree it builds"
)]
fn a_file_with_nothing_pending_is_not_read_again() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "settled"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let plan = sandbox.plan(NOW)?;
    assert_eq!(changed(&plan), ["notes/alpha.md", "notes/_index.md"]);
    let edit = b"\xff\xfe not UTF-8\n";
    fs::write(sandbox.path("notes/settled.md"), edit)?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["notes/alpha.md", "notes/_index.md"]);
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    assert_eq!(fs::read(sandbox.path("notes/settled.md"))?, edit);
    Ok(())
}

/// Checks that a folder deleted between the plan and the write drops the
/// write of its fresh index, which neither makes the folder again nor
/// counts as written nor draws a notice, and that the next run prunes the
/// folder's row and leaves nothing to change.
#[test]
fn update_survives_folder_deleted_mid_write() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    fs::create_dir(sandbox.path("doomed"))?;
    let plan = sandbox.plan(NOW)?;
    assert_eq!(changed(&plan), ["doomed/_index.md", "_index.md"]);
    fs::remove_dir_all(sandbox.path("doomed"))?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["_index.md"]);
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    assert!(!sandbox.path("doomed").exists());

    assert_eq!(
        texts(&sandbox.write(&sandbox.plan(NOW)?).result?),
        ["_index.md"]
    );
    assert!(changed(&sandbox.plan(NOW)?).is_empty());
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a write of line ends alone is not stamped: a file whose
/// bytes hold carriage returns is written with none, under the stamp it
/// held.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a file of the tree it builds"
)]
fn a_write_of_line_ends_alone_is_not_stamped() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let settled = sandbox.text("notes/alpha.md")?;
    fs::write(
        sandbox.path("notes/alpha.md"),
        settled.replace('\n', "\r\n"),
    )?;
    let plan = sandbox.plan(NOW)?;

    assert_eq!(texts(&sandbox.write(&plan).result?), ["notes/alpha.md"]);
    assert_eq!(sandbox.text("notes/alpha.md")?, settled);
    Ok(())
}

/// Checks that a write that fails while its folder is there ends the run
/// with every file before it written, no file after it written, and no
/// temporary file left.
#[test]
fn a_write_that_fails_keeps_the_writes_before_it_and_makes_none_after() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"]), ("tasks", &["gamma"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    sandbox.unsettle("tasks/gamma.md", "Another changed")?;
    let plan = sandbox.plan(NOW)?;
    assert_eq!(
        changed(&plan),
        [
            "notes/alpha.md",
            "tasks/gamma.md",
            "tasks/_index.md",
            "notes/_index.md"
        ]
    );
    let unwritten: Vec<String> = ["tasks/gamma.md", "tasks/_index.md", "notes/_index.md"]
        .into_iter()
        .map(|file| sandbox.text(file))
        .collect::<TestResult<_>>()?;
    set_mode(&sandbox.path("tasks"), 0o555)?;

    let Run { result, notices } = sandbox.write(&plan);
    set_mode(&sandbox.path("tasks"), 0o755)?;
    assert!(
        matches!(result, Err(ApplyError::Write(WriteAtomicError::Os { .. }))),
        "{result:?}"
    );
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    let text = sandbox.text("notes/alpha.md")?;
    assert!(text.contains(&format!("\nupdated: {NOW}\n")), "{text}");
    for (file, before) in ["tasks/gamma.md", "tasks/_index.md", "notes/_index.md"]
        .into_iter()
        .zip(unwritten)
    {
        assert_eq!(sandbox.text(file)?, before, "{file}");
    }
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that bytes that are not UTF-8, in a file the writer reads again,
/// end the run with the file named, as v1 names it.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a file of the tree it builds"
)]
fn bytes_that_are_not_utf8_at_the_write_end_the_run_and_name_the_file() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let plan = sandbox.plan(NOW)?;
    fs::write(sandbox.path("notes/alpha.md"), b"page \xff\n")?;

    let result = sandbox.write(&plan).result;
    assert!(
        matches!(result, Err(ApplyError::Read(ReadError::Decode { .. }))),
        "{result:?}"
    );
    assert_eq!(
        result.expect_err("the write should fail").to_string(),
        "notes/alpha.md: not valid UTF-8 at byte 5; re-save the file as UTF-8"
    );
    Ok(())
}

/// Checks that a run asked to stop writes no file and leaves no temporary
/// file.
#[test]
fn a_run_asked_to_stop_writes_nothing() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let before = sandbox.text("notes/alpha.md")?;
    let plan = sandbox.plan(NOW)?;

    let result = apply::apply(&sandbox.root, &plan, Context::new(&STOPPED)).result;
    assert!(
        matches!(result, Err(ApplyError::Interrupted(_))),
        "{result:?}"
    );
    assert_eq!(sandbox.text("notes/alpha.md")?, before);
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a file deleted between the plan and the write is not made
/// again and is named by the notice, while the rest of the plan is written.
#[test]
fn a_file_deleted_after_the_plan_is_not_made_again() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let plan = sandbox.plan(NOW)?;
    fs::remove_file(sandbox.path("notes/alpha.md"))?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["notes/_index.md"]);
    assert_eq!(
        lines(&notices),
        ["Skipping notes/alpha.md: changed during update; re-run `wiki update`"]
    );
    assert!(fs::symlink_metadata(sandbox.path("notes/alpha.md")).is_err());
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a file the writer cannot read again ends the run before any
/// write, with v1's words for the read and the file named: one swapped for
/// a FIFO, whose read would wait for a writer, or for a folder, neither a
/// regular file; one no user may read; and one whose folder is swapped for
/// a file, which v1 meets at the read and never drops as a write whose
/// folder is gone.
#[test_case(Swap::Fifo, "Cannot read notes/alpha.md (not a regular file)."; "a file swapped for a FIFO")]
#[test_case(Swap::Folder, "Cannot read notes/alpha.md (not a regular file)."; "a file swapped for a folder")]
#[test_case(Swap::Unreadable, "[Errno 13] Permission denied: '{page}'"; "a file no user may read")]
#[test_case(Swap::FolderFile, "[Errno 20] Not a directory: '{page}'"; "a folder swapped for a file")]
fn a_file_the_writer_cannot_read_ends_the_run(swap: Swap, error: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let plan = sandbox.plan(NOW)?;
    let page = sandbox.path("notes/alpha.md");
    let index = sandbox.text("notes/_index.md")?;
    match swap {
        Swap::Fifo => {
            fs::remove_file(&page)?;
            support::fifo(&page)?;
        }
        Swap::Folder => {
            fs::remove_file(&page)?;
            fs::create_dir(&page)?;
        }
        Swap::Unreadable => set_mode(&page, 0o000)?,
        Swap::FolderFile => {
            fs::remove_dir_all(sandbox.path("notes"))?;
            File::create(sandbox.path("notes"))?;
        }
    }

    let Run { result, notices } = sandbox.write(&plan);
    if let Swap::Unreadable = swap {
        set_mode(&page, 0o644)?;
    }
    assert!(matches!(result, Err(ApplyError::Read(_))), "{result:?}");
    assert_eq!(
        result.expect_err("the read should fail").to_string(),
        error.replace("{page}", &page.display().to_string())
    );
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    // The plan writes the folder's index after the page, so it is as it
    // was, where the folder is still there to hold it.
    if !matches!(swap, Swap::FolderFile) {
        assert_eq!(sandbox.text("notes/_index.md")?, index);
    }
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a file swapped for a link to the text the plan read is
/// written through: the link is replaced by a plain file with the mode of
/// the file it led to, and that file is left as it was.
#[test]
fn a_file_swapped_for_a_link_is_written_as_a_plain_file() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let plan = sandbox.plan(NOW)?;
    let read = sandbox.text("notes/alpha.md")?;
    let led = sandbox.outside("led.md");
    fs::rename(sandbox.path("notes/alpha.md"), &led)?;
    set_mode(&led, 0o640)?;
    unix::fs::symlink(&led, sandbox.path("notes/alpha.md"))?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["notes/alpha.md", "notes/_index.md"]);
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    let metadata = fs::symlink_metadata(sandbox.path("notes/alpha.md"))?;
    assert!(metadata.is_file(), "{metadata:?}");
    assert_eq!(metadata.permissions().mode() & 0o777, 0o640);
    let text = sandbox.text("notes/alpha.md")?;
    assert!(text.contains(&format!("\nupdated: {NOW}\n")), "{text}");
    assert_eq!(fs::read(&led)?, read.as_bytes());
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a file swapped for a link that leads nowhere reads as gone:
/// it is named by the notice and the link is left as it is.
#[test]
fn a_file_swapped_for_a_dangling_link_is_left_as_it_is() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let plan = sandbox.plan(NOW)?;
    fs::remove_file(sandbox.path("notes/alpha.md"))?;
    unix::fs::symlink("nowhere.md", sandbox.path("notes/alpha.md"))?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["notes/_index.md"]);
    assert_eq!(
        lines(&notices),
        ["Skipping notes/alpha.md: changed during update; re-run `wiki update`"]
    );
    assert_eq!(
        fs::read_link(sandbox.path("notes/alpha.md"))?,
        Path::new("nowhere.md")
    );
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a new file whose place holds a link that leads nowhere when
/// the writer comes to it reads as still not there, and is written as a
/// plain file in the link's place.
#[test]
fn a_new_file_is_written_over_a_dangling_link() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    fs::create_dir(sandbox.path("fresh"))?;
    let plan = sandbox.plan(NOW)?;
    assert_eq!(changed(&plan), ["fresh/_index.md", "_index.md"]);
    unix::fs::symlink("nowhere.md", sandbox.path("fresh/_index.md"))?;

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["fresh/_index.md", "_index.md"]);
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    assert!(fs::symlink_metadata(sandbox.path("fresh/_index.md"))?.is_file());
    assert!(!sandbox.path("fresh/nowhere.md").exists());
    let text = sandbox.text("fresh/_index.md")?;
    assert!(text.contains(&format!("\nupdated: {NOW}\n")), "{text}");
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that an index that is a link is read through by the plan and
/// written as a plain file in the link's place, and that the file the link
/// led to is left as it was.
#[test]
fn a_linked_index_is_read_through_and_written_as_a_plain_file() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let read = sandbox.text("notes/_index.md")?;
    let led = sandbox.outside("index.md");
    fs::rename(sandbox.path("notes/_index.md"), &led)?;
    unix::fs::symlink(&led, sandbox.path("notes/_index.md"))?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    let plan = sandbox.plan(NOW)?;
    assert_eq!(changed(&plan), ["notes/alpha.md", "notes/_index.md"]);

    let Run { result, notices } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["notes/alpha.md", "notes/_index.md"]);
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    assert!(fs::symlink_metadata(sandbox.path("notes/_index.md"))?.is_file());
    let text = sandbox.text("notes/_index.md")?;
    assert!(text.contains("A changed alpha page."), "{text}");
    assert_eq!(fs::read(&led)?, read.as_bytes());
    assert!(changed(&sandbox.plan(NOW)?).is_empty());
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// Checks that a write keeps the mode of the file it replaces, one only
/// its owner may read and one no user may write among them.
#[test_case(0o600; "owner only")]
#[test_case(0o644; "readable by all")]
#[test_case(0o444; "read-only")]
fn a_write_keeps_the_mode_of_the_file(mode: u32) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.unsettle("notes/alpha.md", "A changed")?;
    set_mode(&sandbox.path("notes/alpha.md"), mode)?;
    let plan = sandbox.plan(NOW)?;

    let Run { result, .. } = sandbox.write(&plan);
    assert_eq!(texts(&result?), ["notes/alpha.md", "notes/_index.md"]);
    let metadata = fs::metadata(sandbox.path("notes/alpha.md"))?;
    assert_eq!(metadata.permissions().mode() & 0o777, mode);
    let text = sandbox.text("notes/alpha.md")?;
    assert!(text.contains(&format!("\nupdated: {NOW}\n")), "{text}");
    assert!(sandbox.leftovers()?.is_empty());
    Ok(())
}

/// How a test swaps a planned file for something the writer cannot read.
#[derive(Debug, Clone, Copy)]
enum Swap {
    /// The file is a FIFO.
    Fifo,
    /// The file is a folder.
    Folder,
    /// The file is there, and no user may read it.
    Unreadable,
    /// The file's folder is a file.
    FolderFile,
}
