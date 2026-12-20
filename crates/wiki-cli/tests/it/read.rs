//! Tests for the `read` command.
//!
//! The first are v1's tests of the slice options, named as v1 names them:
//! each slice form and unit, the short options, and the order of the checks.
//! The rest are tests v1's do not hold: a slice with neither bound, a `~`
//! under an empty `HOME`, a page under a locale that is not UTF-8, a long
//! page whose reader stops reading or is
//! interrupted, a notice of the walk, a page larger than memory holds, which
//! fails each command that reads it, refusals for hooks and invalid file
//! names, and a link to a file whose name is not UTF-8 (Linux).
//! Every test of v1's also runs against the binary in the v1 comparison.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;

/// The text of the long page: one line of dots, several megabytes, far
/// more than a pipe holds.
const LONG_SIZE: usize = 4_000_000;

/// How long a signal is given to arrive.
const PATIENCE: Duration = Duration::from_millis(300);

/// The text of the page the slice tests read, as `update` leaves it: the
/// frontmatter, then a body of a heading and two lines of prose.
const DESIGN: &str = "---\nname: design\ndesc: A design document about widgets.\n---\n\n\
    # design\n\nThe widget subsystem handles rendering.\nWidgets matter.\n";

/// Checks each form of a slice in each unit: a negative bound counts from
/// the end, a bound past the end is taken at the end, a stop before the
/// start takes nothing, and the frontmatter is kept above the slice. A
/// file that is not Markdown has no frontmatter, so its slice is the body
/// alone.
#[test]
fn read_slice_forms() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(
        &sandbox,
        &[
            ("design.md", DESIGN),
            ("snippet.txt", "widget appears in plain code here\n"),
        ],
    )?;
    let path = root.display().to_string();
    let read = |name: &str, args: &[&str]| {
        let mut argv = vec!["read", name, "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(read("design", &["--words", "0:2"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---

    # design
    ");
    assert_snapshot!(read("design", &["--words", "2:"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---

    The widget subsystem handles rendering.
    Widgets matter.
    ");
    assert_snapshot!(read("design", &["--words", ":3"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---

    # design

    The
    ");
    assert_snapshot!(read("design", &["--words", "-2:"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---

    Widgets matter.
    ");
    assert_snapshot!(read("design", &["--lines", "1:3"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---


    The widget subsystem handles rendering.
    ");
    assert_snapshot!(read("design", &["--lines", "-1:"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---

    Widgets matter.
    ");
    assert_snapshot!(read("design", &["--chars", "-4:"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---

    ter.
    ");
    assert_snapshot!(read("design", &["--chars", "007:0010"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---

    n
    ");
    assert_snapshot!(read("design", &["--lines", "5:2"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---
    ");
    assert_snapshot!(read("design", &["--chars", "100:"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---
    ");
    assert_snapshot!(read("design", &["--words", "-1:-2"])?, @"
    ---
    name: design
    desc: A design document about widgets.
    ---
    ");
    assert_snapshot!(read("snippet.txt", &["--words", "1:3"])?, @"appears in");
    Ok(())
}

/// Checks that each short slice option reads as its long form, with its
/// value in the next argument, attached, or after an `=`, and that a value
/// that opens with a dash is a slice, in the next argument too.
#[test]
fn read_slice_short_aliases() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("design.md", DESIGN)])?;
    let path = root.display().to_string();
    for (short, long) in [("-l", "--lines"), ("-w", "--words"), ("-c", "--chars")] {
        for slice in ["0:2", "-2:"] {
            let spelled = sandbox.run(&[
                "read",
                "design",
                &format!("{long}={slice}"),
                "--path",
                &path,
            ])?;
            assert!(spelled.status.success(), "{spelled}");
            let attached = format!("{short}{slice}");
            let equals = format!("{short}={slice}");
            for form in [
                &[short, slice][..],
                &[long, slice],
                &[&attached],
                &[&equals],
            ] {
                let mut argv = vec!["read", "design", "--path", &path];
                argv.extend(form);
                let alias = sandbox.run(&argv)?;
                assert_eq!(alias.to_string(), spelled.to_string(), "{form:?}");
            }
        }
    }
    Ok(())
}

/// Checks that a malformed slice is reported as one whatever `--path`
/// names, and that a well-formed one leaves the missing wiki as the error.
#[test]
fn read_checks_its_slice_before_the_wiki() -> TestResult {
    let sandbox = Sandbox::new()?;
    let missing = sandbox.work().join("nonexistent").display().to_string();
    assert_snapshot!(sandbox.run(&["read", "a/p", "--path", &missing, "--lines", "zz"])?, @"
    ------- stderr -------
    error: Invalid value: Invalid slice format: 'zz' (expected n:m, n:, or :m).
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["read", "a/p", "--path", &missing, "--lines", "0:1"])?, @"
    ------- stderr -------
    error: No wiki at: [ROOT]/work/nonexistent (missing .wiki/settings.json and _index.md).
    [exit status: 2]
    ");
    Ok(())
}

/// Checks the slices v1 refuses, each with v1's message: a value with no
/// `:`, a bound past 64 bits, in value or in digits, or outside v1's form, an empty value, and two
/// slice options together.
#[test]
fn read_errors() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("design.md", DESIGN)])?;
    let path = root.display().to_string();
    let read = |args: &[&str]| {
        let mut argv = vec!["read", "design", "--path", &path];
        argv.extend(args);
        sandbox.run(&argv)
    };
    assert_snapshot!(read(&["-l", "1"])?, @"
    ------- stderr -------
    error: Invalid value: Invalid slice format: '1' (expected n:m, n:, or :m).
    [exit status: 2]
    ");
    assert_snapshot!(read(&["-w", "+1:9223372036854775808"])?, @"
    ------- stderr -------
    error: Invalid value: Invalid slice format: '+1:9223372036854775808' (expected n:m, n:, or :m).
    [exit status: 2]
    ");
    assert_snapshot!(read(&["-l", "0:12345678901234567890"])?, @"
    ------- stderr -------
    error: Invalid value: Invalid slice format: '0:12345678901234567890' (expected n:m, n:, or :m).
    [exit status: 2]
    ");
    assert_snapshot!(read(&["-c", "1_0:"])?, @"
    ------- stderr -------
    error: Invalid value: Invalid slice format: '1_0:' (expected n:m, n:, or :m).
    [exit status: 2]
    ");
    assert_snapshot!(read(&["-l", ""])?, @"
    ------- stderr -------
    error: Invalid value: Invalid slice format: '' (expected n:m, n:, or :m).
    [exit status: 2]
    ");
    assert_snapshot!(read(&["-l", "0:1", "-w", "0:1"])?, @"
    ------- stderr -------
    error: Invalid value: --lines and --words are mutually exclusive.
    [exit status: 2]
    ");
    assert_snapshot!(read(&["-l", "", "-c", "0:1"])?, @"
    ------- stderr -------
    error: Invalid value: --lines and --chars are mutually exclusive.
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that a slice with neither bound, in any unit and as the last of a
/// repeated option, prints the file as it is, as no slice does: v1 slices
/// only where a bound is given.
#[test]
fn a_slice_with_neither_bound_prints_the_file_as_it_is() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("design.md", DESIGN)])?;
    let path = root.display().to_string();
    let whole = sandbox.run(&["read", "design", "--path", &path])?;
    assert_eq!(whole.to_string(), DESIGN);
    for args in [
        &["-l", ":"][..],
        &["-w", ":"],
        &["-c", ":"],
        &["-l", "1:", "-l", ":"],
    ] {
        let mut argv = vec!["read", "design", "--path", &path];
        argv.extend(args);
        assert_eq!(sandbox.run(&argv)?.to_string(), DESIGN, "{args:?}");
    }
    Ok(())
}

/// Checks that an empty `HOME` expands a leading `~` to `/`, as Python's
/// `expanduser` reads a `HOME` that is set, rather than to the user's entry
/// in the user database.
#[test]
fn an_empty_home_expands_a_tilde_to_the_root_folder() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut command = sandbox.command(&["read", "page", "--path", "~"]);
    command.env("HOME", "");
    assert_snapshot!(sandbox.observe(command)?, @"
    ------- stderr -------
    error: No wiki at: / (missing .wiki/settings.json and _index.md).
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that a page is printed as its UTF-8 bytes whatever encoding the
/// locale names, where v1 encodes it in the locale's.
#[test]
fn a_page_prints_as_utf8_under_any_locale() -> TestResult {
    let sandbox = Sandbox::new()?;
    let page = "---\nname: price\ndesc: A price.\n---\n\n# price\n\n10 \u{20ac}\n";
    let root = wiki(&sandbox, &[("price.md", page)])?;
    let mut command = sandbox.command(&["read", "price", "--path", &root.display().to_string()]);
    command
        .env("LC_ALL", "en_US.ISO8859-1")
        .env("PYTHONIOENCODING", "latin-1");
    let output = sandbox.observe(command)?;
    assert_eq!(output.to_string(), page);
    Ok(())
}

/// Checks that a reader that closes stdout in the middle of a long page ends
/// the run with exit 0 and nothing on stderr.
#[test]
fn a_reader_that_closes_stdout_in_a_long_page_ends_the_run_silently() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("long.md", &long_page())])?;
    let mut command = sandbox.command(&["read", "long", "--path", &root.display().to_string()]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    let mut head = [0; 3];
    stdout.read_exact(&mut head)?;
    assert_eq!(&head, b"---");
    drop(stdout);
    let output = child.wait_with_output()?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stderr)?, "");
    Ok(())
}

/// Checks that a signal ends a run whose write of a long page waits on a
/// reader that never reads, as it ends v1's: SIGINT and SIGTERM each end the
/// run by the signal, with nothing on stderr, and what reached stdout is the
/// start of the page, cut short.
#[test]
fn a_signal_ends_a_long_page_that_nothing_reads() -> TestResult {
    let sandbox = Sandbox::new()?;
    let page = long_page();
    let root = wiki(&sandbox, &[("long.md", &page)])?;
    for (name, killed) in [("INT", signal::SIGINT), ("TERM", signal::SIGTERM)] {
        let mut command = sandbox.command(&["read", "long", "--path", &root.display().to_string()]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
        // Nothing reads the rest until the run has ended, so the page fills
        // the pipe and the run waits on its write.
        let mut head = [0; 3];
        stdout.read_exact(&mut head)?;
        thread::sleep(PATIENCE);
        signal::send(&child, name)?;
        let deadline = Instant::now() + signal::DEADLINE;
        while child.try_wait()?.is_none() {
            anyhow::ensure!(Instant::now() < deadline, "{name}: the run did not end");
            thread::sleep(signal::POLL);
        }
        let mut rest = Vec::new();
        stdout.read_to_end(&mut rest)?;
        let output = child.wait_with_output()?;
        let shown = [&head[..], &rest].concat();
        assert_eq!(output.status.signal(), Some(killed), "{name}");
        assert_eq!(String::from_utf8(output.stderr)?, "", "{name}");
        assert!(
            page.as_bytes().starts_with(&shown),
            "{name}: not the start of the page"
        );
        assert!(shown.len() < page.len(), "{name}: the whole page");
    }
    Ok(())
}

/// Checks that a notice of the walk of a miss prints on stderr before the
/// error, bare, as v1's logging prints a warning where no handler is set:
/// here the fence that a repository with no git on the `PATH` cannot draw.
#[test]
fn a_warning_of_the_walk_prints_bare_before_the_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    sandbox.git(&sandbox.work(), &["init", "-q"])?;
    let root = wiki(&sandbox, &[("page.md", "text\n")])?;
    let mut command = sandbox.command(&["read", "missing", "--path", &root.display().to_string()]);
    command.env("PATH", "/nonexistent");
    assert_snapshot!(sandbox.observe(command)?, @"
    ------- stderr -------
    warning: Gitignore fence unavailable: `git check-ignore` failed inside the enclosing repository (is git installed?); indexing proceeds unfenced, so paths the repository ignores are adopted
    error: Wiki entry not found: 'missing'
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that a wiki with a hook is refused with exit 2 and a message that
/// names the hook, and left as it was, and that the same wiki with no
/// hook is read.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_wiki_with_a_hook_is_refused_and_left_untouched() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("page.md", "text\n")])?;
    let path = root.display().to_string();
    assert_snapshot!(sandbox.run(&["read", "page", "--path", &path])?, @"text");

    fs::write(root.join(".wiki/wiki.py"), "__all__ = ['Wiki']\n")?;
    let before = read_tree(&root)?;
    assert_snapshot!(sandbox.run(&["read", "page", "--path", &path])?, @r#"
    ------- stderr -------
    error: the wiki has a hook, "[ROOT]/work/w/.wiki/wiki.py", and this version of wiki runs no hook
    [exit status: 2]
    "#);
    assert_eq!(read_tree(&root)?, before);
    Ok(())
}

/// Checks that a page larger than memory holds, a sparse one, fails each
/// command that reads it with exit 2, as v1 fails it, and never ends the
/// process on the failed allocation.
#[test]
fn a_page_larger_than_memory_fails_each_read_of_it() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[])?;
    let file = fs::File::create(root.join("huge.md"))?;
    // 4 PiB is past every address space; a file system that holds no file
    // that large, such as ext4, holds 8 TiB, past what a test machine's
    // memory and swap hold. A kernel that grants every reservation
    // (`vm.overcommit_memory` 1) would then read 8 TiB until it runs out.
    if file.set_len(1 << 52).is_err() {
        let overcommit = fs::read("/proc/sys/vm/overcommit_memory");
        if overcommit.is_ok_and(|mode| mode == b"1\n") {
            return Ok(());
        }
        file.set_len(1 << 43)?;
    }
    let path = root.display().to_string();
    for args in [
        &["read", "huge"][..],
        &["match", "x"],
        &["map"],
        &["search", "x"],
    ] {
        let output = sandbox.run(&[args, &["--path", &path]].concat())?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert!(
            output
                .stderr
                .ends_with("out of memory: '[ROOT]/work/w/huge.md'\n"),
            "{args:?}: {output}"
        );
    }
    Ok(())
}

/// Checks that the walk of a miss refuses a wiki that manages a name that
/// is not UTF-8, with exit 2 and a message that names it, and leaves the
/// tree as it was.
#[cfg(target_os = "linux")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_managed_name_that_is_not_utf8_refuses_the_walk_of_a_miss() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("page.md", "text\n")])?;
    fs::write(root.join(OsStr::from_bytes(b"caf\xe9.md")), "text\n")?;
    let before = read_tree(&root)?;
    let path = root.display().to_string();
    assert_snapshot!(sandbox.run(&["read", "missing", "--path", &path])?, @r"
    ------- stderr -------
    error: 'caf\udce9.md': name is not valid UTF-8 at byte 3; rename it in UTF-8, or have git ignore it
    [exit status: 2]
    ");
    assert_eq!(read_tree(&root)?, before);
    Ok(())
}

/// Checks that naming a folder and naming its index follow the same rule:
/// a link to a page inside the wiki is readable, one leading out is not.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes a file beside the wiki before any read"
)]
fn read_checks_the_target_of_a_folders_index() -> TestResult {
    use std::os::unix;

    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("design.md", DESIGN)])?;
    let path = root.display().to_string();
    fs::create_dir(root.join("notes"))?;
    fs::write(sandbox.work().join("outside.md"), "Outside.\n")?;
    let index = root.join("notes/_index.md");
    unix::fs::symlink("../../outside.md", &index)?;
    for name in ["notes", "notes/_index.md"] {
        let output = sandbox.run(&["read", name, "--path", &path])?;
        assert_eq!(output.status.code(), Some(2), "{output}");
        assert!(output.stdout.is_empty(), "{output}");
        assert!(
            output.stderr.contains("Path is outside wiki root"),
            "{output}"
        );
    }

    fs::remove_file(&index)?;
    unix::fs::symlink("../design.md", &index)?;
    assert_eq!(
        sandbox
            .run(&["read", "notes", "--path", &path])?
            .to_string(),
        DESIGN
    );
    Ok(())
}

/// Checks that a name that leads, through a link, to a file whose name is
/// not UTF-8 reads that file as v1 does, in the root or in a dot folder,
/// and that a file there whose bytes are not UTF-8 is named as v1 names it,
/// with the surrogate escape of each byte of its name that does not decode.
#[cfg(target_os = "linux")]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn a_name_a_link_leads_to_a_name_that_is_not_utf8_reads_its_file() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix;
    use std::os::unix::ffi::OsStrExt as _;

    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[])?;
    let path = root.display().to_string();
    fs::create_dir(root.join(".attic"))?;
    for (folder, link) in [("", "alias"), (".attic/", "hidden")] {
        let target = root.join(OsStr::from_bytes(
            &[folder.as_bytes(), b"caf\xe9.txt"].concat(),
        ));
        fs::write(&target, "text\n")?;
        unix::fs::symlink(&target, root.join(format!("{link}.md")))?;
        assert_eq!(
            sandbox.run(&["read", link, "--path", &path])?.to_string(),
            "text\n"
        );
    }
    fs::write(
        root.join(OsStr::from_bytes(b".attic/caf\xe9.txt")),
        b"text\xe9\n",
    )?;
    assert_snapshot!(sandbox.run(&["read", "hidden", "--path", &path])?, @r"
    ------- stderr -------
    error: '.attic/caf\udce9.txt': not valid UTF-8 at byte 4; re-save the file as UTF-8
    [exit status: 2]
    ");
    Ok(())
}

/// Returns the text of a page too long for a pipe to hold.
fn long_page() -> String {
    format!(
        "---\nname: long\ndesc: Long.\n---\n\n# long\n\n{}\n",
        ".".repeat(LONG_SIZE)
    )
}

/// Makes a declared wiki at `w` in the sandbox's working folder, with an
/// index and the pages `pages`, each a name and its text, and returns its
/// root.
#[expect(
    clippy::disallowed_methods,
    reason = "the test writes the files of the tree it builds, which nothing reads yet"
)]
fn wiki(sandbox: &Sandbox, pages: &[(&str, &str)]) -> TestResult<PathBuf> {
    let root = sandbox.work().join("w");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\nname: w\ndesc: A wiki.\n---\n\n# w\n\n***\n",
    )?;
    for (name, text) in pages {
        fs::write(root.join(name), text)?;
    }
    Ok(root)
}

/// Reads the tree under `root` as relative paths, each with its bytes when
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
