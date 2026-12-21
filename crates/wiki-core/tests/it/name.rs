//! Resolving read keys, scope hints and entry names on disk.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::git::Git;
use wiki_core::name;
use wiki_core::name::ReadRootNameError;
use wiki_core::name::RefuseNestedWikiError;
use wiki_core::name::ResolveNameError;
use wiki_core::read::ReadError;
use wiki_core::settings::Block;
use wiki_core::settings::CheckSettingsError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::WalkError;

use crate::support;
use crate::support::TestResult;

/// A wiki with a known folder name and a fresh listing for each lookup.
struct Wiki {
    _temp: TempDir,
    root: PathBuf,
    settings: Settings,
    git: Git,
}

impl Wiki {
    /// Makes a wiki named notes, with its settings read on demand.
    fn new(files: &[(&str, &str)]) -> TestResult<Self> {
        let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = temp.path().canonicalize()?.join("notes");
        fs::create_dir(&root)?;
        support::files(&root, files)?;
        let settings = Settings::new(root.clone(), Vec::new());
        Ok(Self {
            _temp: temp,
            root,
            settings,
            git: support::git(),
        })
    }

    /// Returns a new view of the files under the wiki's own policy.
    fn listing(&self) -> Listing<'_> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(&self.settings),
            &self.git,
        )
    }

    /// Resolves a read key to its absolute target.
    fn page(&self, name: &str) -> Result<PathBuf, ResolveNameError> {
        name::resolve_path(&mut self.listing(), name, support::running()).result
    }

    /// Resolves a scope to its root-relative folder.
    fn scope(&self, name: &str) -> Result<RelativePath, ResolveNameError> {
        name::resolve_folder(&mut self.listing(), name, support::running()).result
    }
}

/// Checks that a link through a missing directory leaves the key to the
/// sibling page until the literal path can be opened.
#[test_case("missing/../design.md", "design.md"; "link to a file")]
#[test_case("missing/..", "_index.md"; "link to a directory")]
fn broken_link_does_not_shadow_a_page(target: &str, repaired: &str) -> TestResult {
    let wiki = Wiki::new(&[("design.md", ""), ("_index.md", ""), ("alias.md", "")])?;
    unix::fs::symlink(target, wiki.root.join("alias"))?;
    assert_eq!(wiki.page("alias")?, wiki.root.join("alias.md"));
    fs::create_dir(wiki.root.join("missing"))?;
    assert_eq!(wiki.page("alias")?, wiki.root.join(repaired));
    Ok(())
}

/// Checks that an escaping page link gives the same refusal with either read key.
#[test_case("page"; "implicit suffix")]
#[test_case("page.md"; "explicit suffix")]
fn page_links_cannot_leave_the_wiki(key: &str) -> TestResult {
    let wiki = Wiki::new(&[])?;
    fs::write(wiki.root.with_file_name("outside.md"), "Outside.")?;
    unix::fs::symlink("../outside.md", wiki.root.join("page.md"))?;
    assert!(matches!(
        wiki.page(key),
        Err(ResolveNameError::OutsideRoot { name }) if name == key
    ));
    Ok(())
}

/// Checks that a broken directory index only fails reads that need the index.
#[test]
fn broken_index_leaves_the_key_to_the_page() -> TestResult {
    let wiki = Wiki::new(&[("core.md", ""), ("core/design.md", "")])?;
    unix::fs::symlink("missing/../design.md", wiki.root.join("core/_index.md"))?;
    assert_eq!(wiki.page("core")?, wiki.root.join("core.md"));
    for key in ["core/_index", "core/_index.md"] {
        let error = wiki.page(key).unwrap_err();
        assert!(
            matches!(&error, ResolveNameError::Walk(WalkError::IndexBrokenLink { path })
            if path == Path::new("core/_index.md")),
            "{key}: {error}"
        );
    }
    fs::create_dir(wiki.root.join("core/missing"))?;
    for key in ["core", "core/_index", "core/_index.md"] {
        assert_eq!(wiki.page(key)?, wiki.root.join("core/design.md"), "{key}");
    }
    Ok(())
}

/// Checks that a folder alias reads its index but a row can still target the
/// page beside it, while a literal file takes the stem away from a page.
#[test]
fn row_targets_distinguish_files_and_directory_aliases() -> TestResult {
    let wiki = Wiki::new(&[
        ("topic/_index.md", ""),
        ("alias.md", ""),
        ("tool", ""),
        ("tool.md", ""),
        ("app.config.md", ""),
    ])?;
    let root = &wiki.root;
    unix::fs::symlink("topic", root.join("alias"))?;
    assert_eq!(wiki.page("alias")?, root.join("topic/_index.md"));
    assert_eq!(
        name::target_page(root, "alias"),
        Some(root.join("alias.md"))
    );
    assert!(name::links_by_stem(root, &RelativePath::new("alias.md")?));
    assert_eq!(name::target_page(root, "tool"), None);
    assert!(!name::links_by_stem(root, &RelativePath::new("tool.md")?));
    for target in ["tool.md/", "tool.md/."] {
        assert_eq!(name::target_page(root, target), Some(root.join("tool.md")));
    }
    let page = RelativePath::new("app.config.md")?;
    assert_eq!(name::path_to_name(root, &page)?, "app.config");
    assert_eq!(name::link_target(&page).as_deref(), Some("app.config"));
    assert_eq!(
        name::target_page(root, "../notes/app.config"),
        Some(root.join("../notes/app.config.md"))
    );
    Ok(())
}

/// Checks that a miss suggests the only visible matching stem and loses the
/// suggestion when a second page with that stem appears.
#[test]
fn read_suggests_only_a_unique_visible_page() -> TestResult {
    let wiki = Wiki::new(&[
        (
            ".wiki/settings.json",
            r#"{"exclude":{"patterns":["vendor/"]}}"#,
        ),
        ("api/guide.md", ""),
        ("vendor/guide.md", ""),
        (".drafts/guide.md", ""),
    ])?;
    let miss = |key| match wiki.page(key).unwrap_err() {
        ResolveNameError::EntryNotFound { suggestion, .. } => suggestion,
        error => panic!("{key}: {error}"),
    };
    assert_eq!(miss("old/guide/").as_deref(), Some("api/guide"));
    assert_eq!(miss("guide.md"), None);
    assert_eq!(miss(" "), None);
    support::files(&wiki.root, &[("sdk/guide.md", "")])?;
    assert_eq!(miss("guide"), None);
    Ok(())
}

/// Checks that each suggested key reads the matching page under its on-disk spelling.
#[test]
fn read_hints_survive_collisions_and_decomposed_names() -> TestResult {
    let wiki = Wiki::new(&[
        ("api/tool", "Attachment."),
        ("api/tool.md", "Page."),
        ("api/guide/_index.md", "Folder."),
        ("api/guide.md", "Page."),
        ("cafe\u{301}/menu.md", "Page."),
    ])?;
    for key in ["tool", "guide", "menu"] {
        let error = wiki.page(key).unwrap_err();
        let ResolveNameError::EntryNotFound {
            suggestion: Some(hint),
            ..
        } = error
        else {
            panic!("{key}: {error}");
        };
        assert_eq!(fs::read_to_string(wiki.page(&hint)?)?, "Page.", "{hint}");
    }
    Ok(())
}

/// Checks that a scope hint points only to a usable folder.
#[test]
fn scope_hints_omit_excluded_folders_and_missing_paths() -> TestResult {
    let wiki = Wiki::new(&[
        (
            ".wiki/settings.json",
            r#"{"exclude":{"patterns":["drafts/"]}}"#,
        ),
        ("intro.md", ""),
        ("docs/api.md", ""),
        ("drafts/api.md", ""),
    ])?;
    for (key, expected) in [
        (
            "intro.md",
            Some("a scope is a folder and this is a page in the wiki root"),
        ),
        (
            "docs/api",
            Some("a scope is a folder and this is a page; did you mean docs?"),
        ),
        ("notes/docs", Some("did you mean docs?")),
        ("notes/drafts", None),
        ("drafts/api", None),
        ("drafts/missing/..", None),
        ("notes/missing/x", None),
    ] {
        let error = wiki.scope(key).unwrap_err();
        let ResolveNameError::FolderNotFound { hint, .. } = error else {
            panic!("{key}: {error}");
        };
        assert_eq!(hint.as_deref(), expected, "{key}");
    }
    Ok(())
}

/// Checks that direct hits and empty listings need no exclude policy, while
/// a suggestion search with candidates and a real scope both require it.
#[test]
fn invalid_exclusions_fail_only_when_needed() -> TestResult {
    let wiki = Wiki::new(&[
        (".wiki/settings.json", r#"{"exclude":1}"#),
        ("_index.md", ""),
    ])?;
    assert!(matches!(
        wiki.page("missing"),
        Err(ResolveNameError::EntryNotFound { .. })
    ));
    support::files(&wiki.root, &[("docs/page.md", "")])?;
    assert_eq!(wiki.page("docs/page")?, wiki.root.join("docs/page.md"));
    assert!(matches!(
        wiki.scope("missing"),
        Err(ResolveNameError::FolderNotFound { .. })
    ));
    for error in [
        wiki.page("missing").unwrap_err(),
        wiki.scope("docs").unwrap_err(),
    ] {
        assert!(
            matches!(
                error,
                ResolveNameError::Walk(WalkError::Settings(CheckSettingsError::Block(
                    Block::Exclude
                )))
            ),
            "{error}"
        );
    }
    Ok(())
}

/// Checks that a scope cannot escape its root or enter an excluded tree through an alias.
#[test]
fn scope_uses_the_destination_of_a_link() -> TestResult {
    let wiki = Wiki::new(&[
        (
            ".wiki/settings.json",
            r#"{"exclude":{"patterns":["drafts/"]}}"#,
        ),
        ("drafts/api/notes.md", ""),
        (".private/notes.md", ""),
        ("public/api/notes.md", ""),
    ])?;
    for (alias, target) in [
        ("out", ".."),
        ("hidden", ".private"),
        ("draft", "drafts"),
        ("docs", "public"),
    ] {
        unix::fs::symlink(target, wiki.root.join(alias))?;
    }
    assert!(matches!(
        wiki.scope("out"),
        Err(ResolveNameError::OutsideRoot { .. })
    ));
    assert!(matches!(
        wiki.scope("hidden"),
        Err(ResolveNameError::Excluded { .. })
    ));
    assert!(
        matches!(wiki.scope("draft/api"), Err(ResolveNameError::ExcludedByPattern { name, pattern })
        if name == "draft/api" && pattern == "drafts/")
    );
    assert_eq!(wiki.scope("docs/api")?.as_str(), "public/api");
    Ok(())
}

/// Checks that a newline cannot expose an excluded subtree to a scope or walk.
#[test]
fn exclusions_cover_newlines_in_scopes_and_walks() -> TestResult {
    let wiki = Wiki::new(&[
        (
            ".wiki/settings.json",
            r#"{"exclude":{"patterns":["vendor/**"]}}"#,
        ),
        ("vendor/a\nb/.wiki/settings.json", "{}"),
        ("vendor/a\nb/page.md", ""),
    ])?;
    assert!(matches!(
        wiki.scope("vendor/a\nb"),
        Err(ResolveNameError::ExcludedByPattern { pattern, .. }) if pattern == "vendor/**"
    ));
    let tree = wiki
        .listing()
        .walk(&RelativePath::root(), support::running())
        .result?;
    name::refuse_enclosed_wiki(&wiki.root, &tree)?;
    assert_eq!(
        wiki.page("vendor/a\nb/page")?,
        wiki.root.join("vendor/a\nb/page.md")
    );
    Ok(())
}

/// Checks that the nearest guest owns its descendants and that a walk only
/// refuses an enclosed wiki when its scope reaches one.
#[test]
fn nested_wiki_boundaries_apply_in_both_directions() -> TestResult {
    let wiki = Wiki::new(&[
        (".wiki/settings.json", "{}"),
        ("a/.wiki/settings.json", "{}"),
        ("a/guest/.wiki/settings.json", "{}"),
        ("a/guest/docs/new/page.md", ""),
        ("b/page.md", ""),
    ])?;
    let root = &wiki.root;
    let scope = wiki.scope("a/guest/docs/new")?;
    assert_eq!(
        name::refuse_enclosing_wiki(root, &scope),
        Err(RefuseNestedWikiError::InsideWiki {
            path: root.join("a/guest")
        })
    );
    let mut listing = wiki.listing();
    let tree = listing
        .walk(&RelativePath::root(), support::running())
        .result?;
    assert_eq!(
        name::refuse_enclosed_wiki(root, &tree),
        Err(RefuseNestedWikiError::EnclosesWiki {
            path: root.join("a")
        })
    );
    let sibling = listing
        .walk(&RelativePath::new("b")?, support::running())
        .result?;
    name::refuse_enclosed_wiki(root, &sibling)?;
    Ok(())
}

/// Checks that a scope fails when its parent can be searched but not listed.
#[test]
fn scope_reports_an_unlistable_parent() -> TestResult {
    let wiki = Wiki::new(&[("a/b/page.md", "")])?;
    let locked = wiki.root.join("a");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o100))?;
    let resolved = wiki.scope("a/b");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
    assert!(
        matches!(resolved, Err(ResolveNameError::Walk(WalkError::ListFolder { path, .. }))
        if path == locked)
    );
    Ok(())
}

/// Checks that stopping a suggestion search or scope lookup reports an interrupt.
#[test]
fn interrupted_lookups_return_no_hint() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let wiki = Wiki::new(&[("docs/page.md", "")])?;
    let stopped = Context::new(&STOPPED);
    let mut listing = wiki.listing();
    assert!(matches!(
        name::resolve_path(&mut listing, "missing", stopped).result,
        Err(ResolveNameError::Interrupted(_))
    ));
    assert!(matches!(
        name::resolve_folder(&mut listing, "docs", stopped).result,
        Err(ResolveNameError::Interrupted(_))
    ));
    Ok(())
}

/// Checks that containment respects path components and the POSIX double-slash anchor.
#[test_case("/w", "/w", Some(""); "the root")]
#[test_case("/w", "/w/a/b", Some("a/b"); "a path below it")]
#[test_case("/w", "/wx", None; "shared prefix")]
#[test_case("/w", "//w/a", None; "different anchor")]
#[test_case("/w", "/w/./a", Some("./a"); "dot component")]
#[test_case("/", "/a", Some("a"); "file system root")]
#[test_case("/w", "w/a", None; "relative path")]
fn containment_and_relative_spelling(root: &str, path: &str, relative: Option<&str>) {
    let root = Path::new(root);
    let path = Path::new(path);
    assert_eq!(name::inside_root(root, path), relative.is_some());
    if let Some(relative) = relative {
        assert_eq!(name::relpath(root, path), relative);
    }
}

/// Checks that a managed path cannot contain an absolute anchor, a traversal
/// component, an empty name or a NUL.
#[test]
fn managed_paths_require_plain_relative_names() -> TestResult {
    assert_eq!(RelativePath::new("")?, RelativePath::root());
    assert_eq!(RelativePath::new("docs/.draft")?.as_str(), "docs/.draft");
    for path in ["/docs", "a//b", "a/", "a/./b", "a/../b", "a\0b"] {
        assert!(RelativePath::new(path).is_err(), "{path:?}");
    }
    Ok(())
}

/// Checks that a missing name falls back to the folder while a damaged index fails.
#[test]
fn root_name_prefers_the_index() -> TestResult {
    let wiki = Wiki::new(&[])?;
    let index = wiki.root.join("_index.md");
    let root = RelativePath::root();
    let name = || name::path_to_name(&wiki.root, &root);
    assert_eq!(name()?, "notes");
    fs::write(&index, "---\ndesc: unnamed\n---\n")?;
    assert_eq!(name()?, "notes");
    fs::write(&index, "---\nname: Library\n---\n")?;
    assert_eq!(name()?, "Library");
    fs::write(&index, b"---\nname: \xe9\n---\n")?;
    assert!(matches!(
        name(),
        Err(ReadRootNameError::Read(ReadError::Decode { start: 10, .. }))
    ));
    assert_eq!(name::link_target(&root), None);
    Ok(())
}

/// Checks that a link to an undecodable path permits a direct read but cannot
/// supply a managed scope or an implicit root name.
#[cfg(target_os = "linux")]
#[test]
fn undecodable_folder_can_be_read_but_not_named() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let wiki = Wiki::new(&[])?;
    let name = OsStr::from_bytes(b"caf\xe9");
    let folder = wiki.root.join(name);
    support::files(&folder, &[("page.md", "")])?;
    unix::fs::symlink(name, wiki.root.join("cafe"))?;
    assert_eq!(wiki.page("cafe/page")?, folder.join("page.md"));
    assert!(
        matches!(wiki.scope("cafe"), Err(ResolveNameError::Walk(WalkError::NotUtf8 { path, at: 3 }))
        if path == Path::new(name))
    );
    let root = RelativePath::root();
    assert!(
        matches!(name::path_to_name(&folder, &root), Err(ReadRootNameError::NotUtf8 { path, at: 3 })
        if path == folder)
    );
    fs::write(folder.join("_index.md"), "---\nname: Cafe\n---\n")?;
    assert_eq!(name::path_to_name(&folder, &root)?, "Cafe");
    Ok(())
}
