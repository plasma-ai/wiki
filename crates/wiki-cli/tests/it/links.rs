//! Tests for the symlinks a command that writes in the wiki refuses or
//! follows on its way there: a link git tracks at the wiki's folder, at
//! `.wiki`, at `.wiki/cache` or at the search index is refused before the
//! command's first write, and one git does not track is followed, as v1
//! follows it.

use std::env;
use std::fs;
use std::fs::Permissions;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::tree::resolved;
use crate::support::tree::tree;

/// The hint of the refusal of a symlink git tracks below the wiki's root on a
/// command's way to the wiki.
const SHARE_HINT: &str = "share a folder through a symlink git does not track";

/// The hint of the refusal of a symlink git tracks on a path that names the
/// wiki, after where the link leads.
const REAL_PATH_HINT: &str = "if you made it, name the wiki by its real path, or enter its folder \
    with `cd -P`";

/// Each command that writes in the wiki, as it runs on the wiki at `wiki` in
/// the working folder.
const WRITING: [(&str, &[&str]); 6] = [
    ("init", &["init", "--path", "wiki"]),
    ("config", &["config", "--path", "wiki"]),
    ("update", &["update", "--path", "wiki"]),
    (
        "new",
        &[
            "new",
            "topic",
            "--desc",
            "A topic.",
            "--content",
            "Text.",
            "--path",
            "wiki",
        ],
    ),
    ("search", &["search", "widgets", "--path", "wiki"]),
    ("map", &["map", "--path", "wiki"]),
];

/// Checks that each command that writes in the wiki refuses a symlink git
/// tracks that it writes through, at the wiki's folder, at `.wiki`, at
/// `.wiki/cache` or at the search index, before its first write: a clone's
/// committed link there would have it write pages, indexes, settings or
/// caches wherever the link leads, outside the repository. The run says the
/// refusal and its hint, exits 2 and leaves the tree as it was, the folder
/// the link leads to among it.
#[test]
fn writing_commands_refuse_a_link_git_tracks_where_they_write() -> TestResult {
    let mut rows = Vec::new();
    for (command, args) in WRITING {
        rows.push(("wiki", command, args));
        rows.push(("wiki/.wiki", command, args));
        if command != "config" {
            rows.push(("wiki/.wiki/cache", command, args));
        }
    }
    rows.push(("wiki/.wiki/cache/search.v2.db", "search", WRITING[4].1));
    rows.push((
        "wiki/.wiki/cache/search.v2.db-journal",
        "search",
        WRITING[4].1,
    ));
    for (planted, command, args) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        sandbox.git(&work, &["init", "-q"])?;
        linked_wiki(&sandbox, planted, command != "init", true)?;
        sandbox.git(&work, &["add", "-f", "--", planted])?;
        let before = tree(&work)?;
        let mut run = sandbox.command(args);
        run.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(run)?;
        assert_eq!(
            output.status.code(),
            Some(2),
            "{planted} {command}: {output}"
        );
        let (shown, hint) = planted.strip_prefix("wiki/").map_or_else(
            || {
                let hint =
                    format!("this link leads to '[ROOT]/work/victim/wiki'; {REAL_PATH_HINT}");
                ("'[ROOT]/work/wiki'".to_owned(), hint)
            },
            |below| (below.to_owned(), SHARE_HINT.to_owned()),
        );
        assert_eq!(
            output.stderr,
            format!(
                "error: Cannot write to the wiki: {shown} is a symlink git tracks.\nhint: \
                {hint}\n"
            ),
            "{planted} {command}"
        );
        assert_eq!(tree(&work)?, before, "{planted} {command}");
    }
    Ok(())
}

/// A local alias may name a tracked link in its target, even in a part
/// removed by a later `..`. Check it on the way to the wiki, in the shell's
/// working folder and below the root where a command writes.
#[test]
fn writing_commands_refuse_a_tracked_link_inside_an_alias() -> TestResult {
    for (planted, args) in [
        ("wiki", &["update", "--path", "wiki"][..]),
        ("wiki", &["update"]),
        ("wiki/.wiki", &["update", "--path", "wiki"]),
        ("wiki/.wiki/cache", &["map", "--path", "wiki"]),
        ("wiki/.wiki/cache/search.v2.db-wal", WRITING[4].1),
        ("wiki/.obsidian", &["config", "--path", "wiki"]),
        ("wiki/.wiki/obsidian/plugins", &["config", "--path", "wiki"]),
    ] {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        sandbox.git(&work, &["init", "-q"])?;
        let victim = linked_wiki(&sandbox, planted, true, true)?;
        let alias = work.join(planted);
        fs::rename(&alias, work.join("tracked"))?;
        sandbox.git(&work, &["add", "--", "tracked"])?;
        if planted == "wiki" {
            fs::write(victim.join("core/notes.md"), "# Notes\n\nText.\n")?;
            unix::fs::symlink("tracked/../wiki", work.join("route"))?;
            unix::fs::symlink("route", &alias)?;
        } else {
            unix::fs::symlink(work.join("tracked"), &alias)?;
        }
        let before = tree(&work)?;
        let mut run = sandbox.command(args);
        run.env("OFFLINE_MODE", "true");
        if args == ["update"] {
            run.current_dir(victim).env("PWD", &alias);
        }
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{planted}: {output}");
        assert!(
            output.stderr.contains("is a symlink git tracks"),
            "{output}"
        );
        assert_eq!(tree(&work)?, before, "{planted}");
    }
    Ok(())
}

/// A missing folder before `..` makes a path unreachable. A non-strict
/// resolution would erase it and let a write through the rest of the path.
#[test]
fn update_refuses_a_missing_folder_before_a_parent_component() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::write(wiki.join("notes.md"), "Draft.\n")?;
    unix::fs::symlink("missing/../wiki", work.join("alias"))?;
    let before = tree(&work)?;
    for path in ["missing/../wiki", "alias"] {
        let output = sandbox.run(&["update", "--path", path])?;
        assert_eq!(output.status.code(), Some(2), "{path}: {output}");
        assert!(
            output.stderr.contains("No such file or directory"),
            "{output}"
        );
        assert_eq!(tree(&work)?, before, "{path}");
    }
    fs::create_dir(work.join("missing"))?;
    let output = sandbox.run(&["update", "--path", "alias"])?;
    assert!(output.status.success(), "{output}");
    assert!(wiki.join("_index.md").is_file());
    Ok(())
}

/// A loop on the vault's JSON path is an error before any plugin is installed.
#[test]
fn config_refuses_a_loop_in_a_vault_setting() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::create_dir(wiki.join(".obsidian"))?;
    unix::fs::symlink("app.json", wiki.join(".obsidian/app.json"))?;
    let before = tree(&work)?;
    let mut run = sandbox.command(&["config", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(output.stderr.contains("app.json"), "{output}");
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// The bundled plugin can supply the target of a dangling link between
/// the vault check and the JSON merge. Neither step may read through it.
#[test]
fn config_refuses_a_tracked_vault_link_before_installing_its_target() -> TestResult {
    for name in ["app.json", "community-plugins.json"] {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        sandbox.git(&work, &["init", "-q"])?;
        let wiki = work.join("wiki");
        fs::create_dir_all(wiki.join(".wiki"))?;
        fs::write(wiki.join(".wiki/settings.json"), "{}")?;
        fs::create_dir(wiki.join(".obsidian"))?;
        let link = format!(".obsidian/{name}");
        unix::fs::symlink("plugins/wiki-root-links/manifest.json", wiki.join(&link))?;
        sandbox.git(&wiki, &["add", "--", &link])?;
        let before = tree(&work)?;
        let mut run = sandbox.command(&["config", "--path", "wiki"]);
        run.env("OFFLINE_MODE", "true");
        let output = sandbox.observe(run)?;
        assert_eq!(output.status.code(), Some(2), "{name}: {output}");
        assert!(
            output
                .stderr
                .contains(&format!("{link} is a symlink git tracks")),
            "{output}"
        );
        assert_eq!(tree(&work)?, before, "{name}");
    }
    Ok(())
}

/// Discovery from inside a wiki never uses a fallback that happens to
/// lead back to the root. From outside it the same link must be checked.
#[test]
fn map_checks_the_fallback_only_when_discovery_used_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let wiki = work.join("notes");
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::write(wiki.join("_index.md"), "# Notes\n")?;
    let child = wiki.join("child");
    fs::create_dir(&child)?;
    for folder in [&work, &child] {
        unix::fs::symlink(&wiki, folder.join("wiki"))?;
        sandbox.git(folder, &["add", "--", "wiki"])?;
    }
    let mut run = sandbox.command(&["map"]);
    run.current_dir(child);
    let output = sandbox.observe(run)?;
    assert!(output.status.success(), "{output}");
    let before = tree(&work)?;
    let output = sandbox.run(&["map"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output.stderr.contains("is a symlink git tracks"),
        "{output}"
    );
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// Installing the first plugin can create a staged directory or add files
/// to it. The second copy would then reach an unchecked tracked link.
#[test_case(false ; "dangling link")]
#[test_case(true ; "empty directory")]
fn config_refuses_to_copy_a_plugin_from_an_install_destination(exists: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let wiki = work.join("wiki");
    let staged = wiki.join(".wiki/obsidian/plugins");
    let installed = wiki.join(".obsidian/plugins");
    let victim = work.join("victim");
    fs::create_dir_all(staged.join("a/child"))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::write(staged.join("a/child/data.json"), "{}")?;
    if exists {
        fs::create_dir_all(installed.join("a"))?;
    }
    fs::create_dir_all(installed.join("z"))?;
    fs::create_dir(&victim)?;
    fs::write(victim.join("data.json"), "Draft.\n")?;
    unix::fs::symlink(installed.join("a"), staged.join("z"))?;
    unix::fs::symlink(&victim, installed.join("z/child"))?;
    sandbox.git(&work, &["add", "--", "wiki/.obsidian/plugins/z/child"])?;
    let before = tree(&work)?;
    let mut run = sandbox.command(&["config", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output.stderr.contains(".wiki/obsidian/plugins/z"),
        "{output}"
    );
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// A vault or bundled plugin linked to the staged root can overwrite the
/// user's manifest even when the staged config holds no plugins.
#[test_case(".obsidian" ; "vault")]
#[test_case(".obsidian/plugins" ; "plugins")]
#[test_case(".obsidian/plugins/wiki-root-links" ; "bundled plugin")]
fn config_refuses_to_install_into_the_staged_root(destination: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    let staged = wiki.join(".wiki/obsidian");
    fs::create_dir_all(&staged)?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::write(staged.join("manifest.json"), r#"{"name": "Draft"}"#)?;
    let link = wiki.join(destination);
    let parent = link.parent().expect("the destination lies inside the wiki");
    fs::create_dir_all(parent)?;
    unix::fs::symlink(&staged, &link)?;
    let before = tree(&work)?;
    let mut run = sandbox.command(&["config", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output
            .stderr
            .contains(".wiki/obsidian is also a folder the install writes in"),
        "{output}"
    );
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// A staged directory can occupy the name of an asset the bundle will
/// write, even if there is no vault yet.
#[test]
fn config_refuses_a_directory_in_place_of_a_bundled_asset() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    let asset = ".wiki/obsidian/plugins/wiki-root-links/main.js";
    fs::create_dir_all(wiki.join(asset))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    let before = tree(&work)?;
    let mut run = sandbox.command(&["config", "--path", "wiki"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(
        output.stderr.contains(&format!("{asset} is a folder")),
        "{output}"
    );
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// An alias to a chapter puts the wiki above the target, even if there is
/// no wiki above the alias. A default init must not create a nested wiki,
/// and an update from the default path must use the same root as --path.
#[test]
fn a_linked_default_path_resolves_from_its_target() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let project = work.join("project");
    let notes = work.join("notes");
    let chapter = notes.join("chapter");
    fs::create_dir(&project)?;
    fs::create_dir_all(notes.join(".wiki"))?;
    fs::write(notes.join(".wiki/settings.json"), "{}")?;
    fs::create_dir(&chapter)?;
    fs::write(chapter.join("draft.md"), "# Draft\n")?;
    unix::fs::symlink("../notes/chapter", project.join("wiki"))?;
    let run = |args: &[&str]| {
        let mut run = sandbox.command(args);
        run.current_dir(&project).env("OFFLINE_MODE", "true");
        sandbox.observe(run)
    };
    let before = tree(&work)?;
    let output = run(&["init"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(output.stderr.contains("nested wikis"), "{output}");
    assert_eq!(tree(&work)?, before);
    fs::write(chapter.join("_index.md"), "# Chapter\n")?;
    let output = run(&["update"])?;
    assert!(output.status.success(), "{output}");
    assert!(notes.join("_index.md").is_file(), "{output}");
    assert!(!chapter.join(".wiki").exists());
    let output = run(&["update", "--check", "--path", "wiki"])?;
    assert!(output.status.success(), "{output}");
    Ok(())
}

/// When the default wiki is a link to a missing folder in another
/// repository, the merge driver belongs in the repository being written.
#[test]
fn init_wires_the_repository_of_a_linked_default_path() -> TestResult {
    let sandbox = Sandbox::new()?;
    let project = sandbox.work().join("project");
    let notes = sandbox.work().join("notes");
    for folder in [&project, &notes] {
        fs::create_dir(folder)?;
        sandbox.git(folder, &["init", "-q"])?;
    }
    unix::fs::symlink("../notes/docs", project.join("wiki"))?;
    let before = tree(&project)?;
    let mut run = sandbox.command(&["init"]);
    run.current_dir(&project).env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(tree(&project)?, before);
    assert!(notes.join(".gitattributes").is_file());
    assert!(notes.join("docs/.gitattributes").is_file());
    assert!(
        !sandbox
            .git(&notes, &["config", "merge.wiki.driver"])?
            .is_empty()
    );
    Ok(())
}

/// Checks that each command that writes in the wiki follows a symlink git
/// does not track, the user's own, such as a wiki folder kept elsewhere and
/// linked into a checkout: in a repository that does not track it, in place
/// of a folder git's index holds, and outside a repository. Each command,
/// from `init` on, exits 0 and writes where the link leads, so the wiki,
/// read through the link, ends as one made the same way with no link there
/// ends, but for the bytes of its caches, which hold the times of the files
/// they count.
#[test]
fn writing_commands_follow_a_link_git_does_not_track() -> TestResult {
    let rows = [
        ("wiki", "untracked"),
        ("wiki", "in place of a tracked path"),
        ("wiki", "outside git"),
        ("wiki/.wiki", "untracked"),
        ("wiki/.wiki", "outside git"),
        ("wiki/.wiki/cache", "untracked"),
        ("wiki/.wiki/cache", "outside git"),
    ];
    for (planted, kind) in rows {
        let wikis = [Sandbox::new()?, Sandbox::new()?];
        let mut trees = Vec::new();
        for (sandbox, linked) in wikis.iter().zip([false, true]) {
            let work = sandbox.work();
            if kind != "outside git" {
                sandbox.git(&work, &["init", "-q"])?;
            }
            // The index holds the wiki's page, which the link takes the
            // place of.
            if kind == "in place of a tracked path" {
                fs::create_dir_all(work.join("wiki/core"))?;
                fs::write(work.join("wiki/core/design.md"), "Draft.\n")?;
                sandbox.git(&work, &["add", "--", "wiki"])?;
            }
            linked_wiki(sandbox, planted, false, linked)?;
            for (command, args) in WRITING {
                let mut run = sandbox.command(args);
                run.env("OFFLINE_MODE", "true")
                    .env("WIKI_FREEZE_TIME", "2026-01-01T00:00:00Z");
                let output = sandbox.observe(run)?;
                assert!(
                    output.status.success(),
                    "{planted} {kind} {command}: {output}"
                );
            }
            let mut read = resolved(&work.join("wiki"))?;
            for (path, bytes) in &mut read {
                if path.starts_with(".wiki/cache") {
                    *bytes = None;
                }
            }
            trees.push(read);
        }
        assert_eq!(trees[1], trees[0], "{planted} {kind}");
        let link = wikis[1].work().join(planted);
        assert!(
            fs::symlink_metadata(&link)?.is_symlink(),
            "{planted} {kind}"
        );
    }
    Ok(())
}

/// Checks that `update` refuses a link at its wiki's folder where git cannot
/// tell of it: git missing from the `PATH`, failing, as in a repository it
/// refuses for its owner, or failing only to list the index. The run says
/// git could not tell, with the line git failed with, exits 2 and leaves
/// the tree as it was. Outside a repository, where git tracks nothing, the
/// link is followed without git.
#[test]
fn writing_commands_refuse_a_link_where_git_cannot_answer() -> TestResult {
    let rows = [
        ("git missing", true),
        ("git failing", true),
        ("git quoting a name", true),
        ("git failing to list the index", true),
        ("git missing", false),
    ];
    for (git, repository) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        if repository {
            sandbox.git(&work, &["init", "-q"])?;
        }
        let victim = linked_wiki(&sandbox, "wiki", true, true)?;
        // A `PATH` with no git, or with a git that fails as git fails in a
        // repository it refuses, or that fails only to list the index.
        let bin = sandbox.home().join("bin");
        fs::create_dir(&bin)?;
        let script = match git {
            "git failing" => Some(
                "#!/bin/sh\necho 'fatal: detected dubious ownership' >&2\nexit 128\n".to_owned(),
            ),
            "git quoting a name" => Some(
                "#!/bin/sh\nprintf '\\n  fatal: \\377\\033[31m  \\nnext\\n' >&2\nexit 128\n"
                    .to_owned(),
            ),
            "git failing to list the index" => {
                let search = env::var_os("PATH").unwrap_or_default();
                let search = search
                    .to_str()
                    .expect("the harness's `PATH` should be UTF-8");
                Some(format!(
                    "#!/bin/sh\ncase \" $* \" in *' --stage '*) echo 'fatal: index file corrupt' \
                    >&2; exit 128;; esac\nPATH='{search}' exec git \"$@\"\n"
                ))
            }
            _ => None,
        };
        if let Some(script) = script {
            let stand_in = bin.join("git");
            fs::write(&stand_in, script)?;
            fs::set_permissions(&stand_in, Permissions::from_mode(0o755))?;
        }
        fs::write(victim.join("core/notes.md"), "# Notes\n\nText.\n")?;
        let before = tree(&work)?;
        let mut run = sandbox.command(&["update", "--path", "wiki"]);
        run.env("PATH", &bin);
        let output = sandbox.observe(run)?;
        if repository {
            let said = match git {
                "git missing" => "git was not found",
                "git failing" => "fatal: detected dubious ownership",
                "git quoting a name" => r"'fatal: \udcff\x1b[31m'",
                _ => "fatal: index file corrupt",
            };
            assert_eq!(output.status.code(), Some(2), "{git}: {output}");
            assert_eq!(
                output.stderr,
                format!(
                    "error: Cannot write to the wiki: '[ROOT]/work/wiki' is a symlink, and git \
                    could not tell whether it is tracked ({said}).\n"
                ),
                "{git}"
            );
            assert_eq!(tree(&work)?, before, "{git}");
        } else {
            assert!(
                output.status.success(),
                "{git} outside a repository: {output}"
            );
            let index = fs::read(victim.join("core/_index.md"))?;
            let row: &[u8] = b"[[core/notes|notes]]";
            assert!(
                index.windows(row.len()).any(|window| window == row),
                "{}",
                String::from_utf8_lossy(&index)
            );
        }
    }
    Ok(())
}

/// Checks that a run in a wiki reached through a symlink git tracks refuses
/// the link where `PWD` names the path through it: a shell that changes into
/// `wiki` through a clone's committed link keeps the path it took in `PWD`,
/// while the process sees only the folder the link leads to. `update` run
/// there, or in a folder below, with no `--path` or a relative one, refuses
/// the link. Where `PWD` is unset, or names another folder than the working
/// one, as a program that starts the command in a folder of its own may
/// leave it, the run has no path but the folder's own, and so writes there.
#[test]
fn writing_commands_read_the_working_folder_as_the_shell_reached_it() -> TestResult {
    let rows: [(&str, Option<&str>, &[&str], bool); 5] = [
        ("", Some("wiki"), &[], true),
        ("core", Some("wiki/core"), &[], true),
        ("", Some("wiki"), &["--path", "."], true),
        ("", None, &[], false),
        ("", Some("victim"), &[], false),
    ];
    for (folder, pwd, args, refused) in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        sandbox.git(&work, &["init", "-q"])?;
        let victim = linked_wiki(&sandbox, "wiki", true, true)?;
        sandbox.git(&work, &["add", "--", "wiki"])?;
        fs::write(victim.join("core/notes.md"), "# Notes\n\nText.\n")?;
        let before = tree(&work)?;
        let mut run = sandbox.command(&[&["update"][..], args].concat());
        run.current_dir(victim.join(folder));
        if let Some(pwd) = pwd {
            run.env("PWD", work.join(pwd));
        }
        let output = sandbox.observe(run)?;
        if refused {
            assert_eq!(output.status.code(), Some(2), "{folder} {pwd:?}: {output}");
            assert_eq!(
                output.stderr,
                format!(
                    "error: Cannot write to the wiki: '[ROOT]/work/wiki' is a symlink git \
                    tracks.\nhint: this link leads to '[ROOT]/work/victim/wiki'; {REAL_PATH_HINT}\n"
                ),
                "{folder} {pwd:?}"
            );
            assert_eq!(tree(&work)?, before, "{folder} {pwd:?}");
        } else {
            assert!(output.status.success(), "{folder} {pwd:?}: {output}");
            let index = fs::read(victim.join("core/_index.md"))?;
            let row: &[u8] = b"[[core/notes|notes]]";
            assert!(
                index.windows(row.len()).any(|window| window == row),
                "{pwd:?}"
            );
        }
    }
    Ok(())
}

/// Checks that a link a repository above the wiki's own tracks is refused on
/// the path through it, and followed by the wiki's real path: a home folder
/// kept as a git repository may track a link the user made, such as
/// `work -> ../ext/work`, to the folder that holds the wiki's own
/// repository. `update` with the wiki named through that link refuses it
/// and says to name the wiki by its real path, and with the wiki named by
/// its real path writes there.
#[test]
fn writing_commands_refuse_a_link_a_repository_above_the_wiki_tracks() -> TestResult {
    for (named, refused) in [
        ("home/work/project/wiki", true),
        ("ext/work/project/wiki", false),
    ] {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        let project = work.join("ext/work/project");
        fs::create_dir_all(&project)?;
        sandbox.git(&project, &["init", "-q"])?;
        let mut init = sandbox.command(&["init", "--path", "wiki"]);
        init.env("OFFLINE_MODE", "true").current_dir(&project);
        let made = sandbox.observe(init)?;
        anyhow::ensure!(made.status.success(), "{made}");
        let home = work.join("home");
        fs::create_dir(&home)?;
        sandbox.git(&home, &["init", "-q"])?;
        unix::fs::symlink("../ext/work", home.join("work"))?;
        sandbox.git(&home, &["add", "--", "work"])?;
        let root = project.join("wiki");
        fs::create_dir_all(root.join("core"))?;
        fs::write(root.join("core/notes.md"), "# Notes\n\nText.\n")?;
        let before = tree(&root)?;
        let path = work.join(named);
        let path = path.to_str().expect("the sandbox's path should be UTF-8");
        let mut run = sandbox.command(&["update", "--path", path]);
        run.current_dir(&project);
        let output = sandbox.observe(run)?;
        if refused {
            assert_eq!(output.status.code(), Some(2), "{named}: {output}");
            assert_eq!(
                output.stderr,
                format!(
                    "error: Cannot write to the wiki: '[ROOT]/work/home/work' is a symlink git \
                    tracks.\nhint: this link leads to '[ROOT]/work/ext/work'; {REAL_PATH_HINT}\n"
                ),
                "{named}"
            );
            assert_eq!(tree(&root)?, before, "{named}");
        } else {
            assert!(output.status.success(), "{named}: {output}");
            let index = fs::read(root.join("core/_index.md"))?;
            let row: &[u8] = b"[[core/notes|notes]]";
            assert!(
                index.windows(row.len()).any(|window| window == row),
                "{named}"
            );
        }
    }
    Ok(())
}

/// Checks that a refused link whose text holds a line end, a carriage return,
/// an escape sequence and a right-to-left override shows them as text: a
/// clone chooses its committed link's text, so where the link leads shows as
/// Python's `repr` shows it, byte for byte as v1 shows it. The refusal stays
/// one line and its hint another, and no control character or override
/// reaches the terminal, where it could add a fake line or overwrite or hide
/// the real target.
#[test]
fn writing_commands_show_a_link_that_names_its_target_oddly_as_text() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let name = "decoy\nhint: SECOND LINE\rOVERWRITE\x1b[2KERASED\u{202e}RTL";
    fs::create_dir(work.join(name))?;
    unix::fs::symlink(name, work.join("wiki"))?;
    sandbox.git(&work, &["add", "--", "wiki"])?;
    let before = tree(&work)?;
    let mut run = sandbox.command(&["init"]);
    run.env("OFFLINE_MODE", "true");
    let output = sandbox.observe(run)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    let target = r"'[ROOT]/work/decoy\nhint: SECOND LINE\rOVERWRITE\x1b[2KERASED\u202eRTL'";
    assert_eq!(
        output.stderr,
        format!(
            "error: Cannot write to the wiki: '[ROOT]/work/wiki' is a symlink git tracks.\nhint: \
            this link leads to {target}; {REAL_PATH_HINT}\n"
        )
    );
    assert!(
        !output.stderr.contains(['\r', '\u{1b}', '\u{202e}']),
        "{output}"
    );
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// Checks that a command that writes nothing reads through a symlink git
/// tracks: `update --check`, `map --no-words`, `lint`, `read` and `match`
/// write nothing where a link could lead them, so each reads the wiki a
/// clone's committed link leads to, exits 0 and leaves the tree as it was.
#[test]
fn reading_commands_follow_a_link_git_tracks() -> TestResult {
    let rows: [&[&str]; 5] = [
        &["update", "--check"],
        &["map", "--no-words"],
        &["lint"],
        &["read", "core/design"],
        &["match", "Widgets"],
    ];
    for args in rows {
        let sandbox = Sandbox::new()?;
        let work = sandbox.work();
        sandbox.git(&work, &["init", "-q"])?;
        linked_wiki(&sandbox, "wiki", true, true)?;
        sandbox.git(&work, &["add", "--", "wiki"])?;
        let before = tree(&work)?;
        let output = sandbox.run(&[args, &["--path", "wiki"]].concat())?;
        assert!(output.status.success(), "{args:?}: {output}");
        assert_eq!(tree(&work)?, before, "{args:?}");
    }
    Ok(())
}

/// Makes a wiki at `wiki` in the sandbox's working folder whose `planted`,
/// below the working folder, is a symlink to a victim, and returns the
/// victim.
///
/// The wiki holds one page; where `made`, `init` has made it and a search
/// has built its index, and otherwise it has no index yet. The victim, of
/// the planted path's name in `victim`, takes the planted path's own
/// content, moved out of the wiki, and is an empty folder where nothing
/// stood there. Unless `linked`, an empty folder stands at the planted path
/// where nothing did, and the planted path is returned.
fn linked_wiki(sandbox: &Sandbox, planted: &str, made: bool, linked: bool) -> TestResult<PathBuf> {
    let work = sandbox.work();
    fs::create_dir_all(work.join("wiki/core"))?;
    fs::write(
        work.join("wiki/core/design.md"),
        "---\nname: core/design\ndesc: A design.\n---\n\n# Design\n\nWidgets matter.\n",
    )?;
    if made {
        for args in [
            &["init", "--path", "wiki"][..],
            &["search", "widgets", "--path", "wiki"],
        ] {
            let mut run = sandbox.command(args);
            run.env("OFFLINE_MODE", "true");
            let output = sandbox.observe(run)?;
            anyhow::ensure!(output.status.success(), "{args:?}: {output}");
        }
    }
    let link = work.join(planted);
    if !linked {
        fs::create_dir_all(&link)?;
        return Ok(link);
    }
    let victim = work
        .join("victim")
        .join(link.file_name().expect("a planted path should have a name"));
    fs::create_dir(work.join("victim"))?;
    fs::create_dir_all(
        link.parent()
            .expect("a planted path should lie in a folder"),
    )?;
    if fs::symlink_metadata(&link).is_ok() {
        fs::rename(&link, &victim)?;
    } else {
        fs::create_dir(&victim)?;
    }
    unix::fs::symlink(&victim, &link)?;
    Ok(victim)
}
