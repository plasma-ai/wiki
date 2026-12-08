//! Tests for `new` that v1's tests do not hold: the order of the checks of
//! its arguments, and the form of the notices of its sweep before the index
//! it made or its refusal. Every test of v1's also runs against the binary
//! through the parity harness.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;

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
    Error: Invalid value: --path must not be empty.
    [exit status: 2]
    ");
    assert_snapshot!(run(&[b"\xff", b"--desc", b"\xff", b"--content", b"\xff", b"--path", b"nowhere"])?, @"
    ------- stderr -------
    Error: Invalid value: NAME is not valid UTF-8.
    [exit status: 2]
    ");
    assert_snapshot!(run(&[b"fresh", b"--desc", b"\xff", b"--content", b"\xff", b"--path", b"nowhere"])?, @"
    ------- stderr -------
    Error: Invalid value: --desc is not valid UTF-8.
    [exit status: 2]
    ");
    assert_snapshot!(run(&[b"fresh", b"--desc", b"D.", b"--content", b"\xff", b"--path", b"nowhere"])?, @"
    ------- stderr -------
    Error: Invalid value: --content is not valid UTF-8.
    [exit status: 2]
    ");
    let inside = root.join("notes");
    assert_snapshot!(run(&[b"fresh", b"--desc", b"D.", b"--content", b"C.", b"--path", inside.as_os_str().as_bytes()])?, @"
    ------- stderr -------
    Error: Path is inside the wiki at: [ROOT]/work/w; pass --path [ROOT]/work/w and the root-relative name.
    [exit status: 2]
    ");
    assert!(!root.join("notes/fresh").exists());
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
    Created notes/raw/_index.md.
    ------- stderr -------
    Adopted 2 bare pages (frontmatter added)
    Added 4 new links
    Pruned 1 broken link
    Recreated .wiki/cache/ (derived counts cache)
    ");
    fs::write(root.join(".wiki/settings.json"), r#"{"bogus": 1}"#)?;
    assert_snapshot!(new("notes/raw")?, @"
    ------- stderr -------
    .wiki/settings.json: unknown key 'bogus' (ignored)
    Error: Index already exists: notes/raw/_index.md (edit it; the generator never overwrites).
    [exit status: 2]
    ");
    Ok(())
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
