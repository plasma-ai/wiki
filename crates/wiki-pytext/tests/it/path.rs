//! Tests for paths: what the function differential cannot show.
//!
//! The differential holds `normpath`, `relpath`, `pathlib`'s parsing and
//! `realpath` to Python on drawn cases, the last on drawn trees, so these
//! tests pin the trees a draw reaches only now and then: a loop of links, a
//! link to a missing target, a missing name below a link, and a name typed
//! in another case than the file's, on a file system that folds case or
//! not. They also pin a relative path, which the differential never gives,
//! a `..` past the root, which no drawn tree climbs to, a link target that is
//! not UTF-8, which the probe's JSON cannot carry, one answer of each form
//! the text functions and `pathlib`'s changes give, so the crate's own tests
//! reach each of them, and what the Rust shape adds: a parsed path parses to
//! itself. Each answer of Python's is CPython 3.14.6's.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::fs::File;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::path::PathBuf;

use proptest::prelude::*;
use tempfile::TempDir;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::path::RealpathError;

use crate::support::TestResult;

/// One entry of a tree a test builds, in the order it is built.
enum Entry {
    /// A folder at the path.
    Dir(&'static str),
    /// An empty file at the path.
    File(&'static str),
    /// A link at the path, to the target.
    Link(&'static str, &'static str),
}

/// A tree, a path below it, and the path `realpath` resolves it to below
/// the resolved folder of the tree, as Python resolves it.
struct Resolved {
    tree: &'static [Entry],
    path: &'static str,
    expected: &'static str,
}

/// Trees whose links close a loop, lead to nothing, or lead to a folder a
/// missing name or a `..` follows.
const RESOLVED: &[Resolved] = &[
    Resolved {
        tree: &[Entry::Link("a", "b"), Entry::Link("b", "a")],
        path: "a/c",
        expected: "a/c",
    },
    Resolved {
        tree: &[Entry::Link("a", "b"), Entry::Link("b", "a")],
        path: "b/../x",
        expected: "x",
    },
    Resolved {
        tree: &[Entry::Link("a", "b"), Entry::Link("b", "a")],
        path: "a/..",
        expected: "",
    },
    Resolved {
        tree: &[Entry::Link("a", "a")],
        path: "a/b",
        expected: "a/b",
    },
    Resolved {
        tree: &[Entry::Link("a", "missing/x")],
        path: "a/y",
        expected: "missing/x/y",
    },
    Resolved {
        tree: &[Entry::Link("a", "missing/x")],
        path: "a/../z",
        expected: "missing/z",
    },
    Resolved {
        tree: &[Entry::Dir("d"), Entry::Link("l", "d")],
        path: "l/new/../more",
        expected: "d/more",
    },
    Resolved {
        tree: &[Entry::Dir("d"), Entry::Dir("d/e"), Entry::Link("l", "d/e")],
        path: "l/../e",
        expected: "d/e",
    },
    Resolved {
        tree: &[Entry::File("f")],
        path: "f/x/../../g",
        expected: "g",
    },
];

/// Checks that `realpath` resolves each tree of [`RESOLVED`] as Python
/// does: a loop is kept where it closes, a missing target and a missing
/// name are kept as typed, and a `..` takes out what the links before it
/// resolved to.
#[test]
fn links_that_loop_or_lead_to_nothing_resolve_as_python_resolves_them() -> TestResult {
    let mut wrong = Vec::new();
    for case in RESOLVED {
        let (folder, root) = built(case.tree)?;
        let resolved = path::realpath(&folder.path().join(case.path))?;
        let expected = if case.expected.is_empty() {
            root.clone()
        } else {
            root.join(case.expected)
        };
        if resolved != expected {
            wrong.push(format!("{}: {resolved:?}, not {expected:?}", case.path));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// Checks that a name typed in another case than the file's is kept as it
/// is typed, where `canonicalize` gives the file's own case, and that a
/// link so named is followed where the file system folds case and kept
/// where it does not.
#[test]
fn a_name_keeps_the_case_it_is_typed_in() -> TestResult {
    let (folder, root) = built(&[
        Entry::Dir("Dir"),
        Entry::File("Page.md"),
        Entry::Link("L", "Dir"),
    ])?;
    let folds = folder.path().join("PAGE.MD").exists();
    assert_eq!(
        path::realpath(&folder.path().join("page.md"))?,
        root.join("page.md")
    );
    let expected = if folds { "Dir/x" } else { "l/x" };
    assert_eq!(
        path::realpath(&folder.path().join("l/x"))?,
        root.join(expected)
    );
    Ok(())
}

/// Checks that a path that holds a NUL is refused with Python's message.
#[test]
fn a_path_that_holds_a_nul_is_refused() {
    let refused = path::realpath(Path::new("/missing/a\0b/.."));
    assert!(
        matches!(refused, Err(RealpathError::EmbeddedNull)),
        "{refused:?}"
    );
    assert_eq!(
        RealpathError::EmbeddedNull.to_string(),
        "lstat: embedded null character in path"
    );
}

/// Checks that a `..` that climbs past the root of the file system stays at
/// the root, as Python's does.
#[test]
fn a_climb_past_the_root_stays_at_the_root() -> TestResult {
    assert_eq!(path::realpath(Path::new("/.."))?, Path::new("/"));
    assert_eq!(path::realpath(Path::new("/../../"))?, Path::new("/"));
    Ok(())
}

/// Checks that a link whose target is not UTF-8 resolves to the target's
/// bytes, as Python's does.
#[test]
fn a_link_to_a_target_that_is_not_utf8_resolves_to_its_bytes() -> TestResult {
    let folder = tempfile::tempdir()?;
    symlink(OsStr::from_bytes(b"\xffdir/x"), folder.path().join("l"))?;
    let resolved = path::realpath(&folder.path().join("l/y"))?;
    assert!(
        resolved.as_os_str().as_bytes().ends_with(b"/\xffdir/x/y"),
        "{resolved:?}"
    );
    Ok(())
}

/// Checks that a relative path is read from the working folder.
#[test]
fn a_relative_path_is_read_from_the_working_folder() -> TestResult {
    let here = path::realpath(&env::current_dir()?)?;
    assert_eq!(
        path::realpath(Path::new("missing/./x"))?,
        here.join("missing/x")
    );
    assert_eq!(path::realpath(Path::new(""))?, here);
    Ok(())
}

/// Checks one answer of each form the text functions and `pathlib`'s
/// changes give: a path that comes to nothing, the parent of a path of no
/// name, a join onto the root and onto a relative path, a path relative to
/// itself and to a path it is not below, and each name `with_name` and
/// `with_suffix` refuse, with `None` where Python raises a `ValueError`.
#[test]
fn a_path_is_changed_as_pathlib_changes_it() {
    let parsed = PurePath::new;
    let text = |path: Option<PurePath>| path.map(|path| path.to_string());
    let answers = [
        ("normpath ''", Some(path::normpath("")), Some(".")),
        ("normpath 'a/..'", Some(path::normpath("a/..")), Some(".")),
        (
            "relpath '/a/b' '/a/b/'",
            Some(path::relpath("/a/b", "/a/b/")),
            Some("."),
        ),
        (
            "parent '/'",
            Some(parsed("/").parent().to_string()),
            Some("/"),
        ),
        (
            "parent ''",
            Some(parsed("").parent().to_string()),
            Some("."),
        ),
        (
            "parents 'a/b'",
            Some(
                parsed("a/b")
                    .parents()
                    .map(|parent| parent.to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            Some("a ."),
        ),
        (
            "'a' / 'b'",
            Some(parsed("a").joinpath("b").to_string()),
            Some("a/b"),
        ),
        (
            "'/' / 'b'",
            Some(parsed("/").joinpath("b").to_string()),
            Some("/b"),
        ),
        (
            "'a' / '/b'",
            Some(parsed("a").joinpath("/b").to_string()),
            Some("/b"),
        ),
        (
            "'/a/b' relative to '/a'",
            text(parsed("/a/b").relative_to(&parsed("/a"))),
            Some("b"),
        ),
        (
            "'/a/b' relative to '/a/b'",
            text(parsed("/a/b").relative_to(&parsed("/a/b"))),
            Some("."),
        ),
        (
            "'/a/b' relative to '/c'",
            text(parsed("/a/b").relative_to(&parsed("/c"))),
            None,
        ),
        (
            "'a' relative to '/a'",
            text(parsed("a").relative_to(&parsed("/a"))),
            None,
        ),
        (
            "'a' relative to 'a/b'",
            text(parsed("a").relative_to(&parsed("a/b"))),
            None,
        ),
        (
            "'a/b.md' with name 'c'",
            text(parsed("a/b.md").with_name("c")),
            Some("a/c"),
        ),
        (
            "'b' with name 'c'",
            text(parsed("b").with_name("c")),
            Some("c"),
        ),
        ("'a' with name ''", text(parsed("a").with_name("")), None),
        (
            "'a' with name 'b/c'",
            text(parsed("a").with_name("b/c")),
            None,
        ),
        ("'a' with name '.'", text(parsed("a").with_name(".")), None),
        ("'/' with name 'x'", text(parsed("/").with_name("x")), None),
        (
            "'a/b.md' with suffix ''",
            text(parsed("a/b.md").with_suffix("")),
            Some("a/b"),
        ),
        (
            "'a/b' with suffix '.md'",
            text(parsed("a/b").with_suffix(".md")),
            Some("a/b.md"),
        ),
        (
            "'a/b' with suffix 'md'",
            text(parsed("a/b").with_suffix("md")),
            None,
        ),
        (
            "'a/b' with suffix '.'",
            text(parsed("a/b").with_suffix(".")),
            Some("a/b."),
        ),
        (
            "'/' with suffix '.md'",
            text(parsed("/").with_suffix(".md")),
            None,
        ),
        (
            "'a/..md' with suffix ''",
            text(parsed("a/..md").with_suffix("")),
            Some("a/..md"),
        ),
    ];
    let wrong: Vec<String> = answers
        .iter()
        .filter(|(_, got, expected)| got.as_deref() != *expected)
        .map(|(label, got, expected)| format!("{label}: {got:?}, not {expected:?}"))
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Checks that `relpath` takes only absolute paths, which are all v1 gives
/// it: Python reads a relative one from the working folder.
#[test]
#[should_panic(expected = "relpath takes absolute paths")]
fn relpath_refuses_a_relative_path() {
    path::relpath("a/b", "/a");
}

proptest! {
    /// Checks that no text panics a parse, and that the text of a parsed
    /// path parses to the same path, as `pathlib` reads its own text.
    #[test]
    fn a_parsed_path_parses_to_itself(text in "[/.a\u{e9}]{0,12}") {
        let parsed = PurePath::new(&text);
        prop_assert_eq!(PurePath::new(parsed.as_str()), parsed);
    }
}

/// Builds `tree` in a new folder, and returns the folder with its resolved
/// path.
fn built(tree: &[Entry]) -> TestResult<(TempDir, PathBuf)> {
    let folder = tempfile::tempdir()?;
    for entry in tree {
        match entry {
            Entry::Dir(path) => fs::create_dir(folder.path().join(path))?,
            Entry::File(path) => drop(File::create(folder.path().join(path))?),
            Entry::Link(path, target) => symlink(target, folder.path().join(path))?,
        }
    }
    let root = path::realpath(folder.path())?;
    Ok((folder, root))
}
