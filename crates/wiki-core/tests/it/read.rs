//! Reading pages from disk and from the changes a plan has staged.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::sync::atomic::AtomicBool;

use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::read;
use wiki_core::read::ReadEntryError;
use wiki_core::read::ReadError;
use wiki_core::read::Slice;
use wiki_core::read::Unit;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support;
use crate::support::TestResult;

/// Checks that staged text wins for both new and edited pages.
#[test]
fn a_plan_sees_its_staged_pages_and_the_rest_of_the_tree() -> TestResult {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path();
    let edited = RelativePath::new("edited.md")?;
    let new = RelativePath::new("new.md")?;
    let other = RelativePath::new("other.md")?;
    let staged = HashMap::from([
        (edited.clone(), "planned".to_owned()),
        (new.clone(), "new".to_owned()),
    ]);
    support::files(
        root,
        &[("edited.md", "edited"), ("other.md", "one\r\ntwo\rthree\n")],
    )?;

    for (path, expected) in [
        (&edited, "planned"),
        (&new, "new"),
        (&other, "one\ntwo\nthree\n"),
    ] {
        let current = read::current_text(root, path, Some(&staged))?;
        assert_eq!(current.as_deref(), Some(expected), "{path}");
    }
    assert!(!read::has_crlf(root, &edited)?);
    assert!(read::has_crlf(root, &other)?);
    assert_eq!(read::current_text(root, &new, None)?, None);
    assert!(!read::has_crlf(root, &new)?);
    assert!(matches!(
        read::read_text(root, &new),
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound
    ));
    Ok(())
}

/// Checks that decode errors count bytes on disk and a raw scan needs no decoding.
#[test]
fn a_bad_sequence_is_reported_at_its_disk_offset() -> TestResult {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path();
    let path = RelativePath::new("price.md")?;
    fs::write(root.join("price.md"), b"\xe2\x82\xac\r\n\xff")?;
    let error = read::read_text(root, &path).expect_err("the last byte is invalid");
    assert_eq!(
        error.to_string(),
        "price.md: not valid UTF-8 at byte 5; re-save the file as UTF-8"
    );
    assert!(read::has_crlf(root, &path)?);
    Ok(())
}

/// Checks that a read refuses a directory and a FIFO without waiting for a writer.
#[test]
fn only_regular_files_can_supply_page_text_or_line_endings() -> TestResult {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path();
    fs::create_dir(root.join("folder"))?;
    support::fifo(&root.join("pipe.md"))?;
    for name in ["", "folder", "pipe.md"] {
        let path = RelativePath::new(name)?;
        for result in [
            read::read_text(root, &path).map(drop),
            read::has_crlf(root, &path).map(drop),
            read::current_text(root, &path, None).map(drop),
        ] {
            let error = result.expect_err("only regular files are readable");
            assert_eq!(
                error.to_string(),
                format!("Cannot read {name} (not a regular file).")
            );
        }
    }
    Ok(())
}

/// Checks that neither page text nor line endings can come through a link added after resolution.
#[test_case("wiki/notes/sub/page.md"; "page")]
#[test_case("wiki/notes"; "ancestor")]
#[test_case("wiki"; "root")]
fn a_link_cannot_redirect_a_resolved_page(replaced: &str) -> TestResult {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().join("wiki");
    let path = RelativePath::new("notes/sub/page.md")?;
    support::files(&root, &[(path.as_str(), "body\r\n")])?;
    let outside = guard.path().join("outside");
    let replaced = guard.path().join(replaced);
    fs::rename(&replaced, &outside)?;
    symlink(outside, replaced)?;
    for result in [
        read::read_text(&root, &path).map(drop),
        read::has_crlf(&root, &path).map(drop),
        read::current_text(&root, &path, None).map(drop),
    ] {
        assert!(matches!(
            result,
            Err(ReadError::Os { path: failed, error })
                if failed == root.join(path.as_str()) && error.raw_os_error() == Some(libc::ELOOP)
        ));
    }
    Ok(())
}

/// Checks that cancellation takes precedence over returning a slice or suggesting a missing entry.
#[test]
fn cancellation_stops_both_slicing_and_suggestions() -> TestResult {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().canonicalize()?;
    support::files(&root, &[("notes/page.md", "one\ntwo\n")])?;
    let settings = Settings::new(root.clone(), Vec::new());
    let git = support::git();
    let mut listing = Listing::new(root, PatternSource::Settings(&settings), &git);
    let stop = AtomicBool::new(true);
    let first = Slice {
        unit: Unit::Lines,
        start: None,
        stop: Some(1),
    };
    for (name, slice) in [("page", None), ("notes/page", Some(first))] {
        let run = read::read(&mut listing, name, slice, Context::new(&stop));
        assert!(
            matches!(run.result, Err(ReadEntryError::Interrupted(_))),
            "{name}: {:?}",
            run.result
        );
    }
    Ok(())
}
