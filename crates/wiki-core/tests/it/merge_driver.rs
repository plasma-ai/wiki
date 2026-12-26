//! Tests for concurrent edits during setup and the files git reads.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::path::PathBuf;

use rustix::process;
use tempfile::TempDir;
use test_case::test_case;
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

    // A Unicode separator in a comment does not start a new Git rule.
    let current = b"# caf\xe9\xe2\x80\xa8*.md merge=wiki\n**/_index.md merge=wiki\n*.svg binary\n";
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
    let git = support::intercept_git(
        &repo.home,
        &repo.top,
        "status",
        r#"git "$@"; echo '*.svg binary' > "$root/.gitattributes"; exit 0"#,
    )?;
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

/// Checks that setup leaves ignored or unverifiable rules alone and explains why.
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

/// Checks that preflight names a bad file relative to the intended wiki,
/// counting both a whitespace folder and a missing folder.
#[test_case(false; "directory")]
#[test_case(true; "socket")]
fn an_irregular_attributes_file_is_named_from_the_future_root(socket: bool) -> TestResult {
    let repo = Repository::new()?;
    let path = repo.top.join(".gitattributes");
    if socket {
        // The full attributes path can exceed the Unix socket address limit.
        let short = repo.top.join("s");
        UnixListener::bind(&short)?;
        fs::rename(short, path)?;
    } else {
        fs::create_dir(path)?;
    }
    fs::create_dir(repo.top.join(" "))?;
    let root = repo.top.join(" /wiki");
    let config = repo.top.join(".git/config");
    let before = fs::read(&config)?;
    let error = merge_driver::configure(&repo.git, &root, support::running())
        .expect_err("invalid attributes");
    assert_eq!(
        error.to_string(),
        "Cannot read ../../.gitattributes (not a regular file)."
    );
    assert_eq!(fs::read(config)?, before);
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

/// Checks that personal rules apply only when requested, including through symlinks.
#[test_case(Input::Attributes, "attributes"; "attributes")]
#[test_case(Input::Ignores, "ignore"; "ignore rules")]
fn personal_rules_are_optional(kind: Input, name: &str) -> TestResult {
    let repo = Repository::new()?;
    let folder = repo.home.join("git");
    fs::create_dir(&folder)?;
    support::fifo(&folder.join("pipe"))?;
    let rule = folder.join(name);
    unix::fs::symlink("pipe", &rule)?;

    let inputs = repo.git.inputs(&repo.top, true, support::running())?;
    let folders: &[&[u8]] = &[];
    inputs.refuse(kind, folders, false)?;
    let error = inputs.refuse(kind, folders, true).expect_err("linked pipe");
    assert_eq!(Path::new(&error.shown), rule);

    fs::remove_file(&rule)?;
    unix::fs::symlink("/dev/null", &rule)?;
    inputs.refuse(kind, folders, true)?;
    Ok(())
}

/// Checks that a linked worktree uses its repository's private file and
/// resolves a relative global file from its own top directory.
#[test]
fn preflight_follows_the_worktrees_git_paths() -> TestResult {
    let mut repo = Repository::new()?;
    let top = repo.top.with_file_name("two\nlines");
    fs::rename(&repo.top, &top)?;
    repo.top = top;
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
    assert!(
        private.shown.contains(r"two\nlines/.git/info/exclude"),
        "{private}"
    );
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
    let context = support::running();
    let check =
        |folder: &Path| merge_driver::refuse_irregular_attributes(&repo.git, folder, context);
    check(&root)?;
    assert!(repo.git.read(&root, &["init", "-q"], context)?.is_some());
    let error = check(&root).expect_err("the new repository reads the pipe");
    assert_eq!(
        error.to_string(),
        "Cannot read .gitattributes (not a regular file)."
    );
    check(&root.join(".git"))?;
    Ok(())
}
