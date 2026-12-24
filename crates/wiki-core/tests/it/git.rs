//! Tests for git discovery, ignore rules and communication with a child.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::os::unix;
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
use wiki_core::child;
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
    candidate(root, "bin", "#!/bin/sh\n: > \"$HOME/started\"\n", 0o755)?;
    let git = Git::new(support::vars(root, root.join("bin").into_os_string()));
    let stop = AtomicBool::new(true);
    for context in [Context::new(&stop), support::running().with_abandon(&stop)] {
        let result = git.run(root, &["config", "key", "value"], None, context);
        assert!(matches!(result, Err(RunChildError::Interrupted(_))));
        assert!(!root.join("started").try_exists()?);
    }
    Ok(())
}

/// Checks that a descendant holding stdin open cannot block cancellation or
/// leave the reaped parent's pid visible to a second signal.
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
    let pid = loop {
        if let Ok(text) = fs::read_to_string(&ready)
            && let Ok(raw) = text.trim().parse()
            && let Some(pid) = Pid::from_raw(raw)
            && process::test_kill_process(pid) == Err(Errno::SRCH)
        {
            break raw;
        }
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(10),
            "git was not reaped"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert!(!child::live().any(|registered| registered == pid));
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

    let git = support::git_on(&path);
    let result = git.run(root, &["status"], None, support::running());
    match (result, errno) {
        (Ok(None), None) => {}
        (Err(RunChildError::Spawn { program, error }), Some(expected)) => {
            assert_eq!(program, "git");
            assert_eq!(error.raw_os_error(), Some(expected));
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

/// Checks that only successful reads return a value, stripping Unicode
/// whitespace at the edges while preserving undecodable bytes.
#[test_case(r"%s \377", 0, Some(b"x \xff"); "success")]
#[test_case("   ", 0, Some(b""); "blank success")]
#[test_case("%s", 1, None; "command failure")]
fn a_read_preserves_the_bytes_inside_the_value(
    value: &str,
    code: i32,
    expected: Option<&[u8]>,
) -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path();
    let script = format!(
        "#!/bin/sh\nprintf '\\302\\205{value}\\343\\200\\200\\n' \"$VALUE\"\nexit {code}\n"
    );
    candidate(root, "bin", &script, 0o755)?;
    let git = Git::new([
        ("PATH".into(), root.join("bin").into_os_string()),
        ("VALUE".into(), "x".into()),
        ("VALUE".into(), "second".into()),
    ]);
    let read = git.read(
        root,
        &["config", "--get", "merge.wiki.driver"],
        support::running(),
    )?;
    assert_eq!(read.as_deref(), expected);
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

/// Checks that raw paths reach git literally, including pathspec syntax,
/// line breaks and bytes that are not UTF-8.
#[test]
fn ignore_matches_round_trip_raw_names() -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path();
    let git = Git::new(support::vars(root, support::path()));
    assert!(
        git.read(root, &["init", "-q"], support::running())?
            .is_some()
    );
    fs::write(root.join(".gitignore"), ":*.md\ncaf*.md\n")?;
    let ignored: [&[u8]; 3] = [b":(glob)*.md", b"caf\xe9.md", b"caf\ne.md"];
    let candidates = ignored.into_iter().chain([b"page.md".as_slice()]);
    let probe = git::check_ignore(&git, root, candidates, support::running())?;
    assert_eq!(
        probe,
        IgnoreProbe::Matched(HashSet::from(ignored.map(<[u8]>::to_vec)))
    );
    Ok(())
}

/// Checks that a direct probe of a missing folder respects directory rules
/// and ignores no children when the repository excludes the whole wiki.
#[test_case("scratch/\n", "scratch", true; "a directory rule")]
#[test_case("draft/_index.md\n", "draft", true; "the future index")]
#[test_case("*\n", "scratch", false; "the whole wiki")]
fn a_missing_folder_is_judged_by_its_index(rules: &str, folder: &str, fenced: bool) -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let root = temp.path();
    let git = Git::new(support::vars(root, support::path()));
    assert!(
        git.read(root, &["init", "-q"], support::running())?
            .is_some()
    );
    fs::write(root.join(".gitignore"), rules)?;
    let probe = git::probe_gitignore_fence(&git, root, folder.as_bytes(), support::running())?;
    assert_eq!(probe.fenced, fenced);
    assert!(!probe.unavailable);
    Ok(())
}

/// Checks that a failed probe warns only about a repository visible below
/// the discovery ceiling. An empty entry disables resolving later links.
#[test_case("repo", "{top}/repo", true; "at the repository root")]
#[test_case("repo/a/b", "{top}/repo/a:{top}", false; "nearest ceiling")]
#[test_case("repo/a/b", "repo/a", true; "relative entry")]
#[test_case("repo/a/b", "{top}/alias", false; "resolved symlink")]
#[test_case("repo/a/b", ":{top}/alias", true; "literal symlink")]
#[test_case("repo/a/b", ":{top}/repo/./a/", false; "literal folder")]
#[test_case("repo/a/b", "/{top}/repo/a", false; "resolved double slash")]
#[test_case("repo/a/b", ":/{top}/repo/a", true; "literal double slash")]
fn discovery_respects_the_ceiling(root: &str, ceiling: &str, visible: bool) -> TestResult {
    let temp = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
    let top = temp.path().canonicalize()?;
    fs::create_dir_all(top.join("repo/a/b"))?;
    fs::write(top.join("repo/.git"), "broken")?;
    unix::fs::symlink("repo/a", top.join("alias"))?;
    let ceiling = ceiling.replace("{top}", &top.to_string_lossy());
    let git = Git::new([
        ("PATH".into(), top.join("empty").into_os_string()),
        ("GIT_CEILING_DIRECTORIES".into(), ceiling.into()),
    ]);
    let probe = git::check_ignore(&git, &top.join(root), ["page.md"], support::running())?;
    let expected = if visible {
        IgnoreProbe::Unavailable
    } else {
        IgnoreProbe::NoRepository
    };
    assert_eq!(probe, expected);
    Ok(())
}
