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

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;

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
/// index held in memory, the word-count cache, the paths the install of the
/// staged config makes and the vault files it merges, and the attributes
/// files the wiring of the merge driver reads. The tree stays as it was: no
/// settings file, root index, staged config, vault file, attributes line or
/// git config, and nothing in the folder outside the wiki that a symlink
/// leads to. Each run is online, so the paths a plugin's download writes
/// are checked, with a stand-in `curl` that fails, so no download leaves the
/// machine.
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
    let cache = format!(r#"{{"core/design.md": {{"words": {}}}}}"#, "9".repeat(5000));
    let deep = format!(r#"{{"x": {}{}}}"#, "[".repeat(600), "]".repeat(600));
    let digits = format!(r#"{{"x": {}}}"#, "9".repeat(5000));
    let rows: [(&str, &str, &[u8], String); 51] = [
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
            "link",
            b"../../victim/settings.json",
            "Cannot install the Obsidian config: .obsidian/app.json is a symlink.".to_owned(),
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
            "link",
            b"../../../victim/settings.json",
            "Cannot install the Obsidian config: .wiki/obsidian/app.json is a symlink.".to_owned(),
        ),
        (
            "wiki/.wiki/cache/word_counts.v2.json",
            "write",
            cache.as_bytes(),
            "Exceeds the limit (4300 digits) for integer string conversion: value has 5000 \
            digits; use sys.set_int_max_str_digits() to increase the limit"
                .to_owned(),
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
            "link",
            b"../victim",
            "Cannot install the Obsidian config: .obsidian is a symlink.".to_owned(),
        ),
        (
            "wiki/.obsidian/plugins",
            "link",
            b"../core",
            "Cannot install the Obsidian config: .obsidian/plugins is a symlink.".to_owned(),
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
            "Cannot install the Obsidian config: .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/main.js is a symlink.".to_owned(),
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
            "link",
            b"../../../../../victim/settings.json",
            "Cannot install the Obsidian config: .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json is a symlink.".to_owned(),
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
            "link",
            b"../../victim",
            "Cannot install the Obsidian config: .wiki/obsidian is a symlink.".to_owned(),
        ),
        (
            "wiki/.wiki",
            "link",
            b"../victim",
            "Cannot install the Obsidian config: .wiki is a symlink.".to_owned(),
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
            "link" => {
                if path.is_file() {
                    fs::remove_file(&path)?;
                }
                unix::fs::symlink(OsStr::from_bytes(data), &path)?;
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

/// Checks that `config` refuses an install that would stop part way, an
/// attributes file the merge driver's wiring cannot read, or a symlink
/// where either would write or read, before it writes, with `init`'s
/// checks: the run says the one line, exits 2 and leaves the tree as it
/// was, the folder outside the wiki that a link leads to among it, as a
/// clone's committed link would have the install merge its staged JSON into
/// a tool's settings there. Each run is online, so the paths a plugin's
/// download writes are checked, with a stand-in `curl` that fails, so no
/// download leaves the machine.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test runs `mkfifo` and the binary from its own `PATH`, and writes the files of \
        the tree it builds and a stand-in curl"
)]
fn config_refuses_before_its_first_write() -> TestResult {
    let install = "Cannot install the Obsidian config:";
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
            "link",
            format!("{install} .obsidian is a symlink."),
        ),
        (
            ".obsidian/community-plugins.json",
            "link",
            format!("{install} .obsidian/community-plugins.json is a symlink."),
        ),
        (
            ".wiki/obsidian/community-plugins.json",
            "link",
            format!("{install} .wiki/obsidian/community-plugins.json is a symlink."),
        ),
        (
            ".wiki/obsidian/plugins/obsidian-front-matter-title-plugin",
            "link",
            format!(
                "{install} .wiki/obsidian/plugins/obsidian-front-matter-title-plugin is a symlink."
            ),
        ),
        (
            ".wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json",
            "link",
            format!(
                "{install} .wiki/obsidian/plugins/obsidian-front-matter-title-plugin/data.json is \
                a symlink."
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
            // the folder outside, and a file to the settings in it.
            "link" => {
                let target = if path.is_dir() {
                    fs::remove_dir_all(&path)?;
                    victim.clone()
                } else {
                    fs::remove_file(&path)?;
                    victim.join("settings.json")
                };
                unix::fs::symlink(target, &path)?;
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
