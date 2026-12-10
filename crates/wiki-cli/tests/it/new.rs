//! Tests for `new` that v1's tests do not hold: the order of the checks of
//! its arguments; the form of the notices of its sweep before the index it
//! made or its refusal, and the line that closes them; a run that SIGINT or
//! SIGTERM stops once the index is written; and a name that is not UTF-8
//! outside the parent, refused before the write. Every test of v1's also
//! runs against the binary in the v1 comparison.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::thread;
use std::time::Instant;

use insta::assert_snapshot;
use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::git;
use crate::support::signal;
use crate::support::spawned::Spawned;

/// The count of folders of the wiki whose sweep a signal stops.
const FOLDERS: usize = 2;

/// The count of bare pages in each of its folders.
const PAGES: usize = 3;

/// The text of each of its pages.
const BARE: &str = "Text.\n";

/// Checks that the arguments are checked in v1's order before the wiki is
/// found: an empty `--path`, then the name, `--desc` and `--content`, each
/// refused in v1's words where it is not UTF-8; and that a `--path` inside
/// the wiki is then refused, since the name is read from the root.
#[test]
fn the_arguments_are_checked_in_v1s_order() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let run = |args: &[&[u8]]| {
        let mut command = sandbox.command(&["new"]);
        command.args(args.iter().map(|arg| OsStr::from_bytes(arg)));
        sandbox.observe(command)
    };
    assert_snapshot!(run(&[b"\xff", b"--desc", b"\xff", b"--content", b"\xff", b"--path", b""])?, @"
    ------- stderr -------
    error: Invalid value: --path must not be empty.
    [exit status: 2]
    ");
    assert_snapshot!(run(&[b"\xff", b"--desc", b"\xff", b"--content", b"\xff", b"--path", b"nowhere"])?, @"
    ------- stderr -------
    error: Invalid value: NAME is not valid UTF-8.
    [exit status: 2]
    ");
    assert_snapshot!(run(&[b"fresh", b"--desc", b"\xff", b"--content", b"\xff", b"--path", b"nowhere"])?, @"
    ------- stderr -------
    error: Invalid value: --desc is not valid UTF-8.
    [exit status: 2]
    ");
    assert_snapshot!(run(&[b"fresh", b"--desc", b"D.", b"--content", b"\xff", b"--path", b"nowhere"])?, @"
    ------- stderr -------
    error: Invalid value: --content is not valid UTF-8.
    [exit status: 2]
    ");
    let inside = root.join("notes");
    assert_snapshot!(run(&[b"fresh", b"--desc", b"D.", b"--content", b"C.", b"--path", inside.as_os_str().as_bytes()])?, @"
    ------- stderr -------
    error: Path is inside the wiki at: [ROOT]/work/w; pass --path [ROOT]/work/w and the root-relative name.
    [exit status: 2]
    ");
    assert!(!root.join("notes/fresh").exists());
    Ok(())
}

/// Checks that `--desc` and `--content` each take text that opens with a
/// dash from the next argument, as a description or content may.
#[test]
fn the_text_options_take_a_value_that_opens_with_a_dash() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    let output = sandbox.run(&[
        "new",
        "fresh",
        "--desc",
        "-d",
        "--content",
        "--c",
        "--path",
        &path,
    ])?;
    assert!(output.status.success(), "{output}");
    let index = String::from_utf8(fs::read(root.join("fresh/_index.md"))?)?;
    assert!(index.contains("\ndesc: -d\n"), "{index}");
    assert!(index.ends_with("\n***\n\n--c\n"), "{index}");
    Ok(())
}

/// Checks that a run prints its sweep's notices condensed as a write's on
/// stderr, then the index it made on stdout; and that a refusal prints the
/// notices said before it, the settings warnings, then the error.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the settings file of the wiki it builds"
)]
fn the_sweeps_notices_print_before_the_index_or_the_refusal() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    let new = |name: &str| {
        sandbox.run(&[
            "new",
            name,
            "--desc",
            "The raw files.",
            "--content",
            "Its content.",
            "--path",
            &path,
        ])
    };
    assert_snapshot!(new("notes/raw")?, @"
    ------- stderr -------
    Adopted 2 bare pages (frontmatter added)
    Added 4 new links
    Pruned 1 broken link
    Recreated .wiki/cache/ (derived counts cache)
    Created notes/raw/_index.md.
    ");
    fs::write(root.join(".wiki/settings.json"), r#"{"bogus": 1}"#)?;
    assert_snapshot!(new("notes/raw")?, @"
    ------- stderr -------
    warning: .wiki/settings.json: unknown key 'bogus' (ignored)
    error: Index already exists: notes/raw/_index.md (edit it; the generator never overwrites).
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that a kind of notice that changes no file, counted, closes the
/// notices with the line that names the check that lists each, as v1's
/// `new` words it: `new` takes no `--full`. `--quiet` drops that hint and
/// the `Created` line, and keeps the notices.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the pages of the wiki it builds"
)]
fn a_counted_note_closes_with_the_check_that_lists_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    for page in ["a|b.md", "c|d.md"] {
        fs::write(root.join("notes").join(page), "Text.\n")?;
    }
    let path = root.display().to_string();
    let args = [
        "new",
        "notes/fresh",
        "--desc",
        "A fresh folder.",
        "--content",
        "Its content.",
        "--path",
        &path,
    ];
    assert_snapshot!(sandbox.run(&args)?, @"
    ------- stderr -------
    Adopted 4 bare pages (frontmatter added)
    Created 1 new index (fill in its desc)
    Added 5 new links
    warning: Skipped 2 invalid names
    Pruned 1 broken link
    Recreated .wiki/cache/ (derived counts cache)
    hint: Run `wiki update --check --full` to list each line.
    Created notes/fresh/_index.md.
    ");
    let args = [
        "--quiet",
        "new",
        "notes/other",
        "--desc",
        "Another folder.",
        "--content",
        "Its content.",
        "--path",
        &path,
    ];
    assert_snapshot!(sandbox.run(&args)?, @"
    ------- stderr -------
    warning: Skipped 2 invalid names
    Added 1 new link
    ");
    Ok(())
}

/// Checks that a signal once the index is written stops the sweep, the
/// index left whole and no temporary file left, and ends the run by the
/// signal with no `Created` line: either signal prints the notices the run
/// holds. Nothing reaches stdout. The signal is sent while the sweep's
/// `git status` runs, which starts only once the index is written.
#[test_case("INT", signal::SIGINT ; "sigint")]
#[test_case("TERM", signal::SIGTERM ; "sigterm")]
fn a_signal_in_the_sweep_leaves_the_index_written(name: &str, killed: i32) -> TestResult {
    let real = git::real_git()?;
    let sandbox = Sandbox::new()?;
    let root = many_pages(&sandbox)?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the test writes the settings of the tree it builds"
    )]
    fs::write(root.join(".wiki/settings.json"), "{\"bogus\": 1}\n")?;
    sandbox.git(&root, &["init", "-q"])?;
    let bin = sandbox.work().join("bin");
    let started = sandbox.work().join("started");
    git::stand_in(&bin, &real, &started, "status")?;
    let index = root.join("fresh/_index.md");
    let mut command = sandbox.command(&[
        "new",
        "fresh",
        "--desc",
        "A fresh folder.",
        "--content",
        "Its content.",
        "--path",
        &root.display().to_string(),
    ]);
    let mut search = bin.into_os_string();
    search.push(":/usr/bin:/bin");
    command
        .env("PATH", search)
        .env("WIKI_FREEZE_TIME", "2026-03-04T05:06:07Z")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let begun = Instant::now();
    let mut run = Spawned::new(command)?;
    while !started.exists() {
        anyhow::ensure!(
            begun.elapsed() < signal::DEADLINE,
            "git status should start"
        );
        thread::sleep(signal::POLL);
    }
    signal::send(run.child(), name)?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(killed));
    assert_eq!(String::from_utf8(output.stdout)?, "");
    let stderr = String::from_utf8(output.stderr)?;
    assert!(!stderr.contains("Created "), "{stderr}");
    assert!(
        stderr.ends_with("warning: .wiki/settings.json: unknown key 'bogus' (ignored)\n"),
        "{stderr}"
    );
    assert!(fs::read(&index)?.ends_with(b"***\n\nIts content.\n"));
    let temporary: Vec<_> = fs::read_dir(root.join("fresh"))?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"."))
        .collect();
    assert!(temporary.is_empty(), "{temporary:?}");
    Ok(())
}

/// Checks that a folder below another refuses a name that is not UTF-8
/// outside its parent, with exit 2 and a message that names it, before the
/// index is written, though the walk of the parent does not reach the name
/// (D4).
#[cfg(target_os = "linux")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds and reads those the run leaves"
)]
fn a_name_that_is_not_utf8_outside_the_parent_is_refused_before_the_write() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    fs::create_dir(root.join("other"))?;
    fs::write(root.join(OsStr::from_bytes(b"other/\xff.md")), "Text.\n")?;
    let parent = fs::read_to_string(root.join("notes/_index.md"))?;
    let path = root.display().to_string();
    let args = [
        "new",
        "notes/fresh",
        "--desc",
        "A fresh folder.",
        "--content",
        "Its content.",
        "--path",
        &path,
    ];
    assert_snapshot!(sandbox.run(&args)?, @r"
    ------- stderr -------
    error: other/\udcff.md: name is not valid UTF-8 at byte 6; rename it in UTF-8, or have git ignore it
    [exit status: 2]
    ");
    assert!(!root.join("notes/fresh").exists());
    assert_eq!(fs::read_to_string(root.join("notes/_index.md"))?, parent);
    Ok(())
}

/// Checks that a folder name on the path that is blank, or that opens or
/// ends with white space, is refused before the naming policy, from the
/// root down, so the first name that breaks either is the one named, and
/// nothing is written; white space inside a name is the policy's to judge.
#[test_case(" ", Some("Invalid folder name ' ': a blank name") ; "blank")]
#[test_case("notes/  ", Some("Invalid folder name '  ': a blank name") ; "blank below a folder")]
#[test_case("\t", Some("Invalid folder name '\\t': a blank name") ; "blank and non-printable")]
#[test_case("notes/backup ", Some("Invalid folder name 'backup ': opens or ends with white space") ; "trailing")]
#[test_case(" notes/backup", Some("Invalid folder name ' notes': opens or ends with white space") ; "leading in a parent")]
#[test_case("notes /backup", Some("Invalid folder name 'notes ': opens or ends with white space") ; "trailing in a parent")]
#[test_case("notes /bad#name", Some("Invalid folder name 'notes ': opens or ends with white space") ; "white space before a later denied character")]
#[test_case("bad#name/backup ", Some("Invalid folder name 'bad#name': contains a denied character") ; "denied character before a later white space")]
#[test_case("notes/a b", None ; "inner space taken")]
fn a_folder_name_with_white_space_at_an_end_is_refused(
    name: &str,
    refused: Option<&str>,
) -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox)?;
    let path = root.display().to_string();
    let args = [
        "new",
        name,
        "--desc",
        "D.",
        "--content",
        "C.",
        "--path",
        &path,
    ];
    let before = tree(&root)?;
    let output = sandbox.command(&args).output()?;
    let Some(refused) = refused else {
        assert_eq!(output.status.code(), Some(0));
        return Ok(());
    };
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr)?,
        format!("error: {refused}\n")
    );
    assert_eq!(String::from_utf8(output.stdout)?, "");
    assert_eq!(tree(&root)?, before);
    Ok(())
}

/// Returns each path below `root`, sorted.
fn tree(root: &Path) -> TestResult<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// Makes a declared wiki at `w` in the sandbox's working folder, whose
/// folder `notes` holds a row to a page that is gone and none to its bare
/// page, and whose folder `notes/raw` holds a bare page and a file and no
/// index, and returns its root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn wiki(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::create_dir_all(root.join("notes/raw"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n[[notes/_index|notes/]]: The notes.\n\n***\n",
    )?;
    fs::write(
        root.join("notes/_index.md"),
        "---\nname: notes\ndesc: The notes.\n---\n\n# notes\n\n[[_index|..]]\n\n[[notes/gone|gone]]: Gone.\n\n***\n",
    )?;
    fs::write(root.join("notes/alpha.md"), "# Alpha\n\nText.\n")?;
    fs::write(root.join("notes/raw/main.py"), "print(0)\n")?;
    fs::write(root.join("notes/raw/bare.md"), "Bare.\n")?;
    Ok(root)
}

/// Makes a declared wiki at `w` in the sandbox's working folder, whose
/// [`FOLDERS`] folders each hold [`PAGES`] bare pages and no index, and
/// returns its root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn many_pages(sandbox: &Sandbox) -> TestResult<PathBuf> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n***\n",
    )?;
    for folder in 0..FOLDERS {
        let folder = root.join(format!("f{folder:02}"));
        fs::create_dir(&folder)?;
        for page in 0..PAGES {
            fs::write(folder.join(format!("p{page:03}.md")), BARE)?;
        }
    }
    Ok(root)
}
