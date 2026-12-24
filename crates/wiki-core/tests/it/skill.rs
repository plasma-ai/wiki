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

/// Checks that only a checkout can supply editable skills and that a
/// directory without its own SKILL.md never replaces an installed skill.
#[test_case(None ; "empty folder")]
#[test_case(Some(".DS_Store") ; "desktop metadata")]
#[test_case(Some("docs/SKILL.md") ; "nested example")]
fn link_installs_only_skills_from_a_checkout_in_name_order(extra: Option<&str>) -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let checkout = root.join("checkout");
    let skills = checkout.join("wiki/skills");
    let personal = root.join(".agents/skills/personal");
    fs::create_dir_all(&personal)?;
    fs::write(personal.join("SKILL.md"), "draft")?;
    let destinations = Destinations::home(&root)?;

    for archive in [false, true] {
        if archive {
            fs::create_dir_all(skills.join("personal/docs"))?;
            if let Some(extra) = extra {
                fs::write(skills.join("personal").join(extra), "unrelated")?;
            }
            fs::create_dir_all(skills.join("zebra"))?;
            fs::write(skills.join("zebra/SKILL.md"), "zebra")?;
            fs::create_dir_all(skills.join("ant/docs"))?;
            fs::write(skills.join("ant/SKILL.md"), "ant")?;
            fs::write(skills.join("ant/docs/guide.md"), "ant")?;
        }
        let result = skill::link::<LinkSkillsError>(&checkout, &destinations, |_| Ok(()));
        assert!(
            matches!(result, Err(LinkSkillsError::ReadSource(_))),
            "{result:?}"
        );
        assert!(!root.join(".claude").exists());
        assert_eq!(fs::read_dir(root.join(".agents/skills"))?.count(), 1);
    }

    fs::create_dir(checkout.join(".git"))?;
    let mut placed = Vec::new();
    skill::link::<LinkSkillsError>(&checkout, &destinations, |skill| {
        placed.push(skill);
        Ok(())
    })?;
    let mut expected = Vec::new();
    for name in ["ant", "zebra"] {
        for agent in [".claude", ".agents"] {
            let path = root.join(agent).join("skills").join(name);
            assert_eq!(fs::read_link(&path)?, skills.join(name));
            expected.push(InstalledSkill {
                name: name.to_owned(),
                path,
                warning: None,
            });
        }
    }
    assert_eq!(placed, expected);
    fs::write(skills.join("zebra/SKILL.md"), "revision")?;
    assert_eq!(
        fs::read(root.join(".claude/skills/zebra/SKILL.md"))?,
        b"revision"
    );
    assert_eq!(fs::read(personal.join("SKILL.md"))?, b"draft");
    Ok(())
}

/// Checks that a broken route to the second agent stops the install before
/// the first agent's skill can be replaced.
#[test_case("../missing/../shared" ; "missing folder before parent")]
#[test_case("../file/../shared" ; "file before parent")]
#[test_case("skills" ; "loop")]
fn both_destinations_must_be_reachable(target: &str) -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let first = root.join(".claude/skills/wiki");
    fs::create_dir_all(&first)?;
    fs::write(first.join("draft"), "only copy")?;
    fs::write(root.join("file"), "file")?;
    fs::create_dir(root.join(".agents"))?;
    unix::fs::symlink(target, root.join(".agents/skills"))?;

    let error = Destinations::home(root).expect_err("broken second destination");
    assert_eq!(error.path, root.join(".agents/skills"));
    assert_eq!(fs::read(first.join("draft"))?, b"only copy");
    assert!(!root.join("shared").exists());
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
    fs::create_dir_all(&source)?;
    fs::create_dir(checkout.join(".git"))?;
    fs::write(checkout.join("wiki/skills/wiki/SKILL.md"), "wiki")?;
    fs::write(source.join("draft"), "local edits")?;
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
    fs::create_dir_all(&second)?;
    fs::write(second.join("draft"), "unpublished")?;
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
    fs::create_dir_all(other.join("wiki"))?;
    fs::write(other.join("wiki/SKILL.md"), "only copy")?;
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
