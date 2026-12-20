//! Tests for the wiring of git's merge driver: the driver registered in the
//! repository's config, and the attributes lines appended to the files that
//! stand, in their own line endings, unless they have uncommitted changes.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::path::PathBuf;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::git::Git;
use wiki_core::git::GitInputs;
use wiki_core::git::Input;
use wiki_core::git::IrregularInput;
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
/// not track, also where the user's config hides untracked files, is left
/// as it stands, with a line that names it and the mapping it lacks, while
/// the driver is still registered.
#[test_case(true, "normal" ; "uncommitted changes")]
#[test_case(false, "normal" ; "untracked")]
#[test_case(false, "no" ; "untracked with untracked files hidden")]
fn a_file_with_pending_work_is_left_as_it_stands(tracked: bool, untracked: &str) -> TestResult {
    let (_guard, top, git) = repository()?;
    read(
        &git,
        &top,
        &["config", "status.showUntrackedFiles", untracked],
    )?;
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

/// A clean status can be out of date by the time the wiring is ready.
#[test_case(true ; "edited")]
#[test_case(false ; "created")]
fn a_save_during_git_status_keeps_the_users_attributes(existing: bool) -> TestResult {
    let (guard, top, git) = repository()?;
    let attributes = top.join(".gitattributes");
    if existing {
        write(&attributes, "*.png binary\n")?;
        commit(&git, &top)?;
    }
    // Save just after the real git reads the file and before it returns.
    let bin = guard.path().join("bin");
    fs::create_dir(&bin)?;
    let program = bin.join("git");
    write(
        &program,
        r#"#!/bin/sh
PATH=${PATH#*:}
git "$@" || exit $?
case " $* " in *" status "*) echo '*.svg binary' > "$(dirname "$0")/../repo/.gitattributes" ;; esac
"#,
    )?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    let mut path = bin.into_os_string();
    path.push(":");
    path.push(support::path());
    let git = Git::new(support::vars(&guard.path().join(".home"), path));

    let skipped = merge_driver::configure(&git, &top, support::running())?;
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].contains("changed during setup"), "{skipped:?}");
    assert_eq!(read_text(&attributes)?, "*.svg binary\n");
    Ok(())
}

/// A clean status cannot vouch for a file Git omits from its checks.
#[test_case("--assume-unchanged")]
#[test_case("--skip-worktree")]
fn a_file_git_does_not_check_keeps_its_edits(flag: &str) -> TestResult {
    let (_guard, top, git) = repository()?;
    let path = top.join(".gitattributes");
    write(&path, "*.png binary\n")?;
    commit(&git, &top)?;
    read(&git, &top, &["update-index", flag, ".gitattributes"])?;
    write(&path, "*.svg binary\n")?;

    let skipped = merge_driver::configure(&git, &top, support::running())?;
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].contains("git cannot confirm"));
    assert_eq!(read_text(&path)?, "*.svg binary\n");

    // A sparse checkout can also omit the file while it remains in the index.
    fs::remove_file(&path)?;
    let skipped = merge_driver::configure(&git, &top, support::running())?;
    assert_eq!(skipped.len(), 1);
    assert!(!path.exists());
    Ok(())
}

/// Checks that a file git ignores or cannot report on keeps its contents
/// and the warning says why the mappings were skipped.
#[test_case(".gitignore", ".gitattributes\n", "git ignores it" ; "ignored")]
#[test_case(".git/index", "broken", "git status failed" ; "unreadable index")]
fn a_file_git_cannot_confirm_is_clean_is_left_alone(
    file: &str,
    text: &str,
    reason: &str,
) -> TestResult {
    let (_guard, top, git) = repository()?;
    let path = top.join(".gitattributes");
    write(&path, "*.png binary\n")?;
    write(top.join(file), text)?;

    let skipped = merge_driver::configure(&git, &top, support::running())?;
    assert_eq!(
        skipped,
        [format!(
            "Skipping {}: {reason}, so wiki did not add '**/_index.md merge=wiki' and \
            '*.md merge=wiki'.",
            path.display()
        )]
    );
    assert_eq!(read_text(&path)?, "*.png binary\n");
    Ok(())
}

/// Checks that a repository whose top folder's name ends in white space is
/// wired there, and that a repository beside it, named without that white
/// space, is left as it is.
#[test_case(" " ; "a space")]
#[test_case("\n" ; "a line break")]
fn a_top_whose_name_ends_in_white_space_is_wired(white: &str) -> TestResult {
    let (_guard, root) = temp_root()?;
    let git = Git::new(support::vars(&root.join(".home"), support::path()));
    let top = root.join(format!("repo{white}"));
    let beside = root.join("repo");
    for repository in [&top, &beside] {
        fs::create_dir(repository)?;
        read(&git, repository, &["init", "-q"])?;
    }
    let wiki = top.join("wiki");
    fs::create_dir(&wiki)?;

    let skipped = merge_driver::configure(&git, &wiki, support::running())?;
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(read_text(top.join(".gitattributes"))?, INDEX_BLOCK);
    assert_eq!(read_text(wiki.join(".gitattributes"))?, PAGE_BLOCK);
    assert_eq!(
        read(&git, &top, &["config", "merge.wiki.driver"])?,
        merge_driver::DRIVER
    );
    assert!(!beside.join(".gitattributes").exists());
    let unset = git.run(
        &beside,
        &["config", "merge.wiki.driver"],
        None,
        support::running(),
    )?;
    assert_eq!(unset.map(|finished| finished.status.code()), Some(Some(1)));
    Ok(())
}

/// Checks that the top's attributes file is named from the wiki's root also
/// where a folder between has a name of white space alone, the root made or
/// not yet made.
#[test_case(" ", " ", "../.gitattributes" ; "a root named a space")]
#[test_case(" /wiki", " /wiki", "../../.gitattributes" ; "a root below a space")]
#[test_case(" /wiki", " ", "../../.gitattributes" ; "a root not made below a space")]
#[test_case("\t/ /wiki", "\t/ /wiki", "../../../.gitattributes" ; "a root below two")]
fn the_top_file_is_named_past_a_folder_of_white_space(
    root: &str,
    made: &str,
    shown: &str,
) -> TestResult {
    let (_guard, top, git) = repository()?;
    let wiki = top.join(root);
    fs::create_dir_all(top.join(made))?;
    fs::create_dir(top.join(".gitattributes"))?;

    let refused = merge_driver::configure(&git, &wiki, support::running());
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!("Cannot read {shown} (not a regular file)."))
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

/// Checks that the write of the wiring appends to what an attributes file
/// holds when it writes: `init` and `config` read the wiring before their
/// first write and write it after their other work, so a line committed in
/// between, which leaves the file clean, is kept.
#[test]
fn the_write_appends_to_the_file_as_it_stands_then() -> TestResult {
    let (_guard, top, git) = repository()?;
    write(top.join(".gitattributes"), "*.png binary\n")?;
    commit(&git, &top)?;
    let wiring = merge_driver::read_wiring(&git, &top, support::running())?;

    write(top.join(".gitattributes"), "*.png binary\n*.pdf binary\n")?;
    commit(&git, &top)?;
    let skipped = merge_driver::write_wiring(&git, wiring.as_ref(), support::running())?;
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(
        read_text(top.join(".gitattributes"))?,
        format!("*.png binary\n*.pdf binary\n\n{INDEX_BLOCK}\n{PAGE_BLOCK}")
    );
    Ok(())
}

/// Checks that a driver git cannot register, its config locked by another
/// writer, is refused with git's status and words, and that an attributes
/// file that is no regular file, a folder or a socket here, or that cannot
/// be read is refused, naming it, the first from the wiki's root.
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
        Err("Cannot read .gitattributes (not a regular file).".to_owned())
    );
    fs::remove_dir(&shown)?;
    UnixListener::bind(&shown)?;
    let refused = merge_driver::configure(&git, &top, support::running());
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err("Cannot read .gitattributes (not a regular file).".to_owned())
    );
    fs::remove_file(&shown)?;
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

/// Checks that a file git reads for a wiki that is a FIFO is refused: an
/// attributes or ignore file at the repository's top, in a folder between,
/// in the wiki's root, or in a folder below it that the caller names, named
/// relative to the wiki's root, also where the root is not made yet, and the
/// repository's own file and the global one, named as git names them; and
/// that a wiki outside a repository, or one whose files are all regular,
/// passes. The global file is judged unless the caller pins it out.
#[test_case(Input::Attributes, ".gitattributes", "wiki", "../.gitattributes" ; "the top's")]
#[test_case(Input::Attributes, "wiki/.gitattributes", "wiki/sub", "../.gitattributes" ; "one between")]
#[test_case(Input::Attributes, "wiki/.gitattributes", "wiki", ".gitattributes" ; "the root's")]
#[test_case(Input::Attributes, "wiki/.gitattributes", "wiki/new/deeper", "../../.gitattributes" ; "above a root not made")]
#[test_case(Input::Attributes, "wiki/sub/.gitattributes", "wiki", "sub/.gitattributes" ; "a folder below")]
#[test_case(Input::Attributes, ".git/info/attributes", "wiki", "../.git/info/attributes" ; "the repository's")]
#[test_case(Input::Attributes, ".home/git/attributes", "wiki", "{home}/git/attributes" ; "the global")]
#[test_case(Input::Ignores, "wiki/.gitignore", "wiki", ".gitignore" ; "the root's ignore file")]
#[test_case(Input::Ignores, "wiki/sub/.gitignore", "wiki", "sub/.gitignore" ; "an ignore file below")]
#[test_case(Input::Ignores, ".git/info/exclude", "wiki", "../.git/info/exclude" ; "the repository's ignore file")]
#[test_case(Input::Ignores, ".home/git/ignore", "wiki", "{home}/git/ignore" ; "the global ignore file")]
fn a_git_input_that_is_a_fifo_is_refused(
    kind: Input,
    fifo: &str,
    root: &str,
    shown: &str,
) -> TestResult {
    let (_guard, top, git) = repository()?;
    let home = top
        .parent()
        .map(|parent| parent.join(".home"))
        .unwrap_or_default();
    fs::create_dir_all(top.join("wiki/sub"))?;
    fs::create_dir_all(home.join("git"))?;
    let refuse = |git: &Git, personal: bool| -> TestResult<Result<(), String>> {
        let inputs = GitInputs::resolve(git, &top.join(root), support::running())?;
        inputs.resolve_personal(git, support::running())?;
        Ok(inputs
            .refuse(kind, &[b"sub"], personal)
            .map_err(|error| error.to_string()))
    };
    let fifo = if let Some(below) = fifo.strip_prefix(".home/") {
        home.join(below)
    } else {
        top.join(fifo)
    };
    assert_eq!(refuse(&git, true)?, Ok(()));
    fs::remove_file(&fifo).or_else(|error| match error.kind() {
        io::ErrorKind::NotFound => Ok(()),
        _ => Err(error),
    })?;
    support::fifo(&fifo)?;
    let shown = shown.replace("{home}", &home.display().to_string());
    assert_eq!(
        refuse(&git, true)?,
        Err(format!("Cannot read {shown} (not a regular file)."))
    );
    if fifo.starts_with(&home) {
        assert_eq!(refuse(&git, false)?, Ok(()));
    }
    fs::remove_dir_all(top.join(".git"))?;
    let outside = Git::new(support::vars(&home, support::path()));
    assert_eq!(refuse(&outside, true)?, Ok(()));
    Ok(())
}

/// Checks that a file git reads for a wiki that is the null device or a
/// folder passes: a global file set to the null device, which switches it
/// off, the repository's own file linked to it, and a folder in a file's
/// place below the root. git reads the null device as empty and a folder as
/// no rules; only a FIFO, whose read waits for a writer, is refused.
#[test_case(Input::Ignores, "global" ; "a global ignore file")]
#[test_case(Input::Attributes, "global" ; "a global attributes file")]
#[test_case(Input::Ignores, "linked" ; "the repository's ignore file")]
#[test_case(Input::Attributes, "linked" ; "the repository's attributes file")]
#[test_case(Input::Ignores, "folder" ; "a folder at an ignore file")]
#[test_case(Input::Attributes, "folder" ; "a folder at an attributes file")]
fn a_git_input_that_is_the_null_device_or_a_folder_passes(kind: Input, setup: &str) -> TestResult {
    let (_guard, top, git) = repository()?;
    let home = top
        .parent()
        .map(|parent| parent.join(".home"))
        .unwrap_or_default();
    fs::create_dir_all(top.join("wiki/sub"))?;
    fs::create_dir_all(&home)?;
    let (key, private, filename) = match kind {
        Input::Attributes => ("attributesFile", "attributes", ".gitattributes"),
        Input::Ignores => ("excludesFile", "exclude", ".gitignore"),
    };
    match setup {
        "global" => write(
            home.join(".gitconfig"),
            &format!("[core]\n\t{key} = /dev/null\n"),
        )?,
        "linked" => {
            let file = top.join(".git/info").join(private);
            fs::create_dir_all(top.join(".git/info"))?;
            fs::remove_file(&file).or_else(|error| match error.kind() {
                io::ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            })?;
            unix::fs::symlink("/dev/null", &file)?;
        }
        _ => fs::create_dir(top.join("wiki/sub").join(filename))?,
    }
    let inputs = GitInputs::resolve(&git, &top.join("wiki"), support::running())?;
    inputs.resolve_personal(&git, support::running())?;
    assert_eq!(inputs.refuse(kind, &[b"sub"], true), Ok(()));
    Ok(())
}

/// Checks that a FIFO where git keeps a file it reads is refused, named in
/// full: a global file the config names, as a full path or one git reads
/// from the top folder, the default global file where only `HOME` is set,
/// and the repository's own file seen from a linked worktree, whose git
/// folder lies outside it.
#[test_case("configured", Input::Ignores ; "a configured global file")]
#[test_case("relative", Input::Attributes ; "a global file read from the top")]
#[test_case("home", Input::Ignores ; "the default under HOME")]
#[test_case("worktree", Input::Ignores ; "the repository's file from a worktree")]
fn a_git_input_kept_outside_the_worktree_is_found(setup: &str, kind: Input) -> TestResult {
    let (_guard, top, git) = repository()?;
    let tmp = top.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut root = top.join("wiki");
    let mut runner = git.clone();
    let fifo = match setup {
        "configured" => {
            let fifo = tmp.join("elsewhere/ignore");
            let path = fifo.display().to_string();
            read(&git, &top, &["config", "core.excludesFile", &path])?;
            fifo
        }
        "relative" => {
            read(&git, &top, &["config", "core.attributesFile", "attributes"])?;
            top.join("attributes")
        }
        "home" => {
            let home = tmp.join("only-home");
            runner = Git::new([
                (OsString::from("PATH"), support::path()),
                (OsString::from("HOME"), home.clone().into_os_string()),
            ]);
            home.join(".config/git/ignore")
        }
        _ => {
            commit(&git, &top)?;
            read(&git, &top, &["worktree", "add", "-q", "../tree"])?;
            root = tmp.join("tree/wiki");
            top.join(".git/info/exclude")
        }
    };
    fs::create_dir_all(&root)?;
    if let Some(parent) = fifo.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::remove_file(&fifo).or_else(|error| match error.kind() {
        io::ErrorKind::NotFound => Ok(()),
        _ => Err(error),
    })?;
    support::fifo(&fifo)?;
    let inputs = runner.inputs(&root, true, support::running())?;
    let refused = inputs.refuse(kind, &[] as &[&[u8]], true);
    let Err(IrregularInput { shown }) = refused else {
        anyhow::bail!("{refused:?}");
    };
    assert!(Path::new(&shown).is_absolute(), "{shown}");
    let (shown, fifo) = (fs::metadata(&shown)?, fs::metadata(&fifo)?);
    assert_eq!((shown.dev(), shown.ino()), (fifo.dev(), fifo.ino()));
    Ok(())
}

/// Checks that a path inside a repository's git folder is in no worktree,
/// so nothing is judged, and that a repository made after the files are
/// first looked for is found by the next look.
#[test]
fn git_inputs_judge_a_worktree_alone_and_find_one_made_later() -> TestResult {
    let (_guard, top, git) = repository()?;
    support::fifo(&top.join(".gitattributes"))?;
    let inside = top.join(".git/wiki");
    fs::create_dir(&inside)?;
    let refused = git.inputs(&inside, true, support::running())?.refuse(
        Input::Attributes,
        &[] as &[&[u8]],
        true,
    );
    assert!(refused.is_ok(), "{refused:?}");
    let root = top.join("wiki");
    fs::create_dir(&root)?;
    fs::remove_dir_all(top.join(".git"))?;
    let refuse = || -> TestResult<bool> {
        let inputs = git.inputs(&root, true, support::running())?;
        Ok(inputs
            .refuse(Input::Attributes, &[] as &[&[u8]], true)
            .is_err())
    };
    assert!(!refuse()?);
    read(&git, &top, &["init", "-q"])?;
    assert!(refuse()?);
    Ok(())
}

/// Checks that the wiring's refusals judge an attributes file and an ignore
/// file git reads for a wiki, each named relative to the wiki's root.
#[test]
fn the_wiring_refuses_a_git_input_that_is_a_fifo() -> TestResult {
    let (_guard, top, git) = repository()?;
    let root = top.join("wiki");
    fs::create_dir(&root)?;
    support::fifo(&top.join(".gitattributes"))?;
    let refused = merge_driver::refuse_irregular_attributes(&git, &root, support::running());
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err("Cannot read ../.gitattributes (not a regular file).".to_owned())
    );
    support::fifo(&root.join(".gitignore"))?;
    let refused = merge_driver::refuse_irregular_ignores(&git, &root, support::running());
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err("Cannot read .gitignore (not a regular file).".to_owned())
    );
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
fn write(path: impl AsRef<Path>, text: &str) -> TestResult {
    fs::write(path, text)?;
    Ok(())
}

/// Returns the text of the file `path`, its bytes as they are.
fn read_text(path: impl AsRef<Path>) -> TestResult<String> {
    Ok(fs::read_to_string(path)?)
}

/// Makes a temporary folder and returns it, resolved.
fn temp_root() -> TestResult<(TempDir, PathBuf)> {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().canonicalize()?;
    Ok((guard, root))
}
