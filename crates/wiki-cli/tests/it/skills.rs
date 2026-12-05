//! Tests for the `install` command, which places the bundled skills.

use std::fs;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that the skill lands in both agent directories of the home
/// directory, and that each place is named on stdout, as v1 names it.
#[test]
fn install_names_each_skill_it_places_on_stdout() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["install"])?, @"
    Installed wiki -> [ROOT]/home/.claude/skills/wiki.
    Installed wiki -> [ROOT]/home/.agents/skills/wiki.
    ");
    for agent in [".claude", ".agents"] {
        let skill = sandbox.home().join(agent).join("skills/wiki/SKILL.md");
        assert!(skill.is_file(), "{} should exist", skill.display());
    }
    Ok(())
}

/// Checks that `--link` links each agent's skill to the development clone the
/// binary was built in.
#[test]
fn link_points_the_agents_at_the_development_clone() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["install", "--project", "--link"])?, @"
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

/// Checks that a failure prints one `Error:` line, with the message of each
/// cause after it, and exits 2.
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
    Error: cannot prepare the skills directory: cannot access "[ROOT]/home/.claude/skills": Not a directory (os error 20)
    [exit status: 2]
    "#);
    Ok(())
}

/// Checks that `install` with no `HOME` fails before it writes anything, and
/// reads no home from anywhere else, which would be the real one of whoever
/// runs it.
#[test]
fn install_without_a_home_fails_and_writes_nothing() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["install"]);
    command.env_remove("HOME");
    assert_snapshot!(sandbox.observe(command)?, @"
    ------- stderr -------
    Error: cannot find the home directory, because `HOME` is not set
    [exit status: 2]
    ");
    for folder in [sandbox.home(), sandbox.work()] {
        assert_eq!(fs::read_dir(&folder)?.count(), 0, "{}", folder.display());
    }
    Ok(())
}
