//! Tests for `update`: the files a write changes or a check would change,
//! the checks of a run that plans a sweep, the restamp of a file edited
//! since its stamp, the restore of a missing settings file and the refresh
//! of the word counts after the writes.
//!
//! What a run does to a tree is held to v1's by the CLI suite, the replay
//! and the matrix. These tests pin what those cannot show: a tree changed
//! in the middle of a run, at the seam between two steps of a run, and v1's
//! own test of that under its name less `test_`; a `git` that answers late,
//! wrongly or not at all; and the order in which the run's failures,
//! notices and writes come.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::fs::FileTimes;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Barrier;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::UNIX_EPOCH;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::apply;
use wiki_core::counts;
use wiki_core::git::Git;
use wiki_core::init;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::plan::Listed;
use wiki_core::plan::Plan;
use wiki_core::settings::Settings;
use wiki_core::sweep;
use wiki_core::sweep::Asked;
use wiki_core::sweep::SweepError;
use wiki_core::update;
use wiki_core::update::UpdateError;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;
use wiki_core::walk::WalkError;
use wiki_pytext::json;
use wiki_pytext::json::Value;

use crate::support;
use crate::support::TestResult;

/// The flag of a run asked to stop before it begins.
static STOPPED: AtomicBool = AtomicBool::new(true);

/// The stamp every file of a test's wiki is written with.
const NOW: &str = "2026-01-02T03:04:05Z";

/// The instant of [`NOW`], in seconds since the epoch.
const NOW_SECONDS: u64 = 1_767_323_045;

/// The instant a test's check runs at, a day after [`NOW`].
const LATER: i64 = 1_767_409_445;

/// The pages of the folder whose every page a test edits, enough that a
/// read per page of each folder above it shows.
const PAGES_EDITED: usize = 200;

/// The longest a test waits on a run that is asked to stop, far above the
/// time it needs.
const DEADLINE: Duration = Duration::from_secs(10);

/// A temporary folder that holds a test's wiki, below the top of the
/// repository a test may make there, and the home directory its git reads.
struct Sandbox {
    _guard: TempDir,
    /// The folder, resolved.
    top: PathBuf,
    /// The wiki's root, `wiki` below the folder.
    root: PathBuf,
    /// How a run runs git.
    git: Git,
}

impl Sandbox {
    /// Makes a sandbox whose wiki holds a folder for each of `folders`, with
    /// its pages, each file with a desc and stamped [`NOW`], and plans it and
    /// writes the plan until it changes nothing.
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
                    page_text(page),
                )?;
            }
        }
        let path = support::path();
        let git = Git::new(support::vars(&top.join("home"), path));
        let sandbox = Self {
            _guard: guard,
            top,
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

    /// Returns the settings of the wiki.
    fn settings(&self) -> Settings {
        Settings::new(self.root.clone(), Vec::new())
    }

    /// Returns a listing of the wiki under `settings`.
    fn listing<'s>(&'s self, settings: &'s Settings) -> Listing<'s> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(settings),
            &self.git,
        )
    }

    /// Walks the wiki from its root.
    fn walk(&self) -> TestResult<Tree> {
        let settings = self.settings();
        let mut listing = self.listing(&settings);
        Ok(listing
            .walk(&RelativePath::root(), support::running())
            .result?)
    }

    /// Plans `tree`, a walk of the wiki, under the stamp [`NOW`].
    fn plan(&self, tree: Tree) -> TestResult<Plan> {
        let settings = self.settings();
        let mut listing = self.listing(&settings);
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

    /// Checks the wiki whole at [`LATER`], as `update --check` does.
    fn check(&self) -> Run<Vec<RelativePath>, UpdateError> {
        self.check_with(&self.git, support::running())
    }

    /// Checks the wiki whole at [`LATER`], running git as `git` does, under
    /// `context`.
    fn check_with(&self, git: &Git, context: Context<'_>) -> Run<Vec<RelativePath>, UpdateError> {
        self.check_scope("", git, context)
    }

    /// Checks the scope `name` of the wiki at [`LATER`], running git as `git`
    /// does, under `context`.
    fn check_scope(
        &self,
        name: &str,
        git: &Git,
        context: Context<'_>,
    ) -> Run<Vec<RelativePath>, UpdateError> {
        let settings = self.settings();
        let mut listing = Listing::new(self.root.clone(), PatternSource::Settings(&settings), git);
        update::check(&mut listing, &settings, name, Some(LATER), context)
    }

    /// Writes the scope `name` of the wiki at [`LATER`], as `update` does.
    fn write(&self, name: &str) -> Run<Vec<RelativePath>, UpdateError> {
        self.write_with(name, &self.git)
    }

    /// Writes the scope `name` of the wiki at [`LATER`], running git as `git`
    /// does.
    fn write_with(&self, name: &str, git: &Git) -> Run<Vec<RelativePath>, UpdateError> {
        let settings = self.settings();
        let mut listing = Listing::new(self.root.clone(), PatternSource::Settings(&settings), git);
        update::write(
            &mut listing,
            &settings,
            name,
            Some(LATER),
            support::running(),
        )
    }

    /// Returns the text of the wiki's counts cache.
    fn cache(&self) -> TestResult<String> {
        Ok(fs::read_to_string(
            self.path(counts::CACHE).join(counts::COUNTS),
        )?)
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
                fs::write(self.path(&path), text)?;
            }
        }
        anyhow::bail!("the wiki should converge in three plans")
    }

    /// Runs git with `args` at the top of the sandbox, and fails unless it
    /// ends with status 0.
    fn git(&self, args: &[&str]) -> TestResult {
        let mut all = vec!["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        all.extend(args);
        let finished = self
            .git
            .run(&self.top, &all, None, support::running())?
            .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
        anyhow::ensure!(
            finished.status.success(),
            "git {args:?} should succeed: {}",
            String::from_utf8_lossy(&finished.stderr)
        );
        Ok(())
    }

    /// Makes the top of the sandbox a repository and commits the wiki.
    fn commit(&self) -> TestResult {
        self.git(&["init", "-q"])?;
        self.git(&["add", "-A"])?;
        self.git(&["commit", "-q", "-m", "wiki"])
    }

    /// Writes a stand-in `git` that runs the shell `script` for a call of
    /// its `command`, such as `status`, and hands every other call to the
    /// real git, and returns the helper of a run that finds it first on its
    /// `PATH`. The script finds the folder git runs in as `$4`, after the
    /// option every call takes.
    fn stand_in(&self, command: &str, script: &str) -> TestResult<Git> {
        let real = env::split_paths(&support::path())
            .map(|folder| folder.join("git"))
            .find(|program| program.is_file())
            .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
        let bin = self.top.join("bin");
        fs::create_dir_all(&bin)?;
        let program = bin.join("git");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nfor arg; do if [ \"$arg\" = {command} ]; then {script}; fi; done\nexec '{}' \"$@\"\n",
                real.display()
            ),
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let mut path = bin.into_os_string();
        path.push(":/usr/bin:/bin");
        Ok(Git::new(support::vars(&self.top.join("home"), path)))
    }

    /// Writes a stand-in `git` that hands every call to the real git with
    /// each read of an object from a pack logged, a line each, to `log`, and
    /// returns the helper of a run that finds it first on its `PATH`.
    fn traced(&self, log: &Path) -> TestResult<Git> {
        let real = env::split_paths(&support::path())
            .map(|folder| folder.join("git"))
            .find(|program| program.is_file())
            .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
        let bin = self.top.join("bin");
        fs::create_dir_all(&bin)?;
        let program = bin.join("git");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nGIT_TRACE_PACK_ACCESS='{}' exec '{}' \"$@\"\n",
                log.display(),
                real.display()
            ),
        )?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let mut path = bin.into_os_string();
        path.push(":/usr/bin:/bin");
        Ok(Git::new(support::vars(&self.top.join("home"), path)))
    }
}

/// Returns the text of the page `page`, with a desc and stamped [`NOW`].
fn page_text(page: &str) -> String {
    format!(
        "---\nname: {page}\ndesc: The {page} page.\nupdated: {NOW}\n---\n\n# {page}\n\nContent for {page}.\n"
    )
}

/// Returns the paths of `paths`, as text.
fn texts(paths: &[RelativePath]) -> Vec<&str> {
    paths.iter().map(RelativePath::as_str).collect()
}

/// Returns the files `plan` would change, as a check reports them.
fn changed(plan: &Plan) -> Vec<&str> {
    plan.changes().map(|(path, _)| path.as_str()).collect()
}

/// Returns the lines of `notices`.
fn lines(notices: &[Notice]) -> Vec<String> {
    notices.iter().map(Notice::description).collect()
}

/// Reads every file below `root`, by its path below `root`.
fn files_below(root: &Path) -> TestResult<BTreeMap<PathBuf, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.insert(path.strip_prefix(root)?.to_path_buf(), fs::read(&path)?);
            }
        }
    }
    Ok(files)
}

/// Edits the content of the page at `path` and dates its last write
/// `seconds` after [`NOW`].
fn edit(path: &Path, seconds: u64) -> TestResult {
    let text = fs::read_to_string(path)?;
    fs::write(
        path,
        text.replacen("\nContent for ", "\nEdited content for ", 1),
    )?;
    let moment = UNIX_EPOCH + Duration::from_secs(NOW_SECONDS + seconds);
    fs::File::options()
        .write(true)
        .open(path)?
        .set_times(FileTimes::new().set_modified(moment))?;
    Ok(())
}

/// Checks that a folder deleted after the walk, before the plan, is pruned
/// from its parent in the same run, which a check lists as the one file to
/// change; once that is written, nothing is left to change.
#[test]
fn update_survives_folder_deleted_mid_walk() -> TestResult {
    let sandbox = Sandbox::new(&[("doomed", &["gone"]), ("notes", &["alpha"])])?;
    let tree = sandbox.walk()?;
    fs::remove_dir_all(sandbox.path("doomed"))?;
    let plan = sandbox.plan(tree)?;
    assert_eq!(changed(&plan), ["_index.md"]);
    assert!(
        lines(plan.notices())
            .iter()
            .any(|line| line.starts_with("Pruned link: [[doomed/_index|doomed/]]")),
        "{:?}",
        lines(plan.notices())
    );

    for (path, kept) in plan.changes() {
        fs::write(sandbox.path(path.as_str()), kept.text())?;
    }
    assert!(sandbox.check().result?.is_empty());
    Ok(())
}

/// Checks that a plan lists the fresh index of a folder deleted after the
/// plan is made, as v1 lists a file it finds absent once the plan is made,
/// and that the next check, of the tree without the folder, finds nothing to
/// change.
#[test]
fn a_plan_lists_the_fresh_index_of_a_folder_deleted_after_it() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    fs::create_dir(sandbox.path("doomed"))?;
    let plan = sandbox.plan(sandbox.walk()?)?;
    fs::remove_dir_all(sandbox.path("doomed"))?;
    assert_eq!(changed(&plan), ["doomed/_index.md", "_index.md"]);

    assert!(sandbox.check().result?.is_empty());
    Ok(())
}

/// Checks that a file whose bytes hold carriage returns would change though
/// it reads as its plan.
#[test]
fn a_crlf_file_would_change_though_it_reads_as_planned() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"])])?;
    let alpha = sandbox.path("notes/alpha.md");
    let text = fs::read_to_string(&alpha)?;
    fs::write(&alpha, text.replace('\n', "\r\n"))?;
    assert_eq!(texts(&sandbox.check().result?), ["notes/alpha.md"]);
    Ok(())
}

/// Checks that a file of the plan that holds a merge conflict marker fails
/// the check, naming every such file in code-point order, and that the
/// plan's notices are never emitted, as in v1.
#[test]
fn conflict_markers_fail_the_check_before_the_plans_notices() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha", "beta"]), ("zeta", &[])])?;
    for page in ["notes/beta.md", "notes/alpha.md"] {
        let text = fs::read_to_string(sandbox.path(page))?;
        fs::write(
            sandbox.path(page),
            format!("{text}<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch\n"),
        )?;
    }
    fs::remove_dir_all(sandbox.path("zeta"))?;
    let Run { result, notices } = sandbox.check();
    let error = result.expect_err("the check should refuse the markers");
    assert_eq!(
        error.to_string(),
        "Merge conflict markers in: notes/alpha.md, notes/beta.md; resolve them and rerun."
    );
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    Ok(())
}

/// Checks that a tracked file edited after the period of its stamp and the
/// grace after it is stamped again and would change, and that no other is:
/// one edited within the grace, one whose line ends alone changed, one whose
/// stamp moved since HEAD, and one git does not track.
#[test]
fn a_file_edited_after_its_stamp_is_restamped() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["edited", "graced", "ended", "moved"])])?;
    sandbox.commit()?;
    edit(&sandbox.path("notes/edited.md"), 7_200)?;
    edit(&sandbox.path("notes/graced.md"), 30)?;
    let ended = sandbox.path("notes/ended.md");
    fs::write(&ended, fs::read_to_string(&ended)?.replace('\n', "\r\n"))?;
    let moved = sandbox.path("notes/moved.md");
    fs::write(
        &moved,
        fs::read_to_string(&moved)?.replace(NOW, "2026-01-02T04:00:00Z"),
    )?;
    edit(&moved, 7_200)?;
    fs::write(sandbox.path("notes/fresh.md"), page_text("fresh"))?;
    edit(&sandbox.path("notes/fresh.md"), 7_200)?;

    let Run { result, notices } = sandbox.check();
    let pending = result?;
    let restamps: Vec<String> = lines(&notices)
        .into_iter()
        .filter(|line| line.starts_with("Restamped"))
        .collect();
    assert_eq!(
        restamps,
        ["Restamped notes/edited.md: edited since its updated: stamp"]
    );
    assert_eq!(
        texts(&pending),
        [
            "notes/edited.md",
            "notes/ended.md",
            "notes/fresh.md",
            "notes/_index.md"
        ]
    );
    Ok(())
}

/// Checks that a listed file that is no edit of the plan's is not stamped
/// again, and that one git spells otherwise than the walk is: a file of no
/// plan, a staged file HEAD does not hold, and an edited one with no stamp
/// are passed by; an edited page whose name holds a decomposed letter,
/// which git may spell composed, is stamped again.
#[test]
fn a_listed_file_is_restamped_only_where_it_is_an_edit() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let plain = sandbox.path("notes/plain.md");
    fs::write(
        &plain,
        "---\nname: notes/plain\ndesc: D.\n---\n\n# plain\n\nContent for plain.\n",
    )?;
    let decomposed = sandbox.path("notes/cafe\u{301}.md");
    fs::write(&decomposed, page_text("cafe\u{301}"))?;
    sandbox.commit()?;
    fs::write(sandbox.path(".wiki/settings.json"), "{ }\n")?;
    fs::write(sandbox.path("notes/fresh.md"), page_text("fresh"))?;
    sandbox.git(&["add", "wiki/notes/fresh.md"])?;
    edit(&plain, 7_200)?;
    edit(&decomposed, 7_200)?;

    let Run { result, notices } = sandbox.check();
    result?;
    let restamps: Vec<String> = lines(&notices)
        .into_iter()
        .filter(|line| line.starts_with("Restamped"))
        .collect();
    assert_eq!(
        restamps,
        ["Restamped notes/cafe\u{301}.md: edited since its updated: stamp"]
    );
    Ok(())
}

/// Checks that the pages of a folder HEAD spells decomposed are each
/// restamped where git composes the names it is given
/// (`core.precomposeUnicode`, which `git init` sets on macOS), as where it
/// does not: HEAD's objects are not looked for below a folder named in
/// letters outside ASCII, which git would compose and so not find.
#[test]
fn the_pages_of_a_decomposed_folder_are_restamped_where_git_composes_names() -> TestResult {
    let folder = "cafe\u{301}";
    let sandbox = Sandbox::new(&[(folder, &["p", "q"])])?;
    sandbox.git(&["init", "-q"])?;
    sandbox.git(&["-c", "core.precomposeUnicode=false", "add", "-A"])?;
    sandbox.git(&["commit", "-q", "-m", "wiki"])?;
    sandbox.git(&["config", "core.precomposeUnicode", "true"])?;
    for page in ["p", "q"] {
        edit(&sandbox.path(&format!("{folder}/{page}.md")), 7_200)?;
    }

    let Run { result, notices } = sandbox.check();
    result?;
    let restamps: Vec<String> = lines(&notices)
        .into_iter()
        .filter(|line| line.starts_with("Restamped"))
        .collect();
    assert_eq!(
        restamps,
        ["p", "q"]
            .map(|page| format!("Restamped {folder}/{page}.md: edited since its updated: stamp"))
    );
    Ok(())
}

/// A root index whose block the plan reports as malformed, its keys not
/// column-0 `key: value` lines, which a stamp, an order and a strip would
/// make one the next run repairs.
const MALFORMED_INDEX: &str = "\u{feff}---\nupdated: ~\nname: a/page\n? complex\n: v\ntags: []\nupdated: {a: 1,\n  b: 2}\nname: a/page\ncreated:\n...\n\n---\nupdated: 1\n---\n\n- [x](x.md) - gone\n\n***\n\nauthored\n";

/// Checks that one write settles a hand edit, so the next writes nothing,
/// as v1's `update_settles_a_hand_edit_in_one_run` checks: a page saved
/// with CRLF line ends within the grace after its stamp is no write of the
/// tool, which leaves no carriage return, so the write stamps it as it
/// takes them out; and an index whose block the plan reports as malformed
/// is left as written, neither stamped, ordered nor stripped.
#[test_case("notes/edited.md", None ; "crlf edit within the grace")]
#[test_case("_index.md", Some(MALFORMED_INDEX) ; "malformed block")]
fn a_hand_edit_is_settled_in_one_write(path: &str, malformed: Option<&str>) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["edited"])])?;
    let target = sandbox.path(path);
    if let Some(text) = malformed {
        fs::write(&target, text)?;
    }
    sandbox.commit()?;
    let mut edited = fs::read(&target)?;
    edited.extend_from_slice(b"\nEdited by hand.\n");
    if malformed.is_none() {
        edited = String::from_utf8(edited)?
            .replace('\n', "\r\n")
            .into_bytes();
    }
    fs::write(&target, &edited)?;
    let moment = UNIX_EPOCH + Duration::from_secs(NOW_SECONDS + 5);
    fs::File::options()
        .write(true)
        .open(&target)?
        .set_times(FileTimes::new().set_modified(moment))?;

    let written = sandbox.write("").result?;
    let after = fs::read(&target)?;
    if malformed.is_some() {
        assert!(!texts(&written).contains(&path), "{written:?}");
        assert_eq!(after, edited);
    } else {
        assert!(texts(&written).contains(&path), "{written:?}");
        let after = String::from_utf8(after)?;
        assert!(
            after.contains("\nupdated: 2026-01-03T03:04:05Z\n"),
            "{after}"
        );
        assert!(!after.contains('\r'));
    }
    let Run { result, .. } = sandbox.write("");
    assert!(result?.is_empty());
    Ok(())
}

/// Checks that a run asked to stop ends with the interrupt at each step
/// that checks for it first: the resolution of a scope, the ask of git
/// whether it holds a missing settings file, and the walk.
#[test_case("notes", false ; "scope")]
#[test_case("", true ; "lost settings")]
#[test_case("", false ; "walk")]
fn a_stopped_run_ends_with_the_interrupt(name: &str, lost: bool) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    if lost {
        sandbox.commit()?;
        fs::remove_file(sandbox.path(".wiki/settings.json"))?;
    }
    let Run { result, .. } = sandbox.check_scope(name, &sandbox.git, Context::new(&STOPPED));
    assert!(
        matches!(result, Err(UpdateError::Interrupted(_))),
        "{result:?}"
    );
    Ok(())
}

/// Checks that a failing `git status`, read of the root's folder below the
/// top of its repository, or read of HEAD's objects or texts leaves no file
/// restamped, and that a run whose git cannot be started fails at its walk,
/// as v1 fails, though its first call of git, the read of where git keeps
/// the files `git status` reads, failed before it, and not at the read of
/// `status` it holds.
#[test]
fn a_failing_git_status_restamps_nothing_and_fails_where_v1_does() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["edited"])])?;
    sandbox.commit()?;
    edit(&sandbox.path("notes/edited.md"), 7_200)?;

    for command in ["status", "--show-prefix", "ls-tree", "cat-file"] {
        let failing = sandbox.stand_in(command, "exit 128")?;
        let Run { result, notices } = sandbox.check_with(&failing, support::running());
        assert!(result?.is_empty(), "{command}");
        assert!(notices.is_empty(), "{command}: {:?}", lines(&notices));
    }

    // The one `git` on the `PATH` is one no one may run.
    let bin = sandbox.top.join("bin");
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o644))?;
    let unstartable = Git::new(support::vars(
        &sandbox.top.join("home"),
        bin.into_os_string(),
    ));
    let Run { result, .. } = sandbox.check_with(&unstartable, support::running());
    assert!(
        matches!(result, Err(UpdateError::Walk(WalkError::Git(_)))),
        "{result:?}"
    );
    Ok(())
}

/// Checks that a `git` whose answer is outside its format fails the check
/// in v1's words, after the notice of the one untrackable hit before it: a
/// hit of the untrackable check whose line is not a decimal number, and a
/// read of HEAD's texts that ends before the line that answers a name.
#[test_case(
    "-v",
    r"printf '%s\0' src 1 kept.md ./notes/kept.md src x secret.md ./notes/secret.md; exit 0",
    "invalid literal for int() with base 10: 'x'" ;
    "untrackable line"
)]
#[test_case("cat-file", "printf 'cut blob 5'; exit 0", "subsection not found" ; "head texts")]
fn a_git_answer_outside_its_format_fails_in_v1s_words(
    command: &str,
    script: &str,
    message: &str,
) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["edited"])])?;
    sandbox.commit()?;
    edit(&sandbox.path("notes/edited.md"), 7_200)?;
    fs::write(sandbox.path("notes/secret.md"), page_text("secret"))?;
    let excludes = sandbox.top.join("home/git/ignore");
    fs::create_dir_all(excludes.parent().unwrap_or(&sandbox.top))?;
    fs::write(&excludes, "secret.md\n")?;
    let answering = sandbox.stand_in(command, script)?;
    let Run { result, notices } = sandbox.check_with(&answering, support::running());
    assert_eq!(
        result.err().map(|error| error.to_string()).as_deref(),
        Some(message)
    );
    assert_eq!(
        notices
            .iter()
            .filter(|notice| notice.kind() == "path_untrackable")
            .count(),
        1,
        "{:?}",
        lines(&notices)
    );
    Ok(())
}

/// Checks that a file edited after its stamp is stamped again once, or not
/// at all, as git answers about it: a status that lists no file of the plan,
/// or the file twice; a file gone before its time is read; and a name HEAD
/// holds as an object other than a file.
#[test_case(
    "status",
    r"printf ' M %s\0' wiki/.wiki/settings.json; exit 0",
    &[] ;
    "no file of the plan"
)]
#[test_case(
    "status",
    r"printf ' M %s\0' wiki/notes/edited.md wiki/notes/edited.md; exit 0",
    &["Restamped notes/edited.md: edited since its updated: stamp"] ;
    "one file twice"
)]
#[test_case("cat-file", r#"rm "$4/notes/edited.md""#, &[] ; "gone")]
#[test_case("cat-file", r"printf 'oid tree 0\n\n'; exit 0", &[] ; "folder in head")]
#[test_case(
    "ls-tree",
    r#"printf '160000 commit %s\tnotes/edited.md\0' "$(git -C "$4" rev-parse HEAD:./notes/edited.md)"; exit 0"#,
    &[] ;
    "submodule in head"
)]
fn a_file_is_restamped_as_git_answers_about_it(
    command: &str,
    script: &str,
    restamps: &[&str],
) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["edited"])])?;
    sandbox.commit()?;
    edit(&sandbox.path("notes/edited.md"), 7_200)?;
    let answering = sandbox.stand_in(command, script)?;
    let Run { result, notices } = sandbox.check_with(&answering, support::running());
    result?;
    let found: Vec<String> = lines(&notices)
        .into_iter()
        .filter(|line| line.starts_with("Restamped"))
        .collect();
    assert_eq!(found, restamps);
    Ok(())
}

/// Checks that HEAD's texts of every page of a folder, each edited since
/// its stamp, as after `wiki init`, and of a page in a folder beside it are
/// read with about one read of an object of git's per page, so the read
/// takes time linear in the folder's size: git reads no folder above a page
/// again for each page.
#[test]
fn the_heads_of_a_folder_of_edits_are_read_once_each() -> TestResult {
    let names: Vec<String> = (0..PAGES_EDITED).map(|page| format!("p{page}")).collect();
    let pages: Vec<&str> = names.iter().map(String::as_str).collect();
    let sandbox = Sandbox::new(&[("notes", &pages), ("other", &["alpha"])])?;
    sandbox.commit()?;
    // Only an object read from a pack is logged.
    sandbox.git(&["repack", "-a", "-d", "-q"])?;
    for page in &pages {
        edit(&sandbox.path(&format!("notes/{page}.md")), 7_200)?;
    }
    edit(&sandbox.path("other/alpha.md"), 7_200)?;
    let log = sandbox.top.join("reads");
    let traced = sandbox.traced(&log)?;
    let Run { result, notices } = sandbox.check_with(&traced, support::running());
    result?;
    let restamps = lines(&notices)
        .iter()
        .filter(|line| line.starts_with("Restamped"))
        .count();
    assert_eq!(restamps, PAGES_EDITED + 1);
    let reads = fs::read_to_string(&log)?.lines().count();
    assert!(reads < 2 * PAGES_EDITED, "{reads} reads");
    Ok(())
}

/// Checks that a missing folder before `..` never turns a scope into a
/// root update.
#[test_case("missing/.."; "a typed path")]
#[test_case("alias"; "a link")]
fn update_refuses_an_unreachable_scope(scope: &str) -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    let draft = sandbox.path("draft.md");
    fs::write(&draft, "Draft.\n")?;
    unix::fs::symlink("missing/..", sandbox.path("alias"))?;
    assert_eq!(
        sandbox
            .write(scope)
            .result
            .map_err(|error| error.to_string()),
        Err(format!("Wiki folder not found: '{scope}'"))
    );
    assert_eq!(fs::read(draft)?, b"Draft.\n");

    fs::create_dir(sandbox.path("missing"))?;
    assert!(texts(&sandbox.write(scope).result?).contains(&"draft.md"));
    Ok(())
}

/// Checks that a scope that names no folder fails the check at its
/// resolution, and a page that is not UTF-8 fails it at the plan, each in
/// v1's words.
#[test]
fn a_missing_scope_and_a_page_that_is_not_utf8_fail_the_check() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let Run { result, .. } = sandbox.check_scope("missing", &sandbox.git, support::running());
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err("Wiki folder not found: 'missing'".to_owned())
    );
    fs::write(sandbox.path("notes/alpha.md"), b"\xff\n")?;
    let Run { result, .. } = sandbox.check();
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err("notes/alpha.md: not valid UTF-8 at byte 0; re-save the file as UTF-8".to_owned())
    );
    Ok(())
}

/// Checks that a run asked to stop while `git status`, or git's read of
/// HEAD's objects or texts, is still running stops it and ends with the
/// interrupt, long before git would end.
#[test_case("status" ; "status")]
#[test_case("ls-tree" ; "head objects")]
#[test_case("cat-file" ; "head texts")]
fn a_slow_git_stops_at_the_interrupt(command: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.commit()?;
    edit(&sandbox.path("notes/alpha.md"), 7_200)?;
    let slow = sandbox.stand_in(command, "exec sleep 60")?;
    let interrupted = AtomicBool::new(false);
    let started = Instant::now();
    let result = thread::scope(|threads| {
        threads.spawn(|| {
            thread::sleep(Duration::from_millis(300));
            interrupted.store(true, Ordering::Release);
        });
        sandbox.check_with(&slow, Context::new(&interrupted)).result
    });
    assert!(
        matches!(result, Err(UpdateError::Interrupted(_))),
        "{result:?}"
    );
    assert!(started.elapsed() < DEADLINE, "{:?}", started.elapsed());
    Ok(())
}

/// Checks that a walk that fails, here at a wiki of its own below the scope,
/// gives up `git status`, which v1 never starts on that path: the run ends
/// with the refusal long before git would end.
#[test]
fn a_failed_walk_gives_up_git_status() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    fs::create_dir_all(sandbox.path("notes/inner/.wiki"))?;
    fs::write(sandbox.path("notes/inner/.wiki/settings.json"), "{}\n")?;
    sandbox.commit()?;
    let slow = sandbox.stand_in("status", "exec sleep 60")?;
    let started = Instant::now();
    let result = sandbox.check_with(&slow, support::running()).result;
    assert!(matches!(result, Err(UpdateError::Nested(_))), "{result:?}");
    assert!(started.elapsed() < DEADLINE, "{:?}", started.elapsed());
    Ok(())
}

/// Checks that a write of one folder refuses, before it writes, a FIFO it
/// would read and wait on: an index beside the scope, which the refresh of
/// the counts would meet after the writes, an attributes file `git status`
/// reads for the scope, from the repository's top folder down to the
/// folder of each tracked file below the scope, one the walk takes out
/// among them, and an ignore file the probes read, each besides the
/// repository's own and the global one.
#[test_case("wiki/other/_index.md", "other/_index.md" ; "an index beside the scope")]
#[test_case(".gitattributes", "../.gitattributes" ; "the top's attributes")]
#[test_case("wiki/.gitattributes", ".gitattributes" ; "the root's attributes")]
#[test_case("wiki/notes/.gitattributes", "notes/.gitattributes" ; "the scope's attributes")]
#[test_case("wiki/notes/deep/.gitattributes", "notes/deep/.gitattributes" ; "attributes below the scope")]
#[test_case("wiki/notes/.hidden/.gitattributes", "notes/.hidden/.gitattributes" ; "a dot folder's attributes")]
#[test_case("wiki/notes/.cache/kept/.gitattributes", "notes/.cache/kept/.gitattributes" ; "attributes above a tracked file")]
#[test_case(".git/info/attributes", "../.git/info/attributes" ; "the repository's attributes")]
#[test_case("home/git/attributes", "{top}/home/git/attributes" ; "the global attributes")]
#[test_case("wiki/notes/.gitignore", "notes/.gitignore" ; "the scope's ignore file")]
#[test_case(".git/info/exclude", "../.git/info/exclude" ; "the repository's ignore file")]
#[test_case("home/git/ignore", "{top}/home/git/ignore" ; "the global ignore file")]
fn a_fifo_a_write_of_one_folder_reads_is_refused_first(fifo: &str, shown: &str) -> TestResult {
    let sandbox = Sandbox::new(&[
        ("notes", &["alpha"]),
        ("notes/deep", &["beta"]),
        ("other", &["gamma"]),
    ])?;
    // Tracked files the walk takes out: in a dot folder, and two levels
    // below a folder that holds no file.
    for name in ["notes/.hidden/h.md", "notes/.cache/kept/z/f.md"] {
        fs::create_dir_all(sandbox.path(name).parent().unwrap_or(&sandbox.root))?;
        fs::write(sandbox.path(name), "Text.\n")?;
    }
    fs::create_dir_all(sandbox.top.join("home/git"))?;
    sandbox.commit()?;
    fs::write(sandbox.path("notes/new.md"), page_text("new"))?;
    let index = fs::read(sandbox.path("notes/_index.md"))?;
    if fifo.ends_with("_index.md") || fifo.ends_with("exclude") {
        fs::remove_file(sandbox.top.join(fifo))?;
    }
    support::fifo(&sandbox.top.join(fifo))?;
    let result = sandbox.write("notes").result;
    let shown = shown.replace("{top}", &sandbox.top.display().to_string());
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(format!("Cannot read {shown} (not a regular file)."))
    );
    assert_eq!(fs::read(sandbox.path("notes/_index.md"))?, index);
    assert!(!sandbox.path(counts::CACHE).exists());
    Ok(())
}

/// Checks that a FIFO among the files `git status` reads for the scope is
/// refused only once the walk is done, as v1 refuses it: a wiki of its own
/// that the walk reaches is refused first, and the untrackable check's
/// notes are said ahead of the refusal.
#[test_case(true ; "a wiki of its own")]
#[test_case(false ; "an untrackable page")]
fn a_fifo_git_status_reads_is_refused_after_the_walk(nested: bool) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    if nested {
        fs::create_dir_all(sandbox.path("notes/inner/.wiki"))?;
        fs::write(sandbox.path("notes/inner/.wiki/settings.json"), "{}\n")?;
    }
    sandbox.commit()?;
    let excludes = sandbox.top.join("home/git/ignore");
    fs::create_dir_all(excludes.parent().unwrap_or(&sandbox.top))?;
    for (path, text) in [
        (sandbox.path("notes/secret.md"), page_text("secret")),
        (excludes, "secret.md\n".to_owned()),
    ] {
        fs::write(path, text)?;
    }
    support::fifo(&sandbox.path(".gitattributes"))?;
    let Run { result, notices } = sandbox.check();
    if nested {
        assert!(matches!(result, Err(UpdateError::Nested(_))), "{result:?}");
    } else {
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("Cannot read .gitattributes (not a regular file).".to_owned())
        );
    }
    assert_eq!(
        notices
            .iter()
            .filter(|notice| notice.kind() == "path_untrackable")
            .count(),
        1,
        "{:?}",
        lines(&notices)
    );
    Ok(())
}

/// Checks that a write of one folder refuses, before it writes, an index
/// beside the scope that is a link reaching no file, which the refresh of
/// the counts would meet after the writes.
#[test]
fn a_broken_link_index_beside_the_scope_is_refused_first() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"]), ("other", &["gamma"])])?;
    sandbox.commit()?;
    fs::write(sandbox.path("notes/new.md"), page_text("new"))?;
    let index = fs::read(sandbox.path("notes/_index.md"))?;
    fs::remove_file(sandbox.path("other/_index.md"))?;
    unix::fs::symlink("gone.md", sandbox.path("other/_index.md"))?;
    let result = sandbox.write("notes").result;
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err("Cannot read other/_index.md (a broken link).".to_owned())
    );
    assert_eq!(fs::read(sandbox.path("notes/_index.md"))?, index);
    assert!(!sandbox.path(counts::CACHE).exists());
    Ok(())
}

/// Checks that a file the user's own excludes file ignores is noted where a
/// check walks it, and that a tracked file the same pattern ignores is not,
/// as git would commit it.
#[test]
fn a_path_the_users_own_excludes_ignore_is_noted() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["tracked"])])?;
    sandbox.commit()?;
    fs::write(sandbox.path("notes/secret.md"), page_text("secret"))?;
    let excludes = sandbox.top.join("home/git/ignore");
    fs::create_dir_all(excludes.parent().unwrap_or(&sandbox.top))?;
    fs::write(&excludes, "# mine\nsecret.md\ntracked.md\n")?;

    let Run { result, notices } = sandbox.check();
    result?;
    assert_eq!(
        notices.first(),
        Some(&Notice::PathUntrackable {
            path: b"notes/secret.md".to_vec(),
            source: excludes.as_os_str().as_encoded_bytes().to_vec(),
            line: 2,
            pattern: b"secret.md".to_vec(),
        })
    );
    assert_eq!(
        notices
            .iter()
            .filter(|notice| notice.kind() == "path_untrackable")
            .count(),
        1
    );
    Ok(())
}

/// Checks that the untrackable check notes no path where its probe against
/// git's index fails or names a negation as the last pattern of a hit, nor
/// where the walk holds no folder, and that it fails where git cannot be
/// started.
#[test]
fn the_untrackable_check_notes_only_what_git_ignores() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["tracked"])])?;
    sandbox.commit()?;
    fs::write(sandbox.path("notes/secret.md"), page_text("secret"))?;
    let excludes = sandbox.top.join("home/git/ignore");
    fs::create_dir_all(excludes.parent().unwrap_or(&sandbox.top))?;
    fs::write(&excludes, "secret.md\n")?;
    for script in [
        "exit 128",
        r"printf '%s\0' src 1 '!secret.md' ./notes/secret.md; exit 0",
    ] {
        let answering = sandbox.stand_in("-v", script)?;
        let Run { result, notices } = sandbox.check_with(&answering, support::running());
        result?;
        assert!(
            !notices
                .iter()
                .any(|notice| notice.kind() == "path_untrackable"),
            "{script}: {:?}",
            lines(&notices)
        );
    }

    let context = support::running();
    let empty = Tree {
        folders: Vec::new(),
        excluded: Vec::new(),
    };
    let mut notices = Vec::new();
    sweep::untrackable_rows(&sandbox.git, &sandbox.root, &empty, context, &mut notices)?;
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    // The one `git` on the `PATH` is one no one may run.
    let bin = sandbox.top.join("bin");
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o644))?;
    let unstartable = Git::new(support::vars(
        &sandbox.top.join("home"),
        bin.into_os_string(),
    ));
    let tree = sandbox.walk()?;
    let probed = sweep::untrackable_rows(&unstartable, &sandbox.root, &tree, context, &mut notices);
    assert!(matches!(probed, Err(SweepError::Git(_))), "{probed:?}");
    Ok(())
}

/// Checks that a pattern of the user's own excludes file that is not UTF-8
/// is noted as v1 notes it, with the surrogate escape of each byte that does
/// not decode, in the pattern and in its `repr` in the note's line.
#[test]
fn a_pattern_that_is_not_utf8_is_noted_with_surrogate_escapes() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["tracked"])])?;
    sandbox.commit()?;
    fs::write(sandbox.path("notes/secret.md"), page_text("secret"))?;
    let excludes = sandbox.top.join("home/git/ignore");
    fs::create_dir_all(excludes.parent().unwrap_or(&sandbox.top))?;
    fs::write(&excludes, b"secret[.\xff]md\n")?;

    let Run { result, notices } = sandbox.check();
    result?;
    let notice = Notice::PathUntrackable {
        path: b"notes/secret.md".to_vec(),
        source: excludes.as_os_str().as_encoded_bytes().to_vec(),
        line: 1,
        pattern: b"secret[.\xff]md".to_vec(),
    };
    assert_eq!(notices.first(), Some(&notice));
    assert!(
        notice
            .description()
            .contains(&format!(r"{}:1 'secret[.\udcff]md')", excludes.display())),
        "{}",
        notice.description()
    );
    Ok(())
}

/// Checks the refusals of a sweep: a wiki of the legacy layout, and a
/// settings file that is missing while git holds it, in HEAD or in the index
/// of a repository with no commit; a missing file git does not hold is no
/// refusal. git is asked from the nearest folder that exists, so it finds
/// the file of a root the working tree lacks too.
#[test]
fn a_sweep_refuses_the_legacy_layout_and_lost_settings() -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    let context = support::running();
    let settings = sandbox.path(".wiki/settings.json");
    fs::create_dir(sandbox.path("_config"))?;
    fs::write(sandbox.path("_config/settings.json"), "{}\n")?;
    assert!(matches!(
        sweep::refuse_legacy_layout(&sandbox.root),
        Err(SweepError::LegacyLayout)
    ));
    fs::remove_dir_all(sandbox.path("_config"))?;
    assert!(sweep::refuse_legacy_layout(&sandbox.root).is_ok());

    fs::remove_file(&settings)?;
    assert!(
        sweep::refuse_lost_settings(&sandbox.git, &sandbox.root, Asked::NotYet, context).is_ok()
    );
    fs::write(&settings, "{}\n")?;
    sandbox.git(&["init", "-q"])?;
    sandbox.git(&["add", "wiki/.wiki/settings.json"])?;
    fs::remove_file(&settings)?;
    assert!(matches!(
        sweep::refuse_lost_settings(&sandbox.git, &sandbox.root, Asked::NotYet, context),
        Err(SweepError::LostSettings)
    ));
    fs::write(&settings, "{}\n")?;
    sandbox.git(&["commit", "-q", "-m", "settings"])?;
    fs::remove_file(&settings)?;
    let Run { result, .. } = sandbox.check();
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(
            ".wiki/settings.json is missing, but git still holds it. Restore it from git \
            and rerun: the file is recreated with default settings only when git does not \
            hold it."
                .to_owned()
        )
    );
    fs::remove_dir_all(&sandbox.root)?;
    assert!(sweep::settings_in_git(
        &sandbox.git,
        &sandbox.root,
        context
    )?);
    Ok(())
}

/// Another writer claims a new index after planning. The write and the
/// refresh leave the link alone, even when its target is a readable file.
#[test_case(false ; "dangling")]
#[test_case(true ; "live")]
fn update_preserves_a_link_made_after_the_plan(live: bool) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    fs::create_dir(sandbox.path("fresh"))?;
    let tree = sandbox.walk()?;
    let plan = sandbox.plan(tree.clone())?;
    assert_eq!(changed(&plan), ["fresh/_index.md", "_index.md"]);
    let index = sandbox.path("fresh/_index.md");
    let target = sandbox.top.join("outside.md");
    if live {
        fs::write(&target, [0xff])?;
    }
    unix::fs::symlink(&target, &index)?;

    let Run { result, notices } = apply::apply(&sandbox.root, &plan, support::running());
    assert_eq!(texts(&result?), ["_index.md"]);
    assert_eq!(
        lines(&notices),
        ["Skipping fresh/_index.md: changed during update; re-run `wiki update`"]
    );
    let settings = sandbox.settings();
    let counts = update::refresh(
        &mut sandbox.listing(&settings),
        Some(&tree),
        support::running(),
    )
    .result?;
    assert!(counts.contains_key("_index.md"));
    assert!(!counts.contains_key("fresh/_index.md"));
    assert!(!sandbox.cache()?.contains("fresh/_index.md"));
    assert_eq!(fs::read_link(index)?, target);
    assert_eq!(target.exists(), live);
    if live {
        assert_eq!(fs::read(target)?, [0xff]);
    }
    Ok(())
}

/// Checks that a walked folder made unreadable once the writes are made, as
/// the counts are refreshed from the run's own walk, drops out of the cache
/// as a deleted folder would, and that the next run counts it again: the
/// stages of a write run in turn, and the folder is stripped of its
/// permissions between the writer and the refresh, which makes no cache
/// folder again.
#[test_case(&[("core", &["design"]), ("core/sub", &["deep"]), ("other", &["alpha"])] ; "leaf")]
#[test_case(&[("core", &["design"]), ("core/sub", &["deep"]), ("core/sub/leaf", &["tip"])] ; "nested")]
fn update_counts_skip_folder_unreadable_before_refresh(folders: &[(&str, &[&str])]) -> TestResult {
    let sandbox = Sandbox::new(folders)?;
    assert!(sandbox.write("").result?.is_empty());
    let converged = sandbox.cache()?;
    let settings = sandbox.settings();
    let mut counted =
        counts::load_counts(&mut sandbox.listing(&settings), None, support::running()).result?;
    counted.retain(|key, _| !key.starts_with("core/sub/"));
    let tree = sandbox.walk()?;
    let plan = sandbox.plan(tree.clone())?;
    let written = apply::apply(&sandbox.root, &plan, support::running()).result?;
    assert!(written.is_empty());
    let sub = sandbox.path("core/sub");
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o000))?;
    let Run { result, notices } = update::refresh(
        &mut sandbox.listing(&settings),
        Some(&tree),
        support::running(),
    );
    let cache = sandbox.cache();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o700))?;
    assert_eq!(result?, counted);
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    let cache = cache?;
    assert!(!cache.contains("core/sub/"), "{cache}");

    assert!(sandbox.write("").result?.is_empty());
    assert_eq!(sandbox.cache()?, converged);
    Ok(())
}

/// Checks that a root replaced by a file or a link to another wiki after
/// the walk, before the plan, is never planned, written or counted through:
/// the stages of a write run in turn, and none writes a file or says a
/// thing. The other wiki's files stay as they were: a cache it lacks is not
/// made through the link, and one it holds is not emptied. A later write
/// through the link writes nothing either.
#[test_case("file", false ; "file")]
#[test_case("symlink", false ; "symlink_bare")]
#[test_case("symlink", true ; "symlink_cached")]
fn update_survives_root_replaced_after_walk(replacement: &str, linked_cache: bool) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let other = Sandbox::new(&[("notes", &["alpha"])])?;
    if linked_cache {
        assert!(other.write("").result?.is_empty());
    }
    fs::write(other.path("notes/alpha.md"), "# alpha\n\nraw\n")?;
    let before = files_below(&other.root)?;
    assert_eq!(
        before.contains_key(Path::new(counts::CACHE).join(counts::COUNTS).as_path()),
        linked_cache
    );
    let tree = sandbox.walk()?;
    fs::remove_dir_all(&sandbox.root)?;
    if replacement == "file" {
        fs::write(&sandbox.root, "raw\n")?;
    } else {
        unix::fs::symlink(&other.root, &sandbox.root)?;
    }
    let plan = sandbox.plan(tree.clone())?;
    assert!(changed(&plan).is_empty());
    assert!(plan.notices().is_empty(), "{:?}", lines(plan.notices()));
    let written = apply::apply(&sandbox.root, &plan, support::running()).result?;
    assert!(written.is_empty());
    let settings = sandbox.settings();
    let Run { result, notices } = update::refresh(
        &mut sandbox.listing(&settings),
        Some(&tree),
        support::running(),
    );
    assert!(result?.is_empty());
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    assert_eq!(files_below(&other.root)?, before);

    // A file in the root's place stays; a link is written through no more
    // by a later write.
    if replacement == "file" {
        assert_eq!(fs::read(&sandbox.root)?, b"raw\n");
    } else {
        let Run { result, notices } = sandbox.write("");
        assert!(result?.is_empty());
        assert!(notices.is_empty(), "{:?}", lines(&notices));
        assert_eq!(files_below(&other.root)?, before);
    }
    Ok(())
}

/// Concurrent updates can both see missing settings. Only the writer
/// that creates the file should report restoring it.
#[test]
fn concurrent_updates_report_one_settings_restore() -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    let settings = sandbox.path(".wiki/settings.json");
    fs::remove_file(&settings)?;
    let start = Barrier::new(2);
    let restore = || {
        start.wait();
        sweep::ensure_settings(
            &sandbox.git,
            &sandbox.root,
            Asked::NotHeld,
            support::running(),
        )
    };
    let (first, second) = thread::scope(|threads| {
        let other = threads.spawn(restore);
        (
            restore(),
            other.join().expect("the other update should finish"),
        )
    });
    assert_ne!(first?.is_some(), second?.is_some());
    assert_eq!(fs::read_to_string(settings)?, "{}\n");
    Ok(())
}

/// A save between reading the defaults and restoring the marker must not
/// let the default plan adopt a newly excluded page.
#[test_case("exclude" ; "new exclusions")]
#[test_case("defaults" ; "same defaults")]
#[test_case("seed" ; "reordered naming defaults")]
fn a_competing_settings_save_governs_the_write(policy: &str) -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    let marker = sandbox.path(".wiki/settings.json");
    fs::remove_file(&marker)?;
    let index = sandbox.path("_index.md");
    let before = fs::read(&index)?;
    let page = sandbox.path("secret/page.md");
    fs::create_dir(sandbox.path("secret"))?;
    fs::write(&page, "My notes.\n")?;
    let settings = sandbox.settings();
    settings.validate()?;
    let saved = match policy {
        "defaults" => "{ }\n".to_owned(),
        "seed" => json::dumps(
            &Value::Dict(init::naming_defaults()),
            json::DumpOptions {
                sort_keys: true,
                ..json::DumpOptions::default()
            },
        ),
        "exclude" => r#"{"exclude": {"patterns": ["secret"]}}"#.to_owned(),
        _ => anyhow::bail!("unknown policy {policy}"),
    };
    fs::write(&marker, &saved)?;
    let Run { result, notices } = update::write(
        &mut sandbox.listing(&settings),
        &settings,
        "",
        Some(LATER),
        support::running(),
    );
    if policy != "exclude" {
        result?;
        assert!(fs::read_to_string(&page)?.contains("name: secret/page"));
        assert!(fs::read_to_string(&index)?.contains("secret/_index"));
    } else {
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err(".wiki/settings.json changed during the run. Rerun the command.".to_owned())
        );
        assert_eq!(fs::read(&page)?, b"My notes.\n");
        assert!(!sandbox.path("secret/_index.md").exists());
        assert_eq!(fs::read(&index)?, before);
    }
    assert_eq!(fs::read_to_string(&marker)?, saved);
    assert!(
        !notices
            .iter()
            .any(|notice| matches!(notice, Notice::SettingsRestore { .. }))
    );
    Ok(())
}

/// A live link stays in place if its target disappears during the walk.
#[test]
fn a_settings_link_that_loses_its_target_is_preserved() -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    let marker = sandbox.path(".wiki/settings.json");
    fs::remove_file(&marker)?;
    let target = sandbox.top.join("settings.json");
    fs::write(&target, r#"{"titles": {"required": true}}"#)?;
    unix::fs::symlink(&target, &marker)?;
    let page = sandbox.path("bare.md");
    fs::write(&page, "My notes.\n")?;
    sandbox.git(&["init", "-q"])?;
    let git = sandbox.stand_in("check-ignore", &format!("rm -f '{}'", target.display()))?;
    let Run { result, .. } = sandbox.write_with("", &git);
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(".wiki/settings.json changed during the run. Rerun the command.".to_owned())
    );
    assert_eq!(fs::read_link(marker)?, target);
    assert!(!target.exists());
    assert_eq!(fs::read(page)?, b"My notes.\n");
    Ok(())
}

/// An edit while git checks stamps invalidates the plan after the walk.
#[test]
fn settings_saved_after_planning_stop_page_writes() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["edited"])])?;
    sandbox.commit()?;
    edit(&sandbox.path("notes/edited.md"), 7_200)?;
    let page = sandbox.path("notes/bare.md");
    fs::write(&page, "My notes.\n")?;
    let marker = sandbox.path(".wiki/settings.json");
    let saved = r#"{"exclude": {"patterns": ["notes"]}}"#;
    let git = sandbox.stand_in(
        "cat-file",
        &format!("printf '%s' '{saved}' > '{}'", marker.display()),
    )?;
    let Run { result, .. } = sandbox.write_with("", &git);
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(".wiki/settings.json changed during the run. Rerun the command.".to_owned())
    );
    assert_eq!(fs::read_to_string(marker)?, saved);
    assert_eq!(fs::read(page)?, b"My notes.\n");
    assert!(!fs::read_to_string(sandbox.path("notes/_index.md"))?.contains("bare"));
    Ok(())
}

/// Checks that a write restores a missing settings file before its plan,
/// with its notice first, and keeps both on a run that then fails: the
/// plan's notices are dropped at the refusal of a conflict marker, and the
/// restored file stays.
#[test_case(false ; "no settings folder")]
#[test_case(true ; "a dangling settings link")]
fn a_restored_settings_file_and_its_notice_outlast_a_failed_run(dangling: bool) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let settings = sandbox.path(".wiki/settings.json");
    let alpha = sandbox.path("notes/alpha.md");
    let converged = fs::read_to_string(&alpha)?;
    if dangling {
        fs::remove_file(&settings)?;
        unix::fs::symlink("absent.json", &settings)?;
    } else {
        fs::remove_dir_all(sandbox.path(".wiki"))?;
    }
    fs::write(sandbox.path("notes/bare.md"), "Text.\n")?;
    fs::write(&alpha, "<<<<<<< HEAD\n")?;
    let Run { result, notices } = sandbox.write("");
    assert!(
        matches!(result, Err(UpdateError::Conflicted(_))),
        "{result:?}"
    );
    assert_eq!(
        lines(&notices),
        ["Restored missing .wiki/settings.json ({} -- all defaults)"]
    );
    assert_eq!(fs::read_to_string(&settings)?, "{}\n");
    assert!(!settings.is_symlink());
    assert!(!sandbox.path(".wiki/absent.json").exists());

    // The next run finds the file and restores nothing.
    fs::write(&alpha, converged)?;
    let Run { result, notices } = sandbox.write("");
    assert_eq!(texts(&result?), ["notes/bare.md", "notes/_index.md"]);
    assert!(
        lines(&notices)
            .iter()
            .all(|line| !line.starts_with("Restored")),
        "{:?}",
        lines(&notices)
    );
    Ok(())
}

/// Checks that a settings file the file system cannot reach is not
/// restored, and fails the write in v1's words; that one that cannot be
/// written fails it, and so does one whose folder cannot be made, with the
/// error of the folder, as Python words it; that a run asked to stop
/// writes none; and that a missing one is restored once.
#[test]
fn a_settings_file_that_cannot_be_restored_fails_the_write() -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    let context = support::running();
    let folder = sandbox.path(".wiki");
    fs::remove_file(folder.join("settings.json"))?;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000))?;
    let reached = sweep::ensure_settings(&sandbox.git, &sandbox.root, Asked::NotYet, context);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    assert_eq!(
        reached.map_err(|error| error.to_string()),
        Err("Cannot read .wiki/settings.json (Permission denied).".to_owned())
    );

    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500))?;
    let written = sweep::ensure_settings(&sandbox.git, &sandbox.root, Asked::NotYet, context);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
    assert!(
        matches!(written, Err(SweepError::SettingsWrite(_))),
        "{written:?}"
    );

    fs::remove_dir(&folder)?;
    unix::fs::symlink(sandbox.path("nowhere"), &folder)?;
    let made = sweep::ensure_settings(&sandbox.git, &sandbox.root, Asked::NotYet, context);
    assert_eq!(
        made.map_err(|error| error.to_string()),
        Err(format!("[Errno 17] File exists: '{}'", folder.display()))
    );
    fs::remove_file(&folder)?;
    let stopped = sweep::ensure_settings(
        &sandbox.git,
        &sandbox.root,
        Asked::NotYet,
        Context::new(&STOPPED),
    );
    assert!(
        matches!(stopped, Err(SweepError::Interrupted(_))),
        "{stopped:?}"
    );
    assert!(!folder.join("settings.json").exists());
    assert!(matches!(
        sweep::ensure_settings(&sandbox.git, &sandbox.root, Asked::NotYet, context),
        Ok(Some(Notice::SettingsRestore { .. }))
    ));
    assert!(matches!(
        sweep::ensure_settings(&sandbox.git, &sandbox.root, Asked::NotYet, context),
        Ok(None)
    ));
    Ok(())
}

/// Checks that a write writes what a check lists, in the same order, says
/// where it made the cache folder again, and that a second write and a
/// check then find nothing to change, with the cache left as it is.
#[test]
fn a_write_writes_what_a_check_lists_and_converges() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"]), ("notes/sub", &["beta"])])?;
    fs::write(sandbox.path("notes/bare.md"), "# Bare\n\nText.\n")?;
    fs::write(
        sandbox.path("notes/sub/crlf.md"),
        page_text("crlf").replace('\n', "\r\n"),
    )?;
    let pending = sandbox.check().result?;
    let Run { result, notices } = sandbox.write("");
    assert_eq!(result?, pending);
    assert_eq!(
        lines(&notices).last().map(String::as_str),
        Some("Recreated .wiki/cache/ (derived counts cache)")
    );
    let cache = sandbox.cache()?;

    let Run { result, notices } = sandbox.write("");
    assert!(result?.is_empty());
    assert!(notices.is_empty(), "{:?}", lines(&notices));
    assert!(sandbox.check().result?.is_empty());
    assert_eq!(sandbox.cache()?, cache);
    Ok(())
}

/// Checks that a write of one folder refreshes the counts of the whole wiki
/// from the walk it made before its writes: a file of another folder is
/// counted too, and a file written by the run is counted as written.
#[test]
fn a_scoped_write_counts_the_whole_wiki_after_its_writes() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"]), ("other", &["beta"])])?;
    fs::write(sandbox.path("notes/bare.md"), "one two three\n")?;
    let Run { result, .. } = sandbox.write("notes");
    assert_eq!(texts(&result?), ["notes/bare.md", "notes/_index.md"]);
    let settings = sandbox.settings();
    let counts =
        counts::load_counts(&mut sandbox.listing(&settings), None, support::running()).result?;
    assert!(counts.contains_key("other/beta.md"), "{counts:?}");
    assert_eq!(counts.get("notes/bare.md"), Some(&5));
    let cache = sandbox.cache()?;
    assert!(cache.contains("\"other/beta.md\""), "{cache}");
    Ok(())
}

/// Checks that a write counts the words from its own walk of the whole wiki,
/// made before its writes, as v1 counts them: the walk it planned from where
/// the scope is the whole wiki, and the walk of its refusals where it is one
/// folder. A page made while git reads HEAD's text of a page edited since
/// its stamp, which both runs stamp again, is counted by neither.
#[test_case("" ; "whole wiki")]
#[test_case("notes" ; "one folder")]
fn a_write_counts_no_page_made_after_its_walk(name: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["edited"]), ("other", &["alpha"])])?;
    sandbox.commit()?;
    edit(&sandbox.path("notes/edited.md"), 7_200)?;
    let late = sandbox.path("other/late.md");
    let git = sandbox.stand_in(
        "cat-file",
        &format!("printf 'one two\\n' > '{}'", late.display()),
    )?;
    let Run { result, notices } = sandbox.write_with(name, &git);
    assert_eq!(texts(&result?), ["notes/edited.md"]);
    assert!(
        lines(&notices)
            .contains(&"Restamped notes/edited.md: edited since its updated: stamp".to_owned()),
        "{:?}",
        lines(&notices)
    );
    assert!(late.exists());
    let cache = sandbox.cache()?;
    assert!(cache.contains("\"other/alpha.md\""), "{cache}");
    assert!(!cache.contains("\"other/late.md\""), "{cache}");
    Ok(())
}

/// Checks that a write of a wiki whose settings file is missing asks git
/// once whether it holds the file, as v1 asks once a run, though the run
/// refuses a lost file before its walk and again as it restores the file;
/// and that it restores it.
#[test_case("" ; "whole wiki")]
#[test_case("notes" ; "one folder")]
fn a_write_asks_git_once_whether_it_holds_a_missing_settings_file(name: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    fs::remove_file(sandbox.path(".wiki/settings.json"))?;
    sandbox.commit()?;
    let asks = sandbox.top.join("asks");
    // The read of the scope's tracked files is a listing too, so the ask is
    // told by the tree it lays over the index.
    let script = format!("echo >> '{}'", asks.display());
    let git = sandbox.stand_in("--with-tree=HEAD", &script)?;
    let Run { result, notices } = sandbox.write_with(name, &git);
    result?;
    assert_eq!(
        lines(&notices).first().map(String::as_str),
        Some("Restored missing .wiki/settings.json ({} -- all defaults)")
    );
    assert_eq!(fs::read(&asks)?, b"\n");
    Ok(())
}

/// Checks that a write of one folder with a folder outside it that cannot
/// be listed writes the files of its scope, and then fails as the refresh
/// of the counts walks the whole wiki, in v1's words: the refusal of a name
/// that is not UTF-8 anywhere in the wiki passes the folder over.
#[test]
fn a_scoped_write_meets_a_folder_it_cannot_list_at_the_refresh() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"]), ("other", &["beta"])])?;
    fs::write(sandbox.path("notes/bare.md"), "Text.\n")?;
    let other = sandbox.path("other");
    fs::set_permissions(&other, fs::Permissions::from_mode(0o000))?;
    let Run { result, .. } = sandbox.write("notes");
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700))?;
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(format!(
            "[Errno 13] Permission denied: '{}'",
            other.display()
        ))
    );
    assert!(fs::read_to_string(sandbox.path("notes/bare.md"))?.starts_with("---\n"));
    Ok(())
}

/// Checks that an index that is a link to a page of its folder is refused
/// before anything is written, naming the index and the page: a run would
/// read and write the one file both as the index and as the page, and no run
/// would converge.
#[test]
fn an_index_linked_to_a_page_is_refused_before_any_write() -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    fs::create_dir(sandbox.path("b"))?;
    fs::write(sandbox.path("b/p.md"), "# Bare\n\nbody\n")?;
    unix::fs::symlink("p.md", sandbox.path("b/_index.md"))?;
    let Run { result, .. } = sandbox.write("");
    assert_eq!(
        result.err().map(|error| error.to_string()).as_deref(),
        Some("Cannot read b/_index.md (the same file as b/p.md).")
    );
    assert_eq!(
        fs::read_to_string(sandbox.path("b/p.md"))?,
        "# Bare\n\nbody\n"
    );
    Ok(())
}

/// Checks that an index that is a link to a file out of the wiki is refused
/// before anything is written, by a write of the whole wiki or of another
/// folder: a run would write the file's text into the regular index it puts
/// in the link's place, so a private file a clone's committed link leads to
/// would be staged in the tree.
#[test_case("" ; "the whole wiki")]
#[test_case("notes" ; "another folder")]
fn an_index_linked_out_of_the_wiki_is_refused_before_any_write(scope: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    sandbox.commit()?;
    fs::write(sandbox.path("notes/new.md"), page_text("new"))?;
    let index = fs::read(sandbox.path("notes/_index.md"))?;
    fs::write(
        sandbox.top.join("private.md"),
        "# Private\n\nprivate notes\n",
    )?;
    fs::create_dir(sandbox.path("b"))?;
    unix::fs::symlink("../../private.md", sandbox.path("b/_index.md"))?;
    let Run { result, .. } = sandbox.write(scope);
    assert_eq!(
        result.err().map(|error| error.to_string()).as_deref(),
        Some("Cannot read b/_index.md (a symlink).")
    );
    assert!(fs::symlink_metadata(sandbox.path("b/_index.md"))?.is_symlink());
    assert_eq!(fs::read(sandbox.path("notes/_index.md"))?, index);
    assert!(!sandbox.path(counts::CACHE).exists());
    Ok(())
}

/// Checks that a new index in a folder with a default ACL takes the mode the
/// ACL gives an ordinary create, as v1's does: `u::rwx,g::rwx,o::---` gives
/// 0660 whatever the umask.
#[cfg(target_os = "linux")]
#[test]
fn a_new_index_takes_the_mode_a_default_acl_gives() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let fresh = sandbox.path("fresh");
    fs::create_dir(&fresh)?;
    support::default_acl(&fresh, "u::rwx,g::rwx,o::---")?;
    fs::write(fresh.join("bare.md"), "Text.\n")?;
    let Run { result, .. } = sandbox.write("");
    assert!(texts(&result?).contains(&"fresh/_index.md"));
    let mode = fs::metadata(fresh.join("_index.md"))?.permissions().mode() & 0o777;
    assert_eq!(mode, 0o660, "{mode:o}");
    Ok(())
}

/// Checks that a write of a wiki whose root is gone before its walk makes
/// the root again with its settings file, walks it again and writes its
/// index, as v1 does: the restore says so first, then the new index and
/// the cache folder made again.
#[test]
fn a_write_restores_a_root_gone_before_its_walk() -> TestResult {
    let sandbox = Sandbox::new(&[])?;
    fs::remove_dir_all(&sandbox.root)?;
    let Run { result, notices } = sandbox.write("");
    assert_eq!(texts(&result?), ["_index.md"]);
    assert_eq!(
        lines(&notices),
        [
            "Restored missing .wiki/settings.json ({} -- all defaults)",
            "New index: _index.md (fill in its desc)",
            "Recreated .wiki/cache/ (derived counts cache)",
        ]
    );
    assert_eq!(
        fs::read_to_string(sandbox.path(".wiki/settings.json"))?,
        "{}\n"
    );
    assert!(fs::read_to_string(sandbox.path("_index.md"))?.starts_with("---\nname: wiki\n"));
    Ok(())
}

/// Checks that a FIFO that stands as the counts cache holds no entry and
/// holds the write in no open: the refresh counts every page and writes the
/// cache over it.
#[test]
fn a_fifo_as_the_counts_cache_holds_no_entry() -> TestResult {
    let sandbox = Sandbox::new(&[("notes", &["alpha"])])?;
    let cache = sandbox.path(counts::CACHE);
    fs::create_dir_all(&cache)?;
    support::fifo(&cache.join(counts::COUNTS))?;
    let Run { result, .. } = sandbox.write("");
    assert!(result?.is_empty());
    assert!(fs::metadata(cache.join(counts::COUNTS))?.is_file());
    assert!(sandbox.cache()?.contains("\"notes/alpha.md\""));
    Ok(())
}
