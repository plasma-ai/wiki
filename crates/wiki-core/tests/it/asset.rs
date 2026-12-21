//! Tests for the files shipped with an offline install.

use std::fs;
use std::path::Path;

use wiki_core::asset;

use crate::support::TestResult;

/// Checks that both bundled trees include every source file, with its original bytes.
#[test]
fn the_offline_bundle_matches_the_checkout() -> TestResult {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wiki/_assets");
    for (name, bundle) in [("obsidian", &asset::OBSIDIAN), ("plugins", &asset::PLUGINS)] {
        let root = assets.join(name);
        let mut pending = vec![bundle];
        assert!(!bundle.entries().is_empty(), "{name}");
        while let Some(dir) = pending.pop() {
            let path = root.join(dir.path());
            assert_eq!(
                fs::read_dir(&path)?.count(),
                dir.entries().len(),
                "{path:?}"
            );
            for file in dir.files() {
                let path = root.join(file.path());
                assert!(
                    fs::read(&path)? == file.contents(),
                    "contents differ at {path:?}"
                );
            }
            pending.extend(dir.dirs());
        }
    }
    Ok(())
}
