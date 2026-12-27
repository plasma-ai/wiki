//! Signals delivered to wiki during a child process or a diagnostic.

use std::fs;
use std::io::Read as _;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Stdio;
use std::thread;
use std::time::Instant;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::git;
use crate::support::signal;
use crate::support::spawned::Spawned;

/// Checks that Git's ignore rules still apply when the shell ignores SIGCHLD.
#[test]
fn an_ignored_sigchld_preserves_git_status() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::write(root.join(".gitignore"), "draft.md\n")?;
    fs::write(root.join("draft.md"), "needle\n")?;
    fs::write(root.join("page.md"), "needle\n")?;
    let output = sandbox.observe(sandbox.shell("trap '' CHLD; exec \"$0\" match needle"))?;
    assert!(output.status.success(), "{output}");
    assert_eq!(output.stdout, "page.md\n");
    assert_eq!(output.stderr, "");
    Ok(())
}

/// Checks that a signal during the final diagnostic still ends the process by signal.
#[test]
fn sigterm_while_reporting_an_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let (mut stderr, writer) = UnixStream::pair()?;
    stderr.set_read_timeout(Some(signal::DEADLINE))?;
    let mut command = sandbox.command(&["map"]);
    // Quoting the control bytes makes the diagnostic fill the socket.
    command
        .env("WIKI_THREADS", "\x01".repeat(65_536))
        .stderr(OwnedFd::from(writer));
    let mut run = Spawned::new(command)?;
    let mut prefix = [0; 6];
    stderr.read_exact(&mut prefix)?;
    assert_eq!(&prefix, b"error:");
    signal::send(run.child(), "TERM")?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(libc::SIGTERM), "{output:?}");
    Ok(())
}

/// Checks that terminating wiki alone also stops and reaps an unfinished download.
#[test]
fn sigterm_during_config_reaps_curl_without_reporting_success() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let bin = sandbox.home();
    symlink(git::real_git()?, bin.join("git"))?;
    let curl = bin.join("curl");
    // exec keeps the reported PID and starts no descendant.
    fs::write(
        &curl,
        "#!/bin/sh\necho $$ > \"$HOME/curl.pid\"\nexec /bin/sleep 60\n",
    )?;
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o755))?;

    let mut command = sandbox.command(&["config"]);
    command
        .env("PATH", &bin)
        .env("OFFLINE_MODE", "false")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut run = Spawned::new(command)?;
    let deadline = Instant::now() + signal::DEADLINE;
    let pid = loop {
        if let Ok(pid) = fs::read_to_string(bin.join("curl.pid"))
            && pid.ends_with('\n')
        {
            break pid;
        }
        anyhow::ensure!(
            run.child().try_wait()?.is_none(),
            "config ended before starting curl"
        );
        anyhow::ensure!(Instant::now() < deadline, "curl did not start");
        thread::sleep(signal::POLL);
    };
    assert!(signal::alive(pid.trim())?);
    signal::send(run.child(), "TERM")?;
    let output = run.finish()?;
    assert_eq!(output.status.signal(), Some(libc::SIGTERM), "{output:?}");
    assert!(!signal::alive(pid.trim())?, "curl {pid} survived config");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    Ok(())
}
