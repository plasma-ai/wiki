//! Tests for the `read` command that v1's tests do not hold: a long page
//! whose reader stops reading, a notice of the walk, and the refusals that
//! differ from v1 (D6, and D4 on Linux).
//!
//! v1's own tests of `read` run against the binary through the parity
//! harness.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::thread;
use std::time::Duration;

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;

/// The text of the long page: one line of dots, several megabytes, far
/// more than a pipe holds.
const LONG_SIZE: usize = 4_000_000;

/// How long a signal is given to arrive.
const PATIENCE: Duration = Duration::from_millis(300);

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

/// Checks that SIGINT in the middle of a long page prints `Interrupted.` and
/// exits 130, as v1 does, once the write the signal met has ended, and that
/// what reached stdout is the start of the page.
#[test]
fn sigint_in_a_long_page_exits_130() -> TestResult {
    let sandbox = Sandbox::new()?;
    let page = long_page();
    let root = wiki(&sandbox, &[("long.md", &page)])?;
    let mut command = sandbox.command(&["read", "long", "--path", &root.display().to_string()]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    // Nothing reads the rest yet, so the page fills the pipe and the run
    // waits on its write.
    let mut head = [0; 3];
    stdout.read_exact(&mut head)?;
    thread::sleep(PATIENCE);
    signal::send(&child, "INT")?;
    thread::sleep(PATIENCE);
    let mut rest = Vec::new();
    stdout.read_to_end(&mut rest)?;
    let output = child.wait_with_output()?;
    let shown = [&head[..], &rest].concat();
    assert_eq!(output.status.code(), Some(130));
    assert_eq!(String::from_utf8(output.stderr)?, "Interrupted.\n");
    assert!(
        page.as_bytes().starts_with(&shown),
        "not the start of the page"
    );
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
    Gitignore fence unavailable: `git check-ignore` failed inside the enclosing repository (is git installed?); indexing proceeds unfenced, so paths the repository ignores are adopted
    Error: Wiki entry not found: 'missing'
    [exit status: 2]
    ");
    Ok(())
}

/// Checks that a wiki with a hook is refused with exit 2 and a message that
/// names the hook, and left as it was (D6), and that the same wiki with no
/// hook is read.
#[test]
fn a_wiki_with_a_hook_is_refused_and_left_untouched() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[("page.md", "text\n")])?;
    let path = root.display().to_string();
    assert_snapshot!(sandbox.run(&["read", "page", "--path", &path])?, @"text");

    fs::write(root.join(".wiki/wiki.py"), "__all__ = ['Wiki']\n")?;
    let before = read_tree(&root)?;
    assert_snapshot!(sandbox.run(&["read", "page", "--path", &path])?, @r#"
    ------- stderr -------
    Error: the wiki has a hook, "[ROOT]/work/w/.wiki/wiki.py", and this version of wiki runs no hook
    [exit status: 2]
    "#);
    assert_eq!(read_tree(&root)?, before);
    Ok(())
}

/// Checks that the walk of a miss refuses a wiki that manages a name that
/// is not UTF-8, with exit 2 and a message that names it, and leaves the
/// tree as it was (D4).
#[cfg(target_os = "linux")]
#[test]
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
    Error: caf\udce9.md: name is not valid UTF-8 at byte 3; rename it in UTF-8, or have git ignore it
    [exit status: 2]
    ");
    assert_eq!(read_tree(&root)?, before);
    Ok(())
}

/// Checks that a name that resolves, through a link, to a file whose name
/// is not UTF-8 is refused with exit 2 and a message that names the file
/// (D4), where v1 reads the file.
#[cfg(target_os = "linux")]
#[test]
fn a_name_a_link_leads_to_a_name_that_is_not_utf8_is_refused() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::symlink;

    let sandbox = Sandbox::new()?;
    let root = wiki(&sandbox, &[])?;
    let target = root.join(OsStr::from_bytes(b"caf\xe9.txt"));
    fs::write(&target, "text\n")?;
    symlink(&target, root.join("alias.md"))?;
    let path = root.display().to_string();
    assert_snapshot!(sandbox.run(&["read", "alias", "--path", &path])?, @r"
    ------- stderr -------
    Error: caf\udce9.txt: name is not valid UTF-8 at byte 3; rename it in UTF-8, or have git ignore it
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
