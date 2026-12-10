//! Tests for `init`: the files it writes into a new folder and into a tree
//! of pages, and a refusal that leaves the folder as it was.

use std::ffi::OsStr;
use std::fs;
use std::os::unix;
use std::path::PathBuf;

use tempfile::TempDir;
use test_case::test_case;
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

/// Checks that a root index that is a link reaching no file is refused,
/// naming it, before anything is written, not replaced by a fresh index.
#[test]
fn a_root_index_that_is_a_broken_link_is_refused_before_anything_is_written() -> TestResult {
    let (_guard, root) = temp_root()?;
    unix::fs::symlink("gone.md", root.join("_index.md"))?;
    let Run { result, .. } = run(&root, "Notes", None);
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err("Cannot read _index.md (a broken link).".to_owned())
    );
    assert!(fs::symlink_metadata(root.join("_index.md"))?.is_symlink());
    assert!(!root.join(".wiki").exists());
    Ok(())
}

/// Checks that a seed the settings check refuses is refused in v1's words,
/// naming the settings file, before anything is written, so a run with a
/// sound seed then makes the wiki the refused seed would have stranded.
#[test_case(r#"{"naming": {"validate": ["bogus"]}}"#, "Unknown naming predicate 'bogus' (must be one of ascii, alpha, alphanum, identifier)"; "a naming predicate")]
#[test_case(r#"{"timestamp": {"timezone": "Mars/Olympus"}}"#, "Unknown timestamp.timezone 'Mars/Olympus'"; "a time zone")]
#[test_case(r#"{"timestamp": {"format": "%d %b %Y"}}"#, r#"Unsupported timestamp.format directive '%b' (must be one of %Y, %m, %d, %H, %M, %S, %z, %:z, %%), got "%d %b %Y""#; "a stamp directive")]
#[test_case(r#"{"timestamp": {"format": "%Y %Y"}}"#, r#"timestamp.format must read back the stamp it writes ('2023 2023' does not), got "%Y %Y""#; "a stamp that does not read back")]
#[test_case(r#"{"titles": {"required": "yes"}}"#, r#"titles.required must be a boolean, got "yes""#; "a titles setting")]
#[test_case(r#"{"map": {"desc_limit": "wide"}}"#, r#"map.desc_limit must be an int >= -1 or null, got "wide""#; "a map setting")]
#[test_case(r#"{"exclude": {"patterns": ["!vendor"]}}"#, "Invalid exclude.patterns pattern '!vendor': negation ('!') is not supported"; "an exclude pattern")]
#[test_case(r#"{"links": {"external": ["src"]}}"#, "Invalid links.external folder 'src': inside the wiki root (in-wiki links need no allowlist)"; "a link folder")]
#[test_case(r#"{"lint": {"strict": "yes"}}"#, r#"lint.strict must be a boolean, got "yes""#; "a lint setting")]
#[test_case(r#"{"lint": ["strict"]}"#, "The lint block must be a JSON object"; "a lint block")]
fn a_seed_the_settings_check_refuses_writes_nothing(seed: &str, refusal: &str) -> TestResult {
    let (_guard, top) = temp_root()?;
    let root = top.join("wiki");
    let Value::Dict(seed) = json::loads(seed)? else {
        anyhow::bail!("the seed should be an object");
    };
    let Run { result, .. } = run(&root, "Notes", Some(seed));
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(format!("{refusal} in .wiki/settings.json."))
    );
    assert!(!root.exists());
    let Value::Dict(seed) = json::loads(r#"{"naming": {"validate": ["ascii"]}}"#)? else {
        anyhow::bail!("the seed should be an object");
    };
    let Run { result, .. } = run(&root, "Notes", Some(seed));
    result?;
    assert!(root.join("_index.md").is_file());
    Ok(())
}

/// Checks that a wiki of the legacy layout is refused with v1's steps to
/// move it before anything is written: no settings file seeded over the
/// legacy one, no root index, and no index of the legacy folder.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn a_wiki_of_the_legacy_layout_is_refused_before_anything_is_written() -> TestResult {
    let (_guard, root) = temp_root()?;
    fs::create_dir(root.join("_config"))?;
    fs::write(root.join("_config/settings.json"), "{}\n")?;
    fs::write(root.join("notes.md"), "# notes\n\nLegacy content.\n")?;
    let Run { result, .. } = run(&root, "root", None);
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(
            "Legacy wiki layout. Please perform the following migration:\n  \
            (1) move `_config/` -> `.wiki/` (delete `.wiki/` first if present)\n  \
            (2) run `wiki config`\n  (3) run `wiki update`"
                .to_owned()
        )
    );
    assert!(!root.join(".wiki").exists());
    assert!(!root.join("_index.md").exists());
    assert!(!root.join("_config/_index.md").exists());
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
