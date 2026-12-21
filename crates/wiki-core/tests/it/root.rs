//! Choosing a wiki and retaining the path that a writer must check.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::root;
use wiki_core::root::Inside;
use wiki_core::root::Places;
use wiki_core::root::ResolveRootError;
use wiki_core::root::ResolveWikiError;
use wiki_core::root::ResolvedWiki;

use crate::support;
use crate::support::TestResult;

/// A project below a private home whose user settings look like a wiki marker.
struct Project {
    _temp: TempDir,
    home: PathBuf,
    cwd: PathBuf,
}

impl Project {
    /// Writes the project files and the user settings above them.
    fn new(files: &[(&str, &str)]) -> TestResult<Self> {
        let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let home = temp.path().canonicalize()?;
        let cwd = home.join("project");
        support::files(&home, &[(".wiki/settings.json", "{}")])?;
        fs::create_dir(&cwd)?;
        support::files(&cwd, files)?;
        Ok(Self {
            _temp: temp,
            home,
            cwd,
        })
    }

    /// Returns the locations used by a command in the project directory.
    fn places(&self) -> Places<'_> {
        Places {
            cwd: Ok(&self.cwd),
            home: Some(&self.home),
        }
    }

    /// Resolves an explicit path, following it to an enclosing root.
    fn resolve(&self, path: &Path) -> Run<ResolvedWiki, ResolveWikiError> {
        root::resolve_wiki(
            Some(path),
            &[],
            Inside::Resolve,
            &self.places(),
            support::running(),
        )
    }
}

/// Checks that discovery keeps the first usable nomination for the write check
/// even when its link leads to a section of another wiki.
#[test]
fn nominated_link_precedes_the_project_wiki() -> TestResult {
    let project = Project::new(&[
        ("wiki/.wiki/settings.json", "{}"),
        ("library/.wiki/settings.json", "{}"),
        ("library/_index.md", ""),
        ("library/docs/_index.md", ""),
    ])?;
    let places = project.places();
    let fallback = project.cwd.join("wiki");
    let library = project.cwd.join("library");
    let link = project.cwd.join("manual");
    unix::fs::symlink("library/docs", &link)?;
    let candidates = [project.cwd.join("missing"), link.clone(), fallback.clone()];
    let discover = |paths: &[PathBuf]| {
        root::resolve_wiki(None, paths, Inside::Resolve, &places, support::running())
    };
    let Run { result, notices } = discover(&candidates);
    let wiki = result?;
    assert_eq!(wiki.root, library);
    assert_eq!(wiki.selected, link);
    assert_eq!(
        root::named_paths(None, &wiki.selected, &places, None)?,
        [link]
    );
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]
            .description()
            .contains("library/docs: inside the wiki")
    );

    let Run { result, notices } = discover(&candidates[..1]);
    assert_eq!(result?.root, fallback);
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0]
            .description()
            .contains("wiki root is missing its _index.md")
    );
    Ok(())
}

/// Checks that a climb ignores unused links and that relative paths retain the
/// route from the shell, including a parent component after a link.
#[test]
fn write_checks_follow_only_paths_used_for_discovery() -> TestResult {
    let project = Project::new(&[(".wiki/settings.json", "{}"), ("_index.md", "")])?;
    let cwd = project.cwd.join("work");
    fs::create_dir(&cwd)?;
    unix::fs::symlink("..", cwd.join("wiki"))?;
    let logical = project.home.join("alias");
    unix::fs::symlink(&cwd, &logical)?;
    let places = Places {
        cwd: Ok(&cwd),
        ..project.places()
    };
    let wiki = root::resolve_wiki(None, &[], Inside::Resolve, &places, support::running()).result?;
    assert_eq!(wiki.root, project.cwd);
    let named = |path| root::named_paths(path, &wiki.selected, &places, Some(&logical));
    assert_eq!(named(None)?, std::slice::from_ref(&logical));
    assert_eq!(
        named(Some(Path::new("wiki/..")))?,
        [logical.clone(), cwd.join("wiki/..")]
    );
    assert_eq!(
        named(Some(&project.cwd))?,
        std::slice::from_ref(&project.cwd)
    );
    assert_eq!(named(Some(Path::new("~/project")))?, [project.cwd]);
    Ok(())
}

/// Checks that a chain of indexes stops at the first gap, while a declared
/// ancestor takes precedence over the whole chain and a nominated root.
#[test]
fn a_marker_changes_which_root_owns_a_raw_folder() -> TestResult {
    let project = Project::new(&[
        ("_index.md", ""),
        ("raw/docs/_index.md", ""),
        ("raw/docs/api/_index.md", ""),
        ("raw/docs/api/new/page.md", ""),
        ("other/.wiki/settings.json", "{}"),
    ])?;
    let docs = project.cwd.join("raw/docs");
    let raw = docs.join("api/new");
    let places = Places {
        cwd: Ok(&raw),
        ..project.places()
    };
    let climb = || {
        root::resolve_wiki_root(
            None,
            &[project.cwd.join("other")],
            &places,
            support::running(),
        )
    };
    assert_eq!(climb()?, docs);

    let Run { result, notices } = project.resolve(&raw);
    assert_eq!(result?.root, docs);
    assert_eq!(notices.len(), 2);
    assert!(
        notices[0]
            .description()
            .contains("api/new: inside the wiki")
    );
    assert!(
        notices[1]
            .description()
            .contains(".wiki/settings.json missing")
    );
    let refused = root::resolve_wiki(Some(&raw), &[], Inside::Refuse, &places, support::running());
    assert!(
        matches!(refused.result, Err(ResolveWikiError::Inside { enclosing }) if enclosing == docs)
    );
    assert!(refused.notices.is_empty());

    support::files(&project.cwd, &[(".wiki/settings.json", "{}")])?;
    assert_eq!(climb()?, project.cwd);
    Ok(())
}

/// Checks that a raw project only climbs when it has no indexed tree of its own.
#[test]
fn a_project_wiki_takes_precedence_over_an_indexed_ancestor() -> TestResult {
    let project = Project::new(&[("_index.md", ""), ("raw/wiki/page.md", "")])?;
    let raw = project.cwd.join("raw");
    let places = Places {
        cwd: Ok(&raw),
        ..project.places()
    };
    let discover = || root::resolve_wiki_root(None, &[], &places, support::running());
    assert_eq!(discover()?, project.cwd);
    fs::write(raw.join("wiki/_index.md"), "")?;
    assert_eq!(discover()?, raw.join("wiki"));
    Ok(())
}

/// Checks that ambiguous discovery names the innermost and outermost markers
/// while an explicit inner root selects that wiki.
#[test]
fn nested_markers_are_ambiguous_below_the_inner_root() -> TestResult {
    let project = Project::new(&[
        (".wiki/settings.json", "{}"),
        ("vendor/.wiki/settings.json", "{}"),
        ("vendor/guest/.wiki/settings.json", "{}"),
        ("vendor/guest/_index.md", ""),
        ("vendor/guest/notes/page.md", ""),
    ])?;
    let guest = project.cwd.join("vendor/guest");
    let notes = guest.join("notes");
    let places = Places {
        cwd: Ok(&notes),
        ..project.places()
    };
    let error = root::resolve_wiki_root(None, &[], &places, support::running()).unwrap_err();
    assert!(
        matches!(&error, ResolveRootError::Ambiguous { nearest, farthest }
        if nearest == &guest && farthest == &project.cwd),
        "{error}"
    );
    assert!(matches!(
        root::enclosing_wiki_root(&notes, &places),
        Err(ResolveRootError::Ambiguous { .. })
    ));
    assert_eq!(project.resolve(&guest).result?.root, guest);
    Ok(())
}

/// Checks that the user's settings cannot claim the project, even through a linked config directory.
#[test]
fn home_and_config_home_are_exempt() -> TestResult {
    let project = Project::new(&[("docs/page.md", "")])?;
    let docs = project.cwd.join("docs");
    let places = Places {
        cwd: Ok(&docs),
        ..project.places()
    };
    unix::fs::symlink("../.wiki", project.cwd.join(".wiki"))?;
    assert!(matches!(
        root::resolve_wiki_root(None, &[], &places, support::running()),
        Err(ResolveRootError::NotFound)
    ));
    assert_eq!(root::enclosing_wiki_root(&docs, &places)?, None);
    fs::write(docs.join("_index.md"), "")?;
    assert_eq!(
        root::resolve_wiki_root(None, &[], &places, support::running())?,
        docs
    );
    // A contiguous index chain must not make the user's settings wiki policy.
    fs::write(project.cwd.join("_index.md"), "")?;
    assert!(matches!(
        project.resolve(&docs).result,
        Err(ResolveWikiError::Reserved { root }) if root == project.cwd
    ));
    Ok(())
}

/// Checks that fixing a dangling hook causes a refusal after all notices.
#[test_case(false; "file")]
#[test_case(true; "directory")]
fn hook_refusal_keeps_ordered_notices(directory: bool) -> TestResult {
    let project = Project::new(&[("_index.md", ""), ("docs/.wiki/settings.json", "{}")])?;
    let docs = project.cwd.join("docs");
    let hook = docs.join(".wiki/wiki.py");
    let target = docs.join("hook");
    unix::fs::symlink("../hook", &hook)?;
    let inside = docs.join("drafts");
    let accepted = project.resolve(&inside);
    assert_eq!(accepted.result?.root, docs);
    if directory {
        fs::create_dir(target)?;
    } else {
        fs::write(target, "raise RuntimeError\n")?;
    }
    let Run { result, notices } = project.resolve(&inside);
    assert!(matches!(result, Err(ResolveWikiError::Hook { path }) if path == hook));
    assert_eq!(notices, accepted.notices);
    assert_eq!(notices.len(), 3);
    assert!(notices[0].description().contains("drafts: inside the wiki"));
    assert!(notices[1].description().contains("missing its _index.md"));
    assert!(
        notices[2]
            .description()
            .contains("_index.md extends above the wiki root")
    );
    Ok(())
}

/// Checks that a linked declaration takes precedence over disconnected indexes,
/// and that filling the gap connects the tree.
#[test]
fn undeclared_root_cannot_absorb_another_wiki() -> TestResult {
    let project = Project::new(&[
        ("_index.md", ""),
        ("raw/island/_index.md", ""),
        (".hidden/.wiki/settings.json", "{}"),
    ])?;
    let host = &project.cwd;
    let link = host.join("guest");
    support::files(&project.home, &[("other/.wiki/settings.json", "{}")])?;
    unix::fs::symlink("../other", &link)?;
    assert!(
        matches!(project.resolve(host).result, Err(ResolveWikiError::Encloses { nested }) if nested == link)
    );
    fs::remove_file(link)?;
    assert!(
        matches!(project.resolve(host).result, Err(ResolveWikiError::Islands { island }) if island == host.join("raw/island"))
    );
    fs::write(host.join("raw/_index.md"), "")?;
    assert_eq!(project.resolve(host).result?.root, *host);
    Ok(())
}

/// Checks that a directory at the marker path neither declares a root nor
/// triggers advice about restoring a missing settings file.
#[test]
fn a_directory_is_not_a_settings_file() -> TestResult {
    let project = Project::new(&[])?;
    fs::create_dir_all(project.cwd.join(".wiki/settings.json"))?;
    assert!(matches!(
        project.resolve(&project.cwd).result,
        Err(ResolveWikiError::NoWiki { .. })
    ));
    fs::write(project.cwd.join("_index.md"), "")?;
    let run = project.resolve(&project.cwd);
    assert_eq!(run.result?.root, project.cwd);
    assert!(run.notices.is_empty());
    Ok(())
}

/// Checks that an unlistable subtree cannot hide a disconnected index.
#[test]
fn island_search_reports_the_inaccessible_folder() -> TestResult {
    let project = Project::new(&[("_index.md", ""), ("raw/island/_index.md", "")])?;
    let raw = project.cwd.join("raw");
    fs::set_permissions(&raw, fs::Permissions::from_mode(0o000))?;
    let run = project.resolve(&project.cwd);
    fs::set_permissions(&raw, fs::Permissions::from_mode(0o755))?;
    assert!(
        matches!(run.result, Err(ResolveWikiError::ListFolder { text })
        if text == format!("[Errno 13] Permission denied: '{}'", raw.display()))
    );
    Ok(())
}

/// Checks that island selection orders undecodable names by surrogate code point.
#[cfg(target_os = "linux")]
#[test]
fn island_order_uses_surrogate_escapes() -> TestResult {
    let project = Project::new(&[("_index.md", ""), ("é/island/_index.md", "")])?;
    let folder = project.cwd.join(OsStr::from_bytes(b"\x80"));
    support::files(&folder, &[("island/_index.md", "")])?;
    let error = project.resolve(&project.cwd).result.unwrap_err();
    assert!(
        matches!(error, ResolveWikiError::Islands { island } if island == folder.join("island"))
    );
    Ok(())
}

/// Checks that the JSON notice leaves the path unquoted while diagnostics quote invalid bytes.
#[test]
fn unsafe_names_are_quoted_only_in_diagnostics() -> TestResult {
    let project = Project::new(&[("wiki/.wiki/settings.json", "{}"), ("wiki/_index.md", "")])?;
    let name = OsStr::from_bytes(b"caf\xe9");
    let wiki = project.cwd.join("wiki");
    let missing = project.resolve(&project.cwd.join(name)).result.unwrap_err();
    assert!(missing.to_string().contains("/caf\\udce9'"), "{missing}");
    let Run { result, notices } = project.resolve(&wiki.join(name));
    assert_eq!(result?.root, wiki);
    assert_eq!(notices.len(), 1);
    let path = format!("{}/caf\\udce9", wiki.display());
    assert!(notices[0].description().starts_with(&format!("{path}:")));
    assert!(notices[0].diagnostic().starts_with(&format!("'{path}':")));
    Ok(())
}

/// Checks that an absolute or home-relative path works without a working folder.
#[test]
fn resolution_reads_the_working_folder_only_when_needed() -> TestResult {
    let project = Project::new(&[("_index.md", "")])?;
    let lost = io::Error::from_raw_os_error(2);
    let places = Places {
        cwd: Err(&lost),
        ..project.places()
    };
    let resolve = |path| root::resolve_wiki_root(Some(path), &[], &places, support::running());
    for path in ["~/project", ".//~/project/", "~/project/a/.."] {
        assert_eq!(resolve(Path::new(path))?, project.cwd, "{path}");
    }
    assert_eq!(resolve(&project.cwd)?, project.cwd);
    assert!(matches!(
        resolve(Path::new("~user/project")),
        Err(ResolveRootError::NoHome)
    ));
    for (error, expected) in [
        (lost, "[Errno 2] No such file or directory"),
        (io::Error::other("the folder is gone"), "the folder is gone"),
    ] {
        let places = Places {
            cwd: Err(&error),
            ..project.places()
        };
        let failure =
            root::resolve_wiki_root(Some(Path::new("wiki")), &[], &places, support::running());
        assert!(matches!(failure, Err(ResolveRootError::Cwd { text }) if text == expected));
    }
    Ok(())
}

/// Checks that invalid home values fail where the resolver needs the home.
#[test_case(None, "~/wiki"; "no home for expansion")]
#[test_case(None, "/wiki"; "no home for exemptions")]
#[test_case(Some("~home"), "~/wiki"; "unresolved home")]
#[test_case(Some("~/"), "/wiki"; "bare tilde home")]
fn invalid_home(home: Option<&str>, path: &str) -> TestResult {
    let project = Project::new(&[])?;
    let places = Places {
        home: home.map(Path::new),
        ..project.places()
    };
    let run = root::resolve_wiki(
        Some(Path::new(path)),
        &[],
        Inside::Resolve,
        &places,
        support::running(),
    );
    assert!(
        matches!(
            run.result,
            Err(ResolveWikiError::Root(ResolveRootError::NoHome))
        ),
        "{run:?}"
    );
    Ok(())
}

/// Checks that both the project search and the scan below a candidate root can stop.
#[test]
fn interrupted_discovery_returns_no_root() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let project = Project::new(&[("wiki/_index.md", "")])?;
    let places = project.places();
    let context = Context::new(&STOPPED);
    assert!(matches!(
        root::resolve_wiki_root(None, &[], &places, context),
        Err(ResolveRootError::Interrupted(_))
    ));
    let run = root::resolve_wiki(
        Some(Path::new("wiki")),
        &[],
        Inside::Resolve,
        &places,
        context,
    );
    assert!(matches!(run.result, Err(ResolveWikiError::Interrupted(_))));
    assert!(run.notices.is_empty());
    Ok(())
}
