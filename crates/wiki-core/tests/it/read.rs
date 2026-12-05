//! Tests for the `read` operation that the probe and v1's tests do not
//! hold: a run asked to stop ends it as the run's own interrupt.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::sync::atomic::AtomicBool;

use wiki_core::Context;
use wiki_core::git::Git;
use wiki_core::read;
use wiki_core::read::ReadEntryError;
use wiki_core::read::Slice;
use wiki_core::read::Unit;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::support::TestResult;

/// Checks that a run asked to stop ends a read that walks the tree for a
/// miss, and a read that slices a page, with the interrupt, not with the
/// miss or the text.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made, writes the files of its tree, and finds git on its own `PATH`"
)]
fn a_run_asked_to_stop_ends_the_read() -> TestResult {
    static STOPPED: AtomicBool = AtomicBool::new(true);
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().canonicalize()?;
    fs::write(root.join("page.md"), "text\n")?;
    let settings = Settings::new(root.clone(), Vec::new());
    let git = Git::new([(
        OsString::from("PATH"),
        env::var_os("PATH").unwrap_or_default(),
    )]);
    let mut listing = Listing::new(root, PatternSource::Settings(&settings), &git);
    let stopped = Context::new(&STOPPED);
    let slice = Slice {
        unit: Unit::Lines,
        start: Some(0),
        stop: None,
    };
    for (name, slice) in [("missing", None), ("page", Some(slice))] {
        let result = read::read(&mut listing, name, slice, stopped).result;
        assert!(
            matches!(result, Err(ReadEntryError::Interrupted(_))),
            "{name}: {result:?}"
        );
    }
    Ok(())
}
