//! Tests for the git helper and the gitignore fence.
//!
//! The first is v1's test of its helper, routed here. The rest run the
//! helper on git as it is found on the tests' own `PATH`, in repositories
//! of their own, or on a stand-in `git` that a test writes to a folder it
//! puts first on the helper's `PATH`, which records what it was given or
//! behaves as no real git does on demand. Every wait on a child is bounded.

use std::collections::BTreeSet;
use std::collections::HashSet;
use std::error::Error as _;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::fs::FileTimes;
use std::io;
use std::os::unix;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::panic;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::child::Finished;
use wiki_core::child::RunChildError;
use wiki_core::exclusion::Exclusions;
use wiki_core::git;
use wiki_core::git::FolderFence;
use wiki_core::git::Git;
use wiki_core::git::IgnoreProbe;
use wiki_core::git::InputError;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

/// The longest a test waits on a child, far above the time it needs.
const DEADLINE: Duration = Duration::from_secs(60);

/// A temporary folder that holds a test's repositories, the home directory
/// its git reads, and the folder of a stand-in `git`.
struct Sandbox {
    _guard: TempDir,
    /// The folder, resolved.
    top: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox, with its home directory.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made"
    )]
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        fs::create_dir(top.join("home"))?;
        Ok(Self { _guard: guard, top })
    }

    /// Returns the path `relative` names in the sandbox.
    fn path(&self, relative: &str) -> PathBuf {
        self.top.join(relative)
    }

    /// Returns the environment of a run whose `PATH` is `path`, whose home
    /// is the sandbox's, and which also holds `vars`.
    fn vars(&self, path: OsString, vars: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        let home = self.path("home").into_os_string();
        let mut all = vec![
            (OsString::from("PATH"), path),
            (OsString::from("HOME"), home.clone()),
            (OsString::from("XDG_CONFIG_HOME"), home),
        ];
        all.extend(
            vars.iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value))),
        );
        all
    }

    /// Returns the helper of a run that finds git on the tests' own `PATH`
    /// and whose environment also holds `vars`.
    fn git(&self, vars: &[(&str, &str)]) -> Git {
        Git::new(self.vars(support::path(), vars))
    }

    /// Writes a stand-in `git` that runs the shell `script`, and returns the
    /// helper of a run that finds it first on its `PATH`, with the system's
    /// tools after it.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fn stand_in(&self, script: &str, vars: &[(&str, &str)]) -> TestResult<Git> {
        let bin = self.path("bin");
        fs::create_dir_all(&bin)?;
        let program = bin.join("git");
        fs::write(&program, format!("#!/bin/sh\n{script}"))?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let mut path = bin.into_os_string();
        path.push(":/usr/bin:/bin");
        Ok(Git::new(self.vars(path, vars)))
    }

    /// Makes the folder `relative` a repository of its own, and returns it.
    fn repository(&self, relative: &str) -> TestResult<PathBuf> {
        let folder = self.path(relative);
        fs::create_dir_all(&folder)?;
        succeed(&self.git(&[]), &folder, &["init", "-q"])?;
        Ok(folder)
    }
}

/// Runs git with `args` in `cwd` through `git`, and fails unless it ends
/// with status 0.
fn succeed(git: &Git, cwd: &Path, args: &[&str]) -> TestResult<Finished> {
    let finished = git
        .run(cwd, args, None, support::running())?
        .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
    anyhow::ensure!(
        finished.status.success(),
        "git {args:?} should succeed: {}",
        String::from_utf8_lossy(&finished.stderr)
    );
    Ok(finished)
}

/// Returns the set of `paths`, as the fence holds paths.
fn paths<'a>(paths: impl IntoIterator<Item = &'a [u8]>) -> HashSet<Vec<u8>> {
    paths.into_iter().map(<[u8]>::to_vec).collect()
}

/// Sends `signal` to the process `pid`, and returns whether it was sent:
/// with `-0`, whether the process exists.
#[expect(
    clippy::disallowed_methods,
    reason = "the test signals a process through `kill` on its own `PATH`"
)]
fn kill(signal: &str, pid: &str) -> TestResult<bool> {
    let mut command = Command::new("kill");
    command.args([signal, pid]).env_clear();
    command.env("PATH", support::path());
    Ok(command.output()?.status.success())
}

/// Checks that a caller's `GIT_OPTIONAL_LOCKS=0` keeps the helper's reads
/// off the index: a plain status rewrites a stale index under `index.lock`,
/// which fails a concurrent `git add` or commit in the same repository.
#[test_case(None; "default")]
#[test_case(Some("0"); "off")]
fn optional_lock_setting_reaches_git(optional_locks: Option<&str>) -> TestResult {
    let sandbox = Sandbox::new()?;
    let repository = sandbox.repository("repository")?;
    let page = repository.join("page.md");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(&page, "# Page\n")?;
    succeed(&sandbox.git(&[]), &repository, &["add", "page.md"])?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test dates a file an hour before the clock, which no stamp reads"
    )]
    let stale = SystemTime::now() - Duration::from_secs(3600);
    let times = FileTimes::new().set_accessed(stale).set_modified(stale);
    fs::File::options()
        .write(true)
        .open(&page)?
        .set_times(times)?;
    let index = repository.join(".git/index");
    let before = fs::read(&index)?;

    let vars: Vec<(&str, &str)> = optional_locks
        .map(|value| ("GIT_OPTIONAL_LOCKS", value))
        .into_iter()
        .collect();
    succeed(&sandbox.git(&vars), &repository, &["status", "--porcelain"])?;
    assert_eq!(fs::read(&index)? == before, optional_locks == Some("0"));
    Ok(())
}

/// Checks that the fence's probe runs git with v1's arguments, writes each
/// candidate as `./<path>` and a NUL, and hands git the run's environment
/// alone, less every variable of git but the two that restrict it: git sees
/// only those and what the stand-in's shell sets itself, never a variable
/// of the test's own process.
#[test]
fn the_fence_runs_git_with_v1s_arguments_and_a_scrubbed_environment() -> TestResult {
    let sandbox = Sandbox::new()?;
    let record = sandbox.path("record");
    fs::create_dir(&record)?;
    let script = format!(
        "printf '%s\\0' \"$@\" > '{record}/argv'\n\
         env > '{record}/env'\n\
         cat > '{record}/stdin'\n\
         exit 1\n",
        record = record.display()
    );
    let vars = [
        ("GIT_DIR", "/elsewhere/.git"),
        ("GIT_WORK_TREE", "/elsewhere"),
        ("GIT_INDEX_FILE", "/elsewhere/index"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CEILING_DIRECTORIES", "/ceiling"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GITLESS", "kept"),
        ("git_dir", "kept"),
        ("KEPT", "kept"),
    ];
    let git = sandbox.stand_in(&script, &vars)?;
    let root = sandbox.path("wiki");
    fs::create_dir_all(root.join("b"))?;
    fs::File::create(root.join("a.md"))?;
    fs::File::create(root.join("b/c.md"))?;
    let exclusions = Exclusions::new(Vec::new());
    let mut listing = Listing::new(root.clone(), PatternSource::Patterns(&exclusions), &git);
    let probe = listing.fence(support::running());

    assert!(probe.result?.is_empty());
    assert!(probe.notices.is_empty());
    let argv = fs::read(record.join("argv"))?;
    let mut expected = Vec::new();
    for arg in [
        OsStr::new("-c"),
        OsStr::new("safe.bareRepository=explicit"),
        OsStr::new("-C"),
        root.as_os_str(),
        OsStr::new("--no-optional-locks"),
        OsStr::new("-c"),
        OsStr::new("core.excludesFile=/dev/null"),
        OsStr::new("check-ignore"),
        OsStr::new("-z"),
        OsStr::new("--stdin"),
        OsStr::new("--no-index"),
    ] {
        expected.extend_from_slice(arg.as_bytes());
        expected.push(0);
    }
    assert_eq!(argv, expected);
    assert_eq!(
        fs::read(record.join("stdin"))?,
        b"./.\0./_index.md\0./a.md\0./b\0./b/c.md\0"
    );
    let recorded = String::from_utf8(fs::read(record.join("env"))?)?;
    let names: BTreeSet<&str> = recorded
        .split('\n')
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        .collect();
    let shell = BTreeSet::from(["OLDPWD", "PWD", "SHLVL", "_"]);
    let passed: Vec<&str> = names.difference(&shell).copied().collect();
    assert_eq!(
        passed,
        [
            "GITLESS",
            "GIT_CEILING_DIRECTORIES",
            "GIT_OPTIONAL_LOCKS",
            "HOME",
            "KEPT",
            "PATH",
            "XDG_CONFIG_HOME",
            "git_dir"
        ]
    );
    Ok(())
}

/// Checks that a probe of more candidates than a pipe holds, whose answer
/// fills a pipe too, ends with every match: the helper reads git's output
/// while it writes git's input.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_probe_larger_than_a_pipe_neither_blocks_nor_drops_a_match() -> TestResult {
    let sandbox = Sandbox::new()?;
    let repository = sandbox.repository("repository")?;
    fs::write(repository.join(".gitignore"), "ignored-*\n")?;
    let candidates: Vec<String> = (0..6_000)
        .map(|number| {
            let kind = if number % 4 == 0 { "kept" } else { "ignored" };
            format!("{kind}-{number:05}/a-page-of-the-wiki.md")
        })
        .collect();
    let expected: HashSet<Vec<u8>> = candidates
        .iter()
        .filter(|candidate| candidate.starts_with("ignored-"))
        .map(|candidate| candidate.as_bytes().to_vec())
        .collect();
    assert!(expected.iter().map(Vec::len).sum::<usize>() > 1 << 17);

    let git = sandbox.git(&[]);
    let (sender, received) = mpsc::channel();
    thread::spawn(move || {
        let probe = git::check_ignore(&git, &repository, &candidates, support::running());
        // The test fails on the deadline below if this never arrives.
        let _ = sender.send(probe);
    });
    let probe = received.recv_timeout(DEADLINE)??;

    assert_eq!(probe, IgnoreProbe::Matched(expected));
    Ok(())
}

/// Checks that a name that is no UTF-8 goes to git as its bytes, and that
/// git's match comes back as the same bytes.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_name_that_is_no_utf8_reaches_git_and_returns_undecoded() -> TestResult {
    let sandbox = Sandbox::new()?;
    let repository = sandbox.repository("repository")?;
    fs::write(repository.join(".gitignore"), "caf*.md\n")?;
    let name: &[u8] = b"caf\xe9.md";

    let probe = git::check_ignore(
        &sandbox.git(&[]),
        &repository,
        [name, b"page.md", b":caf.md"],
        support::running(),
    )?;

    assert_eq!(probe, IgnoreProbe::Matched(paths([name])));
    Ok(())
}

/// Checks that a child that exits without reading its stdin is judged by
/// its status alone: the helper's write into the closed pipe is no failure.
#[test_case(0, "printf './x.md\\0'\n", &[b"x.md"]; "matched")]
#[test_case(1, "", &[]; "none matched")]
fn a_child_that_closes_its_stdin_is_judged_by_its_status(
    status: u8,
    output: &str,
    matched: &[&[u8]],
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let git = sandbox.stand_in(&format!("{output}exit {status}\n"), &[])?;
    let candidates = (0..50_000).map(|number| format!("page-{number}.md"));

    let probe = git::check_ignore(&git, &sandbox.top, candidates, support::running())?;

    assert_eq!(probe, IgnoreProbe::Matched(paths(matched.iter().copied())));
    Ok(())
}

/// How the git of a failed probe fails.
#[derive(Debug, Clone, Copy)]
enum Failure {
    /// No git is on the `PATH`.
    Missing,
    /// git exits with a status other than 0 and 1.
    Status,
    /// The real git meets a `.git` that is no repository.
    Broken,
}

/// Checks that a probe git gives no answer to applies no fence, and is
/// reported as unavailable only where a repository encloses the root.
#[test_case(Failure::Missing, false, IgnoreProbe::NoRepository; "git missing outside a repository")]
#[test_case(Failure::Missing, true, IgnoreProbe::Unavailable; "git missing in a repository")]
#[test_case(Failure::Status, false, IgnoreProbe::NoRepository; "git fails outside a repository")]
#[test_case(Failure::Status, true, IgnoreProbe::Unavailable; "git fails in a repository")]
#[test_case(Failure::Broken, true, IgnoreProbe::Unavailable; "git cannot read the repository")]
fn a_probe_without_an_answer_applies_no_fence(
    failure: Failure,
    repository: bool,
    expected: IgnoreProbe,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.path("checkout/wiki");
    fs::create_dir_all(&root)?;
    if repository {
        let marker = sandbox.path("checkout/.git");
        match failure {
            #[expect(
                clippy::disallowed_methods,
                reason = "the test writes the files of the tree it builds, which nothing reads yet"
            )]
            Failure::Broken => fs::write(marker, "")?,
            Failure::Missing | Failure::Status => fs::create_dir(marker)?,
        }
    }
    let git = match failure {
        Failure::Missing => Git::new(sandbox.vars(sandbox.path("home").into_os_string(), &[])),
        Failure::Status => sandbox.stand_in("exit 2\n", &[])?,
        Failure::Broken => sandbox.git(&[]),
    };

    let probe = git::check_ignore(&git, &root, [b"page.md"], support::running())?;

    assert_eq!(probe, expected);
    assert!(expected.into_fence().is_empty());
    Ok(())
}

/// Checks that the real git outside any repository answers no fence.
#[test]
fn outside_a_repository_no_fence_applies() -> TestResult {
    let sandbox = Sandbox::new()?;
    let top = sandbox.top.to_string_lossy();
    let git = sandbox.git(&[("GIT_CEILING_DIRECTORIES", &top)]);

    let probe = git::check_ignore(&git, &sandbox.top, [b"page.md"], support::running())?;

    assert_eq!(probe, IgnoreProbe::NoRepository);
    Ok(())
}

/// Checks the fence of a wiki at a repository's top: what the rules match
/// below the root, and nothing where they match the root and its index.
#[test_case("build/\n*.log\n", &[b"build", b"build/out.md", b"a.log"], false; "fenced paths")]
#[test_case("*\n", &[], true; "an ignored wiki")]
fn the_fence_holds_what_the_rules_match_below_a_wiki_they_do_not_ignore(
    rules: &str,
    fence: &[&[u8]],
    ignores_wiki: bool,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.repository("wiki")?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(root.join(".gitignore"), rules)?;
    fs::create_dir(root.join("build"))?;
    for file in ["_index.md", "build/out.md", "a.log", "page.md"] {
        fs::File::create(root.join(file))?;
    }
    let git = sandbox.git(&[]);
    let exclusions = Exclusions::new(Vec::new());
    let mut listing = Listing::new(root, PatternSource::Patterns(&exclusions), &git);
    let context = support::running();
    assert_eq!(
        listing.ignores_wiki(context, &mut Vec::new())?,
        ignores_wiki
    );
    assert_eq!(
        listing.fence(context).result?,
        &paths(fence.iter().copied())
    );
    Ok(())
}

/// Checks that a folder that does not exist yet is fenced by a rule that
/// names folders alone, through the index it would hold, and that a wiki
/// its repository ignores fences no folder.
#[test_case("scratch/\n", "scratch", true; "a folder rule")]
#[test_case("scratch/\n", "notes", false; "another folder")]
#[test_case("*\n", "scratch", false; "an ignored wiki")]
fn a_direct_probe_fences_a_folder_through_its_index(
    rules: &str,
    folder: &str,
    fenced: bool,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.repository("wiki")?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(root.join(".gitignore"), rules)?;

    let probe = git::probe_gitignore_fence(
        &sandbox.git(&[]),
        &root,
        folder.as_bytes(),
        support::running(),
    )?;

    assert_eq!(
        probe,
        FolderFence {
            fenced,
            unavailable: false
        }
    );
    Ok(())
}

/// Checks that a direct probe git gives no answer to fences no folder, and
/// is reported as unavailable only where a repository encloses the root.
#[test_case(false; "outside a repository")]
#[test_case(true; "in a repository")]
fn a_direct_probe_without_an_answer_fences_nothing(repository: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    if repository {
        fs::create_dir(sandbox.path(".git"))?;
    }
    let git = sandbox.stand_in("exit 128\n", &[])?;

    let probe = git::probe_gitignore_fence(&git, &sandbox.top, b"scratch", support::running())?;

    assert_eq!(
        probe,
        FolderFence {
            fenced: false,
            unavailable: repository
        }
    );
    Ok(())
}

/// Checks that a repository is found as v1 finds it: at the root whatever
/// the ceiling, and above it up to the nearest folder of
/// `GIT_CEILING_DIRECTORIES`, which is resolved unless an empty entry comes
/// before it, and in which a relative entry counts for nothing.
#[test_case("solo", "{top}/repository", true; "a repository at the root")]
#[test_case("repository/a/b", "", true; "no ceiling")]
#[test_case("repository/a/b", "{top}/repository/a", false; "a ceiling between")]
#[test_case("repository/a/b", "{top}", true; "a ceiling above")]
#[test_case("repository/a/b", "repository/a", true; "a relative ceiling")]
#[test_case("repository/a/b", "{top}/alias", false; "a resolved link")]
#[test_case("repository/a/b", ":{top}/alias", true; "a link not resolved")]
#[test_case("repository/a/b", ":{top}/repository/./a/", false; "a ceiling not resolved")]
#[test_case("repository/a/b", "/{top}/repository/a", false; "two separators resolved")]
#[test_case("repository/a/b", ":/{top}/repository/a", true; "two separators not resolved")]
#[test_case("repository/a/b", "{top}/repository/a:{top}", false; "the nearest of two")]
fn a_repository_is_found_up_to_the_nearest_ceiling(
    root: &str,
    ceiling: &str,
    found: bool,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::create_dir_all(sandbox.path("repository/.git"))?;
    fs::create_dir_all(sandbox.path("repository/a/b"))?;
    fs::create_dir_all(sandbox.path("solo/.git"))?;
    unix::fs::symlink("repository/a", sandbox.path("alias"))?;
    let ceiling = ceiling.replace("{top}", &sandbox.top.to_string_lossy());
    let git = sandbox.git(&[("GIT_CEILING_DIRECTORIES", ceiling.as_str())]);

    assert_eq!(git::in_repository(&git, &sandbox.path(root)), found);
    Ok(())
}

/// Checks that a read answers what git wrote on stdout less the white space
/// Python strips at either end, a byte that is no UTF-8 included, and
/// nothing where git fails or is missing.
#[test_case(b"  value \n", 0, Some(b"value"); "white space")]
#[test_case(b"\xff \n", 0, Some(b"\xff"); "a byte that is no UTF-8")]
#[test_case(b"\xc2\x85x\xe3\x80\x80", 0, Some(b"x"); "white space beyond ASCII")]
#[test_case(b"\x1fx \xff\x1f", 0, Some(b"x \xff"); "separators")]
#[test_case(b" \n", 0, Some(b""); "white space alone")]
#[test_case(b"value\n", 1, None; "a failure")]
fn a_read_answers_the_stripped_output_of_a_success(
    output: &[u8],
    status: u8,
    answer: Option<&[u8]>,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let written = sandbox.path("output");
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fs::write(&written, output)?;
    let script = format!("cat '{}'\nexit {status}\n", written.display());
    let git = sandbox.stand_in(&script, &[])?;

    let read = git.read(
        &sandbox.top,
        &["config", "--get", "merge.wiki.driver"],
        support::running(),
    )?;

    assert_eq!(read.as_deref(), answer);
    Ok(())
}

/// Checks that a read, and a run, with no git on the `PATH` answer nothing,
/// as a failed command does.
#[test]
fn a_missing_git_answers_nothing() -> TestResult {
    let sandbox = Sandbox::new()?;
    let git = Git::new(sandbox.vars(sandbox.path("home").into_os_string(), &[]));

    assert!(
        git.read(&sandbox.top, &["status"], support::running())?
            .is_none()
    );
    assert!(
        git.run(&sandbox.top, &["status"], None, support::running())?
            .is_none()
    );
    Ok(())
}

/// Checks that a git that cannot be started fails with the text of the
/// `OSError` Python raises for it, and with no cause beside it, so a
/// renderer that prints each cause prints that line alone.
#[test]
fn a_git_that_cannot_be_started_fails_with_pythons_text_alone() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.stand_in("exit 0\n", &[])?;
    fs::set_permissions(sandbox.path("bin/git"), fs::Permissions::from_mode(0o644))?;
    let git = Git::new(sandbox.vars(sandbox.path("bin").into_os_string(), &[]));

    let Err(error) = git.run(&sandbox.top, &["status"], None, support::running()) else {
        anyhow::bail!("git should fail to start");
    };

    assert!(matches!(error, RunChildError::Spawn { .. }));
    assert_eq!(error.to_string(), "[Errno 13] Permission denied: 'git'");
    assert!(error.source().is_none());
    Ok(())
}

/// The text of the failure of a `git` that is a link to itself, whose
/// number differs between platforms.
#[cfg(target_os = "macos")]
const LOOP: &str = "[Errno 62] Too many levels of symbolic links: 'git'";
#[cfg(target_os = "linux")]
const LOOP: &str = "[Errno 40] Too many levels of symbolic links: 'git'";

/// How a search of the `PATH` for git ends.
#[derive(Debug)]
enum Search {
    /// It runs the git it finds.
    Runs,
    /// It finds no git, which is no error.
    Missing,
    /// It fails with Python's text.
    Fails(&'static str),
}

/// Checks that a search of the `PATH` ends as Python's does: it runs the
/// first git that starts, never a file with no `#!` line through `sh`, and
/// where none starts it fails with the first failure that is neither a
/// missing file nor a part of the path that is no folder, or else with the
/// last entry's, where only a missing file is a missing git.
#[test_case(&["nowhere", "file"], Search::Fails("[Errno 20] Not a directory: 'git'"); "a file as the last entry")]
#[test_case(&["nowhere", "locked", "file"], Search::Fails("[Errno 13] Permission denied: 'git'"); "a folder no one may search")]
#[test_case(&["file", "nowhere"], Search::Missing; "a file before a missing folder")]
#[test_case(&["broken"], Search::Missing; "a git whose interpreter is missing")]
#[test_case(&["file", "broken"], Search::Missing; "a file before a git whose interpreter is missing")]
#[test_case(&["notdir"], Search::Fails("[Errno 20] Not a directory: 'git'"); "a git whose interpreter leads through a file")]
#[test_case(&["nowhere", "notdir"], Search::Fails("[Errno 20] Not a directory: 'git'"); "a missing folder before a git whose interpreter leads through a file")]
#[test_case(&["noshebang"], Search::Fails("[Errno 8] Exec format error: 'git'"); "a git with no interpreter line")]
#[test_case(&["empty"], Search::Fails("[Errno 8] Exec format error: 'git'"); "an empty git")]
#[test_case(&["noshebang", "real"], Search::Runs; "a git with no interpreter line before one that runs")]
#[test_case(&["loop", "noexec"], Search::Fails(LOOP); "a link loop before a git no one may run")]
fn a_search_of_the_path_ends_as_pythons_does(entries: &[&str], expected: Search) -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::File::create(sandbox.path("file"))?;
    fs::create_dir(sandbox.path("locked"))?;
    fs::set_permissions(sandbox.path("locked"), fs::Permissions::from_mode(0o000))?;
    let interpreter = sandbox.path("file/sh");
    for (folder, script, mode) in [
        ("broken", "#!/nowhere/sh\n".to_owned(), 0o755),
        ("notdir", format!("#!{}\n", interpreter.display()), 0o755),
        ("noshebang", "exit 0\n".to_owned(), 0o755),
        ("empty", String::new(), 0o755),
        ("real", "#!/bin/sh\nprintf ran\n".to_owned(), 0o755),
        ("noexec", "#!/bin/sh\n".to_owned(), 0o644),
    ] {
        fs::create_dir(sandbox.path(folder))?;
        let program = sandbox.path(folder).join("git");
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the files of the tree it builds, which nothing reads yet"
        )]
        fs::write(&program, script)?;
        fs::set_permissions(&program, fs::Permissions::from_mode(mode))?;
    }
    fs::create_dir(sandbox.path("loop"))?;
    unix::fs::symlink("git", sandbox.path("loop/git"))?;
    let path = entries
        .iter()
        .map(|entry| sandbox.path(entry).into_os_string())
        .collect::<Vec<_>>()
        .join(OsStr::new(":"));
    let git = Git::new(sandbox.vars(path, &[]));

    let ran = git.run(&sandbox.top, &["status"], None, support::running());
    fs::set_permissions(sandbox.path("locked"), fs::Permissions::from_mode(0o755))?;
    match (ran, expected) {
        (Ok(Some(finished)), Search::Runs) => {
            assert!(finished.status.success());
            assert_eq!(finished.stdout, b"ran");
        }
        (Ok(None), Search::Missing) => {}
        (Err(error), Search::Fails(expected)) => assert_eq!(error.to_string(), expected),
        (ran, _) => anyhow::bail!("{ran:?}"),
    }
    Ok(())
}

/// Checks that a name the run's environment holds twice reaches git with
/// its first value, as Python's `os.environ` keeps it.
#[test]
fn a_name_held_twice_reaches_git_with_its_first_value() -> TestResult {
    let sandbox = Sandbox::new()?;
    let record = sandbox.path("record");
    let script = format!("printf '%s' \"$TWICE\" > '{}'\n", record.display());
    let git = sandbox.stand_in(&script, &[("TWICE", "first"), ("TWICE", "second")])?;

    succeed(&git, &sandbox.top, &["status"])?;
    assert_eq!(fs::read(&record)?, b"first");
    Ok(())
}

/// Checks that a failed pipe or wait, which no test can cause in a real
/// child, reads as the `OSError` Python raises for it, which names no file,
/// with no cause beside it.
#[test]
fn a_failed_pipe_reads_as_pythons_os_error_alone() {
    let error = RunChildError::Io(io::Error::from_raw_os_error(5));

    assert_eq!(error.to_string(), "[Errno 5] Input/output error");
    assert!(error.source().is_none());
}

/// How a test calls git.
#[derive(Debug, Clone, Copy)]
enum Call {
    /// `Git::run`.
    Run,
    /// `Git::read`.
    Read,
    /// `git::check_ignore`.
    Fence,
}

/// Checks that a run asked to stop while git runs fails as interrupted
/// whatever git does: one that ends with an answer, with a failure, by the
/// same Ctrl-C, or by itself while the run waits for it to end.
#[test_case(Call::Run, "exit 0\n"; "run, an answer")]
#[test_case(Call::Run, "exit 2\n"; "run, a failure")]
#[test_case(Call::Run, "kill -INT $$\n"; "run, the same Ctrl-C")]
#[test_case(Call::Run, "/bin/sleep 0.1\n"; "run, ending by itself")]
#[test_case(Call::Read, "exit 0\n"; "read, an answer")]
#[test_case(Call::Read, "exit 2\n"; "read, a failure")]
#[test_case(Call::Read, "kill -INT $$\n"; "read, the same Ctrl-C")]
#[test_case(Call::Fence, "exit 0\n"; "fence, an answer")]
#[test_case(Call::Fence, "exit 2\n"; "fence, a failure")]
#[test_case(Call::Fence, "kill -INT $$\n"; "fence, the same Ctrl-C")]
fn a_git_that_ends_after_an_interrupt_is_the_interrupt(call: Call, script: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    // In a repository, a fence probe that git fails reads as unavailable.
    fs::create_dir(sandbox.path(".git"))?;
    let git = sandbox.stand_in(script, &[])?;
    let stopped = AtomicBool::new(true);
    let context = Context::new(&stopped);

    let ran = match call {
        Call::Run => git.run(&sandbox.top, &["status"], None, context).map(drop),
        Call::Read => git.read(&sandbox.top, &["status"], context).map(drop),
        Call::Fence => match git::check_ignore(&git, &sandbox.top, [b"page.md"], context) {
            Ok(_) => Ok(()),
            Err(InputError::Git(error)) => Err(error),
            Err(error) => return Err(error.into()),
        },
    };

    assert!(matches!(ran, Err(RunChildError::Interrupted(_))));
    Ok(())
}

/// Returns the process id a stand-in wrote to `path`.
fn read_pid(path: &Path) -> TestResult<String> {
    let written = String::from_utf8(fs::read(path)?)?;
    Ok(written.split('\n').next().unwrap_or_default().to_owned())
}

/// Checks that an interrupt while git runs stops it, whether it still
/// holds its pipes or has closed them, and whether the same Ctrl-C reached
/// it too: the run fails as interrupted, and the child is gone.
#[test_case("", false; "with its pipes")]
#[test_case("exec >&- 2>&-\n", false; "with its pipes closed")]
#[test_case("", true; "by the same Ctrl-C")]
fn an_interrupt_stops_a_running_git_and_leaves_no_process(
    closing: &str,
    ctrl_c: bool,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let pid = sandbox.path("pid");
    let script = format!(
        "{closing}echo $$ > '{pid}.tmp' && mv '{pid}.tmp' '{pid}'\nexec /bin/sleep 600\n",
        pid = pid.display()
    );
    let git = sandbox.stand_in(&script, &[])?;
    let stopped = AtomicBool::new(false);

    let started = Instant::now();
    let (ran, signalled) = thread::scope(|scope| {
        let signaller = scope.spawn(|| -> TestResult {
            // The flag is set once git runs, or at the deadline, so the run
            // below always ends.
            while !pid.exists() && (started.elapsed() < DEADLINE) {
                thread::sleep(Duration::from_millis(10));
            }
            stopped.store(true, Ordering::Release);
            if ctrl_c {
                let sent = kill("-INT", &read_pid(&pid)?)?;
                anyhow::ensure!(sent, "git should still run to get the Ctrl-C");
            }
            Ok(())
        });
        let ran = git.run(&sandbox.top, &["status"], None, Context::new(&stopped));
        (ran, signaller.join())
    });

    signalled.unwrap_or_else(|payload| panic::resume_unwind(payload))?;
    assert!(matches!(ran, Err(RunChildError::Interrupted(_))));
    assert!(started.elapsed() < DEADLINE, "git should have started");
    assert!(!kill("-0", &read_pid(&pid)?)?);
    Ok(())
}
