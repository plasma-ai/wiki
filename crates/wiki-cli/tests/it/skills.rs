//! Tests for installing and refreshing the agent skill.

use std::collections::HashSet;
use std::fs;
use std::os::unix;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::os_error;
use crate::support::tree::tree;

const CLAUDE: &str = ".claude/skills/wiki";
const CODEX: &str = ".agents/skills/wiki";
const OVERLAP: &[&str] = &[CLAUDE, "would overwrite an agent's skills directory"];

/// Checks that every shipped entry has its package mode and that neither
/// copy shares files with the checkout or the other agent.
fn check_copies(root: &Path) -> TestResult {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wiki/skills/wiki");
    let entries = tree(&source)?;
    for agent in [CLAUDE, CODEX] {
        let installed = root.join(agent);
        let folder = fs::symlink_metadata(&installed)?;
        assert!(folder.is_dir(), "{installed:?}");
        assert_eq!(folder.mode() & 0o7777, 0o755);
        assert_eq!(tree(&installed)?.len(), entries.len(), "{installed:?}");
    }
    for (name, _) in entries {
        let original = source.join(&name);
        let metadata = fs::metadata(&original)?;
        let mut identities = HashSet::from([(metadata.dev(), metadata.ino())]);
        for agent in [CLAUDE, CODEX] {
            let path = root.join(agent).join(&name);
            let copy = fs::symlink_metadata(&path)?;
            assert!(identities.insert((copy.dev(), copy.ino())), "{path:?}");
            if metadata.is_dir() {
                assert!(copy.is_dir(), "{path:?}");
                assert_eq!(copy.mode() & 0o7777, 0o755, "{path:?}");
            } else {
                assert!(copy.is_file(), "{path:?}");
                assert_eq!(copy.mode() & 0o7777, 0o644, "{path:?}");
                assert_eq!(fs::read(&path)?, fs::read(&original)?, "{path:?}");
            }
        }
    }
    Ok(())
}

/// Checks that a home refresh follows dotfiles links, replaces a leaf link
/// and leaves other skills, the linked draft and the project's broken wiki alone.
#[test]
fn a_home_refresh_replaces_only_the_bundled_skill() -> TestResult {
    let sandbox = Sandbox::new()?;
    let home = sandbox.home();
    let project = sandbox.work();
    fs::create_dir(project.join(".wiki"))?;
    fs::write(project.join(".wiki/settings.json"), "broken")?;
    fs::write(project.join("SKILL.md"), "private draft")?;
    fs::create_dir(home.join(".claude"))?;
    fs::create_dir_all(home.join("shared/wiki"))?;
    fs::write(home.join("shared/wiki/obsolete"), "stale")?;
    fs::write(home.join("shared/other"), "local skill")?;
    unix::fs::symlink("../shared", home.join(".claude/skills"))?;
    sandbox.git(&home, &["init", "-q"])?;
    sandbox.git(&home, &["add", ".claude/skills"])?;
    fs::create_dir_all(home.join(".agents/skills"))?;
    unix::fs::symlink(&project, home.join(CODEX))?;
    let before = tree(&project)?;

    let output = sandbox.observe(sandbox.shell("umask 077; exec \"$0\" install"))?;
    assert!(output.status.success(), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    assert_eq!(
        output.stderr,
        "Installed wiki -> [ROOT]/home/shared/wiki.\n\
        Installed wiki -> [ROOT]/home/.agents/skills/wiki.\n"
    );
    check_copies(&home)?;
    assert_eq!(
        fs::read_link(home.join(".claude/skills"))?,
        Path::new("../shared")
    );
    assert_eq!(fs::read(home.join("shared/other"))?, b"local skill");
    assert_eq!(tree(&project)?, before);

    let skill = fs::read_to_string(home.join(CLAUDE).join("SKILL.md"))?;
    let header = skill
        .strip_prefix("---\n")
        .expect("the skill starts with frontmatter")
        .split_once("\n---\n")
        .expect("the frontmatter closes")
        .0;
    assert!(
        header
            .lines()
            .any(|line| line == "disable-model-invocation: true")
    );
    let policy = fs::read_to_string(home.join(CODEX).join("agents/openai.yaml"))?;
    assert!(policy.contains("policy:\n  allow_implicit_invocation: false\n"));
    Ok(())
}

/// Checks that a blocked refresh preserves both installs. On retry,
/// a cleanup failure leaves a recoverable backup and both new skills.
#[test_case(&["install"], "Installed" ; "copy")]
#[test_case(&["install", "--link"], "Linked" ; "link")]
fn a_refresh_can_be_retried_after_a_permission_failure(args: &[&str], verb: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let home = sandbox.home();
    let first = home.join(".claude/skills");
    let locked = home.join(CLAUDE).join("locked");
    fs::create_dir_all(&locked)?;
    fs::write(locked.join("draft"), "old")?;
    fs::create_dir_all(home.join(CODEX))?;
    fs::write(home.join(CODEX).join("SKILL.md"), "working copy")?;
    fs::set_permissions(&first, fs::Permissions::from_mode(0o555))?;
    if fs::File::create(first.join("probe")).is_ok() {
        fs::set_permissions(&first, fs::Permissions::from_mode(0o755))?;
        return Ok(());
    }
    let denied = os_error(libc::EACCES);
    let result = sandbox.assert_refused(sandbox.command(args), &[&denied]);
    fs::set_permissions(&first, fs::Permissions::from_mode(0o755))?;
    result?;

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555))?;
    let output = sandbox.run(args)?;
    let (backup, _) = tree(&home)?
        .into_iter()
        .find(|(path, _)| path.ends_with("locked"))
        .expect("the old skill could not be removed");
    fs::set_permissions(home.join(&backup), fs::Permissions::from_mode(0o755))?;
    assert_eq!(fs::read(home.join(&backup).join("draft"))?, b"old");
    assert!(output.status.success(), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    let warning = output
        .stderr
        .strip_prefix(&format!("{verb} wiki -> [ROOT]/home/{CLAUDE}.\n"))
        .and_then(|text| text.strip_suffix(&format!("{verb} wiki -> [ROOT]/home/{CODEX}.\n")))
        .expect("both placements should be reported in order");
    let (folder, _) = warning
        .strip_prefix("warning: Could not clean up [ROOT]/home/")
        .and_then(|text| text.split_once(" after installing "))
        .expect("the warning should name the backup");
    assert!(backup.starts_with(folder), "{output}");
    assert!(warning.contains(&denied), "{output}");
    for agent in [CLAUDE, CODEX] {
        let skill = home.join(agent);
        assert_eq!(skill.is_symlink(), verb == "Linked");
        assert!(skill.join("SKILL.md").is_file());
    }
    Ok(())
}

/// Checks that both agents switch from a live checkout to independent
/// copies on the next project install, even through a local directory link.
#[test]
fn a_project_install_can_switch_between_links_and_copies() -> TestResult {
    let sandbox = Sandbox::new()?;
    let project = sandbox.work();
    sandbox.git(&project, &["init", "-q"])?;
    unix::fs::symlink("local", project.join(".claude"))?;
    fs::create_dir_all(project.join(".agents/skills"))?;
    fs::write(sandbox.home().join("draft"), "personal")?;
    unix::fs::symlink(sandbox.home(), project.join(CODEX))?;
    sandbox.git(&project, &["add", CODEX])?;
    let before = tree(&sandbox.home())?;

    let linked = sandbox.run(&["install", "--project", "--link"])?;
    assert!(linked.status.success(), "{linked}");
    assert!(linked.stdout.is_empty(), "{linked}");
    assert_eq!(
        linked.stderr,
        "Linked wiki -> [ROOT]/work/local/skills/wiki.\n\
        Linked wiki -> [ROOT]/work/.agents/skills/wiki.\n"
    );
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../wiki/skills/wiki")
        .canonicalize()?;
    for agent in [CLAUDE, CODEX] {
        let path = project.join(agent);
        assert_eq!(fs::read_link(&path)?, source);
        assert!(path.join("SKILL.md").is_file());
    }

    let copied = sandbox.run(&["install", "--project"])?;
    assert!(copied.status.success(), "{copied}");
    assert!(copied.stdout.is_empty(), "{copied}");
    check_copies(&project)?;
    assert_eq!(fs::read_link(project.join(".claude"))?, Path::new("local"));
    assert_eq!(tree(&sandbox.home())?, before);
    Ok(())
}

/// Checks that a project may track a link to the other agent's skills,
/// including a missing folder or one redirected by a local link.
#[test_case(".claude", ".agents", None ; "missing counterpart")]
#[test_case(".agents", ".claude", Some(true) ; "local counterpart")]
#[test_case(".claude", ".agents", Some(false) ; "local link to a missing folder")]
fn a_shared_skills_folder_is_installed_once(
    from: &str,
    to: &str,
    local: Option<bool>,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let project = sandbox.work();
    sandbox.git(&project, &["init", "-q"])?;
    fs::create_dir(project.join(from))?;
    let link = format!("{from}/skills");
    let other = format!("{to}/skills");
    let target = Path::new("..").join(&other);
    unix::fs::symlink(&target, project.join(&link))?;
    sandbox.git(&project, &["add", &link])?;
    let shared = if let Some(exists) = local {
        fs::create_dir(project.join(to))?;
        if exists {
            fs::create_dir(project.join("shared"))?;
        }
        unix::fs::symlink("../shared", project.join(&other))?;
        let mut command = sandbox.command(&["install", "--project"]);
        command.env("PATH", sandbox.home());
        sandbox.assert_refused(command, &["git was not found"])?;
        "shared"
    } else {
        &other
    };

    let output = sandbox.run(&["install", "--project"])?;
    assert!(output.status.success(), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    assert_eq!(
        output.stderr,
        format!("Installed wiki -> [ROOT]/work/{shared}/wiki.\n")
    );
    assert_eq!(fs::read_link(project.join(&link))?, target);
    let skill = project.join(shared).join("wiki");
    assert!(skill.join("SKILL.md").is_file());
    for agent in [CLAUDE, CODEX] {
        assert_eq!(project.join(agent).canonicalize()?, skill);
    }
    Ok(())
}

/// Checks that the sharing exception cannot redirect an install through
/// another tracked link or to a look-alike folder.
#[test_case(&[(".agents", "../home")], ".agents" ; "second agent outside")]
#[test_case(&[(".claude", ".agents")], ".claude" ; "whole agent")]
#[test_case(&[(".claude/skills", "../.agents")], ".claude/skills" ; "agent instead of skills")]
#[test_case(&[(".agents/skills", "../../home/.claude/skills")], ".agents/skills" ; "another project")]
#[test_case(&[(".claude/skills", "../.agents/skills"), (".agents/skills", "../../home")], ".claude/skills" ; "tracked counterpart")]
#[test_case(&[(".claude/skills", "../.agents/skills"), (".agents", "../home")], ".agents" ; "tracked parent of counterpart")]
fn a_project_refuses_unsafe_sharing(links: &[(&str, &str)], refused: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let project = sandbox.work();
    sandbox.git(&project, &["init", "-q"])?;
    for rel in ["wiki", "skills/wiki", CLAUDE] {
        let path = sandbox.home().join(rel);
        fs::create_dir_all(&path)?;
        fs::write(path.join("draft"), "only copy")?;
    }
    for &(name, target) in links {
        let path = project.join(name);
        fs::create_dir_all(path.parent().expect("project directory"))?;
        unix::fs::symlink(target, path)?;
        sandbox.git(&project, &["add", name])?;
    }
    if !project.join(".claude/skills").is_symlink() && !project.join(".claude").is_symlink() {
        fs::create_dir_all(project.join(CLAUDE))?;
        fs::write(project.join(CLAUDE).join("draft"), "unpublished")?;
    }
    let command = sandbox.command(&["install", "--project", "--link"]);
    sandbox.assert_refused(
        command,
        &[
            &format!("Cannot install the skill: {refused} is a symlink git tracks"),
            "hint: this link leads to",
            "share the folder",
        ],
    )
}

/// Checks that a local alias does not hide a tracked hop on the shell's
/// route or the way to the second agent, even when Git is missing.
#[test_case(false ; "agent directory")]
#[test_case(true ; "logical working directory")]
fn an_alias_does_not_hide_the_projects_tracked_link(shell: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let project = sandbox.work();
    let home = sandbox.home();
    sandbox.git(&project, &["init", "-q"])?;
    unix::fs::symlink("../home", project.join("redirect"))?;
    sandbox.git(&project, &["add", "redirect"])?;
    let (first, hint) = if shell {
        unix::fs::symlink("redirect", project.join("alias"))?;
        ("'[ROOT]/work/alias'", "cd -P")
    } else {
        fs::create_dir(project.join(".agents"))?;
        unix::fs::symlink("../redirect", project.join(".agents/skills"))?;
        (".agents/skills", "share the folder")
    };
    for missing in [false, true] {
        let mut command = sandbox.command(&["install", "--project"]);
        if shell {
            command.current_dir(&home).env("PWD", project.join("alias"));
        }
        if missing {
            command.env("PATH", &home);
            sandbox.assert_refused(command, &[first, "git was not found"])?;
        } else {
            sandbox.assert_refused(
                command,
                &["redirect", "symlink git tracks", "'[ROOT]/home'", hint],
            )?;
        }
    }
    Ok(())
}

/// Checks that a broken route to the second agent, or one that would
/// break on refresh, stops both installs before the first replacement.
#[test_case("../missing/../shared", &[".agents/skills", &os_error(libc::ENOENT)] ; "missing folder before parent")]
#[test_case("../file/../shared", &[".agents/skills", &os_error(libc::ENOTDIR)] ; "file before parent")]
#[test_case("skills", &[".agents/skills", &os_error(libc::ELOOP)] ; "loop")]
#[test_case("../.claude/skills/wiki/nested", OVERLAP ; "inside the first skill")]
#[test_case("../.claude/skills/wiki/..", OVERLAP ; "through the first skill")]
#[test_case("../.claude/skills/wiki/stale/../../../shared", OVERLAP ; "through a subdirectory")]
#[test_case("../.claude/skills/wiki/route", OVERLAP ; "through a local link")]
fn both_agents_must_still_be_reachable_after_a_refresh(target: &str, error: &[&str]) -> TestResult {
    let sandbox = Sandbox::new()?;
    let project = sandbox.work();
    let skill = project.join(CLAUDE);
    fs::create_dir_all(skill.join("stale"))?;
    fs::write(skill.join("draft"), "only copy")?;
    fs::write(project.join("file"), "file")?;
    unix::fs::symlink(sandbox.home(), skill.join("route"))?;
    fs::create_dir(project.join(".agents"))?;
    unix::fs::symlink(target, project.join(".agents/skills"))?;
    for args in [
        &["install", "--project"][..],
        &["install", "--project", "--link"],
    ] {
        sandbox.assert_refused(sandbox.command(args), error)?;
    }
    Ok(())
}

/// Checks that an unusable home fails before an install in the working directory.
#[test_case("" ; "empty")]
#[test_case("~/" ; "unexpanded tilde")]
fn a_home_install_needs_a_home(home: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["install"]);
    command.env("HOME", home);
    sandbox.assert_refused(
        command,
        &["Could not determine home directory", "--project"],
    )
}

/// Checks that relative homes resolve from the working directory.
#[test]
fn a_relative_home_resolves_from_the_working_directory() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["install"]);
    command.env("HOME", "~ada");
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    check_copies(&sandbox.work().join("~ada"))
}

/// Checks that a blocked directory reports the path and the operating system failure.
#[test]
fn a_file_in_place_of_a_directory_stops_the_install() -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::write(sandbox.home().join(".agents"), "file")?;
    sandbox.assert_refused(
        sandbox.command(&["install"]),
        &[
            "cannot prepare the skills directory",
            "[ROOT]/home/.agents/skills",
            &os_error(libc::ENOTDIR),
        ],
    )
}

/// Checks that a project install fails if the shell's directory is gone.
#[test]
fn a_removed_working_directory_prevents_a_project_install() -> TestResult {
    let sandbox = Sandbox::new()?;
    let command =
        sandbox.shell("mkdir gone && cd gone && rmdir ../gone && exec \"$0\" install --project");
    sandbox.assert_refused(command, &[&os_error(libc::ENOENT)])
}
