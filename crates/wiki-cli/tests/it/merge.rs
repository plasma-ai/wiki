//! Tests of the installed git driver and the files git hands to `_merge`.

use std::env;
use std::fs;
use std::io;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::UNIX_EPOCH;

use serde_json::Value;
use test_case::test_case;

use crate::support::RunOutput;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::git;
use crate::support::signal;
use crate::support::spawned::Spawned;
use crate::support::tree::tree;

/// The common ancestor's stamp and the stamps on the two branches.
const BASE: &str = "2001-01-01T00:00:00Z";
const OURS: &str = "2001-02-01T00:00:00Z";
const THEIRS: &str = "2001-03-01T00:00:00Z";

/// Runs configuration offline and returns the diagnostics.
fn configure(sandbox: &Sandbox) -> TestResult<String> {
    let run = sandbox.run(&["config"])?;
    assert!(run.status.success(), "{run}");
    Ok(run.stderr)
}

/// Checks that a driver setup problem appears as a note and never fails lint.
fn check_note(sandbox: &Sandbox, kind: &str, expected: usize) -> TestResult {
    let lint = sandbox.run(&["lint", "--json"])?;
    assert!(lint.status.success(), "{lint}");
    let report: Value = serde_json::from_str(&lint.stdout)?;
    let notes = report["notes"]
        .as_array()
        .expect("notes should be an array");
    let count = notes.iter().filter(|row| row["kind"] == kind).count();
    assert_eq!(count, expected, "{kind}: {report}");
    Ok(())
}

/// Adds the wiki's Markdown files to the commit, leaving caches local.
fn publish(sandbox: &Sandbox, stamp: &str) -> TestResult {
    let mut command = sandbox.command(&["update"]);
    command.env("WIKI_FREEZE_TIME", stamp);
    let run = sandbox.observe(command)?;
    assert!(run.status.success(), "{run}");
    sandbox.git(&sandbox.work(), &["add", "-A", "--", "wiki/*.md"])?;
    sandbox.git(&sandbox.work(), &["commit", "-qm", stamp])?;
    Ok(())
}

/// Checks that init respects the repository's last byte, ignores redirection
/// to a neighboring checkout, and leaves unrelated staged work untouched.
#[test_case(" "; "space")]
#[test_case("\n"; "line break")]
fn init_wires_only_the_enclosing_repository(suffix: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join(format!("repo{suffix}"));
    let decoy = sandbox.work().join("repo");
    let git = |args: &[&str]| sandbox.git(&root, args);
    fs::create_dir(&root)?;
    git(&["init", "-q"])?;
    sandbox.git(&sandbox.work(), &["init", "-q", "repo"])?;
    let before = tree(&decoy)?;
    let attributes = root.join(".gitattributes");
    fs::write(&attributes, "# local rules\r\n*.md merge=union")?;
    git(&["add", ".gitattributes"])?;
    git(&["commit", "-qm", "rules"])?;
    fs::write(root.join("pending"), "unrelated work")?;
    git(&["add", "pending"])?;
    let staged = git(&["ls-files", "--stage"])?;

    let mut command = sandbox.command(&["init", "guide"]);
    command
        .current_dir(&root)
        .env("GIT_DIR", decoy.join(".git"))
        .env("GIT_WORK_TREE", &decoy);
    let run = sandbox.observe(command)?;
    assert!(run.status.success(), "{run}");
    assert_eq!(tree(&decoy)?, before);
    assert_eq!(git(&["ls-files", "--stage"])?, staged);
    assert!(!git(&["config", "--local", "merge.wiki.driver"])?.is_empty());
    assert_eq!(
        fs::read_to_string(attributes)?,
        "# local rules\r\n*.md merge=union\r\n\r\n# Wiki index merge driver\r\n**/_index.md merge=wiki\r\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("wiki/.gitattributes"))?,
        "# Wiki page merge driver\n*.md merge=wiki\n"
    );
    assert_eq!(
        git(&[
            "check-attr",
            "merge",
            "--",
            "docs/_index.md",
            "wiki/a/b/p.md",
            "readme.md"
        ])?,
        "docs/_index.md: merge: wiki\nwiki/a/b/p.md: merge: wiki\nreadme.md: merge: union"
    );
    Ok(())
}

/// Merges the other branch with the tested binary on Git's search path.
fn merge_branches(sandbox: &Sandbox) -> TestResult<RunOutput> {
    let bin = sandbox.home().join("bin");
    fs::create_dir(&bin)?;
    unix::fs::symlink(git::real_git()?, bin.join("git"))?;
    unix::fs::symlink(env!("CARGO_BIN_EXE_wiki"), bin.join("wiki"))?;
    let mut command = sandbox.git_command(&sandbox.work(), &["merge", "--no-edit", "theirs"]);
    command.env(
        "PATH",
        env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")])?,
    );
    sandbox.observe(command)
}

/// Checks that a fresh clone warns until configured, then merges two
/// published branches without losing prose, additions or a deletion.
#[test]
fn a_configured_clone_merges_both_branches_before_update() -> TestResult {
    let origin = Sandbox::new()?;
    let source = origin.work();
    origin.git(&source, &["init", "-q"])?;
    let mut init = origin.command(&["init", "guide"]);
    init.env("WIKI_FREEZE_TIME", BASE);
    let run = origin.observe(init)?;
    assert!(run.status.success(), "{run}");
    origin.git(
        &source,
        &[
            "add",
            ".gitattributes",
            "wiki/.gitattributes",
            "wiki/.wiki/settings.json",
        ],
    )?;
    fs::write(
        source.join("wiki/notes.md"),
        "# Notes\n\nStart.\n\nMiddle.\n\nEnd.\n",
    )?;
    fs::write(source.join("wiki/old.md"), "Obsolete.\n")?;
    publish(&origin, BASE)?;

    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    let wiki = root.join("wiki");
    let page = wiki.join("notes.md");
    let index = wiki.join("_index.md");
    let git = |args: &[&str]| sandbox.git(&root, args);
    git(&["clone", "-q", &source.to_string_lossy(), "."])?;
    let staged = git(&["ls-files", "--stage"])?;
    check_note(&sandbox, "merge_driver_unconfigured", 1)?;
    configure(&sandbox)?;
    check_note(&sandbox, "merge_driver_unconfigured", 0)?;
    configure(&sandbox)?;
    assert_eq!(git(&["ls-files", "--stage"])?, staged);
    git(&[
        "diff",
        "--exit-code",
        "HEAD",
        "--",
        ".gitattributes",
        "wiki/.gitattributes",
    ])?;

    let original = fs::read_to_string(&page)?;
    let edit = |from: &str, to: &str| -> TestResult {
        fs::write(&page, original.replace(from, to))?;
        // Set the edit time outside the grace period of the January stamp.
        let edited = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs::File::options()
            .write(true)
            .open(&page)?
            .set_modified(edited)?;
        Ok(())
    };
    git(&["checkout", "-qb", "theirs"])?;
    edit("End.", "Their ending.")?;
    fs::write(wiki.join("alpha.md"), "Alpha.\n")?;
    fs::write(
        &index,
        fs::read_to_string(&index)?.replace("name: guide", "name: guide\ntitle: Field guide"),
    )?;
    publish(&sandbox, THEIRS)?;

    git(&["checkout", "-qb", "ours", "HEAD^"])?;
    edit("Start.", "Our opening.")?;
    fs::write(wiki.join("zebra.md"), "Zebra.\n")?;
    fs::remove_file(wiki.join("old.md"))?;
    publish(&sandbox, OURS)?;

    let expected = format!(
        "---\nname: notes\ntitle: Notes\ndesc: ...\ntags: []\nsources: []\ncreated: {BASE}\nupdated: {THEIRS}\n---\n\n\
         # Notes\n\nOur opening.\n\nMiddle.\n\nTheir ending.\n"
    );
    // Without wiki the registered fallback exposes both stamps for resolution.
    let bin = sandbox.home().join("fallback");
    fs::create_dir(&bin)?;
    unix::fs::symlink(git::real_git()?, bin.join("git"))?;
    let mut command = sandbox.git_command(&root, &["merge", "--no-edit", "theirs"]);
    command.env("PATH", &bin);
    let fallback = sandbox.observe(command)?;
    assert_eq!(fallback.status.code(), Some(1), "{fallback}");
    let stamp = format!("updated: {THEIRS}");
    let conflict = format!("<<<<<<< ours\nupdated: {OURS}\n=======\n{stamp}\n>>>>>>> theirs");
    assert_eq!(
        fs::read_to_string(&page)?,
        expected.replace(&stamp, &conflict)
    );
    git(&["merge", "--abort"])?;

    let merged = merge_branches(&sandbox)?;
    assert!(merged.status.success(), "{merged}");
    assert_eq!(git(&["ls-files", "-u"])?, "");
    assert!(!wiki.join("old.md").exists());
    assert_eq!(fs::read_to_string(&page)?, expected);
    assert_eq!(
        fs::read_to_string(&index)?,
        format!(
            "---\nname: guide\ntitle: Field guide\ndesc: ...\ntags: []\nsources: []\ncreated: {BASE}\nupdated: {THEIRS}\n---\n\n\
             # Field guide\n\n[[alpha|alpha]]: ...\n\n[[notes|notes]]: ...\n\n[[zebra|zebra]]: ...\n\n***\n"
        )
    );
    let check = sandbox.run(&["update", "--check"])?;
    assert!(check.status.success(), "{check}");
    Ok(())
}

/// Checks that pending work at the repository root gets one warning
/// for both missing rules, and a clean retry appends each mapping once.
#[test]
fn config_protects_pending_rules_and_repairs_a_partial_mapping() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    let git = |args: &[&str]| sandbox.git(&root, args);
    git(&["init", "-q"])?;
    git(&["config", "status.showUntrackedFiles", "no"])?;
    let path = root.join(".gitattributes");
    let pending = "*.png binary\n";
    fs::write(&path, pending)?;
    let run = sandbox.run(&["init", "--path", "."])?;
    assert!(run.status.success(), "{run}");
    assert_eq!(fs::read_to_string(&path)?, pending);
    let warnings: Vec<_> = run
        .stderr
        .lines()
        .filter(|line| line.contains(".gitattributes"))
        .collect();
    assert_eq!(warnings.len(), 1, "{run}");
    assert!(
        warnings[0].contains("'**/_index.md merge=wiki' and '*.md merge=wiki'"),
        "{run}"
    );
    assert!(!git(&["config", "--local", "merge.wiki.driver"])?.is_empty());

    git(&["add", ".gitattributes"])?;
    git(&["commit", "-qm", "rules"])?;
    configure(&sandbox)?;
    let index = "*.png binary\n\n# Wiki index merge driver\n**/_index.md merge=wiki\n";
    let both = format!("{index}\n# Wiki page merge driver\n*.md merge=wiki\n");
    assert_eq!(fs::read_to_string(&path)?, both);

    fs::write(&path, index)?;
    check_note(&sandbox, "page_merge_unmapped", 1)?;
    let warnings = configure(&sandbox)?;
    assert!(
        warnings.contains("did not add '*.md merge=wiki'"),
        "{warnings}"
    );
    assert_eq!(fs::read_to_string(&path)?, index);
    git(&["commit", "-qam", "index rule"])?;
    configure(&sandbox)?;
    assert_eq!(fs::read_to_string(path)?, both);
    check_note(&sandbox, "page_merge_unmapped", 0)?;
    Ok(())
}

/// Checks that a dangling attributes link or a FIFO in git's rules stops
/// config before any changes to the vault, the link target or git config.
#[test_case("wiki/.gitattributes", "a symlink"; "dangling page attributes")]
#[test_case(".gitattributes", "a symlink"; "dangling index attributes")]
#[test_case(".git/info/attributes", "not a regular file"; "private attributes pipe")]
#[test_case(".gitignore", "not a regular file"; "ignore pipe")]
fn config_refuses_unsafe_rules_before_installing(file: &str, reason: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::create_dir_all(root.join("wiki/.wiki"))?;
    fs::write(root.join("wiki/.wiki/settings.json"), "{}")?;
    fs::write(root.join("wiki/_index.md"), "# Notes\n\n***\n")?;
    fs::create_dir(root.join("wiki/.obsidian"))?;
    fs::write(root.join("wiki/.obsidian/app.json"), "{\"editor\":true}")?;
    let outside = sandbox.home().join("rules");
    if file.ends_with(".gitattributes") {
        unix::fs::symlink(&outside, root.join(file))?;
    } else {
        fs::create_dir_all(root.join(".git/info"))?;
        assert!(
            Command::new("mkfifo")
                .arg(root.join(file))
                .status()?
                .success()
        );
    }
    sandbox.assert_refused(
        sandbox.command(&["config"]),
        &[file.trim_start_matches("wiki/"), reason],
    )
}

/// Writes fresh sides for each run. Settling stamps can also change theirs.
fn driver(sandbox: &Sandbox, path: &str, sides: [impl AsRef<[u8]>; 3]) -> TestResult<Command> {
    for (file, text) in [".O", ".A", ".B"].into_iter().zip(sides) {
        fs::write(sandbox.work().join(file), text)?;
    }
    Ok(sandbox.command(&["_merge", ".O", ".A", ".B", "11", path]))
}

/// Runs the driver and reads the result from git's current copy.
fn merge(sandbox: &Sandbox, path: &str, sides: [&str; 3], code: i32) -> TestResult<String> {
    let run = sandbox.observe(driver(sandbox, path, sides)?)?;
    assert_eq!(run.status.code(), Some(code), "{path}: {run}");
    Ok(fs::read_to_string(sandbox.work().join(".A"))?)
}

/// The policy of a wiki with one excluded subtree and explicit UTC offsets.
const POLICY: &str =
    r#"{"exclude":{"patterns":["drafts"]},"timestamp":{"format":"%Y-%m-%dT%H:%M:%S%:z"}}"#;

/// Checks that managed pages settle stamps by instant, leaving an
/// authored conflict. Elsewhere both conflicts belong to the text merge.
#[test_case("./notes.md", ".gitignore", "", true; "managed page")]
#[test_case("notes.md", ".gitignore", "*\n", true; "whole wiki ignored")]
#[test_case("drafts/notes.md", ".gitignore", "", false; "excluded folder")]
#[test_case("local.md", ".gitignore", "local.md\n", false; "ignored page")]
#[test_case(".draft/notes.md", ".gitignore", "", false; "hidden folder")]
#[test_case("notes.txt", ".gitignore", "", false; "other text")]
#[test_case("notes.md", ".wiki/wiki.py", "raise SystemExit(3)\n", false; "custom hook")]
#[test_case("notes.md", ".wiki/settings.json", "{", false; "broken settings")]
fn only_managed_pages_settle_stamps(
    path: &str,
    file: &str,
    contents: &str,
    managed: bool,
) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::write(root.join(".wiki/settings.json"), POLICY)?;
    fs::write(root.join(file), contents)?;
    // Leave enough context to keep the stamp and prose conflicts separate.
    let page = |stamp: &str, text: &str| {
        format!("---\n{stamp}\n---\n\n# Notes\n\nOverview.\n\n## Details\n\n{text}\n")
    };
    let base = page("updated: 2026-01-01T07:00:00+00:00", "Original.");
    let ours = page("updated: 2026-01-01T10:00:00+02:00", "Our text.");
    let theirs = page("updated: 2026-01-01T09:00:00+00:00", "Their text.");
    let (code, stamp) = if managed {
        (1, "updated: 2026-01-01T09:00:00+00:00")
    } else {
        (
            2,
            "<<<<<<<<<<< ours\nupdated: 2026-01-01T10:00:00+02:00\n===========\n\
             updated: 2026-01-01T09:00:00+00:00\n>>>>>>>>>>> theirs",
        )
    };
    let result = merge(&sandbox, path, [&base, &ours, &theirs], code)?;
    let conflict = "<<<<<<<<<<< ours\nOur text.\n===========\nTheir text.\n>>>>>>>>>>> theirs";
    assert_eq!(result, page(stamp, conflict));
    Ok(())
}

/// Checks that two authors creating a page take the earliest creation and
/// latest edit by instant. With an existing creation, that key belongs to Git.
#[test]
fn the_driver_settles_creation_only_for_a_new_page() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join(".wiki/settings.json"), POLICY)?;
    let page = |created: &str, updated: &str| {
        format!("---\r\ncreated: {created}\r\nupdated: {updated} # keep\r\n---\r\n")
    };
    let first = "2026-01-01T10:30:00+02:00"; // 08:30 UTC
    let last = "2026-01-01T09:00:00Z";
    let ours = format!("---\r\ncreated: {first}\r\nupdated: >- # keep\r\n  {first}\r\n---\r\n");
    let theirs = page(last, last);
    let result = merge(&sandbox, "notes.md", ["", &ours, &theirs], 0)?;
    assert_eq!(result, page(first, last));

    let base = page(BASE, BASE);
    let result = merge(&sandbox, "notes.md", [&base, &ours, &theirs], 1)?;
    assert!(result.contains(&format!("created: {first}")), "{result}");
    assert!(result.contains(&format!("created: {last}")), "{result}");
    assert_eq!(result.matches("updated:").count(), 1, "{result}");
    assert!(
        result.contains(&format!("updated: {last} # keep")),
        "{result}"
    );
    Ok(())
}

/// Checks that an equal instant preserves our spelling and that a one-sided
/// comment does not change a shared quoted value.
#[test]
fn a_tie_keeps_the_authors_stamp_spelling() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join(".wiki/settings.json"), POLICY)?;
    let page = |stamp: &str| format!("---\nupdated: {stamp}\n---\n");
    let ours = page("2026-01-01T10:00:00+0100");
    let theirs = page("2026-01-01T09:00:00Z");
    assert_eq!(merge(&sandbox, "notes.md", ["", &ours, &theirs], 0)?, ours);
    let base = page(&format!("'{BASE}'"));
    let note = page(&format!("'{BASE}' # reviewed"));
    assert_eq!(merge(&sandbox, "notes.md", [&base, &note, &base], 0)?, note);
    Ok(())
}

/// Checks that a clock alone cannot decide which side edited the page last.
#[test]
fn yearless_stamps_cannot_resolve_a_conflict() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(
        sandbox.work().join(".wiki/settings.json"),
        r#"{"timestamp":{"format":"%H:%M"}}"#,
    )?;
    let sides = ["12:00", "00:01", "23:59"]
        .map(|time| format!("---\nupdated: {time}\n---\n\n# Notes\n\n***\n"));
    let sides = sides.each_ref().map(String::as_str);
    let result = merge(&sandbox, "notes.md", sides, 1)?;
    assert!(
        result.contains("updated: 23:59") && result.contains("updated: 00:01"),
        "{result}"
    );
    assert_eq!(merge(&sandbox, "_index.md", sides, 0)?, sides[1]);
    Ok(())
}

/// Checks that a merged stamp keeps its key and value aliases and any comment.
#[test_case("notes.md", "&field updated", " # reviewed\n  &day ", " # reviewed"; "continued value")]
#[test_case("_index.md", "!<tag:yaml.org,2002:str> &field 'updated'", " &day ", ""; "tagged index key")]
fn a_merged_stamp_keeps_its_anchors(
    path: &str,
    key: &str,
    prefix: &str,
    comment: &str,
) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let tail = "\ncolumn: *field\nwhen: *day\n---\n\n# Guide\n\n***\n";
    let base = format!("---\n{key}:{prefix}{BASE}{tail}");
    let ours = base.replace(BASE, OURS);
    let theirs = base.replace(BASE, &format!("'{THEIRS}'"));
    let result = merge(&sandbox, path, [&base, &ours, &theirs], 0)?;
    assert_eq!(result, format!("---\n{key}: &day {THEIRS}{comment}{tail}"));
    Ok(())
}

/// Checks that a rewrite that would orphan an alias leaves the original
/// stamp lines for Git, even when the index driver normalizes other fields.
#[test]
fn an_unsafe_index_restamp_leaves_both_values_for_resolution() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let prefix = "\u{feff}  &day ";
    let base = format!("---\nupdated:\n{prefix}{BASE}\nwhen: *day\n---\n\n# Guide\n\n***\n");
    let ours = base.replace(BASE, OURS);
    let theirs = base.replace(BASE, THEIRS);
    let result = merge(&sandbox, "_index.md", [&base, &ours, &theirs], 1)?;
    let conflict = format!(
        "<<<<<<<<<<< ours\n{prefix}{OURS}\n===========\n{prefix}{THEIRS}\n>>>>>>>>>>> theirs"
    );
    assert_eq!(result, base.replace(&format!("{prefix}{BASE}"), &conflict));
    Ok(())
}

/// Checks that a timestamp read from a flow or indented mapping cannot
/// cause a second, column-zero timestamp to be written beside it.
#[test_case("notes.md", "{updated: 'DATE'}"; "page flow mapping")]
#[test_case("_index.md", "  updated: DATE"; "indented index mapping")]
fn unaddressable_stamps_stay_in_the_text_merge(path: &str, field: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let sides = [BASE, OURS, THEIRS].map(|stamp| {
        format!(
            "---\n{}\n---\n\n# Guide\n\n***\n",
            field.replace("DATE", stamp)
        )
    });
    let result = merge(&sandbox, path, sides.each_ref().map(String::as_str), 1)?;
    assert_eq!(
        result,
        format!(
            "---\n<<<<<<<<<<< ours\n{}\n===========\n{}\n>>>>>>>>>>> theirs\n---\n\n# Guide\n\n***\n",
            field.replace("DATE", OURS),
            field.replace("DATE", THEIRS)
        )
    );
    Ok(())
}

/// Checks that help-like paths reach git even with global options and
/// invalid public-command settings, which would otherwise stop the run.
#[test_case(&["_merge"], "-h.md"; "leading dash")]
#[test_case(&["_merge"], "--"; "a literal separator as a filename")]
#[test_case(&["--color", "never", "_merge"], "--help"; "after a valued option")]
#[test_case(&["-q", "_merge", "--"], "-h"; "after the separator")]
fn a_help_like_path_is_merged(prefix: &[&str], path: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut args = prefix.to_vec();
    args.extend([".O", ".A", ".B", "7", path]);
    for (name, text) in [(".O", "base\n"), (".A", "ours\n"), (".B", "theirs\n")] {
        fs::write(sandbox.work().join(name), text)?;
    }
    let mut command = sandbox.command(&args);
    command
        .env("WIKI_THREADS", "bad")
        .env("WIKI_FREEZE_TIME", "bad");
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(1), "{run}");
    assert_eq!((run.stdout.as_str(), run.stderr.as_str()), ("", ""));
    assert_eq!(
        fs::read(sandbox.work().join(".A"))?,
        b"<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n"
    );
    Ok(())
}

/// Git would treat help's zero exit code as a successful merge.
#[test]
fn a_filename_cannot_hide_a_merge_driver_usage_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    fs::write(sandbox.work().join(".A"), "ours")?;
    let run = sandbox.run(&[
        "--color", "invalid", "_merge", ".O", ".A", ".B", "7", "--help",
    ])?;
    assert_eq!(run.status.code(), Some(2), "{run}");
    assert_eq!(run.stdout, "");
    assert!(run.stderr.contains("--color"), "{run}");
    assert_eq!(fs::read(sandbox.work().join(".A"))?, b"ours");
    Ok(())
}

/// Checks that even an excluded index keeps unilateral asset edits and
/// continuations, takes our competing edit and repairs an escaped addition.
#[test]
fn an_excluded_index_still_merges_whole_rows() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join(".wiki/settings.json"), POLICY)?;
    let base = "# drafts\n\n[[map.png|map]]: Map.\n\n[[plan.svg|plan]]: Plan.\n\n***\n";
    let ours = base.replace("Plan.", "Our plan.");
    let theirs = "# drafts\n\n[[map.png|map]]: County\nmap.\n\n[[plan.svg|plan]]: Their plan.\n\n\
        \\[\\[a\\_b.png|a\\_b\\]\\]: Extra \\[detail\\].\n\n***\n";
    let result = merge(&sandbox, "drafts/_index.md", [base, &ours, theirs], 0)?;
    assert_eq!(
        result,
        "# drafts\n\n[[a_b.png|a_b]]: Extra \\[detail\\].\n\n[[map.png|map]]: County\nmap.\n\n\
        [[plan.svg|plan]]: Our plan.\n\n***\n"
    );
    Ok(())
}

/// Checks that converting a CRLF index to LF on both branches cannot hide
/// an asset description edit or bring back a deleted page.
#[test]
fn line_ending_changes_preserve_row_edits_and_deletions() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let index = "# w\n\n[[map.png|map.png]]: Northern\nsector.\n\n[[old|old]]: ...\n\n***\n";
    let base = index.replace('\n', "\r\n");
    let replaced = index.replace("old", "new");
    let edited = index.replace("sector.", "district.");
    for [ours, theirs] in [[&replaced, &edited], [&edited, &replaced]] {
        assert_eq!(
            merge(&sandbox, "_index.md", [&base, ours, theirs], 0)?,
            "# w\n\n[[map.png|map.png]]: Northern\ndistrict.\n\n[[new|new]]: ...\n\n***\n"
        );
    }
    Ok(())
}

/// Checks that escaping a row leaves the author's backslashes alone and
/// cannot hide an asset description edit on the other branch.
#[test_case("Use a\\_b.", "Use a\\_b."; "authored escape")]
#[test_case("Use c_d.", "Use c\\_d."; "backslash added on an unformatted row")]
#[test_case("See [[legend]].", "See \\[\\[legend\\]\\]."; "nested link")]
#[test_case("See a\\_b\nand [[map_key]].", "See a\\_b\nand \\[\\[map\\_key\\]\\]."; "continuation")]
fn an_escaped_asset_row_keeps_the_edited_description(desc: &str, formatted: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = format!("# w\n\n[[map.png|map]]: {desc}\n\n***\n");
    let escaped = format!("# w\n\n\\[\\[map.png|map\\]\\]: {formatted}\n\n***\n");
    let edited = base.replace(desc, "Use c\\_d.");
    for [ours, theirs] in [[&escaped, &edited], [&edited, &escaped]] {
        assert_eq!(
            merge(&sandbox, "_index.md", [&base, ours, theirs], 0)?,
            edited
        );
    }
    Ok(())
}

/// Checks that a backslash added to a description is an edit when the
/// asset link was already escaped in the common ancestor.
#[test]
fn an_escaped_base_row_keeps_a_new_description_escape() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = "# w\n\n\\[\\[map.png|map\\]\\]: Use a_b.\n\n***\n\nNotes.\n";
    let ours = base.replace("Notes.", "Our notes.");
    let theirs = base.replace("a_b", "a\\_b");
    let result = merge(&sandbox, "_index.md", [base, &ours, &theirs], 0)?;
    assert_eq!(
        result,
        "# w\n\n[[map.png|map]]: Use a\\_b.\n\n***\n\nOur notes.\n"
    );
    Ok(())
}

/// Checks that both independently added assets survive, including a
/// multiline description on an incoming row indented with Unicode space.
#[test_case("\u{a0}"; "nonbreaking space")]
#[test_case(" \u{3000}\t"; "mixed indentation")]
fn an_indented_asset_row_survives_a_merge(space: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = "# w\n\n***\n";
    let ours = "# w\n\n[[a.png|a.png]]: First.\n\n***\n";
    let row = format!("{space}[[b.png|b.png]]: Second\nimage.\n\n");
    let theirs = base.replace("***", &format!("{row}***"));
    let result = merge(&sandbox, "_index.md", [base, ours, &theirs], 0)?;
    assert_eq!(result, ours.replace("***", &format!("{row}***")));
    Ok(())
}

/// Checks that a damaged block contributes only its prose, and a block
/// behind repeated byte order marks still contributes its authored fields.
#[test_case("\u{feff}\u{feff}---", "Their description.", "[[b|b]]: Added.\n\n"; "marked opener")]
#[test_case("- - -", "Base.", ""; "damaged opener")]
fn only_a_readable_block_contributes_rows(opener: &str, desc: &str, row: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = "---\nname: w\ndesc: Base.\n---\n\n# w\n\n***\n\nNotes.\n";
    let ours = base.replace("***", "[[a|a]]: Ours.\n\n***");
    let theirs = format!(
        "{opener}\nname: w\ndesc: Their description.\n---\n\n# w\n\n[[b|b]]: Added.\n\n***\n\nNew notes.\n"
    );
    let result = merge(&sandbox, "_index.md", [base, &ours, &theirs], 0)?;
    assert_eq!(
        result,
        format!(
            "---\nname: w\ndesc: {desc}\n---\n\n# w\n\n[[a|a]]: Ours.\n\n{row}***\n\nNew notes.\n"
        )
    );
    Ok(())
}

/// Checks that the heading follows an incoming title change, while the
/// creation-date correction and our prose both survive.
#[test_case("name: w", "w", ""; "removed title")]
#[test_case("name: w\ntitle: Manual", "Manual", "\u{a0}"; "nonbreaking space at fence")]
#[test_case("'name': w\ntitle: Manual", "Manual", ""; "quoted key")]
#[test_case("name: w\n\u{feff}\u{feff}\ntitle: [a]", "[a]", ""; "marked title")]
fn an_index_preserves_authored_fields_across_a_prose_edit(
    fields: &str,
    heading: &str,
    space: &str,
) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = format!(
        "---\nname: w\ntitle: Guide\ncreated:\n  {BASE}\n---\n\n# Guide\n\n***\n\nNotes.\n"
    );
    let ours = base.replace("Notes.", "Our notes.");
    let theirs = format!(
        "---\n{fields}\ncreated:\n  {THEIRS}\n---{space}\n\n# {heading}\n\n***\n\nNotes.\n"
    );
    let result = merge(&sandbox, "_index.md", [&base, &ours, &theirs], 0)?;
    assert_eq!(result, theirs.replace("Notes.", "Our notes."));
    Ok(())
}

/// Checks that ambiguous rows prevent even a heading rewrite after a clean merge.
#[test_case("[[b|b]]: First.\n\n[[a|a]]: Second.\n"; "missing delimiter")]
#[test_case("[[café|z]]: First.\n\n[[cafe\u{301}|a]]: Second.\n\n***\n"; "equivalent targets")]
#[test_case("[[a|z]]: First.\n\n[[a|a]]: Second.\n\n***\n"; "repeated target")]
fn an_ambiguous_index_keeps_the_merged_bytes(rows: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = format!("---\nname: w\ntitle: Old\n---\n\n# Old\n\n{rows}");
    let ours = base.replace("First.", "Our description.");
    let theirs = base.replace("title: Old", "title: New");
    let result = merge(&sandbox, "_index.md", [&base, &ours, &theirs], 0)?;
    assert_eq!(result, ours.replace("title: Old", "title: New"));
    Ok(())
}

/// Checks that sorting keeps continuations with their rows and preserves
/// the heading's spacing, mixed line endings and final prose bytes.
#[test]
fn only_the_reordered_rows_are_rendered() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let head = "---\nname: guide\n---\r\n\r\n# guide  \r\n\r\n";
    let body = "***\r\n\r\n[[z|z]]: In the prose.\r\n\r\n# Notes";
    let base = format!("{head}{body}");
    let ours = format!("{head}[[a|a]]: A.\r\n\r\n{body}");
    let theirs = format!("{head}[[b|[x] b]]: B\r\ncontinued.\r\n\r\n[[_index|..]]\r\n\r\n{body}");
    let result = merge(&sandbox, "_index.md", [&base, &ours, &theirs], 0)?;
    assert_eq!(
        result,
        format!("{head}[[_index|..]]\n\n[[b|[x] b]]: B\ncontinued.\n\n[[a|a]]: A.\n\n{body}")
    );
    Ok(())
}

/// Checks that a line inside a quoted description merges as authored text
/// even when it looks like a generated key.
#[test_case("name"; "name also present")]
#[test_case("updated"; "no such key")]
fn generated_keys_inside_descriptions_survive_a_merge(key: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base =
        format!("---\nname: w\ndesc: \"First\n{key}: last.\"\n---\n\n# w\n\n***\n\nNotes.\n");
    let ours = base.replace("Notes.", "Our notes.");
    let theirs = base.replace("last.", "new.");
    let result = merge(&sandbox, "_index.md", [&base, &ours, &theirs], 0)?;
    assert_eq!(result, ours.replace("last.", "new."));

    let ours = base.replace("last.", "ours.");
    let result = merge(&sandbox, "_index.md", [&base, &ours, &theirs], 1)?;
    assert!(result.contains(&format!("{key}: ours.\"")), "{result}");
    assert!(result.contains(&format!("{key}: new.\"")), "{result}");
    Ok(())
}

/// Checks that marked generated fields settle once, while an authored
/// correction to an existing creation stamp and a real conflict survive.
#[test]
fn generated_key_churn_does_not_hide_a_description_conflict() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let marks = "\u{feff}\u{feff}";
    let base = format!(
        "---\nname: w\ndesc: Base.\ntags: []\n{marks}created: {OURS}\nupdated: {BASE}\n---\n\n# w\n\n***\n"
    );
    let ours = base.replace("Base.", "Ours.").replace(BASE, OURS);
    let theirs = format!(
        "---\nname: |-\n{marks}  w\ndesc: Theirs.\ntags: []\ncreated: {THEIRS}\n{marks}updated: {THEIRS}\n---\n\n# w\n\n***\n"
    );
    let result = merge(&sandbox, "_index.md", [&base, &ours, &theirs], 1)?;
    assert_eq!(
        result,
        format!(
            "---\nname: w\n<<<<<<<<<<< ours\ndesc: Ours.\n===========\ndesc: Theirs.\n>>>>>>>>>>> theirs\n\
             tags: []\ncreated: {THEIRS}\nupdated: {THEIRS}\n---\n\n# w\n\n***\n"
        )
    );
    Ok(())
}

/// Checks that the script still merges rows when a hook, an unknown zone
/// or non-UTF-8 prose prevents the driver from settling the stamps.
#[test_case(".wiki/wiki.py", "raise SystemExit(3)", b"Base.", b"Notes.", "za"; "custom hook")]
#[test_case(".wiki/settings.json", r#"{"timestamp":{"timezone":"No/Such_Zone"}}"#, b"Base.", b"Notes.", "az"; "invalid timestamp policy")]
#[test_case(".wiki/settings.json", "{}", b"Base.", b"N\xff", "za"; "non UTF-8 prose")]
#[test_case(".wiki/settings.json", "{}", b"N\xff", b"Repaired.", "za"; "theirs repairs non UTF-8 prose")]
fn the_index_keeps_what_cannot_be_settled(
    file: &str,
    text: &str,
    prior: &[u8],
    body: &[u8],
    order: &str,
) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    fs::write(sandbox.work().join(file), text)?;
    let index = |stamp: &str, rows: &str, body: &[u8]| {
        let mut bytes = format!("---\nname: w\nupdated: {stamp}\n---\n\n# w\n\n").into_bytes();
        for name in rows.chars() {
            bytes.extend_from_slice(format!("[[{name}|{name}]]: Page.\n\n").as_bytes());
        }
        bytes.extend_from_slice(b"***\n\n");
        bytes.extend_from_slice(body);
        bytes.push(b'\n');
        bytes
    };
    let sides = [
        index(BASE, "", prior),
        index(OURS, "z", prior),
        index(THEIRS, "a", body),
    ];
    let run = sandbox.observe(driver(&sandbox, "_index.md", sides)?)?;
    assert!(run.status.success(), "{run}");
    assert_eq!(
        fs::read(sandbox.work().join(".A"))?,
        index(OURS, order, body)
    );
    Ok(())
}

/// Checks that combining clean index rows and prose cannot leave a conflict.
#[test]
fn combining_rows_cannot_assemble_a_conflict() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = "---\nname: w\n---\n\n# w\n\n***\n";
    let a = base.replace("***", "[[a|a]]: Latency.\n< 20 ms.\n\n***");
    let b = base.replace("***", "[[b|b]]: Details.\n=\n> See guide.\n\n***");
    let expected = a.replace("***", "[[b|b]]: Details.\n\\=\n> See guide.\n\n***");
    for sides in [[base, &a, &b], [base, &b, &a]] {
        assert_eq!(merge(&sandbox, "_index.md", sides, 0)?, expected);
    }
    let prose = "\r\nHeading\r\n=\r\n> See guide.\r\n";
    let theirs = format!("{base}{prose}");
    let merged = merge(&sandbox, "_index.md", [base, &a, &theirs], 0)?;
    assert_eq!(merged, format!("{}{prose}", a.replace("< 20", "\\< 20")));
    fs::write(sandbox.work().join("_index.md"), merged)?;
    fs::write(sandbox.work().join("a.md"), "Latency.\n")?;
    let update = sandbox.run(&["update"])?;
    assert!(update.status.success(), "{update}");
    Ok(())
}

/// Checks that two branches adding an index settle the stamps but leave
/// conflicting prose for the author. Lint flags even short markers and
/// keeps reporting the repair hint until it too is removed.
#[test]
fn an_add_add_conflict_survives_until_the_author_resolves_it() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let git = |args: &[&str]| sandbox.git(&root, args);
    git(&["init", "-qb", "base"])?;
    configure(&sandbox)?;
    let attributes = root.join(".gitattributes");
    let rules = fs::read_to_string(&attributes)?;
    fs::write(
        attributes,
        format!("{rules}_index.md conflict-marker-size=4\n"),
    )?;
    git(&["add", ".gitattributes", ".wiki/settings.json"])?;
    git(&["commit", "-qm", "configure wiki"])?;

    let index = root.join("_index.md");
    let header = |created, updated| {
        format!(
            "---\nname: w\ndesc: Guide.\ncreated: {created}\nupdated: {updated}\n---\n\n# w\n\n***\n\n"
        )
    };
    let ours = "Latency.\n\n< 20 ms\n";
    let theirs = "Their text.\n";
    for (branch, created, updated, body) in
        [("theirs", BASE, THEIRS, theirs), ("ours", OURS, OURS, ours)]
    {
        git(&["checkout", "-qb", branch, "base"])?;
        fs::write(&index, format!("{}{body}", header(created, updated)))?;
        git(&["add", "_index.md"])?;
        git(&["commit", "-qm", branch])?;
    }
    let run = merge_branches(&sandbox)?;
    assert_eq!(run.status.code(), Some(1), "{run}");
    assert_eq!(
        git(&["diff", "--name-only", "--diff-filter=U"])?,
        "_index.md"
    );
    let result = fs::read_to_string(&index)?;
    let heading = header(BASE, THEIRS);
    let conflict = format!("<<<< ours\n{ours}====\n{theirs}>>>> theirs\n");
    let hint = result
        .strip_prefix(&heading)
        .and_then(|body| body.strip_suffix(&conflict))
        .expect("settled stamps and both sides of the body");
    assert_eq!(hint.lines().count(), 1, "{result}");
    assert!(hint.starts_with("<!-- add/add index conflict"), "{result}");
    assert!(
        hint.ends_with("delete this line when resolving -->\n"),
        "{result}"
    );

    let issue = |expected: &str| -> TestResult {
        let run = sandbox.run(&["lint", "--json"])?;
        assert_eq!(run.status.code(), Some(1), "{run}");
        let report: Value = serde_json::from_str(&run.stdout)?;
        assert_eq!(report["summary"]["issues"], 1, "{report}");
        assert_eq!(report["issues"][0]["kind"], expected, "{report}");
        assert_eq!(report["issues"][0]["path"], "_index.md", "{report}");
        Ok(())
    };
    issue("conflict_markers")?;
    sandbox.assert_refused(
        sandbox.command(&["update"]),
        &["Merge conflict markers in: _index.md"],
    )?;

    fs::write(&index, format!("{heading}{hint}{ours}{theirs}"))?;
    git(&["add", "_index.md"])?;
    issue("merge_hint")?;
    fs::write(&index, format!("{heading}{ours}{theirs}"))?;
    git(&["commit", "-qam", "resolve both edits"])?;
    let check = sandbox.run(&["lint", "--json"])?;
    assert!(check.status.success(), "{check}");
    Ok(())
}

/// Checks that losing a delimiter surfaces both versions of the entire
/// region, with a single repair hint above the first marker.
#[test_case("# w\n\n***\n\nNotes.\n"; "delimiter lost")]
#[test_case("# w\n\nNotes.\n"; "delimiter added on one side")]
fn a_missing_delimiter_makes_a_whole_file_conflict(base: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let ours = "# w\n\n[[a|a]]: A.\n\n***\n\nOurs.\n";
    let theirs = "# w\n\n[[b|b]]: B.\n\n---\n\nTheirs.\n";
    let result = merge(&sandbox, "_index.md", [base, ours, theirs], 1)?;
    assert_eq!(result.matches("<!--").count(), 1, "{result}");
    let (before, after) = result
        .split_once("<<<<<<<<<<< ours\n")
        .expect("an opening marker");
    assert!(before.contains("the *** line"), "{result}");
    assert!(!before.contains("formatter damage"), "{result}");
    assert!(
        before.ends_with("delete this line when resolving -->\n"),
        "{result}"
    );
    assert_eq!(
        after,
        "[[a|a]]: A.\n\n***\n\nOurs.\n===========\n[[b|b]]: B.\n\n---\n\nTheirs.\n>>>>>>>>>>> theirs\n"
    );
    Ok(())
}

/// Checks that truncating an index cannot silently erase the prose on
/// a branch that only edited its header.
#[test_case(true; "ours truncated")]
#[test_case(false; "theirs truncated")]
fn an_empty_index_requires_resolution(ours_empty: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = "---\nname: w\ndesc: Base.\n---\n\n# w\n\n***\n\nKeep these notes.\n";
    let edited = base.replace("Base.", "Edited.");
    let (ours, theirs) = if ours_empty {
        ("", edited.as_str())
    } else {
        (edited.as_str(), "")
    };
    let result = merge(&sandbox, "_index.md", [base, ours, theirs], 1)?;
    assert!(result.contains("restore the *** line"), "{result}");
    assert!(
        result.ends_with(&format!(
            "<<<<<<<<<<< ours\n{ours}===========\n{theirs}>>>>>>>>>>> theirs\n"
        )),
        "{result}"
    );
    Ok(())
}

/// Checks that a formatter's thematic break cannot turn authored content
/// before a later prose delimiter into a generated row's description.
#[test_case("[[a|a]]: A.\n\n", "---", ""; "existing row")]
#[test_case("[[a|a]]: A.\n\n", "- - -", ""; "spaced rule")]
#[test_case("", "---", ""; "no rows")]
#[test_case("[[a|a]]: A.\n\n", "---", "[[a|Read A]]\n\n"; "link in the introduction")]
#[test_case("[[a|a]]: A.\n\n", "---", "[[sample|sample]]: Example.\n\n"; "example in the introduction")]
fn a_prose_break_cannot_replace_a_damaged_delimiter(
    rows: &str,
    rule: &str,
    link: &str,
) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let prose = format!("***\n\nIntroduction.\n\n{link}***\n\nNotes.\n");
    let base = format!("# w\n\n{rows}{prose}");
    let ours = format!("# w\n\n[[a|a]]: Our description.\n\n{prose}");
    let theirs = base.replace(
        "***\n\nIntroduction.",
        &format!("{rule}\n\nTheir introduction."),
    );
    let result = merge(&sandbox, "_index.md", [&base, &ours, &theirs], 1)?;
    assert!(result.contains("restore the *** line"), "{result}");
    assert!(result.contains("Their introduction."), "{result}");
    assert!(result.contains("Our description."), "{result}");
    Ok(())
}

/// Checks that a thematic break in an asset description cannot hide the
/// following row when both branches add an entry to the same index.
#[test]
fn an_asset_description_can_hold_a_thematic_break() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let base = "# w\n\n[[a|a]]: First.\n\n---\n\nSecond.\n\n[[b|b]]: B.\n\n***\n\nBody.\n";
    let ours = base.replace("***", "[[c|c]]: C.\n\n***");
    let theirs = base.replace("***", "[[d|d]]: D.\n\n***");
    let result = merge(&sandbox, "_index.md", [base, &ours, &theirs], 0)?;
    assert_eq!(result, ours.replace("***", "[[d|d]]: D.\n\n***"));
    Ok(())
}

/// Checks that a binary input causes a conflict before any stamp can
/// erase the NUL, even beyond git's initial binary probe.
#[test_case("notes.md", 0, false; "base stamp")]
#[test_case("notes.md", 1, false; "our earlier stamp")]
#[test_case("_index.md", 2, false; "their stamp")]
#[test_case("_index.md", 0, true; "past the first 8 KiB")]
fn a_binary_input_preserves_all_three_sides(path: &str, binary: usize, late: bool) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let mut sides =
        [BASE, OURS, THEIRS].map(|stamp| format!("---\nupdated: {stamp}\n---\n\n# w\n\n***\n"));
    if late {
        // A missed binary base would also restamp the other branch.
        sides.swap(1, 2);
        sides[binary].push_str(&"x".repeat(8192));
        sides[binary].push('\0');
    } else {
        sides[binary] = sides[binary].replace("Z\n", "Z\0\n");
    }
    let command = driver(&sandbox, path, sides.each_ref())?;
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(1), "{run}");
    let files = [".O", ".A", ".B"];
    assert_eq!(
        run.stderr,
        format!("error: Cannot merge binary files: {}\n", files[binary])
    );
    for (file, side) in files.into_iter().zip(sides) {
        assert_eq!(
            fs::read_to_string(sandbox.work().join(file))?,
            side,
            "{file}"
        );
    }
    Ok(())
}

/// Checks that git can still write a conflict in place when an atomic
/// replacement of a stamp is forbidden by the directory permissions.
#[test]
fn a_failed_restamp_leaves_both_stamps_for_git() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    let sides = [BASE, OURS, THEIRS].map(|stamp| format!("---\nupdated: {stamp}\n---\n"));
    let command = driver(&sandbox, "notes.md", sides)?;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o555))?;
    let run = sandbox.observe(command);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
    let run = run?;
    assert_eq!(run.status.code(), Some(1), "{run}");
    assert_eq!(
        fs::read_to_string(root.join(".A"))?,
        format!(
            "---\n<<<<<<<<<<< ours\nupdated: {OURS}\n===========\nupdated: {THEIRS}\n>>>>>>>>>>> theirs\n---\n"
        )
    );
    Ok(())
}

/// Checks that a missing input or executable aborts git's merge without
/// replacing the current copy.
#[test_case("page.md", ".B"; "missing input")]
#[test_case("page.md", "git"; "missing git")]
#[test_case("_index.md", "bash"; "missing bash")]
fn a_missing_merge_input_or_program_is_fatal(path: &str, missing: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let mut command = driver(&sandbox, path, ["base\n", "ours\n", "theirs\n"])?;
    if missing == ".B" {
        fs::remove_file(sandbox.work().join(missing))?;
    } else {
        command.env("PATH", sandbox.home());
    }
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(255), "{run}");
    assert!(run.stderr.contains(missing), "{run}");
    assert_eq!(fs::read(sandbox.work().join(".A"))?, b"ours\n");
    Ok(())
}

/// Checks that an unwritable destination stops the merge, preserving ours.
#[test_case("page.md"; "page")]
#[test_case("_index.md"; "index")]
fn a_write_failure_is_fatal(path: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let ours = "# w\n\n***\n\nOur notes.\n";
    let mut command = driver(
        &sandbox,
        path,
        ["# w\n\n***\n", ours, "# w\n\n***\n\nTheir notes.\n"],
    )?;
    let file = sandbox.work().join(".A");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444))?;
    command.env("PATH", "/bin:/usr/bin");
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(255), "{run}");
    assert!(run.stderr.contains(".A"), "{run}");
    assert_eq!(fs::read_to_string(file)?, ours);
    Ok(())
}

/// Checks that a failed ignore probe cannot authorize a restamp and
/// replacing the settings during the probe cannot change the date format.
#[test_case("exit 128", "%Y-%m-%d"; "unavailable ignore rules")]
#[test_case("mv replacement .wiki/settings.json", "%Y-%m-%dT%H:%M:%SZ"; "changed settings")]
fn page_eligibility_and_stamps_use_one_policy(action: &str, format: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::write(
        root.join(".wiki/settings.json"),
        format!(r#"{{"timestamp":{{"format":"{format}"}}}}"#),
    )?;
    fs::write(
        root.join("replacement"),
        r#"{"exclude":{"patterns":["notes.md"]},"timestamp":{"format":"%Y-%m-%d"}}"#,
    )?;
    let sides = ["2001-01-01", "2001-02-01", "2001-03-01"]
        .map(|stamp| format!("---\nupdated: {stamp}\n---\n"));
    let mut command = driver(&sandbox, "notes.md", sides)?;
    let script = format!(
        r#"case " $* " in *" check-ignore "*) {action} ;; esac
exec "$REAL_GIT" "$@""#
    );
    sandbox.substitute_git(&mut command, &script)?;
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(1), "{run}");
    assert_eq!(
        fs::read_to_string(root.join(".A"))?,
        "---\n<<<<<<<<<<< ours\nupdated: 2001-02-01\n===========\nupdated: 2001-03-01\n>>>>>>>>>>> theirs\n---\n"
    );
    Ok(())
}

/// Checks that a failed merge program cannot turn an empty result into
/// lost text, a conflict count or a clean merge.
#[test_case("page.md", "exit 128"; "git fatal error")]
#[test_case("_index.md", "exit 126"; "index program not executable")]
#[test_case("_index.md", "exit 127"; "index program missing")]
#[test_case("_index.md", "exit 128"; "index fatal error")]
#[test_case("page.md", "kill -TERM $$"; "terminated program")]
fn a_failure_without_output_is_fatal(path: &str, script: &str) -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let ours = "# w\n\n***\n\nOurs.\n";
    let mut command = driver(
        &sandbox,
        path,
        ["# w\n\n***\n", ours, "# w\n\n***\n\nTheirs.\n"],
    )?;
    sandbox.substitute_git(&mut command, script)?;
    let run = sandbox.observe(command)?;
    assert_eq!(run.status.code(), Some(255), "{run}");
    assert_eq!(fs::read_to_string(sandbox.work().join(".A"))?, ours);
    Ok(())
}

/// Checks that a closed output stream cannot hide a conflict from git.
#[test_case(true; "stdout")]
#[test_case(false; "stderr")]
fn a_closed_pipe_preserves_the_conflict_code(stdout: bool) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = driver(&sandbox, "file", ["base", "ours", "theirs"])?;
    sandbox.substitute_git(&mut command, "echo merged\necho conflict >&2\nexit 7")?;
    let open = command.output()?;
    assert_eq!(open.stdout, b"merged\n");
    assert_eq!(open.stderr, b"conflict\n");
    assert_eq!(open.status.code(), Some(7));
    let (reader, writer) = io::pipe()?;
    drop(reader);
    if stdout {
        command.stdout(writer);
    } else {
        command.stderr(writer);
    }
    assert_eq!(command.output()?.status.code(), Some(7));
    Ok(())
}

/// Checks that signalling only wiki reaps a blocked merge program even
/// after it has closed its output pipes.
#[test_case(""; "pipes open")]
#[test_case("exec >&- 2>&-"; "pipes closed")]
fn an_interrupted_merge_reaps_git(close: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = driver(&sandbox, "file", ["base", "ours", "theirs"])?;
    let script =
        format!("{close}\necho $$ > started.tmp && mv started.tmp started\nexec /bin/sleep 60");
    sandbox.substitute_git(&mut command, &script)?;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut running = Spawned::new(command)?;
    let ready = sandbox.work().join("started");
    let start = Instant::now();
    while !ready.exists() {
        anyhow::ensure!(start.elapsed() < signal::DEADLINE, "git did not start");
        thread::sleep(signal::POLL);
    }
    let pid = fs::read_to_string(ready)?;
    signal::send(running.child(), "INT")?;
    let output = running.finish()?;
    assert_eq!(output.status.signal(), Some(libc::SIGINT));
    assert!(output.stdout.is_empty());
    assert!(!signal::alive(pid.trim())?);
    assert_eq!(fs::read(sandbox.work().join(".A"))?, b"ours");
    Ok(())
}
