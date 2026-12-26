//! Tests for git discovery, ignore rules and communication with a child.

use std::collections::HashSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

use rustix::io::Errno;
use rustix::process;
use rustix::process::Pid;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::child::RunChildError;
use wiki_core::git;
use wiki_core::git::Git;
use wiki_core::git::IgnoreProbe;

use crate::support;
use crate::support::TestResult;

/// Writes a candidate for git on a private search path.
fn candidate(root: &Path, folder: &str, contents: &str, mode: u32) -> TestResult {
    let bin = root.join(folder);
    fs::create_dir(&bin)?;
    let file = bin.join("git");
    fs::write(&file, contents)?;
    fs::set_permissions(file, fs::Permissions::from_mode(mode))?;
    Ok(())
}

/// Checks that a cancellation already requested prevents a mutating command from starting.
#[test]
fn a_stopped_run_never_starts_git() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let git = Git::new(support::vars(root, support::path()));
    let stop = AtomicBool::new(true);
    for context in [Context::new(&stop), support::running().with_abandon(&stop)] {
        let result = git.run(root, &["init", "-q"], None, context);
        assert!(matches!(result, Err(RunChildError::Interrupted(_))));
        assert!(!root.join(".git").try_exists()?);
    }
    Ok(())
}

/// Checks that Git is reaped and cancellation still works when a descendant
/// keeps the input pipe open.
#[test_case(false; "interrupted run")]
#[test_case(true; "abandoned request")]
fn an_inherited_input_pipe_stays_interruptible(abandon: bool) -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let gate = root.join("gate");
    support::fifo(&gate)?;
    let gate = fs::File::options().read(true).write(true).open(gate)?;
    // The subshell inherits fd 3 and reports its parent's pid only once
    // it has opened the gate. Closing the gate lets it exit.
    let script = r#"#!/bin/sh
exec 3<&0 >/dev/null 2>&1
(echo $$ > "$HOME/pid"; read -r line) < "$HOME/gate" &
"#;
    candidate(&root, "bin", script, 0o755)?;
    let git = Git::new(support::vars(&root, root.join("bin").into_os_string()));
    let ready = root.join("pid");
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let input = Some(vec![0; 2 << 20]);
        let context = if abandon {
            support::running().with_abandon(&flag)
        } else {
            Context::new(&flag)
        };
        let result = git.run(&root, &["check-ignore"], input, context);
        let _ = sender.send(result);
    });
    let start = Instant::now();
    loop {
        if let Ok(text) = fs::read_to_string(&ready)
            && let Ok(raw) = text.trim().parse()
            && let Some(pid) = Pid::from_raw(raw)
            && process::test_kill_process(pid) == Err(Errno::SRCH)
        {
            break;
        }
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(10),
            "git was not reaped"
        );
        thread::sleep(Duration::from_millis(10));
    }
    stop.store(true, Ordering::Release);
    let result = receiver.recv_timeout(Duration::from_secs(10))?;
    drop(gate);
    assert!(matches!(result, Err(RunChildError::Interrupted(_))));
    Ok(())
}

/// Checks that a child can fill both output pipes before it reads or
/// closes stdin, and that its own exit status survives a broken pipe.
#[test_case("/bin/cat", true; "echoes input")]
#[test_case("exec <&-", false; "closes stdin")]
fn both_streams_survive_a_full_input_pipe(action: &str, echo: bool) -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path().canonicalize()?;
    let input = b"\0in\xff".repeat(65_536);
    let mut stdout = b"\xfeout\0".repeat(65_536);
    let stderr = b"\0err\xfd".repeat(65_536);
    fs::write(root.join("out"), &stdout)?;
    fs::write(root.join("err"), &stderr)?;
    if echo {
        stdout.extend_from_slice(&input);
    }

    // An executable without an interpreter must never run through sh.
    candidate(&root, "first", "exit 0\n", 0o755)?;
    let script = format!(
        "#!/bin/sh\n/bin/cat \"$HOME/out\"\n/bin/cat \"$HOME/err\" >&2\n{action}\nexit 17\n"
    );
    candidate(&root, "next", &script, 0o755)?;
    let path = env::join_paths([root.join("first"), root.join("next")])?;
    let git = Git::new(support::vars(&root, path));
    let stop = Arc::new(AtomicBool::new(false));
    let interrupted = Arc::clone(&stop);
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result = git.run(&root, &["status"], Some(input), Context::new(&interrupted));
        let _ = sender.send(result);
    });
    let result = receiver.recv_timeout(Duration::from_secs(30));
    if result.is_err() {
        stop.store(true, Ordering::Release);
        // Give an interrupted run time to reap the child before the test exits.
        let _ = receiver.recv_timeout(Duration::from_secs(2));
    }
    let result = result??.expect("the second candidate should run");
    assert_eq!(result.status.code(), Some(17));
    assert_eq!(result.stdout.len(), stdout.len());
    assert_eq!(result.stderr.len(), stderr.len());
    assert!(result.stdout == stdout, "stdout changed");
    assert!(result.stderr == stderr, "stderr changed");
    Ok(())
}

/// Checks that lookup keeps the first execution error, or the last
/// missing path error, and only a missing file makes git unavailable.
#[test_case(&["file", "missing"], None; "missing git")]
#[test_case(&["broken"], None; "missing interpreter")]
#[test_case(&["missing", "file"], Some(libc::ENOTDIR); "file in place of directory")]
#[test_case(&["denied", "missing"], Some(libc::EACCES); "permission denied")]
#[test_case(&["plain", "denied"], Some(libc::ENOEXEC); "no interpreter line")]
#[test_case(&["loop", "plain"], Some(libc::ELOOP); "symlink loop")]
fn lookup_reports_the_relevant_failure(entries: &[&str], errno: Option<i32>) -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path();
    fs::File::create(root.join("file"))?;
    candidate(root, "broken", "#!/nowhere/sh\n", 0o755)?;
    candidate(root, "denied", "#!/bin/sh\n", 0o644)?;
    candidate(root, "plain", "exit 0\n", 0o755)?;
    fs::create_dir(root.join("loop"))?;
    unix::fs::symlink("git", root.join("loop/git"))?;
    let path = env::join_paths(entries.iter().map(|name| root.join(name)))?;

    let raw = OsStr::from_bytes(b"caf\xe9");
    let git = Git::new([("PATH".into(), path), ("LABEL".into(), raw.to_owned())]);
    let result = git.run(root, &[raw], None, support::running());
    match (result.as_ref(), errno) {
        (Ok(None), None) => {}
        (Err(RunChildError::Spawn { error, program }), Some(expected)) => {
            assert_eq!(error.raw_os_error(), Some(expected));
            assert_eq!(program, "git");
        }
        (result, _) => anyhow::bail!("{entries:?}: {result:?}"),
    }
    Ok(())
}

/// Checks that a NUL cannot truncate a program path, argument or variable.
#[test_case("/bin\0/bin", "--version", "value"; "path")]
#[test_case("/bin", "--version\0extra", "value"; "argument")]
#[test_case("/bin", "--version", "val\0ue"; "variable")]
fn a_nul_byte_prevents_execution(path: &str, arg: &str, value: &str) {
    let git = Git::new([("PATH".into(), path.into()), ("NAME".into(), value.into())]);
    let run = git.run(Path::new("."), &[arg], None, support::running());
    assert!(matches!(
        run,
        Err(RunChildError::Spawn { error, .. }) if error.kind() == io::ErrorKind::InvalidInput
    ));
}

/// Checks that a Git value keeps its whitespace and undecodable bytes.
/// A blank value and a missing key must remain distinguishable.
#[test]
fn a_read_preserves_the_bytes_inside_the_value() -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path();
    let git = Git::new(support::vars(root, support::path()));
    fs::write(
        root.join("rules"),
        b"[merge \"wiki\"]\ndriver = \xc2\x85x \xff\xe3\x80\x80\nname = \"   \"\n",
    )?;
    let read = |key| {
        git.read(
            root,
            &["config", "--file", "rules", "--get", key],
            support::running(),
        )
    };
    assert_eq!(
        read("merge.wiki.driver")?,
        Some(b"\xc2\x85x \xff\xe3\x80\x80".to_vec())
    );
    assert_eq!(read("merge.wiki.name")?, Some(b"   ".to_vec()));
    assert_eq!(read("merge.wiki.recursive")?, None);
    Ok(())
}

/// Checks that disabling optional locks keeps status from refreshing a
/// stale index, even when a caller tries to redirect the index.
#[test]
fn a_lock_free_read_leaves_the_index_untouched() -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path();
    let vars = support::vars(root, support::path());
    let git = Git::new(vars.clone());
    let context = support::running();
    let page = root.join("page.md");
    fs::write(&page, "# Page\n")?;
    assert!(git.read(root, &["init", "-q"], context)?.is_some());
    assert!(git.read(root, &["add", "page.md"], context)?.is_some());
    let stale = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options()
        .write(true)
        .open(page)?
        .set_modified(stale)?;
    let index = root.join(".git/index");
    let before = fs::read(&index)?;
    let locked = Git::new(vars.into_iter().chain([
        ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
        ("GIT_OPTIONAL_LOCKS".into(), "1".into()),
        ("GIT_INDEX_FILE".into(), root.join("other").into_os_string()),
    ]));
    let status = ["status", "--porcelain"];
    let output = locked.read(root, &status, context)?;
    assert_eq!(output.as_deref(), Some(b"A  page.md".as_slice()));
    assert_eq!(fs::read(&index)?, before);

    // The same read with default locking really does refresh the file.
    assert_eq!(git.read(root, &status, context)?, output);
    assert_ne!(fs::read(index)?, before);
    Ok(())
}

/// Checks that repository rules match literal names even when tracked,
/// while a personal ignore file cannot hide a page.
#[test]
fn ignore_matches_round_trip_raw_names() -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path();
    let git = Git::new(support::vars(root, support::path()));
    let context = support::running();
    assert!(git.read(root, &["init", "-q"], context)?.is_some());
    fs::write(root.join("caf\ne.md"), "tracked")?;
    assert!(git.read(root, &["add", "caf\ne.md"], context)?.is_some());
    support::files(
        root,
        &[
            (".gitignore", ":*.md\ncaf*.md\n"),
            ("git/ignore", "page.md\n"),
        ],
    )?;
    let ignored: [&[u8]; 3] = [b":(glob)*.md", b"caf\xe9.md", b"caf\ne.md"];
    let candidates = ignored.into_iter().chain([b"page.md".as_slice()]);
    let probe = git::check_ignore(&git, root, candidates, context)?;
    assert_eq!(
        probe,
        IgnoreProbe::Matched(HashSet::from(ignored.map(<[u8]>::to_vec)))
    );
    Ok(())
}

/// Checks that the fallback when Git is unavailable finds the same
/// enclosing repository as Git, including literal discovery ceilings.
#[test]
fn discovery_respects_the_ceiling() -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let top = temp.path().canonicalize()?;
    let context = support::running();
    let git = Git::new(support::vars(&top, support::path()));
    assert!(git.read(&top, &["init", "-q", "repo"], context)?.is_some());
    fs::create_dir_all(top.join("repo/a/b"))?;
    unix::fs::symlink("repo/a", top.join("alias"))?;

    for (root, ceiling) in [
        ("repo", "{top}/repo"),
        ("repo/a/b", "{top}/repo/a:{top}"),
        ("repo/a/b", "repo/a"),
        ("repo/a/b", "{top}/alias"),
        ("repo/a/b", ":{top}/alias"),
        ("repo/a/b", "{top}/missing/../repo/a"),
        ("repo/a/b", ":{top}/repo/a/"),
        ("repo/a/b", ":{top}/repo/./a/"),
        ("repo/a/b", ":{top}/repo//a"),
        ("repo/a/b", "/{top}/repo/a"),
        ("repo/a/b", ":/{top}/repo/a"),
    ] {
        let root = top.join(root);
        let ceiling = ceiling.replace("{top}", &top.to_string_lossy());
        let runner = |path| {
            let mut vars = support::vars(&top, path);
            vars.push(("GIT_CEILING_DIRECTORIES".into(), ceiling.clone().into()));
            Git::new(vars)
        };
        let expected = match runner(support::path()).read(
            &root,
            &["rev-parse", "--show-toplevel"],
            context,
        )? {
            Some(_) => IgnoreProbe::Unavailable,
            None => IgnoreProbe::NoRepository,
        };
        let unavailable = runner(top.join("empty").into_os_string());
        let probe = git::check_ignore(&unavailable, &root, ["page.md"], context)?;
        assert_eq!(probe, expected, "{ceiling}");
    }
    Ok(())
}
