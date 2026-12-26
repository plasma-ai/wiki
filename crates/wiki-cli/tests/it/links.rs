//! Tests for write routes through local and Git-tracked links.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::os_error;
use crate::support::tree::tree;

/// Checks that explicit paths and local directory links cannot turn the
/// user's global settings into a wiki, even with an index present.
#[test]
fn the_users_config_home_cannot_become_a_wiki() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let home = sandbox.home();
    fs::create_dir(home.join(".wiki"))?;
    fs::write(home.join(".wiki/settings.json"), "{}")?;
    fs::write(home.join("draft.md"), "Personal notes.\n")?;
    // A link target can spell the home differently on a case-folding volume.
    let alias = home.with_file_name("HOME");
    unix::fs::symlink(
        if alias.is_dir() { &alias } else { &home },
        work.join("wiki"),
    )?;
    unix::fs::symlink(home.join(".wiki"), work.join(".wiki"))?;
    let reason = ["reserved for the user's wiki configuration"];
    for args in [
        ["update", "--path", "~"],
        ["update", "--path", "wiki"],
        ["update", "--path", "."],
        ["init", "--path", "."],
    ] {
        sandbox.assert_refused(sandbox.command(&args), &reason)?;
    }
    fs::write(home.join("_index.md"), "# Personal notes\n")?;
    sandbox.assert_refused(sandbox.command(&["update"]), &reason)
}

/// Checks that a tracked hop before '..' is safe to read through, but
/// cannot redirect a write into a second repository.
#[test]
fn a_local_alias_cannot_hide_a_tracked_link_from_update() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let notes = work.join("notes");
    fs::create_dir_all(notes.join(".wiki"))?;
    fs::write(notes.join(".wiki/settings.json"), "{}")?;
    fs::write(notes.join("draft.md"), "# Draft\n\nWidgets matter.\n")?;
    for folder in [&work, &notes] {
        sandbox.git(folder, &["init", "-q"])?;
    }
    unix::fs::symlink("notes", work.join("redirect"))?;
    unix::fs::symlink("redirect/../notes", work.join("wiki"))?;
    sandbox.git(&work, &["add", "redirect"])?;

    let before = tree(&work)?;
    let preview = sandbox.run(&["update", "--check", "--path", "wiki"])?;
    assert_eq!(preview.status.code(), Some(1), "{preview}");
    assert!(
        preview.stdout.contains("Would update: draft.md"),
        "{preview}"
    );
    assert_eq!(tree(&work)?, before);
    let reason = [
        "'[ROOT]/work/redirect' is a symlink git tracks",
        "'[ROOT]/work/notes'",
        "cd -P",
    ];
    sandbox.assert_refused(sandbox.command(&["update", "--path", "wiki"]), &reason)?;
    for args in [&["update"][..], &["update", "--path", "."]] {
        let mut command = sandbox.command(args);
        command.current_dir(&notes).env("PWD", work.join("wiki"));
        sandbox.assert_refused(command, &reason)?;
    }

    // A stale, relative or dotted PWD does not describe the shell's route.
    for pwd in [
        work.as_path(),
        &work.join("missing"),
        Path::new("../wiki"),
        &work.join("wiki/."),
        &work.join("wiki/.wiki/.."),
    ] {
        let mut command = sandbox.command(&["update"]);
        command.current_dir(&notes).env("PWD", pwd);
        let updated = sandbox.observe(command)?;
        assert!(updated.status.success(), "{pwd:?}: {updated}");
    }
    assert!(fs::read_to_string(notes.join("_index.md"))?.contains("[[draft|draft]]"));

    let before = tree(&work)?;
    for (args, text) in [
        (&["map", "--no-words"][..], "draft"),
        (&["lint"], "No issues found"),
        (&["read", "draft"], "Widgets matter."),
        (&["match", "Widgets"], "draft.md\n"),
    ] {
        let mut command = sandbox.command(args);
        command.args(["--path", "wiki"]);
        let output = sandbox.observe(command)?;
        assert!(output.status.success(), "{args:?}: {output}");
        assert!(output.stdout.contains(text), "{args:?}: {output}");
    }
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// Checks that a clone cannot inject a line or terminal control into the
/// refusal or its hint by choosing a link target.
#[test]
fn init_quotes_the_target_of_a_tracked_link() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let name = "decoy\nhint: FALSE\rreplace\x1b[2K\u{202e}";
    fs::create_dir(work.join(name))?;
    unix::fs::symlink(name, work.join("wiki"))?;
    sandbox.git(&work, &["add", "wiki"])?;
    let before = tree(&work)?;
    let output = sandbox.run(&["init"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    assert_eq!(
        output.stderr,
        "error: Cannot write to the wiki: '[ROOT]/work/wiki' is a symlink git tracks.\n\
         hint: this link leads to '[ROOT]/work/decoy\\nhint: FALSE\\rreplace\\x1b[2K\\u202e'; \
         if you made it, name the wiki by its real path, or enter its folder with `cd -P`\n"
    );
    assert_eq!(tree(&work)?, before);
    Ok(())
}

/// Checks that every directory on a write route must exist, even before '..'.
#[test]
fn an_update_requires_a_directory_at_each_hop() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::write(wiki.join("notes.md"), "Draft.\n")?;
    unix::fs::symlink("missing/../wiki", work.join("alias"))?;
    let missing = os_error(libc::ENOENT);
    for (path, reason) in [
        ("missing/../wiki", missing.as_str()),
        ("alias", missing.as_str()),
        (
            "wiki/notes.md",
            "No wiki at: [ROOT]/work/wiki/notes.md (not a directory)",
        ),
    ] {
        sandbox.assert_refused(sandbox.command(&["update", "--path", path]), &[reason])?;
    }
    fs::create_dir(work.join("missing"))?;
    let output = sandbox.run(&["update", "--path", "alias"])?;
    assert!(output.status.success(), "{output}");
    assert!(fs::read_to_string(wiki.join("_index.md"))?.contains("[[notes|notes]]"));
    Ok(())
}

/// Checks that a writer checks the route to each directory it uses, even
/// when the tracked link is behind a local alias.
#[test_case(&["config"], ".wiki" ; "settings")]
#[test_case(&["new", "topic", "--desc", "A topic.", "--content", "Text."], ".wiki/cache" ; "new page counts")]
#[test_case(&["config"], ".obsidian" ; "vault output")]
#[test_case(&["config"], ".wiki/obsidian/plugins" ; "staged input")]
fn writers_refuse_a_second_link_inside_the_wiki(args: &[&str], directory: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    let path = root.join(directory);
    fs::create_dir_all(&path)?;
    let target = sandbox.home().join("shared");
    fs::rename(&path, &target)?;
    fs::write(target.join("draft"), "outside")?;
    unix::fs::symlink(&target, root.join("redirect"))?;
    unix::fs::symlink(root.join("redirect"), path)?;
    sandbox.git(&root, &["add", "redirect"])?;
    sandbox.assert_refused(
        sandbox.command(args),
        &["redirect is a symlink git tracks", "hint: share"],
    )
}

/// A broken ignore link must survive. Do not create an index that Git
/// might add to the next commit while that link is in the way.
#[test_case(&["map"]; "counts")]
#[test_case(&["search", "walrus"]; "pages")]
#[test_case(&["search", "walrus", "--unit", "passage"]; "passages")]
fn cache_writers_preserve_local_ignore_rules(args: &[&str]) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(root.join("notes.md"), "A walrus.\n")?;
    let cache = root.join(".wiki/cache");
    fs::create_dir(&cache)?;
    let ignore = cache.join(".gitignore");
    unix::fs::symlink("local-rules", &ignore)?;

    let output = sandbox.run(args)?;
    // Map can still report word counts without caching them.
    assert_eq!(output.status.success(), args[0] == "map", "{output}");
    assert_eq!(fs::read_link(&ignore)?, Path::new("local-rules"));
    assert_eq!(fs::read_dir(&cache)?.count(), 1);

    fs::remove_file(&ignore)?;
    let rules = "# Local rules\n*\n";
    fs::write(&ignore, rules)?;
    let output = sandbox.run(args)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(fs::read_to_string(&ignore)?, rules);
    assert!(fs::read_dir(cache)?.count() > 1);
    Ok(())
}

/// Checks that the count cache is protected only when map will write it.
#[test]
fn a_tracked_cache_blocks_word_counts_but_not_a_plain_map() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join("_index.md"),
        "# Home\n\n[[draft|draft]]: Trial.\n\n***\n",
    )?;
    fs::write(root.join("draft.md"), "A short note.\n")?;
    sandbox.git(&root, &["init", "-q"])?;
    unix::fs::symlink(sandbox.home(), root.join(".wiki/cache"))?;
    sandbox.git(&root, &["add", "-f", ".wiki/cache"])?;
    let before = tree(&sandbox.home())?;
    let plain = sandbox.run(&["map", "--no-words"])?;
    assert!(plain.status.success(), "{plain}");
    assert!(plain.stdout.contains("draft"), "{plain}");
    assert_eq!(tree(&sandbox.home())?, before);
    sandbox.assert_refused(
        sandbox.command(&["map"]),
        &[".wiki/cache is a symlink git tracks", "share a folder"],
    )
}

/// Checks all the names SQLite can write through, including the rollback
/// journal it can create before entering write-ahead log mode.
#[test_case("" ; "database")]
#[test_case("-wal" ; "write ahead log")]
#[test_case("-shm" ; "shared memory")]
#[test_case("-journal" ; "rollback journal")]
fn search_refuses_every_tracked_database_link(suffix: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(root.join("draft.md"), "Widgets.\n")?;
    sandbox.git(&root, &["init", "-q"])?;
    fs::create_dir(root.join(".wiki/cache"))?;
    let file = format!(".wiki/cache/pages.db{suffix}");
    let outside = sandbox.home().join("data");
    fs::write(&outside, b"\0other database\xff")?;
    unix::fs::symlink(outside, root.join(&file))?;
    sandbox.git(&root, &["add", "-f", &file])?;
    sandbox.assert_refused(
        sandbox.command(&["search", "widgets"]),
        &[&format!("{file} is a symlink git tracks")],
    )
}

/// Checks that an untracked root is usable, even in place of a directory
/// Git indexed, and that both caches follow the local cache link.
#[test]
fn local_links_can_move_the_wiki_and_its_cache() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let wiki = work.join("wiki");
    let notes = work.join("notes");
    let cache = sandbox.home().join("cache");
    sandbox.git(&work, &["init", "-q"])?;
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(wiki.join("draft.md"), "# Draft\n\nWidgets matter.\n")?;
    sandbox.git(&work, &["add", "wiki/draft.md"])?;
    fs::rename(&wiki, &notes)?;
    unix::fs::symlink("notes", &wiki)?;
    fs::create_dir(&cache)?;
    unix::fs::symlink(&cache, notes.join(".wiki/cache"))?;

    let made = sandbox.run(&["init"])?;
    assert!(made.status.success(), "{made}");
    assert!(fs::read_to_string(notes.join("_index.md"))?.contains("[[draft|draft]]"));
    assert!(notes.join(".obsidian/app.json").is_file());
    let new = sandbox.run(&["new", "extra", "--desc", "An extra.", "--content", "Text."])?;
    assert!(new.status.success(), "{new}");
    assert!(notes.join("extra/_index.md").is_file());
    let map = sandbox.run(&["map"])?;
    assert!(
        map.status.success() && map.stdout.contains("extra"),
        "{map}"
    );
    let search = sandbox.run(&["search", "widgets"])?;
    assert!(
        search.status.success() && search.stdout.contains("draft"),
        "{search}"
    );
    assert!(cache.join("counts.json").is_file());
    assert!(cache.join("pages.db").is_file());
    assert_eq!(fs::read_link(wiki)?, Path::new("notes"));
    assert_eq!(fs::read_link(notes.join(".wiki/cache"))?, cache);
    Ok(())
}

/// Checks that a missing Git matters for links only below a repository.
#[test]
fn a_link_needs_a_git_answer_only_inside_a_repository() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let wiki = work.join("notes");
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::write(wiki.join("draft.md"), "Draft.\n")?;
    unix::fs::symlink("notes", work.join("wiki"))?;
    let update = || {
        let mut command = sandbox.command(&["update"]);
        command.env("PATH", sandbox.home());
        command
    };
    let output = sandbox.observe(update())?;
    assert!(output.status.success(), "{output}");
    assert!(fs::read_to_string(wiki.join("_index.md"))?.contains("[[draft|draft]]"));

    sandbox.git(&work, &["init", "-q"])?;
    fs::write(wiki.join("pending.md"), "New draft.\n")?;
    sandbox.assert_refused(update(), &["'[ROOT]/work/wiki'", "git was not found"])?;
    let mut direct = sandbox.command(&["update", "--path", "notes"]);
    direct.env("PATH", sandbox.home());
    let output = sandbox.observe(direct)?;
    assert!(output.status.success(), "{output}");
    assert!(
        output.stderr.contains("Gitignore fence unavailable"),
        "{output}"
    );
    assert!(fs::read_to_string(wiki.join("_index.md"))?.contains("[[pending|pending]]"));
    Ok(())
}

/// Checks that failed repository and index queries cannot authorize a
/// write, and that a raw path in a Git diagnostic stays on one line.
#[test_case("exit 128", "git ended with exit status: 128" ; "silent failure")]
#[test_case("echo 'fatal: detected dubious ownership' >&2; exit 128", "fatal: detected dubious ownership" ; "unsafe repository")]
#[test_case("echo \"$HOME\"", "git names a different working tree" ; "another working tree")]
#[test_case("printf '\\n  fatal: \\377\\033[31m  \\nnext\\n' >&2\nexit 128", r"'fatal: \udcff\x1b[31m'" ; "unsafe bytes")]
#[test_case("case \"$*\" in *rev-parse*) echo \"$PWD\";; *) echo 'fatal: corrupt index' >&2; exit 128;; esac", "fatal: corrupt index" ; "index unavailable")]
fn git_must_answer_for_this_working_tree(script: &str, reason: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    fs::write(work.join("draft.md"), "Draft.\n")?;
    unix::fs::symlink(sandbox.home(), work.join(".wiki/cache"))?;
    let git = sandbox.home().join("git");
    fs::write(&git, format!("#!/bin/sh\n{script}\n"))?;
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755))?;
    let mut command = sandbox.command(&["update"]);
    command.env("PATH", sandbox.home());
    sandbox.assert_refused(
        command,
        &[&format!(
            ".wiki/cache is a symlink, and git could not tell whether it is tracked ({reason}).\n"
        )],
    )
}

/// Checks that map checks a linked fallback only when discovery selected it.
#[test]
fn an_unused_fallback_cannot_block_a_map_from_inside_the_wiki() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    let wiki = work.join("notes");
    fs::create_dir_all(wiki.join(".wiki"))?;
    fs::write(wiki.join(".wiki/settings.json"), "{}")?;
    fs::write(wiki.join("_index.md"), "# Notes\n\n***\n")?;
    let child = wiki.join("child");
    fs::create_dir(&child)?;
    for folder in [&work, &child] {
        unix::fs::symlink(&wiki, folder.join("wiki"))?;
        sandbox.git(folder, &["add", "wiki"])?;
    }
    let mut command = sandbox.command(&["map"]);
    command.current_dir(&child).env("PWD", &child);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    sandbox.assert_refused(
        sandbox.command(&["map"]),
        &["'[ROOT]/work/wiki' is a symlink git tracks"],
    )
}

/// Checks that the target's ancestors determine both the nested-wiki
/// refusal at init and the root selected by update.
#[test]
fn a_linked_default_path_resolves_from_its_target() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    let notes = work.join("notes");
    let chapter = notes.join("chapter");
    fs::create_dir_all(notes.join(".wiki"))?;
    fs::write(notes.join(".wiki/settings.json"), "{}")?;
    fs::create_dir(&chapter)?;
    fs::write(chapter.join("draft.md"), "# Draft\n")?;
    unix::fs::symlink("notes/chapter", work.join("wiki"))?;
    sandbox.assert_refused(sandbox.command(&["init"]), &["nested wikis"])?;

    fs::write(chapter.join("_index.md"), "# Chapter\n")?;
    let output = sandbox.run(&["update"])?;
    assert!(output.status.success(), "{output}");
    assert!(fs::read_to_string(notes.join("_index.md"))?.contains("[[chapter/_index|chapter/]]"));
    assert!(!chapter.join(".wiki").exists());
    let check = sandbox.run(&["update", "--check", "--path", "wiki"])?;
    assert!(check.status.success(), "{check}");
    Ok(())
}

/// Checks that init wires the repository holding the target of a local
/// link, even when the wiki folder does not exist yet.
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
    let mut command = sandbox.command(&["init"]);
    command.current_dir(&project).env("PWD", &project);
    let output = sandbox.observe(command)?;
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

/// Checks that vault JSON links are checked before bundled plugins can
/// supply their missing targets.
#[test_case("app.json" ; "link defaults")]
#[test_case("community-plugins.json" ; "enabled plugins")]
fn a_tracked_vault_link_is_refused_while_it_is_still_dangling(name: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::create_dir(root.join(".obsidian"))?;
    let link = format!(".obsidian/{name}");
    unix::fs::symlink("plugins/wiki-root-links/manifest.json", root.join(&link))?;
    sandbox.git(&root, &["add", &link])?;
    sandbox.assert_refused(
        sandbox.command(&["config"]),
        &[&format!("{link} is a symlink git tracks")],
    )
}

/// Checks that a vault settings link must resolve before plugins are installed.
#[test_case("app.json", libc::ELOOP ; "loop")]
#[test_case("plugins/wiki-root-links/main.js", libc::ENOENT ; "missing bundled asset")]
fn a_vault_settings_link_must_resolve_before_installation(target: &str, errno: i32) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::create_dir(root.join(".obsidian"))?;
    unix::fs::symlink(target, root.join(".obsidian/app.json"))?;
    sandbox.assert_refused(
        sandbox.command(&["config"]),
        &[".obsidian/app.json", &os_error(errno)],
    )
}

/// Checks that an earlier plugin cannot change a later source after the
/// check, making that second copy write through a tracked directory link.
#[test_case(false ; "destination still missing")]
#[test_case(true ; "empty destination")]
fn one_plugins_output_cannot_supply_another_plugins_input(exists: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    let staged = root.join(".wiki/obsidian/plugins");
    let vault = root.join(".obsidian/plugins");
    fs::create_dir_all(staged.join("a/child"))?;
    fs::write(staged.join("a/child/data.json"), "{}")?;
    if exists {
        fs::create_dir_all(vault.join("a"))?;
    }
    fs::create_dir_all(vault.join("z"))?;
    fs::write(sandbox.home().join("data.json"), "private draft")?;
    unix::fs::symlink(vault.join("a"), staged.join("z"))?;
    unix::fs::symlink(sandbox.home(), vault.join("z/child"))?;
    sandbox.git(&root, &["add", ".obsidian/plugins/z/child"])?;
    sandbox.assert_refused(sandbox.command(&["config"]), &[".wiki/obsidian/plugins/z"])
}

/// Checks that a linked output cannot overwrite staged settings even when
/// there are no staged plugins.
#[test_case(".obsidian" ; "vault")]
#[test_case(".obsidian/plugins" ; "plugins")]
#[test_case(".obsidian/plugins/wiki-root-links" ; "bundled plugin")]
fn config_cannot_install_into_its_source(destination: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let staged = root.join(".wiki/obsidian");
    fs::create_dir_all(&staged)?;
    fs::write(staged.join("manifest.json"), r#"{"name": "Draft"}"#)?;
    let link = root.join(destination);
    fs::create_dir_all(link.parent().expect("vault directory"))?;
    unix::fs::symlink(staged, link)?;
    sandbox.assert_refused(
        sandbox.command(&["config"]),
        &[".wiki/obsidian is also a folder the install writes in"],
    )
}
