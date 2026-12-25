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

/// Values that would lose a key or serialize as infinity must never reach
/// the vault, even when a file would otherwise be copied without a merge.
#[test_case(".wiki/obsidian/theme.json", r#"{"tab":1,"\u0074ab":2}"#, "duplicate key" ; "staged duplicate")]
#[test_case(".obsidian/app.json", r#"{"custom":[{"a":1,"a":2}]}"#, "duplicate key" ; "installed duplicate")]
#[test_case(".wiki/obsidian/theme.json", "[NaN]", "not a JSON number" ; "staged constant")]
#[test_case(".obsidian/app.json", r#"{"custom":1e400}"#, "number too large" ; "installed overflow")]
fn config_refuses_lossy_json(name: &str, contents: &str, problem: &str) -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    support::files(root, &[(name, contents)])?;
    let git = support::git();
    let links = TrackedLinks::new(&git, support::running());
    let error = obsidian::check_vault(root, None, &links).expect_err("lossy value");
    assert!(matches!(
        error, obsidian::ConfigError::MalformedJson { name: path, reason }
            if path == Path::new(name) && reason.contains(problem)
    ));
    assert_eq!(fs::read(root.join(name))?, contents.as_bytes());
    assert!(!root.join(".obsidian/plugins").exists());
    Ok(())
}

/// A local directory alias must not let one copy create an obstacle for the next.
#[test]
fn two_plugins_cannot_write_into_the_same_folder() -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let plugins = root.join(".obsidian/plugins");
    fs::create_dir_all(plugins.join("a"))?;
    unix::fs::symlink("a", plugins.join("b"))?;
    support::files(
        root,
        &[
            (".wiki/obsidian/plugins/a/data", "settings"),
            (".wiki/obsidian/plugins/b/data/settings", "other"),
        ],
    )?;
    let git = support::git();
    let links = TrackedLinks::new(&git, support::running());
    assert!(matches!(
        obsidian::check_vault(root, None, &links),
        Err(obsidian::ConfigError::SharedTarget { .. })
    ));
    assert!(!plugins.join("a/data").exists());
    Ok(())
}

/// A staged plugin cannot address an installed release under another
/// name, even when there is no download or staged title plugin.
#[test_case("notes" ; "local link")]
#[test_case("Obsidian-front-matter-title-plugin" ; "case alias")]
fn offline_setup_protects_an_installed_release(alias: &str) -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let title = "obsidian-front-matter-title-plugin";
    let plugins = root.join(".obsidian/plugins");
    let installed = plugins.join(title);
    support::files(
        &installed,
        &[("main.js", "release"), ("manifest.json", "{}")],
    )?;
    support::files(
        &root.join(".wiki/obsidian/plugins").join(alias),
        &[("main.js", "staged"), ("manifest.json", "staged manifest")],
    )?;
    if alias == "notes" {
        unix::fs::symlink(title, plugins.join(alias))?;
    }
    let git = support::git();
    let links = TrackedLinks::new(&git, support::running());
    let offline = Some(OsStr::new("true"));
    let result = obsidian::check_vault(root, offline, &links);
    if plugins.join(alias).is_dir() {
        assert!(matches!(
            result,
            Err(obsidian::ConfigError::SharedTarget { .. })
        ));
    } else {
        // A volume that distinguishes case has two independent plugins.
        result?;
        support::files(root, &[(".wiki/settings.json", "{}")])?;
        obsidian::update_config(&git, root, offline, &[], support::running()).result?;
        assert_eq!(fs::read(plugins.join(alias).join("main.js"))?, b"staged");
    }
    assert_eq!(fs::read(installed.join("main.js"))?, b"release");
    assert_eq!(fs::read(installed.join("manifest.json"))?, b"{}");
    Ok(())
}

/// Checks that vault defaults preserve staged settings under a different case.
#[test_case(false; "new vault")]
#[test_case(true; "empty shared vault")]
fn vault_defaults_respect_case_aliases(shared: bool) -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let staged = root.join(".wiki/obsidian");
    let vault = root.join(".obsidian");
    if shared {
        // On case-sensitive volumes a second folder can have the same
        // name in another case. It must not change how settings merge.
        fs::create_dir(root.join("SHARED"))?;
        fs::create_dir_all(root.join("shared"))?;
        unix::fs::symlink("SHARED", &vault)?;
    }
    support::files(root, &[(".wiki/settings.json", "{}")])?;
    support::files(
        &staged,
        &[
            ("App.json", r#"{"showLineNumber": true}"#),
            ("Community-plugins.json", r#"["notes"]"#),
        ],
    )?;
    let git = support::git();
    let context = support::running();
    let offline = Some(OsStr::new("true"));
    obsidian::check_vault(root, offline, &TrackedLinks::new(&git, context))?;
    obsidian::update_config(&git, root, offline, &[], context).result?;

    let app = json::loads(&fs::read_to_string(vault.join("app.json"))?)?;
    let plugins = json::loads(&fs::read_to_string(vault.join("community-plugins.json"))?)?;
    if staged.join("app.json").is_file() {
        assert_eq!(
            app,
            json::loads(r#"{"showLineNumber": true, "newLinkFormat": "absolute"}"#)?
        );
        assert_eq!(plugins, json::loads(r#"["notes", "wiki-root-links"]"#)?);
    } else {
        // On a case-sensitive volume each spelling names a separate file.
        assert_eq!(app, json::loads(r#"{"newLinkFormat": "absolute"}"#)?);
        assert_eq!(plugins, json::loads(r#"["wiki-root-links"]"#)?);
        for name in ["App.json", "Community-plugins.json"] {
            assert_eq!(fs::read(vault.join(name))?, fs::read(staged.join(name))?);
        }
    }
    Ok(())
}

/// A bundled plugin can supply a dangling settings link after preflight.
#[test]
fn a_missing_settings_target_is_refused_before_the_copy() -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let vault = root.join(".obsidian");
    fs::create_dir(&vault)?;
    unix::fs::symlink("plugins/wiki-root-links/main.js", vault.join("app.json"))?;
    let git = support::git();
    let links = TrackedLinks::new(&git, support::running());
    let error = obsidian::check_vault(root, None, &links).expect_err("missing settings target");
    assert!(error.to_string().contains("app.json"));
    assert!(!vault.join("plugins").exists());
    Ok(())
}

/// Offline and failed downloads must leave installed release files alone,
/// while ordinary plugin files with the same names still refresh.
#[test_case("true" ; "offline")]
#[test_case("false" ; "missing curl")]
fn staged_assets_cannot_replace_a_managed_release(offline: &str) -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let title = "plugins/obsidian-front-matter-title-plugin";
    let staged = root.join(".wiki/obsidian");
    let vault = root.join(".obsidian");
    support::files(root, &[(".wiki/settings.json", "{}")])?;
    for name in ["main.js", "manifest.json"] {
        let asset = format!("{title}/{name}");
        support::files(&staged, &[(&asset, "unverified")])?;
        support::files(&vault, &[(&asset, "installed")])?;
    }
    support::files(
        &staged,
        &[
            ("plugins/notes/main.js", "local"),
            ("plugins/obsidian-front-matter-title-plugin/data.json", "{}"),
        ],
    )?;
    let git = support::git();
    let context = support::running();
    let offline = Some(OsStr::new(offline));
    obsidian::check_vault(root, offline, &TrackedLinks::new(&git, context))?;
    let env = [("PATH".into(), root.as_os_str().to_owned())];
    let warnings = obsidian::update_config(&git, root, offline, &env, context).result?;
    assert!(!warnings.is_empty());
    for name in ["main.js", "manifest.json"] {
        assert_eq!(fs::read(vault.join(title).join(name))?, b"installed");
    }
    assert_eq!(fs::read(vault.join(title).join("data.json"))?, b"{}");
    assert_eq!(fs::read(vault.join("plugins/notes/main.js"))?, b"local");
    Ok(())
}

/// Checks that a failed bundled update never leaves staged code or a
/// staged manifest in place of the installed release.
#[test_case("main.js", "manifest.json" ; "blocked code")]
#[test_case("manifest.json", "main.js" ; "blocked manifest")]
fn a_failed_bundled_update_preserves_the_other_asset(blocked: &str, other: &str) -> TestResult {
    let folder = tempfile::tempdir()?;
    let root = folder.path();
    let plugin = "plugins/wiki-root-links";
    let installed = root.join(".obsidian").join(plugin);
    support::files(root, &[(".wiki/settings.json", "{}")])?;
    support::files(&installed, &[(other, "release")])?;
    support::files(
        &root.join(".wiki/obsidian").join(plugin),
        &[
            ("main.js", "staged"),
            ("manifest.json", "staged"),
            ("data.json", "{}"),
        ],
    )?;
    let git = support::git();
    let context = support::running();
    let offline = Some(OsStr::new("true"));
    obsidian::check_vault(root, offline, &TrackedLinks::new(&git, context))?;

    let draft = installed.join(blocked).join("draft");
    fs::create_dir(installed.join(blocked))?;
    fs::write(&draft, "unpublished")?;
    let error = obsidian::update_config(&git, root, offline, &[], context)
        .result
        .expect_err("a folder appeared after preflight");
    assert!(error.to_string().contains(blocked), "{error}");
    assert_eq!(fs::read(draft)?, b"unpublished");
    assert_eq!(fs::read(installed.join(other))?, b"release");
    assert_eq!(fs::read(installed.join("data.json"))?, b"{}");
    Ok(())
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
