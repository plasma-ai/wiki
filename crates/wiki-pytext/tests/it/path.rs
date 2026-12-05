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

use std::ffi::OsStr;
use std::fs;
use std::fs::File;
use std::os::unix;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use proptest::prelude::*;
use tempfile::TempDir;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::path::RealpathError;

use crate::support;
use crate::support::TestResult;

/// The working folder a test gives `realpath` with an absolute path, which
/// it does not read.
const UNREAD: &str = "/unread";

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
        let resolved = path::realpath(&folder.path().join(case.path), Path::new(UNREAD))?;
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
        path::realpath(&folder.path().join("page.md"), Path::new(UNREAD))?,
        root.join("page.md")
    );
    let expected = if folds { "Dir/x" } else { "l/x" };
    assert_eq!(
        path::realpath(&folder.path().join("l/x"), Path::new(UNREAD))?,
        root.join(expected)
    );
    Ok(())
}

/// Checks that a path that holds a NUL is refused with Python's message.
#[test]
fn a_path_that_holds_a_nul_is_refused() {
    let refused = path::realpath(Path::new("/missing/a\0b/.."), Path::new(UNREAD));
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
    assert_eq!(
        path::realpath(Path::new("/.."), Path::new(UNREAD))?,
        Path::new("/")
    );
    assert_eq!(
        path::realpath(Path::new("/../../"), Path::new(UNREAD))?,
        Path::new("/")
    );
    Ok(())
}

/// Checks that a link whose target is not UTF-8 resolves to the target's
/// bytes, as Python's does.
#[test]
fn a_link_to_a_target_that_is_not_utf8_resolves_to_its_bytes() -> TestResult {
    let folder = tempfile::tempdir()?;
    unix::fs::symlink(OsStr::from_bytes(b"\xffdir/x"), folder.path().join("l"))?;
    let resolved = path::realpath(&folder.path().join("l/y"), Path::new(UNREAD))?;
    assert!(
        resolved.as_os_str().as_bytes().ends_with(b"/\xffdir/x/y"),
        "{resolved:?}"
    );
    Ok(())
}

/// Checks that a path is written as Python writes its `str` on stderr and
/// in a `repr`: each byte that does not decode is the surrogate
/// `os.fsdecode` reads it as, a cut sequence and an encoded surrogate
/// among them.
#[test]
fn a_path_that_is_not_utf8_is_written_as_python_writes_it() {
    for (bytes, printed, repr) in [
        (&b"/a/b\xc3\xa9"[..], "/a/b\u{e9}", "'/a/b\u{e9}'"),
        (
            b"/a/\xffb\xc3\xa9",
            "/a/\\udcffb\u{e9}",
            "'/a/\\udcffb\u{e9}'",
        ),
        (b"x\xe2\x82y", r"x\udce2\udc82y", r"'x\udce2\udc82y'"),
        (b"it's\x80", r"it's\udc80", r#""it's\udc80""#),
        (
            b"\xed\xa0\x80",
            r"\udced\udca0\udc80",
            r"'\udced\udca0\udc80'",
        ),
    ] {
        let path = Path::new(OsStr::from_bytes(bytes));
        assert_eq!(
            (path::py_display(path), path::py_repr(path)),
            (printed.to_owned(), repr.to_owned()),
            "{bytes:?}"
        );
    }
}

/// Checks that a relative path is read from the working folder it is given,
/// links and all.
#[test]
fn a_relative_path_is_read_from_the_working_folder() -> TestResult {
    let (_folder, here) = built(&[Entry::Dir("d"), Entry::Link("l", "d")])?;
    assert_eq!(
        path::realpath(Path::new("missing/./x"), &here)?,
        here.join("missing/x")
    );
    assert_eq!(path::realpath(Path::new("l/x"), &here)?, here.join("d/x"));
    assert_eq!(path::realpath(Path::new(""), &here)?, here);
    Ok(())
}

/// A change of a path, with the port's answer and Python's: `None` where
/// Python raises a `ValueError`.
struct Changed {
    label: &'static str,
    answer: Option<String>,
    expected: Option<&'static str>,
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
        Changed {
            label: "normpath ''",
            answer: Some(path::normpath("")),
            expected: Some("."),
        },
        Changed {
            label: "normpath 'a/..'",
            answer: Some(path::normpath("a/..")),
            expected: Some("."),
        },
        Changed {
            label: "relpath '/a/b' '/a/b/'",
            answer: Some(path::relpath("/a/b", "/a/b/")),
            expected: Some("."),
        },
        Changed {
            label: "parent '/'",
            answer: Some(parsed("/").parent().to_string()),
            expected: Some("/"),
        },
        Changed {
            label: "parent ''",
            answer: Some(parsed("").parent().to_string()),
            expected: Some("."),
        },
        Changed {
            label: "parents 'a/b'",
            answer: Some(
                parsed("a/b")
                    .parents()
                    .map(|parent| parent.to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            expected: Some("a ."),
        },
        Changed {
            label: "'a' / 'b'",
            answer: Some(parsed("a").joinpath("b").to_string()),
            expected: Some("a/b"),
        },
        Changed {
            label: "'/' / 'b'",
            answer: Some(parsed("/").joinpath("b").to_string()),
            expected: Some("/b"),
        },
        Changed {
            label: "'a' / '/b'",
            answer: Some(parsed("a").joinpath("/b").to_string()),
            expected: Some("/b"),
        },
        Changed {
            label: "'/a/b' relative to '/a'",
            answer: text(parsed("/a/b").relative_to(&parsed("/a"))),
            expected: Some("b"),
        },
        Changed {
            label: "'/a/b' relative to '/a/b'",
            answer: text(parsed("/a/b").relative_to(&parsed("/a/b"))),
            expected: Some("."),
        },
        Changed {
            label: "'/a/b' relative to '/c'",
            answer: text(parsed("/a/b").relative_to(&parsed("/c"))),
            expected: None,
        },
        Changed {
            label: "'a' relative to '/a'",
            answer: text(parsed("a").relative_to(&parsed("/a"))),
            expected: None,
        },
        Changed {
            label: "'a' relative to 'a/b'",
            answer: text(parsed("a").relative_to(&parsed("a/b"))),
            expected: None,
        },
        Changed {
            label: "'a/b.md' with name 'c'",
            answer: text(parsed("a/b.md").with_name("c")),
            expected: Some("a/c"),
        },
        Changed {
            label: "'b' with name 'c'",
            answer: text(parsed("b").with_name("c")),
            expected: Some("c"),
        },
        Changed {
            label: "'a' with name ''",
            answer: text(parsed("a").with_name("")),
            expected: None,
        },
        Changed {
            label: "'a' with name 'b/c'",
            answer: text(parsed("a").with_name("b/c")),
            expected: None,
        },
        Changed {
            label: "'a' with name '.'",
            answer: text(parsed("a").with_name(".")),
            expected: None,
        },
        Changed {
            label: "'/' with name 'x'",
            answer: text(parsed("/").with_name("x")),
            expected: None,
        },
        Changed {
            label: "'a/b.md' with suffix ''",
            answer: text(parsed("a/b.md").with_suffix("")),
            expected: Some("a/b"),
        },
        Changed {
            label: "'a/b' with suffix '.md'",
            answer: text(parsed("a/b").with_suffix(".md")),
            expected: Some("a/b.md"),
        },
        Changed {
            label: "'a/b' with suffix 'md'",
            answer: text(parsed("a/b").with_suffix("md")),
            expected: None,
        },
        Changed {
            label: "'a/b' with suffix '.'",
            answer: text(parsed("a/b").with_suffix(".")),
            expected: Some("a/b."),
        },
        Changed {
            label: "'/' with suffix '.md'",
            answer: text(parsed("/").with_suffix(".md")),
            expected: None,
        },
        Changed {
            label: "'a/..md' with suffix ''",
            answer: text(parsed("a/..md").with_suffix("")),
            expected: Some("a/..md"),
        },
    ];
    let wrong: Vec<String> = answers
        .iter()
        .filter(|changed| changed.answer.as_deref() != changed.expected)
        .map(|changed| {
            format!(
                "{}: {:?}, not {:?}",
                changed.label, changed.answer, changed.expected
            )
        })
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

    /// Checks that no text panics a function that splits a path at its
    /// separators and dots, with characters of two to four bytes beside
    /// them.
    #[test]
    fn no_text_panics_a_path_function(
        text in "[/. a\u{e9}\u{4e2d}\u{1f600}]{0,12}",
        other in "[/. a\u{e9}\u{4e2d}\u{1f600}]{0,12}",
    ) {
        support::ran(path::normpath(&text));
        support::ran(path::relpath(&format!("/{text}"), &format!("/{other}")));
        let parsed = PurePath::new(&text);
        support::ran((parsed.name(), parsed.stem(), parsed.suffix()));
        support::ran((parsed.parent(), parsed.parents().count(), parsed.parts().count()));
        support::ran((parsed.joinpath(&other), parsed.relative_to(&PurePath::new(&other))));
        support::ran((parsed.with_name(&other), parsed.with_suffix(&other)));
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
            Entry::Link(path, target) => unix::fs::symlink(target, folder.path().join(path))?,
        }
    }
    let root = path::realpath(folder.path(), Path::new(UNREAD))?;
    Ok((folder, root))
}
