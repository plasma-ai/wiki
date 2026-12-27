//! Tests for the settings and index that a library caller asks `init` to seed.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;

use test_case::test_case;
use wiki_core::Run;
use wiki_core::git::Git;
use wiki_core::init;
use wiki_core::init::InitError;
use wiki_core::init::InitOptions;
use wiki_pytext::json;
use wiki_pytext::json::Value;

use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;
use crate::support::files;

/// Checks that a fresh root spells out the naming defaults in editable JSON.
#[test]
fn a_fresh_root_lists_the_naming_defaults() -> TestResult {
    let top = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = top.path().canonicalize()?.join("wiki");
    let Run { result, notices } = initialize(&support::git(), &root, None)?;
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
    let git = support::git();
    let bad = r#"{"map":{"desc_limit":"wide"}}"#;
    let error = initialize(&git, &root, Some(bad))?
        .result
        .expect_err("bad seed");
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
    initialize(&git, &root, Some(seed))?.result?;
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

/// Checks that a competing save during the first sweep stops init
/// before the other seed, the vault or any adopted page is written.
#[test_case(r#"echo '# Mine' > "$root/_index.md""#, "_index.md" ; "root index")]
#[test_case(r#"ln -s gone.json "$root/.wiki/settings.json""#, ".wiki/settings.json" ; "settings link")]
fn a_competing_writer_keeps_the_name(edit: &str, name: &str) -> TestResult {
    let wiki = Wiki::new(&[("draft.md", "Draft.")])?;
    let root = &wiki.root;
    fs::create_dir(root.join(".wiki"))?;
    let git = support::intercept_git(wiki.dir.path(), root, "check-ignore", edit)?;
    let initialized = git
        .run(root, &["init", "-q"], None, support::running())?
        .expect("git is required");
    anyhow::ensure!(initialized.status.success(), "git init failed");
    let error = initialize(&git, root, None)?
        .result
        .expect_err("a competing save");
    assert!(
        matches!(error, InitError::MadeDuringRun { name: made } if made == name),
        "{error}"
    );
    if name == "_index.md" {
        assert_eq!(fs::read(root.join(name))?, b"# Mine\n");
        assert!(!root.join(".wiki/settings.json").exists());
    } else {
        assert_eq!(fs::read_link(root.join(name))?, Path::new("gone.json"));
        assert!(!root.join(".wiki/gone.json").exists());
        assert!(!root.join("_index.md").exists());
    }
    assert!(!root.join(".wiki/obsidian").exists());
    assert_eq!(fs::read(root.join("draft.md"))?, b"Draft.");
    Ok(())
}

/// Checks that the settings on disk govern the sweep even when both seeds differ.
#[test]
fn existing_settings_and_root_prose_survive_the_sweep() -> TestResult {
    let settings = "{\"exclude\": {\"patterns\": [\"secret.md\"]}}\n";
    let wiki = Wiki::new(&[
        (".wiki/settings.json", settings),
        (
            "_index.md",
            "---\nname: Kept\n---\n\n# Kept\n\n***\n\nKeep this.\n",
        ),
        ("secret.md", "Private."),
        ("public.md", "Public."),
    ])?;
    let root = &wiki.root;
    let Run { result, notices } = initialize(&wiki.git, root, Some("{}"))?;
    result?;
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(
        fs::read_to_string(root.join(".wiki/settings.json"))?,
        settings
    );
    assert_eq!(fs::read_to_string(root.join("secret.md"))?, "Private.");
    assert_eq!(
        fs::read_to_string(root.join("_index.md"))?,
        "---\nname: Kept\ndesc: ...\ncreated: 2026-01-01T00:00:00Z\nupdated: 2026-01-01T00:00:00Z\n\
         ---\n\n# Kept\n\n[[public|public]]: ...\n\n***\n\nKeep this.\n"
    );
    Ok(())
}

/// Checks that an inaccessible or old settings path never counts as an empty root.
#[test_case(
    ".wiki",
    &format!("Cannot read .wiki/settings.json: {}", io::Error::from_raw_os_error(libc::ENOTDIR));
    "a blocked settings path"
)]
#[test_case("_config/settings.json", "Found _config/settings.json" ; "a legacy wiki")]
fn an_unusable_marker_stops_the_sweep(path: &str, cause: &str) -> TestResult {
    let wiki = Wiki::new(&[(path, "{}\n"), ("notes.md", "Unadopted.")])?;
    let root = &wiki.root;
    let error = initialize(&wiki.git, root, None)?
        .result
        .expect_err("initialization should be refused");
    assert!(error.to_string().starts_with(cause), "{error}");
    assert_eq!(fs::read_to_string(root.join(path))?, "{}\n");
    assert_eq!(fs::read_to_string(root.join("notes.md"))?, "Unadopted.");
    assert_eq!(fs::read_dir(root)?.count(), 2);
    assert!(!root.join("_config/_index.md").exists());
    Ok(())
}

/// Initializes a wiki offline at the start of 2026.
fn initialize(git: &Git, root: &Path, seed: Option<&str>) -> TestResult<Run<(), InitError>> {
    let seed = match seed.map(json::parse).transpose()? {
        Some(Value::Dict(members)) => Some(members),
        None => None,
        Some(_) => anyhow::bail!("the settings fixture must be an object"),
    };
    let options = InitOptions {
        name: "Notes",
        seed,
        offline: Some(OsStr::new("true")),
        tzpath: Vec::new(),
        pinned: Some(support::JAN_1_2026),
    };
    Ok(init::init(git, root, options, support::running()))
}
