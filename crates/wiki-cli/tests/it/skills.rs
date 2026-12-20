//! Tests for the `install` command, which places the bundled skills.

use std::fs;
use std::fs::Permissions;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::tree::tree;

/// The hint of the refusal of a symlink git tracks on a project's skill
/// paths, after where the link leads.
const SHARE_HINT: &str = "if you made it, share the folder through a symlink git does not track";

/// The paths of a project the install writes the skill through.
const PROJECT_PATHS: [&str; 4] = [".claude", ".claude/skills", ".agents", ".agents/skills"];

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

/// Checks that `install --project` refuses a symlink git tracks where it
/// writes the skill through one, at an agent's folder or its skills folder,
/// copied or with `--link`: a clone's committed link there would have the
/// install write, and replace, the skill wherever it leads, outside the
/// repository. The run says the refusal and where the link leads, exits 2
/// and leaves the tree as it was, the folder the link leads to and the
/// other agent's folders among it, as each refusal comes before the first
/// write.
#[test]
fn install_into_a_project_refuses_a_link_git_tracks() -> TestResult {
    for planted in PROJECT_PATHS {
        for link in [false, true] {
            let sandbox = Sandbox::new()?;
            let work = sandbox.work();
            let project = work.join("project");
            let victim = work.join("victim");
            fs::create_dir_all(&project)?;
            fs::create_dir(&victim)?;
            sandbox.git(&project, &["init", "-q"])?;
            let path = project.join(planted);
            let parent = path
                .parent()
                .expect("a planted path should lie in a folder");
            fs::create_dir_all(parent)?;
            unix::fs::symlink(&victim, &path)?;
            sandbox.git(&project, &["add", "--", planted])?;
            let before = tree(&work)?;
            let mut args = vec!["install", "--project"];
            if link {
                args.push("--link");
            }
            let mut run = sandbox.command(&args);
            run.current_dir(&project);
            let output = sandbox.observe(run)?;
            assert_eq!(output.status.code(), Some(2), "{planted} {link}: {output}");
            assert_eq!(
                output.stderr,
                format!(
                    "error: Cannot install the skill: {planted} is a symlink git tracks.\nhint: \
                    this link leads to '[ROOT]/work/victim'; {SHARE_HINT}\n"
                ),
                "{planted} {link}"
            );
            assert_eq!(tree(&work)?, before, "{planted} {link}");
        }
    }
    Ok(())
}

/// An untracked link can lead through a second link that the repository
/// tracks. Both an agent folder and the shell's route need the full check.
#[test]
fn project_install_checks_each_hop_of_an_untracked_link() -> TestResult {
    for through_pwd in [false, true] {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let shared = work.join("shared");
        fs::create_dir(&shared)?;
        sandbox.git(&work, &["init", "-q"])?;
        unix::fs::symlink("shared", work.join("redirect"))?;
        sandbox.git(&work, &["add", "--", "redirect"])?;
        let mut run = sandbox.command(&["install", "--project"]);
        if through_pwd {
            let alias = work.join("alias");
            unix::fs::symlink("redirect", &alias)?;
            run.current_dir(&shared).env("PWD", alias);
        } else {
            fs::create_dir(work.join(".agents"))?;
            unix::fs::symlink("../redirect", work.join(".agents/skills"))?;
        }
        let before = tree(&work)?;
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert!(
            output.stderr.contains("redirect") && output.stderr.contains("is a symlink git tracks"),
            "{output}"
        );
        assert_eq!(tree(&work)?, before);
    }
    Ok(())
}

/// Checks that `install --project` writes the skill through a symlink git
/// does not track, the user's own, such as a skills folder shared between
/// projects: in a repository that does not track it and outside a
/// repository, copied or, with `--link`, linked, the run exits 0, the skill
/// lands where the link leads and the link stands.
#[test]
fn install_into_a_project_follows_a_link_git_does_not_track() -> TestResult {
    let rows = [
        (".claude", "untracked", false),
        (".claude/skills", "untracked", false),
        (".agents", "untracked", false),
        (".agents/skills", "untracked", false),
        (".claude/skills", "untracked", true),
        (".claude", "outside git", false),
        (".agents/skills", "outside git", true),
    ];
    for (planted, kind, link) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let project = work.join("project");
        let shared = work.join("shared");
        fs::create_dir_all(&project)?;
        fs::create_dir(&shared)?;
        if kind != "outside git" {
            sandbox.git(&project, &["init", "-q"])?;
        }
        let path = project.join(planted);
        let parent = path
            .parent()
            .expect("a planted path should lie in a folder");
        fs::create_dir_all(parent)?;
        unix::fs::symlink(&shared, &path)?;
        let mut args = vec!["install", "--project"];
        if link {
            args.push("--link");
        }
        let mut run = sandbox.command(&args);
        run.current_dir(&project);
        let output = sandbox.observe(run)?;
        assert!(output.status.success(), "{planted} {kind} {link}: {output}");
        let skills = if planted.ends_with("skills") {
            shared.clone()
        } else {
            shared.join("skills")
        };
        let skill = skills.join("wiki");
        assert!(skill.join("SKILL.md").is_file(), "{planted} {kind} {link}");
        assert_eq!(skill.is_symlink(), link, "{planted} {kind} {link}");
        assert!(
            fs::symlink_metadata(&path)?.is_symlink(),
            "{planted} {kind}"
        );
        assert!(!sandbox.home().join(".claude").exists(), "{planted} {kind}");
    }
    Ok(())
}

/// Checks that `install --project` refuses a link in a repository where git
/// cannot tell of it. git may be missing from the `PATH`, fail, or name
/// a working tree that is gone. The run says why git could not tell,
/// exits 2 and leaves the tree as it was.
/// Outside a repository, where git tracks nothing, the link is followed
/// without git.
#[test]
fn install_into_a_project_refuses_a_link_where_git_cannot_answer() -> TestResult {
    for (git, repository) in [
        ("git missing", true),
        ("git failing", true),
        ("missing working tree", true),
        ("git missing", false),
    ] {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let project = work.join("project");
        let shared = work.join("shared");
        fs::create_dir_all(&project)?;
        fs::create_dir(&shared)?;
        if repository {
            sandbox.git(&project, &["init", "-q"])?;
        }
        unix::fs::symlink("../shared", project.join(".claude"))?;
        // A `PATH` with no git, or one that refuses the repository or names
        // a missing working tree.
        let bin = sandbox.home().join("bin");
        fs::create_dir(&bin)?;
        let script = match git {
            "git failing" => {
                Some("#!/bin/sh\necho 'fatal: detected dubious ownership' >&2\nexit 128\n")
            }
            "missing working tree" => Some("#!/bin/sh\necho \"$PWD/gone\"\n"),
            _ => None,
        };
        if let Some(script) = script {
            let stand_in = bin.join("git");
            fs::write(&stand_in, script)?;
            fs::set_permissions(&stand_in, Permissions::from_mode(0o755))?;
        }
        let before = tree(&work)?;
        let mut run = sandbox.command(&["install", "--project"]);
        run.current_dir(&project).env("PATH", &bin);
        let output = sandbox.observe(run)?;
        if repository {
            let said = match git {
                "git missing" => "git was not found",
                "missing working tree" => "git names a different working tree",
                _ => "fatal: detected dubious ownership",
            };
            assert_eq!(output.status.code(), Some(2), "{git}: {output}");
            assert_eq!(
                output.stderr,
                format!(
                    "error: Cannot install the skill: .claude is a symlink, and git could not \
                    tell whether it is tracked ({said}).\n"
                ),
                "{git}"
            );
            assert_eq!(tree(&work)?, before, "{git}");
        } else {
            assert!(output.status.success(), "{git}: {output}");
            assert!(shared.join("skills/wiki/SKILL.md").is_file());
        }
    }
    Ok(())
}

/// Checks that `install --project` in a folder reached through a symlink git
/// tracks refuses it where `PWD` names that path: a shell that changes into
/// `proj` through a clone's committed link keeps the path it took in `PWD`,
/// while the process sees only the folder the link leads to, where the
/// install would write the skill. The run says the refusal and where the
/// link leads, exits 2 and leaves the tree as it was, and where git is
/// missing it says git could not tell. A link git does not track on that
/// path is followed, and where `PWD` is unset, as a program that starts the
/// command in a folder of its own may leave it, the run has no path but the
/// folder's own, and so installs there.
#[test]
fn install_into_a_project_reached_through_a_link_git_tracks_is_refused() -> TestResult {
    let rows = [
        (Some("clone/proj"), "tracked", true),
        (Some("clone/proj"), "git missing", true),
        (Some("clone/proj"), "untracked", false),
        (None, "tracked", false),
    ];
    for (pwd, kind, refused) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let clone = work.join("clone");
        let decoy = work.join("decoy");
        fs::create_dir(&clone)?;
        fs::create_dir(&decoy)?;
        sandbox.git(&clone, &["init", "-q"])?;
        unix::fs::symlink("../decoy", clone.join("proj"))?;
        if kind != "untracked" {
            sandbox.git(&clone, &["add", "--", "proj"])?;
        }
        let before = tree(&work)?;
        let mut run = sandbox.command(&["install", "--project"]);
        run.current_dir(&decoy);
        if let Some(pwd) = pwd {
            run.env("PWD", work.join(pwd));
        }
        if kind == "git missing" {
            run.env("PATH", sandbox.home());
        }
        let output = sandbox.observe(run)?;
        if refused {
            let said = if kind == "git missing" {
                "is a symlink, and git could not tell whether it is tracked (git was not found).\n"
                    .to_owned()
            } else {
                "is a symlink git tracks.\nhint: this link leads to '[ROOT]/work/decoy'; if you \
                made it, enter its folder with `cd -P`\n"
                    .to_owned()
            };
            assert_eq!(output.status.code(), Some(2), "{pwd:?} {kind}: {output}");
            assert_eq!(
                output.stderr,
                format!("error: Cannot install the skill: '[ROOT]/work/clone/proj' {said}"),
                "{pwd:?} {kind}"
            );
            assert_eq!(tree(&work)?, before, "{pwd:?} {kind}");
        } else {
            assert!(output.status.success(), "{pwd:?} {kind}: {output}");
            assert!(decoy.join(".claude/skills/wiki/SKILL.md").is_file());
        }
    }
    Ok(())
}

/// Checks that `install --project` follows a committed skills folder that
/// leads to the other agent's: a project may commit
/// `.claude/skills -> ../.agents/skills`, or the reverse, so both agents share
/// one skills folder. The install writes there anyway, and checks that
/// folder's own path, so the link is followed and the skill lands once in
/// the shared folder, copied or, with `--link`, linked, also where the
/// shared folder is not made yet.
#[test]
fn install_into_a_project_follows_a_skills_folder_shared_between_the_agents() -> TestResult {
    let rows = [
        (".claude/skills", ".agents/skills", true, false),
        (".claude/skills", ".agents/skills", true, true),
        (".agents/skills", ".claude/skills", true, false),
        (".claude/skills", ".agents/skills", false, false),
    ];
    for (planted, shared, made, link) in rows {
        let sandbox = Sandbox::new()?;
        let project = sandbox.work().join("project");
        fs::create_dir(&project)?;
        sandbox.git(&project, &["init", "-q"])?;
        if made {
            fs::create_dir_all(project.join(shared))?;
        }
        let path = project.join(planted);
        let parent = path
            .parent()
            .expect("a planted path should lie in a folder");
        fs::create_dir_all(parent)?;
        unix::fs::symlink(Path::new("..").join(shared), &path)?;
        sandbox.git(&project, &["add", "--", planted])?;
        let mut args = vec!["install", "--project"];
        if link {
            args.push("--link");
        }
        let mut run = sandbox.command(&args);
        run.current_dir(&project);
        let output = sandbox.observe(run)?;
        assert!(output.status.success(), "{planted} {made} {link}: {output}");
        let skill = project.join(shared).join("wiki");
        assert!(skill.join("SKILL.md").is_file(), "{planted} {made} {link}");
        assert_eq!(skill.is_symlink(), link, "{planted} {made} {link}");
        assert!(fs::symlink_metadata(&path)?.is_symlink(), "{planted}");
        assert_eq!(output.stderr.matches('\n').count(), 1, "{output}");
    }
    Ok(())
}

/// Checks that a committed skills folder that leads to the other agent's is
/// followed where that folder is the user's own link, one git does not
/// track: its own check follows it, so the skill lands once where the user's
/// link leads, also where the folder it leads to is not made yet. Where git
/// cannot tell of the counterpart link, it is no folder of the project's
/// own, and the committed link is refused as git cannot tell of it either.
#[test]
fn install_into_a_project_follows_a_shared_folder_the_user_linked() -> TestResult {
    // Whether git is missing, and whether the folder the user's link leads to
    // is made.
    let rows = [(false, true), (false, false), (true, true), (true, false)];
    for (git_missing, made) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let project = work.join("project");
        let mine = work.join("mine");
        fs::create_dir_all(project.join(".claude"))?;
        fs::create_dir_all(project.join(".agents"))?;
        if made {
            fs::create_dir(&mine)?;
        }
        sandbox.git(&project, &["init", "-q"])?;
        unix::fs::symlink("../.agents/skills", project.join(".claude/skills"))?;
        sandbox.git(&project, &["add", "--", ".claude/skills"])?;
        unix::fs::symlink("../../mine", project.join(".agents/skills"))?;
        let before = tree(&work)?;
        let mut run = sandbox.command(&["install", "--project"]);
        run.current_dir(&project);
        if git_missing {
            run.env("PATH", sandbox.home());
        }
        let output = sandbox.observe(run)?;
        if git_missing {
            assert_eq!(output.status.code(), Some(2), "{output}");
            assert_eq!(
                output.stderr,
                "error: Cannot install the skill: .claude/skills is a symlink, and git could not \
                tell whether it is tracked (git was not found).\n"
            );
            assert_eq!(tree(&work)?, before, "{made}");
        } else {
            assert!(output.status.success(), "{made}: {output}");
            assert!(mine.join("wiki/SKILL.md").is_file(), "{made}");
            assert_eq!(output.stderr.matches('\n').count(), 1, "{output}");
        }
    }
    Ok(())
}

/// The links a case commits in its project, each a path and its target.
type Links = &'static [(&'static str, &'static str)];

/// Checks that `install --project` follows no committed link but a skills
/// folder shared in the project: a skills folder that leads to the other
/// agent's is no shared folder where that folder is itself a committed link
/// out of the project, so the first is refused as any committed link is,
/// and one whose counterpart's agent folder leads out of the project is
/// refused at that folder; a skills folder that leads to a look-alike in
/// another project, to the other agent's own folder or to nothing, and an
/// agent folder linked to the other's are refused as every committed link
/// is. The run exits 2 and leaves the tree as it was.
#[test]
fn install_into_a_project_refuses_every_other_committed_link_between_agents() -> TestResult {
    // The committed links of each case, the one refused and where it leads.
    let rows: [(Links, &str, &str); 6] = [
        (
            &[
                (".claude/skills", "../.agents/skills"),
                (".agents/skills", "../../victim"),
            ],
            ".claude/skills",
            "victim",
        ),
        (
            &[
                (".claude/skills", "../.agents/skills"),
                (".agents", "../victim"),
            ],
            ".agents",
            "victim",
        ),
        (
            &[(".claude/skills", "../../other/.agents/skills")],
            ".claude/skills",
            "other/.agents/skills",
        ),
        (
            &[(".claude/skills", "../.agents")],
            ".claude/skills",
            "project/.agents",
        ),
        (&[(".claude", ".agents")], ".claude", "project/.agents"),
        (
            &[(".claude/skills", "../.agents/skill")],
            ".claude/skills",
            "project/.agents/skill",
        ),
    ];
    for (links, refused, target) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let project = work.join("project");
        fs::create_dir_all(work.join("victim/skills"))?;
        fs::create_dir_all(work.join("other/.agents/skills"))?;
        fs::create_dir_all(project.join(".agents/skills"))?;
        sandbox.git(&project, &["init", "-q"])?;
        for (planted, to) in links {
            let path = project.join(planted);
            if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir()) {
                fs::remove_dir_all(&path)?;
            }
            let parent = path
                .parent()
                .expect("a planted path should lie in a folder");
            fs::create_dir_all(parent)?;
            unix::fs::symlink(to, &path)?;
            sandbox.git(&project, &["add", "--", planted])?;
        }
        let before = tree(&work)?;
        let mut run = sandbox.command(&["install", "--project"]);
        run.current_dir(&project);
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{refused}: {output}");
        assert_eq!(
            output.stderr,
            format!(
                "error: Cannot install the skill: {refused} is a symlink git tracks.\nhint: this \
                link leads to '[ROOT]/work/{target}'; {SHARE_HINT}\n"
            ),
            "{refused}"
        );
        assert_eq!(tree(&work)?, before, "{refused}");
    }
    Ok(())
}

/// Checks that `install` into the home follows a link the home's own
/// repository tracks: a home kept as a dotfiles repository may track
/// `.claude/skills -> ../.agents/skills`, so both agents share one skills
/// folder. Those are the user's own links, and the skill lands once in the
/// shared folder.
#[test]
fn install_into_the_home_follows_the_links_a_dotfiles_repository_tracks() -> TestResult {
    let sandbox = Sandbox::new()?;
    let home = sandbox.home();
    fs::create_dir(home.join(".claude"))?;
    fs::create_dir_all(home.join(".agents/skills"))?;
    sandbox.git(&home, &["init", "-q"])?;
    unix::fs::symlink("../.agents/skills", home.join(".claude/skills"))?;
    sandbox.git(&home, &["add", "--", ".claude/skills"])?;
    assert_snapshot!(sandbox.run(&["install"])?, @"
    ------- stderr -------
    Installed wiki -> [ROOT]/home/.agents/skills/wiki.
    ");
    assert!(fs::symlink_metadata(home.join(".claude/skills"))?.is_symlink());
    assert!(home.join(".agents/skills/wiki/SKILL.md").is_file());
    Ok(())
}
