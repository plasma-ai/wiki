//! Tests for turning pages and raw folders into indexed sections.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::symlink;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Command;

use serde_json::Value;
use serde_json::json;
use test_case::test_case;

use crate::support::CLOCK_WARNING;
use crate::support::NOW;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;
use crate::support::tree::tree;

/// The stamps of the starting wiki.
const STAMPS: &str = "created: 2025-01-01T00:00:00Z\nupdated: 2025-01-02T00:00:00Z";

/// The warning from the unrecognized setting.
const EXTRA: &str = "warning: .wiki/settings.json: unknown key 'extra' (ignored)\n";

/// Checks that a moved page keeps its authored content and only its prose links need repair.
#[test]
fn a_page_becomes_a_section() -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    let home = root.join("_index.md");
    let overview = format!(
        "---\nname: wiki\ndesc: A wiki.\n{STAMPS}\n---\n\n# wiki\n\n\
         [[topics/_index|topics/]]: Topics.\n\n***\n\nSee [[topics/tools|the tools]].\n"
    );
    fs::write(&home, &overview)?;
    let parent = root.join("topics/_index.md");
    fs::write(
        &parent,
        format!(
            "---\nname: topics\ndesc: Topics.\n{STAMPS}\n---\n\n# topics\n\n[[_index|..]]\n\n\
             [[topics/tools|tools]]: How to build.\n\n***\n\nOur projects.\n"
        ),
    )?;
    let fields = "title: Build tools\ndesc: How to build.\nowner: Ada # primary contact";
    let body = "# Build tools\n\nRun `make`.  \nThen run `make check`.";
    let original = root.join("topics/tools.md");
    fs::write(
        &original,
        format!("---\nname: topics/tools\n{fields}\n{STAMPS}\n---\n\n{body}"),
    )?;

    let folder = root.join("topics/tools");
    fs::create_dir(&folder)?;
    let moved = folder.join("build.md");
    fs::rename(&original, &moved)?;
    let mut command = request(
        &sandbox,
        "topics/tools",
        "Tools for work.\nBuild and test.",
        "Pick a tool.\n\nSee [[topics/tools/build]].",
    );
    command.env("WIKI_FREEZE_TIME", NOW);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        output.stderr,
        format!(
            "{CLOCK_WARNING}Added 2 new links\nPruned 1 broken link\n\
             Recreated .wiki/cache/ (derived counts cache)\nCreated topics/tools/_index.md.\n"
        )
    );

    let changed = format!("created: 2025-01-01T00:00:00Z\nupdated: {NOW}");
    assert!(!original.exists());
    assert_eq!(
        fs::read_to_string(moved)?,
        format!("---\nname: topics/tools/build\n{fields}\n{changed}\n---\n\n{body}")
    );
    assert_eq!(
        fs::read_to_string(folder.join("_index.md"))?,
        format!(
            "---\nname: topics/tools\ndesc: |\n  Tools for work.\n  Build and test.\ntags: []\nsources: []\n\
             created: {NOW}\nupdated: {NOW}\n---\n\n# topics/tools\n\n[[topics/_index|..]]\n\n\
             [[topics/tools/build|build]]: How to build.\n\n***\n\nPick a tool.\n\nSee [[topics/tools/build]].\n"
        )
    );
    assert_eq!(
        fs::read_to_string(parent)?,
        format!(
            "---\nname: topics\ndesc: Topics.\n{changed}\n---\n\n# topics\n\n[[_index|..]]\n\n\
             [[topics/tools/_index|tools/]]: Tools for work.\nBuild and test.\n\n***\n\nOur projects.\n"
        )
    );
    assert_eq!(fs::read_to_string(&home)?, overview);

    let lint = |code| -> TestResult<Value> {
        let output = sandbox.run(&["lint", "--json", "--path", "wiki"])?;
        assert_eq!(output.status.code(), Some(code), "{output}");
        assert_eq!(output.stderr, "");
        Ok(serde_json::from_str(&output.stdout)?)
    };
    assert_eq!(
        lint(1)?,
        json!({
            "issues": [{
                "severity": "issue",
                "kind": "directory_link",
                "path": "_index.md",
                "target": "topics/tools",
                "canonical": "topics/tools/_index",
                "text": "_index.md: Link [[topics/tools|the tools]] targets a folder, not a page (use [[topics/tools/_index|the tools]])"
            }],
            "notes": [],
            "summary": {"issues": 1, "notes": 0}
        })
    );
    fs::write(
        home,
        overview.replace("topics/tools|", "topics/tools/_index|"),
    )?;
    assert_eq!(
        lint(0)?,
        json!({"issues": [], "notes": [], "summary": {"issues": 0, "notes": 0}})
    );
    Ok(())
}

/// Checks that creation wires raw files and adopts siblings only inside the parent.
#[test]
fn creation_sweeps_the_parent_once() -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    let folder = root.join("topics/raw data");
    fs::create_dir(&folder)?;
    fs::write(folder.join("input.csv"), "a,b\n1,2")?;
    fs::write(root.join("topics/notes.md"), "# Field notes\n\nData.\n")?;
    fs::write(root.join("draft.md"), "Wait.")?;
    let home = fs::read(root.join("_index.md"))?;
    fs::write(root.join(".wiki/settings.json"), r#"{"extra":true}"#)?;
    let output = sandbox.observe(request(&sandbox, "topics/raw data", "-d", "--c"))?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        output.stderr,
        format!(
            "{EXTRA}Adopted 1 bare page (frontmatter added)\nAdded 3 new links\n\
             Recreated .wiki/cache/ (derived counts cache)\nCreated topics/raw data/_index.md.\n"
        )
    );
    let index = fs::read_to_string(folder.join("_index.md"))?;
    assert!(index.contains("\ndesc: -d\n"), "{index}");
    assert!(
        index.ends_with("[[topics/raw data/input.csv|input.csv]]: ...\n\n***\n\n--c\n"),
        "{index}"
    );
    assert_eq!(fs::read_to_string(folder.join("input.csv"))?, "a,b\n1,2");
    let parent = fs::read_to_string(root.join("topics/_index.md"))?;
    assert!(
        parent.ends_with(
            "[[topics/notes|notes]]: ...\n\n[[topics/raw data/_index|raw data/]]: -d\n\n***\n"
        ),
        "{parent}"
    );
    let notes = fs::read_to_string(root.join("topics/notes.md"))?;
    assert!(
        notes.starts_with("---\nname: topics/notes\ntitle: Field notes\n"),
        "{notes}"
    );
    assert_eq!(fs::read(root.join("_index.md"))?, home);
    assert_eq!(fs::read_to_string(root.join("draft.md"))?, "Wait.");

    let before = tree(&root)?;
    let repeat = sandbox.observe(request(
        &sandbox,
        "topics/raw data",
        "Changed.",
        "<<<<<<< HEAD",
    ))?;
    assert_eq!(repeat.status.code(), Some(2), "{repeat}");
    assert_eq!(repeat.stdout, "");
    assert_eq!(
        repeat.stderr,
        format!(
            "{EXTRA}error: Index already exists: topics/raw data/_index.md (edit it; the generator never overwrites).\n"
        )
    );
    assert_eq!(tree(&root)?, before);
    Ok(())
}

/// Checks that quiet creation retains warnings and omits both the hint and completion.
#[test_case(&[], "hint: Run `wiki update --check --full` to list each line.\nCreated topics/tools/_index.md.\n" ; "normal output")]
#[test_case(&["--quiet"], "" ; "quiet output")]
fn repeated_skips_point_to_the_preview_unless_quiet(args: &[&str], ending: &str) -> TestResult {
    let sandbox = wiki()?;
    for name in ["a|b.txt", "c|d.txt"] {
        fs::write(sandbox.work().join("wiki/topics").join(name), "Data.")?;
    }
    let mut command = section(&sandbox, "topics/tools");
    command.args(args);
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(
        output.stderr,
        format!(
            "warning: Skipped 2 invalid names\nAdded 1 new link\n\
             Recreated .wiki/cache/ (derived counts cache)\n{ending}"
        )
    );
    Ok(())
}

/// Checks that bad arguments take precedence over finding the wiki.
#[test_case("", b"\xff", b"\xff", b"\xff", "--path must not be empty" ; "empty path")]
#[test_case("missing", b"\xff", b"\xff", b"\xff", "NAME is not valid UTF-8" ; "name")]
#[test_case("missing", b"tools", b"\xff", b"\xff", "--desc is not valid UTF-8" ; "description")]
#[test_case("missing", b"tools", b"Tools.", b"\xff", "--content is not valid UTF-8" ; "content")]
fn invalid_arguments_are_reported_in_order(
    path: &str,
    name: &[u8],
    desc: &[u8],
    content: &[u8],
    cause: &str,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["new", "--path", path]);
    command
        .arg(OsStr::from_bytes(name))
        .arg("--desc")
        .arg(OsStr::from_bytes(desc))
        .arg("--content")
        .arg(OsStr::from_bytes(content));
    let output = sandbox.observe(command)?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert_eq!(output.stdout, "");
    assert_eq!(output.stderr, format!("error: Invalid value: {cause}.\n"));
    Ok(())
}

/// Checks that both authored fields are required before resolving the target.
#[test_case(" \t", "...", "A desc is required" ; "blank description before content")]
#[test_case(" ... ", "Overview.", "A desc is required" ; "placeholder description")]
#[test_case("Tools.", "\n ", "Content is required" ; "blank content")]
#[test_case("Tools.", " ...\n", "Content is required" ; "placeholder content")]
fn an_unfinished_request_cannot_create_a_stub(
    desc: &str,
    content: &str,
    cause: &str,
) -> TestResult {
    let sandbox = wiki()?;
    let command = request(&sandbox, "../outside", desc, content);
    sandbox.assert_refused(command, &[&format!("error: {cause}")])
}

/// Checks that a marker cannot enter either the new index or the propagated parent row.
#[test_case("Tools.", "Overview.\n<<<<<<< HEAD" ; "section content")]
#[test_case("Tools.\n<<<<<<< HEAD", "Overview." ; "description continuation")]
#[test_case("Tools.", "Intro\r<<<<<<< HEAD\rTail" ; "carriage return in content")]
#[test_case("Tools.\r\n>>>>>>>\r\nTail", "Overview." ; "CRLF in description")]
fn authored_conflicts_are_refused_before_the_sweep(desc: &str, content: &str) -> TestResult {
    let sandbox = wiki()?;
    let command = request(&sandbox, "topics/tools", desc, content);
    sandbox.assert_refused(
        command,
        &["error: Merge conflict markers in the authored input"],
    )
}

/// Checks that target errors precede conflicts in a sibling and both leave the tree untouched.
#[test_case(".", "The root index belongs to `wiki init`" ; "root")]
#[test_case("../outside", "Path is outside wiki root: '../outside'" ; "outside")]
#[test_case("missing/tools", "Parent folder does not exist: 'missing'" ; "absent parent")]
#[test_case("topics/raw/tools", "Parent folder is not indexed: 'topics/raw'" ; "raw parent")]
#[test_case("topics/pending.md", "A file already stands at: 'topics/pending.md'" ; "file at target")]
#[test_case("topics", "Index already exists: topics/_index.md" ; "existing index")]
#[test_case("topics/\t", "Invalid folder name '\\t': a blank name" ; "blank before nonprintable")]
#[test_case("topics/tool ", "Invalid folder name 'tool ': opens or ends with white space" ; "trailing space")]
#[test_case(" topics/bad#", "Invalid folder name ' topics': opens or ends with white space" ; "leading space in parent")]
#[test_case("bad#/tool ", "Invalid folder name 'bad#': contains a denied character" ; "invalid parent before padding")]
#[test_case("topics/fresh", "Merge conflict markers in: topics/z.md" ; "late conflict")]
fn an_invalid_target_or_sweep_never_changes_the_tree(name: &str, cause: &str) -> TestResult {
    let sandbox = wiki()?;
    let topics = sandbox.work().join("wiki/topics");
    fs::create_dir(topics.join("raw"))?;
    fs::write(topics.join("pending.md"), "Pending.")?;
    fs::write(topics.join("z.md"), "<<<<<<< HEAD\n")?;
    refused(&sandbox, name, cause)
}

/// Checks that a parent path cannot be used as an alternate root.
#[test]
fn an_interior_path_requires_a_root_relative_name() -> TestResult {
    let sandbox = wiki()?;
    let command = sandbox.command(&[
        "new",
        "tools",
        "--path",
        "wiki/topics",
        "--desc",
        "D.",
        "--content",
        "C.",
    ]);
    sandbox.assert_refused(
        command,
        &["error: Path is inside the wiki at: [ROOT]/work/wiki; pass --path [ROOT]/work/wiki"],
    )
}

/// Checks that an enclosing wiki, the layout and a nested root are found before planning conflicts.
#[test]
fn nested_wikis_stop_the_sweep_before_conflict_checks() -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    fs::create_dir_all(root.join("topics/inner/.wiki"))?;
    fs::write(root.join("topics/inner/.wiki/settings.json"), "{}")?;
    fs::write(root.join("topics/z.md"), "<<<<<<< HEAD\n")?;
    refused(
        &sandbox,
        "topics/inner/bad#",
        "Path is inside the wiki at: [ROOT]/work/wiki/topics/inner",
    )?;
    refused(
        &sandbox,
        "topics/tools",
        "Path encloses the wiki at: [ROOT]/work/wiki/topics/inner",
    )?;
    fs::create_dir(root.join("_config"))?;
    fs::write(root.join("_config/settings.json"), "{}")?;
    refused(&sandbox, "topics/tools", "Legacy wiki layout")
}

/// Checks that a symlink is identified even if the same path is also excluded.
#[test]
fn a_link_or_an_excluded_ancestor_blocks_creation() -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"exclude":{"patterns":["topics/hidden"]}}"#,
    )?;
    let hidden = root.join("topics/hidden");
    symlink("../../outside", &hidden)?;
    refused(
        &sandbox,
        "topics/hidden/sub",
        "Path crosses a symlink at: 'topics/hidden'",
    )?;
    fs::remove_file(&hidden)?;
    fs::create_dir(&hidden)?;
    refused(
        &sandbox,
        "topics/hidden/sub",
        "Folder is excluded from indexing (exclude.patterns 'topics/hidden')",
    )
}

/// Checks that the parent's spelling on disk governs exclusion, publication and the report.
#[test]
fn a_case_folding_volume_uses_the_parent_spelling_on_disk() -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    if !root.join("TOPICS").try_exists()? {
        eprintln!("skipped: the temporary volume does not fold case");
        return Ok(());
    }
    let marker = root.join(".wiki/settings.json");
    fs::write(&marker, r#"{"exclude":{"patterns":["topics"]}}"#)?;
    refused(
        &sandbox,
        "TOPICS/fresh",
        "Folder is excluded from indexing (exclude.patterns 'topics')",
    )?;
    fs::write(marker, "{}\n")?;
    let output = sandbox.observe(section(&sandbox, "TOPICS/fresh"))?;
    assert!(output.status.success(), "{output}");
    assert!(
        output.stderr.ends_with("Created topics/fresh/_index.md.\n"),
        "{output}"
    );
    let index = fs::read_to_string(root.join("topics/fresh/_index.md"))?;
    assert!(index.starts_with("---\nname: topics/fresh\n"), "{index}");
    Ok(())
}

/// Checks that normalization cannot hide a missing or linked directory.
#[test]
fn two_dots_cannot_hide_a_missing_folder_or_link() -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    let jump = root.join("topics/jump");
    let name = "topics/jump/../fresh";
    refused(
        &sandbox,
        name,
        "Parent folder does not exist: 'topics/jump/..'",
    )?;

    let outside = sandbox.work().join("outside/deep");
    fs::create_dir(&outside)?;
    symlink(outside, &jump)?;
    refused(&sandbox, name, "Path crosses a symlink at: 'topics/jump'")?;

    fs::remove_file(&jump)?;
    fs::create_dir(&jump)?;
    let output = sandbox.observe(section(&sandbox, name))?;
    assert!(output.status.success(), "{output}");
    assert!(root.join("topics/fresh/_index.md").is_file());
    assert!(jump.join("_index.md").is_file());
    Ok(())
}

/// Checks that a broken index is never treated as an available name.
#[test_case("_index.md", "lost", "topics/tools" ; "root")]
#[test_case("topics/_index.md", "lost", "topics/raw/tools" ; "above the parent")]
#[test_case("topics/raw/_index.md", "lost", "topics/raw" ; "target")]
#[test_case("topics/raw/_index.md", "_index.md", "topics/raw" ; "cycle")]
fn a_broken_index_blocks_creation(path: &str, target: &str, name: &str) -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    fs::create_dir(root.join("topics/raw"))?;
    fs::write(root.join("topics/raw/_index.md"), "Raw.")?;
    fs::remove_file(root.join(path))?;
    symlink(target, root.join(path))?;
    refused(
        &sandbox,
        name,
        &format!("Cannot read {path} (a broken link)"),
    )
}

/// Checks that Git judges a missing folder by its prospective index.
#[test]
fn git_can_admit_a_future_directory_but_ignore_its_index() -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    sandbox.git(&root, &["init", "-q"])?;
    let rules = root.join(".gitignore");
    let allowed = "*\n!*/\n!*.md\n";
    for ignored in ["topics/tools/", "topics/tools/_index.md"] {
        fs::write(&rules, format!("{allowed}{ignored}\n"))?;
        refused(
            &sandbox,
            "topics/tools",
            "Folder is gitignored, or its _index.md is",
        )?;
    }
    fs::write(&rules, allowed)?;
    let output = sandbox.observe(section(&sandbox, "topics/tools"))?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "");
    assert!(root.join("topics/tools/_index.md").is_file());
    let parent = fs::read_to_string(root.join("topics/_index.md"))?;
    assert!(
        parent.contains("[[topics/tools/_index|tools/]]: Tools."),
        "{parent}"
    );
    Ok(())
}

/// Checks that the count refresh cannot encounter an undecodable name after creation.
#[cfg(target_os = "linux")]
#[test]
fn an_invalid_name_outside_the_scope_is_refused_first() -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    fs::create_dir(root.join("other"))?;
    fs::write(root.join(OsStr::from_bytes(b"other/\xff.md")), "Text.")?;
    refused(
        &sandbox,
        "topics/tools",
        r"'other/\udcff.md': name is not valid UTF-8 at byte 6",
    )
}

/// Checks that a FIFO on any read path stops creation without hanging or leaving a draft.
#[test_case("wiki/_index.md", "_index.md" ; "the root index")]
#[test_case("wiki/topics/_index.md", "topics/_index.md" ; "an index above the parent")]
#[test_case("wiki/other/deep/_index.md", "other/deep/_index.md" ; "word counts outside the scope")]
#[test_case(".gitattributes", "../.gitattributes" ; "repository root attributes")]
#[test_case("wiki/.gitattributes", ".gitattributes" ; "wiki attributes")]
#[test_case("wiki/topics/raw/.gitattributes", "topics/raw/.gitattributes" ; "parent attributes")]
#[test_case("wiki/topics/raw/.cache/kept/.gitattributes", "topics/raw/.cache/kept/.gitattributes" ; "a hidden ancestor of a tracked file")]
#[test_case(".git/info/attributes", "../.git/info/attributes" ; "repository attributes")]
#[test_case("wiki/topics/.gitignore", "topics/.gitignore" ; "ancestor ignore rules")]
#[test_case(".git/info/exclude", "../.git/info/exclude" ; "repository exclusions")]
#[test_case("global/attributes", "global/attributes" ; "global attributes")]
#[test_case("global/ignore", "global/ignore" ; "global exclusions")]
fn preflight_rejects_blocking_inputs(path: &str, shown: &str) -> TestResult {
    let sandbox = wiki()?;
    let top = sandbox.work();
    let parent = top.join("wiki/topics/raw");
    fs::create_dir_all(parent.join(".cache/kept/sub"))?;
    fs::write(parent.join(".cache/kept/sub/tracked.md"), "Tracked.")?;
    fs::write(
        parent.join("_index.md"),
        "---\nname: topics/raw\n---\n\n# topics/raw\n\n***\n",
    )?;
    fs::write(parent.join("pending.md"), "Pending.")?;
    fs::create_dir_all(top.join("wiki/other/deep"))?;
    fs::create_dir(top.join("global"))?;
    sandbox.git(&top, &["init", "-q"])?;
    sandbox.git(&top, &["add", "-A"])?;
    sandbox.git(&top, &["commit", "-q", "-m", "Seed wiki"])?;
    if path.starts_with("global/") {
        let key = if path.ends_with("ignore") {
            "core.excludesFile"
        } else {
            "core.attributesFile"
        };
        sandbox.git(&top, &["config", key, path])?;
    }
    let fifo = top.join(path);
    if fifo.exists() {
        fs::remove_file(&fifo)?;
    }
    let made = Command::new("mkfifo").arg(&fifo).status()?;
    anyhow::ensure!(made.success(), "mkfifo failed for {path}");
    sandbox.assert_refused(
        section(&sandbox, "topics/raw/tools"),
        &[&format!("{shown} (not a regular file)")],
    )
}

/// Checks that cancellation before and after publication leaves only complete files.
#[test_case("check-ignore", "INT", libc::SIGINT ; "interrupted preflight")]
#[test_case("status", "INT", libc::SIGINT ; "interrupted sweep")]
#[test_case("status", "TERM", libc::SIGTERM ; "terminated sweep")]
fn a_signal_leaves_only_the_published_index(stage: &str, name: &str, signal: i32) -> TestResult {
    let sandbox = wiki()?;
    let root = sandbox.work().join("wiki");
    fs::write(root.join(".wiki/settings.json"), r#"{"extra":true}"#)?;
    fs::write(root.join("topics/pending.md"), "Pending.")?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let before = tree(&root)?;
    let mut command = section(&sandbox, "topics/tools");
    command.env("WIKI_FREEZE_TIME", NOW);
    let (mut run, _) = sandbox.pause_at_git(command, stage)?;
    signal::send(run.child(), name)?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(signal));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr)?,
        format!("{CLOCK_WARNING}{EXTRA}")
    );
    let mut after = tree(&root)?;
    if stage == "status" {
        let index = root.join("topics/tools/_index.md");
        assert_eq!(
            fs::read_to_string(index)?,
            format!(
                "---\nname: topics/tools\ndesc: Tools.\ntags: []\nsources: []\ncreated: {NOW}\nupdated: {NOW}\n\
                 ---\n\n# topics/tools\n\n***\n\nStart here.\n"
            )
        );
        assert_eq!(after.len(), before.len() + 2);
        after.retain(|(path, _)| !path.starts_with("topics/tools"));
    }
    assert_eq!(after, before);
    Ok(())
}

/// Makes an indexed parent beside a protected folder outside the wiki.
fn wiki() -> TestResult<Sandbox> {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("wiki");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::create_dir(root.join("topics"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        format!(
            "---\nname: wiki\ndesc: A wiki.\n{STAMPS}\n---\n\n# wiki\n\n[[topics/_index|topics/]]: Topics.\n\n***\n"
        ),
    )?;
    fs::write(
        root.join("topics/_index.md"),
        format!(
            "---\nname: topics\ndesc: Topics.\n{STAMPS}\n---\n\n# topics\n\n[[_index|..]]\n\n***\n"
        ),
    )?;
    fs::create_dir(sandbox.work().join("outside"))?;
    fs::write(sandbox.work().join("outside/keep.md"), "Outside.")?;
    Ok(sandbox)
}

/// Builds an ordinary section request rooted at the wiki.
fn section(sandbox: &Sandbox, name: &str) -> Command {
    request(sandbox, name, "Tools.", "Start here.")
}

/// Supplies both authored arguments as separate values, including leading dashes.
fn request(sandbox: &Sandbox, name: &str, desc: &str, content: &str) -> Command {
    sandbox.command(&[
        "new",
        name,
        "--path",
        "wiki",
        "--desc",
        desc,
        "--content",
        content,
    ])
}

/// Checks that the command reports the cause without touching any files.
fn refused(sandbox: &Sandbox, name: &str, cause: &str) -> TestResult {
    sandbox.assert_refused(section(sandbox, name), &[&format!("error: {cause}")])
}
