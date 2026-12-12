//! Tests for SIGINT, SIGTERM, SIGHUP and SIGQUIT, sent to a probe that
//! waits for its next request.

use std::io::BufRead as _;
use std::io::BufReader;
use std::io::Read as _;
use std::io::Write as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Child;
use std::process::ChildStdin;
use std::process::ChildStdout;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::signal;

/// One request of the probe.
const REQUEST: &str = "{\"name\": \"py_repr\", \"args\": {\"text\": \"x\"}}\n";

/// The answer to [`REQUEST`].
const ANSWER: &str = "{\"returned\":\"'x'\"}\n";

/// How long a signal is given to arrive, and a run to end.
const PATIENCE: Duration = Duration::from_millis(300);

/// Checks that SIGINT lets the run go on to its next check of the signal,
/// where it stops: the request read after the signal is not answered, and
/// the run, once it has unwound, ends by the signal with nothing printed, so
/// a shell reports 130 and stops a loop over it.
#[test]
fn sigint_stops_the_run_at_its_next_check_and_ends_it_by_the_signal() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut probe = Probe::start(&sandbox)?;
    signal::send(&probe.child, "INT")?;
    probe.assert_running()?;
    probe.stdin.write_all(REQUEST.as_bytes())?;
    let (status, stdout, stderr) = probe.finish()?;
    assert_eq!(status.signal(), Some(signal::SIGINT), "{stderr}");
    assert_eq!((stdout.as_str(), stderr.as_str()), ("", ""));
    Ok(())
}

/// Checks that SIGTERM, SIGHUP or SIGQUIT lets the run unwind, and that the
/// run then ends by the signal, with nothing printed.
#[test_case("TERM", signal::SIGTERM ; "sigterm")]
#[test_case("HUP", signal::SIGHUP ; "sighup")]
#[test_case("QUIT", signal::SIGQUIT ; "sigquit")]
fn a_stopping_signal_unwinds_and_ends_the_run_by_the_signal(name: &str, killed: i32) -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut probe = Probe::start(&sandbox)?;
    signal::send(&probe.child, name)?;
    probe.assert_running()?;
    let (status, stdout, stderr) = probe.finish()?;
    assert_eq!(status.signal(), Some(killed), "{stderr}");
    assert_eq!((stdout.as_str(), stderr.as_str()), ("", ""));
    Ok(())
}

/// Checks that SIGINT ends the run by the signal though stderr is closed:
/// a failed write to stderr changes no ending.
#[test]
fn sigint_ends_the_run_by_the_signal_when_stderr_is_closed() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut probe = Probe::start(&sandbox)?;
    drop(probe.child.stderr.take());
    signal::send(&probe.child, "INT")?;
    probe.assert_running()?;
    probe.stdin.write_all(REQUEST.as_bytes())?;
    let (status, stdout, _) = probe.finish()?;
    assert_eq!(status.signal(), Some(signal::SIGINT));
    assert_eq!(stdout, "");
    Ok(())
}

/// Checks that a second signal ends the run at once, though it has not
/// reached a check of the first.
#[test]
fn a_second_signal_ends_the_run_at_once() -> TestResult {
    let sandbox = Sandbox::new()?;
    let mut probe = Probe::start(&sandbox)?;
    signal::send(&probe.child, "INT")?;
    probe.assert_running()?;
    signal::send(&probe.child, "INT")?;
    let deadline = Instant::now() + signal::DEADLINE;
    let status = loop {
        if let Some(status) = probe.child.try_wait()? {
            break status;
        }
        anyhow::ensure!(Instant::now() < deadline, "the run did not end");
        thread::sleep(signal::POLL);
    };
    assert_eq!(status.signal(), Some(signal::SIGINT));
    Ok(())
}

/// Checks that SIGINT, SIGTERM, SIGHUP or SIGQUIT the run inherited as
/// ignored stays ignored, as v1 leaves it and `nohup` sets SIGHUP: the run
/// answers its next request and ends as it would have.
#[test]
fn a_signal_inherited_as_ignored_is_ignored() -> TestResult {
    for name in ["INT", "TERM", "HUP", "QUIT"] {
        let sandbox = Sandbox::new()?;
        // A shell starts a background job with SIGINT ignored the same way.
        let ignoring = sandbox.shell(&format!("trap '' {name}; exec \"$0\" _probe"));
        let mut probe = Probe::spawn(ignoring)?;
        signal::send(&probe.child, name)?;
        probe.assert_running()?;
        probe.stdin.write_all(REQUEST.as_bytes())?;
        let mut line = String::new();
        probe.stdout.read_line(&mut line)?;
        assert_eq!(line, ANSWER, "{name}");
        let (status, stdout, stderr) = probe.finish()?;
        assert_eq!(status.code(), Some(0), "{name}: {stderr}");
        assert_eq!((stdout.as_str(), stderr.as_str()), ("", ""), "{name}");
    }
    Ok(())
}

/// A probe that has answered one request and waits for the next, so it
/// watches for signals.
struct Probe {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Probe {
    /// Starts the probe and has it answer one request.
    fn start(sandbox: &Sandbox) -> TestResult<Self> {
        Self::spawn(sandbox.command(&["_probe"]))
    }

    /// Starts the probe `command` runs and has it answer one request.
    fn spawn(mut command: Command) -> TestResult<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
        let mut stdout = BufReader::new(stdout);
        stdin.write_all(REQUEST.as_bytes())?;
        let mut line = String::new();
        stdout.read_line(&mut line)?;
        anyhow::ensure!(line == ANSWER, "the probe answered {line:?}");
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    /// Checks that the probe still runs once a signal has had time to arrive.
    fn assert_running(&mut self) -> TestResult {
        thread::sleep(PATIENCE);
        anyhow::ensure!(self.child.try_wait()?.is_none(), "the run ended");
        Ok(())
    }

    /// Closes stdin and waits for the probe to end; returns its status and
    /// what it printed after its first answer.
    fn finish(mut self) -> TestResult<(ExitStatus, String, String)> {
        drop(self.stdin);
        let mut stdout = Vec::new();
        self.stdout.read_to_end(&mut stdout)?;
        let mut stderr = Vec::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            pipe.read_to_end(&mut stderr)?;
        }
        let status = self.child.wait()?;
        Ok((
            status,
            String::from_utf8(stdout)?,
            String::from_utf8(stderr)?,
        ))
    }
}
