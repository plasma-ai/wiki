//! Tests for the Obsidian integration: the merge of a staged file into the
//! vault's, the reading of `OFFLINE_MODE`, and an install into a vault that
//! holds a user's own settings.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::path::PathBuf;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Run;
use wiki_core::asset;
use wiki_core::notice::Notice;
use wiki_core::obsidian;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;

use crate::support;
use crate::support::TestResult;

/// The warning of a run that downloads nothing, as `OFFLINE_MODE` asks.
const OFFLINE_WARNING: &str = "Skipped obsidian-front-matter-title-plugin download \
    (OFFLINE_MODE). Re-run `wiki config` online to finish setup.";

/// Checks that an array takes each staged item it lacks, as Python's `in`
/// compares them, numbers by value, NaN as itself and objects whatever
/// their order; that an object is merged key by key, a staged value winning
/// and a new key last; and that two values of other kinds are refused, as
/// v1 names them.
#[test_case(
    r#"[1.0, 1, {"k": 1.0, "j": 2}, "y"]"#,
    r#"[1, true, "x", {"j": 2, "k": 1}, 0.5, null]"#,
    Ok(r#"[1.0, 1, {"k": 1.0, "j": 2}, "y", "x", 0.5, null]"#) ;
    "arrays"
)]
#[test_case(
    r#"{"a": {"y": 2, "z": 3}, "c": null}"#,
    r#"{"a": {"x": 1, "y": [1]}, "b": "s", "c": {"n": 1}}"#,
    Ok(r#"{"a": {"y": [1], "z": 3, "x": 1}, "c": {"n": 1}, "b": "s"}"#) ;
    "objects"
)]
#[test_case(
    "[null, [1, 2]]",
    "[null, [1, 2], [2]]",
    Ok("[null, [1, 2], [2]]") ;
    "arrays of null and arrays"
)]
#[test_case("[NaN, 1]", "[NaN]", Ok("[NaN, 1]") ; "NaN")]
#[test_case("[[NaN]]", "[[NaN], 2]", Ok("[[NaN], 2]") ; "NaN in an array")]
#[test_case(
    r#"[{"a": NaN}]"#,
    r#"[{"a": NaN}, NaN]"#,
    Ok(r#"[{"a": NaN}, NaN]"#) ;
    "NaN in an object"
)]
#[test_case(
    "[1]",
    r#"{"a": 1}"#,
    Err("Cannot merge dict into list: .obsidian/app.json") ;
    "an object into an array"
)]
#[test_case("true", "[1]", Err("Cannot merge list into bool: .obsidian/app.json") ; "into a bool")]
#[test_case("1", "[1]", Err("Cannot merge list into int: .obsidian/app.json") ; "into an int")]
#[test_case("1.5", "[1]", Err("Cannot merge list into float: .obsidian/app.json") ; "into a float")]
#[test_case(r#""s""#, "[1]", Err("Cannot merge list into str: .obsidian/app.json") ; "into a str")]
#[test_case(
    "null",
    "[1]",
    Err("Cannot merge list into NoneType: .obsidian/app.json") ;
    "an array into null"
)]
fn a_staged_file_merges_into_the_vaults(
    target: &str,
    source: &str,
    merged: Result<&str, &str>,
) -> TestResult {
    let target = json::loads(target)?;
    let source = json::loads(source)?;
    let answer = obsidian::merge_settings(&target, &source, "app.json")
        .map(|value| json::dumps(&value, DumpOptions::default()))
        .map_err(|error| error.to_string());
    assert_eq!(answer.as_deref().map_err(String::as_str), merged);
    Ok(())
}

/// Checks that `OFFLINE_MODE` reads `true` and `false` in any case and with
/// white space about them, a missing or empty value as `false`, and refuses
/// any other value in v1's words.
#[test_case(None, Ok(false) ; "missing")]
#[test_case(Some(""), Ok(false) ; "empty")]
#[test_case(Some(" TRUE\n"), Ok(true) ; "true with white space")]
#[test_case(Some("False"), Ok(false) ; "false")]
#[test_case(Some("1"), Err("OFFLINE_MODE must be \"true\" or \"false\", got '1'.") ; "a number")]
fn offline_mode_reads_true_or_false(value: Option<&str>, offline: Result<bool, &str>) {
    let answer = obsidian::is_offline(value.map(OsStr::new)).map_err(|error| error.to_string());
    assert_eq!(answer, offline.map_err(str::to_owned));
}

/// Checks that a value of `OFFLINE_MODE` that is not UTF-8 is refused, with
/// its bytes shown as Python decodes, strips and lowers them: each byte
/// that does not decode is a lone surrogate, which no strip passes and
/// beside which a capital sigma lowers as at an end of the text.
#[test_case(b"tr\xffue", r"'tr\udcffue'" ; "a byte in the middle")]
#[test_case(b" Ab\xff ", r"'ab\udcff'" ; "white space about it")]
#[test_case(b"\t\xffAB \xffC\n", r"'\udcffab \udcffc'" ; "white space inside")]
#[test_case(b"A\xce\xa3\xff", "'a\u{3c2}\\udcff'" ; "a final sigma")]
#[test_case(b"\xce\xa3\xff\xce\xa3", "'\u{3c3}\\udcff\u{3c3}'" ; "a sigma after a byte")]
fn offline_mode_refuses_a_value_that_is_not_utf8(value: &[u8], shown: &str) {
    let answer = obsidian::is_offline(Some(OsStr::from_bytes(value)));
    assert_eq!(
        answer.map_err(|error| error.to_string()),
        Err(format!(
            "OFFLINE_MODE must be \"true\" or \"false\", got {shown}."
        ))
    );
}

/// Checks that a staged config of the user's own, with no plugin whose code
/// is downloaded, installs with no warning: a staged plugin's folders are
/// copied whole, a file beside the plugins is passed by, and the bundled
/// plugin is enabled and `app.json` seeded in a vault that has neither.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the staged config it builds, and reads what the run wrote"
)]
fn a_staged_config_with_nothing_to_download_installs_without_a_warning() -> TestResult {
    let (_guard, root) = temp_root()?;
    let staged = root.join(".wiki/obsidian/plugins");
    fs::create_dir_all(staged.join("notes/deep"))?;
    fs::write(root.join("_index.md"), "x\n")?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(staged.join("README"), "Not a plugin.\n")?;
    fs::write(staged.join("notes/deep/data.json"), "{\"deep\": 1}\n")?;
    let Run { result, notices } = install(&root, None, OsString::new())?;
    assert_eq!(result?, Vec::<String>::new());
    assert!(notices.is_empty(), "{notices:?}");
    let vault = root.join(".obsidian");
    assert_eq!(
        fs::read_to_string(vault.join("plugins/notes/deep/data.json"))?,
        "{\"deep\": 1}\n"
    );
    assert!(!vault.join("plugins/README").exists());
    assert_eq!(
        fs::read_to_string(vault.join("community-plugins.json"))?,
        "[\n  \"wiki-root-links\"\n]\n"
    );
    assert!(fs::read_to_string(vault.join("app.json"))?.contains("newLinkFormat"));
    // A staged config with no plugins folder installs the same way.
    fs::remove_dir_all(&staged)?;
    let Run { result, .. } = install(&root, None, OsString::new())?;
    assert_eq!(result?, Vec::<String>::new());
    Ok(())
}

/// Checks that a file the install cannot read, merge or write is refused,
/// naming it as v1 does: a staged or vault JSON file that is not UTF-8, a
/// vault `app.json` that is no object, a vault list of enabled plugins that
/// is no JSON or not UTF-8, which with no staged list is first read where
/// the bundled plugins are enabled, and a file whose place a folder holds.
/// A refusal that names the temporary file of a write, whose name is
/// random, is held to its words up to that name, where a `*` stands.
#[test_case(
    ".wiki/obsidian/app.json",
    Some(b"{\xff}\n"),
    "Malformed JSON in .wiki/obsidian/app.json: not valid UTF-8 at byte 1" ;
    "a staged file not UTF-8"
)]
#[test_case(
    ".obsidian/app.json",
    Some(b"{\xff}\n"),
    "Malformed JSON in .obsidian/app.json: not valid UTF-8 at byte 1" ;
    "a vault file not UTF-8"
)]
#[test_case(
    ".obsidian/app.json",
    Some(b"[]\n"),
    "Cannot merge dict into list: .obsidian/app.json" ;
    "a vault app.json no object"
)]
#[test_case(
    ".obsidian/community-plugins.json",
    Some(br#"[ "a", ]"#),
    "Malformed JSON in .obsidian/community-plugins.json: Illegal trailing comma before end of array: line 1 column 6 (char 5)" ;
    "a vault list of enabled plugins no JSON"
)]
#[test_case(
    ".obsidian/community-plugins.json",
    Some(b"[\"\xff\xfe\"]"),
    "Malformed JSON in .obsidian/community-plugins.json: not valid UTF-8 at byte 2" ;
    "a vault list of enabled plugins not UTF-8"
)]
#[test_case(
    ".obsidian/app.json",
    None,
    "Cannot read .obsidian/app.json (not a regular file)." ;
    "a vault file a folder"
)]
#[test_case(
    ".obsidian/plugins/notes/data.json",
    None,
    "[Errno 21] Is a directory: '[ROOT]/.obsidian/plugins/notes/.data.json.*" ;
    "a plugin file a folder"
)]
fn a_file_the_install_cannot_take_is_named(
    broken: &str,
    contents: Option<&[u8]>,
    refusal: &str,
) -> TestResult {
    let (_guard, root) = temp_root()?;
    broken_vault(&root, broken, contents)?;
    let Run { result, .. } = install(&root, None, OsString::new())?;
    let shown = root
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("root should be text"))?;
    let refused = result
        .err()
        .map(|error| error.to_string().replace(shown, "[ROOT]"))
        .ok_or_else(|| anyhow::anyhow!("{broken} should be refused"))?;
    let named = match refusal.strip_suffix('*') {
        Some(start) => refused.starts_with(start),
        None => refused == refusal,
    };
    assert!(named, "{refused}");
    Ok(())
}

/// Checks that an install into a vault that holds a user's own settings
/// keeps what v1 keeps and writes what v1 writes: the settings file is
/// restored with its notice, the staged config seeded at the modes a new
/// file and folder take, a staged plugin's settings copied over the vault's
/// file, which keeps its mode, the bundled
/// plugin written and enabled after the plugins the vault enables, and a
/// new-link format the user chose kept; and that a second run changes
/// nothing.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the vault it builds, and reads what the run wrote"
)]
fn an_install_keeps_the_users_own_settings() -> TestResult {
    let (_guard, root) = temp_root()?;
    let vault = root.join(".obsidian");
    let plugin = vault.join("plugins/obsidian-front-matter-title-plugin");
    fs::create_dir_all(&plugin)?;
    fs::write(root.join("_index.md"), "x\n")?;
    fs::write(
        vault.join("app.json"),
        "{\"newLinkFormat\": \"shortest\", \"spellcheck\": true}\n",
    )?;
    fs::write(vault.join("community-plugins.json"), "[\"calendar\"]\n")?;
    fs::write(plugin.join("data.json"), "{\"user\": 1}\n")?;
    fs::set_permissions(plugin.join("data.json"), fs::Permissions::from_mode(0o600))?;
    // A new file and folder take the modes the umask leaves them.
    fs::write(root.join("new file"), "")?;
    fs::create_dir(root.join("new folder"))?;
    let (file_mode, folder_mode) = (
        mode(&root.join("new file"))?,
        mode(&root.join("new folder"))?,
    );

    let Run { result, notices } = install(&root, Some("true"), support::path())?;
    assert_eq!(result?, [OFFLINE_WARNING]);
    assert_eq!(
        notices,
        [Notice::SettingsRestore {
            path: ".wiki/settings.json".to_owned()
        }]
    );
    assert_eq!(
        fs::read_to_string(root.join(".wiki/settings.json"))?,
        "{}\n"
    );
    let staged_plugins = root.join(".wiki/obsidian/plugins");
    assert_eq!(mode(&root.join(".wiki/obsidian"))?, folder_mode);
    assert_eq!(
        mode(&staged_plugins.join("obsidian-front-matter-title-plugin/data.json"))?,
        file_mode
    );
    assert_eq!(mode(&plugin.join("data.json"))?, 0o600);
    assert_eq!(
        fs::read(plugin.join("data.json"))?,
        fs::read(staged_plugins.join("obsidian-front-matter-title-plugin/data.json"))?
    );
    for name in ["main.js", "manifest.json"] {
        let bundled = asset::PLUGINS
            .get_file(format!("wiki-root-links/{name}"))
            .map(|file| file.contents().to_vec());
        assert_eq!(
            Some(fs::read(vault.join("plugins/wiki-root-links").join(name))?),
            bundled
        );
    }
    assert_eq!(
        fs::read_to_string(vault.join("community-plugins.json"))?,
        "[\n  \"calendar\",\n  \"obsidian-front-matter-title-plugin\",\n  \"wiki-root-links\"\n]\n"
    );
    assert_eq!(
        fs::read_to_string(vault.join("app.json"))?,
        "{\"newLinkFormat\": \"shortest\", \"spellcheck\": true}\n"
    );

    let before = read_tree(&root)?;
    let Run { result, notices } = install(&root, Some("true"), support::path())?;
    assert_eq!(result?, [OFFLINE_WARNING]);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(read_tree(&root)?, before);
    Ok(())
}

/// Checks that a dot-named entry of the staged config is neither read nor
/// copied, as v1 passes it over: macOS keeps a `._<name>` AppleDouble file
/// of binary metadata beside each file on an exFAT or SMB volume, and one
/// beside `community-plugins.json` is no JSON, one beside a plugin's folder
/// no plugin.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the staged config it builds"
)]
fn a_dot_named_entry_of_the_staged_config_is_passed_over() -> TestResult {
    let (_guard, root) = temp_root()?;
    let staged = root.join(".wiki/obsidian");
    fs::create_dir_all(staged.join("plugins/notes"))?;
    fs::create_dir_all(staged.join("plugins/.hidden"))?;
    fs::write(root.join("_index.md"), "x\n")?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(staged.join("plugins/notes/data.json"), "{}\n")?;
    fs::write(staged.join("plugins/.hidden/data.json"), "{}\n")?;
    let appledouble = b"\x00\x05\x16\x07\x00\x02\x00\x00Mac OS X\xff";
    for name in [
        "._community-plugins.json",
        "plugins/._notes",
        "plugins/notes/._data.json",
        "plugins/notes/.DS_Store",
    ] {
        fs::write(staged.join(name), appledouble)?;
    }
    let Run { result, .. } = install(&root, None, OsString::new())?;
    assert_eq!(result?, Vec::<String>::new());
    let names = |folder: &str| -> TestResult<Vec<OsString>> {
        let mut names = fs::read_dir(root.join(folder))?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<Vec<_>, _>>()?;
        names.sort();
        Ok(names)
    };
    assert_eq!(
        names(".obsidian")?,
        ["app.json", "community-plugins.json", "plugins"]
    );
    assert_eq!(names(".obsidian/plugins")?, ["notes", "wiki-root-links"]);
    assert_eq!(names(".obsidian/plugins/notes")?, ["data.json"]);
    Ok(())
}

/// Checks that a file of the staged config or the vault that the install
/// reads and that is a FIFO or a socket is refused, never read, in v1's
/// words: a read of a FIFO waits for a writer, and a socket's open fails.
#[test_case(".wiki/obsidian/plugins/notes/data.json", "fifo" ; "a staged plugin's file")]
#[test_case(".wiki/obsidian/app.json", "fifo" ; "a staged JSON file")]
#[test_case(".obsidian/app.json", "fifo" ; "the vault's app settings")]
#[test_case(".obsidian/community-plugins.json", "fifo" ; "the vault's list of plugins")]
#[test_case(".wiki/obsidian/app.json", "socket" ; "a staged JSON file a socket")]
#[test_case(".obsidian/app.json", "socket" ; "the vault's app settings a socket")]
#[test_case(".obsidian/community-plugins.json", "socket" ; "the vault's list of plugins a socket")]
fn a_file_that_is_no_regular_file_is_refused(odd: &str, kind: &str) -> TestResult {
    let (_guard, root) = temp_root()?;
    odd_config(&root, odd, kind)?;
    let Run { result, .. } = install(&root, None, OsString::new())?;
    assert_eq!(
        result.map_err(|error| error.to_string()),
        Err(format!("Cannot read {odd} (not a regular file)."))
    );
    if odd.starts_with(".wiki/obsidian/plugins/") {
        assert!(!root.join(".obsidian/plugins/notes/data.json").exists());
    }
    Ok(())
}

/// Builds a wiki at `root` whose staged config holds a plugin `notes`, with
/// an empty vault, and puts a file of the kind `kind`, a FIFO or a socket,
/// at `odd`, below `root`. The socket is bound at a short path and moved
/// into place, as a socket's path has a length limit.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the staged config it builds"
)]
fn odd_config(root: &Path, odd: &str, kind: &str) -> TestResult {
    fs::create_dir_all(root.join(".wiki/obsidian/plugins/notes"))?;
    fs::create_dir_all(root.join(".obsidian"))?;
    fs::write(root.join("_index.md"), "x\n")?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    let plugin = ".wiki/obsidian/plugins/notes/data.json";
    if odd != plugin {
        fs::write(root.join(plugin), "{}\n")?;
    }
    if kind == "fifo" {
        return support::fifo(&root.join(odd));
    }
    UnixListener::bind(root.join("socket"))?;
    fs::rename(root.join("socket"), root.join(odd))?;
    Ok(())
}

/// Checks that the new-link format is seeded only where the vault holds
/// none: a format the user chose stays as it is, and so does one the staged
/// `app.json` carries, which the install writes into the vault before the
/// seed looks; and that a second run changes nothing.
#[test_case(None, None, "{\n  \"newLinkFormat\": \"absolute\"\n}\n" ; "no app.json")]
#[test_case(
    Some(r#"{"existing": 1}"#),
    None,
    "{\n  \"existing\": 1,\n  \"newLinkFormat\": \"absolute\"\n}\n" ;
    "an app.json with no format"
)]
#[test_case(
    Some(r#"{"newLinkFormat": "relative"}"#),
    None,
    r#"{"newLinkFormat": "relative"}"# ;
    "a format the user chose"
)]
#[test_case(
    None,
    Some("{\n  \"newLinkFormat\": \"relative\"\n}\n"),
    "{\n  \"newLinkFormat\": \"relative\"\n}\n" ;
    "a format the staged app.json carries"
)]
fn the_new_link_format_is_seeded_once(
    app: Option<&str>,
    staged: Option<&str>,
    seeded: &str,
) -> TestResult {
    let (_guard, root) = temp_root()?;
    let vault = link_format_vault(&root, app, staged)?;
    for _ in 0..2 {
        let Run { result, .. } = install(&root, Some("true"), OsString::new())?;
        result?;
        assert_eq!(fs::read(&vault)?, seeded.as_bytes());
    }
    Ok(())
}

/// Checks that a download that cannot run, with no `curl` to run, and one
/// whose asset is not the pinned one, each leave a warning that says why
/// and write no plugin code, where the rest of the install is written.
#[test_case(None, "Could not download obsidian-front-matter-title-plugin (" ; "no curl")]
#[test_case(
    Some("echo 'curl: (7) Failed to connect' >&2; exit 7"),
    "Could not download obsidian-front-matter-title-plugin (curl: (7) Failed to connect). Re-run" ;
    "a fetch that fails"
)]
#[test_case(
    Some("printf 'not the release'"),
    "Refused obsidian-front-matter-title-plugin: main.js digest " ;
    "a changed asset"
)]
fn a_failed_download_writes_no_plugin_code(curl: Option<&str>, warning: &str) -> TestResult {
    let (_guard, root) = temp_root()?;
    let bin = root.join("bin");
    fs::create_dir(&bin)?;
    stand_in(&root, &bin, curl)?;
    let Run { result, .. } = install(&root, None, bin.into_os_string())?;
    let warnings = result?;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with(warning), "{warnings:?}");
    let plugin = root.join(".obsidian/plugins/obsidian-front-matter-title-plugin");
    assert!(plugin.join("data.json").is_file());
    assert!(!plugin.join("main.js").exists());
    assert!(!plugin.join("manifest.json").exists());
    assert!(
        root.join(".obsidian/plugins/wiki-root-links/main.js")
            .is_file()
    );
    Ok(())
}

/// Writes a wiki at `root` whose staged plugin `notes` holds a settings
/// file, with `contents` at `broken`, or a folder there where it is `None`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the vault it builds"
)]
fn broken_vault(root: &Path, broken: &str, contents: Option<&[u8]>) -> TestResult {
    let staged = root.join(".wiki/obsidian/plugins/notes");
    fs::create_dir_all(&staged)?;
    fs::create_dir(root.join(".obsidian"))?;
    fs::write(root.join("_index.md"), "x\n")?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(staged.join("data.json"), "{}\n")?;
    match contents {
        Some(contents) => fs::write(root.join(broken), contents)?,
        None => fs::create_dir_all(root.join(broken))?,
    }
    Ok(())
}

/// Writes a wiki at `root` whose staged config is the template's, with
/// `staged` its `app.json` and `app` the vault's where each is given, and
/// returns the path of the vault's `app.json`.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the vault it builds"
)]
fn link_format_vault(root: &Path, app: Option<&str>, staged: Option<&str>) -> TestResult<PathBuf> {
    fs::create_dir(root.join(".wiki"))?;
    fs::write(root.join("_index.md"), "x\n")?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    obsidian::seed_template(root, support::running())?;
    let vault = root.join(".obsidian/app.json");
    if let Some(app) = app {
        fs::create_dir(root.join(".obsidian"))?;
        fs::write(&vault, app)?;
    }
    if let Some(staged) = staged {
        fs::write(root.join(".wiki/obsidian/app.json"), staged)?;
    }
    Ok(vault)
}

/// Writes a root index into the wiki at `root`, and a stand-in `curl` that
/// runs the shell `script` into the folder `bin`, where one is given.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a stand-in curl and the wiki it builds"
)]
fn stand_in(root: &Path, bin: &Path, script: Option<&str>) -> TestResult {
    fs::write(root.join("_index.md"), "x\n")?;
    if let Some(script) = script {
        let program = bin.join("curl");
        fs::write(&program, format!("#!/bin/sh\n{script}\n"))?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// Runs an install into the wiki at `root`, with `offline` the value of
/// `OFFLINE_MODE` and `curl` found on `path`.
fn install(
    root: &Path,
    offline: Option<&str>,
    path: OsString,
) -> TestResult<Run<Vec<String>, obsidian::ConfigError>> {
    let env = [(OsString::from("PATH"), path)];
    Ok(obsidian::update_config(
        &support::git(),
        root,
        offline.map(OsStr::new),
        &env,
        support::running(),
    ))
}

/// Returns the mode of the file or folder `path`.
fn mode(path: &Path) -> TestResult<u32> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o7777)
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

/// Returns each file below `root`, with its mode and bytes.
fn read_tree(root: &Path) -> TestResult<Vec<(PathBuf, u32, Vec<u8>)>> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push((path.clone(), mode(&path)?, fs::read(&path)?));
            }
        }
    }
    files.sort();
    Ok(files)
}
