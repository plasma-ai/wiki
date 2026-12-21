//! Tests for Obsidian settings and direct installs into an existing vault.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use test_case::test_case;
use wiki_core::notice::Notice;
use wiki_core::obsidian;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;

use crate::support;
use crate::support::TestResult;

/// Checks that a union keeps existing duplicates and appends only distinct staged values.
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
fn lists_use_python_equality(vault: &str, staged: &str, expected: &str) -> TestResult {
    let merged =
        obsidian::merge_settings(&json::loads(vault)?, &json::loads(staged)?, "list.json")?;
    // NaN does not compare equal to itself in a Rust value.
    assert_eq!(json::dumps(&merged, DumpOptions::default()), expected);
    Ok(())
}

/// Checks that a nested array is replaced and object keys keep their positions.
#[test]
fn only_objects_are_merged_recursively() -> TestResult {
    let vault = json::loads(r#"{"tabs": {"open": [1, 2], "size": 4}, "style": null}"#)?;
    let staged = json::loads(r#"{"style": {"dark": true}, "tabs": {"open": [3], "split": 2}}"#)?;
    let merged = obsidian::merge_settings(&vault, &staged, "workspace.json")?;
    assert_eq!(
        merged,
        json::loads(r#"{"tabs": {"open": [3], "size": 4, "split": 2}, "style": {"dark": true}}"#)?
    );
    Ok(())
}

/// Checks that incompatible settings name both types and the affected vault file.
#[test_case("true", "[1]", "list into bool")]
#[test_case("1", "null", "NoneType into int")]
#[test_case("1.5", r#""text""#, "str into float")]
#[test_case("[]", "{}", "dict into list")]
fn incompatible_settings_are_refused(vault: &str, staged: &str, kinds: &str) -> TestResult {
    let error = obsidian::merge_settings(&json::loads(vault)?, &json::loads(staged)?, "theme.json")
        .expect_err("incompatible settings");
    assert_eq!(
        error.to_string(),
        format!("Cannot merge {kinds}: .obsidian/theme.json")
    );
    Ok(())
}

/// Checks that an unset or empty value permits downloads and case and whitespace are ignored.
#[test_case(None, false ; "unset")]
#[test_case(Some(""), false ; "empty")]
#[test_case(Some(" TRUE\n"), true ; "whitespace")]
#[test_case(Some("False"), false ; "mixed case")]
fn offline_mode_controls_downloads(value: Option<&str>, offline: bool) -> TestResult {
    assert_eq!(obsidian::is_offline(value.map(OsStr::new))?, offline);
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

/// Checks that a late error in a direct install preserves completed writes and
/// notices, but no pending JSON merge is published until they all succeed.
#[test]
fn a_failed_merge_can_be_retried_after_the_plugin_copy() -> TestResult {
    let folder = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = folder.path();
    let vault = root.join(".obsidian");
    support::files(
        root,
        &[
            ("_index.md", "# Notes\n"),
            (".wiki/obsidian/plugins/notes/data.json", "{}\n"),
            (
                ".wiki/obsidian/app.json",
                r#"{"newLinkFormat": "relative"}"#,
            ),
            (".obsidian/app.json", r#"{"newLinkFormat": "shortest"}"#),
            (".obsidian/community-plugins.json", "["),
        ],
    )?;

    let git = support::git();
    let install = || {
        obsidian::update_config(
            &git,
            root,
            Some(OsStr::new("true")),
            &[],
            support::running(),
        )
    };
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
