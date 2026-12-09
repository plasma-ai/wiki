//! Tests for the `lint` operation: the order of its steps and of what it
//! reports, the notes of the merge driver's wiring, a check that fails, and
//! a tree changed at the seam between two of its stages.
//!
//! What `lint` reports on a tree is held to v1's by the CLI suite, the
//! replay and the matrix. These tests pin what those cannot show: a tree
//! changed in the middle of a run, each test under v1's own name less
//! `test_` where it stands for one of v1's; the order in which the run's
//! failures and notes come; and that the size of the pool changes nothing.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs as unix_fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::git::Git;
use wiki_core::link::Links;
use wiki_core::link::SharedFence;
use wiki_core::lint;
use wiki_core::lint::Checks;
use wiki_core::lint::Issue;
use wiki_core::lint::IssueKind;
use wiki_core::lint::LinkCheck;
use wiki_core::lint::LintError;
use wiki_core::marker;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::Plan;
use wiki_core::root::Places;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;

use crate::support;
use crate::support::TestResult;

/// The flag of a run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The stamp every file of a test's wiki is written with, and the stamp of
/// its runs.
const NOW: &str = "2026-01-02T03:04:05Z";

/// The instant of [`NOW`], in seconds since the epoch.
const NOW_SECONDS: i64 = 1_767_323_045;

/// A temporary folder that holds a test's wiki, below the top of the
/// repository a test may make there, and the home directory its git reads.
struct Sandbox {
    _guard: TempDir,
    /// The folder, resolved.
    top: PathBuf,
    /// The wiki's root, `wiki` below the folder.
    root: PathBuf,
    /// The home directory, which holds git's own config.
    home: PathBuf,
    /// How a run runs git.
    git: Git,
}

/// The seam between two steps of a run, where a test changes the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seam {
    /// The walk has listed the tree.
    Walked,
    /// Stage A has read and checked every page.
    PagesStaged,
    /// Stage A has read every index.
    BlocksStaged,
}

impl Sandbox {
    /// Makes a sandbox whose wiki holds a folder for each of `folders`, with
    /// its pages, each file with a desc and stamped [`NOW`], and plans it and
    /// writes the plan until it changes nothing.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made, and writes the files of its tree"
    )]
    fn new(folders: &[(&str, &[&str])]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        let root = top.join("wiki");
        let home = top.join("home");
        fs::create_dir_all(&home)?;
        fs::create_dir_all(root.join(".wiki"))?;
        fs::write(root.join(".wiki/settings.json"), "{}\n")?;
        fs::write(
            root.join("_index.md"),
            format!(
                "---\nname: root\ndesc: The root wiki.\nupdated: {NOW}\n---\n\n# root\n\n***\n\nRoot overview.\n"
            ),
        )?;
        for (folder, pages) in folders {
            fs::create_dir_all(root.join(folder))?;
            fs::write(
                root.join(folder).join("_index.md"),
                format!(
                    "---\nname: {folder}\ndesc: The {folder} section.\nupdated: {NOW}\n---\n\n# {folder}\n\n***\n\nOverview of {folder}.\n"
                ),
            )?;
            for page in *pages {
                fs::write(
                    root.join(folder).join(format!("{page}.md")),
                    format!(
                        "---\nname: {page}\ndesc: The {page} page.\nupdated: {NOW}\n---\n\n# {page}\n\nContent for {page}.\n"
                    ),
                )?;
            }
        }
        let path = support::path();
        let git = Git::new(support::vars(&home, path));
        let sandbox = Self {
            _guard: guard,
            top,
            root,
            home,
            git,
        };
        sandbox.converge()?;
        Ok(sandbox)
    }

    /// Returns the path of `relative` below the root.
    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// Writes `text` to the file `relative` below the root, making the
    /// folders on its way.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds"
    )]
    fn write(&self, relative: &str, text: impl AsRef<[u8]>) -> TestResult {
        let path = self.path(relative);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(path, text)?;
        Ok(())
    }

    /// Returns the settings of the wiki.
    fn settings(&self) -> Settings {
        Settings::new(self.root.clone(), Vec::new())
    }

    /// Returns a listing of the wiki under `settings`, which runs git as
    /// `git` does.
    fn listing<'s>(&'s self, settings: &'s Settings, git: &'s Git) -> Listing<'s> {
        Listing::new(self.root.clone(), PatternSource::Settings(settings), git)
    }

    /// Returns the homes a run reads.
    fn places(&self) -> Places<'_> {
        Places {
            cwd: Ok(&self.top),
            home: Some(&self.home),
            config_dir: None,
        }
    }

    /// Lints the wiki whole at [`NOW`].
    fn lint(&self) -> Run<Vec<Issue>, LintError> {
        self.lint_with("", &self.git, support::running())
    }

    /// Lints the scope `name` of the wiki at [`NOW`], running git as `git`
    /// does, under `context`.
    fn lint_with(&self, name: &str, git: &Git, context: Context<'_>) -> Run<Vec<Issue>, LintError> {
        let settings = self.settings();
        let mut listing = self.listing(&settings, git);
        lint::lint(
            &mut listing,
            &settings,
            name,
            self.places(),
            &[],
            Some(NOW_SECONDS),
            context,
        )
    }

    /// Lints the wiki whole at [`NOW`] as [`lint::lint`] runs its walk, its
    /// stages and its pass, and calls `at` at each seam between two of
    /// them, where a test changes the tree. Returns the issues.
    fn lint_in_turn(&self, at: impl Fn(Seam) -> TestResult) -> TestResult<Vec<Issue>> {
        let settings = self.settings();
        let mut listing = self.listing(&settings, &self.git);
        let context = support::running();
        let tree = listing.walk(&RelativePath::root(), context).result?;
        at(Seam::Walked)?;
        let tree = plan::judge(&self.root, tree);
        let links = Links::new(&self.root, settings.links()?, self.places(), &[], &self.git);
        let fence = SharedFence::of(&listing);
        let link_check = LinkCheck::new(&links, PatternSource::Settings(&settings), &fence, false);
        let policy = settings.timestamp()?;
        let checks = Checks::new(
            &self.root,
            &settings,
            false,
            policy,
            NOW,
            &link_check,
            context,
        );
        let (pages, page_findings) =
            lint::check_pages(&self.root, &tree, NOW, false, &checks, context)?;
        at(Seam::PagesStaged)?;
        let drafts = plan::stage_index_blocks(&self.root, &tree, NOW, false, context)?;
        at(Seam::BlocksStaged)?;
        let (indexes, folder_findings) = lint::check_folders(
            &self.root, &tree, &pages, drafts, NOW, &settings, &checks, context,
        )?;
        let Run {
            result,
            mut notices,
        } = plan::finish(&mut listing, NOW.to_owned(), pages, indexes, context);
        result?;
        let issues = lint::pass(
            &tree,
            page_findings,
            folder_findings,
            &mut HashSet::new(),
            &mut notices,
        )?;
        Ok(issues)
    }

    /// Plans the wiki and writes each file the plan changes, until a plan
    /// changes none.
    fn converge(&self) -> TestResult {
        for _ in 0..3 {
            let plan = self.plan(self.walk()?)?;
            let changes: Vec<(String, String)> = plan
                .changes()
                .map(|(path, kept)| (path.as_str().to_owned(), kept.text().to_owned()))
                .collect();
            if changes.is_empty() {
                return Ok(());
            }
            for (path, text) in changes {
                self.write(&path, text)?;
            }
        }
        anyhow::bail!("the wiki should converge in three plans")
    }

    /// Walks the wiki from its root.
    fn walk(&self) -> TestResult<Tree> {
        let settings = self.settings();
        let mut listing = self.listing(&settings, &self.git);
        Ok(listing
            .walk(&RelativePath::root(), support::running())
            .result?)
    }

    /// Plans `tree`, a walk of the wiki, under the stamp [`NOW`].
    fn plan(&self, tree: Tree) -> TestResult<Plan> {
        let settings = self.settings();
        let mut listing = self.listing(&settings, &self.git);
        let planned = plan::plan(
            &mut listing,
            &settings,
            tree,
            NOW.to_owned(),
            false,
            &Listed::default(),
            support::running(),
        );
        Ok(planned.result?)
    }

    /// Runs git with `args` at the top of the sandbox, and fails unless it
    /// ends with status 0.
    fn git(&self, args: &[&str]) -> TestResult {
        let finished = self
            .git
            .run(&self.top, args, None, support::running())?
            .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
        anyhow::ensure!(
            finished.status.success(),
            "git {args:?} should succeed: {}",
            String::from_utf8_lossy(&finished.stderr)
        );
        Ok(())
    }
}

/// Returns each issue of `issues` as its kind and its path.
fn found(issues: &[Issue]) -> Vec<(&'static str, &str)> {
    issues
        .iter()
        .map(|issue| (issue.kind().name(), issue.path()))
        .collect()
}

/// Returns the kind of each notice of `notices`.
fn kinds(notices: &[Notice]) -> Vec<&'static str> {
    notices.iter().map(Notice::kind).collect()
}

/// Checks that a wiki as `update` leaves it has no issue and no note.
#[test]
fn a_converged_wiki_has_no_issue() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"])])?;
    let run = sandbox.lint();
    assert_eq!(run.result?, []);
    assert_eq!(run.notices, []);
    Ok(())
}

/// Checks the issues and notes of a tree that holds one of each finding the
/// checks of a folder, an index and a page make, in v1's order: folder by
/// folder in the walk's order, the folder's own and its index's, then each
/// file's name and its page's.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test edits the files of the tree it builds"
)]
fn each_check_reports_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"]), ("rows", &["one"])])?;
    // The root: a name the naming policy refuses, a page a folder shadows,
    // and a folder with no index below a nested wiki's root.
    let root = sandbox.path("_index.md");
    let text = fs::read_to_string(&root)?.replace("name: root", "name: .hidden");
    sandbox.write("_index.md", text)?;
    sandbox.write(
        "notes.md",
        format!("---\nname: notes\ndesc: Shadowed.\nupdated: {NOW}\n---\n\n# notes\n"),
    )?;
    sandbox.write("nested/.wiki/settings.json", "{}\n")?;
    sandbox.write("nested/inner.txt", "x\n")?;
    // An index whose rows hold a stale row, a row to a link and one with no
    // period, below a hint the merge driver left and a dangling region end.
    unix_fs::symlink("one.md", sandbox.path("rows/link.md"))?;
    let rows = fs::read_to_string(sandbox.path("rows/_index.md"))?.replace(
        "\n***\n",
        "\n[[rows/ghost|ghost]]: Ghost.\n\n[[rows/link|link]]: Link.\n\n***\n<!-- end: no-lint -->\n<!-- wiki: delete this line when resolving -->\n",
    );
    sandbox.write("rows/_index.md", rows)?;
    let one = fs::read_to_string(sandbox.path("rows/one.md"))?
        .replace("desc: The one page.", "desc: No period");
    sandbox.write("rows/one.md", one)?;
    // Pages: one with a control character in its content, a bare one, one
    // whose block never closes, one with conflict markers, one with CRLF line
    // ends and an escaped wikilink, and a file whose name the policy refuses.
    let alpha = fs::read_to_string(sandbox.path("notes/alpha.md"))?
        .replace("Content for alpha.", "Content \u{7}for alpha.");
    sandbox.write("notes/alpha.md", alpha)?;
    sandbox.write("notes/bare.md", "# Bare\n\nText.\n")?;
    sandbox.write("notes/open.md", "---\nname: open\n\n# open\n")?;
    sandbox.write("notes/torn.md", "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n")?;
    let beta = fs::read_to_string(sandbox.path("notes/beta.md"))?.replace(
        "Content for beta.",
        "See \\[\\[notes/alpha\\]\\] and [[gone]].",
    );
    sandbox.write("notes/beta.md", beta.replace('\n', "\r\n"))?;
    sandbox.write("notes/.x y.txt", "hidden\n")?;
    sandbox.write("notes/x y.txt", "x\n")?;
    sandbox.write(".wiki/settings.json", "{\"naming\": {\"deny\": \" \"}}\n")?;
    let run = sandbox.lint();
    let issues = run.result?;
    assert_eq!(
        found(&issues),
        [
            ("shadowed_page", "notes.md"),
            ("requires_update", "_index.md"),
            ("invalid_wiki_name", "_index.md"),
            ("requires_update", "notes.md"),
            ("nested_wiki_root", "nested"),
            ("missing_index", "nested"),
            ("requires_update", "notes/_index.md"),
            ("requires_update", "notes/bare.md"),
            ("bare_page", "notes/bare.md"),
            ("escaped_wikilinks", "notes/beta.md"),
            ("malformed_frontmatter", "notes/open.md"),
            ("conflict_markers", "notes/torn.md"),
            ("invalid_page_name", "notes/x y.txt"),
            ("region_marker", "rows/_index.md"),
            ("merge_hint", "rows/_index.md"),
            ("requires_update", "rows/_index.md"),
            ("broken_link", "rows/_index.md"),
            ("symlink_link_target", "rows/_index.md"),
            ("missing_period", "rows/one.md"),
        ]
    );
    assert_eq!(
        kinds(&run.notices),
        ["content_control_character", "crlf_notice", "link_stale"]
    );
    Ok(())
}

/// Checks the issues and notes of each check of an index, in v1's order: its
/// line ends, a conflict marker, which ends its checks, a delimiter missing
/// or rewritten, an escaped wikilink, a block that is not there, a row to an
/// excluded, an ignored or a page linked by its whole name, empty content and
/// a control character in it; and a folder whose name the policy refuses.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test edits the files of the tree it builds"
)]
fn each_check_of_an_index_reports_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new(&[
        ("controls", &[]),
        ("crlf", &["a"]),
        ("empty", &[]),
        ("escaped", &[]),
        ("mangled", &["a"]),
        ("plain", &["a"]),
        ("stems", &["Makefile"]),
        ("torn", &[]),
        ("truncated", &[]),
    ])?;
    sandbox.git(&["init", "-q"])?;
    write_outside(&sandbox.top.join(".gitignore"), "wiki/ignored/\n")?;
    sandbox.write(
        ".wiki/settings.json",
        "{\"exclude\": {\"patterns\": [\"drafts\"]}, \"naming\": {\"deny\": \"!\"}}\n",
    )?;
    for folder in ["drafts", "ignored", "bad!name"] {
        sandbox.write(
            &format!("{folder}/_index.md"),
            format!("---\nname: {folder}\ndesc: D.\n---\n\n# {folder}\n\n***\n\nText.\n"),
        )?;
    }
    let edit = |file: &str, edit: &dyn Fn(String) -> String| -> TestResult {
        let text = fs::read_to_string(sandbox.path(file))?;
        sandbox.write(file, edit(text))
    };
    edit("_index.md", &|text| {
        text.replace(
            "\n***\n",
            "\n[[drafts/_index|drafts/]]: D.\n\n[[ignored/_index|ignored/]]: I.\n\n***\n",
        )
    })?;
    edit("controls/_index.md", &|text| {
        text.replace("Overview", "Over\u{c}view")
    })?;
    edit("crlf/_index.md", &|text| text.replace('\n', "\r\n"))?;
    edit("empty/_index.md", &|text| {
        text.replace("\nOverview of empty.\n", "")
    })?;
    edit("escaped/_index.md", &|text| {
        text.replace("Overview of escaped.", "See \\[\\[crlf/a\\]\\].")
    })?;
    edit("mangled/_index.md", &|text| {
        text.replace("\n***\n", "\n---\n")
    })?;
    edit("plain/_index.md", &|text| text.replace("\n***\n", "\n"))?;
    sandbox.write("stems/Makefile", "all:\n")?;
    edit("stems/_index.md", &|text| {
        text.replace(
            "[[stems/Makefile|Makefile]]",
            "[[stems/Makefile.md|Makefile.md]]",
        )
    })?;
    edit("torn/_index.md", &|text| {
        text.replace(
            "Overview of torn.",
            "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> x",
        )
    })?;
    sandbox.write("truncated/_index.md", "# truncated\n")?;
    let run = sandbox.lint();
    let issues = run.result?;
    assert_eq!(
        found(&issues),
        [
            ("requires_update", "_index.md"),
            ("excluded_link_target", "_index.md"),
            ("gitignored_link_target", "_index.md"),
            ("invalid_folder_name", "bad!name"),
            ("requires_update", "bad!name/_index.md"),
            ("escaped_wikilinks", "escaped/_index.md"),
            ("requires_update", "mangled/_index.md"),
            ("missing_delimiter", "mangled/_index.md"),
            ("requires_update", "plain/_index.md"),
            ("missing_delimiter", "plain/_index.md"),
            ("requires_update", "stems/_index.md"),
            ("conflict_markers", "torn/_index.md"),
            ("truncated_index", "truncated/_index.md"),
        ]
    );
    let mangled = issues
        .iter()
        .filter(|issue| issue.kind() == IssueKind::MissingDelimiter)
        .map(|issue| issue.text().contains("thematic break"));
    assert_eq!(mangled.collect::<Vec<_>>(), [true, false]);
    assert_eq!(
        kinds(&run.notices),
        [
            "content_control_character",
            "crlf_notice",
            "content_empty",
            "content_empty"
        ]
    );
    Ok(())
}

/// Checks that a page deleted after the walk, before stage A reads it, is
/// gone from its folder for the checks too, as v1 lists the folder again
/// after its plan: its row is broken, and the index's diff prunes it.
#[test]
fn a_page_gone_before_its_read_is_no_file_of_its_folder() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "doomed"])])?;
    let doomed = sandbox.path("notes/doomed.md");
    let issues = sandbox.lint_in_turn(|seam| {
        if seam == Seam::Walked {
            fs::remove_file(&doomed)?;
        }
        Ok(())
    })?;
    assert_eq!(
        found(&issues),
        [
            ("requires_update", "notes/_index.md"),
            ("broken_link", "notes/_index.md")
        ]
    );
    Ok(())
}

/// Checks v1's verdict on whether a thematic break stands where an index's
/// delimiter belongs: after the rows, escaped or not and with a description
/// line under one, or after the heading alone; not past prose, past a line
/// a gap parts from the rows, below a block that never closes, or where no
/// break stands.
#[test_case("---\nname: a\n---\n\n# a\n\n[[a/b|b]]: B.\n\n---\n", true ; "break after rows")]
#[test_case("---\nname: a\n---\n\n# a\n\n___\n", true ; "break after the heading")]
#[test_case("---\nname: a\n---\n\n\\[\\[a/b|b\\]\\]: B.\ncontinued\n***\n", true ; "escaped rows then break")]
#[test_case("---\nname: a\n---\n\n# a\n\nProse.\n\n---\n", false ; "prose first")]
#[test_case("---\nname: a\n---\n\n[[a/b|b]]: B.\n\nProse.\n---\n", false ; "line under a gap")]
#[test_case("---\nname: a\n\n# a\n---\n", false ; "unclosed block")]
#[test_case("---\nname: a\n---\n\n# a\n\n[[a/b|b]]: B.\n", false ; "no break")]
#[test_case("\n\n# a\n\n[[a/b|b]]\n___\n", true ; "no block")]
#[test_case("\u{feff}---\nname: a\n", false ; "unclosed block behind a byte order mark")]
fn a_thematic_break_in_the_delimiters_place_is_found_as_v1_finds_it(text: &str, mangled: bool) {
    assert_eq!(marker::index_mangled_marker(text), mangled);
}

/// Checks the notes of the merge driver's wiring: a map of the indexes with
/// no driver configured and no map of the pages draws both, a configured
/// driver and a map of the pages draw none, and a wiki its repository
/// ignores draws no note of its pages, only the untrackable check's of each
/// file.
#[test]
fn a_half_wired_merge_driver_is_noted() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.git(&["init", "-q"])?;
    let attributes = sandbox.top.join(".gitattributes");
    write_outside(&attributes, "_index.md merge=wiki\n")?;
    let run = sandbox.lint();
    assert_eq!(run.result?, []);
    assert_eq!(
        kinds(&run.notices),
        ["merge_driver_unconfigured", "page_merge_unmapped"]
    );
    sandbox.git(&["config", "merge.wiki.driver", "wiki _merge %O %A %B %L %P"])?;
    write_outside(&attributes, "_index.md merge=wiki\n*.md merge=wiki\n")?;
    let run = sandbox.lint();
    assert_eq!(run.result?, []);
    assert_eq!(run.notices, []);
    write_outside(&attributes, "_index.md merge=wiki\n")?;
    write_outside(&sandbox.top.join(".gitignore"), "wiki/\n")?;
    let run = sandbox.lint();
    assert_eq!(run.result?, []);
    assert_eq!(kinds(&run.notices), ["path_untrackable"; 3]);
    Ok(())
}

/// Checks that the notes of the global steps come in v1's order before the
/// checks' own: the settings' warnings, the untrackable check, and the link
/// folders that name no folder on this machine.
#[test]
fn the_global_notes_come_first_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.git(&["init", "-q"])?;
    write_outside(
        &sandbox.home.join(".gitconfig"),
        &format!(
            "[core]\n\texcludesFile = {}\n",
            sandbox.home.join("ignore").display()
        ),
    )?;
    write_outside(&sandbox.home.join("ignore"), "alpha.md\n")?;
    sandbox.write(
        ".wiki/settings.json",
        "{\"bogus\": 1, \"links\": {\"external\": [\"../absent\"]}}\n",
    )?;
    sandbox.write("notes/gamma.md", "---\nname: gamma\ndesc: ...\n---\n")?;
    let run = sandbox.lint();
    run.result?;
    assert_eq!(
        kinds(&run.notices),
        [
            "settings_warning",
            "path_untrackable",
            "link_folder_missing",
            "desc_missing"
        ]
    );
    Ok(())
}

/// Checks each refusal of the run before its checks, by its words: a link
/// folder an alias leads into the wiki, a scope inside a wiki of its own,
/// a wiki of the legacy layout, and a scope that names no folder.
#[test]
fn the_run_refuses_before_its_checks() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.write("deep/sub/_index.md", "---\nname: sub\ndesc: Sub.\n---\n")?;
    sandbox.write("deep/.wiki/settings.json", "{}\n")?;
    let refusal = |name: &str| -> TestResult<String> {
        match sandbox
            .lint_with(name, &sandbox.git, support::running())
            .result
        {
            Ok(issues) => anyhow::bail!("the run should be refused, not find {issues:?}"),
            Err(error) => Ok(error.to_string()),
        }
    };
    assert_eq!(
        refusal("deep/sub")?,
        format!(
            "Path is inside the wiki at: {}; nested wikis are not supported.",
            sandbox.path("deep").display()
        )
    );
    assert!(refusal("nowhere")?.contains("'nowhere'"));
    unix_fs::symlink(&sandbox.root, sandbox.top.join("alias"))?;
    sandbox.write(
        ".wiki/settings.json",
        "{\"links\": {\"external\": [\"../alias\"]}}\n",
    )?;
    assert!(
        refusal("")?.contains("resolves inside the wiki root through an alias"),
        "{}",
        refusal("")?
    );
    sandbox.write(".wiki/settings.json", "{}\n")?;
    sandbox.write("_config/settings.json", "{}\n")?;
    assert!(refusal("")?.starts_with("Legacy wiki layout."));
    Ok(())
}

/// Checks that a guest wiki whose settings fail ends the run at the first
/// file whose links reach it, a page or a folder's index, with the notes of
/// the files before it, and that a run asked to stop ends before its
/// checks, whole or scoped.
#[test_case("notes/alpha.md", "notes/beta.md", 1 ; "at a page")]
#[test_case("notes/alpha.md", "notes/beta.md", 4 ; "at a page on four threads")]
#[test_case("_index.md", "notes/_index.md", 1 ; "at an index")]
fn a_failing_check_ends_the_run_with_the_notes_before_it(
    stale: &str,
    failing: &str,
    threads: usize,
) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"])])?;
    write_outside(
        &sandbox.top.join("guest/.wiki/settings.json"),
        "{\"exclude\": 1}\n",
    )?;
    sandbox.write(
        ".wiki/settings.json",
        "{\"links\": {\"external\": [\"../guest\"]}}\n",
    )?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test edits the files of the tree it builds"
    )]
    let texts = (
        fs::read_to_string(sandbox.path(stale))?,
        fs::read_to_string(sandbox.path(failing))?,
    );
    sandbox.write(stale, texts.0 + "\nSee [[nowhere]].\n")?;
    sandbox.write(failing, texts.1 + "\nSee [[../guest/page]].\n")?;
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let run = pool.install(|| sandbox.lint());
    assert!(
        matches!(run.result, Err(LintError::Links(_))),
        "{:?}",
        run.result
    );
    assert_eq!(kinds(&run.notices), ["link_stale"]);
    for name in ["", "notes"] {
        let stopped = sandbox.lint_with(name, &sandbox.git, Context::new(&STOPPED));
        assert!(
            matches!(stopped.result, Err(LintError::Interrupted(_))),
            "{name}: {:?}",
            stopped.result
        );
    }
    Ok(())
}

/// Checks that a folder the walk cannot list ends the run with the walk's
/// error, in its words.
#[test]
fn a_folder_the_walk_cannot_list_ends_the_run() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let notes = sandbox.path("notes");
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o000))?;
    let run = sandbox.lint();
    fs::set_permissions(&notes, fs::Permissions::from_mode(0o755))?;
    let Err(LintError::Walk(error)) = run.result else {
        anyhow::bail!("the walk should fail, not answer {:?}", run.result);
    };
    assert!(
        error
            .to_string()
            .starts_with("[Errno 13] Permission denied"),
        "{error}"
    );
    Ok(())
}

/// Checks that a fence git cannot draw is noted once a run where the plan
/// asks it first, at a row it prunes, though the check of that row asks
/// it again.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test edits the files of the tree it builds"
)]
fn a_fence_the_plan_asked_is_noted_once() -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    sandbox.git(&["init", "-q"])?;
    sandbox.write(".hidden.md", "# Hidden\n")?;
    let text = fs::read_to_string(sandbox.path("_index.md"))?;
    sandbox.write(
        "_index.md",
        text.replace("\n***\n", "\n[[.hidden|.hidden]]: Hidden.\n\n***\n"),
    )?;
    let missing = Git::new(support::vars(&sandbox.home, OsString::from("/nonexistent")));
    let run = sandbox.lint_with("", &missing, support::running());
    assert_eq!(
        found(&run.result?),
        [
            ("requires_update", "_index.md"),
            ("broken_link", "_index.md")
        ]
    );
    assert_eq!(kinds(&run.notices), ["git_fence_unavailable"]);
    Ok(())
}

/// Checks that a guest wiki's fence that git cannot draw is noted once, at
/// the first file in v1's order whose link asks it, on one thread and on
/// four, though a later file asks it too, after a note of its own.
#[test_case(1 ; "one thread")]
#[test_case(4 ; "four threads")]
fn a_guest_fence_git_cannot_draw_is_noted_at_the_first_file_that_asks_it(
    threads: usize,
) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"])])?;
    write_outside(&sandbox.top.join("guest/.wiki/settings.json"), "{}\n")?;
    write_outside(&sandbox.top.join("guest/_index.md"), "")?;
    write_outside(&sandbox.top.join("guest/guides/_index.md"), "")?;
    sandbox.write(
        ".wiki/settings.json",
        "{\"links\": {\"external\": [\"../guest\"]}}\n",
    )?;
    sandbox.git(&["init", "-q"])?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test edits the files of the tree it builds"
    )]
    let texts = (
        fs::read_to_string(sandbox.path("notes/alpha.md"))?,
        fs::read_to_string(sandbox.path("notes/beta.md"))?,
    );
    sandbox.write("notes/alpha.md", texts.0 + "\nSee [[../guest/guides]].\n")?;
    sandbox.write(
        "notes/beta.md",
        texts.1 + "\nSee [[nowhere]] then [[../guest/guides]].\n",
    )?;
    let missing = Git::new(support::vars(&sandbox.home, OsString::from("/nonexistent")));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()?;
    let run = pool.install(|| sandbox.lint_with("", &missing, support::running()));
    run.result?;
    assert_eq!(
        kinds(&run.notices),
        [
            "git_fence_unavailable",
            "git_fence_unavailable",
            "link_stale"
        ]
    );
    Ok(())
}

/// Checks that one thread and four find the same issues and notes.
#[test]
fn the_run_does_not_turn_on_the_size_of_the_pool() -> TestResult {
    let sandbox = Sandbox::new(&[("a", &["one", "two"]), ("b", &["three"]), ("c", &[])])?;
    for page in ["a/one.md", "a/two.md", "b/three.md"] {
        sandbox.write(page, "# Bare\n\nSee [[nowhere]] and [[../out]].\n")?;
    }
    let on = |threads: usize| -> TestResult<(Vec<String>, Vec<Notice>)> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?;
        let run = pool.install(|| sandbox.lint());
        let issues = run
            .result?
            .iter()
            .map(|issue| issue.text().to_owned())
            .collect();
        Ok((issues, run.notices))
    };
    let one = on(1)?;
    assert!(!one.0.is_empty() && !one.1.is_empty());
    assert_eq!(one, on(4)?);
    Ok(())
}

/// Checks that a page deleted once stage A has read it lints as the read
/// found it, and that the next run flags the row it leaves behind: the
/// engine reads each page once, where v1 reads it again after a sibling's
/// check or after its own read, at its probe of CRLF line ends.
#[test]
fn lint_survives_page_deleted_mid_walk() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "doomed"])])?;
    let doomed = sandbox.path("notes/doomed.md");
    let issues = sandbox.lint_in_turn(|seam| {
        if seam == Seam::PagesStaged {
            fs::remove_file(&doomed)?;
        }
        Ok(())
    })?;
    assert_eq!(issues, []);
    let issues = sandbox.lint().result?;
    assert!(
        issues
            .iter()
            .any(|issue| issue.kind() == IssueKind::BrokenLink),
        "{issues:?}"
    );
    Ok(())
}

/// Checks that a folder deleted after the walk, before the plan, lints as
/// absent in the same run: its parent's row to it is broken, and the
/// parent's diff prunes it.
#[test]
fn lint_survives_folder_deleted_mid_walk() -> TestResult {
    let sandbox = Sandbox::new(&[("doomed", &["gone"]), ("notes", &["alpha"])])?;
    let doomed = sandbox.path("doomed");
    let issues = sandbox.lint_in_turn(|seam| {
        if seam == Seam::Walked {
            fs::remove_dir_all(&doomed)?;
        }
        Ok(())
    })?;
    assert_eq!(
        found(&issues),
        [
            ("requires_update", "_index.md"),
            ("broken_link", "_index.md")
        ]
    );
    assert!(issues.iter().all(|issue| issue.text().contains("doomed")));
    Ok(())
}

/// Checks that a folder deleted once stage A has read its index and its
/// pages lints as the reads found it, and that the next run flags the row
/// its parent holds: the engine lists a folder once, where v1 lists it
/// again after it reads the folder's index (D8).
#[test]
fn lint_survives_folder_deleted_before_listing() -> TestResult {
    let sandbox = Sandbox::new(&[("doomed", &["gone"]), ("notes", &["alpha"])])?;
    let doomed = sandbox.path("doomed");
    let issues = sandbox.lint_in_turn(|seam| {
        if seam == Seam::BlocksStaged {
            fs::remove_dir_all(&doomed)?;
        }
        Ok(())
    })?;
    assert_eq!(issues, []);
    let issues = sandbox.lint().result?;
    assert!(
        issues
            .iter()
            .any(|issue| issue.kind() == IssueKind::BrokenLink),
        "{issues:?}"
    );
    Ok(())
}

/// Checks that an index deleted before stage A reads it lints as missing,
/// and as nothing else.
#[test]
fn lint_survives_index_deleted_mid_check() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let index = sandbox.path("notes/_index.md");
    let issues = sandbox.lint_in_turn(|seam| {
        if seam == Seam::PagesStaged {
            fs::remove_file(&index)?;
        }
        Ok(())
    })?;
    assert_eq!(found(&issues), [("missing_index", "notes")]);
    Ok(())
}

/// A change to the tree made between two stages of a run, of a kind v1's
/// routed tests do not make.
#[derive(Debug, Clone, Copy)]
enum Change {
    /// A page becomes a folder of its name with a page inside.
    PageToFolder,
    /// A page becomes a symlink to another page of the wiki.
    PageToInnerLink,
    /// A page becomes a symlink to a file outside the wiki.
    PageToOuterLink,
    /// A page becomes a symlink to nothing.
    PageToDanglingLink,
    /// A page loses its permissions.
    PageUnreadable,
    /// A page is cut to no bytes.
    PageEmptied,
    /// A page is written again with conflict markers.
    PageConflicted,
    /// A page is written again with bytes that are no UTF-8.
    PageNotUtf8,
    /// A page is written again with CR LF line ends.
    PageCrlf,
    /// A page becomes a FIFO.
    PageToFifo,
    /// A folder becomes a symlink to a folder of the wiki.
    FolderToInnerLink,
    /// A folder becomes a symlink to a folder outside the wiki.
    FolderToOuterLink,
    /// A folder is renamed.
    FolderRenamed,
    /// An index becomes a symlink to another index.
    IndexToLink,
    /// An index becomes a folder named `_index.md`.
    IndexToFolder,
    /// An index is written again with no delimiter.
    IndexUndelimited,
    /// A page and a folder are added.
    Added,
    /// The settings file is deleted.
    SettingsDeleted,
    /// The settings file is written again as no JSON.
    SettingsBroken,
    /// The repository's `.git` is removed.
    GitRemoved,
}

impl Sandbox {
    /// Makes `change` to the wiki, whose folder `notes` holds the pages
    /// `alpha` and `beta` and whose folder `other` holds `gamma`.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test changes the files of the tree it builds"
    )]
    fn change(&self, change: Change) -> TestResult {
        let page = self.path("notes/alpha.md");
        let outside = self.top.join("outside");
        match change {
            Change::PageToFolder => {
                fs::remove_file(&page)?;
                self.write("notes/alpha.md/inner.md", "# inner\n\nInner.\n")?;
            }
            Change::PageToInnerLink => {
                fs::remove_file(&page)?;
                unix_fs::symlink("beta.md", &page)?;
            }
            Change::PageToOuterLink => {
                write_outside(&outside.join("page.md"), "# outside\n\nOutside.\n")?;
                fs::remove_file(&page)?;
                unix_fs::symlink(outside.join("page.md"), &page)?;
            }
            Change::PageToDanglingLink => {
                fs::remove_file(&page)?;
                unix_fs::symlink("missing.md", &page)?;
            }
            Change::PageUnreadable => {
                fs::set_permissions(&page, fs::Permissions::from_mode(0o000))?;
            }
            Change::PageEmptied => fs::write(&page, "")?,
            Change::PageConflicted => fs::write(
                &page,
                format!(
                    "---\nname: alpha\ndesc: The alpha page.\nupdated: {NOW}\n---\n\n<<<<<<< ours\nOne.\n=======\nTwo.\n>>>>>>> theirs\n"
                ),
            )?,
            Change::PageNotUtf8 => fs::write(&page, b"---\nname: alpha\n---\n\n\xff\xfe body\n")?,
            Change::PageCrlf => {
                let bytes = fs::read(&page)?;
                let text = String::from_utf8(bytes)?.replace('\n', "\r\n");
                fs::write(&page, text)?;
            }
            Change::PageToFifo => {
                fs::remove_file(&page)?;
                support::fifo(&page)?;
            }
            Change::FolderToInnerLink => {
                fs::remove_dir_all(self.path("notes"))?;
                unix_fs::symlink("other", self.path("notes"))?;
            }
            Change::FolderToOuterLink => {
                write_outside(&outside.join("notes/alpha.md"), "# alpha\n\nOutside.\n")?;
                fs::remove_dir_all(self.path("notes"))?;
                unix_fs::symlink(outside.join("notes"), self.path("notes"))?;
            }
            Change::FolderRenamed => fs::rename(self.path("notes"), self.path("renamed"))?,
            Change::IndexToLink => {
                fs::remove_file(self.path("notes/_index.md"))?;
                unix_fs::symlink("../other/_index.md", self.path("notes/_index.md"))?;
            }
            Change::IndexToFolder => {
                fs::remove_file(self.path("notes/_index.md"))?;
                fs::create_dir(self.path("notes/_index.md"))?;
            }
            Change::IndexUndelimited => fs::write(
                self.path("notes/_index.md"),
                format!(
                    "---\nname: notes\ndesc: The notes section.\nupdated: {NOW}\n---\n\n# notes\n\nNo delimiter.\n"
                ),
            )?,
            Change::Added => {
                self.write("notes/late.md", "# late\n\nLate.\n")?;
                self.write("fresh/page.md", "# page\n\nFresh.\n")?;
            }
            Change::SettingsDeleted => fs::remove_file(self.path(".wiki/settings.json"))?,
            Change::SettingsBroken => fs::write(self.path(".wiki/settings.json"), "{\n")?,
            Change::GitRemoved => fs::remove_dir_all(self.top.join(".git"))?,
        }
        Ok(())
    }
}

/// What a lint raced at the walk ends with: the first line of each issue
/// it reports, in order, or its failure, where `<top>` stands for the top
/// folder of the sandbox.
#[derive(Debug, Clone, Copy)]
enum Raced {
    /// The issues, each by its first line.
    Issues(&'static [&'static str]),
    /// The failure.
    Failure(&'static str),
}

/// Checks what a lint reports of a change of a kind v1's routed tests do not
/// make, made once its walk has listed the tree, on one thread and on four:
/// v1's measured answer for each change but three. A page that becomes a
/// folder, a folder renamed and a page and a folder added are reported by
/// v1 alone, which lists the tree again after its walk; for those the
/// engine's own answer is pinned (D8).
#[test_case(Change::PageToFolder, Raced::Issues(&["notes/_index.md: Requires update", "notes/_index.md: Broken link [[notes/alpha|alpha]]"]) ; "a page that becomes a folder (the engine)")]
#[test_case(Change::PageToInnerLink, Raced::Issues(&["notes/_index.md: Requires update", "notes/_index.md: Link [[notes/alpha|alpha]] targets a symlink; symlinked files are not indexed"]) ; "a page that becomes a link inside")]
#[test_case(Change::PageToOuterLink, Raced::Issues(&["notes/_index.md: Requires update", "notes/_index.md: Link [[notes/alpha|alpha]] targets a symlink; symlinked files are not indexed"]) ; "a page that becomes a link outside")]
#[test_case(Change::PageToDanglingLink, Raced::Issues(&["notes/_index.md: Requires update", "notes/_index.md: Link [[notes/alpha|alpha]] targets a symlink; symlinked files are not indexed"]) ; "a page that becomes a dangling link")]
#[test_case(Change::PageUnreadable, Raced::Failure("[Errno 13] Permission denied: '<top>/wiki/notes/alpha.md'") ; "a page that becomes unreadable")]
#[test_case(Change::PageEmptied, Raced::Issues(&["notes/alpha.md: Requires update", "notes/alpha.md: Bare page (no frontmatter); update will adopt it"]) ; "a page cut to no bytes")]
#[test_case(Change::PageConflicted, Raced::Issues(&["notes/alpha.md: Merge conflict markers"]) ; "a page given conflict markers")]
#[test_case(Change::PageNotUtf8, Raced::Failure("notes/alpha.md: not valid UTF-8 at byte 21; re-save the file as UTF-8") ; "a page given bytes that are no UTF-8")]
#[test_case(Change::PageCrlf, Raced::Issues(&[]) ; "a page given CR LF line ends")]
#[test_case(Change::PageToFifo, Raced::Issues(&["notes/_index.md: Requires update", "notes/_index.md: Broken link [[notes/alpha|alpha]]"]) ; "a page that becomes a FIFO")]
#[test_case(Change::FolderToInnerLink, Raced::Issues(&["_index.md: Requires update", "_index.md: Broken link [[notes/_index|notes/]]"]) ; "a folder that becomes a link inside")]
#[test_case(Change::FolderToOuterLink, Raced::Issues(&["_index.md: Requires update", "_index.md: Broken link [[notes/_index|notes/]]"]) ; "a folder that becomes a link outside")]
#[test_case(Change::FolderRenamed, Raced::Issues(&["_index.md: Requires update", "_index.md: Broken link [[notes/_index|notes/]]"]) ; "a folder renamed (the engine)")]
#[test_case(Change::IndexToLink, Raced::Issues(&["_index.md: Requires update", "notes/_index.md: Requires update", "notes/_index.md: Broken link [[other/gamma|gamma]]"]) ; "an index that becomes a link")]
#[test_case(Change::IndexToFolder, Raced::Failure("[Errno 21] Is a directory: '<top>/wiki/notes/_index.md'") ; "an index that becomes a folder")]
#[test_case(Change::IndexUndelimited, Raced::Issues(&["notes/_index.md: Requires update", "notes/_index.md: Index missing *** delimiter"]) ; "an index with no delimiter")]
#[test_case(Change::Added, Raced::Issues(&[]) ; "a page and a folder added (the engine)")]
#[test_case(Change::SettingsDeleted, Raced::Issues(&[]) ; "the settings deleted")]
#[test_case(Change::SettingsBroken, Raced::Issues(&[]) ; "the settings broken")]
#[test_case(Change::GitRemoved, Raced::Issues(&[]) ; "the repository removed")]
fn lint_at_the_walk_reports_v1s_issues(change: Change, raced: Raced) -> TestResult {
    for threads in [1, 4] {
        let sandbox = committed()?;
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()?;
        let found = pool.install(|| {
            sandbox.lint_in_turn(|at| {
                if at == Seam::Walked {
                    sandbox.change(change)?;
                }
                Ok(())
            })
        });
        match raced {
            Raced::Issues(expected) => {
                let issues = found?;
                let heads: Vec<&str> = issues
                    .iter()
                    .map(|issue| issue.text().split('\n').next().unwrap_or_default())
                    .collect();
                assert_eq!(heads, expected, "{change:?} on {threads}");
            }
            Raced::Failure(expected) => {
                let Err(error) = found else {
                    anyhow::bail!("{change:?} on {threads} should fail");
                };
                let top = sandbox.top.display().to_string();
                assert_eq!(
                    format!("{error:#}"),
                    expected.replace("<top>", &top),
                    "{change:?} on {threads}"
                );
            }
        }
    }
    Ok(())
}

/// Checks that a change of a kind v1's routed tests do not make, at each
/// seam of a run past its walk, on one and on four threads, ends the run
/// without a panic or a hang, with issues or with a failure that names a
/// path (D8). A FIFO in a page's place is never read, since the read checks
/// the file's type first.
#[test_case(Change::PageToFolder ; "a page that becomes a folder")]
#[test_case(Change::PageToInnerLink ; "a page that becomes a link inside")]
#[test_case(Change::PageToOuterLink ; "a page that becomes a link outside")]
#[test_case(Change::PageToDanglingLink ; "a page that becomes a dangling link")]
#[test_case(Change::PageUnreadable ; "a page that becomes unreadable")]
#[test_case(Change::PageEmptied ; "a page cut to no bytes")]
#[test_case(Change::PageConflicted ; "a page given conflict markers")]
#[test_case(Change::PageNotUtf8 ; "a page given bytes that are no UTF-8")]
#[test_case(Change::PageCrlf ; "a page given CR LF line ends")]
#[test_case(Change::PageToFifo ; "a page that becomes a FIFO")]
#[test_case(Change::FolderToInnerLink ; "a folder that becomes a link inside")]
#[test_case(Change::FolderToOuterLink ; "a folder that becomes a link outside")]
#[test_case(Change::FolderRenamed ; "a folder renamed")]
#[test_case(Change::IndexToLink ; "an index that becomes a link")]
#[test_case(Change::IndexToFolder ; "an index that becomes a folder")]
#[test_case(Change::IndexUndelimited ; "an index with no delimiter")]
#[test_case(Change::Added ; "a page and a folder added")]
#[test_case(Change::SettingsDeleted ; "the settings deleted")]
#[test_case(Change::SettingsBroken ; "the settings broken")]
#[test_case(Change::GitRemoved ; "the repository removed")]
fn lint_survives_a_change_at_each_seam(change: Change) -> TestResult {
    for seam in [Seam::PagesStaged, Seam::BlocksStaged] {
        for threads in [1, 4] {
            let sandbox = committed()?;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()?;
            let raced = pool.install(|| {
                sandbox.lint_in_turn(|at| {
                    if at == seam {
                        sandbox.change(change)?;
                    }
                    Ok(())
                })
            });
            if let Err(error) = raced {
                let error = format!("{error:#}");
                assert!(
                    error.contains('/'),
                    "{change:?} at {seam:?} on {threads}: {error}"
                );
            }
        }
    }
    Ok(())
}

/// Makes a sandbox whose wiki holds two pages in `notes` and one in
/// `other`, committed to a repository at its top.
fn committed() -> TestResult<Sandbox> {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"]), ("other", &["gamma"])])?;
    sandbox.git(&["init", "-q"])?;
    sandbox.git(&["add", "-A"])?;
    sandbox.git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-qm",
        "tree",
    ])?;
    Ok(sandbox)
}

/// Writes `text` to `path`, a file outside the wiki.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a file of its own sandbox"
)]
fn write_outside(path: &Path, text: &str) -> TestResult {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, text)?;
    Ok(())
}
