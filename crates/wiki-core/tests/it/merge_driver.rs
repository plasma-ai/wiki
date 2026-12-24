//! Tests for concurrent edits during setup and the files git reads.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use rustix::io::Errno;
use rustix::process;
use rustix::process::Pid;
use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::child;
use wiki_core::git::Git;
use wiki_core::git::Input;
use wiki_core::merge_driver;
use wiki_core::merge_driver::MergeDriverError;

use crate::support;
use crate::support::TestResult;

/// A checkout and its isolated home, both below the temporary folder.
struct Repository {
    _guard: TempDir,
    top: PathBuf,
    home: PathBuf,
    git: Git,
}

impl Repository {
    /// Makes a repository in a new temporary folder.
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?;
        let top = root.join("repo");
        let home = root.join("home");
        fs::create_dir(&top)?;
        fs::create_dir(&home)?;
        let git = Git::new(support::vars(&home, support::path()));
        let repo = Self {
            _guard: guard,
            top,
            home,
            git,
        };
        repo.run(&["init", "-q"])?;
        Ok(repo)
    }

    /// Runs a fixture command, failing the test on any git error.
    fn run(&self, args: &[&str]) -> TestResult {
        let result = self
            .git
            .run(&self.top, args, None, support::running())?
            .expect("git should be installed");
        anyhow::ensure!(
            result.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        Ok(())
    }

    /// Commits the current tree under a local identity.
    fn commit(&self) -> TestResult {
        self.run(&["add", "-A"])?;
        self.run(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-qm",
            "fixture",
        ])
    }
}

/// Checks that an edit committed between preflight and writing survives,
/// and only the missing page mapping is appended to the latest bytes.
#[test]
fn setup_appends_to_the_latest_committed_attributes() -> TestResult {
    let repo = Repository::new()?;
    let path = repo.top.join(".gitattributes");
    fs::write(&path, "*.png binary\n")?;
    repo.commit()?;
    let context = support::running();
    let wiring = merge_driver::read_wiring(&repo.git, &repo.top, context)?;

    let current = b"# caf\xe9\n**/_index.md merge=wiki\n*.svg binary\n";
    fs::write(&path, current)?;
    repo.commit()?;
    let skipped = merge_driver::write_wiring(&repo.git, wiring.as_ref(), context)?;
    assert!(skipped.is_empty(), "{skipped:?}");
    let page = b"\n# Wiki page merge driver\n*.md merge=wiki\n";
    assert_eq!(fs::read(path)?, [current.as_slice(), page].concat());
    Ok(())
}

/// Checks that a save after git reports a clean status wins over both
/// replacement and creation of the attributes file.
#[test_case(true; "edited")]
#[test_case(false; "created")]
fn a_save_during_git_status_wins(existing: bool) -> TestResult {
    let repo = Repository::new()?;
    let attributes = repo.top.join(".gitattributes");
    if existing {
        fs::write(&attributes, "*.png binary\n")?;
        repo.commit()?;
    }
    let bin = repo.home.join("bin");
    fs::create_dir(&bin)?;
    let program = bin.join("git");
    fs::write(
        &program,
        r#"#!/bin/sh
PATH=${PATH#*:}
git "$@" || exit $?
case " $* " in *" status "*) echo '*.svg binary' > "$HOME/../repo/.gitattributes" ;; esac
"#,
    )?;
    fs::set_permissions(program, fs::Permissions::from_mode(0o755))?;
    let mut path = bin.into_os_string();
    path.push(":");
    path.push(support::path());
    let git = Git::new(support::vars(&repo.home, path));

    let skipped = merge_driver::configure(&git, &repo.top, support::running())?;
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].contains("changed during setup"), "{skipped:?}");
    assert_eq!(fs::read(attributes)?, b"*.svg binary\n");
    Ok(())
}

/// Checks that a file hidden from status is neither overwritten when
/// modified nor created when missing from the checkout.
#[test_case("--assume-unchanged"; "assumed unchanged")]
#[test_case("--skip-worktree"; "sparse checkout")]
fn an_unchecked_file_is_left_to_its_owner(flag: &str) -> TestResult {
    let repo = Repository::new()?;
    let path = repo.top.join(".gitattributes");
    fs::write(&path, "*.png binary\n")?;
    repo.commit()?;
    repo.run(&["update-index", flag, ".gitattributes"])?;
    fs::write(&path, "*.svg binary\n")?;
    let configure = || merge_driver::configure(&repo.git, &repo.top, support::running());

    let skipped = configure()?;
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].contains("git cannot confirm"), "{skipped:?}");
    assert!(
        skipped[0].contains("'**/_index.md merge=wiki' and '*.md merge=wiki'"),
        "{skipped:?}"
    );
    repo.run(&["config", "--local", "--get", "merge.wiki.driver"])?;
    assert_eq!(fs::read(&path)?, b"*.svg binary\n");

    fs::remove_file(&path)?;
    assert_eq!(configure()?.len(), 1);
    assert!(!path.exists());
    Ok(())
}

/// Checks that a hidden untracked file, an ignored file and a failed
/// status each leave the user's rules alone and explain the skipped mappings.
#[test_case(".git/config", "[status]\nshowUntrackedFiles = no\n", "uncommitted changes"; "hidden untracked file")]
#[test_case(".gitignore", ".gitattributes\n", "git ignores it"; "ignored file")]
#[test_case(".git/index", "broken", "git status failed"; "broken index")]
fn unsafe_attributes_are_skipped(file: &str, contents: &str, reason: &str) -> TestResult {
    let repo = Repository::new()?;
    let path = repo.top.join(".gitattributes");
    fs::write(&path, "*.png binary\n")?;
    fs::write(repo.top.join(file), contents)?;
    let skipped = merge_driver::configure(&repo.git, &repo.top, support::running())?;
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].contains(reason), "{skipped:?}");
    assert!(
        skipped[0].contains("**/_index.md merge=wiki"),
        "{skipped:?}"
    );
    assert_eq!(fs::read(path)?, b"*.png binary\n");
    Ok(())
}

/// Checks that trailing whitespace never redirects registration to a
/// neighboring repository with a shorter name.
#[test_case(" "; "space")]
#[test_case("\n"; "line break")]
fn the_repository_name_keeps_its_last_byte(suffix: &str) -> TestResult {
    let repo = Repository::new()?;
    let neighbor = repo.top.with_file_name(format!("repo{suffix}"));
    fs::create_dir(&neighbor)?;
    let context = support::running();
    assert!(
        repo.git
            .read(&neighbor, &["init", "-q"], context)?
            .is_some()
    );
    let config = repo.top.join(".git/config");
    let before = fs::read(&config)?;
    let wiki = neighbor.join("wiki");
    fs::create_dir(&wiki)?;

    let skipped = merge_driver::configure(&repo.git, &wiki, context)?;
    assert!(skipped.is_empty(), "{skipped:?}");
    assert!(neighbor.join(".gitattributes").is_file());
    assert!(wiki.join(".gitattributes").is_file());
    assert!(
        repo.git
            .read(
                &neighbor,
                &["config", "--local", "merge.wiki.driver"],
                context
            )?
            .is_some()
    );
    assert_eq!(fs::read(config)?, before);
    assert!(!repo.top.join(".gitattributes").exists());
    Ok(())
}

/// Checks that preflight names a bad file relative to the intended wiki,
/// counting both a whitespace folder and a missing folder.
#[test_case(false; "directory")]
#[test_case(true; "socket")]
fn an_irregular_attributes_file_is_named_from_the_future_root(socket: bool) -> TestResult {
    let repo = Repository::new()?;
    let path = repo.top.join(".gitattributes");
    if socket {
        UnixListener::bind(path)?;
    } else {
        fs::create_dir(path)?;
    }
    fs::create_dir(repo.top.join(" "))?;
    let root = repo.top.join(" /wiki");
    let error = merge_driver::read_wiring(&repo.git, &root, support::running())
        .expect_err("invalid attributes");
    assert_eq!(
        error.to_string(),
        "Cannot read ../../.gitattributes (not a regular file)."
    );
    Ok(())
}

/// Checks that failed registration reports git's failure and writes no
/// attributes a contributor might commit by mistake.
#[test]
fn a_locked_config_stops_registration() -> TestResult {
    let repo = Repository::new()?;
    fs::write(repo.top.join(".git/config.lock"), "")?;
    let error = merge_driver::configure(&repo.git, &repo.top, support::running())
        .expect_err("locked Git config");
    let MergeDriverError::Config { code, stderr, .. } = error else {
        anyhow::bail!("{error}");
    };
    assert_ne!(code, 0);
    assert!(!stderr.is_empty());
    assert!(!repo.top.join(".gitattributes").exists());
    Ok(())
}

/// Checks that a failed page mapping leaves the previous rules intact and
/// a retry finishes setup without repeating the repository mapping.
#[test]
fn an_unwritable_page_mapping_can_be_retried() -> TestResult {
    if process::geteuid().is_root() {
        return Ok(());
    }
    let repo = Repository::new()?;
    let wiki = repo.top.join("wiki");
    let pages = wiki.join(".gitattributes");
    fs::create_dir(&wiki)?;
    fs::write(&pages, "*.svg binary\n")?;
    repo.commit()?;
    let configure = || merge_driver::configure(&repo.git, &wiki, support::running());

    fs::set_permissions(&wiki, fs::Permissions::from_mode(0o555))?;
    let result = configure();
    fs::set_permissions(&wiki, fs::Permissions::from_mode(0o755))?;
    assert!(
        matches!(result, Err(MergeDriverError::Write(_))),
        "{result:?}"
    );
    assert_eq!(fs::read(&pages)?, b"*.svg binary\n");
    let indexes = repo.top.join(".gitattributes");
    let block = b"# Wiki index merge driver\n**/_index.md merge=wiki\n";
    assert_eq!(fs::read(&indexes)?, block);

    assert!(configure()?.is_empty());
    assert_eq!(fs::read(indexes)?, block);
    assert_eq!(
        fs::read(pages)?,
        b"*.svg binary\n\n# Wiki page merge driver\n*.md merge=wiki\n"
    );
    Ok(())
}

/// Checks that a git process that closes both pipes remains visible to
/// signal handlers until an interrupted setup stops and reaps it.
#[test]
fn cancellation_reaps_the_git_process_listed_during_setup() -> TestResult {
    let repo = Repository::new()?;
    let program = repo.home.join("git");
    fs::write(
        &program,
        "#!/bin/sh\nexec >&- 2>&-\necho $$ > \"$HOME/pid\"\nexec /bin/sleep 20\n",
    )?;
    fs::set_permissions(program, fs::Permissions::from_mode(0o755))?;
    let git = Git::new(support::vars(
        &repo.home,
        repo.home.clone().into_os_string(),
    ));
    let ready = repo.home.join("pid");
    let stop = AtomicBool::new(false);
    let (listed, setup) = thread::scope(|scope| {
        let setup = scope.spawn(|| merge_driver::configure(&git, &repo.top, Context::new(&stop)));
        let start = Instant::now();
        let mut listed = None;
        while !setup.is_finished() && start.elapsed() < Duration::from_secs(10) {
            if let Ok(text) = fs::read_to_string(&ready)
                && let Ok(pid) = text.trim().parse::<i32>()
                && child::live().any(|child| child == pid)
            {
                listed = Pid::from_raw(pid);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        stop.store(true, Ordering::Release);
        (listed, setup.join())
    });
    let pid = listed.expect("the running git should be listed");
    assert!(
        matches!(setup, Ok(Err(MergeDriverError::Interrupted(_)))),
        "{setup:?}"
    );
    assert!(!child::live().any(|child| child == pid.as_raw_nonzero().get()));
    assert_eq!(process::test_kill_process(pid), Err(Errno::SRCH));
    assert!(!repo.top.join(".gitattributes").exists());
    Ok(())
}

/// Checks that preflight finds FIFOs in the enclosing path, below the
/// wiki, in the repository's private files and in personal rules.
#[test_case(Input::Attributes, "repo/.gitattributes", "../.gitattributes"; "above the wiki")]
#[test_case(Input::Attributes, "repo/wiki/sub/.gitattributes", "sub/.gitattributes"; "below the wiki")]
#[test_case(Input::Ignores, "repo/wiki/sub/.gitignore", "sub/.gitignore"; "ignored subtree")]
#[test_case(Input::Ignores, "repo/.git/info/exclude", "../.git/info/exclude"; "private exclude")]
#[test_case(Input::Attributes, "home/git/attributes", ""; "personal attributes")]
#[test_case(Input::Ignores, "home/git/ignore", ""; "personal ignores")]
fn git_rules_are_checked_before_reading(kind: Input, file: &str, shown: &str) -> TestResult {
    let repo = Repository::new()?;
    let root = repo.top.join("wiki");
    fs::create_dir_all(root.join("sub"))?;
    fs::create_dir_all(repo.home.join("git"))?;
    fs::create_dir_all(repo.top.join(".git/info"))?;
    let file = repo.top.with_file_name(file);
    if file.exists() {
        fs::remove_file(&file)?;
    }
    let pipe = repo.home.join("pipe");
    support::fifo(&pipe)?;
    unix::fs::symlink(pipe, &file)?;

    let inputs = repo.git.inputs(&root, true, support::running())?;
    let error = inputs
        .refuse(kind, &[b"sub"], true)
        .expect_err("the rule file is a pipe");
    if shown.is_empty() {
        assert_eq!(Path::new(&error.shown), file);
        inputs.refuse(kind, &[b"sub"], false)?;
    } else {
        assert_eq!(error.shown, shown);
    }

    fs::remove_file(&file)?;
    unix::fs::symlink("/dev/null", &file)?;
    inputs.refuse(kind, &[b"sub"], true)?;
    Ok(())
}

/// Checks that a linked worktree uses its repository's private file and
/// resolves a relative global file from its own top directory.
#[test]
fn preflight_follows_the_worktrees_git_paths() -> TestResult {
    let repo = Repository::new()?;
    repo.commit()?;
    repo.run(&["worktree", "add", "-q", "--detach", "../tree"])?;
    repo.run(&["config", "core.attributesFile", "rules"])?;
    let tree = repo.top.with_file_name("tree");
    let root = tree.join("wiki");
    fs::create_dir(&root)?;
    let exclude = repo.top.join(".git/info/exclude");
    fs::create_dir_all(repo.top.join(".git/info"))?;
    if exclude.exists() {
        fs::remove_file(&exclude)?;
    }
    support::fifo(&exclude)?;
    support::fifo(&tree.join("rules"))?;

    let inputs = repo.git.inputs(&root, true, support::running())?;
    let empty: &[&[u8]] = &[];
    let private = inputs.refuse(Input::Ignores, empty, true).unwrap_err();
    assert_eq!(fs::canonicalize(private.shown)?, exclude);
    let global = inputs.refuse(Input::Attributes, empty, true).unwrap_err();
    assert_eq!(fs::canonicalize(global.shown)?, tree.join("rules"));
    inputs.refuse(Input::Attributes, empty, false)?;
    Ok(())
}

/// Checks that creating a repository mid-run activates preflight, while a
/// folder inside git's own directory remains outside the working tree.
#[test]
fn a_new_checkout_is_detected_on_the_next_read() -> TestResult {
    let repo = Repository::new()?;
    let root = repo.top.with_file_name("new");
    fs::create_dir(&root)?;
    support::fifo(&root.join(".gitattributes"))?;
    let check = |folder: &Path| -> TestResult<bool> {
        let inputs = repo.git.inputs(folder, true, support::running())?;
        Ok(inputs
            .refuse(Input::Attributes, &[] as &[&[u8]], true)
            .is_ok())
    };
    assert!(check(&root)?);
    assert!(
        repo.git
            .read(&root, &["init", "-q"], support::running())?
            .is_some()
    );
    assert!(!check(&root)?);
    assert!(check(&root.join(".git"))?);
    Ok(())
}
