//! Tests for the installation of the bundled skills.

use std::collections::BTreeMap;
use std::fs;
use std::fs::Permissions;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context as _;
use tempfile::TempDir;
use test_case::test_case;
use wiki_core::skill;
use wiki_core::skill::InstallSkillsError;
use wiki_core::skill::InstalledSkill;
use wiki_core::skill::LinkSkillsError;

use crate::support::TestResult;

/// Checks that an install copies the bundled skills for both agents, and that
/// a second install restores a changed copy.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn install_copies_the_bundled_skills_and_replaces_an_earlier_copy() -> TestResult {
    let (_guard, root) = temp_root()?;
    let bundled = read_tree(Path::new(skill::SOURCE_DIR))?;

    let installed = install(&root)?;
    assert_eq!(read_tree(&root.join(".claude/skills"))?, bundled);
    assert_eq!(read_tree(&root.join(".agents/skills"))?, bundled);

    let first = installed.first().context("a skill should be bundled")?;
    fs::write(first.path.join("stray.md"), "left by an earlier version")?;
    fs::remove_file(first.path.join("SKILL.md"))?;
    assert_eq!(install(&root)?, installed);
    assert_eq!(read_tree(&root.join(".claude/skills"))?, bundled);
    assert_eq!(read_tree(&root.join(".agents/skills"))?, bundled);
    Ok(())
}

/// Checks that an agent directory that is a link is resolved before it is
/// made, as v1 resolves it: a link to a folder not made yet makes that
/// folder, and agent directories that lead to one place receive one copy,
/// and one link.
#[test_case(".agents/skills", "../.claude/skills", true, &["/.claude/skills"] ; "a link to the other agent's folder")]
#[test_case(".claude/skills", "../.agents/skills", false, &["/.agents/skills"] ; "a broken link to the other agent's folder")]
#[test_case(".claude/skills", "../shared", false, &["/shared", "/.agents/skills"] ; "a broken link to a third folder")]
fn install_resolves_linked_agent_directories_before_it_makes_them(
    agent: &str,
    target: &str,
    made: bool,
    places: &[&str],
) -> TestResult {
    let (_guard, root) = temp_root()?;
    let link_path = root.join(agent);
    let parent = link_path.parent().context("an agent folder has a parent")?;
    fs::create_dir_all(parent)?;
    if made {
        fs::create_dir_all(parent.join(target))?;
    }
    unix::fs::symlink(target, &link_path)?;
    let mut names: Vec<String> = fs::read_dir(skill::SOURCE_DIR)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect::<TestResult<_>>()?;
    names.sort();
    let expected: Vec<PathBuf> = names
        .iter()
        .flat_map(|name| {
            let root = &root;
            places
                .iter()
                .map(move |place| PathBuf::from(format!("{}{place}/{name}", root.display())))
        })
        .collect();

    let installed = install(&root)?;
    let paths: Vec<PathBuf> = installed.iter().map(|skill| skill.path.clone()).collect();
    assert_eq!(paths, expected);
    for path in &paths {
        assert!(path.join("SKILL.md").is_file(), "{}", path.display());
    }
    assert_eq!(link(Path::new(skill::CHECKOUT_DIR), &root)?, installed);
    Ok(())
}

/// Checks that a skills directory that cannot be written to is a typed
/// failure that names the skill, for a copy and for a link.
#[test]
fn a_skills_directory_that_cannot_be_written_fails_with_the_skill() -> TestResult {
    let (_guard, root) = temp_root()?;
    let claude = root.join(".claude/skills");
    fs::create_dir_all(&claude)?;
    fs::set_permissions(&claude, Permissions::from_mode(0o555))?;
    let installed = install(&root);
    let linked = link(Path::new(skill::CHECKOUT_DIR), &root);
    fs::set_permissions(&claude, Permissions::from_mode(0o755))?;
    assert!(
        matches!(&installed, Err(InstallSkillsError::WriteSkill { name, .. }) if name == "wiki"),
        "{installed:?}"
    );
    assert!(
        matches!(&linked, Err(LinkSkillsError::LinkSkill { name, .. }) if name == "wiki"),
        "{linked:?}"
    );
    Ok(())
}

/// Checks that a link replaces an installed copy and points each agent at the
/// source folder, so an edit there needs no further install.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves the source folder as the installer does"
)]
fn link_points_both_agents_at_the_source_folder() -> TestResult {
    let (_guard, root) = temp_root()?;
    let source = Path::new(skill::SOURCE_DIR).canonicalize()?;
    let installed = install(&root)?;

    let linked = link(Path::new(skill::CHECKOUT_DIR), &root)?;
    assert_eq!(linked, installed);
    for skill in &linked {
        assert_eq!(fs::read_link(&skill.path)?, source.join(&skill.name));
    }
    assert_eq!(
        read_tree(&root.join(".agents/skills"))?,
        read_tree(&source)?
    );
    Ok(())
}

/// Checks that a link is made only into a git checkout: a tree that is not
/// there, which a binary built on another machine meets, and a tree that
/// holds the skills but no `.git`, as a source archive unpacked into an
/// installer's cache does, are typed failures that write nothing.
#[test_case(false, false ; "no tree")]
#[test_case(true, false ; "a tree that is no checkout")]
#[test_case(true, true ; "a checkout")]
fn link_takes_the_skills_of_a_checkout_alone(skills: bool, git: bool) -> TestResult {
    let (_guard, root) = temp_root()?;
    let tree = root.join("tree");
    let skill = tree.join("wiki/skills/demo");
    if skills {
        fs::create_dir_all(&skill)?;
        #[expect(
            clippy::disallowed_methods,
            reason = "the test writes the files of the tree it builds, which nothing reads yet"
        )]
        fs::write(skill.join("SKILL.md"), "a skill\n")?;
    }
    if git {
        fs::create_dir(tree.join(".git"))?;
    }
    let home = root.join("home");
    fs::create_dir(&home)?;

    let result = link(&tree, &home);
    if git {
        let linked = result?;
        assert_eq!(linked.len(), 2);
        for placed in &linked {
            assert_eq!(fs::read_link(&placed.path)?, skill);
        }
    } else {
        assert!(
            matches!(result, Err(LinkSkillsError::ReadSource(_))),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(&home)?.count(), 0);
    }
    Ok(())
}

/// Checks that every agent's skills directory is resolved before anything is
/// written: `.agents/skills -> ../.claude/skills/wiki/..`, with nothing at
/// `.claude/skills` or with `.claude/skills/wiki` a folder, leads to
/// `.claude/skills`, so the skill is placed there once, copied or linked,
/// and the link placed there never turns the other agent's directory into
/// the checkout's own skills folder, whose skill is left as it was.
#[test_case(false, false ; "copied with nothing at the first folder")]
#[test_case(true, false ; "copied with the skill's folder standing")]
#[test_case(false, true ; "linked with nothing at the first folder")]
#[test_case(true, true ; "linked with the skill's folder standing")]
fn every_agent_directory_is_resolved_before_the_first_write(
    standing: bool,
    linked: bool,
) -> TestResult {
    let (_guard, top) = temp_root()?;
    let root = top.join("project");
    fs::create_dir_all(root.join(".agents"))?;
    unix::fs::symlink("../.claude/skills/wiki/..", root.join(".agents/skills"))?;
    let tree = top.join("tree");
    let source = tree.join("wiki/skills/wiki");
    fs::create_dir_all(&source)?;
    fs::create_dir(tree.join(".git"))?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the files of the tree it builds"
    )]
    {
        if standing {
            fs::create_dir_all(root.join(".claude/skills/wiki"))?;
            fs::write(root.join(".claude/skills/wiki/SKILL.md"), "committed\n")?;
        }
        fs::write(source.join("SKILL.md"), "the checkout's skill\n")?;
    }

    let placed: Vec<PathBuf> = if linked {
        link(&tree, &root)?
    } else {
        install(&root)?
    }
    .into_iter()
    .filter(|skill| skill.name == "wiki")
    .map(|skill| skill.path)
    .collect();
    assert_eq!(placed, [root.join(".claude/skills/wiki")]);
    let skill = root.join(".claude/skills/wiki");
    assert_eq!(fs::symlink_metadata(&skill)?.is_symlink(), linked);
    if linked {
        assert_eq!(fs::read_link(&skill)?, source);
    }
    assert!(!fs::symlink_metadata(&source)?.is_symlink());
    assert_eq!(
        fs::read(source.join("SKILL.md"))?,
        b"the checkout's skill\n"
    );
    Ok(())
}

/// Checks that each skill is handed over as it is placed, before the next
/// agent's directory is made, so a failure there leaves the next one as it
/// was.
#[test]
fn a_failure_of_the_caller_stops_the_install_at_the_skill_it_was_handed() -> TestResult {
    let (_guard, root) = temp_root()?;
    let mut handed = Vec::new();
    let result = skill::install(&root, |skill| {
        handed.push(skill);
        Err(anyhow::anyhow!("the caller fails"))
    });
    assert!(result.is_err());
    assert_eq!(handed.len(), 1);
    assert!(root.join(".claude/skills").join(&handed[0].name).is_dir());
    assert!(!root.join(".agents").exists());
    Ok(())
}

/// Installs the bundled skills under `root`, and returns each as placed.
fn install(root: &Path) -> Result<Vec<InstalledSkill>, InstallSkillsError> {
    let mut placed = Vec::new();
    skill::install(root, |skill| {
        placed.push(skill);
        Ok::<(), InstallSkillsError>(())
    })?;
    Ok(placed)
}

/// Links the skills of the checkout `checkout` under `root`, and returns
/// each as placed.
fn link(checkout: &Path, root: &Path) -> Result<Vec<InstalledSkill>, LinkSkillsError> {
    let mut placed = Vec::new();
    skill::link(checkout, root, |skill| {
        placed.push(skill);
        Ok::<(), LinkSkillsError>(())
    })?;
    Ok(placed)
}

/// Creates a temporary directory for one test and returns it with its
/// canonical path, since a temporary directory is often behind a symlink.
#[expect(
    clippy::disallowed_methods,
    reason = "the test resolves a temporary directory it has just made"
)]
fn temp_root() -> TestResult<(TempDir, PathBuf)> {
    let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = guard.path().canonicalize()?;
    Ok((guard, root))
}

/// Reads the tree under `root` as relative paths, each with its contents when
/// it is a file.
fn read_tree(root: &Path) -> TestResult<BTreeMap<PathBuf, Option<Vec<u8>>>> {
    let mut tree = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?.to_path_buf();
            if path.is_dir() {
                tree.insert(relative, None);
                pending.push(path);
            } else {
                tree.insert(relative, Some(fs::read(&path)?));
            }
        }
    }
    Ok(tree)
}
