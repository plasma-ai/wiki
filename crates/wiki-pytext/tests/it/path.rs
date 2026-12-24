//! Tests for POSIX names, link resolution and safe diagnostics.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::symlink;
use std::path::Path;

use proptest::prelude::*;
use test_case::test_case;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::path::RealpathError;

use crate::support::TestResult;

/// Checks that resolution follows links before applying `..` and keeps unreadable components.
#[test]
fn realpath_resolves_the_existing_prefix_and_keeps_the_tail() -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path().canonicalize()?;
    fs::create_dir_all(root.join("notes/drafts"))?;
    fs::write(root.join("notes/page.md"), "")?;
    symlink("notes/drafts", root.join("latest"))?;
    symlink(root.join("latest"), root.join("absolute"))?;
    symlink("../missing/leaf", root.join("notes/broken"))?;
    symlink("second", root.join("first"))?;
    symlink("first", root.join("second"))?;
    symlink("self", root.join("self"))?;

    for (input, expected) in [
        ("", ""),
        ("latest/../page.md", "notes/page.md"),
        ("latest/new/../more", "notes/drafts/more"),
        ("latest/../../latest/x", "notes/drafts/x"),
        ("absolute/./x", "notes/drafts/x"),
        ("notes/broken/y", "missing/leaf/y"),
        ("notes/broken/../z", "missing/z"),
        ("notes/page.md/x/../../next", "notes/next"),
        ("first/tail", "first/tail"),
        ("second/../x", "x"),
        ("self/child", "self/child"),
    ] {
        assert_eq!(
            path::realpath(Path::new(input), &root)?,
            root.join(expected),
            "{input}"
        );
    }
    assert_eq!(path::realpath(Path::new("/../../"), &root)?, Path::new("/"));
    assert!(matches!(
        path::realpath(Path::new("missing/a\0b/.."), &root),
        Err(RealpathError::EmbeddedNull)
    ));
    Ok(())
}

/// Checks that ordinary names keep their spelling while link lookup uses the volume's case rules.
#[test]
fn realpath_preserves_typed_case() -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path().canonicalize()?;
    fs::create_dir(root.join("Notes"))?;
    symlink("Notes", root.join("Latest"))?;
    let target = if root.join("notes").exists() {
        "Notes/x"
    } else {
        "latest/x"
    };
    assert_eq!(
        path::realpath(&root.join("notes"), Path::new("/"))?,
        root.join("notes")
    );
    assert_eq!(
        path::realpath(Path::new("latest/x"), &root)?,
        root.join(target)
    );
    Ok(())
}

/// Checks that raw link targets survive resolution and diagnostic quoting byte for byte.
#[test]
fn links_can_name_non_utf8_targets() -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path().canonicalize()?;
    let target = OsStr::from_bytes(b"it's-\xc3\xa9-\xe2\x82x");
    symlink(target, root.join("link"))?;
    let resolved = path::realpath(Path::new("link/tail"), &root)?;
    assert_eq!(resolved, root.join(target).join("tail"));
    let name = resolved.strip_prefix(&root)?;
    assert_eq!(path::py_display(name), r"it's-é-\udce2\udc82x/tail");
    assert_eq!(path::diagnostic(name), r#""it's-é-\udce2\udc82x/tail""#);
    Ok(())
}

/// Checks that diagnostics quote unsafe names as a whole, preserving literal escapes.
#[test_case("José's notes".as_bytes(), "José's notes"; "ordinary name")]
#[test_case(br"dir/a\nb", r"dir/a\nb"; "literal escape")]
#[test_case(b"dir/a\nb", r"'dir/a\nb'"; "line break")]
#[test_case(b"a\0\r\x1b\x7f\xc2\x9b", r"'a\x00\r\x1b\x7f\x9b'"; "terminal controls")]
#[test_case("a\u{2028}b\u{2029}c".as_bytes(), r"'a\u2028b\u2029c'"; "separators")]
#[test_case("a\u{61c}\u{200e}\u{200f}".as_bytes(), r"'a\u061c\u200e\u200f'"; "directional marks")]
#[test_case("a\u{202a}\u{202e}\u{2066}\u{2069}".as_bytes(), r"'a\u202a\u202e\u2066\u2069'"; "bidirectional overrides and isolates")]
#[test_case("a\u{200d}b".as_bytes(), "a\u{200d}b"; "joiner")]
#[test_case(b"a\xff\n", r"'a\udcff\n'"; "invalid byte and newline")]
#[test_case(b"x\xe2\x82", r"'x\udce2\udc82'"; "truncated sequence")]
#[test_case(b"\xed\xa0\x80", r"'\udced\udca0\udc80'"; "encoded surrogate")]
fn diagnostics_quote_unsafe_names(name: &[u8], expected: &str) {
    assert_eq!(path::diagnostic(OsStr::from_bytes(name)), expected);
}

/// Checks that lexical paths keep their anchor and `..` without consulting the disk.
#[test_case("", ".", "."; "current directory")]
#[test_case("/", "/", "/"; "root")]
#[test_case("//a//./b/", "//a/b", "//a"; "double slash")]
#[test_case("///a/", "/a", "/"; "three slashes")]
#[test_case("./a/../b", "a/../b", "a/.."; "parent component")]
fn lexical_paths_preserve_posix_anchors(input: &str, normalized: &str, parent: &str) {
    let path = PurePath::new(input);
    assert_eq!(path.as_str(), normalized);
    assert_eq!(path.parent().as_str(), parent);
}

/// Checks that joining and taking a relative path respect complete components and anchors.
#[test]
fn relative_paths_are_below_their_base() {
    let base = PurePath::new("/notes");
    let page = base.joinpath("drafts//./é.md");
    assert_eq!(page.as_str(), "/notes/drafts/é.md");
    assert_eq!(page.relative_to(&base), Some(PurePath::new("drafts/é.md")));
    assert_eq!(base.relative_to(&base), Some(PurePath::new(".")));
    assert_eq!(base.relative_to(&page), None);
    for other in ["/note", "//notes", "notes"] {
        assert_eq!(page.relative_to(&PurePath::new(other)), None, "{other}");
    }
    assert_eq!(base.joinpath("/other").as_str(), "/other");
    let parents: Vec<_> = page.parents().map(|path| path.to_string()).collect();
    assert_eq!(parents, ["/notes/drafts", "/notes", "/"]);
}

/// Checks that leading dots belong to the stem and a final dot is a suffix.
#[test_case("..md", "..md", ""; "leading dots only")]
#[test_case(".draft.é.md", ".draft.é", ".md"; "hidden file")]
#[test_case("page.", "page", "."; "final dot")]
#[test_case("page", "page", ""; "no suffix")]
fn suffixes_start_after_the_first_non_dot(name: &str, stem: &str, suffix: &str) {
    let page = PurePath::new("notes.v2").joinpath(name);
    assert_eq!((page.stem(), page.suffix()), (stem, suffix));
    assert_eq!(
        page.with_suffix(""),
        Some(PurePath::new(&format!("notes.v2/{stem}")))
    );
    assert_eq!(
        page.with_suffix("."),
        Some(PurePath::new(&format!("notes.v2/{stem}.")))
    );
}

/// Checks that a change of name or suffix cannot insert a path component.
#[test]
fn renames_require_a_name_and_a_valid_suffix() {
    let page = PurePath::new("notes/a.md");
    assert_eq!(page.with_name("b"), Some(PurePath::new("notes/b")));
    for name in ["", ".", "a/b"] {
        assert_eq!(page.with_name(name), None, "{name}");
    }
    for suffix in ["md", ".a/b"] {
        assert_eq!(page.with_suffix(suffix), None, "{suffix}");
    }
    let root = PurePath::new("/");
    assert_eq!(root.with_name("x"), None);
    assert_eq!(root.with_suffix(".md"), None);
}

proptest! {
    /// Checks that borrowed slices of normalized relative names agree with parsed paths.
    #[test]
    fn relative_name_slices_keep_multibyte_characters(input in "[/. aé中😀]{0,24}") {
        let path = PurePath::new(&input);
        let normalized = path.as_str();
        prop_assert_eq!(&PurePath::new(normalized), &path);
        if !path.is_absolute() && !path.name().is_empty() {
            prop_assert_eq!(PurePath::name_of(normalized), path.name());
            prop_assert_eq!(PurePath::stem_of(normalized), path.stem());
            prop_assert_eq!(PurePath::suffix_of(normalized), path.suffix());
            prop_assert_eq!(PurePath::parent_of(normalized), path.parent().to_string());
        }
    }
}
