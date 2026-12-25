//! Tests for Obsidian settings and direct installs into an existing vault.

use std::ffi::OsStr;
use std::fs;
use std::os::unix;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use test_case::test_case;
use wiki_core::notice::Notice;
use wiki_core::obsidian;
use wiki_core::tracked::TrackedLinks;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;

use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;
use crate::support::files;

/// Checks that list unions follow Python equality and that object merges
/// replace nested arrays while preserving the order of existing keys.
#[test_case(
    "[1, 1.0, -0.0]",
    "[true, false, 1, 0.5, 0.5, null]",
    "[1, 1.0, -0.0, 0.5, null]" ; "equal booleans and numbers"
)]
#[test_case(
    "[9007199254740992.0]",
    "[9007199254740992, 9007199254740993]",
    "[9007199254740992.0, 9007199254740993]" ; "integers beyond float precision"
)]
#[test_case(
    r#"[{"a": [NaN, 2], "b": null}]"#,
    r#"[{"b": null, "a": [NaN, 2.0]}, [2, NaN], NaN, NaN]"#,
    r#"[{"a": [NaN, 2], "b": null}, [2, NaN], NaN]"# ; "unordered objects and nested NaN"
)]
#[test_case(
    r#"{"tabs": {"open": [1, 2], "size": 4}, "style": null}"#,
    r#"{"style": {"dark": true}, "tabs": {"open": [3], "split": 2}}"#,
    r#"{"tabs": {"open": [3], "size": 4, "split": 2}, "style": {"dark": true}}"# ; "nested array"
)]
fn merging_settings_preserves_order(vault: &str, staged: &str, expected: &str) -> TestResult {
    let merged = obsidian::merge_settings(
        &json::loads(vault)?,
        &json::loads(staged)?,
        "workspace.json",
    )?;
    // NaN does not compare equal to itself in a Rust value.
    assert_eq!(json::dumps(&merged, DumpOptions::default()), expected);
    Ok(())
}

/// Checks that incompatible settings name both types and the affected vault file.
#[test_case("true", "[1]", "list into bool")]
#[test_case("1", "null", "NoneType into int")]
#[test_case("1.5", r#""text""#, "str into float")]
fn incompatible_settings_are_refused(vault: &str, staged: &str, kinds: &str) -> TestResult {
    let error = obsidian::merge_settings(&json::loads(vault)?, &json::loads(staged)?, "theme.json")
        .expect_err("incompatible settings");
    assert_eq!(
        error.to_string(),
        format!("Cannot merge {kinds}: .obsidian/theme.json")
    );
    Ok(())
}

/// Checks that invalid bytes are escaped and stop context-sensitive lowercasing.
#[test_case(b"\t\xffAB \xffC\n", r"\udcffab \udcffc" ; "internal spaces")]
#[test_case(b"A\xce\xa3\xff\xce\xa3", "a\u{3c2}\\udcff\u{3c3}" ; "final sigma")]
fn invalid_offline_mode_preserves_the_bad_bytes(value: &[u8], shown: &str) {
    let error = obsidian::is_offline(Some(OsStr::from_bytes(value))).expect_err("invalid mode");
    assert_eq!(
        error.to_string(),
        format!("OFFLINE_MODE must be \"true\" or \"false\", got '{shown}'.")
    );
}

/// Checks that an alias cannot let one plugin block another's files.
#[test]
fn two_plugins_cannot_write_into_the_same_folder() -> TestResult {
    let wiki = Wiki::new(&[
        (".wiki/obsidian/plugins/a/data", "settings"),
        (".wiki/obsidian/plugins/b/data/settings", "other"),
    ])?;
    let plugins = wiki.root.join(".obsidian/plugins");
    fs::create_dir_all(plugins.join("a"))?;
    unix::fs::symlink("a", plugins.join("b"))?;
    let links = TrackedLinks::new(&wiki.git, support::running());
    assert!(matches!(
        obsidian::check_vault(&wiki.root, None, &links),
        Err(obsidian::ConfigError::SharedTarget { .. })
    ));
    assert!(!plugins.join("a/data").exists());
    Ok(())
}

/// Checks that a staged plugin cannot replace an installed release under
/// another name, even with no download or staged title plugin.
#[test_case("notes" ; "local link")]
#[test_case("Obsidian-front-matter-title-plugin" ; "case alias")]
fn offline_setup_protects_an_installed_release(alias: &str) -> TestResult {
    let wiki = Wiki::new(&[(".wiki/settings.json", "{}")])?;
    let title = "obsidian-front-matter-title-plugin";
    let plugins = wiki.root.join(".obsidian/plugins");
    let installed = plugins.join(title);
    files(
        &installed,
        &[("main.js", "release"), ("manifest.json", "{}")],
    )?;
    files(
        &wiki.root.join(".wiki/obsidian/plugins").join(alias),
        &[("main.js", "staged"), ("manifest.json", "staged manifest")],
    )?;
    if alias == "notes" {
        unix::fs::symlink(title, plugins.join(alias))?;
    }
    let context = support::running();
    let offline = Some(OsStr::new("true"));
    let result = obsidian::check_vault(&wiki.root, offline, &TrackedLinks::new(&wiki.git, context));
    if plugins.join(alias).is_dir() {
        assert!(matches!(
            result,
            Err(obsidian::ConfigError::SharedTarget { .. })
        ));
    } else {
        // A volume that distinguishes case has two independent plugins.
        result?;
        obsidian::update_config(&wiki.git, &wiki.root, offline, &[], context).result?;
        assert_eq!(fs::read(plugins.join(alias).join("main.js"))?, b"staged");
    }
    assert_eq!(fs::read(installed.join("main.js"))?, b"release");
    assert_eq!(fs::read(installed.join("manifest.json"))?, b"{}");
    Ok(())
}

/// Checks that vault defaults preserve staged settings under a different case.
#[test_case(false ; "new vault")]
#[test_case(true ; "empty shared vault")]
fn vault_defaults_respect_case_aliases(shared: bool) -> TestResult {
    let wiki = Wiki::new(&[
        (".wiki/settings.json", "{}"),
        (".wiki/obsidian/App.json", r#"{"showLineNumber": true}"#),
        (".wiki/obsidian/Community-plugins.json", r#"["notes"]"#),
    ])?;
    let staged = wiki.root.join(".wiki/obsidian");
    let vault = wiki.root.join(".obsidian");
    if shared {
        // On case-sensitive volumes the second folder must stay separate.
        fs::create_dir(wiki.root.join("SHARED"))?;
        fs::create_dir_all(wiki.root.join("shared"))?;
        unix::fs::symlink("SHARED", &vault)?;
    }
    let context = support::running();
    let offline = Some(OsStr::new("true"));
    obsidian::check_vault(&wiki.root, offline, &TrackedLinks::new(&wiki.git, context))?;
    obsidian::update_config(&wiki.git, &wiki.root, offline, &[], context).result?;

    let app = json::loads(&fs::read_to_string(vault.join("app.json"))?)?;
    let plugins = json::loads(&fs::read_to_string(vault.join("community-plugins.json"))?)?;
    if staged.join("app.json").is_file() {
        assert_eq!(
            app,
            json::loads(r#"{"showLineNumber": true, "newLinkFormat": "absolute"}"#)?
        );
        assert_eq!(plugins, json::loads(r#"["notes", "wiki-root-links"]"#)?);
    } else {
        assert_eq!(app, json::loads(r#"{"newLinkFormat": "absolute"}"#)?);
        assert_eq!(plugins, json::loads(r#"["wiki-root-links"]"#)?);
        for name in ["App.json", "Community-plugins.json"] {
            assert_eq!(fs::read(vault.join(name))?, fs::read(staged.join(name))?);
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Previous {
    Missing,
    File,
    Link,
}

/// Checks that an obstacle appearing after preflight leaves neither
/// staged code nor half of a new bundled release in the vault.
#[test_case("main.js", "manifest.json", Previous::File ; "blocked code")]
#[test_case("manifest.json", "main.js", Previous::File ; "existing code")]
#[test_case("manifest.json", "main.js", Previous::Missing ; "first install")]
#[test_case("manifest.json", "main.js", Previous::Link ; "linked code")]
fn a_failed_bundled_update_preserves_the_other_asset(
    blocked: &str,
    other: &str,
    previous: Previous,
) -> TestResult {
    let wiki = Wiki::new(&[(".wiki/settings.json", "{}")])?;
    let plugin = "plugins/wiki-root-links";
    let installed = wiki.root.join(".obsidian").join(plugin);
    fs::create_dir_all(&installed)?;
    let asset = installed.join(other);
    match previous {
        Previous::Missing => {}
        Previous::File => fs::write(&asset, "release")?,
        Previous::Link => unix::fs::symlink("local-copy", &asset)?,
    }
    files(
        &wiki.root.join(".wiki/obsidian").join(plugin),
        &[
            ("main.js", "staged"),
            ("manifest.json", "staged"),
            ("data.json", "{}"),
        ],
    )?;
    let context = support::running();
    let offline = Some(OsStr::new("true"));
    obsidian::check_vault(&wiki.root, offline, &TrackedLinks::new(&wiki.git, context))?;

    let obstacle = installed.join(blocked);
    files(&obstacle, &[("draft", "unpublished")])?;
    let error = obsidian::update_config(&wiki.git, &wiki.root, offline, &[], context)
        .result
        .expect_err("a folder appeared after preflight");
    assert!(error.to_string().contains(blocked), "{error}");
    assert_eq!(fs::read(obstacle.join("draft"))?, b"unpublished");
    assert_eq!(fs::read(installed.join("data.json"))?, b"{}");
    match previous {
        Previous::Missing => assert!(!asset.try_exists()? && !asset.is_symlink()),
        Previous::File => assert_eq!(fs::read(asset)?, b"release"),
        Previous::Link => assert_eq!(fs::read_link(asset)?, Path::new("local-copy")),
    }
    Ok(())
}

/// Checks that a late error in a direct install preserves completed writes and
/// notices, but no pending JSON merge is published until they all succeed.
#[test]
fn a_failed_merge_can_be_retried_after_the_plugin_copy() -> TestResult {
    let wiki = Wiki::new(&[
        ("_index.md", "# Notes\n"),
        (".wiki/obsidian/plugins/notes/data.json", "{}\n"),
        (
            ".wiki/obsidian/app.json",
            r#"{"newLinkFormat": "relative"}"#,
        ),
        (".obsidian/app.json", r#"{"newLinkFormat": "shortest"}"#),
        (".obsidian/community-plugins.json", "["),
    ])?;
    let root = &wiki.root;
    let vault = root.join(".obsidian");
    let offline = Some(OsStr::new("true"));
    let install = || obsidian::update_config(&wiki.git, root, offline, &[], support::running());
    let failed = install();
    assert!(matches!(
        failed.result,
        Err(obsidian::ConfigError::MalformedJson { name, .. }) if name == Path::new(".obsidian/community-plugins.json")
    ));
    assert_eq!(
        failed.notices,
        [Notice::SettingsRestore {
            path: ".wiki/settings.json".to_owned()
        }]
    );
    assert_eq!(fs::read(root.join(".wiki/settings.json"))?, b"{}\n");
    assert_eq!(fs::read(vault.join("plugins/notes/data.json"))?, b"{}\n");
    assert_eq!(
        fs::read(vault.join("app.json"))?,
        br#"{"newLinkFormat": "shortest"}"#
    );
    assert_eq!(fs::read(vault.join("community-plugins.json"))?, b"[");

    fs::write(vault.join("community-plugins.json"), "[]")?;
    let retry = install();
    assert!(retry.result?.is_empty());
    assert!(retry.notices.is_empty());
    assert_eq!(
        fs::read(vault.join("app.json"))?,
        b"{\n  \"newLinkFormat\": \"relative\"\n}\n"
    );
    assert_eq!(
        fs::read(vault.join("community-plugins.json"))?,
        b"[\n  \"wiki-root-links\"\n]\n"
    );
    Ok(())
}
