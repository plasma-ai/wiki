//! Tests for the settings and index that a library caller asks `init` to seed.

use std::ffi::OsStr;
use std::fs;
use std::path::Path;

use test_case::test_case;
use wiki_core::Run;
use wiki_core::init;
use wiki_core::init::InitError;
use wiki_core::init::InitOptions;
use wiki_pytext::json;
use wiki_pytext::json::Value;

use crate::support;
use crate::support::TestResult;
use crate::support::files;

/// Checks that a fresh root spells out the naming defaults in editable JSON.
#[test]
fn a_fresh_root_lists_the_naming_defaults() -> TestResult {
    let top = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = top.path().canonicalize()?.join("wiki");
    let Run { result, notices } = initialize(&root, "Notes", None)?;
    result?;
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(
        fs::read_to_string(root.join(".wiki/settings.json"))?,
        r#"{
  "naming": {
    "validate": [],
    "allow": "",
    "deny": "",
    "pattern": null,
    "min_length": null,
    "max_length": null,
    "leading_digits": true,
    "reserved": []
  }
}
"#
    );
    Ok(())
}

/// Checks that a bad seed leaves a clean retry and the corrected seed governs adoption.
#[test]
fn a_corrected_seed_applies_to_the_first_sweep() -> TestResult {
    let top = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = top.path().canonicalize()?.join("wiki");
    let bad = r#"{"map":{"desc_limit":"wide"}}"#;
    let error = initialize(&root, "Notes", Some(bad))?.result.unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("map.desc_limit must be an int"),
        "{error}"
    );
    assert!(!root.try_exists()?);

    files(
        &root,
        &[
            ("raw/notes.md", "# Notes\n\nVisible."),
            ("drafts/.wiki/settings.json", "{}\n"),
            ("drafts/private.md", "<<<<<<< HEAD\n"),
        ],
    )?;
    let seed = r#"{"titles":{"required":false},"exclude":{"patterns":["drafts"]}}"#;
    initialize(&root, "Notes", Some(seed))?.result?;
    assert_eq!(
        fs::read_to_string(root.join(".wiki/settings.json"))?,
        r#"{
  "titles": {
    "required": false
  },
  "exclude": {
    "patterns": [
      "drafts"
    ]
  }
}
"#
    );
    assert_eq!(
        fs::read_to_string(root.join("drafts/private.md"))?,
        "<<<<<<< HEAD\n"
    );
    assert_eq!(fs::read(root.join("drafts/.wiki/settings.json"))?, b"{}\n");
    assert!(!root.join("drafts/_index.md").exists());
    assert!(
        fs::read_to_string(root.join("raw/notes.md"))?
            .starts_with("---\nname: raw/notes\ntitle: Notes\n")
    );
    assert!(fs::read_to_string(root.join("raw/_index.md"))?.contains("[[raw/notes|notes]]: ..."));
    assert!(
        fs::read_to_string(root.join("_index.md"))?.ends_with("[[raw/_index|raw/]]: ...\n\n***\n")
    );
    Ok(())
}

/// Checks that the settings on disk govern the sweep even when both seeds differ.
#[test]
fn existing_settings_and_root_prose_survive_the_sweep() -> TestResult {
    let top = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = top.path().canonicalize()?;
    let index = root.join("_index.md");
    let marker = root.join(".wiki/settings.json");
    let settings = "{\"exclude\": {\"patterns\": [\"secret.md\"]}}\n";
    files(
        &root,
        &[
            (".wiki/settings.json", settings),
            (
                "_index.md",
                "---\nname: Kept\n---\n\n# Kept\n\n***\n\nKeep this.\n",
            ),
            ("secret.md", "Private."),
            ("public.md", "Public."),
        ],
    )?;

    let Run { result, notices } = initialize(&root, "Replacement", Some("{}"))?;
    result?;
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(fs::read_to_string(marker)?, settings);
    assert_eq!(fs::read_to_string(root.join("secret.md"))?, "Private.");
    assert_eq!(
        fs::read_to_string(index)?,
        "---\nname: Kept\ndesc: ...\ncreated: 2026-01-01T00:00:00Z\nupdated: 2026-01-01T00:00:00Z\n\
         ---\n\n# Kept\n\n[[public|public]]: ...\n\n***\n\nKeep this.\n"
    );
    Ok(())
}

/// Checks that an inaccessible or old settings path never counts as an empty root.
#[test_case(".wiki", "Cannot read .wiki/settings.json (Not a directory)" ; "a blocked settings path")]
#[test_case("_config/settings.json", "Legacy wiki layout" ; "a legacy wiki")]
fn an_unusable_marker_stops_the_sweep(path: &str, cause: &str) -> TestResult {
    let top = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = top.path().canonicalize()?;
    files(&root, &[(path, "{}\n"), ("notes.md", "Unadopted.")])?;
    let error = initialize(&root, "Notes", None)?
        .result
        .expect_err("initialization should be refused");
    assert!(error.to_string().starts_with(cause), "{error}");
    assert_eq!(fs::read_to_string(root.join(path))?, "{}\n");
    assert_eq!(fs::read_to_string(root.join("notes.md"))?, "Unadopted.");
    assert_eq!(fs::read_dir(&root)?.count(), 2);
    assert!(!root.join("_config/_index.md").exists());
    Ok(())
}

/// Initializes `root` offline at the start of 2026.
fn initialize(root: &Path, name: &str, seed: Option<&str>) -> TestResult<Run<(), InitError>> {
    let seed = match seed.map(json::loads).transpose()? {
        Some(Value::Dict(members)) => Some(members),
        None => None,
        Some(_) => anyhow::bail!("the settings fixture must be an object"),
    };
    let options = InitOptions {
        name,
        seed,
        offline: Some(OsStr::new("true")),
        tzpath: Vec::new(),
        pinned: Some(1_767_225_600),
    };
    Ok(init::init(
        &support::git(),
        root,
        options,
        support::running(),
    ))
}
