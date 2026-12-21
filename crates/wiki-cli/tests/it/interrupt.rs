//! Signals delivered to wiki while it waits on a child or input.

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
    assert_eq!(output.status.signal(), Some(signal::SIGTERM), "{output:?}");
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
    assert_eq!(output.status.signal(), Some(signal::SIGTERM), "{output:?}");
    assert!(!signal::alive(pid.trim())?, "curl {pid} survived config");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    Ok(())
}

#[cfg(feature = "probe")]
mod probe {
    use std::io::Write as _;
    use std::process::Command;

    use test_case::test_case;

    use super::*;

    const REQUEST: &[u8] = b"{\"name\":\"py_repr\",\"args\":{\"text\":\"x\"}}\n";
    const REPLY: &[u8] = b"{\"returned\":\"'x'\"}\n";

    /// Starts a probe with its signal handlers installed and its input still open.
    fn ready(mut command: Command) -> TestResult<(Spawned, UnixStream)> {
        let (mut reader, writer) = UnixStream::pair()?;
        reader.set_read_timeout(Some(signal::DEADLINE))?;
        command
            .stdin(Stdio::piped())
            .stdout(OwnedFd::from(writer))
            .stderr(Stdio::piped());
        let mut run = Spawned::new(command)?;
        run.child()
            .stdin
            .as_mut()
            .expect("piped input")
            .write_all(REQUEST)?;
        let mut reply = vec![0; REPLY.len()];
        reader.read_exact(&mut reply)?;
        assert_eq!(reply, REPLY);
        Ok((run, reader))
    }

    /// Checks that a pending signal stops the next request without answering it.
    #[test_case("INT", signal::SIGINT ; "interrupt")]
    #[test_case("TERM", signal::SIGTERM ; "termination")]
    #[test_case("HUP", signal::SIGHUP ; "hangup")]
    #[test_case("QUIT", signal::SIGQUIT ; "quit")]
    fn a_signal_cancels_the_next_request(name: &str, number: i32) -> TestResult {
        let sandbox = Sandbox::new()?;
        let (mut run, mut reader) = ready(sandbox.command(&["_probe"]))?;
        signal::send(run.child(), name)?;
        let mut input = run.child().stdin.take().expect("piped input");
        input.write_all(REQUEST)?;
        drop(input);
        let output = run.finish()?;
        assert_eq!(output.status.signal(), Some(number), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(reader.read(&mut [0])?, 0);
        Ok(())
    }

    /// Checks that the second signal ends the probe even while stdin remains open.
    #[test]
    fn a_second_signal_stops_the_blocked_reader() -> TestResult {
        let sandbox = Sandbox::new()?;
        let (mut run, _reader) = ready(sandbox.command(&["_probe"]))?;
        let _input = run.child().stdin.take().expect("piped input");
        drop(run.child().stderr.take());
        signal::send(run.child(), "INT")?;
        signal::send(run.child(), "TERM")?;
        let output = run.finish()?;
        assert_eq!(output.status.signal(), Some(signal::SIGTERM), "{output:?}");
        Ok(())
    }

    /// Checks that a shell's ignored signals leave subsequent requests intact.
    #[test]
    fn inherited_ignored_signals_stay_ignored() -> TestResult {
        let sandbox = Sandbox::new()?;
        let (mut run, mut reader) =
            ready(sandbox.shell("trap '' INT HUP TERM QUIT; exec \"$0\" _probe"))?;
        for name in ["INT", "HUP", "TERM", "QUIT"] {
            signal::send(run.child(), name)?;
        }
        run.child()
            .stdin
            .take()
            .expect("piped input")
            .write_all(REQUEST)?;
        let output = run.finish()?;
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let mut reply = Vec::new();
        reader.read_to_end(&mut reply)?;
        assert_eq!(reply, REPLY);
        Ok(())
    }
}
