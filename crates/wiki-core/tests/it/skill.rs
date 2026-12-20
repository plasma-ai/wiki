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
use wiki_core::skill::Destinations;
use wiki_core::skill::InstallSkillsError;
use wiki_core::skill::InstalledSkill;
use wiki_core::skill::LinkSkillsError;

use crate::support::TestResult;

/// Checks that an install copies the bundled skills for both agents, and that
/// a second install restores a changed copy.
#[test]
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

/// A directory traversed before `..` must survive the install. Replacing
/// it with a link would redirect the agent to the checkout.
#[test_case("../.claude/skills/wiki/.." ; "through the skill")]
#[test_case("../.claude/skills/wiki/stale/../../../shared" ; "through a subfolder")]
fn replacing_a_skill_preserves_directories_the_other_agent_needs(target: &str) -> TestResult {
    let (_guard, top) = temp_root()?;
    let root = top.join("project");
    let skill = root.join(".claude/skills/wiki");
    fs::create_dir_all(skill.join("stale"))?;
    fs::write(skill.join("draft.md"), "only copy")?;
    fs::create_dir(root.join(".agents"))?;
    unix::fs::symlink(target, root.join(".agents/skills"))?;
    let tree = top.join("tree");
    let source = tree.join("wiki/skills/wiki");
    fs::create_dir_all(&source)?;
    fs::create_dir(tree.join(".git"))?;
    fs::write(source.join("SKILL.md"), "the checkout's skill\n")?;

    assert!(matches!(
        install(&root),
        Err(InstallSkillsError::PrepareDirectory(_))
    ));
    assert!(matches!(
        link(&tree, &root),
        Err(LinkSkillsError::PrepareDirectory(_))
    ));
    assert!(skill.join("stale").is_dir());
    assert_eq!(fs::read(skill.join("draft.md"))?, b"only copy");
    assert!(!root.join(".claude/shared").exists());
    assert!(!source.is_symlink());
    assert_eq!(
        fs::read(source.join("SKILL.md"))?,
        b"the checkout's skill\n"
    );
    Ok(())
}

/// An inaccessible second agent must leave an existing install intact.
#[test]
fn an_inaccessible_agent_prevents_a_partial_reinstall() -> TestResult {
    let (_guard, root) = temp_root()?;
    install(&root)?;
    let draft = root.join(".claude/skills/wiki/draft.md");
    fs::write(&draft, "uncommitted")?;
    let agent = root.join(".agents");
    fs::set_permissions(&agent, Permissions::from_mode(0o000))?;
    let result = install(&root);
    fs::set_permissions(&agent, Permissions::from_mode(0o755))?;
    assert!(matches!(
        result,
        Err(InstallSkillsError::PrepareDirectory(_))
    ));
    assert_eq!(fs::read_to_string(draft)?, "uncommitted");
    Ok(())
}

/// A second destination that cannot be traversed, or would be removed
/// when the first skill is replaced, must stop both modes before writing.
#[test_case("../.claude/skills/wiki/.." ; "missing directory before parent")]
#[test_case("../file/../shared" ; "file before parent")]
#[test_case("../.claude/skills/wiki" ; "the first skill is the second destination")]
#[test_case("../.claude/skills/wiki/nested" ; "the first skill contains the second destination")]
#[test_case("skills" ; "loop in the second destination")]
fn invalid_destinations_leave_both_agents_untouched(target: &str) -> TestResult {
    let (_guard, root) = temp_root()?;
    fs::create_dir(root.join(".agents"))?;
    fs::write(root.join("file"), "plain file")?;
    unix::fs::symlink(target, root.join(".agents/skills"))?;

    assert!(matches!(
        install(&root),
        Err(InstallSkillsError::PrepareDirectory(_))
    ));
    assert!(matches!(
        link(Path::new(skill::CHECKOUT_DIR), &root),
        Err(LinkSkillsError::PrepareDirectory(_))
    ));
    assert!(!root.join(".claude").exists());
    assert!(!root.join("shared").exists());
    Ok(())
}

/// One agent can reach its directory through a skill the other would replace.
#[test]
fn replacing_a_skill_preserves_links_the_other_agent_needs() -> TestResult {
    let (_guard, root) = temp_root()?;
    fs::create_dir_all(root.join(".claude/skills"))?;
    fs::create_dir(root.join(".agents"))?;
    fs::create_dir(root.join("shared"))?;
    let skill = root.join(".claude/skills/wiki");
    unix::fs::symlink(root.join("shared"), &skill)?;
    unix::fs::symlink(&skill, root.join(".agents/skills"))?;
    assert!(install(&root).is_err());
    assert!(link(Path::new(skill::CHECKOUT_DIR), &root).is_err());
    assert_eq!(fs::read_link(&skill)?, root.join("shared"));
    assert_eq!(fs::read_dir(root.join("shared"))?.count(), 0);
    Ok(())
}

/// Linking must never replace source files with links to themselves or
/// remove a checkout that happens to sit in a destination.
#[test_case("wiki/skills" ; "the source itself")]
#[test_case("wiki/skills/wiki/subfolder" ; "inside a source skill")]
#[test_case("" ; "a replacement would remove the source")]
fn a_destination_overlapping_the_checkout_preserves_the_source(target: &str) -> TestResult {
    let (_guard, root) = temp_root()?;
    let tree = root.join("tree");
    let source = tree.join("wiki/skills/wiki");
    fs::create_dir_all(&source)?;
    fs::create_dir(tree.join(".git"))?;
    fs::write(source.join("SKILL.md"), "local edits")?;
    fs::create_dir(root.join(".agents"))?;
    unix::fs::symlink(tree.join(target), root.join(".agents/skills"))?;

    assert!(matches!(
        link(&tree, &root),
        Err(LinkSkillsError::PrepareDirectory(_))
    ));
    assert!(!root.join(".claude").exists());
    assert!(!source.is_symlink());
    assert!(!source.join("subfolder").exists());
    assert_eq!(fs::read(source.join("SKILL.md"))?, b"local edits");
    Ok(())
}

/// A source link can lead to the only copy of a different skill in the
/// second agent's directory. Neither agent should be touched.
#[test]
fn a_source_link_preserves_the_installed_skills() -> TestResult {
    let (_guard, root) = temp_root()?;
    let tree = root.join("tree");
    let source = tree.join("wiki/skills");
    fs::create_dir_all(source.join("alpha"))?;
    fs::create_dir(tree.join(".git"))?;
    let installed = root.join(".agents/skills/alpha");
    fs::create_dir_all(&installed)?;
    fs::write(installed.join("SKILL.md"), "only copy")?;
    unix::fs::symlink(&installed, source.join("beta"))?;

    let result = link(&tree, &root);
    assert!(matches!(result, Err(LinkSkillsError::ReadSource(_))));
    assert!(!root.join(".claude").exists());
    assert_eq!(fs::read_to_string(installed.join("SKILL.md"))?, "only copy");
    Ok(())
}

/// Resolve the case of a new destination before installing a link that
/// could otherwise redirect writes into the source tree.
#[test]
fn a_new_destination_cannot_alias_a_skill_on_a_case_insensitive_volume() -> TestResult {
    let (_guard, root) = temp_root()?;
    let tree = root.join("tree");
    let draft = tree.join("wiki/skills/wiki/extra/wiki/draft.md");
    fs::create_dir_all(draft.parent().unwrap())?;
    fs::create_dir(tree.join(".git"))?;
    fs::write(&draft, "local edits")?;
    fs::create_dir(root.join(".agents"))?;
    unix::fs::symlink("../.claude/skills/WIKI/extra", root.join(".agents/skills"))?;
    let result = link(&tree, &root);
    if root.join("TREE").exists() {
        assert!(matches!(result, Err(LinkSkillsError::PrepareDirectory(_))));
        assert!(!root.join(".claude/skills/wiki").is_symlink());
    } else {
        assert_eq!(result?.len(), 2);
    }
    assert_eq!(fs::read(&draft)?, b"local edits");
    Ok(())
}

/// A callback failure stops the install before the next skill is written.
#[test]
fn a_failure_of_the_caller_stops_the_install_at_the_skill_it_was_handed() -> TestResult {
    let (_guard, root) = temp_root()?;
    let mut handed = Vec::new();
    let result = skill::install(&Destinations::home(&root)?, |skill| {
        handed.push(skill);
        Err(anyhow::anyhow!("the caller fails"))
    });
    assert!(result.is_err());
    assert_eq!(handed.len(), 1);
    assert!(root.join(".claude/skills").join(&handed[0].name).is_dir());
    assert_eq!(fs::read_dir(root.join(".agents/skills"))?.count(), 0);
    Ok(())
}

/// Installs the bundled skills under `root`, and returns each as placed.
fn install(root: &Path) -> Result<Vec<InstalledSkill>, InstallSkillsError> {
    let mut placed = Vec::new();
    let destinations = Destinations::home(root).map_err(InstallSkillsError::PrepareDirectory)?;
    skill::install(&destinations, |skill| {
        placed.push(skill);
        Ok::<(), InstallSkillsError>(())
    })?;
    Ok(placed)
}

/// Links the skills of the checkout `checkout` under `root`, and returns
/// each as placed.
fn link(checkout: &Path, root: &Path) -> Result<Vec<InstalledSkill>, LinkSkillsError> {
    let mut placed = Vec::new();
    let destinations = Destinations::home(root).map_err(LinkSkillsError::PrepareDirectory)?;
    skill::link(checkout, &destinations, |skill| {
        placed.push(skill);
        Ok::<(), LinkSkillsError>(())
    })?;
    Ok(placed)
}

/// Creates a temporary directory for one test and returns it with its
/// canonical path, since a temporary directory is often behind a symlink.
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
