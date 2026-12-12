//! Tests for the walk of a wiki's tree and the reads of its files.
//!
//! The walks below are held to v1's answer for the same tree, which the
//! probe's reference side gave: the folders in v1's order, what each keeps,
//! and why each entry it takes out is taken out. Every tree is built in a
//! temporary folder of its own; a tree that needs a repository makes one
//! with git as the tests' own `PATH` finds it. The refusals of names that are
//! not UTF-8 run on Linux alone, since macOS refuses such names.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::exclusion::Exclusions;
use wiki_core::git::Git;
use wiki_core::notice::Notice;
use wiki_core::read;
use wiki_core::read::ReadError;
use wiki_core::walk::Cause;
use wiki_core::walk::Excluded;
use wiki_core::walk::Folder;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;
use wiki_core::walk::WalkError;

use crate::support;
use crate::support::TestResult;

/// A temporary folder that holds a test's tree.
struct Sandbox {
    _guard: TempDir,
    /// The folder, resolved.
    top: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test resolves a temporary directory it has just made"
    )]
    fn new() -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        Ok(Self { _guard: guard, top })
    }

    /// Writes each file of `files`, a path below the sandbox and its text,
    /// with the folders it is in.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fn files(&self, files: &[(&str, &str)]) -> TestResult {
        for (relative, text) in files {
            let path = self.top.join(relative);
            fs::create_dir_all(path.parent().unwrap_or(&self.top))?;
            fs::write(path, text)?;
        }
        Ok(())
    }

    /// Makes the sandbox a repository of its own.
    fn repository(&self) -> TestResult {
        let finished = support::git()
            .run(&self.top, &["init", "-q"], None, support::running())?
            .ok_or_else(|| anyhow::anyhow!("git should be on the tests' `PATH`"))?;
        anyhow::ensure!(finished.status.success(), "git init should succeed");
        Ok(())
    }
}

/// Walks the wiki at `root` under `patterns` from `scope`, with git found
/// by `git`, and returns the walk and the kinds of the notices.
fn walk(
    root: &Path,
    patterns: &[&str],
    scope: &str,
    git: &Git,
) -> (Result<Tree, WalkError>, Vec<&'static str>) {
    let exclusions = Exclusions::new(patterns.iter().map(|&pattern| pattern.to_owned()).collect());
    let mut listing = Listing::new(
        root.to_path_buf(),
        PatternSource::Patterns(&exclusions),
        git,
    );
    let Run { result, notices } = listing.walk(&relative(scope), support::running());
    (result, notices.iter().map(Notice::kind).collect())
}

/// Returns the path below a wiki's root that `text` spells.
fn relative(text: &str) -> RelativePath {
    RelativePath::new(text).expect("the test spells a path below a root")
}

/// Returns a folder of a walk.
fn folder(path: &str, index: bool, folders: &[&str], files: &[&str]) -> Folder {
    Folder {
        path: relative(path),
        index,
        folders: folders.iter().map(|&path| relative(path)).collect(),
        files: files.iter().map(|&path| relative(path)).collect(),
    }
}

/// Returns an entry a walk takes out.
fn excluded(path: &str, cause: Cause) -> Excluded {
    Excluded {
        path: PathBuf::from(path),
        cause,
    }
}

/// Builds the tree v1's answer below was given for: a repository whose
/// ignore file names a folder and a suffix, a wiki in it with an exclude
/// pattern, folders and files whose names sort otherwise as paths than as
/// names, a folder named as an index, folders and files that open with a
/// dot, and links to a page, to a folder and to nothing.
fn mixed(sandbox: &Sandbox) -> TestResult<PathBuf> {
    sandbox.repository()?;
    sandbox.files(&[
        (".gitignore", "ign/\n*.log\n"),
        (
            "w/.wiki/settings.json",
            r#"{"exclude": {"patterns": ["x/"]}}"#,
        ),
        ("w/_index.md", ""),
        ("w/a/_index.md", ""),
        ("w/a/p.md", ""),
        ("w/a/b/q.md", ""),
        ("w/x/r.md", ""),
        ("w/ign/s.md", ""),
        ("w/t.log", ""),
        ("w/a-b.md", ""),
        ("w/a.md", ""),
        ("w/a-b/z.md", ""),
    ])?;
    let root = sandbox.top.join("w");
    fs::create_dir(root.join(".hid"))?;
    fs::create_dir(root.join("_index.md.d"))?;
    unix::fs::symlink("a/p.md", root.join("link.md"))?;
    unix::fs::symlink("a", root.join("linkdir"))?;
    unix::fs::symlink("nowhere", root.join("dangling"))?;
    Ok(root)
}

/// Checks that a walk gives v1's folders in v1's order, with what each
/// keeps, and takes out each entry for v1's cause: an index, a dot, a link,
/// a pattern, then the fence. Siblings sort by their names, so `a-b` comes
/// after `a` and `a-b.md` before `a.md`, and a link to nothing is no entry.
#[test]
fn a_walk_keeps_and_takes_out_entries_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = mixed(&sandbox)?;
    let (walked, notices) = walk(&root, &["x/"], "", &support::git());
    let expected = Tree {
        folders: vec![
            folder("", true, &["_index.md.d", "a", "a-b"], &["a-b.md", "a.md"]),
            folder("_index.md.d", false, &[], &[]),
            folder("a", true, &["a/b"], &["a/p.md"]),
            folder("a/b", false, &[], &["a/b/q.md"]),
            folder("a-b", false, &[], &["a-b/z.md"]),
        ],
        excluded: vec![
            excluded(".hid", Cause::Dot),
            excluded(".wiki", Cause::Dot),
            excluded("_index.md", Cause::Index),
            excluded("ign", Cause::Gitignore),
            excluded("link.md", Cause::Link),
            excluded("linkdir", Cause::Link),
            excluded("t.log", Cause::Gitignore),
            excluded("x", Cause::Pattern("x/".to_owned())),
            excluded("a/_index.md", Cause::Index),
        ],
    };
    assert_eq!(walked?, expected);
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that a search reads each folder's index where it holds one, then
/// its pages, folder by folder in the walk's order, as v1's `_search_files`
/// lists them, and every file the walk keeps where it asks for all: a page
/// is a file whose suffix is `.md`, in that case alone.
#[test_case(false, &["_index.md", "a.md", "x/_index.md", "x/c.md"]; "the pages")]
#[test_case(
    true,
    &["_index.md", "a.md", "b.txt", "x/_index.md", "x/c.md", "x/d", "y/e.MD"];
    "every file"
)]
fn a_search_reads_each_index_and_page(all_files: bool, expected: &[&str]) {
    let tree = Tree {
        folders: vec![
            folder("", true, &["x", "y"], &["a.md", "b.txt"]),
            folder("x", true, &[], &["x/c.md", "x/d"]),
            folder("y", false, &[], &["y/e.MD"]),
        ],
        excluded: Vec::new(),
    };
    let expected: Vec<RelativePath> = expected.iter().map(|&path| relative(path)).collect();
    assert_eq!(tree.search_files(all_files), expected);
}

/// Checks that a walk from a folder gives that folder and those below it,
/// as v1's walk from it does, and that the fence still holds every entry of
/// the tree, as v1's holds them.
#[test]
fn a_scoped_walk_gives_its_subtree_and_the_whole_fence() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = mixed(&sandbox)?;
    let exclusions = Exclusions::new(vec!["x/".to_owned()]);
    let git = support::git();
    let mut listing = Listing::new(root, PatternSource::Patterns(&exclusions), &git);
    let Run { result, notices } = listing.walk(&relative("a"), support::running());
    let expected = Tree {
        folders: vec![
            folder("a", true, &["a/b"], &["a/p.md"]),
            folder("a/b", false, &[], &["a/b/q.md"]),
        ],
        excluded: vec![excluded("a/_index.md", Cause::Index)],
    };
    assert_eq!(result?, expected);
    assert!(notices.is_empty(), "{notices:?}");
    let Run { result, notices } = listing.fence(support::running());
    let mut fence: Vec<&[u8]> = result?.iter().map(Vec::as_slice).collect();
    fence.sort_unstable();
    assert_eq!(fence, [&b"ign"[..], b"ign/s.md", b"t.log"]);
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that a folder that is not there walks as absent, with nothing
/// below it, as v1's walk of a folder gone before its listing does.
#[test_case(""; "the root")]
#[test_case("gone"; "a folder")]
fn a_folder_that_is_not_there_walks_as_absent(scope: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let (walked, notices) = walk(&sandbox.top.join("missing"), &[], scope, &support::git());
    assert_eq!(
        walked?,
        Tree {
            folders: Vec::new(),
            excluded: Vec::new(),
        }
    );
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that git is asked for the fence only once an entry needs it, as
/// v1 asks: where a repository encloses the root and no git is found, a
/// walk whose entries are all taken out first says nothing, and one with a
/// page says once that the fence is unavailable and keeps the page.
#[test]
fn the_fence_is_asked_for_only_when_an_entry_needs_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.repository()?;
    sandbox.files(&[("w/_index.md", ""), ("w/.hidden.md", "")])?;
    let root = sandbox.top.join("w");
    let missing = Git::new([(OsString::from("PATH"), OsString::from("/nonexistent"))]);
    let (walked, notices) = walk(&root, &[], "", &missing);
    assert_eq!(walked?.folders, [folder("", true, &[], &[])]);
    assert!(notices.is_empty(), "{notices:?}");

    sandbox.files(&[("w/page.md", ""), ("w/a/page.md", "")])?;
    let (walked, notices) = walk(&root, &[], "", &missing);
    assert_eq!(
        walked?.folders,
        [
            folder("", true, &["a"], &["page.md"]),
            folder("a", false, &[], &["a/page.md"]),
        ]
    );
    assert_eq!(notices, ["git_fence_unavailable"]);
    Ok(())
}

/// Checks that a wiki outside any repository is walked with no fence and no
/// notice, and that a wiki its repository ignores whole is not fenced out of
/// itself, as v1 leaves both.
#[test]
fn a_wiki_with_no_fence_keeps_its_entries() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[("w/page.md", ""), ("w/b.log", "")])?;
    let root = sandbox.top.join("w");
    let (walked, notices) = walk(&root, &[], "", &support::git());
    assert_eq!(
        walked?.folders,
        [folder("", false, &[], &["b.log", "page.md"])]
    );
    assert!(notices.is_empty(), "{notices:?}");

    sandbox.repository()?;
    sandbox.files(&[(".gitignore", "*\n")])?;
    let (walked, notices) = walk(&root, &[], "", &support::git());
    assert_eq!(
        walked?.folders,
        [folder("", false, &[], &["b.log", "page.md"])]
    );
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that a folder the walk reaches and cannot list fails the walk
/// with Python's words, as v1's listing raises, the root among them, and
/// that one the walk takes out is passed over, as v1's listing for the
/// fence passes over it.
#[test]
fn a_folder_that_cannot_be_listed_fails_only_where_the_walk_reaches_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[("w/locked/page.md", ""), ("w/out/page.md", "")])?;
    let root = sandbox.top.join("w");
    let locked = root.join("locked");
    let out = root.join("out");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    fs::set_permissions(&out, fs::Permissions::from_mode(0o000))?;
    let (refused, _) = walk(&root, &[], "", &support::git());
    let (passed, notices) = walk(&root, &["locked", "out"], "", &support::git());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o300))?;
    let (shut, _) = walk(&root, &[], "", &support::git());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
    fs::set_permissions(&out, fs::Permissions::from_mode(0o755))?;
    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err(format!(
            "[Errno 13] Permission denied: '{}'",
            locked.display()
        ))
    );
    assert_eq!(passed?.folders, [folder("", false, &[], &[])]);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(
        shut.map_err(|error| error.to_string()),
        Err(format!(
            "[Errno 13] Permission denied: '{}'",
            root.display()
        ))
    );
    Ok(())
}

/// Checks that a folder that can be listed but not searched walks as
/// empty, with no index, as v1 walks it: no entry in it can be asked what
/// it is.
#[test]
fn a_folder_that_cannot_be_searched_walks_as_empty() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[
        ("w/shut/_index.md", ""),
        ("w/shut/page.md", ""),
        ("w/shut/inner/page.md", ""),
    ])?;
    let root = sandbox.top.join("w");
    let shut = root.join("shut");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o600))?;
    let (walked, notices) = walk(&root, &[], "", &support::git());
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o755))?;
    assert_eq!(
        walked?,
        Tree {
            folders: vec![
                folder("", false, &["shut"], &[]),
                folder("shut", false, &[], &[]),
            ],
            excluded: Vec::new(),
        }
    );
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that a folder whose index is spelled in another case keeps that
/// file as a page where the volume does not fold case, and that where it
/// does, the walk refuses the index, which is the same file as the page: a
/// run would read and write the one file both as the index and as a page.
#[test]
fn an_index_in_another_case_is_refused_where_the_volume_folds_case() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[("w/area/_Index.md", ""), ("w/area/page.md", "")])?;
    let root = sandbox.top.join("w");
    let folds = root.join("area/_index.md").exists();
    let (walked, notices) = walk(&root, &[], "", &support::git());
    if folds {
        assert_eq!(
            walked.err().map(|error| error.to_string()).as_deref(),
            Some("Cannot read area/_index.md (the same file as area/_Index.md).")
        );
    } else {
        assert_eq!(
            walked?.folders,
            [
                folder("", false, &["area"], &[]),
                folder("area", false, &[], &["area/_Index.md", "area/page.md"]),
            ]
        );
    }
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that a FIFO whose name differs from the index's in case alone is
/// refused as the index where the volume folds case, and passed by where it
/// does not, as any FIFO is.
#[test]
fn a_fifo_index_in_another_case_is_refused_where_the_volume_folds_case() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[("w/area/page.md", "")])?;
    let root = sandbox.top.join("w");
    support::fifo(&root.join("area/_INDEX.md"))?;
    let folds = root.join("area/_index.md").exists();
    let (walked, _) = walk(&root, &[], "", &support::git());
    let refused = walked.err().map(|error| error.to_string());
    let expected = folds.then_some("Cannot read area/_index.md (not a regular file).");
    assert_eq!(refused.as_deref(), expected);
    Ok(())
}

/// Checks that an index that is no file of its own is refused, naming it:
/// one that is no regular file, such as a FIFO, whose read would wait for a
/// writer, there or behind a link; a link that reaches no file, which a run
/// would sweep into a placeholder index, whether its target is missing, it
/// loops or its path runs through a file; a link to a file the walk keeps,
/// in its folder or another; and a link to any other file, out of the wiki
/// or to a file the walk passes by, whose text a run would copy into the
/// index it writes. A link to a folder is no index, as in v1.
#[test_case(&[("w/a/_index.md", Made::Fifo)], Some("Cannot read a/_index.md (not a regular file).") ; "a fifo")]
#[test_case(&[("w/a/fifo", Made::Fifo), ("w/a/_index.md", Made::Link("fifo"))], Some("Cannot read a/_index.md (not a regular file).") ; "a link to a fifo")]
#[test_case(&[("w/a/_index.md", Made::Link("p.md"))], Some("Cannot read a/_index.md (the same file as a/p.md).") ; "a link to a page of its folder")]
#[test_case(&[("w/b/_index.md", Made::Link("../a/p.md"))], Some("Cannot read b/_index.md (the same file as a/p.md).") ; "a link to a page of another folder")]
#[test_case(&[("w/a/_index.md", Made::Link("../../outside.md"))], Some("Cannot read a/_index.md (a symlink).") ; "a link out of the wiki")]
#[test_case(&[("w/a/_index.md", Made::Link("../.hidden.md"))], Some("Cannot read a/_index.md (a symlink).") ; "a link to a file the walk passes by")]
#[test_case(&[("w/a/_index.md", Made::Link("../b"))], None ; "a link to a folder")]
#[test_case(&[("w/a/_index.md", Made::Link("gone.md"))], Some("Cannot read a/_index.md (a broken link).") ; "a link that leads nowhere")]
#[test_case(&[("w/a/_index.md", Made::Link("_index.md"))], Some("Cannot read a/_index.md (a broken link).") ; "a link to itself")]
#[test_case(&[("w/a/_index.md", Made::Link("p.md/x"))], Some("Cannot read a/_index.md (a broken link).") ; "a link through a file")]
fn an_index_that_is_no_file_of_its_own_is_refused(
    made: &[(&str, Made)],
    refused: Option<&str>,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[
        ("w/a/p.md", ""),
        ("w/b/q.md", ""),
        ("w/.hidden.md", ""),
        ("outside.md", ""),
    ])?;
    for (relative, made) in made {
        let path = sandbox.top.join(relative);
        match made {
            Made::Fifo => support::fifo(&path)?,
            Made::Link(target) => unix::fs::symlink(target, &path)?,
        }
    }
    let (walked, _) = walk(&sandbox.top.join("w"), &[], "", &support::git());
    assert_eq!(
        walked.err().map(|error| error.to_string()).as_deref(),
        refused
    );
    Ok(())
}

/// Checks that an index that is the same file as a page, here through a
/// hard link, is refused only where v1 asks: where a page the walk keeps
/// is named as the index in another case. A plain index beside such a page
/// is refused, on a volume that keeps both names apart; an index the volume
/// finds under a spelling the patterns take out is not, nor is a plain
/// index with no such page beside it.
#[test_case("_index.md", &["_Index.md"], &[], None, Some("Cannot read sub/_index.md (the same file as sub/page.md).") ; "a plain index beside a page in another case")]
#[test_case("_INDEX.md", &[], &["_INDEX.md"], None, None ; "an index in another case the patterns take out")]
#[test_case("_index.md", &[], &[], None, None ; "a plain index alone")]
fn an_index_that_is_the_same_file_as_a_page_is_refused_where_v1_asks(
    index: &str,
    variants: &[&str],
    patterns: &[&str],
    folded: Option<&str>,
    apart: Option<&str>,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[(&format!("w/sub/{index}"), "")])?;
    let folds = sandbox.top.join("W").exists();
    let folder = sandbox.top.join("w/sub");
    fs::hard_link(folder.join(index), folder.join("page.md"))?;
    for variant in variants {
        sandbox.files(&[(&format!("w/sub/{variant}"), "")])?;
    }
    let (walked, _) = walk(&sandbox.top.join("w"), patterns, "", &support::git());
    assert_eq!(
        walked.err().map(|error| error.to_string()).as_deref(),
        if folds { folded } else { apart }
    );
    Ok(())
}

/// Checks that a page deleted after the walk lists it, before the walk
/// asks whether an index is the same file as a page, is passed by there,
/// and the index is still refused at the page it is.
///
/// The listing keeps the folder as it first read it, so the walk keeps the
/// page it lists ahead of the one the index leads to, and finds it gone.
#[test]
fn a_page_deleted_before_the_index_check_is_passed_by() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[("w/notes/doomed.md", ""), ("w/notes/readme.md", "")])?;
    let root = sandbox.top.join("w");
    unix::fs::symlink("readme.md", root.join("notes/_index.md"))?;
    let exclusions = Exclusions::new(Vec::new());
    let git = support::git();
    let mut listing = Listing::new(root.clone(), PatternSource::Patterns(&exclusions), &git);
    let context = support::running();
    listing.find_entries(&relative("notes"), context).result?;
    fs::remove_file(root.join("notes/doomed.md"))?;
    let walked = listing.walk(&RelativePath::root(), context).result;
    assert_eq!(
        walked.err().map(|error| error.to_string()).as_deref(),
        Some("Cannot read notes/_index.md (the same file as notes/readme.md).")
    );
    Ok(())
}

/// What a test makes at a path of its tree.
#[derive(Debug)]
enum Made {
    /// A FIFO.
    Fifo,
    /// A link to this target.
    Link(&'static str),
}

/// Checks that an entry that is neither a folder nor a file, such as a
/// socket, is no part of the walk, as v1's walk passes it by, and that a
/// git found but not run fails the walk where an entry needs the fence.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_socket_is_passed_by_and_a_git_that_cannot_run_fails_the_walk() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.files(&[("w/page.md", "")])?;
    let root = sandbox.top.join("w");
    let _socket = UnixListener::bind(root.join("socket"))?;
    let (walked, notices) = walk(&root, &[], "", &support::git());
    assert_eq!(
        walked?,
        Tree {
            folders: vec![folder("", false, &[], &["page.md"])],
            excluded: Vec::new(),
        }
    );
    assert!(notices.is_empty(), "{notices:?}");

    let bin = sandbox.top.join("bin");
    fs::create_dir(&bin)?;
    fs::write(bin.join("git"), "")?;
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o644))?;
    let unrunnable = Git::new([(OsString::from("PATH"), bin.into_os_string())]);
    let (refused, _) = walk(&root, &[], "", &unrunnable);
    assert!(matches!(refused, Err(WalkError::Git(_))), "{refused:?}");
    Ok(())
}

/// Checks that a run asked to stop ends the walk before it lists a folder.
#[test]
fn a_run_asked_to_stop_ends_the_walk() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let sandbox = Sandbox::new()?;
    sandbox.files(&[("w/page.md", "")])?;
    let exclusions = Exclusions::new(Vec::new());
    let git = support::git();
    let mut listing = Listing::new(
        sandbox.top.join("w"),
        PatternSource::Patterns(&exclusions),
        &git,
    );
    let Run { result, notices } = listing.walk(&RelativePath::root(), Context::new(&STOPPED));
    assert!(
        matches!(result, Err(WalkError::Interrupted(_))),
        "{result:?}"
    );
    assert!(notices.is_empty());
    Ok(())
}

/// Checks that a read gives a file's text with every line end as `\n`, or
/// v1's line for bytes that are not UTF-8, which names the file and the
/// byte; that a carriage return shows in the bytes alone; and that a file
/// that is gone reads as gone, where a plan's staged text wins over the
/// file; and that a folder or a FIFO, no regular file, is refused before
/// its read, as a FIFO's would wait for a writer.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_read_gives_text_as_v1_reads_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = &sandbox.top;
    fs::create_dir(root.join("a"))?;
    fs::write(root.join("a/crlf.md"), b"one\r\ntwo\rthree\n")?;
    fs::write(root.join("a/bad.md"), b"ok\n\xe9")?;
    assert_eq!(
        read::read_text(root, &relative("a/crlf.md"))?,
        "one\ntwo\nthree\n"
    );
    assert!(read::has_crlf(root, &relative("a/crlf.md"))?);
    assert_eq!(
        read::read_text(root, &relative("a/bad.md")).map_err(|error| error.to_string()),
        Err("a/bad.md: not valid UTF-8 at byte 3; re-save the file as UTF-8".to_owned())
    );
    assert!(!read::has_crlf(root, &relative("a/bad.md"))?);

    assert_eq!(
        read::current_text(root, &relative("a/gone.md"), None)?,
        None
    );
    assert!(!read::has_crlf(root, &relative("a/gone.md"))?);
    assert!(matches!(
        read::read_text(root, &relative("a/gone.md")),
        Err(ReadError::Os { .. })
    ));
    let overlay = HashMap::from([(relative("a/gone.md"), "staged".to_owned())]);
    assert_eq!(
        read::current_text(root, &relative("a/gone.md"), Some(&overlay))?,
        Some("staged".to_owned())
    );
    assert_eq!(
        read::current_text(root, &relative("a/crlf.md"), Some(&overlay))?,
        Some("one\ntwo\nthree\n".to_owned())
    );
    support::fifo(&root.join("a/pipe.md"))?;
    for (file, refusal) in [
        ("a", "Cannot read a (not a regular file)."),
        ("a/pipe.md", "Cannot read a/pipe.md (not a regular file)."),
    ] {
        let refused = |result: Result<_, ReadError>| {
            matches!(&result, Err(ReadError::NotFile { .. }))
                && result.err().map(|error| error.to_string()) == Some(refusal.to_owned())
        };
        assert!(
            refused(read::read_text(root, &relative(file)).map(drop)),
            "{file}"
        );
        assert!(
            refused(read::has_crlf(root, &relative(file)).map(drop)),
            "{file}"
        );
        assert!(
            refused(read::current_text(root, &relative(file), None).map(drop)),
            "{file}"
        );
    }
    Ok(())
}

/// The trees that hold a name that is not UTF-8, as the refused families of
/// the v1 comparison hold them, and the three that the walk must take as v1
/// does.
#[cfg(target_os = "linux")]
mod not_utf8 {
    use std::collections::BTreeMap;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    use test_case::test_case;

    use super::*;

    /// Writes `files`, each a path below the sandbox as bytes and its text.
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds, which nothing reads yet"
    )]
    fn write(sandbox: &Sandbox, files: &[(&[u8], &str)]) -> TestResult {
        for (relative, text) in files {
            let path = sandbox.top.join(OsStr::from_bytes(relative));
            fs::create_dir_all(path.parent().unwrap_or(&sandbox.top))?;
            fs::write(path, text)?;
        }
        Ok(())
    }

    /// Checks that a name the wiki would manage, and one that only an
    /// exclude pattern would take out, are refused with a message that
    /// names the entry and the byte, and that the tree is left as it was
    /// (D4).
    #[test_case(b"w/refused/caf\xe9.md", &[], "refused/caf\\udce9.md", 11; "a page")]
    #[test_case(b"w/refused/dir\xff/inner.md", &[], "refused/dir\\udcff", 11; "a folder")]
    #[test_case(b"w/refused/raw-\xe9.md", &["raw-*"], "refused/raw-\\udce9.md", 12; "a page a pattern names")]
    #[test_case(b"w/refused/data\xe9.bin", &[], "refused/data\\udce9.bin", 12; "a file that is no page")]
    fn a_managed_name_that_is_not_utf8_is_refused(
        name: &[u8],
        patterns: &[&str],
        shown: &str,
        at: usize,
    ) -> TestResult {
        let sandbox = Sandbox::new()?;
        sandbox.files(&[("w/_index.md", ""), ("w/refused/_index.md", "")])?;
        write(&sandbox, &[(name, "# odd\n")])?;
        let before = read_tree(&sandbox.top)?;
        let (refused, notices) = walk(&sandbox.top.join("w"), patterns, "", &support::git());
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err(format!(
                "{shown}: name is not valid UTF-8 at byte {at}; rename it in UTF-8, or have git ignore it"
            ))
        );
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(read_tree(&sandbox.top)?, before);
        Ok(())
    }

    /// Checks the names that are not UTF-8 which the walk takes as v1 does,
    /// never decoding them: those below folders it takes out, one by a
    /// pattern and one by the fence, and a file the fence holds in a folder
    /// it keeps, which it takes out by its bytes; and that a walk from the
    /// folder the pattern takes out takes out each name in it, a file and a
    /// folder, by the folder's pattern.
    #[test]
    fn a_name_that_is_not_utf8_under_an_excluded_folder_or_ignored_is_taken_as_v1_does()
    -> TestResult {
        let sandbox = Sandbox::new()?;
        sandbox.repository()?;
        sandbox.files(&[
            (".gitignore", "build/\n*.log\n"),
            (
                "w/.wiki/settings.json",
                r#"{"exclude": {"patterns": ["downloads/"]}}"#,
            ),
            ("w/_index.md", ""),
            ("w/area/page.md", ""),
        ])?;
        write(
            &sandbox,
            &[
                (b"w/area/downloads/b\xe9.bin", "excluded\n"),
                (b"w/area/downloads/p\xe9.md", "# excluded\n"),
                (b"w/area/downloads/d\xe9/x.md", "# excluded\n"),
                (b"w/area/build/o\xe9.o", "ignored\n"),
                (b"w/area/run\xe9.log", "ignored\n"),
            ],
        )?;
        let root = sandbox.top.join("w");
        let (walked, notices) = walk(&root, &["downloads/"], "", &support::git());
        let expected = Tree {
            folders: vec![
                folder("", true, &["area"], &[]),
                folder("area", false, &[], &["area/page.md"]),
            ],
            excluded: vec![
                excluded(".wiki", Cause::Dot),
                excluded("_index.md", Cause::Index),
                excluded("area/build", Cause::Gitignore),
                excluded("area/downloads", Cause::Pattern("downloads/".to_owned())),
                Excluded {
                    path: PathBuf::from(OsStr::from_bytes(b"area/run\xe9.log")),
                    cause: Cause::Gitignore,
                },
            ],
        };
        assert_eq!(walked?, expected);
        assert!(notices.is_empty(), "{notices:?}");

        let (walked, notices) = walk(&root, &["downloads/"], "area/downloads", &support::git());
        let pattern = || Cause::Pattern("downloads/".to_owned());
        let expected = Tree {
            folders: vec![folder("area/downloads", false, &[], &[])],
            excluded: [&b"b\xe9.bin"[..], b"d\xe9", b"p\xe9.md"]
                .into_iter()
                .map(|name| Excluded {
                    path: PathBuf::from(OsStr::from_bytes(&[b"area/downloads/", name].concat())),
                    cause: pattern(),
                })
                .collect(),
        };
        assert_eq!(walked?, expected);
        assert!(notices.is_empty(), "{notices:?}");
        Ok(())
    }

    /// Checks that names sort as Python sorts them, by code points with a
    /// byte that is not UTF-8 read as its surrogate: such a byte sorts
    /// below a character past the basic plane, where its byte sorts above
    /// the first byte of that character.
    #[test]
    fn a_name_that_is_not_utf8_sorts_as_its_surrogate() -> TestResult {
        let sandbox = Sandbox::new()?;
        sandbox.files(&[("w/.\u{1f642}", ""), ("w/.\u{e000}", "")])?;
        write(&sandbox, &[(b"w/.\xff", "")])?;
        let (walked, _) = walk(&sandbox.top.join("w"), &[], "", &support::git());
        let order: Vec<Vec<u8>> = walked?
            .excluded
            .iter()
            .map(|excluded| excluded.path.as_os_str().as_bytes().to_vec())
            .collect();
        assert_eq!(
            order,
            [
                b".\xff".to_vec(),
                ".\u{e000}".as_bytes().to_vec(),
                ".\u{1f642}".as_bytes().to_vec(),
            ]
        );
        Ok(())
    }

    /// Reads the tree under `root` as relative paths, each with its contents
    /// when it is a file.
    fn read_tree(root: &Path) -> TestResult<BTreeMap<PathBuf, Option<Vec<u8>>>> {
        let mut tree = BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                let relative = path.strip_prefix(root)?.to_path_buf();
                if path.is_dir() {
                    tree.insert(relative, None);
                    pending.push(path);
                } else {
                    tree.insert(relative, Some(fs::read(&path)?));
                }
            }
        }
        Ok(tree)
    }
}
