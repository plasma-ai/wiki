//! Tests for skill sources, destinations and interrupted installs.

use std::fs;
use std::os::unix;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use test_case::test_case;
use wiki_core::Context;
use wiki_core::skill;
use wiki_core::skill::Destinations;
use wiki_core::skill::InstallSkillsError;
use wiki_core::skill::InstalledSkill;
use wiki_core::skill::LinkSkillsError;
use wiki_core::skill::ProjectLinkError;
use wiki_core::tracked;
use wiki_core::tracked::LinkedWikiError;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;

use crate::support;
use crate::support::TestResult;
use crate::support::files;

/// Checks that only a checkout supplies editable skills. Folders without
/// a top-level SKILL.md leave personal drafts untouched.
#[test]
fn link_installs_only_checkout_skills_in_name_order() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let checkout = root.join("checkout");
    let skills = checkout.join("wiki/skills");
    let personal = root.join(".agents/skills/personal");
    files(&personal, &[("SKILL.md", "draft")])?;
    files(
        &skills,
        &[
            ("zebra/SKILL.md", "zebra"),
            ("ant/SKILL.md", "ant"),
            ("personal/.DS_Store", "metadata"),
            ("personal/docs/SKILL.md", "example"),
        ],
    )?;
    let destinations = Destinations::home(&root)?;
    let archive = skill::link::<LinkSkillsError>(&checkout, &destinations, |_| Ok(()));
    assert!(matches!(archive, Err(LinkSkillsError::ReadSource(_))));
    assert!(!root.join(".claude").exists());
    assert_eq!(fs::read_dir(root.join(".agents/skills"))?.count(), 1);

    fs::create_dir(checkout.join(".git"))?;
    let mut placed = Vec::new();
    skill::link::<LinkSkillsError>(&checkout, &destinations, |skill| {
        placed.push(skill.name);
        Ok(())
    })?;
    assert_eq!(placed, ["ant", "ant", "zebra", "zebra"]);
    fs::write(skills.join("zebra/SKILL.md"), "revision")?;
    for agent in [".claude/skills", ".agents/skills"] {
        let installed = root.join(agent);
        assert_eq!(fs::read_link(installed.join("ant"))?, skills.join("ant"));
        assert_eq!(fs::read(installed.join("zebra/SKILL.md"))?, b"revision");
    }
    assert_eq!(fs::read(personal.join("SKILL.md"))?, b"draft");
    Ok(())
}

/// Checks that creating a destination cannot redirect later writes into
/// the checkout on a volume that treats WIKI and wiki as the same name.
#[test]
fn a_new_destination_cannot_alias_the_first_skill() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let checkout = root.join("checkout");
    let source = checkout.join("wiki/skills/wiki/extra/wiki");
    files(&source, &[("draft", "local edits")])?;
    fs::create_dir(checkout.join(".git"))?;
    fs::write(checkout.join("wiki/skills/wiki/SKILL.md"), "wiki")?;
    fs::create_dir(root.join(".agents"))?;
    unix::fs::symlink("../.claude/skills/WIKI/extra", root.join(".agents/skills"))?;

    let destinations = Destinations::home(root)?;
    let result = skill::link::<LinkSkillsError>(&checkout, &destinations, |_| Ok(()));
    if root.join("CHECKOUT").exists() {
        assert!(matches!(result, Err(LinkSkillsError::PrepareDirectory(_))));
        assert!(!root.join(".claude/skills/wiki").is_symlink());
    } else {
        result?;
        for agent in [".claude", ".agents"] {
            assert!(root.join(agent).join("skills/wiki").is_symlink());
        }
    }
    assert_eq!(fs::read(source.join("draft"))?, b"local edits");
    Ok(())
}

/// Checks that the caller sees each completed placement before the next
/// write, and can stop the install without losing the second agent's draft.
#[test_case(false ; "copy")]
#[test_case(true ; "link")]
fn a_failed_report_stops_after_the_first_placement(link: bool) -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let second = root.join(".agents/skills/wiki");
    files(&second, &[("draft", "unpublished")])?;
    let destinations = Destinations::home(&root)?;
    let stop = |installed: InstalledSkill| -> TestResult {
        assert_eq!(installed.path, root.join(".claude/skills/wiki"));
        assert!(installed.path.join("SKILL.md").is_file());
        anyhow::bail!("cannot report placement")
    };
    let result = if link {
        skill::link(Path::new(skill::CHECKOUT_DIR), &destinations, stop)
    } else {
        skill::install(&destinations, stop)
    };
    assert_eq!(
        result.expect_err("failed report").to_string(),
        "cannot report placement"
    );
    assert_eq!(fs::read(second.join("draft"))?, b"unpublished");
    Ok(())
}

#[derive(Clone, Copy)]
enum Change {
    Removed,
    Redirected,
    Replaced,
}

/// Checks that the second installation only touches the directory that
/// was checked before the first successful placement.
#[test_case(false, Change::Removed ; "copy")]
#[test_case(true, Change::Removed ; "link")]
#[test_case(false, Change::Redirected ; "redirected copy")]
#[test_case(true, Change::Redirected ; "redirected link")]
#[test_case(false, Change::Replaced ; "replaced copy directory")]
#[test_case(true, Change::Replaced ; "replaced link directory")]
fn a_late_failure_names_the_unplaced_skill(link: bool, change: Change) -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let other = root.join("other");
    let second = root.join(".agents/skills");
    files(&other, &[("wiki/SKILL.md", "only copy")])?;
    let destinations = Destinations::home(root)?;
    let remove_second = |_: InstalledSkill| -> TestResult {
        fs::remove_dir(&second)?;
        match change {
            Change::Removed => {}
            Change::Redirected => unix::fs::symlink(&other, &second)?,
            Change::Replaced => fs::rename(&other, &second)?,
        }
        Ok(())
    };
    if link {
        let error = skill::link(Path::new(skill::CHECKOUT_DIR), &destinations, remove_second)
            .expect_err("second directory is gone");
        assert!(
            matches!(error.downcast_ref(), Some(LinkSkillsError::LinkSkill { name, .. }) if name == "wiki"),
            "{error}"
        );
    } else {
        let error =
            skill::install(&destinations, remove_second).expect_err("second directory is gone");
        assert!(
            matches!(error.downcast_ref(), Some(InstallSkillsError::WriteSkill { name, .. }) if name == "wiki"),
            "{error}"
        );
    }
    assert!(root.join(".claude/skills/wiki/SKILL.md").is_file());
    let folder = if matches!(change, Change::Replaced) {
        second
    } else {
        other
    };
    assert_eq!(fs::read(folder.join("wiki/SKILL.md"))?, b"only copy");
    Ok(())
}

/// Checks that both writers distinguish an interrupted link check from
/// a failure to start Git.
#[test_case(true ; "interrupted")]
#[test_case(false ; "nonexecutable git")]
fn a_failed_link_check_stops_both_writers(stopped: bool) -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    fs::create_dir(root.join(".git"))?;
    unix::fs::symlink("shared", root.join(".agents"))?;
    unix::fs::symlink("settings", root.join(".wiki"))?;
    let interrupted = AtomicBool::new(stopped);
    let git = if stopped {
        support::git()
    } else {
        fs::write(root.join("git"), "")?;
        support::git_on(root.as_os_str())
    };
    let links = TrackedLinks::new(&git, Context::new(&interrupted));

    let project = Destinations::project(&links, &root, None);
    let wiki = tracked::refuse_linked_wiki(&links, &[], &root, Writes::Settings);
    if stopped {
        assert!(
            matches!(project, Err(ProjectLinkError::Interrupted(_))),
            "{project:?}"
        );
        assert!(
            matches!(wiki, Err(LinkedWikiError::Interrupted(_))),
            "{wiki:?}"
        );
    } else {
        assert!(
            matches!(project, Err(ProjectLinkError::Git(_))),
            "{project:?}"
        );
        assert!(matches!(wiki, Err(LinkedWikiError::Git(_))), "{wiki:?}");
    }
    Ok(())
}
