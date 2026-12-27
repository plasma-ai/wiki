//! Tests for wiki setup, editor configuration and the paths a vault can share.

use std::ffi::OsStr;
use std::fs;
use std::fs::Permissions;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::git::real_git;
use crate::support::os_error;
use crate::support::tree::tree;

const TITLE: &str = "obsidian-front-matter-title-plugin";
const OFFLINE: &str = "warning: Skipped obsidian-front-matter-title-plugin download (OFFLINE_MODE). \
    Re-run `wiki config` online to finish setup.\n";
const SHARE_HINT: &str = "hint: share a folder or file through a symlink git does not track";

/// Checks that offline init preserves local settings and records the
/// same plugin release that a later online config requests.
#[test]
fn offline_init_installs_the_bundled_plugins() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    let vault = sandbox.home().join("shared");
    let bundled = "plugins/wiki-root-links";
    sandbox.git(&work, &["init", "-q"])?;
    write(vault.join("app.json"), r#"{"theme": "dark"}"#)?;
    for name in ["main.js", "manifest.json"] {
        write(vault.join(bundled).join(name), "out of date")?;
    }
    fs::create_dir(&wiki)?;
    symlink(&vault, wiki.join(".obsidian"))?;

    let bin = curl(&sandbox, Some("exit 1"))?;
    let mut command = sandbox.command(&["init"]);
    command.env("PATH", &bin);
    assert_eq!(
        success(&sandbox, command)?,
        format!("Initialized wiki at: [ROOT]/work/wiki\n{OFFLINE}")
    );
    assert!(!sandbox.home().join("downloaded").exists());
    assert_eq!(fs::read_link(wiki.join(".obsidian"))?, vault);
    assert_eq!(
        settings(vault.join("app.json"))?,
        json!({"theme":"dark","newLinkFormat":"absolute"})
    );

    let staged = wiki.join(".wiki/obsidian");
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wiki/_assets");
    let enabled = "community-plugins.json";
    let data = format!("plugins/{TITLE}/data.json");
    for name in [enabled, &data] {
        assert_eq!(
            fs::read(staged.join(name))?,
            fs::read(assets.join("obsidian").join(name))?,
            "{name}"
        );
    }
    assert_eq!(settings(staged.join(enabled))?, json!([TITLE]));
    assert_eq!(
        settings(vault.join(enabled))?,
        json!([TITLE, "wiki-root-links"])
    );
    let title = settings(vault.join(&data))?;
    assert_eq!(title["templates"]["common"]["main"], "name");
    assert_eq!(fs::read(vault.join(&data))?, fs::read(staged.join(&data))?);
    assert!(!staged.join(bundled).exists());
    let manifest = settings(vault.join(bundled).join("manifest.json"))?;
    assert_eq!(manifest["id"], "wiki-root-links");
    assert_eq!(manifest["isDesktopOnly"], true);
    for name in ["main.js", "manifest.json"] {
        assert_eq!(
            fs::read(vault.join(bundled).join(name))?,
            fs::read(assets.join(bundled).join(name))?,
            "{name}"
        );
        assert!(!vault.join("plugins").join(TITLE).join(name).exists());
    }

    let mut command = sandbox.command(&["config", "--path", "wiki"]);
    command.env_remove("OFFLINE_MODE").env("PATH", bin);
    success(&sandbox, command)?;
    let requested = fs::read_to_string(sandbox.home().join("downloaded"))?;
    let version = title["version"].as_str().expect("title plugin version");
    assert!(
        requested.contains(&format!("/download/{version}/")),
        "{requested}"
    );
    Ok(())
}

/// Checks that config refreshes a custom stage without losing vault
/// preferences, replacing a link's target or copying hidden files.
#[test]
fn refreshing_a_custom_vault_is_repeatable() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let wiki = sandbox.work();
    let staged = wiki.join(".wiki/obsidian");
    let vault = wiki.join(".obsidian");
    let enabled = "community-plugins.json";
    write(staged.join("plugins/notes/sub/theme.css"), b"body {}\n")?;
    write(staged.join("plugins/.hidden/data.json"), b"{}")?;
    let ignored = [
        "._community-plugins.json",
        "plugins/README",
        "plugins/notes/sub/._theme.css",
    ];
    for name in ignored {
        fs::write(staged.join(name), b"\0\xff")?;
    }
    write(vault.join("plugins/calendar/main.js"), "personal")?;
    let linked = vault.join("plugins/notes/sub/theme.css");
    let outside = sandbox.home().join("theme.css");
    fs::write(&outside, "unrelated")?;
    fs::create_dir_all(vault.join("plugins/notes/sub"))?;
    symlink(&outside, &linked)?;

    fs::write(vault.join(enabled), r#"["calendar", "notes"]"#)?;
    fs::write(staged.join(enabled), json!([TITLE, "notes"]).to_string())?;
    fs::write(
        vault.join("app.json"),
        r#"{"newLinkFormat":"shortest","editor":{"font":12,"wrap":true,"tabs":[2,4]}}"#,
    )?;
    fs::write(
        staged.join("app.json"),
        r#"{"editor":{"font":14,"indent":2,"tabs":[8]}}"#,
    )?;
    fs::write(
        staged.join("appearance.json"),
        "{\n  \"theme\": \"dark\"\n}\n",
    )?;
    let source = tree(&staged)?;
    let refresh = || success(&sandbox, sandbox.command(&["config", "--quiet"]));
    assert_eq!(refresh()?, "");
    assert_eq!(
        settings(vault.join(enabled))?,
        json!(["calendar", "notes", TITLE, "wiki-root-links"])
    );
    assert_eq!(
        settings(vault.join("app.json"))?,
        json!({"newLinkFormat":"shortest","editor":{"font":14,"wrap":true,"indent":2,"tabs":[8]}})
    );
    assert_eq!(
        settings(vault.join("appearance.json"))?,
        json!({"theme":"dark"})
    );
    assert!(!vault.join("plugins/.hidden").exists());
    for name in ignored {
        assert!(!vault.join(name).exists(), "{name}");
    }
    assert_eq!(
        fs::read(vault.join("plugins/calendar/main.js"))?,
        b"personal"
    );
    assert!(fs::symlink_metadata(&linked)?.is_file());
    assert_eq!(fs::read(&linked)?, b"body {}\n");
    let installed = tree(&vault)?;
    assert_eq!(refresh()?, "");
    assert_eq!(tree(&vault)?, installed);
    assert_eq!(tree(&staged)?, source);
    assert_eq!(fs::read(outside)?, b"unrelated");
    Ok(())
}

/// Checks that repeated configuration preserves distinct JSON values.
/// The two IDs differ by one beyond the range of exact floating-point integers.
#[test]
fn vault_lists_merge_by_json_value() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let vault = root.join(".obsidian/filters.json");
    write(
        &vault,
        r#"[1, 0, {"enabled": 1, "order": [2]}, 9007199254740992.0]"#,
    )?;
    write(
        root.join(".wiki/obsidian/filters.json"),
        r#"[true, false, 1.0, -0.0, {"order": [2.0], "enabled": 1},
            {"enabled": true, "order": [2]}, 9007199254740993, true]"#,
    )?;
    let expected = json!([
        1, 0, {"enabled": 1, "order": [2]}, 9_007_199_254_740_992.0,
        true, false, {"enabled": true, "order": [2]}, 9_007_199_254_740_993_u64
    ]);
    for _ in 0..2 {
        success(&sandbox, sandbox.command(&["config", "--quiet"]))?;
        assert_eq!(settings(&vault)?, expected);
    }
    Ok(())
}

/// Checks that a skipped or failed download warns in quiet mode. Staged
/// settings and local plugins still refresh, but unverified code stays out.
#[test_case(Some(" TRUE\n"), Some("exit 1"), OFFLINE ; "offline")]
#[test_case(Some("False"), None, "Could not download obsidian-front-matter-title-plugin (" ; "missing curl")]
#[test_case(None, Some("echo 'curl: (7) Failed to connect' >&2; exit 7"), "curl: (7) Failed to connect" ; "unreachable release")]
#[test_case(Some(""), Some("printf wrong"), "Refused obsidian-front-matter-title-plugin: main.js digest" ; "changed release")]
fn download_failures_keep_the_installed_pair(
    offline: Option<&str>,
    script: Option<&str>,
    warning: &str,
) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let stage = sandbox.work().join(".wiki/obsidian/plugins");
    let vault = sandbox.work().join(".obsidian/plugins");
    let installed = [
        ("main.js", "working"),
        ("manifest.json", r#"{"version": "1"}"#),
    ];
    for (name, contents) in installed {
        write(stage.join(TITLE).join(name), "unverified")?;
        write(vault.join(TITLE).join(name), contents)?;
    }
    write(stage.join("notes/main.js"), "local")?;
    fs::write(stage.join(TITLE).join("data.json"), r#"{"sort": false}"#)?;
    let mut command = sandbox.command(&["config", "--quiet"]);
    command.env("PATH", curl(&sandbox, script)?);
    if let Some(value) = offline {
        command.env("OFFLINE_MODE", value);
    } else {
        command.env_remove("OFFLINE_MODE");
    }
    let stderr = success(&sandbox, command)?;
    assert!(
        stderr.starts_with("warning: ") && stderr.contains(warning),
        "{stderr}"
    );
    assert_eq!(stderr.lines().count(), 1);
    if warning == OFFLINE {
        assert!(!sandbox.home().join("downloaded").exists());
    }
    for (name, contents) in installed {
        assert_eq!(fs::read(vault.join(TITLE).join(name))?, contents.as_bytes());
    }
    assert_eq!(
        fs::read(vault.join(TITLE).join("data.json"))?,
        br#"{"sort": false}"#
    );
    assert_eq!(fs::read(vault.join("notes/main.js"))?, b"local");
    assert!(vault.join("wiki-root-links/main.js").is_file());
    Ok(())
}

/// Checks that only a completed interactive setup shows the Restricted Mode reminder.
#[test]
fn the_manual_step_is_for_terminals_only() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let terminal = |args: &[&str]| -> TestResult<String> {
        let command = sandbox.terminal(args);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{output}");
        Ok(output.stdout)
    };
    let skipped = terminal(&["config"])?;
    assert!(
        skipped.contains("OFFLINE_MODE") && !skipped.contains("Restricted Mode"),
        "{skipped}"
    );
    // A custom stage with no pinned plugin completes without a download.
    let stage = sandbox.work().join(".wiki/obsidian");
    fs::remove_dir_all(stage.join("plugins"))?;
    let shown = terminal(&["config"])?;
    assert!(shown.contains("turn off Restricted Mode"), "{shown}");
    assert!(!terminal(&["--quiet", "config"])?.contains("Restricted Mode"));
    let piped = success(&sandbox, sandbox.command(&["config"]))?;
    assert_eq!(piped, "Updated Obsidian config.\n");
    Ok(())
}

/// Checks that new files and folders respect the umask and a private
/// plugin stays private after a refresh.
#[test]
fn vault_permissions_follow_the_user() -> TestResult {
    let sandbox = Sandbox::new()?;
    let command = sandbox.shell(r#"umask 027; exec "$0" init"#);
    success(&sandbox, command)?;
    let wiki = sandbox.work().join("wiki");
    for folder in [".wiki/obsidian/plugins", ".obsidian/plugins"] {
        let plugin = wiki.join(folder).join(TITLE);
        assert_eq!(mode(&plugin)?, 0o750, "{folder}");
        assert_eq!(mode(&plugin.join("data.json"))?, 0o640, "{folder}");
    }
    assert_eq!(
        mode(&wiki.join(".obsidian/plugins/wiki-root-links/main.js"))?,
        0o640
    );
    let private = wiki.join(".obsidian/plugins").join(TITLE).join("data.json");
    fs::set_permissions(&private, Permissions::from_mode(0o600))?;
    fs::write(&private, "old")?;
    success(&sandbox, sandbox.command(&["config"]))?;
    assert_eq!(mode(&private)?, 0o600);
    assert_ne!(fs::read(private)?, b"old");
    Ok(())
}

/// Checks that repeated init skips the sweep and compares seeds by content,
/// even in quiet mode, and leaves a missing marker for config to repair.
#[test]
fn reinitializing_does_not_change_an_existing_wiki() -> TestResult {
    let sandbox = Sandbox::new()?;
    let run = |args: &[&str]| success(&sandbox, sandbox.command(args));
    let seed = r#"{"lint": {}, "naming": {"validate": ["ascii"]}}"#;
    let root = sandbox.work().join("wiki");
    fs::create_dir_all(root.join(".wiki"))?;
    let marker = root.join(".wiki/settings.json");
    symlink("missing.json", &marker)?;
    assert_eq!(run(&["init", "--settings", seed, "--quiet"])?, OFFLINE);
    assert!(fs::symlink_metadata(&marker)?.is_file());
    assert!(!root.join(".wiki/missing.json").exists());
    assert_eq!(settings(&marker)?, serde_json::from_str::<Value>(seed)?);
    fs::write(root.join("raw.md"), "# Unadopted\n")?;
    let before = tree(&root)?;
    let equivalent = r#"{"naming":{"validate":["ascii"]},"lint":{}}"#;
    assert_eq!(run(&["init", "--quiet", "--settings", equivalent])?, "");
    assert_eq!(
        run(&["init", "other"])?,
        "Wiki already initialized at: [ROOT]/work/wiki\n"
    );
    let retry = || run(&["init", "--quiet", "--settings", "{}"]);
    let warning = "warning: --settings was not applied: init leaves the settings of the wiki at \
        [ROOT]/work/wiki as they are.\n";
    assert_eq!(retry()?, warning);
    assert_eq!(tree(&root)?, before);

    fs::write(&marker, "broken")?;
    assert_eq!(retry()?, warning);
    assert_eq!(fs::read(&marker)?, b"broken");
    fs::remove_file(&marker)?;
    assert_eq!(retry()?, warning);
    assert!(!marker.exists());
    assert_eq!(
        run(&["config"])?,
        format!(
            "warning: [ROOT]/work/wiki: .wiki/settings.json missing; restore it from git, \
             or run `wiki update` to recreate it with default settings\n\
             Restored missing .wiki/settings.json ({{}} -- all defaults)\n{OFFLINE}"
        )
    );
    assert_eq!(fs::read(&marker)?, b"{}\n");
    assert_eq!(run(&["config"])?, OFFLINE);
    Ok(())
}

/// Checks that late Git failures retain earlier warnings without claiming success.
#[test]
fn a_locked_git_config_keeps_the_offline_warning() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    fs::write(work.join(".git/config.lock"), "busy")?;

    let output = sandbox.run(&["init"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    assert!(output.stderr.starts_with(OFFLINE), "{output}");
    assert!(
        output.stderr.contains("git config merge.wiki.name"),
        "{output}"
    );
    assert!(!output.stderr.contains("Initialized wiki"), "{output}");
    assert_eq!(fs::read(work.join(".git/config.lock"))?, b"busy");
    assert!(work.join("wiki/_index.md").is_file());
    assert!(!work.join(".gitattributes").exists());
    assert!(!work.join("wiki/.gitattributes").exists());
    Ok(())
}

/// Checks that a hook stops both scaffolding and the already-initialized shortcut.
#[test_case(false ; "missing index")]
#[test_case(true ; "existing index")]
fn a_hook_stops_init(indexed: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let wiki = sandbox.work().join("wiki");
    write(wiki.join(".wiki/wiki.py"), "raise RuntimeError()\n")?;
    fs::write(wiki.join(".wiki/settings.json"), "{}\n")?;
    fs::write(wiki.join("draft.md"), "Draft.\n")?;
    if indexed {
        fs::write(wiki.join("_index.md"), "# Existing\n")?;
    }
    preflight(&sandbox, &["init"], "the wiki has a hook")
}

/// Checks that a tracked link cannot redirect settings or counts during init.
#[test_case(".wiki" ; "settings")]
#[test_case(".wiki/cache" ; "counts")]
fn init_rejects_tracked_links(path: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let wiki = work.join("wiki");
    let link = wiki.join(path);
    fs::create_dir_all(link.parent().expect("link folder"))?;
    symlink(work.join("victim"), link)?;
    sandbox.git(&wiki, &["add", "-f", "--", path])?;
    preflight(
        &sandbox,
        &["init"],
        &format!(
            "{path} is a symlink git tracks.\nhint: share a folder through a symlink git does not track"
        ),
    )
}

/// Checks that argument and root errors take precedence over later setup checks.
#[test_case(&["init", "--path", "", "--settings", "["], "--path must not be empty" ; "path before seed")]
#[test_case(&["init", "--settings", "{bad"], "--settings must be valid JSON" ; "broken seed")]
#[test_case(&["init", "--settings", "[1]"], "--settings must be a JSON object" ; "wrong seed type")]
#[test_case(&["init", "--path", "../home"], "Cannot initialize a wiki at the home directory" ; "home")]
#[test_case(&["init", "--path", "outer/inner"], "Cannot initialize inside the wiki at" ; "nested")]
#[test_case(&["init"], r"got 'MAYBE\udcff'" ; "invalid offline mode")]
fn invalid_setup_does_not_create_a_wiki(args: &[&str], error: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    write(sandbox.work().join("outer/.wiki/settings.json"), "{}")?;
    let mut command = sandbox.command(args);
    command
        .env("OFFLINE_MODE", OsStr::from_bytes(b"MAYBE\xff"))
        .env("PATH", curl(&sandbox, Some("exit 1"))?);
    sandbox.assert_refused(command, &[error])
}

/// Checks that init requires a working directory when no path was given.
#[test]
fn init_cannot_default_to_a_deleted_directory() -> TestResult {
    let sandbox = Sandbox::new()?;
    let command = sandbox.shell(r#"mkdir gone && cd gone && rmdir ../gone && exec "$0" init"#);
    sandbox.assert_refused(command, &[&os_error(libc::ENOENT)])
}

/// Checks that the first settings warning precedes a warning about Git ignore rules.
#[test]
fn seed_warnings_precede_walk_warnings() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    fs::write(work.join(".git/HEAD"), "not a ref\n")?;
    write(work.join("wiki/core/design.md"), "# Design\n")?;
    let command = sandbox.command(&["init", "--settings", r#"{"nameing": {}}"#]);
    let warnings = success(&sandbox, command)?;
    let mut lines = warnings.lines();
    assert!(
        lines
            .next()
            .is_some_and(|line| line.contains("unknown key 'nameing'")),
        "{warnings}"
    );
    assert!(
        lines
            .next()
            .is_some_and(|line| line.contains("Gitignore fence unavailable")),
        "{warnings}"
    );
    Ok(())
}

/// Checks that even a late planning failure leaves a repairable sibling,
/// the root index, editor settings and Git wiring untouched.
#[test_case("core/design.md", b"<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n", "Merge conflict markers in: core/design.md" ; "conflict")]
#[test_case("core/.wiki/settings.json", b"{}\n", "Path encloses the wiki at: [ROOT]/work/wiki/core" ; "nested wiki")]
#[test_case("core/_index.md", b"# Core\n\n\xff", "core/_index.md: not valid UTF-8 at byte 8" ; "unreadable index")]
#[test_case("core/design.md", b"# Design\n\n\xff", "core/design.md: not valid UTF-8 at byte 10" ; "unreadable page")]
fn a_broken_tree_stops_init(path: &str, data: &[u8], error: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let wiki = sandbox.work().join("wiki");
    write(wiki.join("a.md"), "# Ready\n")?;
    write(wiki.join(path), data)?;
    preflight(&sandbox, &["init"], error)
}

/// Checks that the seed governs the default name derived from the path.
#[test]
fn init_validates_the_name_with_the_seed() -> TestResult {
    let sandbox = Sandbox::new()?;
    let seed = r#"{"naming": {"validate": ["identifier"]}}"#;
    preflight(
        &sandbox,
        &["init", "--path", "a b", "--settings", seed],
        "Invalid wiki name 'a b': fails the 'identifier' rule",
    )
}

/// Checks that a bad settings file stops the entire refresh before any
/// download, plugin copy or change to Git.
#[test_case(".wiki/obsidian/theme.json", br#"{"tab":1,"\u0074ab":2}"#, ".wiki/obsidian/theme.json: duplicate key" ; "staged duplicate")]
#[test_case(".wiki/obsidian/theme.json", b"[NaN]", ".wiki/obsidian/theme.json: NaN is not a JSON number" ; "staged constant")]
#[test_case(".obsidian/app.json", br#"{"custom":[{"a":1,"a":2}]}"#, ".obsidian/app.json: duplicate key" ; "installed duplicate")]
#[test_case(".obsidian/app.json", br#"{"custom":1e400}"#, ".obsidian/app.json: number too large" ; "installed overflow")]
#[test_case(".wiki/obsidian/community-plugins.json", b"[1,]", "Malformed JSON in .wiki/obsidian/community-plugins.json" ; "staged list")]
#[test_case(".wiki/obsidian/app.json", b"{\xff}", ".wiki/obsidian/app.json: not valid UTF-8 at byte 1" ; "staged bytes")]
#[test_case(".obsidian/app.json", b"{bad", "Malformed JSON in .obsidian/app.json" ; "vault settings")]
#[test_case(".obsidian/community-plugins.json", b"[\"\xff\"]", ".obsidian/community-plugins.json: not valid UTF-8 at byte 2" ; "vault bytes")]
#[test_case(".obsidian/app.json", b"[]", "Cannot merge object into array: .obsidian/app.json" ; "vault settings are an array")]
#[test_case(".obsidian/community-plugins.json", b"{}", "Cannot merge array into object: .obsidian/community-plugins.json" ; "plugin list is an object")]
#[test_case(".wiki/obsidian/app.json", format!("{}{}", "[".repeat(128), "]".repeat(128)).as_bytes(), ".wiki/obsidian/app.json: nested more than" ; "nesting")]
#[test_case(".wiki/obsidian/app.json", br#"{"zoom":1e400}"#, ".wiki/obsidian/app.json: number too large" ; "staged overflow")]
fn malformed_settings_stop_the_refresh(path: &str, bytes: &[u8], error: &str) -> TestResult {
    let sandbox = repository()?;
    let wiki = sandbox.work().join("wiki");
    write(
        wiki.join(".wiki/obsidian/plugins")
            .join(TITLE)
            .join("data.json"),
        "{}",
    )?;
    write(wiki.join(path), bytes)?;
    preflight(&sandbox, &["config"], error)
}

/// Checks that a directory in place of an output file stops init before it writes.
#[test_case("_index.md", "Cannot read _index.md (not a regular file)" ; "root index")]
#[test_case("core/_index.md", "Cannot read core/_index.md (not a regular file)" ; "nested index")]
#[test_case(".obsidian/plugins/wiki-root-links/main.js", "wiki-root-links/main.js is a folder" ; "bundled code")]
#[test_case(".wiki/obsidian/plugins/wiki-root-links/main.js", ".wiki/obsidian/plugins/wiki-root-links/main.js is a folder" ; "staged bundled code")]
#[test_case(".obsidian/plugins/obsidian-front-matter-title-plugin/data.json", "title-plugin/data.json is a folder" ; "template file")]
#[test_case(".gitattributes", "Cannot read .gitattributes (not a regular file)" ; "attributes")]
fn init_checks_every_destination_before_writing(path: &str, error: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let wiki = sandbox.work().join("wiki");
    fs::create_dir_all(wiki.join(path))?;
    fs::write(wiki.join("ready.md"), "# Ready\n")?;
    preflight(&sandbox, &["init"], error)
}

/// Checks that init never waits on a pipe when inspecting an existing
/// root index or the repository's attributes before setup.
#[test_case("wiki/_index.md", "_index.md" ; "root index")]
#[test_case(".gitattributes", "../.gitattributes" ; "repository attributes")]
fn a_pipe_cannot_block_init(path: &str, shown: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    write(work.join("wiki/ready.md"), "# Ready\n")?;
    let made = Command::new("mkfifo").arg(work.join(path)).status()?;
    anyhow::ensure!(made.success(), "mkfifo failed for {path}");
    preflight(
        &sandbox,
        &["init"],
        &format!("Cannot read {shown} (not a regular file)"),
    )
}

/// Checks that even a readable link cannot supply the initial index,
/// and dangling links cannot stand in for the stage or vault.
#[test_case("_index.md", "../other.md", "Cannot read _index.md (a symlink)" ; "linked root index")]
#[test_case("_index.md", "missing", "Cannot read _index.md (a broken link)" ; "dangling root index")]
#[test_case(".wiki/obsidian", "missing", ".wiki/obsidian is not a folder" ; "stage")]
#[test_case(".obsidian", "missing", ".obsidian is not a folder" ; "vault")]
fn an_unusable_link_stops_init(path: &str, target: &str, error: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let wiki = sandbox.work().join("wiki");
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(sandbox.work().join("other.md"), "Other.\n")?;
    symlink(target, wiki.join(path))?;
    preflight(&sandbox, &["init"], error)
}

/// Checks that a nested plugin copy rejects both kinds of destination mismatch.
#[test_case(true ; "a folder instead of a file")]
#[test_case(false ; "a file instead of a folder")]
fn a_nested_plugin_needs_compatible_destinations(folder: bool) -> TestResult {
    let sandbox = repository()?;
    let wiki = sandbox.work().join("wiki");
    write(
        wiki.join(".wiki/obsidian/plugins/notes/sub/data.json"),
        "{}",
    )?;
    let target = wiki.join(".obsidian/plugins/notes/sub");
    let error = if folder {
        fs::create_dir_all(target.join("data.json"))?;
        ".obsidian/plugins/notes/sub/data.json is a folder"
    } else {
        write(target, "blocked")?;
        ".obsidian/plugins/notes/sub is not a folder"
    };
    preflight(&sandbox, &["config"], error)
}

/// Checks that downloaded assets need a file destination only when online,
/// even when the obstacle would arrive with the staged copy.
#[test_case(".obsidian" ; "in the vault")]
#[test_case(".wiki/obsidian" ; "in the stage")]
fn an_offline_install_skips_the_download_destination(folder: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let wiki = sandbox.work().join("wiki");
    let obstacle = wiki
        .join(folder)
        .join("plugins")
        .join(TITLE)
        .join("main.js");
    fs::create_dir_all(&obstacle)?;
    let error = format!("{folder}/plugins/{TITLE}/main.js is a folder");
    preflight(&sandbox, &["init"], &error)?;
    let stderr = success(&sandbox, sandbox.command(&["init"]))?;
    assert!(stderr.contains(OFFLINE), "{stderr}");
    assert!(obstacle.is_dir());
    assert!(wiki.join("_index.md").is_file());
    Ok(())
}

/// Checks that config reports unreadable files before changing the wiki.
#[test_case(".wiki/obsidian/plugins/notes/data.json"; "plugin data")]
#[test_case(".obsidian/app.json"; "vault settings")]
#[test_case(".gitattributes"; "attributes")]
fn unreadable_files_stop_setup(path: &str) -> TestResult {
    let sandbox = repository()?;
    let input = sandbox.work().join("wiki").join(path);
    write(&input, "{}")?;
    fs::set_permissions(&input, Permissions::from_mode(0o000))?;
    if fs::File::open(&input).is_ok() {
        return Ok(());
    }
    preflight(&sandbox, &["config"], &os_error(libc::EACCES))
}

/// Checks that both the plugin copy and the JSON reader refuse special files
/// without waiting for a writer.
#[test_case(".wiki/obsidian/plugins/notes/data.json", false ; "plugin FIFO")]
#[test_case(".wiki/obsidian/app.json", false ; "staged FIFO")]
#[test_case(".obsidian/app.json", true ; "vault socket")]
#[test_case(".obsidian/community-plugins.json", false ; "vault FIFO")]
fn special_inputs_do_not_block_config(path: &str, socket: bool) -> TestResult {
    let sandbox = repository()?;
    let input = sandbox.work().join("wiki").join(path);
    fs::create_dir_all(input.parent().expect("input folder"))?;
    if socket {
        // Bind under a short name to stay within the Unix socket path limit.
        let short = sandbox.work().join("s");
        UnixListener::bind(&short)?;
        fs::rename(short, &input)?;
    } else {
        assert!(Command::new("mkfifo").arg(&input).status()?.success());
    }
    preflight(
        &sandbox,
        &["config"],
        &format!("Cannot read {path} (not a regular file)"),
    )
}

/// Checks that a clone cannot redirect a settings read or a plugin write
/// through a symlink in its index.
#[test_case(".wiki/obsidian" ; "stage")]
#[test_case(".wiki/obsidian/app.json" ; "staged settings")]
#[test_case(".wiki/obsidian/plugins" ; "staged plugins")]
#[test_case(".wiki/obsidian/plugins/notes" ; "staged plugin")]
#[test_case(".wiki/obsidian/plugins/notes/sub/data.json" ; "nested private data")]
#[test_case(".obsidian" ; "vault")]
#[test_case(".obsidian/app.json" ; "personal settings")]
#[test_case(".obsidian/community-plugins.json" ; "enabled plugins")]
#[test_case(".obsidian/plugins" ; "vault plugins")]
#[test_case(".obsidian/plugins/wiki-root-links" ; "bundled plugin")]
#[test_case(".obsidian/plugins/obsidian-front-matter-title-plugin" ; "template plugin")]
fn config_rejects_tracked_links(path: &str) -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    let mut target = work.join("victim");
    if path.ends_with(".json") {
        target.push("settings.json");
    }
    let link = wiki.join(path);
    fs::create_dir_all(link.parent().expect("link folder"))?;
    symlink(target, link)?;
    sandbox.git(&wiki, &["add", "--", path])?;
    preflight(
        &sandbox,
        &["config"],
        &format!("{path} is a symlink git tracks.\n{SHARE_HINT}"),
    )
}

/// Checks that local links beside tracked ones work in both directions.
/// A merged output replaces its link and leaves the source alone.
#[test]
fn local_settings_and_plugin_links_are_followed() -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    let source = sandbox.home().join("source");
    let shared = sandbox.home().join("shared");
    let data = source.join("notes/data.json");
    let personal = shared.join("enabled.json");
    write(&data, r#"{"private":true}"#)?;
    write(&personal, r#"["calendar"]"#)?;
    for name in ["gone", "replaced", "kept"] {
        symlink("wiki", work.join(name))?;
    }
    // The index holds an ordinary file where the user has since put a link.
    let enabled = wiki.join(".obsidian/community-plugins.json");
    write(&enabled, "[]")?;
    sandbox.git(&work, &["add", "-A"])?;
    fs::remove_file(work.join("gone"))?;
    fs::remove_file(work.join("replaced"))?;
    fs::write(work.join("replaced"), "local")?;
    fs::remove_file(&enabled)?;
    symlink(&personal, &enabled)?;
    let staged = wiki.join(".wiki/obsidian");
    write(staged.join("community-plugins.json"), r#"["notes"]"#)?;
    symlink(&source, staged.join("plugins"))?;
    symlink(&shared, wiki.join(".obsidian/plugins"))?;

    success(&sandbox, sandbox.command(&["config"]))?;
    assert_eq!(fs::read_link(staged.join("plugins"))?, source);
    assert_eq!(fs::read_link(wiki.join(".obsidian/plugins"))?, shared);
    assert_eq!(
        fs::read(shared.join("notes/data.json"))?,
        br#"{"private":true}"#
    );
    assert!(shared.join("wiki-root-links/main.js").is_file());
    assert!(fs::symlink_metadata(&enabled)?.is_file());
    assert_eq!(
        settings(&enabled)?,
        json!(["calendar", "notes", "wiki-root-links"])
    );
    assert_eq!(fs::read(personal)?, br#"["calendar"]"#);
    Ok(())
}

/// Checks that a tracked link missing from disk no longer blocks setup.
#[test_case(false ; "removed")]
#[test_case(true ; "replaced by a directory")]
fn a_stale_index_entry_does_not_redirect_setup(replaced: bool) -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    let vault = work.join("wiki/.obsidian");
    let victim = work.join("victim");
    symlink(&victim, &vault)?;
    sandbox.git(&work, &["add", "--", "wiki/.obsidian"])?;
    fs::remove_file(&vault)?;
    if replaced {
        fs::create_dir(&vault)?;
    }
    let before = tree(&victim)?;
    success(&sandbox, sandbox.command(&["config"]))?;
    assert!(fs::symlink_metadata(&vault)?.is_dir());
    assert!(vault.join("plugins/wiki-root-links/main.js").is_file());
    assert_eq!(tree(&victim)?, before);
    Ok(())
}

/// Checks that a repository needs to confirm a vault link's status
/// only when it lies inside the Git discovery ceiling.
#[test]
fn a_repository_above_the_ceiling_does_not_control_the_vault() -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    let shared = sandbox.home().join("shared");
    fs::create_dir(&shared)?;
    symlink(&shared, work.join("wiki/.obsidian"))?;
    sandbox.git(&work, &["add", "--", "wiki/.obsidian"])?;
    let config = || {
        let mut command = sandbox.command(&["config", "--path", "wiki"]);
        command.env("PATH", sandbox.home());
        command
    };
    sandbox.assert_refused(
        config(),
        &[".obsidian is a symlink, and git could not tell whether it is tracked (git was not found)"],
    )?;
    let mut command = config();
    command.env("GIT_CEILING_DIRECTORIES", &work);
    success(&sandbox, command)?;
    assert!(shared.join("plugins/wiki-root-links/main.js").is_file());
    Ok(())
}

/// Checks that an independently cloned vault and a submodule can each own
/// a tracked link the wiki repository does not list.
#[test_case(false ; "nested clone")]
#[test_case(true ; "submodule")]
fn the_vault_repository_can_track_the_plugin_link(submodule: bool) -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    let vault = sandbox.home().join("vault");
    fs::create_dir(&vault)?;
    sandbox.git(&vault, &["init", "-q"])?;
    symlink(work.join("victim"), vault.join("plugins"))?;
    commit(&sandbox, &vault)?;
    let url = vault.to_str().expect("temporary URL");
    if submodule {
        sandbox.git(
            &work,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "--quiet",
                "add",
                url,
                "wiki/.obsidian",
            ],
        )?;
    } else {
        sandbox.git(&work, &["clone", "-q", url, "wiki/.obsidian"])?;
    }
    preflight(
        &sandbox,
        &["config"],
        ".obsidian/plugins is a symlink git tracks",
    )
}

/// Checks that a sibling checkout cannot hide a vault link when two submodules
/// share one Git directory on a case-folding volume.
#[test]
fn a_sibling_submodule_cannot_hide_a_link() -> TestResult {
    let sandbox = Sandbox::new()?;
    let vault = sandbox.home().join("vault");
    fs::create_dir(&vault)?;
    sandbox.git(&vault, &["init", "-q", "-b", "main"])?;
    fs::write(vault.join("app.json"), "{}")?;
    commit(&sandbox, &vault)?;
    let plain = sandbox.git(&vault, &["rev-parse", "HEAD"])?;
    symlink("../../../victim", vault.join("plugins"))?;
    commit(&sandbox, &vault)?;
    let linked = sandbox.git(&vault, &["rev-parse", "HEAD"])?;

    let upstream = sandbox.home().join("upstream");
    write(upstream.join("wiki/.wiki/settings.json"), "{}")?;
    sandbox.git(&upstream, &["init", "-q", "-b", "main"])?;
    let url = vault.display();
    fs::write(
        upstream.join(".gitmodules"),
        format!(
            "[submodule \"vault\"]\n\tpath = wiki/.obsidian\n\turl = {url}\n\
             [submodule \"VAULT\"]\n\tpath = zz-other\n\turl = {url}\n"
        ),
    )?;
    sandbox.git(&upstream, &["add", "-A"])?;
    for (path, head) in [("wiki/.obsidian", linked), ("zz-other", plain)] {
        let entry = format!("160000,{head},{path}");
        sandbox.git(&upstream, &["update-index", "--add", "--cacheinfo", &entry])?;
    }
    sandbox.git(&upstream, &["commit", "-q", "-m", "wiki"])?;
    fs::create_dir(sandbox.work().join("victim"))?;
    sandbox.git(
        &sandbox.work(),
        &[
            "-c",
            "protocol.file.allow=always",
            "clone",
            "-q",
            "--recurse-submodules",
            upstream.to_str().expect("temporary URL"),
            "clone",
        ],
    )?;
    let reason = if sandbox.home().join("VAULT").is_dir() {
        "git names a different working tree"
    } else {
        ".obsidian/plugins is a symlink git tracks"
    };
    preflight(&sandbox, &["config", "--path", "clone/wiki"], reason)
}

/// Checks that Git never runs a monitor configured in bare repository files
/// committed beside a vault link, even on Git without bare repository checks.
#[test_case(false ; "current Git")]
#[test_case(true ; "Git ignoring safe.bareRepository")]
fn a_decoy_repository_cannot_decide_whether_a_link_is_tracked(old_git: bool) -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    let vault = work.join("wiki/.obsidian");
    let monitor = sandbox.home().join("monitor");
    executable(&monitor, "echo ran >> \"$HOME/marker\"")?;
    write(vault.join("HEAD"), "ref: refs/heads/main\n")?;
    fs::write(
        vault.join("config"),
        format!(
            "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = .\n\tfsmonitor = {}\n",
            monitor.display()
        ),
    )?;
    for name in ["objects", "refs"] {
        write(vault.join(name).join("keep"), "")?;
    }
    sandbox.git(&work, &["add", "-A"])?;
    let bin = if old_git {
        let bin = sandbox.home().join("bin");
        fs::create_dir(&bin)?;
        let script = r#"option=
for arg; do
    shift
    if [ "$arg" = -c ]; then option=-c; continue; fi
    if [ -n "$option" ]; then
        option=
        [ "$arg" = safe.bareRepository=explicit ] && continue
        set -- "$@" -c
    fi
    set -- "$@" "$arg"
done"#;
        executable(
            &bin.join("git"),
            &format!("{script}\nexec '{}' \"$@\"", real_git()?.display()),
        )?;
        Some(bin)
    } else {
        None
    };
    let config = || {
        let mut command = sandbox.command(&["config"]);
        if let Some(bin) = &bin {
            command.env("PATH", bin);
        }
        command
    };

    let shared = sandbox.home().join("shared");
    fs::create_dir(&shared)?;
    symlink(&shared, vault.join("plugins"))?;
    success(&sandbox, config())?;
    assert!(shared.join("wiki-root-links/main.js").is_file());
    assert!(!sandbox.home().join("marker").exists());

    sandbox.git(&work, &["add", "--", "wiki/.obsidian/plugins"])?;
    fs::remove_file(shared.join("wiki-root-links/main.js"))?;
    sandbox.assert_refused(config(), &[".obsidian/plugins is a symlink git tracks"])
}

/// Checks that a bare parent with a linked worktree permits local sharing,
/// while an invalid parent repository prevents a reliable link check.
#[test_case(true ; "bare clone with a worktree")]
#[test_case(false ; "an empty Git directory around an ordinary clone")]
fn a_vault_below_a_second_git_directory(bare: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let upstream = sandbox.home().join("upstream");
    write(upstream.join("wiki/.wiki/settings.json"), "{}")?;
    sandbox.git(&upstream, &["init", "-q", "-b", "main"])?;
    commit(&sandbox, &upstream)?;
    let url = upstream.to_str().expect("temporary URL");
    let project = sandbox.work().join("project");
    fs::create_dir(&project)?;
    let wiki = if bare {
        sandbox.git(&project, &["clone", "-q", "--bare", url, ".bare"])?;
        fs::write(project.join(".git"), "gitdir: ./.bare\n")?;
        sandbox.git(&project, &["worktree", "add", "-q", "main", "main"])?;
        "project/main/wiki"
    } else {
        fs::create_dir(project.join(".git"))?;
        sandbox.git(&project, &["clone", "-q", url, "work/repo"])?;
        "project/work/repo/wiki"
    };
    let shared = sandbox.home().join("shared");
    fs::create_dir(&shared)?;
    symlink(&shared, sandbox.work().join(wiki).join(".obsidian"))?;
    let command = sandbox.command(&["config", "--path", wiki]);
    if bare {
        success(&sandbox, command)?;
        assert!(shared.join("plugins/wiki-root-links/main.js").is_file());
    } else {
        sandbox.assert_refused(
            command,
            &["git could not tell whether it is tracked (fatal: not a git repository"],
        )?;
    }
    Ok(())
}

/// Checks that a different spelling in the index cannot hide a tracked link
/// on a case-folding volume.
#[cfg(target_os = "macos")]
#[test_case("wiki/.OBSIDIAN" ; "uppercase")]
#[test_case("wiki/.ob\u{17f}idian" ; "long s")]
#[test_case("Wiki/.obsidian" ; "parent directory")]
fn the_volume_decides_which_vault_names_alias(indexed: &str) -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    let target = work.join("victim");
    symlink(&target, work.join("wiki/.obsidian"))?;
    if !work.join(indexed).try_exists()? {
        return Ok(());
    }
    index_link(&sandbox, &target, indexed)?;
    preflight(&sandbox, &["config"], ".obsidian is a symlink git tracks")
}

/// Checks that a submodule with no link cannot conceal a link the outer
/// repository tracks in the same folder under another spelling.
#[cfg(target_os = "macos")]
#[test]
fn the_parent_repository_can_track_a_link_inside_a_submodule() -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    if !work.join("Wiki").is_dir() {
        return Ok(());
    }
    let vault = sandbox.home().join("vault");
    write(vault.join("app.json"), "{}")?;
    sandbox.git(&vault, &["init", "-q"])?;
    commit(&sandbox, &vault)?;
    let url = vault.to_str().expect("temporary URL");
    sandbox.git(
        &work,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            url,
            "wiki/.obsidian",
        ],
    )?;
    let victim = work.join("victim");
    symlink(&victim, work.join("wiki/.obsidian/plugins"))?;
    index_link(&sandbox, &victim, "wiki/.OBSIDIAN/plugins")?;
    preflight(
        &sandbox,
        &["config"],
        ".obsidian/plugins is a symlink git tracks",
    )
}

/// Stages a link under a spelling that an ordinary Git add would fold.
#[cfg(target_os = "macos")]
fn index_link(sandbox: &Sandbox, target: &Path, name: &str) -> TestResult {
    let blob = sandbox.home().join("link");
    fs::write(&blob, target.as_os_str().as_bytes())?;
    let path = blob.to_str().expect("temporary file");
    let hash = sandbox.git(&sandbox.work(), &["hash-object", "-w", path])?;
    let entry = format!("120000,{hash},{name}");
    sandbox.git(
        &sandbox.work(),
        &["update-index", "--add", "--cacheinfo", &entry],
    )?;
    Ok(())
}

/// Checks that a clone's tracked vault link is still refused when the wiki
/// is checked out across a mount point.
#[cfg(target_os = "macos")]
#[test]
fn a_mount_inside_a_clone_does_not_hide_its_index() -> TestResult {
    let sandbox = repository()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    let victim = work.join("victim");
    symlink(&victim, wiki.join(".obsidian"))?;
    commit(&sandbox, &work)?;
    let before = tree(&victim)?;
    let image = sandbox.home().join("volume.dmg");
    // Mount a single device so teardown need not eject a separate APFS container.
    let made = Command::new("hdiutil")
        .args(["create", "-size", "20m", "-fs", "HFS+"])
        .args(["-layout", "NONE", "-nospotlight"])
        .arg(&image)
        .status()?;
    anyhow::ensure!(made.success(), "hdiutil should make a disk image");
    fs::rename(&wiki, sandbox.home().join("original"))?;
    fs::create_dir(&wiki)?;
    let attached = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-mountpoint"])
        .arg(&wiki)
        .arg(&image)
        .status()?;
    anyhow::ensure!(attached.success(), "hdiutil should attach the image");
    let run = sandbox
        .git(&work, &["checkout", "-q", "--", "wiki"])
        .and_then(|_| sandbox.observe(sandbox.command(&["config", "--path", "wiki"])));
    let detached = Command::new("hdiutil")
        .args(["detach", "-force"])
        .arg(&wiki)
        .status()?;
    anyhow::ensure!(detached.success(), "hdiutil should detach the image");
    let output = run?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    assert!(
        output.stderr.contains(".obsidian is a symlink git tracks"),
        "{output}"
    );
    assert_eq!(tree(&victim)?, before);
    Ok(())
}

/// Creates a declared wiki without a vault and a private file beside it.
fn repository() -> TestResult<Sandbox> {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    write(work.join("wiki/.wiki/settings.json"), "{}")?;
    fs::write(work.join("wiki/_index.md"), "# Notes\n")?;
    write(work.join("victim/settings.json"), r#"{"key":"private"}"#)?;
    Ok(sandbox)
}

/// Commits all files in a temporary checkout.
fn commit(sandbox: &Sandbox, root: &Path) -> TestResult {
    sandbox.git(root, &["add", "-A"])?;
    sandbox.git(root, &["commit", "-q", "-m", "fixture"])?;
    Ok(())
}

/// Writes the given bytes below any missing folders.
fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> TestResult {
    let path = path.as_ref();
    fs::create_dir_all(path.parent().expect("fixture folder"))?;
    fs::write(path, bytes)?;
    Ok(())
}

/// Reads the settings as a JSON value.
fn settings(path: impl AsRef<Path>) -> TestResult<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

/// Returns the access bits of a file or folder.
fn mode(path: &Path) -> TestResult<u32> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o7777)
}

/// Creates an executable script with the given body.
fn executable(path: &Path, script: &str) -> TestResult {
    fs::write(path, format!("#!/bin/sh\n{script}\n"))?;
    fs::set_permissions(path, Permissions::from_mode(0o755))?;
    Ok(())
}

/// Supplies real Git and a recording curl, or no curl, in an isolated PATH.
fn curl(sandbox: &Sandbox, script: Option<&str>) -> TestResult<PathBuf> {
    let bin = sandbox.home().join("bin");
    fs::create_dir(&bin)?;
    symlink(real_git()?, bin.join("git"))?;
    if let Some(script) = script {
        executable(
            &bin.join("curl"),
            &format!("printf '%s\\n' \"$@\" >> \"$HOME/downloaded\"\n{script}"),
        )?;
    }
    Ok(bin)
}

/// Checks the status and data stream of a successful setup and returns its notices.
fn success(sandbox: &Sandbox, command: Command) -> TestResult<String> {
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    Ok(output.stderr)
}

/// Checks an online setup with a recording curl so any early download is visible.
fn preflight(sandbox: &Sandbox, args: &[&str], error: &str) -> TestResult {
    let mut command = sandbox.command(args);
    command
        .env("PATH", curl(sandbox, Some("exit 1"))?)
        .env("OFFLINE_MODE", "false");
    sandbox.assert_refused(command, &[error])
}
