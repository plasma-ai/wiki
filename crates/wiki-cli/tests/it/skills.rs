//! Tests for the `install` command, which places the bundled skills.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that the skill lands in both agent directories of the home
/// directory, and that each place is named on stderr, in v1's words.
#[test]
fn install_names_each_skill_it_places_on_stderr() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["install"])?, @"
    ------- stderr -------
    Installed wiki -> [ROOT]/home/.claude/skills/wiki.
    Installed wiki -> [ROOT]/home/.agents/skills/wiki.
    ");
    for agent in [".claude", ".agents"] {
        let skill = sandbox.home().join(agent).join("skills/wiki/SKILL.md");
        assert!(skill.is_file(), "{} should exist", skill.display());
    }
    Ok(())
}

/// Checks that the skill's files and folders take the modes a package
/// installs them with whatever the umask, as v1 copies them with theirs.
#[test]
fn install_writes_the_package_modes_under_any_umask() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = sandbox.observe(sandbox.shell("umask 077; exec \"$0\" install"))?;
    assert!(output.status.success(), "{output}");
    let skill = sandbox.home().join(".claude/skills/wiki");
    for (path, mode) in [
        (skill.clone(), 0o755),
        (skill.join("SKILL.md"), 0o644),
        (skill.join("agents"), 0o755),
        (skill.join("agents/openai.yaml"), 0o644),
    ] {
        let found = fs::metadata(&path)?.permissions().mode() & 0o7777;
        assert_eq!(found, mode, "{}", path.display());
    }
    Ok(())
}

/// Checks that `--link` links each agent's skill to the development clone the
/// binary was built in.
#[test]
fn link_points_the_agents_at_the_development_clone() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["install", "--project", "--link"])?, @"
    ------- stderr -------
    Linked wiki -> [ROOT]/work/.claude/skills/wiki.
    Linked wiki -> [ROOT]/work/.agents/skills/wiki.
    ");
    let skill = sandbox.work().join(".claude/skills/wiki");
    assert!(skill.is_symlink(), "{} should be a link", skill.display());
    assert!(
        skill.join("SKILL.md").is_file(),
        "{} should resolve",
        skill.display()
    );
    Ok(())
}

/// Checks that a failure prints one `error:` line, with the message of each
/// cause after it, as v1 prints a failure of `install`, and exits 2.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_failure_prints_one_error_line() -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::write(
        sandbox.home().join(".claude"),
        "a file where a directory belongs",
    )?;
    assert_snapshot!(sandbox.run(&["install"])?, @r#"
    ------- stderr -------
    error: cannot prepare the skills directory: cannot access "[ROOT]/home/.claude/skills": Not a directory (os error 20)
    [exit status: 2]
    "#);
    Ok(())
}

/// Checks that `install` under a `HOME` of `~` fails before it writes
/// anything, with the hint of its remedy, as `pathlib` finds no home there,
/// rather than writing under a folder of that name.
#[test]
fn install_without_a_home_fails_and_writes_nothing() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["install"]);
    command.env("HOME", "~");
    assert_snapshot!(sandbox.observe(command)?, @"
    ------- stderr -------
    error: Could not determine home directory.
    hint: pass `--project` to install into the current directory
    [exit status: 2]
    ");
    for folder in [sandbox.home(), sandbox.work()] {
        assert_eq!(fs::read_dir(&folder)?.count(), 0, "{}", folder.display());
    }
    Ok(())
}

/// Checks that an agent's skills folder that is a link to a folder not made
/// yet, such as the other agent's, is followed and made, as v1 resolves it,
/// and that the skill lands there once.
#[test]
fn install_follows_a_skills_link_to_a_folder_not_made_yet() -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::create_dir(sandbox.home().join(".claude"))?;
    unix::fs::symlink("../.agents/skills", sandbox.home().join(".claude/skills"))?;
    assert_snapshot!(sandbox.run(&["install"])?, @"
    ------- stderr -------
    Installed wiki -> [ROOT]/home/.agents/skills/wiki.
    ");
    let skill = sandbox.home().join(".agents/skills/wiki/SKILL.md");
    assert!(skill.is_file(), "{} should exist", skill.display());
    Ok(())
}

/// Checks that a relative `HOME` is read from the working folder, as v1's
/// `Path.resolve` reads it.
#[test]
fn install_reads_a_relative_home_from_the_working_folder() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["install"]);
    command.env("HOME", "../home");
    assert_snapshot!(sandbox.observe(command)?, @"
    ------- stderr -------
    Installed wiki -> [ROOT]/home/.claude/skills/wiki.
    Installed wiki -> [ROOT]/home/.agents/skills/wiki.
    ");
    Ok(())
}

/// Checks that `install --project` in a working folder that is gone fails
/// before it writes anything, in the words of Python's `Path.cwd()`.
#[test]
fn install_into_a_working_folder_that_is_gone_fails() -> TestResult {
    let sandbox = Sandbox::new()?;
    let command =
        sandbox.shell("mkdir gone && cd gone && rmdir ../gone && exec \"$0\" install --project");
    assert_snapshot!(sandbox.observe(command)?, @"
    ------- stderr -------
    error: [Errno 2] No such file or directory
    [exit status: 2]
    ");
    assert_eq!(fs::read_dir(sandbox.work())?.count(), 0);
    Ok(())
}
