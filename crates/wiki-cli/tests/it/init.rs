//! Tests for `init` and `config` that v1's tests do not hold: what each
//! prints on each stream and how it exits, on a new folder, on a wiki that
//! stands, and where it refuses, in v1's order, and the modes of the files
//! they write. The comparison with v1 on
//! written trees holds the bytes of every file they write.

use std::fs;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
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
