//! Tests for the wiring of git's merge driver: the driver registered in the
//! repository's config, and the attributes lines appended to the files that
//! stand, in their own line endings, unless they have uncommitted changes.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::git::Git;
use wiki_core::merge_driver;

use crate::support;
use crate::support::TestResult;

/// The block that maps the indexes, as it lands in a file.
const INDEX_BLOCK: &str = "# Wiki index merge driver\n**/_index.md merge=wiki\n";

/// The block that maps the pages, as it lands in a file.
const PAGE_BLOCK: &str = "# Wiki page merge driver\n*.md merge=wiki\n";

/// Checks that a wiki below the repository's top maps the indexes in the
/// top's attributes file, after what it holds, and the pages in the wiki's
/// own, each block set off by a blank line in the file's own line ending;
/// that the driver is registered; and that a second run adds nothing.
#[test_case("*.png binary", "*.png binary\n\n" ; "a last line with no break")]
#[test_case("*.png binary\r\n", "*.png binary\r\n\r\n" ; "crlf")]
#[test_case("", "" ; "an empty file")]
fn a_wiki_below_the_top_maps_indexes_there_and_pages_in_its_root(
    standing: &str,
    kept: &str,
) -> TestResult {
    let (_guard, top, git) = repository()?;
    let wiki = top.join("wiki");
    fs::create_dir(&wiki)?;
    write(top.join(".gitattributes"), standing)?;
    commit(&git, &top)?;

    let skipped = merge_driver::configure(&git, &wiki, support::running())?;
    assert!(skipped.is_empty(), "{skipped:?}");
    let index_block = if standing.contains("\r\n") {
        INDEX_BLOCK.replace('\n', "\r\n")
    } else {
        INDEX_BLOCK.to_owned()
    };
    assert_eq!(
        read_text(top.join(".gitattributes"))?,
        format!("{kept}{index_block}")
    );
    assert_eq!(read_text(wiki.join(".gitattributes"))?, PAGE_BLOCK);
    assert_eq!(
        read(&git, &top, &["config", "merge.wiki.driver"])?,
        merge_driver::DRIVER
    );
    assert_eq!(
        read(&git, &top, &["config", "merge.wiki.name"])?,
        "wiki merge (auto-resolve generated sections)"
    );

    commit(&git, &top)?;
    let before = fs::read(top.join(".gitattributes"))?;
    assert!(merge_driver::configure(&git, &wiki, support::running())?.is_empty());
    assert_eq!(fs::read(top.join(".gitattributes"))?, before);
    Ok(())
}

/// Checks that a wiki at the repository's top holds both blocks in its one
/// attributes file.
#[test]
fn a_wiki_at_the_top_maps_both_in_one_file() -> TestResult {
    let (_guard, top, git) = repository()?;
    assert!(merge_driver::configure(&git, &top, support::running())?.is_empty());
    assert_eq!(
        read_text(top.join(".gitattributes"))?,
        format!("{INDEX_BLOCK}\n{PAGE_BLOCK}")
    );
    Ok(())
}

/// Checks that an attributes file with uncommitted changes, or one git does
/// not track, is left as it stands, with a line that names it and the
/// mapping it lacks, while the driver is still registered.
#[test_case(true ; "uncommitted changes")]
#[test_case(false ; "untracked")]
fn a_file_with_pending_work_is_left_as_it_stands(tracked: bool) -> TestResult {
    let (_guard, top, git) = repository()?;
    let wiki = top.join("wiki");
    fs::create_dir(&wiki)?;
    write(top.join(".gitattributes"), "*.png binary\n")?;
    if tracked {
        commit(&git, &top)?;
        write(top.join(".gitattributes"), "*.png binary\n*.jpg binary\n")?;
    }
    let standing = fs::read(top.join(".gitattributes"))?;

    let skipped = merge_driver::configure(&git, &wiki, support::running())?;
    assert_eq!(
        skipped,
        [format!(
            "Skipping {}: it has uncommitted changes, so wiki did not add '**/_index.md \
            merge=wiki'; commit the file, then run `wiki config`",
            top.join(".gitattributes").display()
        )]
    );
    assert_eq!(fs::read(top.join(".gitattributes"))?, standing);
    assert_eq!(read_text(wiki.join(".gitattributes"))?, PAGE_BLOCK);
    assert_eq!(
        read(&git, &top, &["config", "merge.wiki.driver"])?,
        merge_driver::DRIVER
    );
    Ok(())
}

/// Checks that a wiki outside any repository is left as it is.
#[test]
fn a_wiki_outside_a_repository_is_left_as_it_is() -> TestResult {
    let (_guard, top) = temp_root()?;
    let git = Git::new(support::vars(&top, support::path()));
    assert!(merge_driver::configure(&git, &top, support::running())?.is_empty());
    assert!(!top.join(".gitattributes").exists());
    Ok(())
}

/// Checks that a driver git cannot register, its config locked by another
/// writer, is refused with git's status and words, and that an attributes
/// file that is no regular file, a folder here, or that cannot be read is
/// refused, naming it.
#[test]
fn a_locked_config_or_an_unreadable_attributes_file_is_refused() -> TestResult {
    let (_guard, top, git) = repository()?;
    write(top.join(".git/config.lock"), "")?;
    let refused = merge_driver::configure(&git, &top, support::running());
    let refused = refused.map_err(|error| error.to_string());
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.starts_with("git config merge.wiki.name wiki merge (auto-resolve generated sections) failed (exit 255): ")),
        "{refused:?}"
    );
    fs::remove_file(top.join(".git/config.lock"))?;
    fs::create_dir(top.join(".gitattributes"))?;
    let refused = merge_driver::configure(&git, &top, support::running());
    let shown = top.join(".gitattributes");
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "Cannot read {} (not a regular file).",
            shown.display()
        ))
    );
    fs::remove_dir(&shown)?;
    write(&shown, "*.png binary\n")?;
    fs::set_permissions(&shown, fs::Permissions::from_mode(0o000))?;
    let refused = merge_driver::configure(&git, &top, support::running());
    fs::set_permissions(&shown, fs::Permissions::from_mode(0o644))?;
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "[Errno 13] Permission denied: '{}'",
            shown.display()
        ))
    );
    Ok(())
}

/// Checks that an attributes file git reads for a wiki that is a FIFO, at
/// the repository's top, in a folder between, in the wiki's root, or in a
/// folder below it that the caller names, is refused, named relative to the wiki's root, also where the root is not
/// made yet; and that a wiki outside a repository, or one whose files are
/// all regular, passes.
#[test_case(".gitattributes", "wiki", "../.gitattributes" ; "the top's")]
#[test_case("wiki/.gitattributes", "wiki/sub", "../.gitattributes" ; "one between")]
#[test_case("wiki/.gitattributes", "wiki", ".gitattributes" ; "the root's")]
#[test_case("wiki/.gitattributes", "wiki/new/deeper", "../../.gitattributes" ; "above a root not made")]
#[test_case("wiki/sub/.gitattributes", "wiki", "sub/.gitattributes" ; "a folder below")]
fn an_attributes_file_that_is_a_fifo_is_refused(fifo: &str, root: &str, shown: &str) -> TestResult {
    let (_guard, top, git) = repository()?;
    fs::create_dir_all(top.join("wiki/sub"))?;
    write(top.join(".gitattributes"), "*.png binary\n")?;
    let refuse = || {
        merge_driver::refuse_irregular_attributes(
            &git,
            &top.join(root),
            &["", "sub"],
            support::running(),
        )
        .map_err(|error| error.to_string())
    };
    assert_eq!(refuse(), Ok(()));
    fs::remove_file(top.join(".gitattributes"))?;
    support::fifo(&top.join(fifo))?;
    assert_eq!(
        refuse(),
        Err(format!("Cannot read {shown} (not a regular file)."))
    );
    fs::remove_dir_all(top.join(".git"))?;
    assert_eq!(refuse(), Ok(()));
    Ok(())
}

/// Makes a repository in a temporary folder, and returns the folder,
/// resolved, and how a run runs git there, with no config but git's own.
fn repository() -> TestResult<(TempDir, PathBuf, Git)> {
    let (guard, top) = temp_root()?;
    let home = top.join(".home");
    let git = Git::new(support::vars(&home, support::path()));
    let top = top.join("repo");
    fs::create_dir(&top)?;
    read(&git, &top, &["init", "-q"])?;
    Ok((guard, top, git))
}

/// Commits everything in the repository at `top`, under an identity given
/// on the command line, since a run's git takes no `GIT_` identity from its
/// environment.
fn commit(git: &Git, top: &Path) -> TestResult {
    read(git, top, &["add", "-A"])?;
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    let args = [&identity[..], &["commit", "-q", "--allow-empty", "-m", "c"]].concat();
    read(git, top, &args)?;
    Ok(())
}

/// Runs git with `args` in `cwd`, and returns what it printed, without its
/// last line break; it fails unless git ends with status 0.
fn read(git: &Git, cwd: &Path, args: &[&str]) -> TestResult<String> {
    let finished = git
        .run(cwd, args, None, support::running())?
        .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
    anyhow::ensure!(
        finished.status.success(),
        "git {args:?} should succeed: {}",
        String::from_utf8_lossy(&finished.stderr)
    );
    let stdout = String::from_utf8(finished.stdout)?;
    Ok(stdout.strip_suffix('\n').unwrap_or(&stdout).to_owned())
}

/// Writes `text` to the file `path`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the repository it builds"
)]
fn write(path: impl AsRef<Path>, text: &str) -> TestResult {
    fs::write(path, text)?;
    Ok(())
}

/// Returns the text of the file `path`, its bytes as they are.
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads what the run wrote, its line breaks as they are"
)]
fn read_text(path: impl AsRef<Path>) -> TestResult<String> {
    Ok(fs::read_to_string(path)?)
}

/// Makes a temporary folder and returns it, resolved.
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made"
)]
fn temp_root() -> TestResult<(TempDir, PathBuf)> {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().canonicalize()?;
    Ok((guard, root))
}
