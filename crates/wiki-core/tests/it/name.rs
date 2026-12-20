//! Tests for the names of a wiki's entries: how a typed name becomes a file
//! or a folder, and the name, the link target and the page of a path.
//!
//! The probe holds every function here to v1's answers on the fixture
//! families, the probe's own trees and the corpora. These tests hold what
//! those trees do not show, each with v1's answer for the same tree: a
//! broken exclude block, a folder that cannot be listed, an interrupt, the
//! paths that `pathlib` reads by their text, and names that are not UTF-8,
//! which run on Linux alone, since macOS refuses such names.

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
use wiki_core::Run;
use wiki_core::exclusion::Exclusions;
use wiki_core::name;
use wiki_core::name::ResolveNameError;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

/// A temporary folder that holds a test's wiki at `w`.
struct Sandbox {
    _guard: TempDir,
    /// The wiki's root, resolved.
    root: PathBuf,
}

impl Sandbox {
    /// Makes a sandbox whose wiki holds `files`, each a path below the root
    /// and its text, with the folders they are in.
    fn new(files: &[(&str, &str)]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let root = guard.path().canonicalize()?.join("w");
        fs::create_dir(&root)?;
        for (relative, text) in files {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().unwrap_or(&root))?;
            fs::write(path, text)?;
        }
        Ok(Self {
            _guard: guard,
            root,
        })
    }

    /// Resolves `typed` as `read` does, under the wiki's own settings, and
    /// returns the file below the root or the error's text.
    fn resolve_path(&self, typed: &str, context: Context<'_>) -> Result<String, ResolveNameError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let git = support::git();
        let mut listing = Listing::new(self.root.clone(), PatternSource::Settings(&settings), &git);
        let Run { result, .. } = name::resolve_path(&mut listing, typed, context);
        result.map(|path| {
            name::relpath(&self.root, &path)
                .to_string_lossy()
                .into_owned()
        })
    }

    /// Resolves `typed` as a scope is, under the wiki's own settings.
    fn resolve_folder(
        &self,
        typed: &str,
        context: Context<'_>,
    ) -> Result<RelativePath, ResolveNameError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let git = support::git();
        let mut listing = Listing::new(self.root.clone(), PatternSource::Settings(&settings), &git);
        name::resolve_folder(&mut listing, typed, context).result
    }
}

/// Checks that a broken index leaves the folder's name to its sibling page
/// until the directory before `..` exists.
#[test]
fn read_falls_back_to_the_page_beside_a_broken_index() -> TestResult {
    let sandbox = Sandbox::new(&[
        ("core.md", "Requested page.\n"),
        ("core/design.md", "Other.\n"),
    ])?;
    unix::fs::symlink("missing/../design.md", sandbox.root.join("core/_index.md"))?;
    assert_eq!(sandbox.resolve_path("core", support::running())?, "core.md");
    // A miss walks the tree for suggestions and reports the broken index.
    for name in ["core/_index", "core/_index.md"] {
        let result = sandbox.resolve_path(name, support::running());
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("Cannot read core/_index.md (a broken link).".to_owned())
        );
    }

    fs::create_dir(sandbox.root.join("core/missing"))?;
    for name in ["core", "core/_index", "core/_index.md"] {
        assert_eq!(
            sandbox.resolve_path(name, support::running())?,
            "core/design.md"
        );
    }
    Ok(())
}

/// Checks that a broken link in place of a file or folder leaves the
/// read key to the page with the same stem.
#[test_case("missing/../design.md"; "a file")]
#[test_case("missing/.."; "a folder")]
fn read_resolves_a_page_beside_a_broken_symlink(target: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("ghost.md", ""), ("design.md", ""), ("_index.md", "")])?;
    unix::fs::symlink(target, sandbox.root.join("ghost"))?;
    assert_eq!(
        sandbox.resolve_path("ghost", support::running())?,
        "ghost.md"
    );
    Ok(())
}

/// Checks that an exclude block that fails its check fails a resolution
/// only where v1 first reads the patterns: never for a name that names a
/// page, nor for a miss in a root that holds dot entries and its index
/// alone, but for a miss in a root that holds a page, and for a scope below
/// the root.
#[test]
fn a_broken_exclude_block_fails_only_where_v1_reads_it() -> TestResult {
    const BROKEN: &str = "The exclude block must be a JSON object in .wiki/settings.json.";
    let sandbox = Sandbox::new(&[
        (".wiki/settings.json", r#"{"exclude": 1}"#),
        ("_index.md", ""),
    ])?;
    assert_eq!(
        sandbox
            .resolve_path("missing", support::running())
            .map_err(|error| error.to_string()),
        Err("Wiki entry not found: 'missing'".to_owned())
    );
    fs::write(sandbox.root.join("page.md"), "")?;
    fs::create_dir(sandbox.root.join("sub"))?;
    assert_eq!(sandbox.resolve_path("page", support::running())?, "page.md");
    assert_eq!(
        sandbox
            .resolve_path("missing", support::running())
            .map_err(|error| error.to_string()),
        Err(BROKEN.to_owned())
    );
    assert_eq!(
        sandbox
            .resolve_folder("nope", support::running())
            .map_err(|error| error.to_string()),
        Err("Wiki folder not found: 'nope'".to_owned())
    );
    assert_eq!(
        sandbox
            .resolve_folder("sub", support::running())
            .map_err(|error| error.to_string()),
        Err(BROKEN.to_owned())
    );
    Ok(())
}

/// Checks that a scope below a folder that can be searched but not listed
/// fails where v1's lookup of its spelling lists that folder, with Python's
/// line for the error.
#[test]
fn a_scope_below_a_folder_that_cannot_be_listed_fails_as_v1_does() -> TestResult {
    let sandbox = Sandbox::new(&[("a/b/page.md", "")])?;
    let locked = sandbox.root.join("a");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o100))?;
    let resolved = sandbox.resolve_folder("a/b", support::running());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))?;
    assert_eq!(
        resolved.map_err(|error| error.to_string()),
        Err(format!(
            "[Errno 13] Permission denied: '{}'",
            locked.display()
        ))
    );
    Ok(())
}

/// Checks that a run asked to stop ends a resolution that walks the tree or
/// lists a folder, as the run's interrupt.
#[test]
fn a_run_asked_to_stop_ends_the_resolution() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let sandbox = Sandbox::new(&[("a/page.md", "")])?;
    let stopped = Context::new(&STOPPED);
    assert!(matches!(
        sandbox.resolve_path("missing", stopped),
        Err(ResolveNameError::Interrupted(_))
    ));
    assert!(matches!(
        sandbox.resolve_folder("a", stopped),
        Err(ResolveNameError::Interrupted(_))
    ));
    Ok(())
}

/// Checks that a path is under the root as v1's `_inside_root` reads it, by
/// the parts `pathlib` parses: a name that only opens with the root's, two
/// separators that open a path and a relative path are not, and a `.` part
/// is no part.
#[test_case("/w", "/w", true; "the root itself")]
#[test_case("/w", "/w/a", true; "a path below it")]
#[test_case("/w", "/wx", false; "a name that opens with the root's")]
#[test_case("/w", "//w/a", false; "two separators")]
#[test_case("/w", "/w/./a", true; "a dot part")]
#[test_case("/", "/a", true; "below the file system's root")]
#[test_case("/w", "w/a", false; "a relative path")]
fn a_path_is_inside_the_root_by_its_parts(root: &str, path: &str, inside: bool) {
    assert_eq!(name::inside_root(Path::new(root), Path::new(path)), inside);
}

/// Checks that a literal target's suffix belongs to the last name of the
/// path, even when the index leaves a separator or a dot after it.
#[test_case("page.md/"; "a trailing separator")]
#[test_case("page.md/."; "a final dot component")]
fn a_literal_target_is_a_page_by_its_last_name(target: &str) -> TestResult {
    let sandbox = Sandbox::new(&[("page.md", "")])?;
    assert_eq!(
        name::target_page(&sandbox.root, target),
        Some(sandbox.root.join("page.md"))
    );
    Ok(())
}

/// Checks that a path below the root is spelled by its text past the root,
/// as v1's `_relpath` spells it.
#[test_case("/w", "/w/a/b", "a/b"; "a path below it")]
#[test_case("/w", "/w", ""; "the root itself")]
#[test_case("/", "/a", "a"; "below the file system's root")]
fn a_path_below_the_root_is_spelled_past_it(root: &str, path: &str, spelled: &str) {
    assert_eq!(name::relpath(Path::new(root), Path::new(path)), spelled);
}

/// Checks that a walk that reaches a folder declaring a wiki of its own is
/// refused with v1's line, which names that folder, and that the root's own
/// declaration is none, as a walk that reaches no other is not.
#[test]
fn a_walk_that_reaches_a_declared_wiki_is_refused() -> TestResult {
    let sandbox = Sandbox::new(&[
        (".wiki/settings.json", "{}"),
        ("_index.md", ""),
        ("a/inner/.wiki/settings.json", "{}"),
        ("a/inner/p.md", ""),
        ("b/p.md", ""),
    ])?;
    let exclusions = Exclusions::new(Vec::new());
    let git = support::git();
    let mut listing = Listing::new(
        sandbox.root.clone(),
        PatternSource::Patterns(&exclusions),
        &git,
    );
    let tree = listing
        .walk(&RelativePath::root(), support::running())
        .result?;
    assert_eq!(
        name::refuse_enclosed_wiki(&sandbox.root, &tree).map_err(|error| error.to_string()),
        Err(format!(
            "Path encloses the wiki at: {}; run the command from that declared root.",
            sandbox.root.join("a/inner").display()
        ))
    );
    let tree = listing
        .walk(&RelativePath::new("b")?, support::running())
        .result?;
    assert_eq!(name::refuse_enclosed_wiki(&sandbox.root, &tree), Ok(()));
    Ok(())
}

/// Checks that the root's name is its folder's where its index is missing
/// or gives none, and that an index that is not UTF-8 fails with v1's line;
/// and that the root has no link target and is not linked by a stem.
#[test]
fn the_roots_name_falls_back_to_its_folder() -> TestResult {
    let root = RelativePath::root();
    let missing = Sandbox::new(&[])?;
    assert_eq!(name::path_to_name(&missing.root, &root)?, "w");
    let blank = Sandbox::new(&[("_index.md", "---\ndesc: x\n---\n")])?;
    assert_eq!(name::path_to_name(&blank.root, &root)?, "w");
    let bad = Sandbox::new(&[])?;
    fs::write(bad.root.join("_index.md"), b"---\nname: \xe9\n---\n")?;
    assert_eq!(
        name::path_to_name(&bad.root, &root).map_err(|error| error.to_string()),
        Err("_index.md: not valid UTF-8 at byte 10; re-save the file as UTF-8".to_owned())
    );
    assert_eq!(name::link_target(&root), None);
    assert!(!name::links_by_stem(&missing.root, &root));
    Ok(())
}

/// The names that are not UTF-8, which only a link can bring a typed name
/// to.
#[cfg(target_os = "linux")]
mod not_utf8 {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    use super::*;

    /// Checks that a scope a link leads to a folder whose name is not UTF-8
    /// is refused as the walk refuses such a name, naming the folder
    /// and the byte, and that a read a link leads to such a file resolves
    /// to it, as v1's does.
    #[test]
    fn a_name_a_link_leads_to_that_is_not_utf8() -> TestResult {
        let sandbox = Sandbox::new(&[])?;
        let folder = sandbox.root.join(OsStr::from_bytes(b"caf\xe9"));
        fs::create_dir(&folder)?;
        fs::write(folder.join("page.md"), "")?;
        unix::fs::symlink(OsStr::from_bytes(b"caf\xe9"), sandbox.root.join("cafe"))?;
        assert_eq!(
            sandbox.resolve_folder("cafe", support::running()).map_err(|error| error.to_string()),
            Err(
                "'caf\\udce9': name is not valid UTF-8 at byte 3; rename it in UTF-8, or have git ignore it"
                    .to_owned()
            )
        );
        assert_eq!(
            sandbox.resolve_path("cafe/page", support::running())?,
            "caf\u{fffd}/page.md"
        );
        Ok(())
    }

    /// Checks that a root whose index gives no name and whose folder's name
    /// is not UTF-8 has no name the engine can write, and is refused, naming
    /// the root and the byte, where v1 would write the name's surrogates.
    #[test]
    fn a_root_whose_folders_name_is_not_utf8_has_no_name() -> TestResult {
        let sandbox = Sandbox::new(&[])?;
        let root = sandbox.root.join(OsStr::from_bytes(b"wiki\xff"));
        fs::create_dir(&root)?;
        assert_eq!(
            name::path_to_name(&root, &RelativePath::root()).map_err(|error| error.to_string()),
            Err(format!(
                "'{}/wiki\\udcff': the name of the wiki's folder is not valid UTF-8 at byte 4; rename it in UTF-8",
                sandbox.root.display()
            ))
        );
        Ok(())
    }
}
