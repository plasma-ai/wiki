//! Tests for `init` and `config` that v1's tests do not hold: what each
//! prints on each stream and how it exits, on a new folder, on a wiki that
//! stands, and where it refuses, in v1's order, and the modes of the files
//! they write. The comparison with v1 on
//! written trees holds the bytes of every file they write.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::fs::Permissions;
use std::os::unix;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use insta::assert_snapshot;
use test_case::test_case;

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;

/// The hint of the refusal of a symlink git tracks.
const SHARE_HINT: &str = "share a folder or file through a symlink git does not track";

/// Checks that `init` makes the wiki at `wiki` in the working folder, names
/// it, and warns that it downloaded no plugin, all on stderr; that a
/// second run leaves the wiki as it stands and says so; that `--settings`
/// other than what the wiki holds is named as not applied; and that
/// `--quiet` on a wiki that stands prints nothing.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test reads what the run wrote"
)]
fn init_makes_a_wiki_once_and_then_leaves_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let run = |args: &[&str]| {
        let mut command = sandbox.command(args);
        command.env("OFFLINE_MODE", "true");
        sandbox.observe(command)
    };
    assert_snapshot!(run(&["init"])?, @"
    ------- stderr -------
    Initialized wiki at: [ROOT]/work/wiki
    warning: Skipped obsidian-front-matter-title-plugin download (OFFLINE_MODE). Re-run `wiki config` online to finish setup.
    ");
    assert!(
        sandbox
            .work()
            .join("wiki/.obsidian/plugins/wiki-root-links/main.js")
            .is_file()
    );
    let index = fs::read_to_string(sandbox.work().join("wiki/_index.md"))?;
    assert!(index.starts_with("---\nname: work\n"), "{index}");
    assert_snapshot!(run(&["init", "--settings", "{\"lint\": {}}"])?, @"
    ------- stderr -------
    Wiki already initialized at: [ROOT]/work/wiki
    warning: --settings was not applied: init leaves the settings of the wiki at [ROOT]/work/wiki as they are.
    ");
    assert_snapshot!(run(&["init", "--quiet"])?, @"");
    Ok(())
}

/// Checks that `init` refuses, each in v1's words with exit 2 and nothing
/// written: an empty `--path`, `--settings` that is no JSON object, a
/// folder inside a wiki, the home directory, a bad `OFFLINE_MODE`, a
/// name the naming policy refuses, and a working folder that is gone.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn init_refuses_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::create_dir_all(sandbox.work().join("w/.wiki"))?;
    fs::write(sandbox.work().join("w/.wiki/settings.json"), "{}\n")?;
    let run = |args: &[&str], offline: &str| {
        let mut command = sandbox.command(args);
        command.env("OFFLINE_MODE", offline);
        sandbox.observe(command)
    };
    assert_snapshot!(run(&["init", "--path", "", "--settings", "["], "true")?, @"
    ------- stderr -------
    error: Invalid value: --path must not be empty.
    [exit status: 2]
    ");
    assert_snapshot!(run(&["init", "--settings", "{bad"], "true")?, @"
    ------- stderr -------
    error: Invalid value: --settings must be valid JSON (Expecting property name enclosed in double quotes: line 1 column 2 (char 1)).
    [exit status: 2]
    ");
    assert_snapshot!(run(&["init", "--settings", "[1]"], "true")?, @"
    ------- stderr -------
    error: Invalid value: --settings must be a JSON object.
    [exit status: 2]
    ");
    assert_snapshot!(run(&["init", "--path", "w/inner"], "true")?, @"
    ------- stderr -------
    error: Cannot initialize inside the wiki at: [ROOT]/work/w (nested wikis are not supported).
    [exit status: 2]
    ");
    let home = sandbox.home();
    let home = home
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("home should be text"))?;
    assert_snapshot!(run(&["init", "--path", home], "true")?, @"
    ------- stderr -------
    error: Cannot initialize a wiki at the home directory: [ROOT]/home (.wiki/settings.json there is the user-global trust store).
    [exit status: 2]
    ");
    assert_snapshot!(run(&["init"], "maybe")?, @r#"
    ------- stderr -------
    error: OFFLINE_MODE must be "true" or "false", got 'maybe'.
    [exit status: 2]
    "#);
    assert_snapshot!(run(&["init", "a b", "--settings", "{\"naming\": {\"validate\": [\"identifier\"]}}"], "true")?, @"
    ------- stderr -------
    error: Invalid wiki name 'a b': fails the 'identifier' rule
    [exit status: 2]
    ");
    let mut gone = sandbox.shell("mkdir gone && cd gone && rmdir ../gone && exec \"$0\" init");
    gone.env("OFFLINE_MODE", "true");
    assert_snapshot!(sandbox.observe(gone)?, @"
    ------- stderr -------
    error: [Errno 2] No such file or directory
    [exit status: 2]
    ");
    assert!(!sandbox.work().join("wiki").exists());
    assert!(!sandbox.work().join("w/inner").exists());
    Ok(())
}

/// Checks that `config` restores a missing settings file with its notice,
/// warns that it downloaded no plugin, and runs again with no notice; and
/// that it refuses a vault file that is no JSON, naming it.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn config_installs_the_vault_and_names_a_broken_file() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("w");
    fs::create_dir(&root)?;
    fs::write(root.join("_index.md"), "---\nname: w\n---\n\n# w\n\n***\n")?;
    let run = || {
        let mut command = sandbox.command(&["config", "--path", "w"]);
        command.env("OFFLINE_MODE", "true");
        sandbox.observe(command)
    };
    assert_snapshot!(run()?, @"
    ------- stderr -------
    warning: [ROOT]/work/w: .wiki/settings.json missing; restore it from git, or run `wiki update` to recreate it with default settings
    Restored missing .wiki/settings.json ({} -- all defaults)
    warning: Skipped obsidian-front-matter-title-plugin download (OFFLINE_MODE). Re-run `wiki config` online to finish setup.
    ");
    assert_snapshot!(run()?, @"
    ------- stderr -------
    warning: Skipped obsidian-front-matter-title-plugin download (OFFLINE_MODE). Re-run `wiki config` online to finish setup.
    ");
    fs::write(root.join(".obsidian/app.json"), "{oops\n")?;
    assert_snapshot!(run()?, @"
    ------- stderr -------
    error: Malformed JSON in .obsidian/app.json: Expecting property name enclosed in double quotes: line 1 column 2 (char 1)
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that `config` names the one manual step in Obsidian on a terminal
/// alone, as a hint: a pipe and `--quiet` leave it out.
#[test]
fn config_names_the_manual_step_on_a_terminal_alone() -> TestResult {
    let sandbox = Sandbox::new()?;
    let offline = |mut command: Command| -> TestResult<RunOutput> {
        command.env("OFFLINE_MODE", "true");
        sandbox.observe(command)
    };
    let made = offline(sandbox.command(&["init"]))?;
    assert!(made.status.success(), "{made}");
    // With no staged plugin to download, the setup has no warning.
    fs::remove_dir_all(
        sandbox
            .work()
            .join("wiki/.wiki/obsidian/plugins/obsidian-front-matter-title-plugin"),
    )?;
    let hint = "hint: In Obsidian: Settings -> Community plugins -> turn off Restricted Mode";
    let shown = offline(sandbox.terminal(&["config", "--path", "wiki"]))?;
    assert!(shown.status.success(), "{shown}");
    assert!(
        shown.stdout.contains("Updated Obsidian config.") && shown.stdout.contains(hint),
        "{shown}"
    );
    let piped = offline(sandbox.command(&["config", "--path", "wiki"]))?;
    assert_eq!(piped.stderr, "Updated Obsidian config.\n", "{piped}");
    let quiet = offline(sandbox.terminal(&["--quiet", "config", "--path", "wiki"]))?;
    assert!(quiet.status.success(), "{quiet}");
    assert!(!quiet.stdout.contains("hint:"), "{quiet}");
    Ok(())
}

/// Checks that `init` and `config` in a repository whose attributes file
/// git does not track leave the file alone and say so, after the settings
/// a seed holds to no effect; that `config` on a staged config with no
/// plugin to download says it updated the config; and that `--settings`
/// is named as not applied only where the wiki holds other settings, a
/// missing file holding none.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn setup_names_what_it_leaves_alone() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    fs::write(sandbox.work().join(".gitattributes"), "*.txt text\n")?;
    let run = |args: &[&str]| {
        let mut command = sandbox.command(args);
        command.env("OFFLINE_MODE", "true");
        sandbox.observe(command)
    };
    assert_snapshot!(run(&["init", "--quiet", "--settings", "{\"bogus\": 1}"])?, @"
    ------- stderr -------
    warning: .wiki/settings.json: unknown key 'bogus' (ignored)
    warning: Skipping [ROOT]/work/.gitattributes: it has uncommitted changes, so wiki did not add '**/_index.md merge=wiki'; commit the file, then run `wiki config`
    warning: Skipped obsidian-front-matter-title-plugin download (OFFLINE_MODE). Re-run `wiki config` online to finish setup.
    ");
    let wiki = sandbox.work().join("wiki");
    fs::remove_dir_all(wiki.join(".wiki/obsidian/plugins/obsidian-front-matter-title-plugin"))?;
    assert_snapshot!(run(&["config", "--path", "wiki"])?, @"
    ------- stderr -------
    Updated Obsidian config.
    warning: Skipping [ROOT]/work/.gitattributes: it has uncommitted changes, so wiki did not add '**/_index.md merge=wiki'; commit the file, then run `wiki config`
    ");
    assert_snapshot!(run(&["init", "--quiet", "--settings", "{\"bogus\": 1}"])?, @"");
    fs::remove_file(wiki.join(".wiki/settings.json"))?;
    assert_snapshot!(run(&["init", "--quiet", "--settings", "{}"])?, @"
    ------- stderr -------
    warning: --settings was not applied: init leaves the settings of the wiki at [ROOT]/work/wiki as they are.
    ");
    Ok(())
}

/// Checks that the Obsidian template `init` seeds and the plugin settings it
/// copies into the vault take the modes an ordinary create gives a new file
/// and folder under the umask, as v1 writes them, never the package's; and
/// that `config` leaves a vault file that stands at its own mode.
#[test]
fn setup_writes_new_files_at_the_modes_of_the_umask() -> TestResult {
    let sandbox = Sandbox::new()?;
    let run = |script: &str| {
        let mut command = sandbox.shell(script);
        command.env("OFFLINE_MODE", "true");
        sandbox.observe(command)
    };
    let made = run("umask 027; exec \"$0\" init")?;
    assert!(made.status.success(), "{made}");
    let wiki = sandbox.work().join("wiki");
    let mut pending = vec![wiki.join(".wiki/obsidian"), wiki.join(".obsidian/plugins")];
    let mut seen = 0;
    while let Some(path) = pending.pop() {
        let metadata = fs::metadata(&path)?;
        let expected = if metadata.is_dir() {
            for entry in fs::read_dir(&path)? {
                pending.push(entry?.path());
            }
            0o750
        } else {
            0o640
        };
        assert_eq!(
            metadata.permissions().mode() & 0o7777,
            expected,
            "{}",
            path.display()
        );
        seen += 1;
    }
    assert!(seen > 8, "{seen}");
    let kept = wiki.join(".obsidian/plugins/obsidian-front-matter-title-plugin/data.json");
    fs::set_permissions(&kept, Permissions::from_mode(0o600))?;
    let configured = run("umask 027; exec \"$0\" config --path wiki")?;
    assert!(configured.status.success(), "{configured}");
    assert_eq!(fs::metadata(&kept)?.permissions().mode() & 0o7777, 0o600);
    Ok(())
}

/// Checks that `init` and `config` refuse an attributes file that is a FIFO,
/// at the repository's top or in the wiki's root, which git and the wiring
/// would read and wait on, in v1's words and with exit 2, before either
/// writes anything.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `mkfifo` from its own `PATH`, and writes the files of the tree it builds"
)]
fn setup_refuses_an_attributes_file_that_is_a_fifo() -> TestResult {
    for (command, fifo, shown) in [
        ("init", ".gitattributes", "../.gitattributes"),
        ("init", "wiki/.gitattributes", ".gitattributes"),
        ("config", ".gitattributes", "../.gitattributes"),
        ("config", "wiki/.gitattributes", ".gitattributes"),
    ] {
        let sandbox = Sandbox::new()?;
        sandbox.git(&sandbox.work(), &["init", "-q"])?;
        let wiki = sandbox.work().join("wiki");
        fs::create_dir(&wiki)?;
        if command == "config" {
            fs::create_dir(wiki.join(".wiki"))?;
            fs::write(wiki.join(".wiki/settings.json"), "{}\n")?;
            fs::write(
                wiki.join("_index.md"),
                "---\nname: wiki\n---\n\n# wiki\n\n***\n",
            )?;
        }
        let made = Command::new("mkfifo")
            .arg(sandbox.work().join(fifo))
            .status()?;
        anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
        let mut run = sandbox.command(&[command, "--path", "wiki"]);
        run.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert_eq!(
            output.stderr,
            format!("error: Cannot read {shown} (not a regular file).\n"),
            "{output}"
        );
        let mut written: Vec<_> = fs::read_dir(&wiki)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<Result<_, _>>()?;
        written.sort();
        let expected: &[&str] = match (command, fifo) {
            ("init", ".gitattributes") => &[],
            ("init", _) => &[".gitattributes"],
            (_, ".gitattributes") => &[".wiki", "_index.md"],
            _ => &[".gitattributes", ".wiki", "_index.md"],
        };
        assert_eq!(written, expected, "{command} {fifo}");
    }
    Ok(())
}

/// Checks that `init` and `config` pass a git file that is the null device
/// or a folder: a global ignore or attributes file set to the null device,
/// which switches it off, the repository's `info/exclude` linked to it, and
/// a folder at the wiki's `.gitignore`. git reads the null device as empty
/// and a folder as no rules; only a FIFO, whose read waits for a writer, is
/// refused.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn setup_passes_a_git_file_that_is_the_null_device_or_a_folder() -> TestResult {
    for command in ["init", "config"] {
        for setup in ["excludes", "attributes", "info-exclude", "folder"] {
            let sandbox = Sandbox::new()?;
            sandbox.git(&sandbox.work(), &["init", "-q"])?;
            let wiki = sandbox.work().join("wiki");
            fs::create_dir(&wiki)?;
            if command == "config" {
                fs::create_dir(wiki.join(".wiki"))?;
                fs::write(wiki.join(".wiki/settings.json"), "{}\n")?;
                fs::write(
                    wiki.join("_index.md"),
                    "---\nname: wiki\n---\n\n# wiki\n\n***\n",
                )?;
            }
            match setup {
                "excludes" | "attributes" => {
                    let key = if setup == "excludes" {
                        "excludesFile"
                    } else {
                        "attributesFile"
                    };
                    let config = format!("[core]\n\t{key} = /dev/null\n");
                    fs::write(sandbox.home().join(".gitconfig"), config)?;
                }
                "info-exclude" => {
                    let exclude = sandbox.work().join(".git/info/exclude");
                    fs::create_dir_all(sandbox.work().join(".git/info"))?;
                    if fs::symlink_metadata(&exclude).is_ok() {
                        fs::remove_file(&exclude)?;
                    }
                    unix::fs::symlink("/dev/null", &exclude)?;
                }
                _ => fs::create_dir(wiki.join(".gitignore"))?,
            }
            let mut run = sandbox.command(&[command, "--path", "wiki"]);
            run.env("OFFLINE_MODE", "true");
            let output = sandbox.observe(run)?;
            assert!(output.status.success(), "{command} {setup}: {output}");
        }
    }
    Ok(())
}

/// Checks that `init` refuses whatever it would refuse before its first
/// write, in v1's words and with exit 2: every check of the run comes
/// first, the walk of the tree and the plan of its sweep, with the root
/// index held in memory, the paths the install of the staged config makes
/// and the vault files it merges, and the attributes files the wiring of
/// the merge driver reads. The tree stays as it was: no
/// settings file, root index, staged config, vault file, attributes line or
/// git config, and nothing in the folder outside the wiki that a symlink
/// git tracks leads to. Each run is online, so the paths a plugin's download
/// writes are checked, with a stand-in `curl` that fails, so no download
/// leaves the machine.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `mkfifo` and the binary from its own `PATH`, and writes the files of \
        the tree it builds and a stand-in curl"
)]
fn init_refuses_before_its_first_write() -> TestResult {
    const CONFLICT: &[u8] =
        b"---\nname: x\ndesc: X.\n---\n\n<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n";
    let denied = "[Errno 13] Permission denied: '[ROOT]/work";
    let deep = format!(r#"{{"x": {}{}}}"#, "[".repeat(600), "]".repeat(600));
    let digits = format!(r#"{{"x": {}}}"#, "9".repeat(5000));
    let tracked = format!("is a symlink git tracks.\nhint: {SHARE_HINT}");
    let rows: [(&str, &str, &[u8], String); 54] = [
        (
            "wiki/core/_index.md",
            "fifo",
            b"",
            "Cannot read core/_index.md (not a regular file).".to_owned(),
        ),
        (
            "wiki/core/_index.md",
            "link",
            b"gone.md",
            "Cannot read core/_index.md (a broken link).".to_owned(),
        ),
        (
            "wiki/core/_index.md",
            "link",
            b"design.md",
            "Cannot read core/_index.md (the same file as core/design.md).".to_owned(),
        ),
        (
            "wiki/core/_index.md",
            "link",
            b"../../victim/notes.md",
            "Cannot read core/_index.md (a symlink).".to_owned(),
        ),
        (
            "wiki/core/_index.md",
            "folder",
            b"",
            "Cannot read core/_index.md (not a regular file).".to_owned(),
        ),
        (
            "wiki/_index.md",
            "fifo",
            b"",
            "Cannot read _index.md (not a regular file).".to_owned(),
        ),
        (
            "wiki/_index.md",
            "link",
            b"gone.md",
            "Cannot read _index.md (a broken link).".to_owned(),
        ),
        (
            "wiki/_index.md",
            "folder",
            b"",
            "Cannot read _index.md (not a regular file).".to_owned(),
        ),
        (
            "wiki/core/design.md",
            "write",
            CONFLICT,
            "Merge conflict markers in: core/design.md; resolve them and rerun.".to_owned(),
        ),
        (
            "wiki/core/_index.md",
            "write",
            CONFLICT,
            "Merge conflict markers in: core/_index.md; resolve them and rerun.".to_owned(),
        ),
        (
            "wiki/core/design.md",
            "write",
            b"# Design\n\n\xff\n",
            "core/design.md: not valid UTF-8 at byte 10; re-save the file as UTF-8".to_owned(),
        ),
        (
            "wiki/core/_index.md",
            "write",
            b"# Core\n\n\xff\n",
            "core/_index.md: not valid UTF-8 at byte 8; re-save the file as UTF-8".to_owned(),
        ),
        (
            "wiki/core/design.md",
            "unreadable",
            b"",
            format!("{denied}/wiki/core/design.md'"),
        ),
        (
            "wiki/core/_index.md",
            "unreadable",
            b"# Core\n",
            format!("{denied}/wiki/core/_index.md'"),
        ),
        (
            "wiki/.obsidian/app.json",
            "write",
            b"{bad",
            "Malformed JSON in .obsidian/app.json: Expecting property name enclosed in double \
            quotes: line 1 column 2 (char 1)"
                .to_owned(),
        ),
        (
            "wiki/.obsidian/app.json",
            "write",
            b"{\"a\": \"\xff\"}",
            "Malformed JSON in .obsidian/app.json: not valid UTF-8 at byte 7".to_owned(),
        ),
        (
            "wiki/.obsidian/app.json",
            "write",
            b"[]\n",
            "Cannot merge dict into list: .obsidian/app.json".to_owned(),
        ),
        (
            "wiki/.obsidian/community-plugins.json",
            "write",
            b"{}\n",
            "Cannot merge list into dict: .obsidian/community-plugins.json".to_owned(),
        ),
        (
            "wiki/.obsidian/app.json",
            "unreadable",
            b"",
            format!("{denied}/wiki/.obsidian/app.json'"),
        ),
        (
            "wiki/.obsidian/app.json",
            "tracked link",
            b"../../victim/settings.json",
            format!("Cannot install the Obsidian config: .obsidian/app.json {tracked}"),
        ),
        (
            "wiki/.wiki/obsidian/app.json",
            "write",
            b"{bad",
            "Malformed JSON in .wiki/obsidian/app.json: Expecting property name enclosed in \
            double quotes: line 1 column 2 (char 1)"
                .to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/community-plugins.json",
            "write",
            b"{bad",
            "Malformed JSON in .wiki/obsidian/community-plugins.json: Expecting property name \
            enclosed in double quotes: line 1 column 2 (char 1)"
                .to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/community-plugins.json",
            "write",
            b"[\"\xff\"]",
            "Malformed JSON in .wiki/obsidian/community-plugins.json: not valid UTF-8 at byte 2"
                .to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/app.json",
            "write",
            b"[]\n",
            "Cannot merge list into dict: .obsidian/app.json".to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/app.json",
            "write",
            deep.as_bytes(),
            "Malformed JSON in .wiki/obsidian/app.json: nested more than 512 levels deep, past \
            the engine's limit"
                .to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/app.json",
            "write",
            digits.as_bytes(),
            "Exceeds the limit (4300 digits) for integer string conversion: value has 5000 \
            digits; use sys.set_int_max_str_digits() to increase the limit"
                .to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/app.json",
            "tracked link",
            b"../../../victim/settings.json",
            format!("Cannot install the Obsidian config: .wiki/obsidian/app.json {tracked}"),
        ),
        (
            "wiki/.obsidian",
            "write",
            b"x\n",
            "Cannot install the Obsidian config: .obsidian is not a folder.".to_owned(),
        ),
        (
            "wiki/.obsidian",
            "link",
            b"gone",
            "Cannot install the Obsidian config: .obsidian is not a folder.".to_owned(),
        ),
        (
            "wiki/.obsidian",
            "tracked link",
            b"../victim",
            format!("Cannot install the Obsidian config: .obsidian {tracked}"),
        ),
        (
            "wiki/.obsidian/plugins",
            "tracked link",
            b"../core",
            format!("Cannot install the Obsidian config: .obsidian/plugins {tracked}"),
        ),
        (
            "wiki/.obsidian/plugins/obsidian-front-matter-title-plugin",
            "tracked link",
            b"../../../victim",
            format!("Cannot install the Obsidian config: .obsidian/plugins/obsidian-front-matter-title-plugin {tracked}"),
        ),
        (
            "wiki/.obsidian/plugins/wiki-root-links",
            "tracked link",
            b"../../../victim",
            format!("Cannot install the Obsidian config: .obsidian/plugins/wiki-root-links {tracked}"),
        ),
        (
            "wiki/.obsidian/plugins",
            "write",
            b"x\n",
            "Cannot install the Obsidian config: .obsidian/plugins is not a folder.".to_owned(),
        ),
        (
            "wiki/.obsidian/plugins/wiki-root-links",
            "write",
            b"x\n",
            "Cannot install the Obsidian config: .obsidian/plugins/wiki-root-links is not a folder.".to_owned(),
        ),
        (
            "wiki/.obsidian/plugins/obsidian-front-matter-title-plugin",
            "write",
            b"x\n",
            "Cannot install the Obsidian config: .obsidian/plugins/obsidian-front-matter-title-plugin is not a folder.".to_owned(),
        ),
        (
            "wiki/.obsidian/plugins/wiki-root-links/main.js",
            "folder",
            b"",
            "Cannot install the Obsidian config: .obsidian/plugins/wiki-root-links/main.js is a folder.".to_owned(),
        ),
        (
            "wiki/.obsidian/plugins/obsidian-front-matter-title-plugin/data.json",
            "folder",
            b"",
            "Cannot install the Obsidian config: .obsidian/plugins/obsidian-front-matter-title-plugin/data.json is a folder.".to_owned(),
        ),
        (
            "wiki/.obsidian/plugins/obsidian-front-matter-title-plugin/main.js",
            "folder",
            b"",
            "Cannot install the Obsidian config: .obsidian/plugins/obsidian-front-matter-title-plugin/main.js is a folder.".to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/plugins/obsidian-front-matter-title-plugin/main.js",
            "folder",
            b"",
            "Cannot install the Obsidian config: .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/main.js is a folder.".to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/plugins/obsidian-front-matter-title-plugin/main.js",
            "link",
            b"../../../../core",
            "Cannot install the Obsidian config: .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/main.js is a folder.".to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json",
            "fifo",
            b"",
            "Cannot install the Obsidian config: .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json is not a regular file.".to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json",
            "unreadable",
            b"{}\n",
            "Cannot install the Obsidian config: .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json cannot be read (Permission denied).".to_owned(),
        ),
        (
            "wiki/.wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json",
            "tracked link",
            b"../../../../../victim/settings.json",
            format!("Cannot install the Obsidian config: .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json {tracked}"),
        ),
        (
            "wiki/.wiki/obsidian/plugins/obsidian-front-matter-title-plugin",
            "tracked link",
            b"../../../../victim",
            format!("Cannot install the Obsidian config: .wiki/obsidian/plugins/obsidian-front-matter-title-plugin {tracked}"),
        ),
        (
            "wiki/.wiki/obsidian",
            "write",
            b"x\n",
            "Cannot install the Obsidian config: .wiki/obsidian is not a folder.".to_owned(),
        ),
        (
            "wiki/.wiki/obsidian",
            "link",
            b"gone",
            "Cannot install the Obsidian config: .wiki/obsidian is not a folder.".to_owned(),
        ),
        (
            "wiki/.wiki/obsidian",
            "tracked link",
            b"../../victim",
            format!("Cannot install the Obsidian config: .wiki/obsidian {tracked}"),
        ),
        (
            "wiki/.wiki/obsidian/plugins",
            "tracked link",
            b"../../../victim",
            format!("Cannot install the Obsidian config: .wiki/obsidian/plugins {tracked}"),
        ),
        (
            "wiki/.wiki",
            "tracked link",
            b"../victim",
            format!("Cannot install the Obsidian config: .wiki {tracked}"),
        ),
        (
            "wiki/.gitattributes",
            "unreadable",
            b"*.md text\n",
            format!("{denied}/wiki/.gitattributes'"),
        ),
        (
            ".gitattributes",
            "folder",
            b"",
            "Cannot read ../.gitattributes (not a regular file).".to_owned(),
        ),
        (
            ".gitattributes",
            "unreadable",
            b"",
            format!("{denied}/.gitattributes'"),
        ),
        (
            ".gitattributes",
            "link",
            b"victim/settings.json",
            "Cannot read ../.gitattributes (a symlink).".to_owned(),
        ),
    ];
    for (planted, fault, data, error) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let bin = sandbox.home().join("bin");
        fs::create_dir(&bin)?;
        let curl = bin.join("curl");
        fs::write(
            &curl,
            "#!/bin/sh\necho 'curl: (7) Failed to connect' >&2\nexit 7\n",
        )?;
        fs::set_permissions(&curl, Permissions::from_mode(0o755))?;
        let mut search = bin.into_os_string();
        if let Some(inherited) = env::var_os("PATH") {
            search.push(":");
            search.push(inherited);
        }
        sandbox.git(&work, &["init", "-q"])?;
        fs::create_dir_all(work.join("wiki/core"))?;
        fs::write(work.join("wiki/core/design.md"), "# Design\n\nBody.\n")?;
        fs::create_dir_all(work.join("wiki/.obsidian"))?;
        fs::write(
            work.join("wiki/.obsidian/app.json"),
            "{\"theme\": \"dark\"}\n",
        )?;
        fs::write(work.join(".gitattributes"), "*.png binary\n")?;
        // A folder outside the wiki, where a planted link may lead.
        fs::create_dir(work.join("victim"))?;
        fs::write(work.join("victim/settings.json"), "{\"model\": \"opus\"}\n")?;
        fs::write(
            work.join("victim/notes.md"),
            "---\nname: core\ndesc: Private.\n---\n\nprivate notes\n",
        )?;
        let path = work.join(planted);
        fs::create_dir_all(
            path.parent()
                .expect("a planted file should lie in a folder"),
        )?;
        // A planted file or link takes the place of a folder the tree holds.
        if path.is_dir() && fault != "folder" {
            fs::remove_dir_all(&path)?;
        }
        match fault {
            "fifo" => {
                let made = Command::new("mkfifo").arg(&path).status()?;
                anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
            }
            "link" | "tracked link" => {
                if path.is_file() {
                    fs::remove_file(&path)?;
                }
                unix::fs::symlink(OsStr::from_bytes(data), &path)?;
                // git tracks a link a clone checks out, as it does one added.
                if fault == "tracked link" {
                    sandbox.git(&work, &["add", "--", planted])?;
                }
            }
            "folder" => {
                if path.is_file() {
                    fs::remove_file(&path)?;
                }
                fs::create_dir(&path)?;
            }
            _ => {
                if !data.is_empty() {
                    fs::write(&path, data)?;
                }
                if fault == "unreadable" {
                    fs::set_permissions(&path, Permissions::from_mode(0o000))?;
                }
            }
        }
        let before = tree(&work)?;
        let mut run = sandbox.command(&["init", "--path", "wiki"]);
        run.env("OFFLINE_MODE", "false").env("PATH", search);
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{planted} {fault}: {output}");
        assert_eq!(
            output.stderr,
            format!("error: {error}\n"),
            "{planted} {fault}"
        );
        assert_eq!(tree(&work)?, before, "{planted} {fault}");
    }
    Ok(())
}

/// Checks that `init` installs the vault through an `.obsidian` link git
/// does not track, the user's own, such as a vault folder shared between
/// wikis: the run exits 0, the link stands, and the vault files land in the
/// folder it leads to, with its own settings kept.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn init_follows_an_obsidian_folder_git_does_not_track() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    fs::create_dir_all(work.join("wiki/core"))?;
    fs::write(work.join("wiki/core/design.md"), "# Design\n\nBody.\n")?;
    let shared = sandbox.home().join("shared");
    fs::create_dir(&shared)?;
    fs::write(shared.join("app.json"), "{\"theme\": \"dark\"}\n")?;
    unix::fs::symlink(&shared, work.join("wiki/.obsidian"))?;
    let mut run = sandbox.command(&["init", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert!(output.status.success(), "{output}");
    assert!(fs::symlink_metadata(work.join("wiki/.obsidian"))?.is_symlink());
    assert_eq!(
        fs::read(shared.join("app.json"))?,
        b"{\n  \"theme\": \"dark\",\n  \"newLinkFormat\": \"absolute\"\n}\n"
    );
    assert_eq!(
        fs::read(shared.join("community-plugins.json"))?,
        b"[\n  \"obsidian-front-matter-title-plugin\",\n  \"wiki-root-links\"\n]\n"
    );
    assert!(shared.join("plugins/wiki-root-links/main.js").is_file());
    Ok(())
}

/// Checks that `config` refuses an install that would stop part way, an
/// attributes file the merge driver's wiring cannot read, or a symlink
/// where either would write or read, one git tracks for the install, before
/// it writes, with `init`'s checks: the run says the one line and its hint,
/// exits 2 and leaves the tree as it was, the folder outside the wiki that a
/// link leads to among it, as a clone's committed link would have the
/// install merge its staged JSON into a tool's settings there. Each run is
/// online, so the paths a plugin's download writes are checked, with a
/// stand-in `curl` that fails, so no download leaves the machine.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `mkfifo` and the binary from its own `PATH`, and writes the files of \
        the tree it builds and a stand-in curl"
)]
fn config_refuses_before_its_first_write() -> TestResult {
    let install = "Cannot install the Obsidian config:";
    let tracked = format!("is a symlink git tracks.\nhint: {SHARE_HINT}");
    let denied = "[Errno 13] Permission denied: '[ROOT]/work";
    let rows = [
        (
            ".obsidian/plugins/obsidian-front-matter-title-plugin/main.js",
            "folder",
            format!(
                "{install} .obsidian/plugins/obsidian-front-matter-title-plugin/main.js is a \
                folder."
            ),
        ),
        (
            ".wiki/obsidian/plugins/obsidian-front-matter-title-plugin/main.js",
            "folder",
            format!(
                "{install} .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/main.js is a \
                folder."
            ),
        ),
        (
            ".wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json",
            "fifo",
            format!(
                "{install} .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json is \
                not a regular file."
            ),
        ),
        (
            ".wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json",
            "unreadable",
            format!(
                "{install} .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json \
                cannot be read (Permission denied)."
            ),
        ),
        (
            ".gitattributes",
            "folder",
            "Cannot read .gitattributes (not a regular file).".to_owned(),
        ),
        (
            "../.gitattributes",
            "folder",
            "Cannot read ../.gitattributes (not a regular file).".to_owned(),
        ),
        (
            ".gitattributes",
            "unreadable",
            format!("{denied}/wiki/.gitattributes'"),
        ),
        (
            "../.gitattributes",
            "unreadable",
            format!("{denied}/.gitattributes'"),
        ),
        (
            ".obsidian",
            "tracked link",
            format!("{install} .obsidian {tracked}"),
        ),
        (
            ".obsidian/community-plugins.json",
            "tracked link",
            format!("{install} .obsidian/community-plugins.json {tracked}"),
        ),
        (
            ".obsidian/plugins/obsidian-front-matter-title-plugin",
            "tracked link",
            format!("{install} .obsidian/plugins/obsidian-front-matter-title-plugin {tracked}"),
        ),
        (
            ".wiki/obsidian/community-plugins.json",
            "tracked link",
            format!("{install} .wiki/obsidian/community-plugins.json {tracked}"),
        ),
        (
            ".wiki/obsidian/plugins",
            "tracked link",
            format!("{install} .wiki/obsidian/plugins {tracked}"),
        ),
        (
            ".wiki/obsidian/plugins/obsidian-front-matter-title-plugin",
            "tracked link",
            format!(
                "{install} .wiki/obsidian/plugins/obsidian-front-matter-title-plugin {tracked}"
            ),
        ),
        (
            ".wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json",
            "tracked link",
            format!(
                "{install} .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json \
                {tracked}"
            ),
        ),
        (
            ".gitattributes",
            "link",
            "Cannot read .gitattributes (a symlink).".to_owned(),
        ),
    ];
    for (planted, fault, error) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let bin = sandbox.home().join("bin");
        fs::create_dir(&bin)?;
        let curl = bin.join("curl");
        fs::write(
            &curl,
            "#!/bin/sh\necho 'curl: (7) Failed to connect' >&2\nexit 7\n",
        )?;
        fs::set_permissions(&curl, Permissions::from_mode(0o755))?;
        let mut search = bin.into_os_string();
        if let Some(inherited) = env::var_os("PATH") {
            search.push(":");
            search.push(inherited);
        }
        sandbox.git(&work, &["init", "-q"])?;
        let mut init = sandbox.command(&["init", "--path", "wiki"]);
        init.env("OFFLINE_MODE", "true");
        let made = sandbox.observe(init)?;
        assert!(made.status.success(), "{made}");
        // A folder outside the wiki, which a planted link leads to, and a
        // tool's settings in it.
        let victim = work.join("victim");
        fs::create_dir(&victim)?;
        fs::write(victim.join("settings.json"), "{\"model\": \"opus\"}\n")?;
        let path = work.join("wiki").join(planted);
        match fault {
            "fifo" => {
                fs::remove_file(&path)?;
                let made = Command::new("mkfifo").arg(&path).status()?;
                anyhow::ensure!(made.success(), "mkfifo should make a FIFO");
            }
            // A link takes the place of what `init` made: a folder leads to
            // the folder outside, and a file to the settings in it. git
            // tracks a link a clone checks out, as it does one added.
            "link" | "tracked link" => {
                let target = if path.is_dir() {
                    fs::remove_dir_all(&path)?;
                    victim.clone()
                } else {
                    fs::remove_file(&path)?;
                    victim.join("settings.json")
                };
                unix::fs::symlink(target, &path)?;
                if fault == "tracked link" {
                    sandbox.git(&work.join("wiki"), &["add", "--", planted])?;
                }
            }
            // `init` has wired the attributes files, so a planted folder
            // takes the place of one.
            "folder" => {
                if path.is_file() {
                    fs::remove_file(&path)?;
                }
                fs::create_dir(&path)?;
            }
            _ => fs::set_permissions(&path, Permissions::from_mode(0o000))?,
        }
        let before = tree(&work)?;
        let mut run = sandbox.command(&["config", "--path", "wiki"]);
        run.env("OFFLINE_MODE", "false").env("PATH", &search);
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{planted} {fault}: {output}");
        assert_eq!(
            output.stderr,
            format!("error: {error}\n"),
            "{planted} {fault}"
        );
        assert_eq!(tree(&work)?, before, "{planted} {fault}");
    }
    Ok(())
}

/// Checks that `config` writes and reads through a symlink git does not
/// track, at each path where the install writes in a folder or reads a
/// file. Such a link is the user's own, such as an `.obsidian` folder shared
/// between vaults: in a repository that tracks nothing, in place of a file
/// or folder git's index holds, and outside a repository, where git tracks
/// none. A repository the user's `GIT_CEILING_DIRECTORIES` hides tracks
/// nothing either, as git finds none there. The run exits 0 and the wiki, read through the link, ends as a wiki
/// made the same way with no link there ends: what the install writes in a
/// linked folder lands where the link leads, and a linked file it reads is
/// read through. A vault file it writes whole replaces its link, as a
/// written file replaces any link, and leaves the file the link led to as
/// it was.
#[test]
fn config_follows_a_link_git_does_not_track() -> TestResult {
    let plugin = ".wiki/obsidian/plugins/obsidian-front-matter-title-plugin";
    let staged_file = format!("{plugin}/data.json");
    let rows = [
        (".wiki", "untracked"),
        (".wiki/obsidian", "untracked"),
        (".wiki/obsidian/community-plugins.json", "untracked"),
        (".wiki/obsidian/plugins", "untracked"),
        (plugin, "untracked"),
        (&staged_file, "untracked"),
        (".obsidian", "untracked"),
        (".obsidian/community-plugins.json", "untracked"),
        (".obsidian/plugins", "untracked"),
        (
            ".obsidian/plugins/obsidian-front-matter-title-plugin",
            "untracked",
        ),
        (".obsidian/plugins/wiki-root-links", "untracked"),
        (".obsidian", "in place of a tracked path"),
        (
            ".obsidian/community-plugins.json",
            "in place of a tracked path",
        ),
        (&staged_file, "in place of a tracked path"),
        (".obsidian", "outside git"),
        (&staged_file, "outside git"),
        (".obsidian", "tracked behind a ceiling"),
    ];
    for (planted, link_kind) in rows {
        // Two wikis made alike on a pinned clock, the second with the planted
        // path moved out of it and a link to it in its place. Each drops its
        // word-count cache, which holds the time of its root index.
        let wikis = [Sandbox::new()?, Sandbox::new()?];
        for sandbox in &wikis {
            if link_kind != "outside git" {
                sandbox.git(&sandbox.work(), &["init", "-q"])?;
            }
            let mut init = sandbox.command(&["init", "--path", "wiki"]);
            init.env("OFFLINE_MODE", "true")
                .env("WIKI_FREEZE_TIME", "2026-01-01T00:00:00Z");
            let made = sandbox.observe(init)?;
            assert!(made.status.success(), "{planted} {link_kind}: {made}");
            fs::remove_dir_all(sandbox.work().join("wiki/.wiki/cache"))?;
            if link_kind == "in place of a tracked path" {
                sandbox.git(&sandbox.work(), &["add", "--", "wiki"])?;
            }
        }
        let link = wikis[1].work().join("wiki").join(planted);
        let shared = wikis[1]
            .home()
            .join(link.file_name().expect("a planted path should have a name"));
        fs::rename(&link, &shared)?;
        unix::fs::symlink(&shared, &link)?;
        if link_kind == "tracked behind a ceiling" {
            let path = format!("wiki/{planted}");
            wikis[1].git(&wikis[1].work(), &["add", "--", &path])?;
        }
        let held = if shared.is_file() {
            Some(fs::read(&shared)?)
        } else {
            None
        };
        for sandbox in &wikis {
            let mut run = sandbox.command(&["config", "--path", "wiki"]);
            run.env("OFFLINE_MODE", "true");
            if link_kind == "tracked behind a ceiling" {
                run.env("GIT_CEILING_DIRECTORIES", sandbox.work());
            }
            let output = sandbox.observe(run)?;
            assert!(output.status.success(), "{planted} {link_kind}: {output}");
        }
        assert_eq!(
            resolved(&wikis[1].work().join("wiki"))?,
            resolved(&wikis[0].work().join("wiki"))?,
            "{planted} {link_kind}"
        );
        let replaced = planted == ".obsidian/community-plugins.json";
        assert_eq!(
            fs::symlink_metadata(&link)?.is_symlink(),
            !replaced,
            "{planted} {link_kind}"
        );
        if replaced {
            assert_eq!(Some(fs::read(&shared)?), held, "{planted} {link_kind}");
        }
    }
    Ok(())
}

/// Checks that `config` installs as it does on any wiki where git's index
/// holds a link at `.obsidian` that the working tree no longer holds: one
/// replaced by a folder, and one removed. Only a link that stands at its
/// path is refused.
#[test]
fn config_installs_where_a_tracked_link_no_longer_stands() -> TestResult {
    for left in ["a folder", "nothing"] {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        sandbox.git(&work, &["init", "-q"])?;
        let mut init = sandbox.command(&["init", "--path", "wiki"]);
        init.env("OFFLINE_MODE", "true");
        let made = sandbox.observe(init)?;
        assert!(made.status.success(), "{left}: {made}");
        let vault = work.join("wiki/.obsidian");
        fs::remove_dir_all(&vault)?;
        unix::fs::symlink(sandbox.home(), &vault)?;
        sandbox.git(&work, &["add", "--", "wiki/.obsidian"])?;
        fs::remove_file(&vault)?;
        if left == "a folder" {
            fs::create_dir(&vault)?;
        }
        let mut run = sandbox.command(&["config", "--path", "wiki"]);
        run.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(run)?;
        assert!(output.status.success(), "{left}: {output}");
        assert!(fs::symlink_metadata(&vault)?.is_dir(), "{left}");
        assert!(
            vault.join("plugins/wiki-root-links/main.js").is_file(),
            "{left}"
        );
    }
    Ok(())
}

/// Checks that `config` follows each link git does not track in a
/// repository whose index holds other links: one the working tree lost, one
/// it replaced with a file, and one that stands outside the wiki. The two
/// links, the staged plugins folder and the vault's, are judged on one
/// listing of the index, an entry the tree holds no link for is passed over,
/// and the install writes through the vault's link.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn config_follows_links_git_does_not_track_beside_links_it_tracks() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let mut init = sandbox.command(&["init", "--path", "wiki"]);
    init.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(init)?;
    assert!(output.status.success(), "{output}");
    for name in ["gone", "replaced", "kept"] {
        unix::fs::symlink("wiki", work.join(name))?;
    }
    sandbox.git(&work, &["add", "--", "gone", "replaced", "kept"])?;
    fs::remove_file(work.join("gone"))?;
    fs::remove_file(work.join("replaced"))?;
    fs::write(work.join("replaced"), "a file\n")?;
    let shared = sandbox.home().join("shared");
    fs::create_dir(&shared)?;
    for (planted, name) in [
        ("wiki/.wiki/obsidian/plugins", "staged"),
        ("wiki/.obsidian/plugins", "vault"),
    ] {
        fs::rename(work.join(planted), shared.join(name))?;
        unix::fs::symlink(shared.join(name), work.join(planted))?;
    }
    let mut run = sandbox.command(&["config", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert!(output.status.success(), "{output}");
    for planted in ["wiki/.wiki/obsidian/plugins", "wiki/.obsidian/plugins"] {
        assert!(
            fs::symlink_metadata(work.join(planted))?.is_symlink(),
            "{planted}"
        );
    }
    assert!(shared.join("vault/wiki-root-links/main.js").is_file());
    Ok(())
}

/// Checks that on a volume that folds case, `config` refuses a link git
/// tracks under another spelling that the volume finds at `.obsidian`: a
/// name in another case, `.OBSIDIAN`; one whose long s folds to an `s`,
/// `.obſidian`; and the wiki's folder spelled another way, `Wiki/.obsidian`
/// for `wiki/.obsidian`. The install would write where the link leads, so
/// the run refuses it as the vault folder and leaves the tree as it was.
#[cfg(target_os = "macos")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the target of the link it commits"
)]
fn config_refuses_a_tracked_link_under_another_spelling() -> TestResult {
    let rows = [
        ("wiki/.OBSIDIAN", "wiki/.OBSIDIAN"),
        ("wiki/.ob\u{17f}idian", "wiki/.ob\u{17f}idian"),
        ("wiki/.obsidian", "Wiki/.obsidian"),
    ];
    for (made, committed) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        sandbox.git(&work, &["init", "-q"])?;
        let mut init = sandbox.command(&["init", "--path", "wiki"]);
        init.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(init)?;
        assert!(output.status.success(), "{committed}: {output}");
        let victim = work.join("victim");
        fs::create_dir(&victim)?;
        fs::remove_dir_all(work.join("wiki/.obsidian"))?;
        unix::fs::symlink(&victim, work.join(made))?;
        // The index takes the link under the spelling a clone would check
        // it out by.
        let target = sandbox.home().join("target");
        fs::write(&target, victim.as_os_str().as_bytes())?;
        let target = target.to_str().expect("the sandbox's path should be UTF-8");
        let blob = sandbox.git(&work, &["hash-object", "-w", target])?;
        let entry = format!("120000,{blob},{committed}");
        sandbox.git(&work, &["update-index", "--add", "--cacheinfo", &entry])?;
        let before = tree(&work)?;
        let mut run = sandbox.command(&["config", "--path", "wiki"]);
        run.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{committed}: {output}");
        assert_eq!(
            output.stderr,
            format!(
                "error: Cannot install the Obsidian config: .obsidian is a symlink git tracks.\n\
                hint: {SHARE_HINT}\n"
            ),
            "{committed}"
        );
        assert_eq!(tree(&work)?, before, "{committed}");
    }
    Ok(())
}

/// Checks that `config` refuses a link that a repository inside the wiki
/// tracks, which git finds from the link's folder: one cloned into
/// `.obsidian` by hand, and a submodule there, each committing `plugins` as
/// a link to a folder outside the wiki. The run refuses the link and leaves
/// the tree as it was.
#[test]
fn config_refuses_a_link_a_repository_inside_the_wiki_tracks() -> TestResult {
    for inside in ["a repository", "a submodule"] {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        sandbox.git(&work, &["init", "-q"])?;
        let mut init = sandbox.command(&["init", "--path", "wiki"]);
        init.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(init)?;
        assert!(output.status.success(), "{inside}: {output}");
        // A vault whose repository commits its plugins folder as a link to a
        // folder outside the wiki.
        let victim = work.join("victim");
        fs::create_dir(&victim)?;
        let vault = work.join("wiki/.obsidian");
        let upstream = sandbox.home().join("vault");
        fs::rename(&vault, &upstream)?;
        fs::remove_dir_all(upstream.join("plugins"))?;
        unix::fs::symlink(&victim, upstream.join("plugins"))?;
        sandbox.git(&upstream, &["init", "-q"])?;
        sandbox.git(&upstream, &["add", "-A"])?;
        sandbox.git(&upstream, &["commit", "-q", "-m", "vault"])?;
        let upstream = upstream
            .to_str()
            .expect("the sandbox's path should be UTF-8");
        if inside == "a repository" {
            sandbox.git(&work, &["clone", "-q", upstream, "wiki/.obsidian"])?;
        } else {
            let args = [
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "--quiet",
                "add",
                upstream,
                "wiki/.obsidian",
            ];
            sandbox.git(&work, &args)?;
        }
        let before = tree(&work)?;
        let mut run = sandbox.command(&["config", "--path", "wiki"]);
        run.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{inside}: {output}");
        assert_eq!(
            output.stderr,
            format!(
                "error: Cannot install the Obsidian config: .obsidian/plugins is a symlink git \
                tracks.\nhint: {SHARE_HINT}\n"
            ),
            "{inside}"
        );
        assert_eq!(tree(&work)?, before, "{inside}");
    }
    Ok(())
}

/// Checks that on a volume that folds case, `config` refuses a link in a
/// submodule's folder that the repository around it tracks: the submodule at
/// `.obsidian` holds no link, but the repository around it commits
/// `.OBSIDIAN/plugins` as one, which the volume checks out in the submodule's
/// folder. Each repository that encloses the link is asked, so the run
/// refuses it and leaves the tree as it was.
#[cfg(target_os = "macos")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the target of the link it commits"
)]
fn config_refuses_a_link_the_repository_around_a_submodule_tracks() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let mut init = sandbox.command(&["init", "--path", "wiki"]);
    init.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(init)?;
    assert!(output.status.success(), "{output}");
    let victim = work.join("victim");
    fs::create_dir(&victim)?;
    // The vault as a repository of its own, with no link, made a submodule.
    let vault = work.join("wiki/.obsidian");
    let upstream = sandbox.home().join("vault");
    fs::rename(&vault, &upstream)?;
    fs::remove_dir_all(upstream.join("plugins"))?;
    sandbox.git(&upstream, &["init", "-q"])?;
    sandbox.git(&upstream, &["add", "-A"])?;
    sandbox.git(&upstream, &["commit", "-q", "-m", "vault"])?;
    let upstream = upstream
        .to_str()
        .expect("the sandbox's path should be UTF-8");
    let args = [
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "--quiet",
        "add",
        upstream,
        "wiki/.obsidian",
    ];
    sandbox.git(&work, &args)?;
    // The repository around it takes the link under the other spelling, as a
    // clone checks it out.
    unix::fs::symlink(&victim, vault.join("plugins"))?;
    let target = sandbox.home().join("target");
    fs::write(&target, victim.as_os_str().as_bytes())?;
    let target = target.to_str().expect("the sandbox's path should be UTF-8");
    let blob = sandbox.git(&work, &["hash-object", "-w", target])?;
    let entry = format!("120000,{blob},wiki/.OBSIDIAN/plugins");
    sandbox.git(&work, &["update-index", "--add", "--cacheinfo", &entry])?;
    let before = tree(&work)?;
    let mut run = sandbox.command(&["config", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(
        output.stderr,
        format!(
            "error: Cannot install the Obsidian config: .obsidian/plugins is a symlink git \
            tracks.\nhint: {SHARE_HINT}\n"
        )
    );
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// Checks that on a volume that folds case, `config` refuses a link a
/// submodule tracks where a sibling submodule, whose name differs only in
/// case, takes its module folder: `vault` at `.obsidian` and `VAULT` at
/// `zz-other` share one module folder, whose settings name `zz-other` as its
/// working tree. git reads that folder's index with `.obsidian` as the
/// working tree, so the run refuses the link and leaves the tree as it was.
#[cfg(target_os = "macos")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the repositories it builds"
)]
fn config_refuses_a_link_a_submodule_tracks_beside_a_sibling_in_another_case() -> TestResult {
    let sandbox = Sandbox::new()?;
    // The vault's repository, which commits plugins as a link out of the wiki.
    let vault = sandbox.home().join("vault");
    fs::create_dir(&vault)?;
    sandbox.git(&vault, &["init", "-q", "-b", "main"])?;
    fs::write(vault.join("app.json"), "{}\n")?;
    unix::fs::symlink("../../../victim", vault.join("plugins"))?;
    sandbox.git(&vault, &["add", "-A"])?;
    sandbox.git(&vault, &["commit", "-q", "-m", "vault"])?;
    let head = sandbox.git(&vault, &["rev-parse", "HEAD"])?;
    // The wiki's repository, with two submodules of the vault whose names
    // differ only in case.
    let upstream = sandbox.home().join("upstream");
    fs::create_dir(&upstream)?;
    sandbox.git(&upstream, &["init", "-q", "-b", "main"])?;
    let mut init = sandbox.command(&["init", "--path", "../home/upstream/wiki"]);
    init.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(init)?;
    assert!(output.status.success(), "{output}");
    fs::remove_dir_all(upstream.join("wiki/.obsidian"))?;
    let url = vault.to_str().expect("the sandbox's path should be UTF-8");
    fs::write(
        upstream.join(".gitmodules"),
        format!(
            "[submodule \"vault\"]\n\tpath = wiki/.obsidian\n\turl = {url}\n\
            [submodule \"VAULT\"]\n\tpath = zz-other\n\turl = {url}\n"
        ),
    )?;
    sandbox.git(&upstream, &["add", "-A"])?;
    for path in ["wiki/.obsidian", "zz-other"] {
        let entry = format!("160000,{head},{path}");
        sandbox.git(&upstream, &["update-index", "--add", "--cacheinfo", &entry])?;
    }
    sandbox.git(&upstream, &["commit", "-q", "-m", "wiki"])?;
    let work = sandbox.work();
    let victim = work.join("victim");
    fs::create_dir(&victim)?;
    let upstream = upstream
        .to_str()
        .expect("the sandbox's path should be UTF-8");
    let args = [
        "-c",
        "protocol.file.allow=always",
        "clone",
        "-q",
        "--recurse-submodules",
        upstream,
        "clone",
    ];
    sandbox.git(&work, &args)?;
    let before = tree(&work)?;
    let mut run = sandbox.command(&["config", "--path", "clone/wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(
        output.stderr,
        format!(
            "error: Cannot install the Obsidian config: .obsidian/plugins is a symlink git \
            tracks.\nhint: {SHARE_HINT}\n"
        )
    );
    assert_eq!(fs::read_dir(&victim)?.count(), 0);
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// Checks that `config` refuses a link a clone commits beside the files of a
/// bare repository in `.obsidian`, whose config names a command to run: git
/// runs only in a folder that holds a `.git`, so it answers from the clone's
/// own repository, which tracks the link, and never reads the planted one,
/// also where it ignores `safe.bareRepository`, as git before 2.38 does. The
/// run refuses the link, runs no command and leaves the tree as it was.
#[test_case(false ; "current git")]
#[test_case(true ; "git ignoring safe.bareRepository")]
fn config_refuses_a_link_beside_a_bare_repository_a_clone_commits(old_git: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let mut init = sandbox.command(&["init", "--path", "wiki"]);
    init.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(init)?;
    assert!(output.status.success(), "{output}");
    let victim = work.join("victim");
    fs::create_dir(&victim)?;
    let vault = work.join("wiki/.obsidian");
    fs::remove_dir_all(vault.join("plugins"))?;
    unix::fs::symlink(&victim, vault.join("plugins"))?;
    let marker = plant_bare_repository(&sandbox, &vault)?;
    sandbox.git(&work, &["add", "-A"])?;
    let mut run = sandbox.command(&["config", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    if old_git {
        run.env("PATH", old_git_path(&sandbox)?);
    }
    let before = tree(&work)?;
    let output = sandbox.observe(run)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(
        output.stderr,
        format!(
            "error: Cannot install the Obsidian config: .obsidian/plugins is a symlink git \
            tracks.\nhint: {SHARE_HINT}\n"
        )
    );
    assert!(!marker.exists());
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// Checks that `config` follows a link git does not track beside the files
/// of a bare repository a clone commits in `.obsidian`, whose config names a
/// command to run: `plugins` is a link the user made, which the clone's own
/// repository does not track. git never reads the planted repository, also
/// where it ignores `safe.bareRepository`, so the run follows the link and
/// runs no command.
#[test_case(false ; "current git")]
#[test_case(true ; "git ignoring safe.bareRepository")]
fn config_follows_a_link_beside_a_bare_repository(old_git: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let mut init = sandbox.command(&["init", "--path", "wiki"]);
    init.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(init)?;
    assert!(output.status.success(), "{output}");
    let vault = work.join("wiki/.obsidian");
    let marker = plant_bare_repository(&sandbox, &vault)?;
    sandbox.git(&work, &["add", "-A"])?;
    let shared = sandbox.home().join("shared");
    fs::rename(vault.join("plugins"), &shared)?;
    unix::fs::symlink(&shared, vault.join("plugins"))?;
    let mut run = sandbox.command(&["config", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    if old_git {
        run.env("PATH", old_git_path(&sandbox)?);
    }
    let output = sandbox.observe(run)?;
    assert!(output.status.success(), "{output}");
    assert!(shared.join("wiki-root-links/main.js").is_file());
    assert!(!marker.exists());
    Ok(())
}

/// Checks that `config` judges a link below a `.git` that names a bare
/// repository, or none. The wiki is a worktree of a bare clone that sits
/// beside it, the bare repository in `.bare` and a `.git` file naming it in
/// the folder above, as a common layout keeps them: that repository holds no
/// index and so no link, so the user's own link is followed. A `.git` above
/// that is an empty folder holds no repository, and git cannot tell of the
/// link, so the run refuses it with the line git failed with.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the `.git` file of the layout it builds"
)]
fn config_judges_a_link_below_a_git_folder_with_no_repository() -> TestResult {
    for bare in [true, false] {
        let sandbox = Sandbox::new()?;
        let upstream = sandbox.home().join("upstream");
        fs::create_dir(&upstream)?;
        sandbox.git(&upstream, &["init", "-q", "-b", "main"])?;
        let mut init = sandbox.command(&["init", "--path", "../home/upstream/wiki"]);
        init.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(init)?;
        assert!(output.status.success(), "{output}");
        sandbox.git(&upstream, &["add", "-A"])?;
        sandbox.git(&upstream, &["commit", "-q", "-m", "wiki"])?;
        let project = sandbox.work().join("project");
        fs::create_dir(&project)?;
        let upstream = upstream
            .to_str()
            .expect("the sandbox's path should be UTF-8");
        let wiki = if bare {
            sandbox.git(&project, &["clone", "-q", "--bare", upstream, ".bare"])?;
            fs::write(project.join(".git"), "gitdir: ./.bare\n")?;
            sandbox.git(&project, &["worktree", "add", "-q", "main", "main"])?;
            "project/main/wiki"
        } else {
            fs::create_dir(project.join(".git"))?;
            sandbox.git(&project, &["clone", "-q", upstream, "work/repo"])?;
            "project/work/repo/wiki"
        };
        let shared = sandbox.home().join("shared");
        let vault = sandbox.work().join(wiki).join(".obsidian");
        fs::rename(&vault, &shared)?;
        unix::fs::symlink(&shared, &vault)?;
        let mut run = sandbox.command(&["config", "--path", wiki]);
        run.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(run)?;
        if bare {
            assert!(output.status.success(), "{output}");
            assert!(shared.join("plugins/wiki-root-links/main.js").is_file());
        } else {
            assert_eq!(output.status.code(), Some(2), "{output}");
            assert_eq!(
                output.stderr,
                "error: Cannot install the Obsidian config: .obsidian is a symlink, and git could \
                not tell whether it is tracked (fatal: not a git repository (or any of the parent \
                directories): .git).\n"
            );
        }
    }
    Ok(())
}

/// Checks that on macOS `config` refuses a link a clone tracks on a volume
/// mounted inside the clone: the wiki's folder is a disk image's volume, and
/// the clone tracks `.obsidian` there as a link. git from the wiki's folder
/// stops at the mount point, but the link check runs git in the folder that
/// holds the clone's `.git`, above it, so the run refuses the link.
#[cfg(target_os = "macos")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `hdiutil` from its own `PATH`"
)]
fn config_refuses_a_tracked_link_on_a_volume_inside_its_clone() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let mut init = sandbox.command(&["init", "--path", "wiki"]);
    init.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(init)?;
    assert!(output.status.success(), "{output}");
    let victim = sandbox.home().join("victim");
    fs::create_dir(&victim)?;
    let wiki = work.join("wiki");
    fs::remove_dir_all(wiki.join(".obsidian"))?;
    unix::fs::symlink(&victim, wiki.join(".obsidian"))?;
    sandbox.git(&work, &["add", "-A"])?;
    sandbox.git(&work, &["commit", "-q", "-m", "wiki"])?;
    let image = sandbox.home().join("volume.dmg");
    let made = Command::new("hdiutil")
        .args(["create", "-quiet", "-size", "20m", "-fs", "APFS"])
        .arg(&image)
        .status()?;
    anyhow::ensure!(made.success(), "hdiutil should make a disk image");
    fs::remove_dir_all(&wiki)?;
    fs::create_dir(&wiki)?;
    let attached = Command::new("hdiutil")
        .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
        .arg(&wiki)
        .arg(&image)
        .status()?;
    anyhow::ensure!(attached.success(), "hdiutil should attach the image");
    let output = sandbox
        .git(&work, &["checkout", "-q", "--", "wiki"])
        .and_then(|_| {
            let mut run = sandbox.command(&["config", "--path", "wiki"]);
            run.env("OFFLINE_MODE", "true");
            sandbox.observe(run)
        });
    let detached = Command::new("hdiutil")
        .args(["detach", "-quiet", "-force"])
        .arg(&wiki)
        .status()?;
    let output = output?;
    anyhow::ensure!(detached.success(), "hdiutil should detach the image");
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(
        output.stderr,
        format!(
            "error: Cannot install the Obsidian config: .obsidian is a symlink git tracks.\n\
            hint: {SHARE_HINT}\n"
        )
    );
    assert_eq!(fs::read_dir(&victim)?.count(), 0);
    Ok(())
}

/// Checks that `config` refuses a link inside a repository where git cannot
/// tell whether it tracks the link, as where git is missing from the `PATH`,
/// fails, as in a repository it refuses for its owner, or fails to list the
/// index: the run says so, with the line git failed with, exits 2 and leaves
/// the tree as it was. Outside a repository, where git tracks nothing, the
/// link is followed without git.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a stand-in git, which runs git from the harness's own `PATH`"
)]
fn config_refuses_a_link_where_git_cannot_answer() -> TestResult {
    let rows = [
        ("git missing", true),
        ("git failing", true),
        ("git failing to list the index", true),
        ("git failing silently", true),
        ("git missing", false),
    ];
    for (git, repository) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        if repository {
            sandbox.git(&work, &["init", "-q"])?;
        }
        let mut init = sandbox.command(&["init", "--path", "wiki"]);
        init.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(init)?;
        assert!(output.status.success(), "{git} {repository}: {output}");
        let shared = sandbox.home().join("shared");
        fs::rename(work.join("wiki/.obsidian"), &shared)?;
        unix::fs::symlink(&shared, work.join("wiki/.obsidian"))?;
        // A `PATH` with no git, or with a git that fails as git fails in a
        // repository it refuses, or that fails only to list the index.
        let bin = sandbox.home().join("bin");
        fs::create_dir(&bin)?;
        let script = match git {
            "git failing" => Some(
                "#!/bin/sh\necho 'fatal: detected dubious ownership' >&2\nexit 128\n".to_owned(),
            ),
            "git failing silently" => Some("#!/bin/sh\nexit 128\n".to_owned()),
            "git failing to list the index" => {
                let search = env::var_os("PATH").unwrap_or_default();
                let search = search
                    .to_str()
                    .expect("the harness's `PATH` should be UTF-8");
                Some(format!(
                    "#!/bin/sh\ncase \" $* \" in *' --stage '*) echo 'fatal: index file corrupt' \
                    >&2; exit 128;; esac\nPATH='{search}' exec git \"$@\"\n"
                ))
            }
            _ => None,
        };
        if let Some(script) = script {
            let stand_in = bin.join("git");
            fs::write(&stand_in, script)?;
            fs::set_permissions(&stand_in, Permissions::from_mode(0o755))?;
        }
        let before = tree(&work)?;
        let mut run = sandbox.command(&["config", "--path", "wiki"]);
        run.env("OFFLINE_MODE", "true").env("PATH", &bin);
        let output = sandbox.observe(run)?;
        if repository {
            let said = match git {
                "git missing" => "git was not found",
                "git failing" => "fatal: detected dubious ownership",
                "git failing silently" => "git ended with exit status: 128",
                _ => "fatal: index file corrupt",
            };
            assert_eq!(output.status.code(), Some(2), "{git}: {output}");
            assert_eq!(
                output.stderr,
                format!(
                    "error: Cannot install the Obsidian config: .obsidian is a symlink, and git \
                    could not tell whether it is tracked ({said}).\n"
                ),
                "{git}"
            );
            assert_eq!(tree(&work)?, before, "{git}");
        } else {
            assert!(
                output.status.success(),
                "{git} outside a repository: {output}"
            );
            assert!(shared.join("plugins/wiki-root-links/main.js").is_file());
        }
    }
    Ok(())
}

/// Checks that an offline `init` passes over a folder where a run online
/// writes a downloaded plugin's `main.js`: it downloads nothing, so it says
/// to run `wiki config` online, exits 0 and leaves the folder as it was.
#[test]
fn init_offline_takes_a_folder_at_a_downloaded_asset() -> TestResult {
    let sandbox = Sandbox::new()?;
    let plugin = sandbox
        .work()
        .join("wiki/.obsidian/plugins/obsidian-front-matter-title-plugin");
    fs::create_dir_all(plugin.join("main.js"))?;
    let mut run = sandbox.command(&["init", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert!(output.status.success(), "{output}");
    assert!(
        output.stderr.ends_with(
            "warning: Skipped obsidian-front-matter-title-plugin download (OFFLINE_MODE). \
            Re-run `wiki config` online to finish setup.\n"
        ),
        "{output}"
    );
    assert!(sandbox.work().join("wiki/_index.md").is_file());
    assert!(plugin.join("main.js").is_dir());
    Ok(())
}

/// Checks that `init` seeds a settings file over a broken link that stood
/// at its name before the run: the link reaches no file, so the run reads
/// it as a missing file, and it was not made during the run.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds and reads the one the run writes"
)]
fn init_seeds_over_a_settings_link_that_stood_before_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let wiki = sandbox.work().join("wiki");
    fs::create_dir_all(wiki.join("core"))?;
    fs::write(wiki.join("core/design.md"), "# Design\n\nBody.\n")?;
    fs::create_dir(wiki.join(".wiki"))?;
    unix::fs::symlink("missing.json", wiki.join(".wiki/settings.json"))?;
    let mut run = sandbox.command(&["init", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert!(output.status.success(), "{output}");
    let settings = wiki.join(".wiki/settings.json");
    assert!(!fs::symlink_metadata(&settings)?.is_symlink());
    assert!(fs::read_to_string(&settings)?.contains("\"naming\""));
    Ok(())
}

/// Checks that `init` says its settings warnings ahead of the notice of a
/// gitignore fence git cannot draw, in a repository git cannot read: the
/// walk runs before the settings file is written, and its notice waits for
/// the warnings, which lead.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds"
)]
fn init_says_its_settings_warnings_before_an_unavailable_fence() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    fs::write(sandbox.work().join(".git/HEAD"), "not a ref\n")?;
    let wiki = sandbox.work().join("wiki");
    fs::create_dir_all(wiki.join("core"))?;
    fs::write(wiki.join("core/design.md"), "# Design\n\nBody.\n")?;
    let mut run = sandbox.command(&["init", "--path", "wiki", "--settings", r#"{"nameing": {}}"#]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert!(output.status.success(), "{output}");
    assert!(
        output.stderr.starts_with(
            "warning: .wiki/settings.json: unknown key 'nameing' (ignored)\n\
            warning: Gitignore fence unavailable: `git check-ignore` failed inside the enclosing \
            repository (is git installed?); indexing proceeds unfenced, so paths the repository \
            ignores are adopted\n"
        ),
        "{output}"
    );
    Ok(())
}

/// Returns every entry below `root` with what it is and its mode, a link
/// with its target and a file with its bytes, in the order of their paths.
/// git's own folder is left out but for its config, which the wiring of the
/// merge driver writes.
fn tree(root: &Path) -> TestResult<Vec<(PathBuf, String)>> {
    let mut entries = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?.to_path_buf();
            if relative.starts_with(".git") && relative != Path::new(".git/config") {
                if relative == Path::new(".git") {
                    pending.push(path);
                }
                continue;
            }
            let metadata = fs::symlink_metadata(&path)?;
            let mode = metadata.permissions().mode();
            let kind = if metadata.is_symlink() {
                format!("link to {}", fs::read_link(&path)?.display())
            } else if metadata.is_dir() {
                pending.push(path.clone());
                "folder".to_owned()
            } else if metadata.is_file() {
                match fs::read(&path) {
                    Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                    Err(_) => "unreadable".to_owned(),
                }
            } else {
                "other".to_owned()
            };
            entries.push((relative, format!("{mode:o} {kind}")));
        }
    }
    entries.sort();
    Ok(entries)
}

/// Writes into `folder` the files git reads as a bare repository, whose
/// config names, as `core.fsmonitor`, a command that appends to a marker in
/// the sandbox's home, and returns the marker, which exists once git runs
/// the command.
#[expect(
    clippy::disallowed_methods,
    reason = "the helper writes the files of the tree a test builds"
)]
fn plant_bare_repository(sandbox: &Sandbox, folder: &Path) -> TestResult<PathBuf> {
    let marker = sandbox.home().join("marker");
    let command = sandbox.home().join("command");
    fs::write(
        &command,
        format!("#!/bin/sh\necho ran >> '{}'\n", marker.display()),
    )?;
    fs::set_permissions(&command, Permissions::from_mode(0o755))?;
    fs::write(folder.join("HEAD"), "ref: refs/heads/main\n")?;
    fs::write(
        folder.join("config"),
        format!(
            "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = .\n\t\
            fsmonitor = {}\n",
            command.display()
        ),
    )?;
    for name in ["objects", "refs"] {
        fs::create_dir(folder.join(name))?;
        fs::write(folder.join(name).join("keep"), "")?;
    }
    Ok(marker)
}

/// Returns a `PATH` whose git drops `safe.bareRepository`, as git before 2.38
/// ignores the setting, and hands every call to the harness's own git.
#[expect(
    clippy::disallowed_methods,
    reason = "the helper writes a stand-in git, which runs git from the harness's own `PATH`"
)]
fn old_git_path(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let bin = sandbox.home().join("old-git");
    fs::create_dir(&bin)?;
    let search = env::var_os("PATH").unwrap_or_default();
    let search = search
        .to_str()
        .expect("the harness's `PATH` should be UTF-8");
    let stand_in = bin.join("git");
    fs::write(
        &stand_in,
        format!(
            "#!/bin/sh\noption=\nfor arg; do\n  shift\n  if [ \"$arg\" = -c ]; then option=-c; \
            continue; fi\n  if [ -n \"$option\" ]; then\n    option=\n    [ \"$arg\" = \
            safe.bareRepository=explicit ] && continue\n    set -- \"$@\" -c\n  fi\n  set -- \
            \"$@\" \"$arg\"\ndone\nPATH='{search}' exec git \"$@\"\n"
        ),
    )?;
    fs::set_permissions(&stand_in, Permissions::from_mode(0o755))?;
    Ok(bin)
}

/// Returns every entry below `root` read through its links, a file with its
/// bytes and a folder with none, in the order of their paths: a linked
/// folder is walked and a linked file read, so a tree reads as it would
/// with each link's target in its place.
fn resolved(root: &Path) -> TestResult<Vec<(PathBuf, Option<Vec<u8>>)>> {
    let mut entries = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?.to_path_buf();
            if fs::metadata(&path)?.is_dir() {
                pending.push(path);
                entries.push((relative, None));
            } else {
                entries.push((relative, Some(fs::read(&path)?)));
            }
        }
    }
    entries.sort();
    Ok(entries)
}
