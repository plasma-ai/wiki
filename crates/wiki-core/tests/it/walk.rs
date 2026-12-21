//! Directory membership, traversal order and unsafe indexes.

use std::fs;
use std::io;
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
use wiki_core::counts;
use wiki_core::counts::CountsError;
use wiki_core::exclusion::Exclusions;
use wiki_core::git::Git;
use wiki_core::map;
use wiki_core::map::MapError;
use wiki_core::map::MapOptions;
use wiki_core::notice::Notice;
use wiki_core::settings::Settings;
use wiki_core::walk::Cause;
use wiki_core::walk::Excluded;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;
use wiki_core::walk::WalkError;

use crate::support;
use crate::support::TestResult;

/// A wiki below a temporary directory that can hold a repository or outside file.
struct Wiki {
    temp: TempDir,
    root: PathBuf,
    git: Git,
    patterns: Exclusions,
}

impl Wiki {
    /// Builds the tree under the given exclusion rules.
    fn new(files: &[(&str, &str)], patterns: &[&str]) -> TestResult<Self> {
        let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = temp.path().canonicalize()?.join("wiki");
        fs::create_dir(&root)?;
        support::files(&root, files)?;
        let patterns =
            Exclusions::new(patterns.iter().map(|&pattern| pattern.to_owned()).collect());
        Ok(Self {
            temp,
            root,
            git: support::git(),
            patterns,
        })
    }

    /// Makes the enclosing folder a repository with its own ignore rules.
    fn repository(&self, ignore: &str) -> TestResult {
        let init = self
            .git
            .run(self.temp.path(), &["init", "-q"], None, support::running())?
            .expect("git should be installed");
        assert!(init.status.success(), "{init:?}");
        fs::write(self.temp.path().join(".gitignore"), ignore)?;
        Ok(())
    }

    /// Returns a fresh view of the tree.
    fn listing(&self) -> Listing<'_> {
        Listing::new(
            self.root.clone(),
            PatternSource::Patterns(&self.patterns),
            &self.git,
        )
    }

    /// Walks the wiki from its root.
    fn walk(&self) -> Run<Tree, WalkError> {
        self.listing()
            .walk(&RelativePath::root(), support::running())
    }
}

/// Returns paths in the order the walk gave them.
fn paths(files: &[RelativePath]) -> Vec<&str> {
    files.iter().map(RelativePath::as_str).collect()
}

/// Names a path the walk should omit and why.
fn excluded(path: &str, cause: Cause) -> Excluded {
    Excluded {
        path: PathBuf::from(path),
        cause,
    }
}

/// Checks that the walk reports the first exclusion cause and that search
/// visits each index before the files of its folder, in depth-first order.
#[test]
fn search_uses_the_walked_tree() -> TestResult {
    let wiki = Wiki::new(
        &[
            ("_index.md", ""),
            ("a/_index.md", ""),
            ("a/p.md", ""),
            ("a/b/q.md", ""),
            ("a-b/z.MD", ""),
            ("a.md", ""),
            ("a-b.md", ""),
            ("notes.txt", ""),
            ("vendor/hidden.md", ""),
            ("build/ignored.md", ""),
            ("both.tmp", ""),
            ("run.log", ""),
            (".hidden/page.md", ""),
        ],
        &["_index.md", "*.link", "vendor/", "*.tmp"],
    )?;
    wiki.repository("build/\n*.tmp\n*.log\n")?;
    let root = &wiki.root;
    unix::fs::symlink("a", root.join(".alias"))?;
    unix::fs::symlink("a", root.join("dir.link"))?;
    unix::fs::symlink("a/p.md", root.join("file.link"))?;
    unix::fs::symlink("gone", root.join("dangling"))?;
    let _socket = UnixListener::bind(root.join("socket"))?;

    let Run { result, notices } = wiki.walk();
    let tree = result?;
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(paths(&tree.folders[0].folders), ["a", "a-b"]);
    assert_eq!(
        paths(&tree.folders[0].files),
        ["a-b.md", "a.md", "notes.txt"]
    );
    assert_eq!(
        tree.excluded,
        [
            excluded(".alias", Cause::Dot),
            excluded(".hidden", Cause::Dot),
            excluded("_index.md", Cause::Index),
            excluded("both.tmp", Cause::Pattern("*.tmp".to_owned())),
            excluded("build", Cause::Gitignore),
            excluded("dir.link", Cause::Link),
            excluded("file.link", Cause::Link),
            excluded("run.log", Cause::Gitignore),
            excluded("vendor", Cause::Pattern("vendor/".to_owned())),
            excluded("a/_index.md", Cause::Index),
        ]
    );
    assert_eq!(
        paths(&tree.clone().search_files(false)),
        [
            "_index.md",
            "a-b.md",
            "a.md",
            "a/_index.md",
            "a/p.md",
            "a/b/q.md",
        ]
    );
    assert_eq!(
        paths(&tree.search_files(true)),
        [
            "_index.md",
            "a-b.md",
            "a.md",
            "notes.txt",
            "a/_index.md",
            "a/p.md",
            "a/b/q.md",
            "a-b/z.MD",
        ]
    );
    Ok(())
}

/// Checks that an ignore file under an excluded folder is never probed.
#[test]
fn the_fence_skips_excluded_trees() -> TestResult {
    let wiki = Wiki::new(
        &[
            (
                ".wiki/settings.json",
                r#"{"exclude":{"patterns":["vendor/"]}}"#,
            ),
            ("page.md", ""),
            ("vendor/hidden.md", ""),
        ],
        &[],
    )?;
    wiki.repository("")?;
    support::fifo(&wiki.root.join("vendor/.gitignore"))?;
    let settings = Settings::new(wiki.root.clone(), Vec::new());
    let mut listing = Listing::new(
        wiki.root.clone(),
        PatternSource::Settings(&settings),
        &wiki.git,
    );
    let tree = listing
        .walk(&RelativePath::root(), support::running())
        .result?;
    assert_eq!(paths(&tree.search_files(false)), ["page.md"]);

    // With no patterns the same probe must refuse the FIFO.
    assert!(matches!(wiki.walk().result, Err(WalkError::Input(_))));
    Ok(())
}

/// Checks that the search stays in scope while Git rules cover the whole wiki.
#[test]
fn scoped_walk_retains_ignored_paths_outside_the_scope() -> TestResult {
    let wiki = Wiki::new(
        &[
            ("outside/ignored.md", ""),
            ("other.md", ""),
            ("docs/notes.md", ""),
            ("docs/ignored.md", ""),
        ],
        &[],
    )?;
    wiki.repository("ignored.md\n")?;
    let mut listing = wiki.listing();
    let context = support::running();
    let tree = listing.walk(&RelativePath::new("docs")?, context).result?;
    assert_eq!(
        tree.excluded,
        [excluded("docs/ignored.md", Cause::Gitignore)]
    );
    assert_eq!(paths(&tree.search_files(false)), ["docs/notes.md"]);
    let mut ignored: Vec<_> = listing
        .fence(context)
        .result?
        .iter()
        .map(Vec::as_slice)
        .collect();
    ignored.sort_unstable();
    assert_eq!(
        ignored,
        [b"docs/ignored.md".as_slice(), b"outside/ignored.md"]
    );
    Ok(())
}

/// Checks that only a walk needing Git warns about its absence and that a
/// permission failure starting Git still stops the walk.
#[test]
fn missing_git_warns_once_and_unrunnable_git_fails() -> TestResult {
    let mut wiki = Wiki::new(&[("_index.md", ""), (".hidden.md", "")], &[])?;
    wiki.repository("*.md\n")?;
    let bin = wiki.temp.path().join("bin");
    fs::create_dir(&bin)?;
    wiki.git = support::git_on(bin.as_os_str());
    let Run { result, notices } = wiki.walk();
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(paths(&result?.search_files(false)), ["_index.md"]);

    support::files(&wiki.root, &[("a.md", ""), ("docs/b.md", "")])?;
    let Run { result, notices } = wiki.walk();
    assert_eq!(notices, [Notice::GitFenceUnavailable]);
    assert_eq!(
        paths(&result?.search_files(false)),
        ["_index.md", "a.md", "docs/b.md"]
    );

    fs::write(bin.join("git"), "")?;
    fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o644))?;
    assert!(matches!(wiki.walk().result, Err(WalkError::Git(_))));
    Ok(())
}

/// Checks that an ignored wiki keeps the same entries as a standalone one.
#[test]
fn git_cannot_exclude_the_entire_wiki() -> TestResult {
    let wiki = Wiki::new(&[("_index.md", ""), ("draft/page.md", "")], &[])?;
    let standalone = wiki.walk();
    assert!(standalone.notices.is_empty());
    let before = standalone.result?;
    assert_eq!(
        paths(&before.clone().search_files(false)),
        ["_index.md", "draft/page.md"]
    );

    wiki.repository("wiki/\n")?;
    let Run { result, notices } = wiki.walk();
    assert_eq!(result?, before);
    assert!(notices.is_empty(), "{notices:?}");
    Ok(())
}

/// Checks that a missing folder contributes nothing, unlike a file or a link loop.
#[test]
fn a_missing_scope_is_distinct_from_a_listing_error() -> TestResult {
    let wiki = Wiki::new(&[("page.md", "")], &[])?;
    unix::fs::symlink("loop", wiki.root.join("loop"))?;
    let mut listing = wiki.listing();
    let context = support::running();
    let absent = listing.walk(&RelativePath::new("gone")?, context).result?;
    assert!(absent.folders.is_empty() && absent.excluded.is_empty());
    for (scope, errno) in [("page.md", libc::ENOTDIR), ("loop", libc::ELOOP)] {
        let error = listing
            .walk(&RelativePath::new(scope)?, context)
            .result
            .unwrap_err();
        let WalkError::ListFolder { path, error } = error else {
            panic!("{scope}: {error}");
        };
        assert_eq!(path, wiki.root.join(scope));
        assert_eq!(error.raw_os_error(), Some(errno));
    }
    fs::remove_dir_all(&wiki.root)?;
    assert_eq!(wiki.walk().result?, absent);
    Ok(())
}

/// Checks that a walk reports the first inaccessible folder it needs, skipping excluded ones.
#[test]
fn only_kept_folders_require_list_permission() -> TestResult {
    let mut wiki = Wiki::new(&[("private/page.md", ""), ("public/page.md", "")], &[])?;
    let root = &wiki.root;
    let private = root.join("private");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o000))?;
    let denied = wiki.walk();
    wiki.patterns = Exclusions::new(vec!["private/".to_owned()]);
    let skipped = wiki.walk();
    fs::set_permissions(root, fs::Permissions::from_mode(0o300))?;
    let shut = wiki.walk();
    fs::set_permissions(root, fs::Permissions::from_mode(0o755))?;
    fs::set_permissions(&private, fs::Permissions::from_mode(0o755))?;

    for (run, folder) in [(denied, &private), (shut, root)] {
        let error = run.result.unwrap_err();
        assert!(
            matches!(&error, WalkError::ListFolder { path, error }
            if path == folder && error.kind() == io::ErrorKind::PermissionDenied),
            "{error}"
        );
    }
    assert_eq!(
        paths(&skipped.result?.search_files(false)),
        ["public/page.md"]
    );
    Ok(())
}

/// Checks that a listable directory without search permission looks empty.
#[test]
fn unsearchable_folder_hides_its_index_and_children() -> TestResult {
    let wiki = Wiki::new(
        &[
            ("docs/_index.md", ""),
            ("docs/page.md", ""),
            ("docs/sub/page.md", ""),
        ],
        &[],
    )?;
    let docs = wiki.root.join("docs");
    fs::set_permissions(&docs, fs::Permissions::from_mode(0o600))?;
    let run = wiki.walk();
    fs::set_permissions(&docs, fs::Permissions::from_mode(0o755))?;
    let tree = run.result?;
    assert_eq!(tree.folders.len(), 2);
    assert_eq!(tree.folders[1].path.as_str(), "docs");
    assert!(tree.excluded.is_empty());
    assert!(tree.search_files(true).is_empty());
    Ok(())
}

/// Checks that the index refusal identifies a shared file before a generic
/// symlink, and distinguishes a broken link from a link to another file.
#[test_case("p.md", "the same file as a/p.md"; "local page")]
#[test_case("../b/q.md", "the same file as b/q.md"; "another folder")]
#[test_case("../../outside.md", "a symlink"; "outside file")]
#[test_case("../.hidden.md", "a symlink"; "hidden file")]
#[test_case("gone.md", "a broken link"; "missing target")]
#[test_case("_index.md", "a broken link"; "self loop")]
#[test_case("p.md/x", "a broken link"; "through a file")]
fn invalid_index_links(target: &str, reason: &str) -> TestResult {
    let wiki = Wiki::new(&[("a/p.md", ""), ("b/q.md", ""), (".hidden.md", "")], &[])?;
    fs::write(wiki.temp.path().join("outside.md"), "outside\n")?;
    unix::fs::symlink(target, wiki.root.join("a/_index.md"))?;
    let error = wiki.walk().result.expect_err("linked index");
    assert_eq!(
        error.to_string(),
        format!("Cannot read a/_index.md ({reason}).")
    );
    Ok(())
}

/// Checks that a link to a directory at the index path leaves its folder unindexed.
#[test]
fn directory_link_is_not_an_index() -> TestResult {
    let wiki = Wiki::new(&[("docs/page.md", "")], &[])?;
    unix::fs::symlink("docs", wiki.root.join("_index.md"))?;
    let tree = wiki.walk().result?;
    assert!(!tree.folders[0].index);
    assert_eq!(tree.excluded, [excluded("_index.md", Cause::Link)]);
    assert_eq!(paths(&tree.search_files(false)), ["docs/page.md"]);
    Ok(())
}

/// Checks that a FIFO cannot become an index, including through a link or case alias.
#[test_case("_index.md"; "plain")]
#[test_case("pipe"; "through a link")]
#[test_case("_INDEX.md"; "case variant")]
fn special_file_at_the_index_path(file: &str) -> TestResult {
    let wiki = Wiki::new(&[("page.md", "")], &[])?;
    let index = wiki.root.join("_index.md");
    support::fifo(&wiki.root.join(file))?;
    if file == "pipe" {
        unix::fs::symlink(file, &index)?;
    }
    let walk = wiki.walk();
    if index.exists() {
        assert!(
            matches!(walk.result, Err(WalkError::IndexNotFile { path }) if path == Path::new("_index.md"))
        );
    } else {
        assert_eq!(paths(&walk.result?.search_files(true)), ["page.md"]);
    }
    Ok(())
}

/// Checks that only a second managed name makes a hard link ambiguous.
#[test_case("docs/page.md" ; "a page in another folder")]
#[test_case("docs/_index.md" ; "another index")]
fn an_index_must_have_its_own_file(other: &str) -> TestResult {
    let wiki = Wiki::new(&[("_index.md", ""), ("docs/other.md", "")], &[])?;
    let index = wiki.root.join("_index.md");
    fs::hard_link(&index, wiki.temp.path().join("backup.md"))?;
    assert_eq!(
        paths(&wiki.walk().result?.search_files(false)),
        ["_index.md", "docs/other.md"]
    );

    fs::hard_link(index, wiki.root.join(other))?;
    let error = wiki.walk().result.expect_err("shared index");
    assert!(
        matches!(&error, WalkError::IndexNotOwn { index, file }
        if index == Path::new("_index.md") && file == Path::new(other)),
        "{error}"
    );
    Ok(())
}

/// Checks that a map only compares names in the folders it visits, while
/// counts survey every folder even when their cache is warm.
#[test_case("_index.md", "docs/page.md" ; "a page below the index")]
#[test_case("docs/_index.md", "page.md" ; "a page above the index")]
#[test_case("docs/_index.md", "docs/page.md" ; "a page beside the index")]
fn a_map_checks_ownership_within_its_scope(index: &str, page: &str) -> TestResult {
    let wiki = Wiki::new(
        &[
            (".wiki/settings.json", "{}"),
            (
                "_index.md",
                "# wiki\n[[docs/_index|docs/]]\n[[page|page]]\n***\n",
            ),
            ("docs/_index.md", "# docs\n[[docs/page|page]]\n***\n"),
        ],
        &[],
    )?;
    let settings = Settings::new(wiki.root.clone(), Vec::new());
    let draw = |depth, words| {
        let options = MapOptions {
            depth,
            words,
            ..MapOptions::default()
        };
        map::map(
            &mut wiki.listing(),
            &settings,
            "",
            &options,
            support::running(),
        )
        .result
    };
    // Both cache entries stay fresh when a hard link replaces the copy.
    fs::copy(wiki.root.join(index), wiki.root.join(page))?;
    fs::File::open(wiki.root.join(page))?
        .set_modified(fs::metadata(wiki.root.join(index))?.modified()?)?;
    draw(Some(0), true)?;
    let cache = wiki.root.join(counts::CACHE).join(counts::COUNTS);
    let previous = fs::read(&cache)?;
    fs::remove_file(wiki.root.join(page))?;
    fs::hard_link(wiki.root.join(index), wiki.root.join(page))?;

    assert!(draw(Some(0), false)?.text.contains("docs/"));
    let message = format!("Cannot read {index} (the same file as {page}).");
    let error = draw(None, false).expect_err("the expanded map sees both names");
    assert!(matches!(
        error,
        MapError::Walk(WalkError::IndexNotOwn { .. })
    ));
    assert_eq!(error.to_string(), message);
    let error = draw(Some(0), true).expect_err("the count survey sees both names");
    assert!(matches!(
        error,
        MapError::Counts(CountsError::Walk(WalkError::IndexNotOwn { .. }))
    ));
    assert_eq!(error.to_string(), message);
    assert_eq!(fs::read(cache)?, previous);
    Ok(())
}

/// Checks that a kept case variant exposes an alias of a walked page.
#[test]
fn a_case_variant_must_not_share_the_index_with_a_page() -> TestResult {
    let mut wiki = Wiki::new(&[("_Index.md", ""), ("page.md", "")], &["_Index.md"])?;
    let index = wiki.root.join("_index.md");
    let folds = index.exists();
    let tree = wiki.walk().result?;
    assert_eq!(tree.folders[0].index, folds);
    assert_eq!(paths(&tree.folders[0].files), ["page.md"]);

    wiki.patterns = Exclusions::new(Vec::new());
    let shared = if folds {
        "_Index.md"
    } else {
        assert_eq!(
            paths(&wiki.walk().result?.search_files(false)),
            ["_Index.md", "page.md"]
        );
        fs::hard_link(wiki.root.join("page.md"), &index)?;
        "page.md"
    };
    let error = wiki.walk().result.unwrap_err();
    assert!(
        matches!(&error, WalkError::IndexNotOwn { index, file }
        if index == Path::new("_index.md") && file == Path::new(shared)),
        "{error}"
    );
    let listed = wiki
        .listing()
        .find_entries(&RelativePath::root(), support::running());
    assert!(matches!(listed.result, Err(WalkError::IndexNotOwn { .. })));
    Ok(())
}

/// Checks that a vanished page cannot mask a shared index later in the tree
/// or let a generic link refusal take precedence.
#[test]
fn a_deleted_page_does_not_hide_an_alias() -> TestResult {
    let wiki = Wiki::new(
        &[
            (".hidden.md", ""),
            ("docs/first.md", ""),
            ("docs/last.md", ""),
        ],
        &[],
    )?;
    let root = &wiki.root;
    unix::fs::symlink(".hidden.md", root.join("_index.md"))?;
    unix::fs::symlink("last.md", root.join("docs/_index.md"))?;
    let mut listing = wiki.listing();
    let context = support::running();
    let docs = listing
        .find_entries(&RelativePath::new("docs")?, context)
        .result?
        .expect("docs exists before the deletion");
    assert_eq!(paths(&docs.files), ["docs/first.md", "docs/last.md"]);
    fs::remove_file(root.join("docs/first.md"))?;
    let error = listing
        .walk(&RelativePath::root(), context)
        .result
        .unwrap_err();
    assert!(
        matches!(&error, WalkError::IndexNotOwn { index, file }
        if index == Path::new("docs/_index.md") && file == Path::new("docs/last.md")),
        "{error}"
    );
    Ok(())
}

/// Checks that interruption takes precedence over any failure reading the tree.
#[test]
fn interrupted_walk_does_not_report_an_invalid_index() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let wiki = Wiki::new(&[], &[])?;
    unix::fs::symlink("missing", wiki.root.join("_index.md"))?;
    let run = wiki
        .listing()
        .walk(&RelativePath::root(), Context::new(&STOPPED));
    assert!(matches!(run.result, Err(WalkError::Interrupted(_))));
    assert!(run.notices.is_empty());
    Ok(())
}

#[cfg(target_os = "linux")]
mod not_utf8 {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    use test_case::test_case;

    use super::*;

    /// Checks that a wildcard cannot silently hide an undecodable name.
    #[test_case(b"docs/bad-\xe9.md", false; "page")]
    #[test_case(b"docs/bad-\xe9.bin", false; "other file")]
    #[test_case(b"docs/bad-\xe9", true; "folder")]
    fn invalid_name_reports_the_path_and_byte(name: &[u8], folder: bool) -> TestResult {
        let wiki = Wiki::new(&[("docs/good.md", "")], &["bad-*"])?;
        let relative = Path::new(OsStr::from_bytes(name));
        if folder {
            fs::create_dir(wiki.root.join(relative))?;
        } else {
            fs::write(wiki.root.join(relative), "")?;
        }
        let error = wiki.walk().result.expect_err("undecodable name");
        assert!(
            matches!(&error, WalkError::NotUtf8 { path, at: 9 } if path == relative),
            "{error}"
        );
        assert!(error.to_string().contains("docs/bad-\\udce9"));
        Ok(())
    }

    /// Checks that a Git rule can match raw bytes while an exclusion pattern
    /// can protect an undecodable file or folder by its ancestor.
    #[test]
    fn ignored_and_excluded_names_need_no_decoding() -> TestResult {
        let wiki = Wiki::new(&[("docs/page.md", "")], &["vendor/"])?;
        wiki.repository("build/\n*.log\n")?;
        let log = OsStr::from_bytes(b"docs/run\xe9.log");
        let file = OsStr::from_bytes(b"docs/vendor/b\xe9.md");
        let dir = OsStr::from_bytes(b"docs/vendor/d\xe9");
        fs::create_dir_all(wiki.root.join(dir))?;
        fs::create_dir_all(wiki.root.join("docs/build"))?;
        for path in [log, file, OsStr::from_bytes(b"docs/build/bad\xfe")] {
            fs::write(wiki.root.join(path), "")?;
        }
        let tree = wiki.walk().result?;
        let pattern = Cause::Pattern("vendor/".to_owned());
        assert_eq!(
            tree.excluded,
            [
                excluded("docs/build", Cause::Gitignore),
                Excluded {
                    path: log.into(),
                    cause: Cause::Gitignore
                },
                excluded("docs/vendor", pattern.clone()),
            ]
        );
        assert_eq!(paths(&tree.search_files(false)), ["docs/page.md"]);
        let scope = RelativePath::new("docs/vendor")?;
        let scoped = wiki.listing().walk(&scope, support::running()).result?;
        assert_eq!(
            scoped.excluded,
            [file, dir].map(|path| Excluded {
                path: path.into(),
                cause: pattern.clone()
            })
        );
        Ok(())
    }

    /// Checks that a raw byte sorts as its surrogate before higher Unicode characters.
    #[test]
    fn raw_names_sort_by_code_point() -> TestResult {
        let wiki = Wiki::new(&[(".🙂", ""), (".\u{e000}", "")], &[])?;
        let raw = OsStr::from_bytes(b".\xff");
        fs::write(wiki.root.join(raw), "")?;
        let tree = wiki.walk().result?;
        let names: Vec<_> = tree
            .excluded
            .iter()
            .map(|entry| entry.path.as_os_str())
            .collect();
        assert_eq!(names, [raw, OsStr::new(".\u{e000}"), OsStr::new(".🙂")]);
        Ok(())
    }
}
