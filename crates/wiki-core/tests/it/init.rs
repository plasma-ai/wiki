//! Tests for `init`: the files it writes into a new folder and into a tree
//! of pages, and a refusal that leaves the folder as it was.

use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;
use wiki_core::Run;
use wiki_core::init;
use wiki_core::init::InitOptions;
use wiki_pytext::json;
use wiki_pytext::json::Value;

use crate::support;
use crate::support::TestResult;

/// The instant the tests pin the clock at, 2026-01-01T00:00:00Z.
const PINNED: i64 = 1_767_225_600;

/// Checks that a run on a folder that does not exist yet makes it, with the
/// default naming block written as v1 writes it, the staged Obsidian config,
/// and the root index under the pinned stamp.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads what the run wrote"
)]
fn a_new_wiki_holds_its_settings_config_and_root_index() -> TestResult {
    let (_guard, top) = temp_root()?;
    let root = top.join("wiki");
    let Run { result, notices } = run(&root, "Notes", None);
    result?;
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(
        fs::read_to_string(root.join(".wiki/settings.json"))?,
        "{\n  \"naming\": {\n    \"validate\": [],\n    \"allow\": \"\",\n    \"deny\": \"\",\n    \
        \"pattern\": null,\n    \"min_length\": null,\n    \"max_length\": null,\n    \
        \"leading_digits\": true,\n    \"reserved\": []\n  }\n}\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("_index.md"))?,
        "---\nname: Notes\ndesc: ...\ntags: []\nsources: []\ncreated: 2026-01-01T00:00:00Z\n\
        updated: 2026-01-01T00:00:00Z\n---\n\n# Notes\n\n***\n"
    );
    assert!(root.join(".wiki/obsidian/community-plugins.json").is_file());
    Ok(())
}

/// Checks that a run on a folder of pages adopts each page and indexes each
/// folder, as the sweep of `update` would, and writes the seed it is given
/// in place of the default naming block, its keys in their order.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the pages of the tree it builds, and reads what the run wrote"
)]
fn a_folder_of_pages_is_swept_into_indexes() -> TestResult {
    let (_guard, root) = temp_root()?;
    fs::create_dir(root.join("notes"))?;
    fs::write(root.join("notes/page.md"), "Text.\n")?;
    let Value::Dict(seed) = json::loads(r#"{"titles": {"required": false}, "lint": {}}"#)? else {
        anyhow::bail!("the seed should be an object");
    };
    let Run { result, .. } = run(&root, "w", Some(seed));
    result?;
    assert_eq!(
        fs::read_to_string(root.join(".wiki/settings.json"))?,
        "{\n  \"titles\": {\n    \"required\": false\n  },\n  \"lint\": {}\n}\n"
    );
    assert!(fs::read_to_string(root.join("notes/page.md"))?.starts_with("---\nname: notes/page\n"));
    assert!(fs::read_to_string(root.join("notes/_index.md"))?.contains("[[notes/page|page]]: ..."));
    assert!(fs::read_to_string(root.join("_index.md"))?.contains("[[notes/_index|notes/]]: ..."));
    Ok(())
}

/// Checks that a name the naming policy refuses is refused in v1's words
/// before anything is written.
#[test]
fn a_refused_name_writes_nothing() -> TestResult {
    let (_guard, top) = temp_root()?;
    let root = top.join("wiki");
    let Value::Dict(seed) = json::loads(r#"{"naming": {"validate": ["identifier"]}}"#)? else {
        anyhow::bail!("the seed should be an object");
    };
    let Run { result, .. } = run(&root, "has space", Some(seed));
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err("Invalid wiki name 'has space': fails the 'identifier' rule".to_owned())
    );
    assert!(!root.exists());
    Ok(())
}

/// Checks that a run on a folder whose settings file and root index stand
/// keeps both as they are, the seed it is given unwritten, and that a
/// settings file the filesystem cannot reach is refused, never seeded over.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, and reads what the run wrote"
)]
fn a_settings_file_and_root_index_that_stand_are_kept() -> TestResult {
    let (_guard, root) = temp_root()?;
    fs::create_dir(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{\"lint\": {}}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: Kept\n---\n\n# Kept\n\n***\n",
    )?;
    let Run { result, notices } = run(&root, "Notes", Some(Vec::new()));
    result?;
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(
        fs::read_to_string(root.join(".wiki/settings.json"))?,
        "{\"lint\": {}}\n"
    );
    assert!(fs::read_to_string(root.join("_index.md"))?.starts_with("---\nname: Kept\n"));

    let (_guard, root) = temp_root()?;
    fs::write(root.join(".wiki"), "")?;
    let Run { result, .. } = run(&root, "Notes", None);
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err("Cannot read .wiki/settings.json (Not a directory).".to_owned())
    );
    Ok(())
}

/// Runs `init` on `root` with the name `name` and the settings `seed`,
/// offline and under the pinned clock.
fn run(
    root: &std::path::Path,
    name: &str,
    seed: Option<Vec<(String, Value)>>,
) -> Run<(), init::InitError> {
    init::init(
        &support::git(),
        root,
        InitOptions {
            name,
            seed,
            offline: Some(OsStr::new("true")),
            tzpath: Vec::new(),
            pinned: Some(PINNED),
        },
        support::running(),
    )
}

/// Makes a temporary folder and returns it, resolved.
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made"
)]
fn temp_root() -> TestResult<(TempDir, PathBuf)> {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().canonicalize()?;
    Ok((guard, root))
}
